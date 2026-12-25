//! DNF5 handles dependency solving, repository files and trust prompts.
//! Inspection never fetches metadata or invokes sudo.
use crate::{
    model::{Fedora, Remote, Repo, Report, identifier},
    process::{available, digest, query, run},
};
use anyhow::{Context, Result, ensure};
use std::{fs, path::Path, process::Command};

fn https(url: &str) -> bool {
    url.strip_prefix("https://").is_some_and(|rest| {
        !rest.is_empty()
            && !rest.starts_with('/')
            && !rest.contains('@')
            && !rest.contains(char::is_whitespace)
    })
}
fn validate(f: &Fedora) -> Result<()> {
    for name in f.packages.iter().chain(&f.groups) {
        ensure!(identifier(name), "invalid DNF name {name:?}");
    }
    for r in &f.repos {
        ensure!(
            identifier(&r.id) && https(&r.url) && https(&r.baseurl),
            "invalid DNF source {}",
            r.id
        );
    }
    for project in &f.copr {
        ensure!(
            project
                .trim_start_matches('@')
                .split_once('/')
                .is_some_and(|(a, b)| identifier(a) && identifier(b))
                && !project.starts_with("@@"),
            "invalid COPR {project:?}"
        );
    }
    for rpm in &f.rpms {
        ensure!(identifier(&rpm.name) && https(&rpm.url) && rpm.arch==std::env::consts::ARCH && rpm.sha256.as_ref().is_none_or(|sha|sha.len()==64 && sha.bytes().all(|b|b.is_ascii_hexdigit())), "invalid RPM {}",rpm.name);
        ensure!(
            !f.packages.contains(&rpm.name),
            "duplicate DNF and RPM request for {}",
            rpm.name
        );
    }
    for remote in &f.remotes {
        ensure!(
            identifier(&remote.name) && https(&remote.url) && https(&remote.repo_url),
            "invalid Flatpak source {}",
            remote.name
        );
    }
    for app in &f.flatpaks {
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
fn value<'a>(output: &'a str, key: &str) -> Result<&'a str> {
    let mut values = output
        .lines()
        .filter_map(|line| line.split_once('='))
        .filter(|(k, _)| k.trim() == key)
        .map(|(_, v)| v.trim());
    let first = values.next().with_context(|| format!("missing {key}"))?;
    ensure!(values.next().is_none(), "ambiguous {key}");
    Ok(first)
}
fn same_url(a: &str, b: &str) -> bool {
    a.trim_end_matches('/') == b.trim_end_matches('/')
}

fn repo_present(id: &str, base: &str, stage: Option<&Path>) -> Result<bool> {
    let mut cmd = Command::new("dnf");
    if let Some(dir) = stage {
        cmd.arg(format!("--setopt=reposdir={}", dir.display()));
    }
    let config = query(cmd.arg(format!("--dump-repo-config={id}")))?;
    if config.trim().is_empty() {
        return Ok(false);
    }
    ensure!(
        value(&config, "enabled")? == "1"
            && value(&config, "pkg_gpgcheck")? == "1"
            && value(&config, "sslverify")? == "1"
            && same_url(value(&config, "baseurl")?, base),
        "review DNF settings or unexpected URL for {id}"
    );
    Ok(true)
}
fn copr_id(project: &str) -> String {
    let id = project.replacen('@', "group_", 1).replace('/', ":");
    format!("copr:copr.fedorainfracloud.org:{id}")
}
fn copr_present(project: &str) -> Result<bool> {
    let vars = query(Command::new("dnf").arg("--dump-variables"))?;
    let base = format!(
        "https://download.copr.fedorainfracloud.org/results/{project}/fedora-{}-{}",
        value(&vars, "releasever")?,
        value(&vars, "basearch")?
    );
    repo_present(&copr_id(project), &base, None)
}
fn needed(report: &mut Report, installed: bool, kind: &str, name: &str) -> bool {
    let item = format!("{kind} {name}");
    if installed {
        report.satisfied.push(item)
    } else {
        report.changes.push(format!("install  {item}"))
    }
    !installed
}
fn flatpaks(f: &Fedora, todo: &mut Fedora, r: &mut Report) -> Result<()> {
    if f.remotes.is_empty() && f.flatpaks.is_empty() {
        return Ok(());
    }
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
        ensure!(
            todo.packages.iter().any(|p| p == "flatpak"),
            "flatpak unavailable: add it to DNF packages or repair PATH"
        );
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
    for app in &f.flatpaks {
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
            todo.flatpaks.push(app.clone())
        }
    }
    Ok(())
}

fn pending(f: &Fedora, report: &mut Report) -> Result<Fedora> {
    let mut todo = Fedora::default();
    if *f == todo {
        return Ok(todo);
    }
    validate(f)?;
    ensure!(available("dnf"), "dnf is missing from PATH");
    let installed = query(Command::new("rpm").args(["-qa", "--qf", "%{NAME}\\t%{ARCH}\\n"]))?;
    let rows = installed
        .lines()
        .map(|line| line.split_once('\t').context("invalid RPM inventory"))
        .collect::<Result<Vec<_>>>()?;
    let has = |name: &str| rows.iter().any(|(n, _)| *n == name);
    for name in &f.packages {
        if needed(report, has(name), "dnf", name) {
            todo.packages.push(name.clone());
        }
    }
    for rpm in &f.rpms {
        if needed(
            report,
            rows.contains(&(rpm.name.as_str(), rpm.arch.as_str())),
            "rpm",
            &rpm.name,
        ) {
            todo.rpms.push(rpm.clone())
        }
    }
    if !f.groups.is_empty() {
        let groups = query(Command::new("dnf").args([
            "-C",
            "--quiet",
            "--disable-repo=*",
            "group",
            "list",
            "--installed",
            "--hidden",
        ]))?;
        for group in &f.groups {
            if needed(
                report,
                groups
                    .lines()
                    .any(|s| s.split_whitespace().next() == Some(group)),
                "group",
                group,
            ) {
                todo.groups.push(group.clone())
            }
        }
    }
    for repo in &f.repos {
        if needed(
            report,
            repo_present(&repo.id, &repo.baseurl, None)?,
            "repo",
            &repo.id,
        ) {
            todo.repos.push(repo.clone())
        }
    }
    for project in &f.copr {
        if needed(report, copr_present(project)?, "copr", project) {
            todo.copr.push(project.clone())
        }
    }
    if (!todo.repos.is_empty() || !todo.copr.is_empty())
        && !has("dnf5-plugins")
        && !f.packages.iter().any(|p| p == "dnf5-plugins")
    {
        report.changes.push("install  dnf dnf5-plugins".into());
        todo.packages.push("dnf5-plugins".into());
    }
    flatpaks(f, &mut todo, report)?;
    Ok(todo)
}
pub fn inspect(f: &Fedora) -> Report {
    let mut r = Report::default();
    if let Err(e) = pending(f, &mut r) {
        r.blockers.push(format!("Fedora: {e:#}"))
    }
    r
}
fn fetch(url: &str, path: &Path) -> Result<()> {
    run(Command::new("curl")
        .args([
            "-q",
            "--proto",
            "=https",
            "--proto-redir",
            "=https",
            "-fsSL",
            url,
            "-o",
        ])
        .arg(path))
}
fn dnf() -> Command {
    let mut cmd = Command::new("sudo");
    cmd.arg("dnf");
    cmd
}
fn add_repo(repo: &Repo) -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join(format!("{}.repo", repo.id));
    fetch(&repo.url, &path)?;
    let contents = fs::read_to_string(&path)?;
    let sections = contents
        .lines()
        .map(str::trim)
        .filter(|s| s.starts_with('['))
        .collect::<Vec<_>>();
    ensure!(
        sections == [format!("[{}]", repo.id)]
            && repo_present(&repo.id, &repo.baseurl, Some(tmp.path()))?,
        "invalid DNF descriptor {}",
        repo.id
    );
    run(dnf()
        .args(["config-manager", "addrepo"])
        .arg(format!("--from-repofile={}", path.display())))?;
    ensure!(
        repo_present(&repo.id, &repo.baseurl, None)?,
        "repository {} not enabled",
        repo.id
    );
    Ok(())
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

pub fn apply(f: &Fedora) -> Result<()> {
    let mut todo = pending(f, &mut Report::default())?;
    if todo == Fedora::default() {
        return Ok(());
    }
    if (!todo.repos.is_empty() || !todo.copr.is_empty())
        && todo.packages.iter().any(|p| p == "dnf5-plugins")
    {
        run(dnf().args(["install", "dnf5-plugins"]))?;
        todo.packages.retain(|p| p != "dnf5-plugins");
    }
    for repo in &todo.repos {
        add_repo(repo)?;
    }
    for project in &todo.copr {
        run(dnf().args(["copr", "enable", project]))?;
        ensure!(
            copr_present(project)?,
            "COPR {project} unavailable after enrollment"
        );
    }
    for rpm in &todo.rpms {
        let tmp = tempfile::tempdir()?;
        let file = tmp.path().join("vendor.rpm");
        fetch(&rpm.url, &file)?;
        if let Some(hash) = &rpm.sha256 {
            ensure!(
                digest(&file)?.eq_ignore_ascii_case(hash),
                "digest mismatch for {}",
                rpm.name
            );
        }
        let id = query(
            Command::new("rpm")
                .args(["-qp", "--qf", "%{NAME}.%{ARCH}"])
                .arg(&file),
        )?;
        ensure!(
            id == format!("{}.{}", rpm.name, rpm.arch),
            "unexpected RPM identity {id}"
        );
        run(dnf()
            .args(["--setopt=localpkg_gpgcheck=True", "install"])
            .arg(&file))?;
    }
    let strict = f
        .repos
        .iter()
        .map(|r| r.id.clone())
        .chain(f.copr.iter().map(|p| copr_id(p)))
        .map(|id| format!("--setopt={id}.skip_if_unavailable=False"))
        .collect::<Vec<_>>();
    if !todo.repos.is_empty() || !todo.copr.is_empty() || !todo.rpms.is_empty() {
        run(dnf().args(["makecache", "--refresh"]).args(&strict))?;
    }
    if !todo.packages.is_empty() || !todo.groups.is_empty() {
        run(dnf()
            .arg("install")
            .args(&strict)
            .args(&todo.packages)
            .args(todo.groups.iter().map(|g| format!("@{g}"))))?;
    }
    if !todo.remotes.is_empty() || !todo.flatpaks.is_empty() {
        let mut fresh = Fedora::default();
        flatpaks(f, &mut fresh, &mut Report::default())?;
        for remote in &fresh.remotes {
            add_remote(remote)?;
        }
        let mut checked = Fedora::default();
        flatpaks(f, &mut checked, &mut Report::default())?;
        ensure!(
            checked.remotes.is_empty(),
            "could not verify Flatpak remotes"
        );
        for app in &checked.flatpaks {
            run(Command::new("flatpak").args([
                "install",
                "--user",
                "--app",
                &app.remote,
                &app.id,
            ]))?;
        }
    }
    Ok(())
}
