use crate::{
    catalog,
    model::{Mode, Os, Platform, Report, identifier},
    process, source,
};
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use std::{collections::BTreeMap, fs, path::Path, process::Command};

#[derive(Default, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
enum Shell {
    #[default]
    Sh,
    Bash,
}

#[derive(Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Installer {
    url: String,
    #[serde(default)]
    shell: Shell,
    pub(crate) executable: Option<String>,
    #[serde(default)]
    args: Vec<String>,
    #[serde(default)]
    env: BTreeMap<String, String>,
    update: Option<Vec<String>>,
    os: Option<Os>,
    distro: Option<String>,
    arch: Option<String>,
}

pub type Installers = BTreeMap<String, Installer>;

pub fn add(
    installers: &mut Installers,
    home: &Path,
    platform: Platform,
    name: &str,
    mut installer: Installer,
) -> Result<()> {
    ensure!(identifier(name), "invalid installer name");
    ensure!(
        source::https(&installer.url),
        "expected HTTPS installer URL"
    );
    if !catalog::matches_host(platform, installer.os, &installer.distro, &installer.arch)? {
        return Ok(());
    }
    if let Some(command) = &installer.update {
        ensure!(
            command.first().is_some_and(|program| identifier(program))
                && command.iter().all(|arg| !arg.contains('\0')),
            "expected update to contain a command name and optional literal arguments"
        );
    }
    if let Some(path) = &mut installer.executable {
        *path = catalog::target(home, path, Mode::Link)?
            .to_str()
            .context("invalid executable path")?
            .to_owned();
    }
    for (key, value) in &mut installer.env {
        ensure!(
            key.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
                && key.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_'),
            "invalid environment key {key:?}"
        );
        *value = value.replace("${HOME}", home.to_str().context("invalid home path")?);
    }
    ensure!(
        installers.get(name).is_none_or(|old| old == &installer),
        "conflicting installer declarations"
    );
    installers.insert(name.to_owned(), installer);
    Ok(())
}

impl Installer {
    fn installed(&self, name: &str) -> Result<bool> {
        let Some(path) = &self.executable else {
            return Ok(process::available(name));
        };
        match fs::symlink_metadata(path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(e) => Err(e).with_context(|| format!("checking {path}")),
            Ok(_) => {
                ensure!(
                    process::executable(Path::new(path)),
                    "expected an executable at {path}"
                );
                Ok(true)
            }
        }
    }

    fn install(&self, name: &str) -> Result<()> {
        let script = tempfile::NamedTempFile::new()?;
        source::fetch(&self.url, script.path())?;
        ensure!(script.as_file().metadata()?.len() > 0, "empty installer");
        let shell = match self.shell {
            Shell::Sh => "/bin/sh",
            Shell::Bash => "/bin/bash",
        };
        let status = Command::new(shell)
            .arg(script.path())
            .args(&self.args)
            .envs(&self.env)
            .status()?;
        ensure!(status.success(), "installer exited with {status}");
        ensure!(
            self.installed(name)?,
            "installer did not provide {}",
            self.executable.as_deref().unwrap_or(name)
        );
        Ok(())
    }
}

pub fn inspect(installers: &Installers, update: bool) -> Report {
    let mut report = Report::default();
    for (name, installer) in installers {
        match installer.installed(name) {
            Ok(true) if update && let Some(command) = &installer.update => {
                report
                    .changes
                    .push(format!("update   installer {name} {command:?}"));
            }
            Ok(true) => report.satisfied.push(format!("installer {name}")),
            Ok(false) => report
                .changes
                .push(format!("run      installer {name} from {}", installer.url)),
            Err(e) => report.blockers.push(format!("installer {name}: {e:#}")),
        }
    }
    report
}

pub fn apply(installers: &Installers, update: bool) -> Result<()> {
    for (name, installer) in installers {
        if !installer.installed(name)? {
            installer
                .install(name)
                .with_context(|| format!("running installer {name}"))?;
        } else if update && let Some(command) = &installer.update {
            let program = match &installer.executable {
                Some(path) if &command[0] == name => path,
                _ => &command[0],
            };
            process::run(Command::new(program).args(&command[1..]))
                .with_context(|| format!("updating installer {name}"))?;
        }
    }
    Ok(())
}
