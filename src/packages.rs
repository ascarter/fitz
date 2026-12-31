//! Resolve native package names and sources, coalescing equal requests across files.
use crate::{catalog::matches_arch, model::*};
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use std::{
    collections::{BTreeMap, BTreeSet, btree_map::Entry},
    env::consts::ARCH,
    path::Path,
};

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Packages {
    brew: BTreeMap<String, Spec<NativePackage>>,
    cask: BTreeMap<String, Spec<NativePackage>>,
    apt: BTreeMap<String, Spec<NativePackage>>,
    dnf: BTreeMap<String, Spec<DnfPackage>>,
    flatpak: BTreeMap<String, Spec<FlatpakPackage>>,
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Sources {
    brew: BTreeMap<String, Tap>,
    dnf: BTreeMap<String, DnfSource>,
    flatpak: BTreeMap<String, Descriptor>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Tap {
    url: String,
}

#[derive(Deserialize)]
#[serde(
    untagged,
    deny_unknown_fields,
    expecting = "expected { copr = ... } or a repository descriptor"
)]
enum DnfSource {
    Copr { copr: String },
    Url { url: String },
    File { file: String },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Descriptor {
    url: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum Version {
    Latest,
}

#[derive(Deserialize)]
#[serde(
    untagged,
    expecting = "expected 'latest', a package options table or architecture alternatives"
)]
enum Spec<T> {
    Version(Version),
    Single(T),
    Variants(Vec<T>),
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct NativePackage {
    #[serde(rename = "version")]
    _version: Option<Version>,
    arch: Option<String>,
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct DnfPackage {
    #[serde(rename = "version")]
    _version: Option<Version>,
    arch: Option<String>,
    url: Option<String>,
    sha256: Option<String>,
    gpgkey: Option<SigningKey>,
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct FlatpakPackage {
    #[serde(rename = "version")]
    _version: Option<Version>,
    arch: Option<String>,
    remote: Option<String>,
}

impl<T: Default> Spec<T> {
    fn select(self, arch: impl Fn(&T) -> Option<&str>) -> Result<Option<T>> {
        let entries = match self {
            Self::Version(Version::Latest) => return Ok(Some(T::default())),
            Self::Single(entry) => vec![entry],
            Self::Variants(entries) => entries,
        };
        ensure!(!entries.is_empty(), "empty architecture alternatives");
        let multiple = entries.len() > 1;
        let mut seen = BTreeSet::new();
        let mut selected = None;
        for entry in entries {
            let filter = arch(&entry);
            ensure!(
                !multiple || filter.is_some_and(|value| seen.insert(value.to_owned())),
                "overlapping architecture alternatives"
            );
            if filter.map(matches_arch).transpose()?.unwrap_or(true) {
                selected = Some(entry);
            }
        }
        Ok(selected)
    }
}

#[derive(Clone, PartialEq, Eq)]
enum Request {
    Formula(String),
    Cask(String),
    Dnf(String),
    Rpm(Rpm),
    App(Flatpak),
    Tap(String),
    Copr(String),
    Repo(Repo),
    Remote(Remote),
}

#[derive(Default)]
pub struct Resolver {
    pub brew: Brew,
    pub apt: BTreeSet<String>,
    pub dnf: Dnf,
    pub flatpak: Flatpaks,
    owners: BTreeMap<String, (Request, String)>,
}

impl Resolver {
    pub fn add(
        &mut self,
        platform: Platform,
        origin: &Path,
        root: &Path,
        packages: Packages,
        sources: Sources,
    ) -> Result<()> {
        let location = |table: &str, name: &str| format!("{} [{table}] {name}", origin.display());
        match platform {
            Platform::Macos => {
                for (table, specs, kind) in [
                    (
                        "packages.brew",
                        packages.brew,
                        Request::Formula as fn(String) -> Request,
                    ),
                    ("packages.cask", packages.cask, Request::Cask),
                ] {
                    for (name, spec) in specs {
                        let at = location(table, &name);
                        if spec
                            .select(|p| p.arch.as_deref())
                            .with_context(|| at.clone())?
                            .is_some()
                        {
                            self.record(&name, kind(name.clone()), &at)?;
                        }
                    }
                }
                for (name, tap) in sources.brew {
                    let at = location("sources.brew", &name);
                    ensure!(
                        crate::source::https(&tap.url),
                        "{at}: expected HTTPS tap URL"
                    );
                    self.record(&name.to_ascii_lowercase(), Request::Tap(tap.url), &at)?;
                }
            }
            Platform::Debian | Platform::Ubuntu | Platform::Raspbian => {
                for (name, spec) in packages.apt {
                    let at = location("packages.apt", &name);
                    crate::apt::validate(&name).with_context(|| at.clone())?;
                    if spec
                        .select(|p| p.arch.as_deref())
                        .with_context(|| at)?
                        .is_some()
                    {
                        self.apt.insert(name);
                    }
                }
            }
            Platform::Fedora => {
                for (name, spec) in packages.dnf {
                    let at = location("packages.dnf", &name);
                    let Some(pkg) = spec
                        .select(|p| p.arch.as_deref())
                        .with_context(|| at.clone())?
                    else {
                        continue;
                    };
                    ensure!(
                        pkg.sha256.is_none() || pkg.url.is_some(),
                        "{at}: sha256 requires url"
                    );
                    ensure!(
                        pkg.gpgkey.is_none() || pkg.url.is_some(),
                        "{at}: gpgkey requires an RPM url"
                    );
                    let request = if let Some(url) = pkg.url {
                        ensure!(
                            !name.starts_with('@'),
                            "{at}: a DNF group cannot have an RPM url"
                        );
                        Request::Rpm(Rpm {
                            name: name.clone(),
                            url,
                            arch: ARCH.into(),
                            sha256: pkg.sha256,
                            gpgkey: pkg.gpgkey,
                        })
                    } else {
                        Request::Dnf(name.clone())
                    };
                    self.record(&name, request, &at)?;
                }
                for (name, spec) in packages.flatpak {
                    let at = location("packages.flatpak", &name);
                    let Some(pkg) = spec
                        .select(|p| p.arch.as_deref())
                        .with_context(|| at.clone())?
                    else {
                        continue;
                    };
                    let remote = pkg
                        .remote
                        .with_context(|| format!("{at}: Flatpak requires a remote"))?;
                    self.record(
                        &name,
                        Request::App(Flatpak {
                            id: name.clone(),
                            remote,
                        }),
                        &at,
                    )?;
                }
                for (id, source) in sources.dnf {
                    let at = location("sources.dnf", &id);
                    let request = match source {
                        DnfSource::Copr { copr } => Request::Copr(copr),
                        DnfSource::Url { url } => Request::Repo(Repo {
                            id: id.clone(),
                            source: RepoSource::Url(url),
                        }),
                        DnfSource::File { file } => {
                            let path = crate::config::relative(root, Path::new(&file))
                                .with_context(|| at.clone())?;
                            ensure!(
                                path.is_file(),
                                "{at}: expected regular repository file {file}"
                            );
                            Request::Repo(Repo {
                                id: id.clone(),
                                source: RepoSource::File(path),
                            })
                        }
                    };
                    self.record(&id, request, &at)?;
                }
                for (name, spec) in sources.flatpak {
                    let at = location("sources.flatpak", &name);
                    let remote = Remote {
                        name: name.clone(),
                        url: spec.url,
                    };
                    self.record(&name, Request::Remote(remote), &at)?;
                }
            }
        }
        Ok(())
    }

    fn record(&mut self, key: &str, request: Request, at: &str) -> Result<()> {
        let native = match &request {
            Request::Formula(name) | Request::Cask(name) => format!("brew package {name}"),
            Request::Dnf(name) => format!("dnf package {name}"),
            Request::Rpm(rpm) => format!("dnf package {}", rpm.name),
            Request::App(app) => format!("flatpak package {}", app.id),
            Request::Tap(_) => format!("brew source {key}"),
            Request::Copr(_) | Request::Repo(_) => format!("dnf source {key}"),
            Request::Remote(_) => format!("flatpak source {key}"),
        };
        if !self.claim(native, &request, at)? {
            return Ok(());
        }
        match request {
            Request::Formula(name) => self.brew.formulae.push(name),
            Request::Cask(name) => self.brew.casks.push(name),
            Request::Dnf(name) => match name.strip_prefix('@') {
                Some(group) => self.dnf.groups.push(group.into()),
                None => self.dnf.packages.push(name),
            },
            Request::Rpm(rpm) => self.dnf.rpms.push(rpm),
            Request::App(app) => self.flatpak.apps.push(app),
            Request::Tap(url) => {
                self.brew.taps.insert(key.into(), url);
            }
            Request::Copr(project) => {
                if !self.dnf.copr.contains(&project) {
                    self.dnf.copr.push(project);
                }
            }
            Request::Repo(repo) => self.dnf.repos.push(repo),
            Request::Remote(remote) => self.flatpak.remotes.push(remote),
        }
        Ok(())
    }

    fn claim(&mut self, key: String, request: &Request, at: &str) -> Result<bool> {
        match self.owners.entry(key) {
            Entry::Vacant(entry) => {
                entry.insert((request.clone(), at.to_owned()));
                Ok(true)
            }
            Entry::Occupied(entry) => {
                let (other, first) = entry.get();
                ensure!(
                    other == request,
                    "conflicting {} in {first} and {at}",
                    entry.key()
                );
                Ok(false)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Platform::{Fedora, Macos};

    fn load(r: &mut Resolver, platform: Platform, origin: &str, input: &str) -> Result<()> {
        let m: crate::config::Manifest = toml::from_str(input)?;
        r.add(
            platform,
            Path::new(origin),
            Path::new("."),
            m.packages,
            m.sources,
        )
    }

    #[test]
    fn native_sections_select_and_deduplicate() {
        let input = r#"
            [packages.brew]
            fd = "latest"
            fzf = {version = "latest"}
            [packages.cask]
            signal = "latest"
            [sources.brew]
            "Owner/Tap" = {url="https://example.test/tap.git"}
            [packages.dnf]
            fd-find = "latest"
            fzf = {}
            "@development-tools" = "latest"
            [sources.dnf]
            editor = { copr = "author/editor" }
            vendor = { url = "https://example.test/repo" }
            [packages.flatpak]
            "org.signal.Signal" = {remote = "apps"}
            [sources.flatpak]
            apps = { url = "https://example.test/apps.flatpakrepo" }
        "#;
        let mut mac = Resolver::default();
        let mut linux = Resolver::default();
        for path in ["base.toml", "other.toml"] {
            load(&mut mac, Macos, path, input).unwrap();
            load(&mut linux, Fedora, path, input).unwrap();
        }
        assert_eq!(mac.brew.formulae, ["fd", "fzf"]);
        assert_eq!(mac.brew.casks, ["signal"]);
        assert_eq!(mac.brew.taps["owner/tap"], "https://example.test/tap.git");
        assert_eq!(mac.dnf, Dnf::default());
        assert_eq!(mac.flatpak, Flatpaks::default());
        assert_eq!(linux.brew, Brew::default());
        assert_eq!(linux.dnf.packages, ["fd-find", "fzf"]);
        assert_eq!(linux.dnf.groups, ["development-tools"]);
        assert_eq!(linux.dnf.copr, ["author/editor"]);
        assert_eq!(linux.dnf.repos.len(), 1);
        assert_eq!(linux.flatpak.apps.len(), 1);
        assert_eq!(linux.flatpak.apps[0].id, "org.signal.Signal");
    }

    #[test]
    fn resolves_only_the_native_architecture() {
        let other = if ARCH == "aarch64" {
            "x86_64"
        } else {
            "aarch64"
        };
        let input = format!(
            r#"
            [packages.brew]
            tool = {{ arch = "{other}" }}
            [packages.cask]
            gui = {{ arch = "{ARCH}" }}
            [packages.dnf]
            foreign = {{ arch = "{other}" }}
            editor = [
              {{ arch = "{other}" }},
              {{ arch = "{ARCH}", url = "https://example.test/editor.rpm" }},
            ]
            [packages.flatpak]
            app = {{ arch = "{other}", remote="apps" }}
        "#
        );
        let mut linux = Resolver::default();
        load(&mut linux, Fedora, "arch.toml", &input).unwrap();
        assert!(linux.dnf.packages.is_empty() && linux.flatpak.apps.is_empty());
        assert_eq!(linux.dnf.rpms.len(), 1);
        assert_eq!(linux.dnf.rpms[0].name, "editor");
        assert_eq!(linux.dnf.rpms[0].arch, ARCH);
        let mut mac = Resolver::default();
        load(&mut mac, Macos, "arch.toml", &input).unwrap();
        assert!(mac.brew.formulae.is_empty());
        assert_eq!(mac.brew.casks, ["gui"]);
    }

    #[test]
    fn rejects_legacy_syntax_and_wrong_manager_options() {
        for input in [
            "[packages]\napp='latest'",
            "[packages]\napp=[{manager='brew'},{manager='dnf'}]",
            "[brew.packages]\napp='latest'",
            "[brew.casks]\napp='latest'",
            "[dnf.sources]\napp={copr='author/app'}",
            "[packages.brew]\napp={cask=true}",
            "[packages.cask]\napp={cask=false}",
            "[packages.dnf]\napp={manager='dnf'}",
            "[packages.dnf]\napp={name='other'}",
            "[packages.dnf]\napp={remote='somewhere'}",
            "[packages.dnf]\napp={version='2'}",
            "[packages.flatpak]\napp={url='https://example.org'}",
            "[sources.cask]\napp={}",
            "[sources.brew]\n'owner/tap'={}",
            "[sources.dnf]\napp={copr='author/app',url='https://example.test'}",
        ] {
            assert!(
                toml::from_str::<crate::config::Manifest>(input).is_err(),
                "{input}"
            );
        }
        for (platform, input) in [
            (
                Macos,
                "[sources.brew]\n'owner/tap'={url='http://example.org'}",
            ),
            (Fedora, "[packages.flatpak]\napp='latest'"),
            (
                Fedora,
                "[packages.dnf]\n'@apps'={url='https://example.org'}",
            ),
        ] {
            assert!(
                load(&mut Resolver::default(), platform, "bad.toml", input).is_err(),
                "{input}"
            );
        }
    }

    #[test]
    fn conflicts_identify_both_origins() {
        for (platform, first, second) in [
            (
                Macos,
                "[packages.brew]\napp='latest'",
                "[packages.cask]\napp='latest'",
            ),
            (
                Macos,
                "[sources.brew]\n'a/b'={url='https://a.test'}",
                "[sources.brew]\n'A/B'={url='https://b.test'}",
            ),
            (
                Fedora,
                "[packages.dnf]\napp='latest'",
                "[packages.dnf]\napp={url='https://example.test/app.rpm'}",
            ),
            (
                Fedora,
                "[packages.flatpak]\napp={remote='one'}",
                "[packages.flatpak]\napp={remote='two'}",
            ),
            (
                Fedora,
                "[sources.dnf]\napp={copr='author/app'}",
                "[sources.dnf]\napp={url='https://example.test/app.repo'}",
            ),
        ] {
            let mut r = Resolver::default();
            load(&mut r, platform, "one.toml", first).unwrap();
            let error = load(&mut r, platform, "two.toml", second)
                .unwrap_err()
                .to_string();
            assert!(
                error.contains("one.toml") && error.contains("two.toml"),
                "{error}"
            );
        }
    }
}
