mod brew;
mod catalog;
mod config;
mod dnf;
mod files;
mod flatpak;
mod model;
mod packages;
mod process;
mod source;

use anyhow::{Context, Result, bail, ensure};
use catalog::Deployment;
pub use config::init;
pub use model::Platform;
use std::path::Path;

#[derive(Clone, Copy, Debug, clap::ValueEnum, PartialEq, Eq)]
pub enum Scope {
    Files,
    Packages,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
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
    let (mut report, states) = files::inspect(&deploy.files, diff);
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
    only: Option<Scope>,
    action: Action,
    verbose: bool,
) -> Result<bool> {
    let writes = action == Action::Apply;
    if writes {
        ensure!(
            !rustix::process::geteuid().is_root(),
            "run apply as a regular user"
        );
    }
    let path = config::entry(&config::discover(config)?)?;
    let deploy = catalog::resolve(path, platform, only)?;
    let (report, states) = inspect(&deploy, matches!(action, Action::Plan { diff: true }));
    show(&report, verbose, action == Action::Status);
    if !report.blockers.is_empty() {
        if writes {
            eprintln!("Preflight blocked. No package or file deployment started.");
        }
        return Ok(false);
    }
    if !writes || report.clean() {
        return Ok(action != Action::Status || report.clean());
    }

    // No manager or file writer starts until the entire selection has passed.
    let execute = || -> Result<()> {
        brew::apply(&deploy.brew).context("applying Homebrew packages")?;
        dnf::apply(&deploy.dnf).context("applying DNF packages")?;
        flatpak::apply(&deploy.flatpak).context("applying Flatpaks")?;
        files::apply(&deploy.files, &states).context("deploying files")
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
