use crate::{
    config,
    model::{Mapping, Mode, Platform},
    process, source,
};
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use std::{
    collections::BTreeMap,
    fs::File,
    io::{self, Read},
    path::{Path, PathBuf},
};
use tempfile::TempDir;

#[derive(Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Font {
    source: String,
    sha256: Option<String>,
}

#[derive(Default)]
pub struct Fonts {
    families: BTreeMap<String, (PathBuf, Font)>,
    // Keep the extracted sources alive through post-deployment verification.
    staging: Vec<TempDir>,
}

impl Fonts {
    pub fn add(&mut self, family: String, base: &Path, spec: Font) -> Result<()> {
        ensure!(
            !family.trim().is_empty() && !family.contains(char::is_control),
            "invalid font family"
        );
        let value = (base.to_owned(), spec);
        if let Some(existing) = self.families.get(&family) {
            ensure!(
                existing == &value,
                "conflicting declarations for font {family}"
            );
        } else {
            self.families.insert(family, value);
        }
        Ok(())
    }

    pub fn resolve(
        &mut self,
        home: &Path,
        platform: Platform,
        files: &mut Vec<Mapping>,
        protected: &mut Vec<PathBuf>,
    ) -> Result<()> {
        if self.families.is_empty() {
            return Ok(());
        }
        let dest = match platform {
            Platform::Macos => home.join("Library/Fonts"),
            Platform::Fedora => config::xdg(home, "XDG_DATA_HOME", ".local/share")?.join("fonts"),
        };
        for (family, (base, spec)) in &self.families {
            let dir = tempfile::tempdir()?;
            let stage = dir.path().canonicalize()?;
            spec.unpack(base, &stage, &dest, family, files, protected)
                .with_context(|| format!("font {family} from {}", spec.source))?;
            self.staging.push(dir);
        }
        Ok(())
    }
}

impl Font {
    fn unpack(
        &self,
        base: &Path,
        stage: &Path,
        dest: &Path,
        family: &str,
        files: &mut Vec<Mapping>,
        protected: &mut Vec<PathBuf>,
    ) -> Result<()> {
        if let Some(hash) = &self.sha256 {
            ensure!(
                hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()),
                "invalid SHA-256"
            );
        }
        let path = if self.source.contains("://") {
            ensure!(
                source::https(&self.source) && self.sha256.is_some(),
                "remote fonts require HTTPS and sha256"
            );
            let path = stage.join("download.zip");
            source::fetch(&self.source, &path)?;
            path
        } else {
            let path = config::relative(base, Path::new(&self.source))?;
            ensure!(path.is_file(), "expected a ZIP file");
            protected.push(path.clone());
            path
        };
        if let Some(expected) = &self.sha256 {
            ensure!(
                process::digest(&path)?.eq_ignore_ascii_case(expected),
                "SHA-256 mismatch"
            );
        }
        let mut zip = zip::ZipArchive::new(File::open(path)?)?;
        // Indexed ZIP access otherwise collapses entries with identical names.
        zip.validate_header_consistency()?;
        let start = files.len();
        let mut remaining = 512 * 1024 * 1024_u64;
        for index in 0..zip.len() {
            let entry = zip.by_index(index)?;
            let member = entry.enclosed_name().context("unsafe ZIP path")?;
            ensure!(!entry.is_symlink(), "symlink in ZIP");
            if !entry.is_file() || member.starts_with("__MACOSX") {
                continue;
            }
            let Some(ext) = member.extension().and_then(|s| s.to_str()) else {
                continue;
            };
            if !["ttf", "otf", "ttc", "otc"]
                .iter()
                .any(|s| ext.eq_ignore_ascii_case(s))
            {
                continue;
            }
            let name = member
                .file_name()
                .and_then(|s| s.to_str())
                .context("invalid font filename")?;
            if name.starts_with("._") {
                continue;
            }
            ensure!(
                !name.contains(char::is_control) && !name.contains('\\'),
                "unsafe font filename"
            );
            let size = entry.size();
            ensure!(
                size > 0 && size <= remaining,
                "empty or oversized font {name}"
            );
            remaining -= size;
            // Never use archive paths to create directories or follow links.
            let source = stage.join(index.to_string());
            let mut out = File::create_new(&source)?;
            ensure!(
                io::copy(&mut entry.take(size + 1), &mut out)? == size,
                "invalid size for {name}"
            );
            files.push(Mapping {
                source,
                target: dest.join(name),
                mode: Mode::Copy,
                origin: format!("{family} ({})", self.source),
                font: true,
            });
        }
        ensure!(files.len() > start, "ZIP contains no supported fonts");
        Ok(())
    }
}
