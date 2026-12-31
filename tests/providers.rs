//! Exercise native commands on an isolated PATH. Each deployment runs in
//! a child process so parallel Rust tests never share HOME or change PATH.
use fitz_cli::{Action, Platform};
use std::{env, fs, os::unix::fs::PermissionsExt, path::PathBuf, process::Command};

#[test]
fn provider_child() {
    let Ok(mode) = env::var("FITZ_TEST_PROVIDER") else {
        return;
    };
    let (platform, operation) = mode.split_once('/').unwrap();
    let platform = match platform {
        "mac" => Platform::Macos,
        "fedora" => Platform::Fedora,
        _ => unreachable!(),
    };
    let action = match operation {
        "plan" => Action::Plan { diff: false },
        "apply" => Action::Apply { prune: false },
        "update" => Action::Update { no_sync: true },
        _ => unreachable!(),
    };
    match fitz_cli::run(platform, None, None, action, false) {
        Ok(true) => (),
        Ok(false) => std::process::exit(1),
        Err(e) => {
            eprintln!("{e:#}");
            std::process::exit(1)
        }
    }
}

struct Sandbox {
    _tmp: tempfile::TempDir,
    home: PathBuf,
}

impl Sandbox {
    fn new(manifest: &str) -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().canonicalize().unwrap();
        fs::write(home.join("fitz.toml"), manifest).unwrap();
        fs::create_dir(home.join("bin")).unwrap();
        fs::write(home.join("events"), "").unwrap();
        Self { _tmp: tmp, home }
    }
    fn stub(&self, name: &str, code: &str) {
        let path = self.home.join("bin").join(name);
        fs::write(&path, format!("#!/bin/sh\nset -eu\n{code}\n")).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    }
    fn events(&self) -> String {
        fs::read_to_string(self.home.join("events")).unwrap()
    }
    fn run(&self, mode: &str, code: i32) -> String {
        let output = Command::new(env::current_exe().unwrap())
            .args(["--exact", "provider_child", "--nocapture"])
            .env_clear()
            .env("HOME", &self.home)
            .env("FITZ_CONFIG", self.home.join("fitz.toml"))
            .env("FITZ_TEST_PROVIDER", mode)
            .env("PATH", self.home.join("bin"))
            .current_dir(&self.home)
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(
            output.status.code(),
            Some(code),
            "{mode}: {stdout}\n{stderr}"
        );
        format!("{stdout}\n{stderr}")
    }
}

#[test]
fn taps_precede_install_and_check_custom_origins_offline() {
    let s = Sandbox::new(
        r#"
[sources.brew]
"team/tools"={url="https://example.org/team.git"}
[packages.brew]
editor="latest"
"#,
    );
    s.stub(
        "brew",
        r#"
case "$1" in
  tap)
    if [ "$#" = 1 ]; then
        if [ -f "$HOME/taps" ]; then /bin/cat "$HOME/taps"; fi
    else
        echo "$*" >> "$HOME/events"
        echo "$2" >> "$HOME/taps"
    fi ;;
  --repository) test "$2" = team/tools; echo "$HOME/tools" ;;
  list) if [ -f "$HOME/editor" ]; then echo editor; fi ;;
  install) echo "$*" >> "$HOME/events"; : > "$HOME/editor" ;;
  *) exit 42 ;;
esac"#,
    );
    s.stub(
        "git",
        r#"test "$*" = "--git-dir $HOME/tools/.git config --local --get-all remote.origin.url"
echo https://example.org/team.git"#,
    );
    assert!(s.run("mac/plan", 0).contains("brew tap team/tools"));
    assert_eq!(s.events(), "");
    s.run("mac/apply", 0);
    s.run("mac/apply", 0);
    let events = s.events();
    assert_eq!(
        events,
        "tap team/tools https://example.org/team.git\ninstall --formula editor\n"
    );
    s.stub("git", "echo https://example.org/another.git");
    assert!(s.run("mac/update", 1).contains("unexpected remote"));
    assert_eq!(s.events(), events);
}

#[test]
fn upgrades_require_explicit_update_and_stop_on_failure() {
    let s = Sandbox::new("[packages.brew]\neditor='latest'");
    s.stub(
        "brew",
        r#"case "$1" in
        list) echo editor ;;
        update|upgrade) echo "$*" >> "$HOME/events" ;;
        *) exit 42 ;;
    esac"#,
    );
    s.run("mac/apply", 0);
    assert_eq!(s.events(), "");
    s.run("mac/update", 0);
    assert_eq!(s.events(), "update\nupgrade\n");
    s.stub(
        "brew",
        r#"if [ "$1" = list ]; then echo editor; else echo "$*" >> "$HOME/events"; exit 6; fi"#,
    );
    s.run("mac/update", 1);
    assert_eq!(s.events(), "update\nupgrade\nupdate\n");
}

#[test]
fn dnf_flatpak_upgrade_and_unpinned_endpoint_checks() {
    let s = Sandbox::new(
        r#"
[sources.dnf]
editor={url="https://example.org/editor.repo"}
[sources.flatpak]
apps={url="https://example.org/apps.flatpakrepo"}
"#,
    );
    s.stub("rpm", "echo 'editor	noarch'");
    s.stub(
        "dnf",
        r#"test "$1" = --dump-repo-config=editor
printf 'enabled = 1\npkg_gpgcheck = 1\nsslverify = 1\nbaseurl = https://example.org/editor/\n'"#,
    );
    s.stub(
        "flatpak",
        r#"case "$1" in
        remotes) echo "apps https://example.org/apps user" ;;
        list) ;;
        update) echo "flatpak $*" >> "$HOME/events" ;;
        *) exit 42 ;;
    esac"#,
    );
    s.stub("sudo", r#"echo "$*" >> "$HOME/events""#);
    s.run("fedora/apply", 0);
    assert_eq!(s.events(), "");
    s.run("fedora/update", 0);
    let events = s.events();
    assert_eq!(
        events,
        "dnf upgrade --refresh\nflatpak update --user --assumeyes\n"
    );
    for remote in [
        "http://example.org/apps user",
        "https://example.org/apps user,no-gpg-verify",
        "https://example.org/apps disabled",
    ] {
        s.stub("flatpak", &format!("echo 'apps {remote}'"));
        assert!(s.run("fedora/update", 1).contains("review Flatpak remote"));
    }
    s.stub("dnf",r#"printf 'enabled = 1\npkg_gpgcheck = 1\nsslverify = 1\nbaseurl = http://example.org/editor/\n'"#);
    assert!(s.run("fedora/update", 1).contains("review DNF"));
    assert_eq!(s.events(), events);
}

#[test]
fn flatpak_accepts_endpoint_changes_but_requires_signatures() {
    let s = Sandbox::new(
        r#"
[sources.flatpak]
apps={url="https://example.org/apps.flatpakrepo"}
"#,
    );
    s.stub(
        "flatpak",
        r#"case "$1" in
        remotes) echo "apps https://example.org/wrong user" ;;
        list) ;;
        *) echo "$*" >> "$HOME/events" ;;
    esac"#,
    );
    s.run("fedora/apply", 0);
    s.stub(
        "flatpak",
        r#"case "$1" in
        remotes|list) ;;
        *) echo "$*" >> "$HOME/events" ;;
    esac"#,
    );
    for descriptor in [
        "Url=https://example.org/apps",
        "Url=http://example.org/apps\nGPGKey=fake",
    ] {
        s.stub(
            "curl",
            &format!(r#"printf '[Flatpak Repo]\n{descriptor}\n' >"$9""#),
        );
        assert!(
            s.run("fedora/apply", 1)
                .contains("unexpected Flatpak descriptor")
        );
    }
    assert_eq!(s.events(), "");
}

#[test]
fn dnf_rejects_unexpected_or_unverified_repo_before_enrollment() {
    let s = Sandbox::new(
        r#"
[sources.dnf]
editor={url="https://example.org/editor.repo"}
"#,
    );
    s.stub("rpm", r#"printf 'dnf5-plugins\tnoarch\n'"#);
    s.stub("curl", r#"printf '[editor]\n' >"$9""#);
    s.stub("sudo", r#"echo "$*" >> "$HOME/events""#);
    for (base, signature, tls) in [
        ("http://example.org/editor", 1, 1),
        ("https://example.org/editor", 0, 1),
        ("https://example.org/editor", 1, 0),
    ] {
        s.stub("dnf",&format!(r#"case "$1" in
            --dump-repo-config=editor) exit 0 ;;
            --setopt=reposdir=*) printf 'baseurl = {base}\nenabled = 1\npkg_gpgcheck = {signature}\nsslverify = {tls}\n' ;;
            *) exit 42 ;;
        esac"#));
        assert!(s.run("fedora/apply", 1).contains("review DNF"));
    }
    assert_eq!(s.events(), "");
}

#[test]
fn local_repo_from_profile_is_staged_once_and_drift_blocks_apply() {
    let s = Sandbox::new("include=['profiles/dev.toml']");
    fs::create_dir(s.home.join("profiles")).unwrap();
    fs::create_dir(s.home.join("repos")).unwrap();
    let profile = s.home.join("profiles/dev.toml");
    let descriptor = s.home.join("editor.repo");
    let manifest = "[sources.dnf.editor]\nfile='editor.repo'";
    fs::write(&profile, manifest).unwrap();
    s.stub("rpm", "printf 'dnf5-plugins\\tnoarch\\n'");
    s.stub(
        "dnf",
        r#"case "$1" in
        --dump-main-config) echo "reposdir = $HOME/repos,/other"; exit 0 ;;
        --dump-repo-config=editor) test -f "$HOME/repos/editor.repo" || exit 0 ;;
        --setopt=reposdir=*) test -f "${1##*=}/editor.repo" ;;
        *) exit 42 ;;
    esac
    printf 'enabled = 1\npkg_gpgcheck = 1\nsslverify = 1\nbaseurl = https://example.org/editor\n'"#,
    );
    s.stub(
        "sudo",
        r#"case "$2" in
        config-manager) /bin/cp "${4#*=}" "$HOME/repos/editor.repo"; echo add >> "$HOME/events" ;;
        makecache) ;;
        *) exit 42 ;;
    esac"#,
    );
    fs::write(&descriptor, "[other]\n").unwrap();
    assert!(s.run("fedora/plan", 1).contains("invalid DNF descriptor"));
    fs::write(
        &descriptor,
        "[editor]\nbaseurl=https://example.org/editor\n",
    )
    .unwrap();
    assert!(s.run("fedora/plan", 0).contains("repo editor"));
    assert_eq!(s.events(), "");
    s.run("fedora/apply", 0);
    s.run("fedora/apply", 0);
    fs::write(s.home.join("repos/editor.repo"), "[editor]\n").unwrap();
    assert!(s.run("fedora/apply", 1).contains("differs from"));
    assert_eq!(s.events(), "add\n");
    fs::write(
        profile,
        format!("{manifest}\nurl='https://example.org/editor.repo'"),
    )
    .unwrap();
    s.run("fedora/plan", 1);
}
