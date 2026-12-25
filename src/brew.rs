use crate::{
    model::{Brew, Report, identifier},
    process::{capture, digest, query, run},
    source::{https, needed, valid_endpoint},
};
use anyhow::{Context, Result, bail, ensure};
use std::{collections::BTreeMap, path::Path, process::Command};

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
        "untrusted Brewfile {} (SHA256 {hash}). Review its Ruby code and pin the absolute path under [brewfiles] in $XDG_CONFIG_HOME/makeitso/trust.toml",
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

fn check_tap_url(name: &str, expected: &str) -> Result<()> {
    // tap-info can contact GitHub. Read the local origin of this tap only.
    let dir = query(brew().args(["--repository", name]))?;
    let path = Path::new(dir.trim_end());
    ensure!(path.is_absolute(), "invalid path for Homebrew tap {name}");
    let actual = query(
        Command::new("git")
            .env_remove("GIT_COMMON_DIR")
            .env_remove("GIT_WORK_TREE")
            .arg("--git-dir")
            .arg(path.join(".git"))
            .args(["config", "--local", "--get-all", "remote.origin.url"]),
    )
    .with_context(|| format!("checking local origin of Homebrew tap {name}"))?;
    ensure!(
        valid_endpoint(actual.trim_end(), Some(expected)),
        "unexpected remote for Homebrew tap {name}"
    );
    Ok(())
}

fn pending_taps(b: &Brew, report: &mut Report) -> Result<BTreeMap<String, Option<String>>> {
    let mut missing = BTreeMap::new();
    if b.taps.is_empty() {
        return Ok(missing);
    }
    for (name, url) in &b.taps {
        ensure!(
            name.split_once('/')
                .is_some_and(|(owner, tap)| identifier(owner) && identifier(tap))
                && url.as_deref().is_none_or(https),
            "invalid Homebrew tap {name:?}"
        );
    }
    let taps = query(brew().arg("tap"))?;
    for (name, url) in &b.taps {
        let present = taps.lines().any(|line| line.eq_ignore_ascii_case(name));
        if present && let Some(expected) = url {
            check_tap_url(name, expected)?;
        }
        if needed(report, present, "brew tap", name) {
            missing.insert(name.clone(), url.clone());
        }
    }
    Ok(missing)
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
    todo.taps = pending_taps(b, report)?;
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
    if !todo.taps.is_empty() {
        for (name, url) in todo.taps {
            run(brew().arg("tap").arg(name).args(url))?;
        }
        ensure!(
            pending_taps(b, &mut Report::default())?.is_empty(),
            "could not verify Homebrew taps"
        );
    }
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

pub fn upgrade() -> Result<()> {
    run(brew().arg("update"))?;
    run(brew().arg("upgrade"))
}
