//! Decode profile declarations into the native operations for this host.
use crate::{catalog::matches_arch, model::*};
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    env::consts::ARCH,
};

#[derive(Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub struct Packages {
    pub brew: BTreeMap<String, BrewSpec>,
    pub brewfiles: Vec<String>,
    dnf: BTreeMap<String, DnfSpec>,
    flatpak: FlatpakSpec,
}

#[derive(Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub struct BrewSpec {
    pub cask: bool,
}

#[derive(Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub struct Sources {
    dnf: DnfSources,
}

#[derive(Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
struct DnfSources {
    repos: Vec<Repo>,
    copr: Vec<String>,
}

#[derive(Deserialize)]
#[serde(
    untagged,
    expecting = "expected DNF options (arch, url, sha256) or an array of architecture-specific options"
)]
enum DnfSpec {
    Single(Options),
    Variants(Vec<Options>),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Options {
    arch: Option<String>,
    url: Option<String>,
    sha256: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
struct FlatpakSpec {
    remotes: BTreeMap<String, RemoteSpec>,
    apps: BTreeMap<String, AppSpec>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RemoteSpec {
    url: String,
    repo_url: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AppSpec {
    remote: String,
}

impl DnfSpec {
    fn select(self, name: &str) -> Result<Option<Options>> {
        let variants = match self {
            Self::Single(entry) => vec![entry],
            Self::Variants(entries) => {
                ensure!(
                    !entries.is_empty() && entries.iter().all(|e| e.arch.is_some()),
                    "{name}: specify arch on each variant"
                );
                entries
            }
        };
        let mut seen = BTreeSet::new();
        let mut selected = None;
        for entry in variants {
            ensure!(
                entry.url.is_some() || entry.sha256.is_none(),
                "{name}: sha256 requires url"
            );
            if let Some(url) = &entry.url {
                ensure!(
                    !name.starts_with('@') && crate::source::https(url),
                    "{name}: expected HTTPS RPM URL for a package"
                );
            }
            if let Some(arch) = &entry.arch {
                ensure!(
                    seen.insert(arch.clone()),
                    "{name}: duplicate architecture {arch}"
                );
                if !matches_arch(arch)? {
                    continue;
                }
            }
            selected = Some(entry);
        }
        Ok(selected)
    }
}

impl Packages {
    pub fn into_linux(self, sources: Sources) -> Result<(Dnf, Flatpaks)> {
        let mut dnf = Dnf {
            repos: sources.dnf.repos,
            copr: sources.dnf.copr,
            ..Dnf::default()
        };
        for repo in &mut dnf.repos {
            repo.baseurl = repo.baseurl.replace("$basearch", ARCH);
        }
        for (name, spec) in self.dnf {
            let Some(options) = spec
                .select(&name)
                .with_context(|| format!("packages.dnf.{name}"))?
            else {
                continue;
            };
            if let Some(group) = name.strip_prefix('@') {
                dnf.groups.push(group.to_owned());
            } else if let Some(url) = options.url {
                dnf.rpms.push(Rpm {
                    name,
                    url,
                    arch: ARCH.to_owned(),
                    sha256: options.sha256,
                });
            } else {
                dnf.packages.push(name);
            }
        }
        let spec = self.flatpak;
        let flatpaks = Flatpaks {
            remotes: spec
                .remotes
                .into_iter()
                .map(|(name, r)| Remote {
                    name,
                    url: r.url,
                    repo_url: r.repo_url,
                })
                .collect(),
            apps: spec
                .apps
                .into_iter()
                .map(|(id, a)| Flatpak {
                    id,
                    remote: a.remote,
                })
                .collect(),
        };
        Ok((dnf, flatpaks))
    }
}
