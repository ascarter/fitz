mod brew;
mod catalog;
mod fedora;
mod files;
mod model;
mod process;

use anyhow::{Context, Result, bail, ensure};
use catalog::{Catalog, Deployment};
pub use model::Platform;
use std::path::Path;

#[derive(Clone, Copy, Debug, clap::ValueEnum, PartialEq, Eq)]
pub enum Scope {
    Files,
    Packages,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    List,
    Plan { diff: bool },
    Status,
    Apply,
}

impl Platform {
    pub fn detect() -> Result<Self> {
        if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
            return Ok(Self::Macos);
        }
        if cfg!(target_os = "linux")
            && !Path::new("/run/ostree-booted").try_exists()?
            && std::fs::read_to_string("/etc/os-release")?
                .lines()
                .any(|s| matches!(s, "ID=fedora" | "ID=\"fedora\""))
        {
            return Ok(Self::Fedora);
        }
        bail!("requires Apple Silicon macOS or DNF-based Fedora")
    }
}

fn inspect(deploy: &Deployment, diff: bool) -> (model::Report, Vec<files::State>) {
    let (mut report, states) = files::inspect(&deploy.files, deploy.adopt, diff);
    report.merge(brew::inspect(&deploy.brew));
    report.merge(fedora::inspect(&deploy.fedora));
    (report, states)
}

fn show(report: &model::Report, verbose: bool, status: bool) {
    if verbose {
        for item in &report.satisfied {
            println!("ok       {item}");
        }
    }
    for item in &report.changes {
        if status {
            eprintln!("drift    {item}")
        } else {
            println!("{item}")
        }
    }
    for item in &report.blockers {
        eprintln!("blocked  {item}");
    }
}

pub fn run(
    platform: Platform,
    config: Option<&Path>,
    names: &[String],
    only: Option<Scope>,
    action: Action,
    verbose: bool,
) -> Result<bool> {
    let catalog = Catalog::load(config)?;
    if action == Action::List {
        for role in catalog.names() {
            println!("{role}");
        }
        return Ok(true);
    }
    if action == Action::Apply {
        ensure!(
            !rustix::process::geteuid().is_root(),
            "run apply as a regular user"
        );
    }
    let deploy = catalog.resolve(platform, names, only)?;
    let (report, states) = inspect(&deploy, matches!(action, Action::Plan { diff: true }));
    show(&report, verbose, action == Action::Status);
    if !report.blockers.is_empty() {
        if action == Action::Apply {
            eprintln!("Preflight blocked. No deployment started.");
        }
        return Ok(false);
    }
    if action != Action::Apply || report.clean() {
        return Ok(action != Action::Status || report.clean());
    }

    // No manager or file writer starts until the entire selection has passed.
    let execute = || -> Result<()> {
        brew::apply(&deploy.brew).context("applying Homebrew packages")?;
        fedora::apply(&deploy.fedora).context("applying Fedora packages")?;
        files::apply(&deploy.files, deploy.adopt, &states).context("deploying files")
    };
    execute().context(
        "deployment stopped. Completed changes remain in place. Rerun plan before retrying",
    )?;
    let (verified, _) = inspect(&deploy, false);
    if !verified.clean() {
        eprintln!("makeitso: verification failed");
        show(&verified, false, true);
    }
    Ok(verified.clean())
}
