mod apt;
mod brew;
mod catalog;
mod completions;
mod config;
mod dnf;
mod files;
mod flatpak;
mod fonts;
mod installers;
mod model;
mod packages;
mod process;
pub mod profiles;
pub mod script;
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
    Completions,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Update { no_sync: bool },
    Plan { diff: bool },
    Status,
    Apply { prune: bool },
}

impl Platform {
    pub fn detect() -> Result<Self> {
        if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
            return Ok(Self::Macos);
        }
        if cfg!(target_os = "linux") && !Path::new("/run/ostree-booted").try_exists()? {
            return Self::linux(&std::fs::read_to_string("/etc/os-release")?);
        }
        bail!(
            "requires Apple Silicon macOS, DNF-based Fedora or APT-based Debian, Ubuntu or Raspberry Pi OS"
        )
    }

    fn linux(release: &str) -> Result<Self> {
        let id = release
            .lines()
            .find_map(|line| line.strip_prefix("ID="))
            .context("missing ID in /etc/os-release")?;
        match id.trim().trim_matches(['\'', '"']) {
            "fedora" => Ok(Self::Fedora),
            "debian" => Ok(Self::Debian),
            "ubuntu" => Ok(Self::Ubuntu),
            "raspbian" => Ok(Self::Raspbian),
            _ => bail!("unsupported Linux distribution {id}"),
        }
    }
}

fn inspect(deploy: &Deployment, diff: bool, refresh: bool) -> (model::Report, Vec<files::State>) {
    let mut report = apt::inspect(&deploy.apt);
    report.merge(brew::inspect(&deploy.brew));
    let (packages, installing_flatpak) = dnf::inspect(&deploy.dnf);
    report.merge(packages);
    report.merge(flatpak::inspect(&deploy.flatpak, installing_flatpak));
    report.merge(installers::inspect(&deploy.installers, refresh));
    let (files, states) = files::inspect(&deploy.files, diff);
    report.merge(files);
    report.merge(deploy.completions.inspect(refresh));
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
    let writes = update || matches!(action, Action::Apply { .. });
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
    if matches!(action, Action::Update { no_sync: true }) {
        println!("Configuration sync skipped (--no-sync).");
    }
    let mut deploy = catalog::resolve(path, platform, only)?;
    let (report, states) = inspect(
        &deploy,
        matches!(action, Action::Plan { diff: true }),
        update,
    );
    show(&report, verbose, action == Action::Status);

    if !report.blockers.is_empty() {
        if writes {
            eprintln!("Preflight blocked. No package or file deployment started.");
        }
        return Ok(false);
    }
    let stale = files::stale_links(&deploy.link_dirs)?;
    let prune = matches!(action, Action::Apply { prune: true });
    if matches!(action, Action::Plan { .. }) && report.clean() && stale.is_empty() {
        println!("No changes needed.");
    }
    if !writes || (!update && report.clean() && !prune) {
        files::warn_stale(&stale);
        return Ok(action != Action::Status || report.clean());
    }

    let refresh_fonts = platform.os() == model::Os::Linux
        && deploy
            .files
            .iter()
            .zip(&states)
            .any(|(file, state)| file.font && *state != files::State::Correct);

    // No manager or file writer starts until the entire selection has passed.
    let mut execute = || -> Result<()> {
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
        apt::apply(&deploy.apt, update).context("applying APT packages")?;
        brew::apply(&deploy.brew).context("applying Homebrew packages")?;
        dnf::apply(&deploy.dnf).context("applying DNF packages")?;
        flatpak::apply(&deploy.flatpak).context("applying Flatpaks")?;
        installers::apply(&deploy.installers, update)?;
        files::apply(&deploy.files, &states).context("deploying files")?;
        deploy.completions.apply(update)?;
        if refresh_fonts {
            process::run(std::process::Command::new("fc-cache").arg("-f"))
                .context("fonts deployed, refresh the font cache manually with fc-cache -f")?;
        }
        Ok(())
    };
    execute().context(
        "deployment stopped. Completed changes remain in place. Rerun plan before retrying",
    )?;
    let (verified, _) = inspect(&deploy, false, false);
    if !verified.clean() {
        eprintln!("fitz: verification failed");
        show(&verified, false, true);
    }
    if verified.clean() {
        if prune {
            files::prune(&stale)?;
        } else if writes {
            files::warn_stale(&stale);
        }
    }
    if update && verified.clean() {
        println!("All selected resources are up to date.");
    }
    Ok(verified.clean())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn distro_detection_uses_id_not_id_like() {
        for (id, platform) in [
            ("ubuntu", Platform::Ubuntu),
            ("debian", Platform::Debian),
            ("raspbian", Platform::Raspbian),
            ("fedora", Platform::Fedora),
        ] {
            assert_eq!(
                Platform::linux(&format!("ID_LIKE=other\nID=\"{id}\"")).unwrap(),
                platform
            );
            assert_eq!(platform.distro(), Some(id));
        }
        assert!(Platform::linux("ID=unknown\nID_LIKE=debian").is_err());
    }
}
