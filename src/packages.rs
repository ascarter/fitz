//! Merge the applicable package and source declarations from each manifest.
//! Native managers own dependency resolution and select the unpinned version.
use crate::{catalog::matches_arch, model::*};
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use std::{
    collections::{BTreeMap, btree_map::Entry},
    env::consts::ARCH,
    path::{Path, PathBuf},
};

#[derive(Default, Deserialize)]
#[serde(transparent)]
pub struct Packages(BTreeMap<String, Spec>);

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct BrewConfig {
    packages: Packages,
    casks: Packages,
    sources: BTreeMap<String, Tap>,
    brewfiles: Vec<String>,
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DnfConfig {
    packages: Packages,
    sources: BTreeMap<String, DnfSource>,
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct FlatpakConfig {
    packages: Packages,
    sources: BTreeMap<String, Descriptor>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Tap {
    url: Option<String>,
}

#[derive(Deserialize)]
#[serde(
    untagged,
    deny_unknown_fields,
    expecting = "expected either { copr = ... } or { url = ..., expected_url = ... }"
)]
enum DnfSource {
    Copr { copr: String },
    Repo(Descriptor),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Descriptor {
    url: String,
    expected_url: Option<String>,
}

#[derive(Deserialize)]
#[serde(
    untagged,
    expecting = "expected a version string, a package options table or an array of package options"
)]
enum Spec {
    Version(String),
    Single(Options),
    Variants(Vec<Options>),
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct Options {
    version: Option<String>,
    manager: Option<Manager>,
    arch: Option<String>,
    name: Option<String>,
    cask: Option<bool>,
    remote: Option<String>,
    url: Option<String>,
    sha256: Option<String>,
}

#[derive(Deserialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum Manager {
    Brew,
    Dnf,
    Flatpak,
}

impl Manager {
    fn native(platform: Platform) -> Self {
        match platform {
            Platform::Macos => Self::Brew,
            Platform::Fedora => Self::Dnf,
        }
    }

    fn applies(self, platform: Platform) -> bool {
        match self {
            Self::Brew => platform == Platform::Macos,
            Self::Dnf | Self::Flatpak => platform == Platform::Fedora,
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
enum Request {
    Formula(String),
    Cask(String),
    Dnf(String),
    Rpm(Rpm),
    App(Flatpak),
    Tap(Option<String>),
    Copr(String),
    Repo(Repo),
    Remote(Remote),
}

impl Spec {
    fn select(
        self,
        platform: Platform,
        key: &str,
        section: Option<Manager>,
        cask: bool,
    ) -> Result<Option<Request>> {
        let variants = match self {
            Self::Version(version) => vec![Options {
                version: Some(version),
                ..Options::default()
            }],
            Self::Single(options) => vec![options],
            Self::Variants(entries) => entries,
        };
        ensure!(!variants.is_empty(), "empty package alternatives");
        let mut selected = None;
        let mut arches = Vec::new();
        for entry in variants {
            if let Some(version) = &entry.version {
                ensure!(
                    version == "latest",
                    "unsupported version {version:?}, expected \"latest\""
                );
            }
            let manager = entry
                .manager
                .or(section)
                .unwrap_or_else(|| Manager::native(platform));
            ensure!(
                section.is_none_or(|m| m == manager),
                "manager conflicts with section"
            );
            let arch_matches = entry
                .arch
                .as_deref()
                .map(matches_arch)
                .transpose()?
                .unwrap_or(true);
            if !manager.applies(platform) {
                continue;
            }
            // All managers that apply to this platform share one logical
            // package. An unfiltered entry overlaps every architecture.
            ensure!(
                arches.iter().all(|arch: &Option<String>| arch.is_some()
                    && entry.arch.is_some()
                    && arch != &entry.arch),
                "ambiguous package: overlapping alternatives"
            );
            arches.push(entry.arch.clone());
            if !arch_matches {
                continue;
            }
            selected = Some(entry.into_request(manager, key, cask)?);
        }
        Ok(selected)
    }
}

impl Options {
    fn into_request(self, manager: Manager, key: &str, cask: bool) -> Result<Request> {
        ensure!(
            self.cask.is_none() || manager == Manager::Brew,
            "cask requires Homebrew"
        );
        ensure!(
            !cask || self.cask != Some(false),
            "cask = false conflicts with brew.casks"
        );
        ensure!(
            self.remote.is_none() || manager == Manager::Flatpak,
            "remote requires Flatpak"
        );
        ensure!(
            self.url.is_none() || manager == Manager::Dnf,
            "RPM url requires DNF"
        );
        ensure!(
            self.sha256.is_none() || self.url.is_some(),
            "sha256 requires url"
        );
        let name = self.name.unwrap_or_else(|| key.to_owned());
        Ok(match manager {
            Manager::Brew if self.cask.unwrap_or(cask) => Request::Cask(name),
            Manager::Brew => Request::Formula(name),
            Manager::Dnf => match self.url {
                None => Request::Dnf(name),
                Some(url) => {
                    ensure!(!name.starts_with('@'), "a DNF group cannot have an RPM url");
                    Request::Rpm(Rpm {
                        name,
                        url,
                        arch: ARCH.into(),
                        sha256: self.sha256,
                    })
                }
            },
            Manager::Flatpak => Request::App(Flatpak {
                id: name,
                remote: self.remote.context("Flatpak requires a remote")?,
            }),
        })
    }
}

#[derive(Default)]
pub struct Resolver {
    pub brew: Brew,
    pub dnf: Dnf,
    pub flatpak: Flatpaks,
    pub brewfiles: Vec<(PathBuf, String)>,
    owners: BTreeMap<String, (Request, String)>,
}

impl Resolver {
    pub fn add(
        &mut self,
        platform: Platform,
        origin: &Path,
        packages: Packages,
        brew: BrewConfig,
        dnf: DnfConfig,
        flatpak: FlatpakConfig,
    ) -> Result<()> {
        for (table, manager, specs) in [
            ("packages", None, packages),
            ("brew.packages", Some(Manager::Brew), brew.packages),
            ("brew.casks", Some(Manager::Brew), brew.casks),
            ("dnf.packages", Some(Manager::Dnf), dnf.packages),
            ("flatpak.packages", Some(Manager::Flatpak), flatpak.packages),
        ] {
            for (key, spec) in specs.0 {
                let at = format!("{} [{table}] {key}", origin.display());
                let request = spec
                    .select(platform, &key, manager, table == "brew.casks")
                    .with_context(|| at.clone())?;
                if let Some(request) = request
                    && self.claim(format!("package {key}"), &request, &at)?
                {
                    self.record(&key, request, &at)?;
                }
            }
        }

        match platform {
            Platform::Macos => {
                for (name, tap) in brew.sources {
                    let at = format!("{} [brew.sources] {name}", origin.display());
                    self.record(&name.to_ascii_lowercase(), Request::Tap(tap.url), &at)?;
                }
                self.brewfiles.extend(
                    brew.brewfiles
                        .into_iter()
                        .map(|file| (origin.to_owned(), file)),
                );
            }
            Platform::Fedora => {
                for (id, source) in dnf.sources {
                    let at = format!("{} [dnf.sources] {id}", origin.display());
                    let request = match source {
                        DnfSource::Copr { copr } => Request::Copr(copr),
                        DnfSource::Repo(spec) => Request::Repo(Repo {
                            id: id.clone(),
                            url: spec.url,
                            expected_url: spec
                                .expected_url
                                .map(|url| url.replace("$basearch", ARCH)),
                        }),
                    };
                    self.record(&id, request, &at)?;
                }
                for (name, spec) in flatpak.sources {
                    let at = format!("{} [flatpak.sources] {name}", origin.display());
                    let remote = Remote {
                        name: name.clone(),
                        url: spec.url,
                        expected_url: spec.expected_url,
                    };
                    self.record(&name, Request::Remote(remote), &at)?;
                }
            }
        }
        Ok(())
    }

    fn record(&mut self, key: &str, request: Request, at: &str) -> Result<()> {
        // Check the native ID as well as the manifest key. Two aliases cannot
        // choose different RPM URLs or Flatpak remotes for the same package.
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

    #[derive(Default, Deserialize)]
    #[serde(default, deny_unknown_fields)]
    struct Input {
        packages: Packages,
        brew: BrewConfig,
        dnf: DnfConfig,
        flatpak: FlatpakConfig,
    }

    fn load(r: &mut Resolver, platform: Platform, origin: &str, input: &str) -> Result<()> {
        let m: Input = toml::from_str(input)?;
        r.add(
            platform,
            Path::new(origin),
            m.packages,
            m.brew,
            m.dnf,
            m.flatpak,
        )
    }

    #[test]
    fn shared_and_manager_specific_requests() {
        let input = r#"
            [packages]
            fzf = "latest"
            fd = [{manager = "brew"}, {manager = "dnf", name = "fd-find"}]
            signal = [
              {manager = "brew", cask = true},
              {manager = "flatpak", name = "org.signal.Signal", remote = "apps"},
            ]

            [brew]
            brewfiles = ["Brewfile"]
            [brew.sources]
            "Owner/Tap" = {}
            [brew.casks]
            editor = "latest"
            [brew.packages]
            fzf = {version = "latest"}

            [dnf.sources]
            editor = { copr = "author/editor" }
            vendor = { url = "https://example.test/repo", expected_url = "https://example.test/$basearch" }
            [dnf.packages]
            "@development-tools" = "latest"
            fzf = {}
            [flatpak.sources]
            apps = { url = "https://example.test/apps.flatpakrepo" }
        "#;
        let mut mac = Resolver::default();
        load(&mut mac, Macos, "base.toml", input).unwrap();
        assert_eq!(mac.brew.formulae, ["fd", "fzf"]);
        assert_eq!(mac.brew.casks, ["signal", "editor"]);
        assert_eq!(mac.brew.taps["owner/tap"], None);
        assert_eq!(
            mac.brewfiles,
            [(PathBuf::from("base.toml"), "Brewfile".to_owned())]
        );
        assert_eq!(mac.dnf, Dnf::default());
        assert_eq!(mac.flatpak, Flatpaks::default());

        let mut linux = Resolver::default();
        for path in ["base.toml", "other.toml"] {
            load(&mut linux, Fedora, path, input).unwrap();
        }
        assert_eq!(linux.brew, Brew::default());
        assert!(linux.brewfiles.is_empty());
        assert_eq!(linux.dnf.packages, ["fd-find", "fzf"]);
        assert_eq!(linux.dnf.groups, ["development-tools"]);
        assert_eq!(linux.dnf.copr, ["author/editor"]);
        assert_eq!(linux.dnf.repos.len(), 1);
        assert_eq!(
            linux.dnf.repos[0].expected_url,
            Some(format!("https://example.test/{ARCH}"))
        );
        assert_eq!(linux.flatpak.apps.len(), 1);
        assert_eq!(linux.flatpak.apps[0].id, "org.signal.Signal");
        assert_eq!(linux.flatpak.remotes[0].expected_url, None);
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
            [dnf.packages]
            foreign = {{ arch = "{other}" }}
            editor = [
              {{ arch = "{other}", name = "other" }},
              {{ arch = "{ARCH}", name = "native", url = "https://example.test/editor.rpm" }},
            ]
        "#
        );
        let mut linux = Resolver::default();
        load(&mut linux, Fedora, "arch.toml", &input).unwrap();
        assert!(linux.dnf.packages.is_empty());
        assert_eq!(linux.dnf.rpms.len(), 1);
        assert_eq!(linux.dnf.rpms[0].arch, ARCH);
        assert_eq!(linux.dnf.rpms[0].name, "native");
    }

    #[test]
    fn rejects_invalid_options_and_unsupported_versions_even_for_inactive_variants() {
        for input in [
            "[packages]\napp='1.0'",
            "[packages]\napp=[{manager='brew',version='*'},{manager='dnf'}]",
            "[packages]\napp={manager='dnf',cask=true}",
            "[packages]\napp={manager='dnf',remote='somewhere'}",
            "[packages]\napp={unknown=true}",
            "[packages]\napp=[{manager='dnf'},{manager='flatpak',remote='apps'}]",
            "[packages]\napp={manager='flatpak'}",
            "[dnf.packages]\napp={manager='brew'}",
            "[dnf.sources]\napp={copr='author/app',url='https://example.test'}",
        ] {
            assert!(
                load(&mut Resolver::default(), Fedora, "bad.toml", input).is_err(),
                "{input}"
            );
        }
    }

    #[test]
    fn conflicts_identify_both_origins_across_sections_and_aliases() {
        for (platform, first, second) in [
            (
                Macos,
                "[packages]\napp='latest'",
                "[brew.casks]\napp='latest'",
            ),
            (
                Fedora,
                "[packages]\napp='latest'",
                "[dnf.packages]\napp={name='other'}",
            ),
            (
                Fedora,
                "[packages]\napp='latest'",
                "[dnf.packages]\nalias={name='app',url='https://example.test/app.rpm'}",
            ),
            (
                Fedora,
                "[dnf.sources]\napp={copr='author/app'}",
                "[dnf.sources]\napp={url='https://example.test/app.repo'}",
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
