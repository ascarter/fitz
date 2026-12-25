use crate::{
    Scope,
    config::{self, FileSpec, relative, xdg},
    model::*,
    packages::Resolver,
};
use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    env, fs,
    os::unix::ffi::OsStrExt,
    path::{Component, Path, PathBuf},
};

#[derive(Default)]
pub struct Deployment {
    pub files: Vec<Mapping>,
    pub brew: Brew,
    pub dnf: Dnf,
    pub flatpak: Flatpaks,
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct Trust {
    brewfiles: BTreeMap<PathBuf, String>,
}

pub(crate) fn matches_arch(name: &str) -> Result<bool> {
    ensure!(
        matches!(name, "aarch64" | "x86_64"),
        "invalid architecture {name:?}"
    );
    Ok(name == env::consts::ARCH)
}

fn target(home: &Path, value: &str) -> Result<PathBuf> {
    let (key, rest) = value
        .split_once('/')
        .context("expected ~/path or XDG prefix")?;
    let base = match key {
        "~" => home.to_owned(),
        "${XDG_CONFIG_HOME}" => xdg(home, "XDG_CONFIG_HOME", ".config")?,
        "${XDG_DATA_HOME}" => xdg(home, "XDG_DATA_HOME", ".local/share")?,
        "${XDG_BIN_HOME}" => xdg(home, "XDG_BIN_HOME", ".local/bin")?,
        _ => bail!("unsupported path prefix {key:?}"),
    };
    ensure!(
        !rest.is_empty()
            && !rest.contains('\0')
            && Path::new(rest)
                .components()
                .all(|c| matches!(c,Component::Normal(n) if !n.eq_ignore_ascii_case(".git"))),
        "unsafe path {value:?}"
    );
    Ok(base.join(rest))
}

pub fn resolve(entry: PathBuf, platform: Platform, only: Option<Scope>) -> Result<Deployment> {
    let home = config::home()?;
    let trust_path = xdg(&home, "XDG_CONFIG_HOME", ".config")?.join("makeitso/trust.toml");
    let mut protected = vec![trust_path.clone()];
    let root = entry
        .parent()
        .context("missing configuration directory")?
        .to_owned();
    let mut packages = Resolver::default();
    let mut files = Vec::new();
    for (origin, manifest) in config::load(entry)? {
        protected.push(origin.clone());
        if only != Some(Scope::Files) {
            packages
                .add(
                    platform,
                    &origin,
                    manifest.packages,
                    manifest.brew,
                    manifest.dnf,
                    manifest.flatpak,
                )
                .with_context(|| format!("packages in {}", origin.display()))?;
        }
        if only != Some(Scope::Packages) {
            for (index, spec) in manifest.files.iter().enumerate() {
                if spec.platform.is_some_and(|p| p != platform)
                    || spec.arch.as_deref().map(matches_arch).transpose()? == Some(false)
                {
                    continue;
                }
                let location = origin.strip_prefix(&root).unwrap_or(&origin);
                let label = format!("{} files[{}]", location.display(), index + 1);
                let base = origin.parent().context("missing manifest parent")?;
                expand(&home, base, spec, &label, &mut files, &mut protected)
                    .with_context(|| label)?;
            }
        }
    }
    if !packages.brewfiles.is_empty() {
        let trust: Trust = if trust_path.try_exists()? {
            ensure!(
                trust_path.is_file() && trust_path.canonicalize()? == trust_path,
                "expected independent regular trust file {}",
                trust_path.display()
            );
            config::read(&trust_path)?
        } else {
            Trust::default()
        };
        for (origin, name) in packages.brewfiles {
            let path = relative(
                origin.parent().context("missing Brewfile parent")?,
                Path::new(&name),
            )
            .with_context(|| format!("{} Brewfile {name}", origin.display()))?;
            ensure!(
                path.is_file(),
                "expected regular Brewfile {}",
                path.display()
            );
            protected.push(path.clone());
            let pin = trust.brewfiles.get(&path).cloned().unwrap_or_default();
            packages.brew.brewfiles.insert(path, pin);
        }
    }
    // Preserve declaration order while coalescing exact duplicates in large trees.
    let mut seen = BTreeSet::new();
    files.retain(|m| seen.insert((m.target.clone(), m.source.clone(), m.mode)));
    check_destinations(&files, platform, &protected)?;
    Ok(Deployment {
        files,
        brew: packages.brew,
        dnf: packages.dnf,
        flatpak: packages.flatpak,
    })
}

fn expand(
    home: &Path,
    base: &Path,
    spec: &FileSpec,
    label: &str,
    files: &mut Vec<Mapping>,
    protected: &mut Vec<PathBuf>,
) -> Result<()> {
    let src = relative(base, Path::new(&spec.source))
        .with_context(|| format!("unsafe or missing source {:?}", spec.source))?;
    let dst = target(home, &spec.target)?;
    protected.push(src.clone());
    let mut add = |source: PathBuf, target: PathBuf, mode: Mode| {
        files.push(Mapping {
            source,
            target,
            mode,
            origin: label.to_string(),
        });
    };
    match spec.mode {
        Mode::Link | Mode::Copy => {
            ensure!(src.is_file(), "expected a regular file {}", src.display());
            add(src, dst, spec.mode);
        }
        Mode::LinkDirectory => {
            ensure!(src.is_dir(), "expected a directory {}", src.display());
            add(src, dst, spec.mode);
        }
        Mode::LinkFiles | Mode::CopyFiles | Mode::CopyFlat => {
            let mut entries = Vec::new();
            walk(&src, &mut entries)?;
            ensure!(
                !entries.is_empty(),
                "no deployable files under {}",
                src.display()
            );
            for path in entries {
                let dest = if spec.mode == Mode::CopyFlat {
                    dst.join(path.file_name().context("missing file name")?)
                } else {
                    dst.join(path.strip_prefix(&src)?)
                };
                let mode = if spec.mode == Mode::LinkFiles {
                    Mode::Link
                } else {
                    Mode::Copy
                };
                add(path, dest, mode);
            }
        }
    }
    Ok(())
}

// Include ordinary dotfiles. Do not follow symlinks or open special files.
fn walk(dir: &Path, files: &mut Vec<PathBuf>) -> Result<()> {
    let mut entries = fs::read_dir(dir)?.collect::<std::io::Result<Vec<_>>>()?;
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        let name = entry.file_name();
        if [".git", ".hg", ".svn", ".DS_Store", "Thumbs.db"]
            .iter()
            .any(|s| name.eq_ignore_ascii_case(s))
            || name.as_bytes().starts_with(b"._")
        {
            continue;
        }
        let kind = entry.file_type()?;
        if kind.is_dir() {
            walk(&entry.path(), files)?;
        } else if kind.is_file() {
            files.push(entry.path());
        } else {
            bail!(
                "unexpected symlink or special file {}",
                entry.path().display()
            )
        }
    }
    Ok(())
}

fn check_destinations(files: &[Mapping], platform: Platform, protected: &[PathBuf]) -> Result<()> {
    let normalize = |path: &Path| {
        if platform == Platform::Macos {
            match path.to_str() {
                Some(s) => PathBuf::from(s.to_lowercase()),
                None => PathBuf::from(path.as_os_str().to_ascii_lowercase()),
            }
        } else {
            path.to_owned()
        }
    };
    let inputs = protected
        .iter()
        .map(|p| normalize(p))
        .collect::<BTreeSet<_>>();
    let mut paths = BTreeMap::new();
    for f in files {
        let key = normalize(&f.target);
        for src in &inputs {
            ensure!(
                !key.starts_with(src) && !src.starts_with(&key),
                "{}: destination {} overlaps input {}",
                f.origin,
                f.target.display(),
                src.display()
            );
        }
        if let Some(other) = paths.insert(key, f) {
            bail!(
                "destination collision at {} ({} and {})",
                f.target.display(),
                f.origin,
                other.origin
            )
        }
    }
    for (path, f) in &paths {
        for ancestor in path.ancestors().skip(1) {
            if let Some(other) = paths.get(ancestor) {
                bail!(
                    "overlapping destinations {} and {} ({} and {})",
                    f.target.display(),
                    other.target.display(),
                    f.origin,
                    other.origin
                )
            }
        }
    }
    Ok(())
}
