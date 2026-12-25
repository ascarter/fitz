mod brew;
mod catalog;
mod dnf;
mod files;
mod flatpak;
mod model;
mod packages;
mod process;
mod source;

use anyhow::{Context, Result, bail, ensure};
pub use catalog::init;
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
    let (packages, installing_flatpak) = dnf::inspect(&deploy.dnf);
    report.merge(packages);
    report.merge(flatpak::inspect(&deploy.flatpak, installing_flatpak));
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
        for profile in catalog.names() {
            println!("{profile}");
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
        dnf::apply(&deploy.dnf).context("applying DNF packages")?;
        flatpak::apply(&deploy.flatpak).context("applying Flatpaks")?;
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
