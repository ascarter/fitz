use crate::{
    Scope,
    config::{self, FileSpec, relative, xdg},
    model::*,
    packages::Resolver,
};
use anyhow::{Context, Result, bail, ensure};
use std::{
    collections::{BTreeMap, BTreeSet},
    env, fs,
    os::unix::ffi::OsStrExt,
    path::{Component, Path, PathBuf},
};

#[derive(Default)]
pub struct Deployment {
    pub completions: crate::completions::Completions,
    pub installers: crate::installers::Installers,
    pub files: Vec<Mapping>,
    pub link_dirs: BTreeSet<(PathBuf, PathBuf)>,
    _fonts: crate::fonts::Fonts,
    pub brew: Brew,
    pub apt: Vec<String>,
    pub dnf: Dnf,
    pub flatpak: Flatpaks,
}

pub(crate) fn matches_arch(name: &str) -> Result<bool> {
    ensure!(
        matches!(name, "aarch64" | "x86_64"),
        "invalid architecture {name:?}"
    );
    Ok(name == env::consts::ARCH)
}

pub fn matches_host(
    platform: Platform,
    os: Option<Os>,
    distro: &Option<String>,
    arch: &Option<String>,
) -> Result<bool> {
    if let Some(id) = distro {
        ensure!(os != Some(Os::Macos), "distro requires Linux");
        ensure!(
            !id.is_empty()
                && id
                    .bytes()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || b"._-".contains(&c)),
            "invalid distro ID {id:?}"
        );
    }
    let arch_matches = arch
        .as_deref()
        .map(matches_arch)
        .transpose()?
        .unwrap_or(true);
    Ok(arch_matches
        && os.is_none_or(|os| os == platform.os())
        && distro
            .as_deref()
            .is_none_or(|id| Some(id) == platform.distro()))
}

pub fn target(home: &Path, value: &str, mode: Mode) -> Result<PathBuf> {
    let (key, rest) = value.split_once('/').unwrap_or((value, ""));
    let base = match key {
        "~" => home.to_owned(),
        "${XDG_CONFIG_HOME}" => xdg(home, "XDG_CONFIG_HOME", ".config")?,
        "${XDG_DATA_HOME}" => xdg(home, "XDG_DATA_HOME", ".local/share")?,
        "${XDG_BIN_HOME}" => xdg(home, "XDG_BIN_HOME", ".local/bin")?,
        _ => bail!("unsupported path prefix {key:?}"),
    };
    if rest.is_empty() && matches!(mode, Mode::LinkFiles | Mode::CopyFiles | Mode::CopyFlat) {
        ensure!(base != Path::new("/"), "refusing filesystem root as target");
        return Ok(base);
    }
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
    let mut protected = Vec::new();
    let root = entry
        .parent()
        .context("missing configuration directory")?
        .to_owned();
    let mut completions = crate::completions::Completions::default();
    let mut installers = crate::installers::Installers::new();
    let mut fonts = crate::fonts::Fonts::default();
    let mut packages = Resolver::default();
    let mut files = Vec::new();
    let mut link_dirs = BTreeSet::new();
    for config::Loaded { origin, manifest } in config::load(entry.clone())? {
        protected.push(origin.clone());
        if matches!(only, None | Some(Scope::Completions)) {
            completions.add(&home, platform, &origin, manifest.completions)?;
        }
        if matches!(only, None | Some(Scope::Packages)) {
            packages
                .add(
                    platform,
                    &origin,
                    &root,
                    manifest.packages,
                    manifest.sources,
                )
                .with_context(|| format!("packages in {}", origin.display()))?;
        }
        if matches!(only, None | Some(Scope::Installers)) {
            for (name, spec) in manifest.installers {
                crate::installers::add(&mut installers, &home, platform, &name, spec)
                    .with_context(|| format!("installer {name} in {}", origin.display()))?;
            }
        }
        if matches!(only, None | Some(Scope::Fonts)) {
            for (family, spec) in manifest.fonts {
                fonts
                    .add(family, &root, spec)
                    .with_context(|| format!("fonts in {}", origin.display()))?;
            }
        }
        if matches!(only, None | Some(Scope::Files)) {
            for (index, spec) in manifest.files.iter().enumerate() {
                let location = origin.strip_prefix(&root).unwrap_or(&origin);
                let label = format!("{} files[{}]", location.display(), index + 1);
                if !matches_host(platform, spec.os, &spec.distro, &spec.arch)
                    .with_context(|| label.clone())?
                {
                    continue;
                }
                expand(
                    &home,
                    &root,
                    spec,
                    &label,
                    &mut files,
                    &mut protected,
                    &mut link_dirs,
                )
                .with_context(|| label)?;
            }
        }
    }
    // Preserve declaration order while coalescing exact duplicates in large trees.
    let mut seen = BTreeSet::new();
    files.retain(|m| seen.insert((m.target.clone(), m.source.clone(), m.mode)));
    fonts.resolve(&home, platform, &mut files, &mut protected)?;
    if matches!(only, None | Some(Scope::Completions)) {
        completions.resolve(&home, &entry, &installers)?;
    }
    for target in completions.targets() {
        ensure!(
            !protected
                .iter()
                .any(|p| target.starts_with(p) || p.starts_with(target)),
            "completion target overlaps configuration input {}",
            target.display()
        );
        protected.push(target.clone());
    }
    check_destinations(&files, platform, &protected)?;
    Ok(Deployment {
        completions,
        installers,
        _fonts: fonts,
        link_dirs,
        files,
        brew: packages.brew,
        apt: packages.apt.into_iter().collect(),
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
    link_dirs: &mut BTreeSet<(PathBuf, PathBuf)>,
) -> Result<()> {
    let src = relative(base, Path::new(&spec.source))
        .with_context(|| format!("unsafe or missing source {:?}", spec.source))?;
    let dst = target(home, &spec.target, spec.mode)?;
    protected.push(src.clone());
    let mut add = |source: PathBuf, target: PathBuf, mode: Mode| {
        files.push(Mapping {
            source,
            target,
            mode,
            origin: label.to_string(),
            font: false,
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
            walk(&src, &mut entries, &mut |dir| {
                if spec.mode == Mode::LinkFiles {
                    link_dirs.insert((dir.to_owned(), dst.join(dir.strip_prefix(&src)?)));
                }
                Ok(())
            })?;
            ensure!(
                spec.mode == Mode::LinkFiles || !entries.is_empty(),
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
pub(crate) fn ignored(name: &std::ffi::OsStr) -> bool {
    [".git", ".hg", ".svn", ".DS_Store", "Thumbs.db"]
        .iter()
        .any(|s| name.eq_ignore_ascii_case(s))
        || name.as_bytes().starts_with(b"._")
}

fn walk(
    dir: &Path,
    files: &mut Vec<PathBuf>,
    visit: &mut impl FnMut(&Path) -> Result<()>,
) -> Result<()> {
    visit(dir)?;
    let mut entries = fs::read_dir(dir)?.collect::<std::io::Result<Vec<_>>>()?;
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        let name = entry.file_name();
        if ignored(&name) {
            continue;
        }
        let kind = entry.file_type()?;
        if kind.is_dir() {
            walk(&entry.path(), files, visit)?;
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
