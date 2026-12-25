//! DNF5 handles dependency solving, repository files and trust prompts.
//! Inspection never fetches metadata or invokes sudo.
use crate::source::{fetch, https, needed, valid_endpoint, value};
use crate::{
    model::{Dnf, Repo, Report, identifier},
    process::{available, digest, query, run},
};
use anyhow::{Context, Result, ensure};
use std::{fs, path::Path, process::Command};

fn validate(f: &Dnf) -> Result<()> {
    for name in f.packages.iter().chain(&f.groups) {
        ensure!(identifier(name), "invalid DNF name {name:?}");
    }
    for r in &f.repos {
        ensure!(
            identifier(&r.id) && https(&r.url) && r.expected_url.as_deref().is_none_or(https),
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
        let valid_hash = rpm
            .sha256
            .as_ref()
            .is_none_or(|sha| sha.len() == 64 && sha.bytes().all(|b| b.is_ascii_hexdigit()));
        ensure!(
            identifier(&rpm.name)
                && https(&rpm.url)
                && rpm.arch == std::env::consts::ARCH
                && valid_hash,
            "invalid RPM {}",
            rpm.name
        );
        ensure!(
            !f.packages.contains(&rpm.name),
            "duplicate DNF and RPM request for {}",
            rpm.name
        );
    }
    Ok(())
}
fn repo_present(id: &str, expected: Option<&str>, stage: Option<&Path>) -> Result<bool> {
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
            && valid_endpoint(value(&config, "baseurl")?, expected),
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
    repo_present(&copr_id(project), Some(&base), None)
}
fn pending(f: &Dnf, report: &mut Report) -> Result<Dnf> {
    let mut todo = Dnf::default();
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
            repo_present(&repo.id, repo.expected_url.as_deref(), None)?,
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
    Ok(todo)
}
pub fn inspect(f: &Dnf) -> (Report, bool) {
    let mut r = Report::default();
    let installs_flatpak = match pending(f, &mut r) {
        Ok(todo) => todo.packages.iter().any(|p| p == "flatpak"),
        Err(e) => {
            r.blockers.push(format!("DNF: {e:#}"));
            false
        }
    };
    (r, installs_flatpak)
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
            && repo_present(&repo.id, repo.expected_url.as_deref(), Some(tmp.path()))?,
        "invalid DNF descriptor {}",
        repo.id
    );
    run(dnf()
        .args(["config-manager", "addrepo"])
        .arg(format!("--from-repofile={}", path.display())))?;
    ensure!(
        repo_present(&repo.id, repo.expected_url.as_deref(), None)?,
        "repository {} not enabled",
        repo.id
    );
    Ok(())
}
pub fn apply(f: &Dnf) -> Result<()> {
    let mut todo = pending(f, &mut Report::default())?;
    if todo == Dnf::default() {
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
    Ok(())
}

pub fn upgrade() -> Result<()> {
    run(dnf().args(["upgrade", "--refresh"]))
}
