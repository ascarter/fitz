use crate::source::{fetch, https, needed, same_url, value};
use crate::{
    model::{Flatpaks, Remote, Report, identifier},
    process::{available, query, run},
};
use anyhow::{Result, ensure};
use std::{fs, process::Command};

fn validate(f: &Flatpaks) -> Result<()> {
    for remote in &f.remotes {
        ensure!(
            identifier(&remote.name) && https(&remote.url) && https(&remote.repo_url),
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
            ensure!(
                src.split_whitespace()
                    .nth(1)
                    .is_some_and(|u| same_url(u, &remote.repo_url))
                    && !src.contains("disabled")
                    && !src.contains("no-gpg-verify"),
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

fn add_remote(remote: &Remote) -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join("source.flatpakrepo");
    fetch(&remote.url, &path)?;
    let text = fs::read_to_string(&path)?;
    ensure!(
        same_url(value(&text, "Url")?, &remote.repo_url) && !value(&text, "GPGKey")?.is_empty(),
        "unexpected Flatpak descriptor for {}",
        remote.name
    );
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
        run(Command::new("flatpak").args(["install", "--user", "--app", &app.remote, &app.id]))?;
    }
    Ok(())
}
