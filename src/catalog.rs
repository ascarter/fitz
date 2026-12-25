use crate::{
    Scope,
    model::*,
    packages::{Packages, Sources},
};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    env,
    ffi::OsStr,
    fs,
    os::unix::ffi::OsStrExt,
    path::{Component, Path, PathBuf},
    process::Command,
};

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Host {
    schema_version: u32,
    profiles: Vec<String>,
    repository: Repository,
    #[serde(default)]
    adopt_identical: bool,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    trusted_brewfiles: BTreeMap<String, String>,
}
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Repository {
    path: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Profile {
    schema_version: u32,
    #[serde(default)]
    packages: Packages,
    #[serde(default)]
    sources: Sources,
    #[serde(default)]
    files: Vec<FileSpec>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FileSpec {
    mode: Mode,
    source: String,
    target: String,
    platform: Option<Platform>,
    arch: Option<String>,
}
pub struct Catalog {
    root: PathBuf,
    host: Host,
    paths: BTreeSet<PathBuf>,
    home: PathBuf,
}
#[derive(Default)]
pub struct Deployment {
    pub files: Vec<Mapping>,
    pub adopt: bool,
    pub brew: Brew,
    pub dnf: Dnf,
    pub flatpak: Flatpaks,
}

fn valid_relative(path: &Path) -> bool {
    !path.as_os_str().is_empty()
        && path
            .components()
            .all(|c| matches!(c,Component::Normal(n) if n!=".git"))
}
fn xdg(home: &Path, key: &str, fallback: &str) -> Result<PathBuf> {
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
fn expand(home: &Path, value: &str, repo: bool) -> Result<PathBuf> {
    if repo && Path::new(value).is_absolute() {
        ensure!(
            !Path::new(value)
                .components()
                .any(|c| c == Component::ParentDir),
            "invalid checkout path"
        );
        return Ok(value.into());
    }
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
        valid_relative(Path::new(rest)) && !rest.contains('\0'),
        "unsafe path {value:?}"
    );
    Ok(base.join(rest))
}
fn read<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T> {
    let text = fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    toml::from_str(&text).with_context(|| format!("parsing {}", path.display()))
}
fn git(root: &Path, args: &[&str]) -> Result<Vec<u8>> {
    let mut git = Command::new("git");
    for key in [
        "GIT_WORK_TREE",
        "GIT_DIR",
        "GIT_INDEX_FILE",
        "GIT_COMMON_DIR",
        "GIT_PREFIX",
    ] {
        git.env_remove(key);
    }
    let out = git
        .arg("-C")
        .arg(root)
        .args(args)
        .output()
        .context("running git")?;
    ensure!(
        out.status.success(),
        "git in {}: {}",
        root.display(),
        String::from_utf8_lossy(&out.stderr).trim()
    );
    Ok(out.stdout)
}
pub(crate) fn matches_arch(name: &str) -> Result<bool> {
    ensure!(
        matches!(name, "aarch64" | "x86_64"),
        "invalid architecture {name:?}"
    );
    Ok(name == env::consts::ARCH)
}
fn paths(path: Option<&Path>) -> Result<(PathBuf, PathBuf)> {
    let home = PathBuf::from(env::var_os("HOME").context("HOME is missing")?);
    ensure!(
        home.is_absolute()
            && home != Path::new("/")
            && !home.components().any(|c| c == Component::ParentDir),
        "invalid HOME"
    );
    let path = match path {
        Some(p) => p.to_owned(),
        None => xdg(&home, "XDG_CONFIG_HOME", ".config")?
            .join(env!("CARGO_PKG_NAME"))
            .join("config.toml"),
    };
    Ok((home, path))
}

pub fn init(path: Option<&Path>, repository: String, profiles: Vec<String>) -> Result<()> {
    use std::io::Write;
    let (home, path) = paths(path)?;
    let root = expand(&home, &repository, true)?;
    ensure!(
        root != Path::new("/") && !root.as_os_str().as_bytes().contains(&0),
        "invalid checkout path"
    );
    ensure!(!profiles.is_empty(), "select at least one profile");
    for name in &profiles {
        ensure!(identifier(name), "invalid profile {name:?}");
    }
    let settings = toml::to_string_pretty(&Host {
        schema_version: 1,
        profiles,
        repository: Repository { path: repository },
        adopt_identical: false,
        trusted_brewfiles: BTreeMap::new(),
    })?;
    let dir = path.parent().context("expected a config file path")?;
    let dir = if dir.as_os_str().is_empty() {
        Path::new(".")
    } else {
        dir
    };
    fs::create_dir_all(dir)?;
    let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
    tmp.write_all(settings.as_bytes())?;
    tmp.persist_noclobber(&path)
        .with_context(|| format!("cannot create {} without overwriting", path.display()))?;
    println!("Created {}", path.display());
    Ok(())
}

impl Catalog {
    pub fn load(path: Option<&Path>) -> Result<Self> {
        let (home, path) = paths(path)?;
        let host: Host = read(&path)?;
        ensure!(
            host.schema_version == 1,
            "{}: unsupported host schema_version",
            path.display()
        );
        let root = expand(&home, &host.repository.path, true)?;
        ensure!(
            root.canonicalize()
                .with_context(|| format!("checkout {}", root.display()))?
                == root,
            "checkout path must be a real directory without symlink components"
        );
        ensure!(
            git(&root, &["rev-parse", "--show-prefix"])? == b"\n",
            "expected the root of a Git checkout"
        );
        ensure!(
            git(&root, &["ls-files", "--unmerged", "-z"])?.is_empty(),
            "resolve unmerged checkout paths before deployment"
        );
        let raw = git(&root, &["ls-files", "--cached", "-z"])?;
        let paths = raw
            .split(|&x| x == 0)
            .filter(|s| !s.is_empty())
            .map(|s| PathBuf::from(OsStr::from_bytes(s)))
            .collect();
        Ok(Self {
            root,
            host,
            paths,
            home,
        })
    }
    pub fn names(&self) -> BTreeSet<String> {
        self.paths
            .iter()
            .filter(|p| {
                p.parent() == Some(Path::new("profiles"))
                    && p.extension() == Some(OsStr::new("toml"))
            })
            .filter_map(|p| p.file_stem()?.to_str())
            .filter(|s| crate::model::identifier(s))
            .map(String::from)
            .collect()
    }
    fn regular(&self, relative: &Path) -> Result<PathBuf> {
        ensure!(
            valid_relative(relative) && self.paths.contains(relative),
            "expected a tracked path: {}",
            relative.display()
        );
        let p = self.root.join(relative);
        ensure!(
            p.is_file() && p.canonicalize()? == p && !p.is_symlink(),
            "expected a regular source without symlinks: {}",
            p.display()
        );
        Ok(p)
    }
    pub fn resolve(
        &self,
        platform: Platform,
        names: &[String],
        only: Option<Scope>,
    ) -> Result<Deployment> {
        let selected = if names.is_empty() {
            &self.host.profiles
        } else {
            names
        };
        ensure!(!selected.is_empty(), "select at least one profile");
        let available = self.names();
        for n in selected {
            ensure!(
                available.contains(n),
                "unknown profile {n:?} (see profile list)"
            );
        }
        let mut d = Deployment {
            adopt: self.host.adopt_identical,
            ..Default::default()
        };
        let mut sources = BTreeMap::new();
        let mut seen = BTreeSet::new();
        for name in selected {
            if !seen.insert(name) {
                continue;
            }
            let relative = PathBuf::from(format!("profiles/{name}.toml"));
            let profile: Profile = read(&self.regular(&relative)?)?;
            let origin = relative.display().to_string();
            ensure!(
                profile.schema_version == 1,
                "{origin}: unsupported profile schema_version"
            );
            let mut applicable = false;
            if only != Some(Scope::Files) {
                match platform {
                    Platform::Macos => {
                        let packages = profile.packages;
                        applicable = !packages.brew.is_empty() || !packages.brewfiles.is_empty();
                        for (name, spec) in packages.brew {
                            let list = if spec.cask {
                                &mut d.brew.casks
                            } else {
                                &mut d.brew.formulae
                            };
                            if !list.contains(&name) {
                                list.push(name);
                            }
                        }
                        for file in packages.brewfiles {
                            let path = self
                                .regular(Path::new(&file))
                                .with_context(|| origin.clone())?;
                            d.brew.brewfiles.insert(
                                path,
                                self.host
                                    .trusted_brewfiles
                                    .get(&file)
                                    .cloned()
                                    .unwrap_or_default(),
                            );
                        }
                    }
                    Platform::Fedora => {
                        let (dnf, flatpak) = profile
                            .packages
                            .into_linux(profile.sources)
                            .with_context(|| origin.clone())?;
                        applicable = dnf != Dnf::default() || flatpak != Flatpaks::default();
                        merge_packages(&mut d, dnf, flatpak, &origin, &mut sources)?;
                    }
                }
            }
            if only != Some(Scope::Packages) {
                for (idx, file) in profile.files.into_iter().enumerate() {
                    if let Some(arch) = &file.arch
                        && !matches_arch(arch)?
                    {
                        continue;
                    }
                    if file.platform.is_some_and(|p| p != platform) {
                        continue;
                    }
                    applicable = true;
                    let label = format!("{origin} files[{}]", idx + 1);
                    self.expand_file(&file, &label, &mut d.files)
                        .with_context(|| label)?;
                }
            }
            if !applicable && only.is_none() {
                bail!("{origin}: no applicable declarations for this host")
            }
        }
        check_destinations(&d.files, platform, &self.root)?;
        Ok(d)
    }

    fn expand_file(&self, file: &FileSpec, origin: &str, files: &mut Vec<Mapping>) -> Result<()> {
        let rel = Path::new(&file.source);
        ensure!(valid_relative(rel), "unsafe source {:?}", file.source);
        let target = expand(&self.home, &file.target, false)?;
        ensure!(
            !target.starts_with(&self.root) && !self.root.starts_with(&target),
            "destination overlaps checkout: {}",
            target.display()
        );
        let mut add = |source: PathBuf, target: PathBuf, mode: Mode| {
            if !files
                .iter()
                .any(|f| f.target == target && f.source == source && f.mode == mode)
            {
                files.push(Mapping {
                    source,
                    target,
                    mode,
                    origin: origin.to_owned(),
                });
            }
        };
        match file.mode {
            Mode::Link | Mode::Copy => add(self.regular(rel)?, target, file.mode),
            _ => {
                let tree = self.root.join(rel);
                ensure!(
                    tree.is_dir() && tree.canonicalize()? == tree,
                    "expected real source directory {}",
                    tree.display()
                );
                let mut paths = self.paths.iter().filter(|p| p.starts_with(rel)).peekable();
                ensure!(
                    paths.peek().is_some(),
                    "no tracked files under {}",
                    tree.display()
                );
                if file.mode == Mode::LinkDirectory {
                    add(tree, target, Mode::LinkDirectory);
                } else {
                    for path in paths {
                        let child = path.strip_prefix(rel)?;
                        let (suffix, mode) = match file.mode {
                            Mode::CopyFlat => (
                                Path::new(child.file_name().context("empty filename")?),
                                Mode::Copy,
                            ),
                            Mode::CopyFiles => (child, Mode::Copy),
                            _ => (child, Mode::Link),
                        };
                        add(self.root.join(path), target.join(suffix), mode);
                    }
                }
            }
        }
        Ok(())
    }
}

fn check_destinations(files: &[Mapping], platform: Platform, root: &Path) -> Result<()> {
    let mut paths = BTreeMap::new();
    let normalize = |path: &Path| {
        let mut key = path.to_path_buf();
        if platform == Platform::Macos {
            key = match key.to_str() {
                Some(s) => PathBuf::from(s.to_lowercase()),
                None => PathBuf::from(key.as_os_str().to_ascii_lowercase()),
            };
        }
        key
    };
    let checkout = normalize(root);
    for f in files {
        let key = normalize(&f.target);
        ensure!(
            !key.starts_with(&checkout) && !checkout.starts_with(&key),
            "{}: destination overlaps checkout {}",
            f.origin,
            f.target.display()
        );
        if let Some(other) = paths.insert(key, f) {
            bail!(
                "destination collision at {} ({} and {})",
                f.target.display(),
                other.origin,
                f.origin
            )
        }
    }
    for (path, f) in &paths {
        for ancestor in path.ancestors().skip(1) {
            if let Some(other) = paths.get(ancestor) {
                bail!(
                    "overlapping destinations {} and {} ({} and {})",
                    other.target.display(),
                    f.target.display(),
                    other.origin,
                    f.origin
                )
            }
        }
    }
    Ok(())
}
fn extend_unique<T: Eq>(dst: &mut Vec<T>, src: Vec<T>) {
    for item in src {
        if !dst.contains(&item) {
            dst.push(item)
        }
    }
}
fn merge_packages(
    dst: &mut Deployment,
    dnf: Dnf,
    flatpak: Flatpaks,
    origin: &str,
    owners: &mut BTreeMap<String, String>,
) -> Result<()> {
    extend_unique(&mut dst.dnf.packages, dnf.packages);
    extend_unique(&mut dst.dnf.groups, dnf.groups);
    extend_unique(&mut dst.dnf.copr, dnf.copr);
    macro_rules! merge {
        ($provider:ident,$field:ident,$key:ident) => {
            for item in $provider.$field {
                let key = format!("{} {}", stringify!($field), item.$key);
                if let Some(other) = owners.get(&key) {
                    ensure!(
                        dst.$provider.$field.contains(&item),
                        "conflicting {key} in {other} and {origin}"
                    );
                } else {
                    owners.insert(key, origin.to_owned());
                    dst.$provider.$field.push(item);
                }
            }
        };
    }
    merge!(dnf, repos, id);
    merge!(dnf, rpms, name);
    merge!(flatpak, remotes, name);
    merge!(flatpak, apps, id);
    Ok(())
}
