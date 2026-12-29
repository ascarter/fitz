use serde::Deserialize;
use std::{collections::BTreeMap, path::PathBuf};

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum Platform {
    Macos,
    Fedora,
    Ubuntu,
    Debian,
    Raspbian,
}

#[derive(Debug, Clone, Copy, Eq, PartialEq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Os {
    Macos,
    Linux,
}

impl Platform {
    pub(crate) fn os(self) -> Os {
        match self {
            Self::Macos => Os::Macos,
            _ => Os::Linux,
        }
    }

    pub(crate) fn distro(self) -> Option<&'static str> {
        match self {
            Self::Macos => None,
            Self::Fedora => Some("fedora"),
            Self::Ubuntu => Some("ubuntu"),
            Self::Debian => Some("debian"),
            Self::Raspbian => Some("raspbian"),
        }
    }
}

#[derive(Debug, Clone, Copy, Eq, PartialEq, Ord, PartialOrd, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Mode {
    Link,
    LinkFiles,
    LinkDirectory,
    Copy,
    CopyFiles,
    CopyFlat,
}

/// Fully resolved paths. The catalog handles file tree expansion, collisions
/// and root validation. Writers recheck paths against filesystem changes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mapping {
    pub source: PathBuf,
    pub target: PathBuf,
    pub mode: Mode, // Link, LinkDirectory, Copy after expansion
    pub origin: String,
    pub font: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Brew {
    pub taps: BTreeMap<String, String>,
    pub formulae: Vec<String>,
    pub casks: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Dnf {
    pub packages: Vec<String>,
    pub groups: Vec<String>,
    pub repos: Vec<Repo>,
    pub copr: Vec<String>,
    pub rpms: Vec<Rpm>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Flatpaks {
    pub remotes: Vec<Remote>,
    pub apps: Vec<Flatpak>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Repo {
    pub id: String,
    pub url: String,
    pub expected_url: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SigningKey {
    pub url: String,
    pub fingerprint: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rpm {
    pub gpgkey: Option<SigningKey>,
    pub name: String,
    pub url: String,
    pub arch: String,
    pub sha256: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Remote {
    pub name: String,
    pub url: String,
    pub expected_url: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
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
