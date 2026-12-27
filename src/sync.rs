//! Git is consulted only for update. Sync one tracked entry point, never
//! repositories reached through includes, and never stash or discard edits.
use crate::process::{capture, query};
use anyhow::{Context, Result, ensure};
use std::{ffi::OsStr, os::unix::ffi::OsStrExt, path::Path, process::Command};

fn git(root: &Path) -> Command {
    let mut cmd = Command::new("git");
    cmd.arg("-C")
        .arg(root)
        .args(["--literal-pathspecs", "--no-replace-objects"]);
    for key in [
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_COMMON_DIR",
        "GIT_INDEX_FILE",
        "GIT_PREFIX",
        "GIT_OBJECT_DIRECTORY",
        "GIT_ALTERNATE_OBJECT_DIRECTORIES",
        "GIT_NAMESPACE",
        "GIT_CONFIG",
        "GIT_CONFIG_COUNT",
        "GIT_CONFIG_PARAMETERS",
        "GIT_SHALLOW_FILE",
        "GIT_GRAFT_FILE",
        "GIT_CEILING_DIRECTORIES",
        "GIT_IMPLICIT_WORK_TREE",
    ] {
        cmd.env_remove(key);
    }
    #[cfg(test)]
    cmd.env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_ALLOW_PROTOCOL", "file");
    cmd
}

fn check_clean(root: &Path) -> Result<()> {
    // A paused operation can have a clean index, including a resolved merge.
    // Resolve the per-worktree Git directory (the .git marker can be a file).
    let dir = capture(git(root).args(["rev-parse", "--absolute-git-dir"]))?;
    ensure!(dir.status.success(), "could not locate Git directory");
    let dir = Path::new(OsStr::from_bytes(
        dir.stdout
            .strip_suffix(b"\n")
            .context("invalid Git directory")?,
    ));
    for marker in [
        "MERGE_HEAD",
        "CHERRY_PICK_HEAD",
        "REVERT_HEAD",
        "BISECT_START",
        "rebase-merge",
        "rebase-apply",
        "sequencer",
        "index.lock",
    ] {
        ensure!(
            !dir.join(marker).try_exists()?,
            "Git operation in progress ({marker}) at {}",
            root.display()
        );
    }

    // Only inspect the output length. A filename need not be valid UTF-8.
    let out = capture(git(root).args([
        "status",
        "--porcelain=v1",
        "-z",
        "--untracked-files=normal",
        "--ignore-submodules=none",
    ]))?;
    ensure!(
        out.status.success(),
        "git status failed: {}",
        String::from_utf8_lossy(&out.stderr).trim()
    );
    ensure!(
        out.stdout.is_empty(),
        "dirty checkout at {}. Review git status before updating",
        root.display()
    );
    Ok(())
}

fn revision(root: &Path, name: &str) -> Result<String> {
    Ok(
        query(git(root).args(["rev-parse", "--verify", &format!("{name}^{{commit}}")]))?
            .trim_end()
            .to_owned(),
    )
}

fn branch(root: &Path) -> Result<String> {
    let head = query(git(root).args(["symbolic-ref", "--quiet", "HEAD"]))
        .context("expected a branch, cannot sync detached HEAD")?;
    Ok(head.trim_end().to_owned())
}

pub fn sync(config: &Path) -> Result<()> {
    // A worktree may have either a .git file or a directory. Check for
    // the marker before invoking Git, so plain configurations need no Git.
    let mut ancestors = config.ancestors().skip(1);
    let root = loop {
        let Some(dir) = ancestors.next() else {
            println!("Configuration is local (no Git checkout).");
            return Ok(());
        };
        if dir.join(".git").try_exists()? {
            break dir;
        }
    };
    let top = capture(git(root).args(["rev-parse", "--show-toplevel"]))
        .context("Git is required to synchronize this checkout")?;
    ensure!(
        top.status.success() && top.stdout.strip_suffix(b"\n") == Some(root.as_os_str().as_bytes()),
        "cannot verify Git worktree at {}: {}",
        root.display(),
        String::from_utf8_lossy(&top.stderr).trim()
    );

    let path = config.strip_prefix(root)?;
    let tracked = capture(
        git(root)
            .args(["ls-files", "--error-unmatch", "--"])
            .arg(path),
    )?;
    ensure!(
        tracked.status.success(),
        "configuration must be tracked to sync: {}",
        config.display()
    );
    let current_branch = branch(root)?;
    let old = revision(root, "HEAD")?;
    check_clean(root)?;
    let upstream = query(git(root).args([
        "for-each-ref",
        "--format=%(upstream:remotename)%00%(upstream:remoteref)",
        &current_branch,
    ]))?;
    let (remote, remote_branch) = upstream
        .trim_end()
        .split_once('\0')
        .filter(|(r, b)| !r.is_empty() && b.starts_with("refs/heads/"))
        .with_context(|| format!("no configured upstream for {current_branch}"))?;

    // Fetch this branch explicitly. A stale remote-tracking ref could
    // otherwise conceal deletion of the upstream branch.
    query(git(root).args([
        "fetch",
        "--quiet",
        "--no-tags",
        "--no-prune",
        "--no-recurse-submodules",
        "--",
        remote,
        remote_branch,
    ]))
    .context("fetching configuration upstream")?;
    let new = revision(root, "FETCH_HEAD")?;
    ensure!(
        new == revision(root, "@{upstream}")?,
        "fetched revision differs from branch upstream"
    );
    ensure!(
        branch(root)? == current_branch && revision(root, "HEAD")? == old,
        "checkout changed during fetch"
    );
    check_clean(root)?;
    let name = current_branch.trim_start_matches("refs/heads/");
    if old == new {
        println!("Configuration on {name} is up to date ({:.8}).", old);
        return Ok(());
    }
    query(git(root).args(["merge-base", "--is-ancestor", &old, &new]))
        .context("cannot fast-forward: local branch is ahead of or diverged from upstream")?;

    // Avoid replacing the entry point with a symlink, or losing it entirely.
    let tree = capture(git(root).args(["ls-tree", "-z", &new, "--"]).arg(path))?;
    ensure!(
        tree.status.success() && tree.stdout.starts_with(b"100"),
        "upstream does not contain a regular configuration file at {}",
        path.display()
    );
    query(git(root).args([
        "merge",
        "--ff-only",
        "--no-autostash",
        "--no-overwrite-ignore",
        &new,
    ]))
    .context("fast-forwarding configuration")?;
    println!("Updated configuration on {name} ({old:.8} -> {new:.8}).");
    ensure!(
        revision(root, "HEAD")? == new && branch(root)? == current_branch,
        "unexpected checkout after fast-forward"
    );
    check_clean(root)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, path::PathBuf};

    const MANIFEST: &str = "profiles/work [a].toml";

    fn run(root: &Path, args: &[&str]) {
        query(
            git(root)
                .args(["-c", "user.name=Test", "-c", "user.email=test@example.com"])
                .args(args),
        )
        .unwrap();
    }
    fn commit(root: &Path) {
        run(root, &["add", "-A"]);
        run(root, &["commit", "-qm", "fixture"]);
    }

    struct Fixture {
        _tmp: tempfile::TempDir,
        publisher: PathBuf,
        client: PathBuf,
        config: PathBuf,
    }

    impl Fixture {
        fn new() -> Self {
            let tmp = tempfile::tempdir().unwrap();
            let root = tmp.path().canonicalize().unwrap();
            let client = root.join("client");
            let publisher = root.join("publisher");
            run(
                &root,
                &["init", "-q", "--bare", "--initial-branch=stable", "remote"],
            );
            run(&root, &["clone", "-q", "remote", "publisher"]);
            fs::create_dir(publisher.join("profiles")).unwrap();
            fs::write(publisher.join(MANIFEST), "# initial").unwrap();
            fs::write(publisher.join(".gitignore"), "private-file\n").unwrap();
            commit(&publisher);
            run(&publisher, &["push", "-qu", "origin", "HEAD:stable"]);
            run(&root, &["clone", "-q", "-o", "custom", "remote", "client"]);
            run(&client, &["branch", "-m", "workstation"]);
            let config = client.join(MANIFEST);
            Self {
                _tmp: tmp,
                publisher,
                client,
                config,
            }
        }
        fn push(&self) {
            commit(&self.publisher);
            run(&self.publisher, &["push", "-q", "origin", "HEAD:stable"]);
        }
        fn reject(&self, diagnostic: &str) {
            let head = revision(&self.client, "HEAD").unwrap();
            let msg = format!("{:#}", sync(&self.config).unwrap_err());
            assert!(msg.contains(diagnostic), "{msg}");
            assert_eq!(revision(&self.client, "HEAD").unwrap(), head);
        }
    }

    #[test]
    fn plain_directory_needs_no_repository() {
        let tmp = tempfile::tempdir().unwrap();
        let config = tmp.path().canonicalize().unwrap().join("fitz.toml");
        fs::write(&config, "").unwrap();
        sync(&config).unwrap();
    }

    #[test]
    fn custom_remote_upstream_and_nested_entry() {
        let f = Fixture::new();
        sync(&f.config).unwrap();
        fs::write(f.publisher.join(MANIFEST), "# new").unwrap();
        f.push();
        sync(&f.config).unwrap();
        assert_eq!(fs::read_to_string(&f.config).unwrap(), "# new");
        assert_eq!(branch(&f.client).unwrap(), "refs/heads/workstation");
        sync(&f.config).unwrap();
        fs::remove_file(f.publisher.join(MANIFEST)).unwrap();
        f.push();
        f.reject("regular configuration");
    }

    #[test]
    fn in_progress_merge_with_clean_index() {
        let f = Fixture::new();
        run(&f.client, &["checkout", "-qb", "topic"]);
        run(&f.client, &["commit", "-qm", "topic", "--allow-empty"]);
        run(&f.client, &["checkout", "-q", "workstation"]);
        run(&f.client, &["merge", "--no-commit", "--no-ff", "topic"]);
        f.reject("Git operation in progress");
    }

    #[test]
    fn dirty_untracked_unversioned_and_detached() {
        let f = Fixture::new();
        fs::write(&f.config, "# edit").unwrap();
        f.reject("dirty checkout");
        run(&f.client, &["add", MANIFEST]);
        f.reject("dirty checkout");
        run(
            &f.client,
            &[
                "restore",
                "--source=HEAD",
                "--staged",
                "--worktree",
                MANIFEST,
            ],
        );
        let untracked = f.client.join("new");
        fs::write(&untracked, "").unwrap();
        f.reject("dirty checkout");
        assert!(
            sync(&untracked)
                .unwrap_err()
                .to_string()
                .contains("tracked")
        );
        fs::remove_file(untracked).unwrap();
        run(&f.client, &["branch", "--unset-upstream"]);
        f.reject("no configured upstream");
        run(&f.client, &["checkout", "-q", "--detach"]);
        f.reject("detached HEAD");
    }

    #[test]
    fn reject_ahead_diverged_and_inaccessible_remote() {
        let f = Fixture::new();
        fs::write(f.client.join("local"), "").unwrap();
        commit(&f.client);
        f.reject("cannot fast-forward");
        fs::write(f.publisher.join("remote-change"), "").unwrap();
        f.push();
        f.reject("cannot fast-forward");
        run(&f.client, &["remote", "set-url", "custom", "../missing"]);
        f.reject("fetching configuration upstream");
    }

    #[test]
    fn incoming_file_cannot_replace_ignored_private_data() {
        let f = Fixture::new();
        let ignored = f.client.join("private-file");
        fs::write(&ignored, "private").unwrap();
        fs::write(f.publisher.join("private-file"), "incoming").unwrap();
        run(&f.publisher, &["add", "-f", "private-file"]);
        f.push();
        f.reject("fast-forwarding configuration");
        assert_eq!(fs::read_to_string(ignored).unwrap(), "private");
    }
}
