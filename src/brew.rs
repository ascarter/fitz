use crate::{
    model::{Brew, Report},
    process::{capture, digest, query, run},
};
use anyhow::{Result, bail, ensure};
use std::{path::Path, process::Command};

fn brew() -> Command {
    let mut cmd = Command::new("brew");
    cmd.env("HOMEBREW_NO_AUTO_UPDATE", "1")
        .env("HOMEBREW_NO_ANALYTICS", "1");
    cmd
}

fn trusted(path: &Path, expected: &str) -> Result<()> {
    ensure!(
        path.canonicalize()? == path && path.is_file() && !path.is_symlink(),
        "invalid Brewfile {}",
        path.display()
    );
    let hash = digest(path)?;
    ensure!(
        expected == hash,
        "untrusted Brewfile {} (SHA256 {hash}). Review its Ruby code and pin it in [trusted_brewfiles] in the host config",
        path.display()
    );
    Ok(())
}
fn check_name(s: &str) -> bool {
    !s.is_empty()
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-+@".contains(&b))
        && s.starts_with(|c: char| c.is_ascii_alphanumeric())
}
fn bundle(action: &str, file: &Path) -> Command {
    let mut cmd = brew();
    cmd.args(["bundle", action, "--no-upgrade", "--file"])
        .arg(file);
    cmd
}

fn pending(b: &Brew, report: &mut Report) -> Result<Brew> {
    let mut todo = Brew::default();
    for name in b.formulae.iter().chain(&b.casks) {
        ensure!(
            check_name(name),
            "invalid Homebrew name {name:?}, use an unqualified formula or cask"
        )
    }
    for (path, hash) in &b.brewfiles {
        trusted(path, hash)?;
    }
    for (kind, selected, missing) in [
        ("--formula", &b.formulae, &mut todo.formulae),
        ("--cask", &b.casks, &mut todo.casks),
    ] {
        if selected.is_empty() {
            continue;
        }
        let installed = query(brew().args(["list", kind, "-1"]))?;
        for name in selected {
            let item = format!("brew {} {name}", kind.trim_start_matches('-'));
            if installed.lines().any(|line| line == name) {
                report.satisfied.push(item);
            } else {
                missing.push(name.clone());
                report.changes.push(format!("install  {item}"));
            }
        }
    }
    for (path, hash) in &b.brewfiles {
        trusted(path, hash)?;
        let item = format!("Brewfile {}", path.display());
        let result = capture(bundle("check", path).arg("--verbose"))?;
        let message = format!(
            "{}{}",
            String::from_utf8_lossy(&result.stdout),
            String::from_utf8_lossy(&result.stderr)
        );
        if result.status.success() {
            report.satisfied.push(item)
        } else if result.status.code() == Some(1)
            && !message.contains("Error:")
            && message.contains("dependencies")
            && (message.contains("can't satisfy") || message.contains("not satisfied"))
        {
            todo.brewfiles.insert(path.clone(), hash.clone());
            report
                .changes
                .push(format!("install  {item}\n{}", message.trim()));
        } else {
            bail!(
                "cannot check {item} ({}): {}",
                result.status,
                message.trim()
            )
        }
    }
    Ok(todo)
}
pub fn inspect(b: &Brew) -> Report {
    let mut r = Report::default();
    if let Err(e) = pending(b, &mut r) {
        r.blockers.push(format!("Homebrew: {e:#}"))
    }
    r
}
pub fn apply(b: &Brew) -> Result<()> {
    let todo = pending(b, &mut Report::default())?;
    for (kind, names) in [("--formula", todo.formulae), ("--cask", todo.casks)] {
        if !names.is_empty() {
            run(brew().args(["install", kind]).args(names))?;
        }
    }
    for (file, hash) in todo.brewfiles {
        trusted(&file, &hash)?;
        run(&mut bundle("install", &file))?;
    }
    Ok(())
}
