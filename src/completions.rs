//! Shell assets are generated only by apply/update, never during inspection.
use crate::{
    config, files, installers,
    model::{Os, Platform, Report, identifier},
    process,
};
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    env, fs,
    io::{ErrorKind, Write},
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    process::Command,
};

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "lowercase")]
pub enum Shell {
    Bash,
    Zsh,
}
#[derive(Deserialize)]
#[serde(
    untagged,
    deny_unknown_fields,
    expecting = "an argument array or { command = [...], os = 'linux' | 'macos' }"
)]
pub enum Spec {
    Command(Vec<String>),
    Filtered { command: Vec<String>, os: Os },
}

pub type Specs = BTreeMap<Shell, BTreeMap<String, Spec>>;

impl Shell {
    fn name(self) -> &'static str {
        match self {
            Self::Bash => "bash",
            Self::Zsh => "zsh",
        }
    }
    fn file(self, name: &str) -> String {
        match self {
            Self::Bash => format!("{name}.bash"),
            Self::Zsh => format!("_{name}"),
        }
    }
}

#[derive(Default)]
pub struct Completions {
    entries: BTreeMap<PathBuf, Entry>,
    retired: BTreeMap<PathBuf, Vec<u8>>,
    owner: String,
}
struct Entry {
    shell: Shell,
    name: String,
    args: Vec<String>,
    origin: PathBuf,
    installed: Option<PathBuf>,
}

impl Completions {
    pub fn add(
        &mut self,
        home: &Path,
        platform: Platform,
        origin: &Path,
        specs: Specs,
    ) -> Result<()> {
        for (shell, commands) in specs {
            let root = config::xdg(home, "XDG_STATE_HOME", ".local/state")?
                .join("fitz/completions")
                .join(shell.name());
            for (name, spec) in commands {
                let (args, os) = match spec {
                    Spec::Command(args) => (args, None),
                    Spec::Filtered { command, os } => (command, Some(os)),
                };
                ensure!(
                    identifier(&name)
                        && args.first().is_some_and(|s| identifier(s))
                        && !args.iter().any(|a| a.contains('\0')),
                    "{}: invalid {} completion {name:?}, expected a command name and argument vector",
                    origin.display(),
                    shell.name()
                );
                ensure!(
                    args[0] != "fitz" || args[1..] == ["completion", shell.name()],
                    "expected fitz completion {}",
                    shell.name()
                );
                if os.is_some_and(|os| os != platform.os()) {
                    continue;
                }
                let path = root.join(shell.file(&name));
                if let Some(prev) = self.entries.get(&path) {
                    ensure!(
                        prev.args == args,
                        "conflicting completion {name} in {} and {}",
                        prev.origin.display(),
                        origin.display()
                    );
                    continue;
                }
                if platform == Platform::Macos {
                    ensure!(
                        !self
                            .entries
                            .values()
                            .any(|e| e.shell == shell && e.name.eq_ignore_ascii_case(&name)),
                        "completion filename collision for {name}"
                    );
                }
                self.entries.insert(
                    path,
                    Entry {
                        shell,
                        name,
                        args,
                        origin: origin.to_owned(),
                        installed: None,
                    },
                );
            }
        }
        Ok(())
    }

    // A different --config must never clean up another checkout's cache.
    pub fn resolve(
        &mut self,
        home: &Path,
        entry: &Path,
        installers: &installers::Installers,
    ) -> Result<()> {
        self.owner = format!("{:x}", Sha256::digest(entry.as_os_str().as_encoded_bytes()));
        for e in self.entries.values_mut() {
            e.installed = installers
                .get(&e.args[0])
                .and_then(|i| i.executable.as_ref())
                .map(PathBuf::from);
        }
        let root = config::xdg(home, "XDG_STATE_HOME", ".local/state")?.join("fitz/completions");
        for shell in [Shell::Bash, Shell::Zsh] {
            let dir = root.join(shell.name());
            if files::directory(&dir, false)?.is_none() {
                continue;
            }
            for item in fs::read_dir(&dir)? {
                let item = item?;
                let path = item.path();
                let Some(file) = path.file_name().and_then(|n| n.to_str()) else {
                    continue;
                };
                let name = match shell {
                    Shell::Bash => file.strip_suffix(".bash"),
                    Shell::Zsh => file.strip_prefix('_'),
                };
                if !name.is_some_and(identifier) || self.entries.contains_key(&path) {
                    continue;
                }
                if let Ok(Some(data)) = existing(&path, &self.owner) {
                    self.retired.insert(path, data);
                }
            }
        }
        Ok(())
    }

    pub fn targets(&self) -> impl Iterator<Item = &PathBuf> {
        self.entries.keys().chain(self.retired.keys())
    }

    pub fn inspect(&self, update: bool) -> Report {
        let mut report = Report::default();
        for (path, e) in &self.entries {
            let item = format!(
                "{} {} ← {:?} ({})",
                e.shell.name(),
                e.name,
                e.args,
                e.origin.display()
            );
            match e.action(path, update, &self.owner) {
                Ok(Task::Generate) => report.changes.push(format!("generate {item}")),
                Ok(Task::Current) => report.satisfied.push(format!("completion {item}")),
                Ok(Task::Skip(reason)) => report.satisfied.push(format!("skip {item}: {reason}")),
                Err(err) => report.blockers.push(format!("{}: {err:#}", path.display())),
            }
        }
        for path in self.retired.keys() {
            report
                .changes
                .push(format!("retire   completion {}", path.display()));
        }
        report
    }

    pub fn apply(&mut self, update: bool) -> Result<()> {
        // Recheck after packages, vendor installers and user commands are in place.
        for (path, e) in &self.entries {
            if matches!(e.action(path, update, &self.owner)?, Task::Generate) {
                e.generate(path, &self.owner)
                    .with_context(|| format!("generating {} with {:?}", path.display(), e.args))?;
            }
        }
        for (path, data) in &self.retired {
            ensure!(
                existing(path, &self.owner)?.as_ref() == Some(data),
                "completion changed during deployment: {}",
                path.display()
            );
            fs::remove_file(path).with_context(|| format!("retiring {}", path.display()))?;
        }
        self.retired.clear();
        Ok(())
    }
}

enum Task {
    Current,
    Skip(&'static str),
    Generate,
}

impl Entry {
    fn program(&self) -> Option<PathBuf> {
        let program = &self.args[0];
        if program == "fitz" {
            return env::current_exe().ok();
        }
        if let Some(path) = &self.installed
            && process::executable(path)
        {
            return Some(path.clone());
        }
        env::split_paths(&env::var_os("PATH").unwrap_or_default())
            .filter(|dir| dir.is_absolute())
            .map(|dir| dir.join(program))
            .find(|p| process::executable(p))
    }

    fn action(&self, path: &Path, update: bool, owner: &str) -> Result<Task> {
        if self.program().is_none() {
            return Ok(Task::Skip("generator unavailable"));
        }
        if !Path::new("/bin").join(self.shell.name()).is_file() {
            return Ok(Task::Skip("shell unavailable"));
        }
        let old = existing(path, owner)?;
        if !update && old.is_some_and(|data| data.ends_with(self.signature(owner).as_bytes())) {
            return Ok(Task::Current);
        }
        Ok(Task::Generate)
    }

    fn signature(&self, owner: &str) -> String {
        let mut hash = Sha256::new();
        for arg in &self.args {
            hash.update(arg);
            hash.update([0]);
        }
        format!(" {owner} {:x}\n", hash.finalize())
    }

    fn generate(&self, path: &Path, owner: &str) -> Result<()> {
        let before = existing(path, owner)?;
        let mut script = process::query(
            Command::new(self.program().context("generator disappeared")?).args(&self.args[1..]),
        )?;
        ensure!(
            !script.trim().is_empty() && !script.contains('\0'),
            "empty or invalid output"
        );
        if self.shell == Shell::Zsh {
            ensure!(script.starts_with("#compdef "), "missing #compdef header");
        }
        script.push_str(&format!(
            "\n# fitz completion {:x}",
            Sha256::digest(script.as_bytes())
        ));
        script.push_str(&self.signature(owner));
        let parent = path.parent().unwrap();
        files::directory(parent, true)?;
        let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
        tmp.write_all(script.as_bytes())?;
        let mut check = Command::new(Path::new("/bin").join(self.shell.name()));
        check
            .env_clear()
            .arg(match self.shell {
                Shell::Bash => "-n",
                Shell::Zsh => "-fn",
            })
            .arg(tmp.path());
        process::query(&mut check).context("checking generated syntax")?;
        ensure!(
            existing(path, owner)? == before,
            "completion changed during generation"
        );
        if let Some(old) = before {
            if old != script.as_bytes() {
                tmp.persist(path)?;
            }
        } else {
            tmp.persist_noclobber(path)?;
        }
        Ok(())
    }
}

fn existing(path: &Path, owner: &str) -> Result<Option<Vec<u8>>> {
    if files::directory(path.parent().unwrap(), false)?.is_none() {
        return Ok(None);
    }
    let m = match fs::symlink_metadata(path) {
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        result => result?,
    };
    ensure!(
        m.is_file() && m.nlink() == 1,
        "expected an independent regular file"
    );
    let bytes = fs::read(path)?;
    let text = std::str::from_utf8(&bytes)?;
    let (body, stamp) = text
        .rsplit_once("\n# fitz completion ")
        .context("refusing to overwrite unmanaged completion")?;
    let expected = format!("{:x} {owner} ", Sha256::digest(body));
    ensure!(
        stamp
            .strip_prefix(&expected)
            .and_then(|s| s.strip_suffix('\n'))
            .is_some_and(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())),
        "modified completion or different configuration owner"
    );
    Ok(Some(bytes))
}
