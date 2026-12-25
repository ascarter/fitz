use serde::Deserialize;
use std::{collections::BTreeMap, path::PathBuf};

#[derive(Debug, Clone, Copy, Eq, PartialEq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Platform {
    Macos,
    Fedora,
}

#[derive(Debug, Clone, Copy, Eq, PartialEq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Mode {
    Link,
    LinkFiles,
    LinkDirectory,
    Copy,
    CopyFiles,
    CopyFlat,
}

/// Fully resolved paths. The catalog handles tracked tree expansion, collisions
/// and root validation. Writers recheck paths against filesystem changes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mapping {
    pub source: PathBuf,
    pub target: PathBuf,
    pub mode: Mode, // Link, LinkDirectory, Copy after expansion
    pub origin: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Brew {
    pub formulae: Vec<String>,
    pub casks: Vec<String>,
    /// Absolute tracked file => SHA256 hex from host settings (empty if untrusted).
    pub brewfiles: BTreeMap<PathBuf, String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Fedora {
    pub packages: Vec<String>,
    pub packages_by_arch: BTreeMap<String, Vec<String>>,
    pub groups: Vec<String>,
    pub repos: Vec<Repo>,
    pub copr: Vec<String>,
    pub rpms: Vec<Rpm>,
    pub remotes: Vec<Remote>,
    pub flatpaks: Vec<Flatpak>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Repo {
    pub id: String,
    pub url: String,
    pub baseurl: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rpm {
    pub name: String,
    pub url: String,
    pub arch: String,
    pub sha256: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Remote {
    pub name: String,
    pub url: String,
    pub repo_url: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Flatpak {
    pub remote: String,
    pub id: String,
}

#[derive(Clone, Debug, Default)]
pub struct Report {
    pub changes: Vec<String>,
    pub blockers: Vec<String>,
    pub satisfied: Vec<String>,
}
impl Report {
    pub fn merge(&mut self, other: Self) {
        self.changes.extend(other.changes);
        self.blockers.extend(other.blockers);
        self.satisfied.extend(other.satisfied);
    }
    pub fn clean(&self) -> bool {
        self.changes.is_empty() && self.blockers.is_empty()
    }
}
pub fn identifier(s: &str) -> bool {
    s.starts_with(|c: char| c.is_ascii_alphanumeric())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._+-".contains(&b))
}
