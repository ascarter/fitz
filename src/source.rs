use crate::{model::Report, process::run};
use anyhow::{Context, Result, ensure};
use std::{path::Path, process::Command};

pub fn https(url: &str) -> bool {
    url.strip_prefix("https://").is_some_and(|rest| {
        let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
        !authority.is_empty()
            && !authority.starts_with(':')
            && !authority.contains(['@', ','])
            && !rest.contains('\\')
            && !rest.contains(char::is_whitespace)
            && !rest.contains(char::is_control)
    })
}
pub fn value<'a>(output: &'a str, key: &str) -> Result<&'a str> {
    let mut values = output
        .lines()
        .filter_map(|line| line.split_once('='))
        .filter(|(k, _)| k.trim() == key)
        .map(|(_, v)| v.trim());
    let first = values.next().with_context(|| format!("missing {key}"))?;
    ensure!(values.next().is_none(), "ambiguous {key}");
    Ok(first)
}
// An optional URL further constrains an HTTPS endpoint. It never disables
// the native source checks (TLS, signature verification, enabled state).
pub fn valid_endpoint(actual: &str, expected: Option<&str>) -> bool {
    https(actual) && expected.is_none_or(|url| same_url(actual, url))
}

pub fn same_url(a: &str, b: &str) -> bool {
    a.trim_end_matches('/') == b.trim_end_matches('/')
}

pub fn needed(report: &mut Report, installed: bool, kind: &str, name: &str) -> bool {
    let item = format!("{kind} {name}");
    if installed {
        report.satisfied.push(item)
    } else {
        report.changes.push(format!("install  {item}"))
    }
    !installed
}
pub fn fetch(url: &str, path: &Path) -> Result<()> {
    run(Command::new("curl")
        .args([
            "-q",
            "--proto",
            "=https",
            "--proto-redir",
            "=https",
            "-gfsSL",
            url,
            "-o",
        ])
        .arg(path))
}
