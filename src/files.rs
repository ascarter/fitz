use crate::model::{Mapping, Mode, Report};
use anyhow::{Context, Result, bail, ensure};
use rustix::{
    fd::OwnedFd,
    fs::{self as at, AtFlags, Mode as Perm, OFlags, RenameFlags},
    io::Errno,
};
use std::{
    collections::BTreeSet,
    ffi::OsStr,
    fs::{self, File},
    io::{ErrorKind, Read},
    os::unix::ffi::OsStrExt,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    process::Command,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum State {
    Correct,
    Missing,
    Adopt(u64, u64),
}

fn source(m: &Mapping) -> Result<fs::Metadata> {
    let meta = fs::symlink_metadata(&m.source)
        .with_context(|| format!("source {}", m.source.display()))?;
    ensure!(
        m.source.canonicalize()? == m.source
            && !meta.is_symlink()
            && if m.mode == Mode::LinkDirectory {
                meta.is_dir()
            } else {
                meta.is_file()
            },
        "wrong source type or symlink {}",
        m.source.display()
    );
    Ok(meta)
}

fn equal(mut a: File, mut b: File) -> Result<bool> {
    if a.metadata()?.len() != b.metadata()?.len() {
        return Ok(false);
    }
    let (mut left, mut right) = ([0u8; 16384], [0u8; 16384]);
    loop {
        let n = a.read(&mut left)?;
        if n == 0 {
            return Ok(b.read(&mut right)? == 0);
        }
        b.read_exact(&mut right[..n])?;
        if left[..n] != right[..n] {
            return Ok(false);
        }
    }
}

fn conflict(m: &Mapping, diff: bool) -> Result<State> {
    if diff && !m.font {
        let out = Command::new("diff")
            .arg("-u")
            .arg(&m.target)
            .arg(&m.source)
            .output()?;
        if out.status.code() == Some(1) && out.stdout.starts_with(b"---") {
            bail!(
                "different contents\n{}",
                String::from_utf8_lossy(&out.stdout).trim_end()
            );
        }
    }
    bail!("different contents")
}

fn state(m: &Mapping, diff: bool) -> Result<State> {
    let src = source(m)?;
    let parent = m.target.parent().context("missing parent")?;
    for ancestor in parent.ancestors() {
        match fs::symlink_metadata(ancestor) {
            Ok(meta) => ensure!(meta.is_dir(), "unsafe parent {}", ancestor.display()),
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
    }
    let dest = match fs::symlink_metadata(&m.target) {
        Ok(v) => v,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(State::Missing),
        Err(e) => return Err(e.into()),
    };
    if dest.is_symlink() {
        let link = fs::read_link(&m.target)?;
        ensure!(
            m.mode != Mode::Copy && link == m.source,
            "unexpected symlink to {}",
            link.display()
        );
        return Ok(State::Correct);
    }
    ensure!(
        dest.is_file() && src.is_file(),
        "incompatible existing path"
    );
    if !equal(File::open(&m.source)?, File::open(&m.target)?)? {
        return conflict(m, diff);
    }
    if m.mode == Mode::Copy {
        return Ok(State::Correct);
    }
    ensure!(
        dest.nlink() == 1 && (src.dev(), src.ino()) != (dest.dev(), dest.ino()),
        "cannot adopt a hard link or the source itself"
    );
    Ok(State::Adopt(dest.dev(), dest.ino()))
}

pub fn inspect(files: &[Mapping], diff: bool) -> (Report, Vec<State>) {
    let mut states = Vec::new();
    let mut report = Report::default();
    let home = std::env::var_os("HOME").map(std::path::PathBuf::from);
    let display = |p: &Path| match home.as_deref().and_then(|h| p.strip_prefix(h).ok()) {
        Some(relative) => format!("~/{}", relative.display()),
        None => p.display().to_string(),
    };
    for m in files {
        let item = if m.font {
            format!("{} ← {}", display(&m.target), m.origin)
        } else {
            format!(
                "{} ← {} ({})",
                display(&m.target),
                display(&m.source),
                m.origin
            )
        };
        let check = state(m, diff);
        if let Ok(s) = &check {
            states.push(*s)
        }
        match check {
            Ok(State::Correct) => report.satisfied.push(item),
            Ok(State::Missing) => report.changes.push(format!(
                "{:8} {item}",
                if m.font {
                    "font"
                } else if m.mode == Mode::Copy {
                    "copy"
                } else {
                    "link"
                }
            )),
            Ok(State::Adopt(..)) => report.changes.push(format!("adopt    {item}")),
            Err(e) => report.blockers.push(format!("{item}: {e:#}")),
        }
    }
    (report, states)
}

// Inspect just the matching destination directory for each source directory.
// A rule targeting ~ must not trigger a recursive search of the user's home.
type Links = BTreeSet<(PathBuf, PathBuf)>;

fn absent(source: &Path) -> Result<bool> {
    match fs::symlink_metadata(source) {
        Ok(_) => Ok(false),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(true),
        Err(e) => Err(e).with_context(|| format!("checking {}", source.display())),
    }
}

pub fn stale_links(dirs: &Links) -> Result<Links> {
    let mut links = Links::new();
    for (src, dst) in dirs {
        let Some(dir) =
            directory(dst, false).with_context(|| format!("checking {}", dst.display()))?
        else {
            continue;
        };
        for item in at::Dir::read_from(&dir)? {
            let item = item?;
            let name = OsStr::from_bytes(item.file_name().to_bytes());
            if name == "." || name == ".." || crate::catalog::ignored(name) {
                continue;
            }
            if !matches!(
                item.file_type(),
                at::FileType::Symlink | at::FileType::Unknown
            ) {
                continue;
            }
            let link = match at::readlinkat(&dir, name, Vec::new()) {
                Ok(link) => link,
                Err(Errno::INVAL | Errno::NOENT) => continue,
                Err(e) => {
                    return Err(e).with_context(|| format!("reading {}", dst.join(name).display()));
                }
            };
            let source = src.join(name);
            if link.as_bytes() == source.as_os_str().as_bytes() && absent(&source)? {
                links.insert((dst.join(name), source));
            }
        }
    }
    Ok(links)
}

pub fn warn_stale(links: &Links) {
    for (target, source) in links {
        eprintln!(
            "warning: dangling link {} -> {}",
            target.display(),
            source.display()
        );
    }
    if !links.is_empty() {
        eprintln!(
            "Review these links. Run fitz apply --only files --prune with the same configuration to remove them."
        );
    }
}

pub fn prune(links: &Links) -> Result<()> {
    for (target, source) in links {
        prune_link(target, source).with_context(|| format!("pruning {}", target.display()))?;
        println!("pruned   {}", target.display());
    }
    Ok(())
}

fn prune_link(target: &Path, source: &Path) -> Result<()> {
    let parent = target.parent().context("invalid destination")?;
    let name = target.file_name().context("missing filename")?;
    let dir = directory(parent, false)?.context("destination directory disappeared")?;
    let expected = source.as_os_str().as_bytes();
    ensure!(
        at::readlinkat(&dir, name, Vec::new())?.as_bytes() == expected,
        "link changed after inspection"
    );
    // Move the entry into a private directory before deciding whether it is
    // safe to unlink. A replacement racing the move must survive.
    let stage = Stage::new(&dir)?;
    let staging = stage.open()?;
    at::renameat_with(&dir, name, &staging, "entry", RenameFlags::NOREPLACE)?;
    let verify = || -> Result<()> {
        ensure!(
            at::readlinkat(&staging, "entry", Vec::new())?.as_bytes() == expected,
            "link changed during pruning"
        );
        let src_dir = source.parent().context("missing source directory")?;
        ensure!(
            src_dir.canonicalize()? == src_dir && src_dir.is_dir() && absent(source)?,
            "source changed after inspection"
        );
        Ok(())
    };
    if let Err(error) = verify() {
        at::renameat_with(&staging, "entry", &dir, name, RenameFlags::NOREPLACE).with_context(
            || {
                format!(
                    "{error:#}. Original preserved at {}",
                    parent.join(&stage.name).join("entry").display()
                )
            },
        )?;
        return Err(error);
    }
    at::unlinkat(&staging, "entry", AtFlags::empty())?;
    Ok(())
}

// Walk by descriptor, so changing a parent into a symlink cannot redirect a write.
pub(crate) fn directory(path: &Path, create: bool) -> Result<Option<OwnedFd>> {
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let mut fd = at::open("/", flags, Perm::empty())?;
    for part in path.strip_prefix("/")?.iter() {
        fd = match at::openat(&fd, part, flags, Perm::empty()) {
            Ok(next) => next,
            Err(Errno::NOENT) if !create => return Ok(None),
            Err(Errno::NOENT) => {
                at::mkdirat(&fd, part, Perm::RWXU)?;
                at::openat(&fd, part, flags, Perm::empty())?
            }
            Err(e) => return Err(e.into()),
        }
    }
    Ok(Some(fd))
}

// A sibling directory accessed through the pinned parent. Cleanup never
// recursively removes a directory: it might hold a displaced user file.
struct Stage<'a> {
    dir: &'a OwnedFd,
    name: String,
}
impl<'a> Stage<'a> {
    fn open(&self) -> Result<OwnedFd> {
        Ok(at::openat(
            self.dir,
            self.name.as_str(),
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Perm::empty(),
        )?)
    }

    fn new(dir: &'a OwnedFd) -> Result<Self> {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(0);
        loop {
            let name = format!(
                ".fitz-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            );
            match at::mkdirat(dir, name.as_str(), Perm::RWXU) {
                Ok(()) => return Ok(Self { dir, name }),
                Err(Errno::EXIST) => continue,
                Err(e) => return Err(e.into()),
            }
        }
    }
}
impl Drop for Stage<'_> {
    fn drop(&mut self) {
        let _ = at::unlinkat(self.dir, self.name.as_str(), AtFlags::REMOVEDIR);
    }
}

fn publish(m: &Mapping, expected: State) -> Result<()> {
    let parent = m.target.parent().context("invalid destination")?;
    let name = m.target.file_name().context("missing filename")?;
    let dir = directory(parent, true)?.context("missing destination directory")?;
    ensure!(
        state(m, false)? == expected,
        "target changed after inspection"
    );
    if expected == State::Missing && m.mode != Mode::Copy {
        at::symlinkat(&m.source, &dir, name)?;
        return Ok(());
    }
    // A private stage on the same volume allows atomic publication. Keep the
    // original in the stage if a concurrent replacement prevents restoration.
    let stage = Stage::new(&dir)?;
    let staging = stage.open()?;
    let tmp = "entry";
    let write = || -> Result<()> {
        if m.mode == Mode::Copy {
            let mut output = File::from(at::openat(
                &staging,
                tmp,
                OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL,
                Perm::RUSR | Perm::WUSR,
            )?);
            let mut input = File::open(&m.source)?;
            std::io::copy(&mut input, &mut output)?;
            output.sync_all()?;
            at::renameat_with(&staging, tmp, &dir, name, RenameFlags::NOREPLACE)?;
        } else if matches!(expected, State::Adopt(..)) {
            at::symlinkat(&m.source, &staging, tmp)?;
            ensure!(state(m, false)? == expected, "changed before adoption");
            at::renameat_with(&staging, tmp, &dir, name, RenameFlags::EXCHANGE)?;
            return Ok(());
        }
        Ok(())
    };
    if let Err(error) = write() {
        let _ = at::unlinkat(&staging, tmp, AtFlags::empty());
        return Err(error);
    }
    if let State::Adopt(dev, ino) = expected {
        let saved = parent.join(&stage.name);
        let verify = || -> Result<()> {
            let old = at::statat(&staging, tmp, AtFlags::SYMLINK_NOFOLLOW)?;
            ensure!(
                old.st_dev == dev as _ && old.st_ino == ino && old.st_nlink == 1,
                "concurrent replacement"
            );
            let original = File::from(at::openat(
                &staging,
                tmp,
                OFlags::RDONLY | OFlags::NOFOLLOW,
                Perm::empty(),
            )?);
            ensure!(equal(original, File::open(&m.source)?)?, "concurrent edit");
            Ok(())
        };
        if let Err(e) = verify() {
            bail!(
                "adoption interrupted: {e:#}. Original preserved at {}",
                saved.join(tmp).display()
            );
        }
        at::unlinkat(&staging, tmp, AtFlags::empty())?;
    }
    Ok(())
}

pub fn apply(files: &[Mapping], planned: &[State]) -> Result<()> {
    let pending = files
        .iter()
        .map(|m| state(m, false))
        .collect::<Result<Vec<_>>>()?;
    ensure!(
        planned == pending,
        "file targets changed after preflight, rerun plan"
    );
    for (m, expected) in files.iter().zip(pending) {
        if expected != State::Correct {
            publish(m, expected).with_context(|| format!("publishing {}", m.target.display()))?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    fn pruning_preserves_replacements_and_returning_sources() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().canonicalize()?;
        let source = root.join("source");
        let target = root.join("target");
        fs::write(&target, "private")?;
        assert!(prune_link(&target, &source).is_err());
        assert_eq!(fs::read_to_string(&target)?, "private");
        fs::remove_file(&target)?;
        symlink(&source, &target)?;
        fs::write(&source, "returned")?;
        assert!(prune_link(&target, &source).is_err());
        assert_eq!(fs::read_link(&target)?, source);
        assert_eq!(fs::read_dir(&root)?.count(), 2);
        Ok(())
    }

    #[test]
    fn no_clobber_after_preflight() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path().canonicalize()?;
        let m = Mapping {
            font: false,
            source: root.join("source"),
            target: root.join("dst/file"),
            origin: "fixture".into(),
            mode: Mode::Link,
        };
        fs::write(&m.source, "same")?;
        let files = std::slice::from_ref(&m);
        let (_, plan) = inspect(files, false);
        fs::create_dir(root.join("dst"))?;
        fs::write(&m.target, "same")?;
        assert!(apply(files, &plan).is_err());
        assert!(!m.target.is_symlink());
        let (_, adoption) = inspect(files, false);
        fs::write(&m.target, "new")?;
        assert!(apply(files, &adoption).is_err());
        assert_eq!(fs::read_to_string(&m.target)?, "new");
        fs::rename(root.join("dst"), root.join("old"))?;
        symlink(root.join("old"), root.join("dst"))?;
        assert!(publish(&m, State::Missing).is_err());
        assert_eq!(fs::read_to_string(root.join("old/file"))?, "new");
        Ok(())
    }
}
