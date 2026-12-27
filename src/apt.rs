//! Use only configured APT repositories. Inspection never refreshes metadata.
use crate::{
    model::Report,
    process::{query, run},
    source::needed,
};
use anyhow::{Context, Result, ensure};
use std::{collections::BTreeSet, process::Command};

pub fn validate(name: &str) -> Result<()> {
    ensure!(
        name.len() >= 2
            && name.as_bytes()[0].is_ascii_alphanumeric()
            && name
                .bytes()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || b"+.-".contains(&c)),
        "invalid Debian package name {name:?}"
    );
    Ok(())
}

fn missing<'a>(packages: &'a [String], report: &mut Report) -> Result<Vec<&'a str>> {
    let arch = query(Command::new("dpkg").arg("--print-architecture"))?;
    let inventory = query(Command::new("dpkg-query").args([
        "-W",
        r"-f=${Package}\t${Architecture}\t${db:Status-Status}\n",
    ]))?;
    let mut installed = BTreeSet::new();
    for line in inventory.lines() {
        let mut fields = line.split('\t');
        let name = fields.next().unwrap();
        let architecture = fields.next().context("missing package architecture")?;
        let status = fields.next().context("missing dpkg status")?;
        if status == "installed" && (architecture == arch.trim() || architecture == "all") {
            installed.insert(name);
        }
    }
    Ok(packages
        .iter()
        .map(String::as_str)
        .filter(|name| needed(report, installed.contains(name), "apt", name))
        .collect())
}

pub fn inspect(packages: &[String]) -> Report {
    let mut report = Report::default();
    if !packages.is_empty()
        && let Err(e) = missing(packages, &mut report)
    {
        report.blockers.push(format!("APT inventory: {e:#}"));
    }
    report
}

fn apt(args: &[&str]) -> Result<()> {
    run(Command::new("sudo").arg("apt-get").args(args))
}

pub fn apply(packages: &[String], update: bool) -> Result<()> {
    if packages.is_empty() {
        return Ok(());
    }
    if update {
        apt(&["update", "--error-on=any"])?;
        apt(&["upgrade", "-y"])?;
    }
    let missing = missing(packages, &mut Report::default())?;
    if !missing.is_empty() {
        if !update {
            apt(&["update", "--error-on=any"])?;
        }
        run(Command::new("sudo")
            .args(["apt-get", "install", "-y", "--no-remove", "--"])
            .args(missing))?;
    }
    Ok(())
}
