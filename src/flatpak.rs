use crate::source::{fetch, https, needed, valid_endpoint, value};
use crate::{
    model::{Flatpaks, Remote, Report, identifier},
    process::{available, query, run},
};
use anyhow::{Context, Result, ensure};
use std::{fs, process::Command};

fn validate(f: &Flatpaks) -> Result<()> {
    for remote in &f.remotes {
        ensure!(
            identifier(&remote.name)
                && https(&remote.url)
                && remote.expected_url.as_deref().is_none_or(https),
            "invalid Flatpak source {}",
            remote.name
        );
    }
    for app in &f.apps {
        ensure!(
            identifier(&app.remote)
                && app.id.split('.').count() >= 3
                && app.id.split('.').all(identifier),
            "invalid Flatpak {}",
            app.id
        );
        ensure!(
            f.remotes.iter().any(|remote| remote.name == app.remote),
            "{} requires declared remote {}",
            app.id,
            app.remote
        );
    }
    Ok(())
}
fn pending(f: &Flatpaks, installing: bool, r: &mut Report) -> Result<Flatpaks> {
    let mut todo = Flatpaks::default();
    if f.remotes.is_empty() && f.apps.is_empty() {
        return Ok(todo);
    }
    validate(f)?;
    let (sources, apps) = if available("flatpak") {
        (
            query(Command::new("flatpak").args([
                "remotes",
                "--user",
                "--show-disabled",
                "--columns=name,url,options",
            ]))?,
            query(Command::new("flatpak").args([
                "list",
                "--user",
                "--app",
                "--columns=application,origin",
            ]))?,
        )
    } else {
        ensure!(installing, "flatpak unavailable: install it or repair PATH");
        (String::new(), String::new())
    };
    for remote in &f.remotes {
        let line = sources
            .lines()
            .find(|l| l.split_whitespace().next() == Some(&remote.name));
        if let Some(src) = line {
            let mut columns = src.split_whitespace().skip(1);
            let url = columns.next().unwrap_or_default();
            let unsafe_options = columns
                .flat_map(|s| s.split(','))
                .any(|s| matches!(s, "disabled" | "no-gpg-verify"));
            ensure!(
                valid_endpoint(url, remote.expected_url.as_deref()) && !unsafe_options,
                "review Flatpak remote {}",
                remote.name
            );
        }
        if needed(r, line.is_some(), "flatpak-remote", &remote.name) {
            todo.remotes.push(remote.clone())
        }
    }
    for app in &f.apps {
        let mut present = false;
        for line in apps
            .lines()
            .filter(|l| l.split_whitespace().next() == Some(&app.id))
        {
            ensure!(
                line.split_whitespace().nth(1) == Some(&app.remote),
                "unexpected Flatpak origin for {}",
                app.id
            );
            present = true;
        }
        if needed(r, present, "flatpak", &app.id) {
            todo.apps.push(app.clone())
        }
    }
    Ok(todo)
}

fn validate_descriptor(text: &str, expected: Option<&str>) -> Result<()> {
    let mut sections = text.lines().map(str::trim).filter(|s| s.starts_with('['));
    ensure!(
        sections.next() == Some("[Flatpak Repo]") && sections.next().is_none(),
        "invalid descriptor sections"
    );
    ensure!(
        valid_endpoint(value(text, "Url")?, expected),
        "unexpected repository URL"
    );
    ensure!(!value(text, "GPGKey")?.is_empty(), "empty GPGKey");
    Ok(())
}

fn add_remote(remote: &Remote) -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join("source.flatpakrepo");
    fetch(&remote.url, &path)?;
    let text = fs::read_to_string(&path)?;
    validate_descriptor(&text, remote.expected_url.as_deref())
        .with_context(|| format!("unexpected Flatpak descriptor for {}", remote.name))?;
    run(Command::new("flatpak")
        .args(["remote-add", "--user", &remote.name])
        .arg(path))
}

pub fn inspect(f: &Flatpaks, installing: bool) -> Report {
    let mut r = Report::default();
    if let Err(e) = pending(f, installing, &mut r) {
        r.blockers.push(format!("Flatpak: {e:#}"));
    }
    r
}

pub fn apply(f: &Flatpaks) -> Result<()> {
    let mut todo = pending(f, false, &mut Report::default())?;
    if !todo.remotes.is_empty() {
        for remote in &todo.remotes {
            add_remote(remote)?;
        }
        todo = pending(f, false, &mut Report::default())?;
        ensure!(todo.remotes.is_empty(), "could not verify Flatpak remotes");
    }
    for app in &todo.apps {
        run(Command::new("flatpak").args([
            "install",
            "--user",
            "--assumeyes",
            "--app",
            &app.remote,
            &app.id,
        ]))?;
    }
    Ok(())
}

pub fn upgrade() -> Result<()> {
    if available("flatpak") {
        run(Command::new("flatpak").args(["update", "--user", "--assumeyes"]))?;
    }
    Ok(())
}
