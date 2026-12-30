//! Entry-point discovery and deterministic, depth-first TOML composition.
use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;
use std::{
    collections::BTreeSet,
    env, fs,
    io::Write,
    path::{Component, Path, PathBuf},
};

use crate::{
    model::{Mode, Os},
    packages::{Packages, Sources},
};

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Manifest {
    schema_version: Option<u32>,
    include: Vec<String>,
    pub completions: crate::completions::Specs,
    pub packages: Packages,
    pub sources: Sources,
    pub files: Vec<FileSpec>,
    pub installers: std::collections::BTreeMap<String, crate::installers::Installer>,
    pub fonts: std::collections::BTreeMap<String, crate::fonts::Font>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FileSpec {
    pub mode: Mode,
    pub source: String,
    pub target: String,
    pub os: Option<Os>,
    pub distro: Option<String>,
    pub arch: Option<String>,
}

pub fn home() -> Result<PathBuf> {
    let path = PathBuf::from(env::var_os("HOME").context("HOME is missing")?);
    ensure!(
        path.is_absolute()
            && path != Path::new("/")
            && !path.components().any(|c| c == Component::ParentDir),
        "invalid HOME"
    );
    Ok(path)
}

pub fn xdg(home: &Path, key: &str, fallback: &str) -> Result<PathBuf> {
    let value = env::var_os(key)
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(fallback));
    ensure!(
        value.is_absolute() && !value.components().any(|c| c == Component::ParentDir),
        "expected absolute {key} without '..'"
    );
    Ok(value)
}

pub fn discover(explicit: Option<&Path>) -> Result<PathBuf> {
    let path = match explicit.map(Path::to_owned).or_else(|| {
        env::var_os("FITZ_CONFIG")
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
    }) {
        Some(path) => {
            ensure!(!path.as_os_str().is_empty(), "empty configuration path");
            std::path::absolute(path)?
        }
        None => {
            let dir = match env::var_os("FITZ_CONFIG_DIR").filter(|s| !s.is_empty()) {
                Some(dir) => std::path::absolute(dir)?,
                None => xdg(&home()?, "XDG_CONFIG_HOME", ".config")?.join("fitz"),
            };
            dir.join("config.toml")
        }
    };
    ensure!(
        path.file_name().is_some(),
        "expected a configuration filename"
    );
    Ok(path)
}

pub fn init(explicit: Option<&Path>) -> Result<()> {
    let path = discover(explicit)?;
    let dir = path.parent().context("expected a config file path")?;
    fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
    tmp.write_all(
        br#"# Preview with fitz plan, then deploy with fitz apply.
# config.toml also loads conf.d/*.toml. Both use this directory for paths.
# Add machine-specific settings in config.local.toml.
# Optional extra files can be included before the first table.
# include = ["extra.toml"]

[packages.brew]
# neovim = "latest"
# ripgrep = "latest"

[packages.cask]
# ghostty = "latest"

[packages.apt]
# neovim = "latest"
# ripgrep = "latest"

[packages.dnf]
# neovim = "latest"
# ripgrep = "latest"
"#,
    )?;
    tmp.persist_noclobber(&path)
        .with_context(|| format!("creating {} without overwriting", path.display()))?;
    println!("Created {}", path.display());
    Ok(())
}

// CLI paths can be relative and contain '..'. Resolve the parent first so that
// a symlink replacing the entry itself is rejected, including after a Git sync.
pub fn entry(path: &Path) -> Result<PathBuf> {
    let parent = path
        .parent()
        .context("missing manifest parent")?
        .canonicalize()
        .with_context(|| format!("locating {} (use fitz init to create it)", path.display()))?;
    let file = parent.join(path.file_name().context("missing manifest filename")?);
    ensure!(
        file.is_file() && !file.is_symlink(),
        "expected a regular configuration file at {} (use fitz init to create it)",
        file.display()
    );
    Ok(file)
}

// Allow sibling references such as ../config/nvim, but never follow a link
// through a path component or use repository metadata as a source.
pub fn relative(base: &Path, value: &Path) -> Result<PathBuf> {
    ensure!(
        !value.as_os_str().is_empty() && value.is_relative(),
        "expected a relative path: {}",
        value.display()
    );
    let mut path = base.to_owned();
    for part in value.components() {
        match part {
            Component::Normal(name) if !name.eq_ignore_ascii_case(".git") => {
                path.push(name);
                let meta = fs::symlink_metadata(&path)
                    .with_context(|| format!("reading {}", path.display()))?;
                ensure!(
                    !meta.is_symlink(),
                    "symlink in source path {}",
                    path.display()
                );
            }
            Component::CurDir => (),
            Component::ParentDir => ensure!(path.pop(), "path escapes filesystem root"),
            _ => bail!("unsafe source {}", value.display()),
        }
    }
    ensure!(
        path.parent().is_some() && path.canonicalize()? == path,
        "unsafe source {}",
        path.display()
    );
    Ok(path)
}

fn read(path: &Path) -> Result<Manifest> {
    let text = fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    toml::from_str(&text).with_context(|| format!("parsing {}", path.display()))
}

// A single '*' in the final component is enough for conf.d/*.toml.
// Keep globbing independent of the shell, and never descend recursively.
fn includes(base: &Path, pattern: &str) -> Result<Vec<PathBuf>> {
    let path = Path::new(pattern);
    if !pattern.contains('*') {
        return Ok(vec![relative(base, path)?]);
    }
    let (before, after) = path
        .file_name()
        .and_then(|n| n.to_str())
        .and_then(|s| s.split_once('*'))
        .context("expected '*' in filename")?;
    ensure!(
        pattern.matches('*').count() == 1,
        "only one '*' in an include filename is supported"
    );
    let dir = match path.parent() {
        Some(p) if !p.as_os_str().is_empty() => relative(base, p)?,
        _ => base.to_owned(),
    };
    let mut matches = Vec::new();
    for item in fs::read_dir(&dir)? {
        let item = item?;
        let name = item.file_name();
        let Some(name) = name.to_str() else { continue };
        if name.starts_with('.') && !before.starts_with('.') {
            continue;
        }
        if name
            .strip_prefix(before)
            .is_some_and(|suffix| suffix.ends_with(after))
            && !item.file_type()?.is_dir()
        {
            matches.push(relative(&dir, Path::new(name))?);
        }
    }
    matches.sort();
    Ok(matches)
}

// A profile removed from the repository must not block an existing machine's
// local selection. Only literal, valid profile names are eligible; unsafe
// paths, symlinks, permission errors and invalid manifests remain errors.
pub(crate) fn missing_profile(base: &Path, pattern: &str) -> Result<bool> {
    let Some(name) = pattern
        .strip_prefix("profiles/")
        .and_then(|file| file.strip_suffix(".toml"))
    else {
        return Ok(false);
    };
    if !crate::model::identifier(name) || name.ends_with(".local") {
        return Ok(false);
    }
    let dir = base.join("profiles");
    match fs::symlink_metadata(&dir) {
        Ok(meta) if !meta.is_dir() => return Ok(false),
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(true),
        Err(e) => return Err(e).with_context(|| format!("reading {}", dir.display())),
    }
    let file = base.join(pattern);
    match fs::symlink_metadata(&file) {
        Ok(_) => Ok(false),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(true),
        Err(e) => Err(e).with_context(|| format!("reading {}", file.display())),
    }
}

pub struct Loaded {
    pub origin: PathBuf,
    pub base: PathBuf,
    pub manifest: Manifest,
}

#[derive(Default)]
struct Loader {
    local_edit: Option<(PathBuf, Manifest)>,
    fragments: Option<PathBuf>,
    active: Vec<PathBuf>,
    visited: BTreeSet<PathBuf>,
    manifests: Vec<Loaded>,
}

impl Loader {
    fn visit(&mut self, path: PathBuf) -> Result<()> {
        ensure!(
            !self.active.contains(&path),
            "circular include of {}",
            path.display()
        );
        if !self.visited.insert(path.clone()) {
            return Ok(());
        }
        ensure!(
            self.active.len() < 64,
            "include nesting limit reached at {}",
            path.display()
        );
        let manifest =
            if let Some((_, manifest)) = self.local_edit.take_if(|(file, _)| file == &path) {
                manifest
            } else {
                ensure!(
                    path.is_file() && !path.is_symlink(),
                    "expected regular manifest {}",
                    path.display()
                );
                read(&path)?
            };
        ensure!(
            manifest.schema_version.unwrap_or(1) == 1,
            "{}: unsupported schema_version",
            path.display()
        );
        let parent = path.parent().context("missing manifest parent")?;
        // A fragment has the same base even if it was explicitly included first.
        let base = if self.fragments.as_deref() == Some(parent) {
            parent.parent().context("missing config root")?
        } else {
            parent
        }
        .to_owned();
        self.active.push(path.clone());
        for pattern in &manifest.include {
            let origin = || format!("{} include {pattern:?}", path.display());
            let local = self
                .fragments
                .as_ref()
                .is_some_and(|dir| path == dir.with_file_name("config.local.toml"));
            if local && missing_profile(&base, pattern).with_context(origin)? {
                eprintln!(
                    "warning: {}: ignoring missing profile {pattern:?}",
                    path.display()
                );
                continue;
            }
            for child in includes(&base, pattern).with_context(origin)? {
                self.visit(child).with_context(origin)?;
            }
        }
        self.manifests.push(Loaded {
            origin: path,
            base: base.clone(),
            manifest,
        });
        // Keep the entry active so an implicit fragment cannot include it back.
        if self.active.len() == 1
            && let Some(dir) = &self.fragments
        {
            if dir.is_symlink() || dir.try_exists()? {
                for fragment in includes(&base, "conf.d/*.toml").context("loading conf.d")? {
                    self.visit(fragment)?;
                }
            }
            let local = base.join("config.local.toml");
            if self.local_edit.is_some() || local.is_symlink() || local.try_exists()? {
                self.visit(local)?;
            }
        }
        self.active.pop();
        Ok(())
    }
}

pub fn load(path: PathBuf) -> Result<Vec<Loaded>> {
    load_with_local(path, None)
}

pub fn load_with_local(path: PathBuf, local: Option<Manifest>) -> Result<Vec<Loaded>> {
    let mut loader = Loader {
        local_edit: local.map(|m| (path.with_file_name("config.local.toml"), m)),
        ..Loader::default()
    };
    if path.file_name().is_some_and(|n| n == "config.toml") {
        loader.fragments = Some(path.with_file_name("conf.d"));
    }
    loader.visit(path)?;
    Ok(loader.manifests)
}
