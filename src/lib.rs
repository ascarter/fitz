mod brew;
mod catalog;
mod config;
mod dnf;
mod files;
mod flatpak;
mod fonts;
mod installers;
mod model;
mod packages;
mod process;
mod self_update;
mod source;
mod sync;

use anyhow::{Context, Result, bail, ensure};
use catalog::Deployment;
pub use config::init;
pub use model::Platform;
pub use self_update::self_update;
use std::path::Path;

#[derive(Clone, Copy, Debug, clap::ValueEnum, PartialEq, Eq)]
pub enum Scope {
    Files,
    Fonts,
    Packages,
    Installers,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Update { no_sync: bool },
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
    report.merge(installers::inspect(&deploy.installers));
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
    let update = matches!(action, Action::Update { .. });
    let writes = update || action == Action::Apply;
    if writes {
        ensure!(
            !rustix::process::geteuid().is_root(),
            "run apply and update as a regular user"
        );
    }
    let path = config::entry(&config::discover(config)?)?;
    if let Action::Update { no_sync: false } = action {
        sync::sync(&path).context("configuration synchronization failed")?;
    }
    let deploy = catalog::resolve(path, platform, only)?;
    let (report, states) = inspect(&deploy, matches!(action, Action::Plan { diff: true }));
    show(&report, verbose, action == Action::Status);
    if !report.blockers.is_empty() {
        if writes {
            eprintln!("Preflight blocked. No package or file deployment started.");
        }
        return Ok(false);
    }
    if !writes || (!update && report.clean()) {
        return Ok(action != Action::Status || report.clean());
    }

    let refresh_fonts = platform == Platform::Fedora
        && deploy
            .files
            .iter()
            .zip(&states)
            .any(|(file, state)| file.font && *state != files::State::Correct);

    // No manager or file writer starts until the entire selection has passed.
    let execute = || -> Result<()> {
        // A manager upgrade is host-wide, even if the manifest requires only one package.
        if update {
            if deploy.brew != model::Brew::default() {
                brew::upgrade().context("upgrading Homebrew")?;
            }
            if deploy.dnf != model::Dnf::default() {
                dnf::upgrade().context("upgrading DNF packages")?;
            }
            if deploy.flatpak != model::Flatpaks::default() {
                flatpak::upgrade().context("upgrading user Flatpaks")?;
            }
        }
        brew::apply(&deploy.brew).context("applying Homebrew packages")?;
        dnf::apply(&deploy.dnf).context("applying DNF packages")?;
        flatpak::apply(&deploy.flatpak).context("applying Flatpaks")?;
        installers::apply(&deploy.installers)?;
        files::apply(&deploy.files, &states).context("deploying files")?;
        if refresh_fonts {
            process::run(std::process::Command::new("fc-cache").arg("-f"))
                .context("fonts deployed, refresh the font cache manually with fc-cache -f")?;
        }
        Ok(())
    };
    execute().context(
        "deployment stopped. Completed changes remain in place. Rerun plan before retrying",
    )?;
    let (verified, _) = inspect(&deploy, false);
    if !verified.clean() {
        eprintln!("fitz: verification failed");
        show(&verified, false, true);
    }
    Ok(verified.clean())
}
