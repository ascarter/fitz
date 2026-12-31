//! DNF5 handles dependency solving, repository files and trust prompts.
//! Inspection never fetches metadata or invokes sudo.
use crate::source::{fetch, https, needed, valid_endpoint, value};
use crate::{
    model::{Dnf, Repo, RepoSource, Report, SigningKey, identifier},
    process::{available, capture, digest, query, run},
};
use anyhow::{Context, Result, ensure};
use std::{
    fs,
    io::{self, Write},
    path::Path,
    process::Command,
};

fn validate(f: &Dnf) -> Result<()> {
    for name in f.packages.iter().chain(&f.groups) {
        ensure!(identifier(name), "invalid DNF name {name:?}");
    }
    for r in &f.repos {
        ensure!(
            identifier(&r.id) && !matches!(&r.source, RepoSource::Url(url) if !https(url)),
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
        if let Some(key) = &rpm.gpgkey {
            ensure!(
                https(&key.url)
                    && matches!(key.fingerprint.len(), 40 | 64)
                    && key.fingerprint.bytes().all(|c| c.is_ascii_hexdigit()),
                "invalid RPM signing key URL or fingerprint for {}",
                rpm.name
            );
        }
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
    // Source enrollment may require a separate plugin transaction.
    let mut sources = Report::default();
    for repo in &f.repos {
        if needed(&mut sources, repo_installed(repo)?, "repo", &repo.id) {
            todo.repos.push(repo.clone())
        }
    }
    for project in &f.copr {
        if needed(&mut sources, copr_present(project)?, "copr", project) {
            todo.copr.push(project.clone())
        }
    }
    let needs_plugins = (!todo.repos.is_empty() || !todo.copr.is_empty()) && !has("dnf5-plugins");
    if needs_plugins {
        report.changes.push("install  dnf dnf5-plugins".into());
        todo.packages.push("dnf5-plugins".into());
    }
    report.merge(sources);
    for rpm in &f.rpms {
        let installed = rows.contains(&(rpm.name.as_str(), rpm.arch.as_str()));
        if !installed && let Some(key) = &rpm.gpgkey {
            ensure!(
                available("gpg") && available("rpmkeys"),
                "{} requires gpg and rpmkeys for signature verification",
                rpm.name
            );
            report
                .changes
                .push(format!("verify   {} signer {}", rpm.name, key.fingerprint));
        }
        if needed(report, installed, "rpm", &rpm.name) {
            todo.rpms.push(rpm.clone())
        }
    }
    for name in &f.packages {
        if needs_plugins && name == "dnf5-plugins" {
            continue;
        }
        if needed(report, has(name), "dnf", name) {
            todo.packages.push(name.clone());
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
fn repo_installed(repo: &Repo) -> Result<bool> {
    let present = repo_present(&repo.id, None, None)?;
    if let RepoSource::File(source) = &repo.source {
        let contents = fs::read_to_string(source).with_context(|| source.display().to_string())?;
        let config = query(Command::new("dnf").arg("--dump-main-config"))?;
        let dir = value(&config, "reposdir")?
            .split(',')
            .next()
            .unwrap()
            .trim();
        ensure!(Path::new(dir).is_absolute(), "invalid DNF reposdir");
        let installed = Path::new(dir).join(format!("{}.repo", repo.id));
        if present || installed.try_exists()? || installed.is_symlink() {
            ensure!(
                present
                    && !installed.is_symlink()
                    && installed.is_file()
                    && fs::read_to_string(&installed)? == contents,
                "review DNF repository {}: {} differs from {}",
                repo.id,
                installed.display(),
                source.display()
            );
        } else {
            let tmp = tempfile::tempdir()?;
            fs::write(tmp.path().join(format!("{}.repo", repo.id)), &contents)?;
            validate_descriptor(repo, tmp.path(), &contents)?;
        }
    }
    Ok(present)
}

fn validate_descriptor(repo: &Repo, dir: &Path, contents: &str) -> Result<()> {
    let sections = contents
        .lines()
        .map(str::trim)
        .filter(|s| s.starts_with('['))
        .collect::<Vec<_>>();
    ensure!(
        sections == [format!("[{}]", repo.id)] && repo_present(&repo.id, None, Some(dir))?,
        "invalid DNF descriptor {}",
        repo.id
    );
    Ok(())
}

fn add_repo(repo: &Repo) -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join(format!("{}.repo", repo.id));
    match &repo.source {
        RepoSource::Url(url) => fetch(url, &path)?,
        RepoSource::File(source) => {
            fs::copy(source, &path)?;
        }
    }
    validate_descriptor(repo, tmp.path(), &fs::read_to_string(&path)?)?;
    run(dnf()
        .args(["config-manager", "addrepo"])
        .arg(format!("--from-repofile={}", path.display())))?;
    ensure!(repo_installed(repo)?, "repository {} not enabled", repo.id);
    Ok(())
}
// Use a private GnuPG home for binary keys and multi-key vendor bundles.
// Only the pinned public certificate enters the temporary RPM keyring.
fn verify_signer(key: &SigningKey, file: &Path, dir: &Path) -> Result<()> {
    let source = dir.join("vendor.key");
    let cert = dir.join("vendor.asc");
    let db = dir.join("rpmdb");
    fetch(&key.url, &source)?;
    let gpg = || {
        let mut cmd = Command::new("gpg");
        cmd.args(["--no-options", "--batch", "--no-autostart", "--homedir"])
            .arg(dir);
        cmd
    };
    query(gpg().arg("--import").arg(&source))?;
    query(
        gpg()
            .arg("--armor")
            .arg("--output")
            .arg(&cert)
            .arg("--export")
            .arg(&key.fingerprint),
    )?;
    ensure!(
        cert.is_file() && cert.metadata()?.len() > 0,
        "expected fingerprint {} absent from {}",
        key.fingerprint,
        key.url
    );
    let isolated = || {
        let mut cmd = Command::new("rpmkeys");
        cmd.args(["--define", "_keyring rpmdb", "--dbpath"])
            .arg(&db);
        cmd
    };
    query(isolated().arg("--import").arg(&cert))?;
    let keys = query(isolated().arg("--list"))?;
    let mut fingerprints = keys.lines().filter_map(|s| s.split_whitespace().next());
    ensure!(
        fingerprints
            .next()
            .is_some_and(|v| v.eq_ignore_ascii_case(&key.fingerprint))
            && fingerprints.next().is_none(),
        "unexpected primary signing key from {}",
        key.url
    );
    let check = ["--define", "_pkgverify_level all", "--checksig"];
    query(isolated().args(check).arg(file)).context("RPM failed pinned signature verification")?;
    if !capture(Command::new("rpmkeys").args(check).arg(file))?
        .status
        .success()
    {
        eprint!(
            "Trust RPM key {} from {} system-wide? [y/N] ",
            key.fingerprint, key.url
        );
        io::stderr().flush()?;
        let mut answer = String::new();
        io::stdin().read_line(&mut answer)?;
        ensure!(
            matches!(answer.trim().to_ascii_lowercase().as_str(), "y" | "yes"),
            "RPM key import declined"
        );
        run(Command::new("sudo")
            .args(["rpmkeys", "--import"])
            .arg(&cert))?;
        query(Command::new("rpmkeys").args(check).arg(file))
            .context("system RPM verification failed after key import")?;
    }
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
        let mut install = dnf();
        install.args(["--setopt=localpkg_gpgcheck=True", "install"]);
        if let Some(key) = &rpm.gpgkey {
            verify_signer(key, &file, tmp.path())
                .with_context(|| format!("verifying {}", rpm.name))?;
            // Never auto-accept repository key imports while resolving dependencies.
            if capture(Command::new("rpm").args(["-U", "--test"]).arg(&file))?
                .status
                .success()
            {
                install.args(["--disable-repo=*", "-y"]);
            }
        }
        run(install.arg(&file))?;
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
