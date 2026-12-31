//! Child processes isolate environment changes even under parallel cargo test.
use fitz_cli::{Action, Platform, Scope};
use std::{
    env, fs,
    os::unix::fs::{PermissionsExt, symlink},
    path::PathBuf,
    process::{Command, Output},
};

struct Home {
    _temp: tempfile::TempDir,
    root: PathBuf,
    repo: PathBuf,
    bin: PathBuf,
}

const BASE: &str = r#"
[packages.brew]
alpha = "latest"
beta = "latest"
[packages.cask]
gamma = "latest"
[packages.dnf]
alpha = "latest"
beta = "latest"
[[files]]
mode = "link-files"
source = "config/editor"
target = "${XDG_CONFIG_HOME}/editor"
[[files]]
mode = "copy-flat"
source = "fonts"
target = "~/My Fonts"
[[files]]
mode = "link-directory"
source = "extras"
target = "~/skills/directory"
"#;

impl Home {
    fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let repo = root.join("dot files");
        let bin = root.join("bin");
        fs::create_dir(&bin).unwrap();
        symlink("/usr/bin/diff", bin.join("diff")).unwrap();
        let h = Self {
            _temp: tmp,
            root,
            repo,
            bin,
        };
        h.put("dot files/fitz.toml", BASE);
        h.put("dot files/config/editor/init", "hello\n");
        h.put("dot files/config/editor/nested/x", "config\n");
        h.put("dot files/fonts/Nested/My Font.otf", "font");
        h.put("dot files/extras/skill", "text");
        h.put("installed", "alpha\n");
        h.put("events", "");
        h.put("dot files/config/editor/.hidden", "visible");
        h.put("dot files/config/editor/.git/HEAD", "metadata");
        h.put("dot files/config/editor/.DS_Store", "metadata");
        h.put("dot files/ignored.toml", "invalid syntax");
        h.stub(
            "brew",
            r#"
case "$1" in
 list) test "$3" = -1; /bin/cat "$HOME/installed" ;;
 install) echo "$*" >> "$HOME/events"; shift 2; printf '%s\n' "$@" >> "$HOME/installed" ;;
 *) exit 99 ;;
esac"#,
        );
        h.stub(
            "rpm",
            r#"
test "$1" = -qa
while read -r item; do printf '%s\tnoarch\n' "$item"; done < "$HOME/installed""#,
        );
        h.stub("dnf", "exit 99");
        h.stub(
            "sudo",
            r#"
echo "$*" >> "$HOME/events"
test "$1 $2" = 'dnf install'
shift 2
printf '%s\n' "$@" >> "$HOME/installed""#,
        );
        h
    }
    fn put(&self, path: &str, data: &str) {
        let p = self.root.join(path);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, data).unwrap()
    }
    fn stub(&self, name: &str, data: &str) {
        self.put(
            &format!("bin/{name}"),
            &format!("#!/bin/sh\nset -eu\n{data}\n"),
        );
        fs::set_permissions(self.bin.join(name), fs::Permissions::from_mode(0o755)).unwrap();
    }
    fn read(&self, path: &str) -> String {
        fs::read_to_string(self.root.join(path)).unwrap()
    }
    fn cmd(&self, mut cmd: Command) -> Command {
        cmd.current_dir(&self.root)
            .env_clear()
            .env("HOME", &self.root)
            .env("PATH", &self.bin)
            .env("FITZ_CONFIG", self.repo.join("fitz.toml"))
            .env("GIT_CONFIG_NOSYSTEM", "1");
        cmd
    }
    fn cli(&self, args: &[&str], code: i32) -> (String, String) {
        let cmd = self
            .cmd(Command::new(env!("CARGO_BIN_EXE_fitz")))
            .args(args)
            .output()
            .unwrap();
        checked(cmd, code)
    }
    fn simulated(&self, platform: &str, action: &str, code: i32) -> (String, String) {
        self.simulated_at(platform, action, code, "fitz.toml")
    }
    fn simulated_at(
        &self,
        platform: &str,
        action: &str,
        code: i32,
        entry: &str,
    ) -> (String, String) {
        let out = self
            .cmd(Command::new(env::current_exe().unwrap()))
            .env("FITZ_CONFIG", self.repo.join(entry))
            .args(["--exact", "simulated_host", "--nocapture"])
            .env("TEST_HOST", platform)
            .env("TEST_ACTION", action)
            .output()
            .unwrap();
        checked(out, code)
    }
}
fn checked(out: Output, code: i32) -> (String, String) {
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(
        out.status.code(),
        Some(code),
        "stdout {stdout}\nstderr {stderr}"
    );
    (stdout.into_owned(), stderr.into_owned())
}

// Only this test harness accepts a simulated platform. No production override.
#[test]
fn simulated_host() {
    let Ok(os) = env::var("TEST_HOST") else {
        return;
    };
    let platform = match os.as_str() {
        "mac" => Platform::Macos,
        "fedora" => Platform::Fedora,
        "ubuntu" => Platform::Ubuntu,
        "debian" => Platform::Debian,
        "raspbian" => Platform::Raspbian,
        _ => panic!(),
    };
    let request = env::var("TEST_ACTION").unwrap();
    let (action, only) = match request.split_once(" --only ") {
        Some((action, scope)) => (
            action,
            Some(<Scope as clap::ValueEnum>::from_str(scope, false).unwrap()),
        ),
        None => (request.as_str(), None),
    };
    let action = match action {
        "plan" => Action::Plan { diff: true },
        "apply" => Action::Apply { prune: false },
        "status" => Action::Status,
        "update" => Action::Update { no_sync: false },
        "no-sync" => Action::Update { no_sync: true },
        _ => panic!(),
    };
    match fitz_cli::run(platform, None, only, action, false) {
        Ok(true) => std::process::exit(0),
        Ok(false) => std::process::exit(1),
        Err(err) => {
            eprintln!("{err:#}");
            std::process::exit(1)
        }
    }
}
#[test]
fn both_platforms() {
    for os in ["mac", "fedora"] {
        let h = Home::new();
        h.put(".config/editor/nested/x", "private\n");
        let (plan, errors) = h.simulated(os, "plan", 1);
        assert!(plan.contains("beta") && plan.contains("editor/init"));
        assert!(errors.contains("-private") && errors.contains("+config"));
        h.simulated(os, "apply", 1);
        assert_eq!(h.read("events"), "");
        assert!(!h.root.join(".config/editor/init").exists());
        assert_eq!(h.read(".config/editor/nested/x"), "private\n");
        h.put(".config/editor/nested/x", "config\n");
        h.simulated(os, "status", 1);
        h.simulated(os, "apply", 0);
        let expected = if os == "mac" {
            "install --formula beta\ninstall --cask gamma\n"
        } else {
            "dnf install beta\n"
        };
        assert_eq!(h.read("events"), expected);
        assert!(h.root.join(".config/editor/nested/x").is_symlink());
        assert_eq!(h.read(".config/editor/.hidden"), "visible");
        assert!(!h.root.join(".config/editor/.DS_Store").exists());
        assert!(!h.root.join(".config/editor/.git").exists());
        assert_eq!(h.read("My Fonts/My Font.otf"), "font");
        assert_eq!(
            fs::read_link(h.root.join("skills/directory")).unwrap(),
            h.repo.join("extras")
        );
        h.simulated(os, "status", 0);
        h.simulated(os, "apply", 0);
        assert_eq!(h.read("events"), expected);
        h.put("dot files/config/editor/init", "edited");
        assert_eq!(h.read(".config/editor/init"), "edited");
        h.put("dot files/config/editor/new", "new");
        h.simulated(os, "apply", 0);
        assert_eq!(h.read(".config/editor/new"), "new");
        h.put("My Fonts/My Font.otf", "local");
        h.simulated(os, "apply", 1);
        assert_eq!(h.read("My Fonts/My Font.otf"), "local");
    }
}

#[test]
fn bad_inputs_and_collisions() {
    let h = Home::new();
    for (extra, diagnostic) in [
        ("schema_version=2", "schema_version"),
        ("schema_version=1\nunknown=true", "unknown field"),
        (
            "schema_version=1\n[packages.brew]\n'--force'={}",
            "invalid Homebrew",
        ),
        (
            "schema_version=1\n[[files]]\nmode='link'\nsource='../escape'\ntarget='~/target'",
            "missing source",
        ),
        (
            "schema_version=1\n[[files]]\nmode='link'\nsource='extras/skill'\ntarget='~/../escape'",
            "unsafe path",
        ),
    ] {
        h.put("dot files/fitz.toml", extra);
        assert!(h.simulated("mac", "apply", 1).1.contains(diagnostic));
    }
    h.put("dot files/fitz.toml", BASE);
    h.put("dot files/fonts/Other/my font.otf", "other");
    assert!(h.simulated("mac", "apply", 1).1.contains("collision"));
    assert_eq!(h.read("events"), "");
}

#[test]
fn refuse_wrong_links_and_symlink_parents() {
    let h = Home::new();
    symlink(&h.bin, h.root.join("My Fonts")).unwrap();
    fs::create_dir(h.root.join(".config")).unwrap();
    symlink("absent", h.root.join(".config/editor")).unwrap();
    let errors = h.simulated("mac", "apply", 1).1;
    assert!(errors.contains("My Fonts") && errors.contains("editor"));
    assert_eq!(h.read("events"), "");
    assert!(!h.bin.join("My Font.otf").exists());
}
#[test]
fn fail_closed_on_queries_and_native_failures() {
    let h = Home::new();
    h.stub("brew", "echo failed >&2; exit 4");
    assert!(h.simulated("mac", "apply", 1).1.contains("failed"));
    h.stub("sudo", "exit 6");
    assert!(h.simulated("fedora", "apply", 1).1.contains('6'));
    h.stub("rpm", "exit 5");
    assert!(h.simulated("fedora", "apply", 1).1.contains('5'));
    assert!(!h.root.join(".config/editor/init").exists());
}

#[test]
fn completion_does_not_load_the_manifest() {
    let h = Home::new();
    h.put("dot files/fitz.toml", "invalid toml");
    let (script, errors) = h.cli(&["completion", "zsh"], 0);
    assert!(errors.is_empty(), "{errors}");
    assert!(script.starts_with("#compdef fitz\n"));
    for item in [
        "--config",
        "--only",
        "fonts",
        "--no-sync",
        "--no-self-update",
        "compdef _fitz fitz",
    ] {
        assert!(script.contains(item), "missing {item}");
    }
    h.cli(&["completion", "unknown"], 2);
    assert_eq!(h.read("events"), "");
}

#[test]
fn native_cli() {
    let h = Home::new();
    let help = h.cli(&["--help"], 0).0;
    assert!(help.contains("Usage: fitz "));
    assert!(help.contains("FITZ_CONFIG_DIR/config.toml"));
    assert_eq!(
        h.cli(&["--version"], 0).0.trim(),
        concat!("fitz ", env!("CARGO_PKG_VERSION"))
    );
    h.cli(&["plan", "--bogus"], 2);
    let Ok(platform) = Platform::detect() else {
        return;
    };
    // Keep a missing package after file-only deployment on every supported host.
    h.put(
        "dot files/fitz.toml",
        &format!("{BASE}\n[packages.apt]\nbeta = 'latest'\n"),
    );
    if matches!(
        platform,
        Platform::Ubuntu | Platform::Debian | Platform::Raspbian
    ) {
        h.stub("dpkg", "echo amd64");
        h.stub("dpkg-query", r#"while read -r pkg; do printf '%s\tamd64\tinstalled\n' "$pkg"; done < "$HOME/installed""#);
        h.stub(
            "sudo",
            r#"echo "$*" >> "$HOME/events"
case "$*" in
    'apt-get update --error-on=any') ;;
    'apt-get install -y --no-remove -- beta') echo beta >> "$HOME/installed" ;;
    *) exit 99 ;;
esac"#,
        );
    }
    h.cli(&["profile", "list"], 2);
    h.cli(&["plan", "--profile", "base"], 2);
    h.cli(&["apply", "--only", "files"], 0);
    assert_eq!(h.read("events"), "");
    assert_eq!(h.cli(&["status", "--only", "files"], 0).0, "");
    h.cli(&["status"], 1);
    h.cli(&["apply"], 0);
    assert_eq!(h.cli(&["apply"], 0).0, "");
    assert_eq!(h.cli(&["status"], 0).0, "");
}

#[test]
fn removed_brewfile_option_fails_before_running_homebrew() {
    let h = Home::new();
    h.put("dot files/fitz.toml", "[brew]\nbrewfiles=['Brewfile']");
    h.stub("brew", r#"echo called >> "$HOME/events""#);
    assert!(h.simulated("mac", "plan", 1).1.contains("unknown field"));
    assert_eq!(h.read("events"), "");
}

#[test]
fn fedora_source_order_and_repeat_apply() {
    let h = Home::new();
    h.put(
        "dot files/fitz.toml",
        r#"
schema_version=1
[packages.dnf]
alpha={}
beta={}
"@tools"={}
[sources.dnf]
community={copr="team/editor"}
[sources.dnf.vendor]
url="https://example.org/vendor.repo"
expected_url="https://example.org/packages"
[sources.flatpak.apps]
url="https://example.org/apps.flatpakrepo"
expected_url="https://example.org/apps"
[packages.flatpak]
"org.example.Editor" = {remote="apps"}
"#,
    );
    h.stub("dnf",r#"
case "$1" in
    -C) if [ -f "$HOME/group" ]; then echo 'tools Tools'; fi; exit 0 ;;
    --dump-variables) printf 'basearch = x86_64\nreleasever = 45\n'; exit 0 ;;
    --dump-repo-config=copr:*)
        [ -f "$HOME/copr" ] || exit 0
        echo 'baseurl = https://download.copr.fedorainfracloud.org/results/team/editor/fedora-45-x86_64/' ;;
    --dump-repo-config=vendor)
        [ -f "$HOME/vendor" ] || exit 0
        echo 'baseurl = https://example.org/packages' ;;
    --setopt=reposdir=*) echo 'baseurl = https://example.org/packages' ;;
    *) exit 55 ;;
esac
printf 'pkg_gpgcheck = 1\nsslverify = 1\n'
if [ -f "$HOME/disabled" ]; then echo 'enabled = 0'; else echo 'enabled = 1'; fi
"#);
    h.stub(
        "sudo",
        r#"
echo "$1 $2 $3" >>"$HOME/events"
case "$2" in
 install) if [ "$3" = dnf5-plugins ]; then echo dnf5-plugins >> "$HOME/installed"
          else test "$6" = "@tools"; echo beta >> "$HOME/installed"; : >"$HOME/group"; fi ;;
 config-manager) : >"$HOME/vendor" ;;
 copr) : >"$HOME/copr" ;;
 makecache) test -f "$HOME/vendor"; test -f "$HOME/copr" ;;
 *) exit 44 ;;
esac"#,
    );
    h.stub(
        "curl",
        r#"case "$7" in
  *.repo) printf '[vendor]\n' >"$9" ;;
  *.flatpakrepo) printf '[Flatpak Repo]\nUrl=https://example.org/apps\nGPGKey=fake\n' >"$9" ;;
  *) exit 42 ;;
esac"#,
    );
    h.stub("flatpak",r#"case "$1" in
 remotes) if [ -f "$HOME/remote" ]; then echo "apps https://example.org/apps"; fi ;;
 list) if [ -f "$HOME/app" ]; then /bin/cat "$HOME/app"; fi ;;
 remote-add) echo remote >>"$HOME/events"; : > "$HOME/remote" ;;
 install) test "$*" = "install --user --assumeyes --app apps org.example.Editor"; test -f "$HOME/remote"; echo flatpak >>"$HOME/events"; echo 'org.example.Editor apps' >"$HOME/app" ;;
 *) exit 33 ;;
esac"#);
    let plan = h.simulated("fedora", "plan", 0).0;
    let expected = [
        "dnf dnf5-plugins",
        "repo vendor",
        "copr team/editor",
        "dnf beta",
        "group tools",
        "flatpak-remote apps",
        "flatpak org.example.Editor",
    ];
    let actions: Vec<_> = plan
        .lines()
        .filter_map(|line| line.strip_prefix("install  "))
        .collect();
    assert_eq!(actions, expected);
    assert_eq!(h.read("events"), "");
    h.simulated("fedora", "apply", 0);
    let log = h.read("events");
    assert!(log.starts_with("dnf install dnf5-plugins\ndnf config-manager addrepo\ndnf copr enable\ndnf makecache --refresh\n"));
    assert!(log.ends_with("remote\nflatpak\n"));
    h.simulated("fedora", "apply", 0);
    h.put("app", "org.example.Editor other");
    assert!(h.simulated("fedora", "apply", 1).1.contains("origin"));
    h.put("disabled", "");
    assert!(h.simulated("fedora", "apply", 1).1.contains("review DNF"));
    assert_eq!(h.read("events"), log);
}

#[test]
fn vendor_rpm_must_pass_identity_and_digest_before_sudo() {
    let h = Home::new();
    let manifest = format!(
        "schema_version=1\n[packages.dnf.demo]\nurl='https://example.org/demo.rpm'\narch='{}'\n",
        env::consts::ARCH
    );
    h.put(
        "dot files/fitz.toml",
        &format!("{manifest}sha256='{}'", "0".repeat(64)),
    );
    h.stub("curl", r#"printf fake >"$9""#);
    h.stub("rpm", r#"if [ "$1" = -qp ]; then printf wrong; fi"#);
    assert!(
        h.simulated("fedora", "apply", 1)
            .1
            .contains("digest mismatch")
    );
    h.put("dot files/fitz.toml", &manifest);
    assert!(h.simulated("fedora", "apply", 1).1.contains("identity"));
    assert_eq!(h.read("events"), "");
}

#[test]
fn preserve_files_after_partial_transaction_and_resume() {
    let h = Home::new();
    h.stub(
        "brew",
        r#"case "$1 $2" in
    'list --formula') /bin/cat "$HOME/installed" ;;
    'list --cask') ;;
    'install --formula') echo beta >> "$HOME/installed" ;;
    'install --cask') exit 8 ;;
    *) exit 1 ;;
esac"#,
    );
    h.simulated("mac", "apply", 1);
    assert_eq!(h.read("installed"), "alpha\nbeta\n");
    assert!(!h.root.join(".config/editor/init").exists());
    h.stub(
        "brew",
        r#"case "$1 $2" in
    'list --formula') /bin/cat "$HOME/installed" ;;
    'list --cask') if [ -f "$HOME/cask" ]; then echo gamma; fi ;;
    'install --cask') : > "$HOME/cask" ;;
    *) exit 1 ;;
esac"#,
    );
    h.simulated("mac", "apply", 0);
    assert_eq!(h.read(".config/editor/init"), "hello\n");
}

#[test]
fn automatic_adoption_preserves_hard_links() {
    let h = Home::new();
    h.put(".config/editor/init", "hello\n");
    fs::hard_link(h.root.join(".config/editor/init"), h.root.join("backup")).unwrap();
    assert!(h.simulated("mac", "apply", 1).1.contains("hard link"));
    assert_eq!(h.read("events"), "");
    fs::remove_file(h.root.join("backup")).unwrap();
    assert!(h.simulated("mac", "plan", 0).0.contains("adopt"));
    h.simulated("mac", "apply", 0);
    assert!(h.root.join(".config/editor/init").is_symlink());
}

#[test]
fn file_targets_may_not_clobber_sources_or_manifests() {
    let h = Home::new();
    for target in ["~/DOT FILES/extras/skill", "~/dot files/fitz.toml"] {
        h.put(
            "dot files/fitz.toml",
            &format!("[[files]]\nsource='extras/skill'\nmode='link'\ntarget='{target}'"),
        );
        assert!(h.simulated("mac", "apply", 1).1.contains("overlaps input"));
    }
}

#[test]
fn ignored_architecture_and_conflicting_source_definitions() {
    let h = Home::new();
    let other = if env::consts::ARCH == "x86_64" {
        "aarch64"
    } else {
        "x86_64"
    };
    let manifest = format!(
        "schema_version=1\n[packages.dnf]\nalpha={{}}\n[packages.dnf.vendor]\narch='{other}'\nurl='https://example.org/a.rpm'"
    );
    h.put("dot files/fitz.toml", &manifest);
    h.simulated("fedora", "status", 0);
    let declaration = "[sources.dnf.editor]\nexpected_url='https://example.org/r'\n";
    h.put(
        "dot files/a.toml",
        &format!("{declaration}url='https://example.org/1.repo'"),
    );
    h.put(
        "dot files/b.toml",
        &format!("{declaration}url='https://example.org/2.repo'"),
    );
    h.put("dot files/fitz.toml", "include=['a.toml','b.toml']");
    let (_, err) = h.simulated("fedora", "apply", 1);
    assert!(err.contains("a.toml") && err.contains("b.toml"));
    assert_eq!(h.read("events"), "");
}

#[test]
fn native_arch_package_selection_and_repository_expansion() {
    let h = Home::new();
    let arch = env::consts::ARCH;
    let other = if arch == "aarch64" {
        "x86_64"
    } else {
        "aarch64"
    };
    h.put(
        "dot files/fitz.toml",
        &format!(
            r#"
schema_version=1
[packages.dnf]
native={{arch="{arch}"}}
foreign={{arch="{other}"}}
[sources.dnf.repo]
url="https://example.org/source.repo"
expected_url="https://example.org/packages/$basearch"
"#
        ),
    );
    h.stub("dnf",&format!("printf 'enabled = 1\\nsslverify = 1\\npkg_gpgcheck = 1\\nbaseurl = https://example.org/packages/{arch}\\n'"));
    let (plan, _) = h.simulated("fedora", "plan", 0);
    assert!(plan.contains("dnf native") && !plan.contains("foreign"));
}

#[test]
fn init_preserves_existing_manifest_and_respects_explicit_path() {
    let h = Home::new();
    h.cli(&["init"], 1);
    assert_eq!(h.read("dot files/fitz.toml"), BASE);
    h.cli(&["init", "--config", "new.toml"], 0);
    let settings: toml::Value = toml::from_str(&h.read("new.toml")).unwrap();
    assert_eq!(settings.as_table().unwrap().len(), 1);
    for section in ["brew", "cask", "dnf"] {
        assert!(settings["packages"][section].as_table().unwrap().is_empty());
    }
    assert_eq!(h.read("events"), "");
}

#[test]
fn init_honors_xdg_and_rejects_existing_symlink() {
    let h = Home::new();
    let run = || {
        h.cmd(Command::new(env!("CARGO_BIN_EXE_fitz")))
            .env_remove("FITZ_CONFIG")
            .env("XDG_CONFIG_HOME", h.root.join("custom"))
            .arg("init")
            .output()
            .unwrap()
    };
    checked(run(), 0);
    let config = h.root.join("custom/fitz/config.toml");
    assert!(config.is_file());
    fs::remove_file(&config).unwrap();
    symlink(h.root.join("absent"), &config).unwrap();
    checked(run(), 1);
    assert!(!h.root.join("absent").exists());
}

#[test]
fn flatpak_only_never_runs_dnf_or_rpm() {
    let h = Home::new();
    h.put(
        "dot files/fitz.toml",
        r#"schema_version=1
[sources.flatpak.apps]
url="https://example.org/apps.flatpakrepo"
expected_url="https://example.org/apps"
[packages.flatpak]
"org.example.Editor" = {remote="apps"}"#,
    );
    for tool in ["rpm", "dnf", "sudo"] {
        fs::remove_file(h.bin.join(tool)).unwrap();
    }
    h.stub(
        "flatpak",
        r#"case "$1" in
 remotes) echo "apps https://example.org/apps" ;;
 list) echo 'org.example.Editor apps' ;;
 *) exit 33 ;;
esac"#,
    );
    h.simulated("fedora", "apply", 0);
}

#[test]
fn dnf_variants_and_invalid_options() {
    let h = Home::new();
    let manifest = "dot files/fitz.toml";
    for bad in [
        "[]",
        "[{arch='aarch64'}, {arch='aarch64'}]",
        "[{}, {arch='x86_64'}]",
        "{version='2.0'}",
        "{arch='arm64'}",
        "{sha256='bad'}",
        "{url='http://example.org'}",
    ] {
        h.put(
            manifest,
            &format!("schema_version=1\n[packages.dnf]\ndemo={bad}"),
        );
        h.simulated("fedora", "apply", 1);
    }
    h.put(
        manifest,
        r#"schema_version=1
[packages.dnf]
demo = [
 {arch="x86_64",url="https://example.org/x86_64.rpm"},
 {arch="aarch64",url="https://example.org/aarch64.rpm"},
]"#,
    );
    h.stub(
        "curl",
        &format!(
            r#"test "$7" = "https://example.org/{}.rpm"; printf fake >"$9""#,
            env::consts::ARCH
        ),
    );
    h.stub("rpm", r#"if [ "$1" = -qp ]; then printf wrong; fi"#);
    assert!(h.simulated("fedora", "apply", 1).1.contains("identity"));
    assert_eq!(h.read("events"), "");
}

#[test]
fn nested_includes_globs_are_lexical_local_and_unique() {
    let h = Home::new();
    h.put(
        "dot files/fitz.toml",
        "include=['parts/*.toml','parts/b.toml']",
    );
    h.put("dot files/parts/.ignored.toml", "invalid");
    h.put("dot files/parts/b.toml","include=['../shared.toml']\n[[files]]\nsource='../extras/skill'\ntarget='~/second'\nmode='link'");
    h.put("dot files/shared.toml", "[packages.brew]\nalpha='latest'");
    h.put(
        "dot files/parts/a.toml",
        "[[files]]\nsource='../config/editor/init'\ntarget='~/first'\nmode='copy'",
    );
    let plan = h.simulated("mac", "plan", 0).0;
    assert!(plan.find("~/first").unwrap() < plan.find("~/second").unwrap());
    assert_eq!(plan.matches("~/second").count(), 1);
    h.simulated("mac", "apply", 0);
    assert_eq!(h.read("first"), "hello\n");
    assert_eq!(
        fs::read_link(h.root.join("second")).unwrap(),
        h.repo.join("extras/skill")
    );
    h.simulated("mac", "status", 0);
}

#[test]
fn bad_includes_and_file_collisions_prevent_installation() {
    let h = Home::new();
    for (child, expected) in [
        ("include=['../fitz.toml']", "circular include"),
        ("include=['missing.toml']", "missing.toml"),
        ("include=['**/*.toml']", "one '*'"),
        (
            "[[files]]\nmode='link'\nsource='../extras/skill'\ntarget='~/out'",
            "collision",
        ),
        (
            "[[files]]\nmode='link'\nsource='../extras/skill'\ntarget='~/out/sub'",
            "overlapping",
        ),
        ("some_setting=true", "unknown field"),
    ] {
        h.put("dot files/fitz.toml","include=['parts/extra.toml']\n[packages.brew]\nbeta='latest'\n[[files]]\nmode='copy'\nsource='config/editor/init'\ntarget='~/out'");
        h.put("dot files/parts/extra.toml", child);
        let err = h.simulated("mac", "apply", 1).1;
        assert!(
            err.contains(expected) && err.contains("extra.toml"),
            "{err}"
        );
        assert!(!h.root.join("out").exists());
        assert_eq!(h.read("events"), "");
    }
}

#[test]
fn refuse_symlink_inputs_and_special_files_before_packages() {
    let h = Home::new();
    let link = h.repo.join("config/editor/loop");
    symlink(&h.repo, &link).unwrap();
    assert!(h.simulated("mac", "apply", 1).1.contains("symlink"));
    fs::remove_file(&link).unwrap();
    assert!(
        Command::new("mkfifo")
            .arg(h.repo.join("config/editor/pipe"))
            .status()
            .unwrap()
            .success()
    );
    assert!(h.simulated("mac", "apply", 1).1.contains("special file"));
    symlink("ignored.toml", h.repo.join("other.toml")).unwrap();
    h.put("dot files/fitz.toml", "include=['other.toml']");
    assert!(h.simulated("mac", "apply", 1).1.contains("symlink"));
    assert_eq!(h.read("events"), "");
}

#[test]
fn update_preflights_and_no_sync_bypasses_git() {
    let h = Home::new();
    h.stub(
        "brew",
        r#"case "$1" in
        list) /bin/cat "$HOME/installed" ;;
        update|upgrade) echo "$*" >> "$HOME/events" ;;
        *) exit 42 ;;
    esac"#,
    );
    h.put(
        "dot files/fitz.toml",
        "[packages.brew]\nalpha='latest'\n[[files]]\nsource='extras/skill'\ntarget='~/out'\nmode='link'",
    );
    h.put("out", "user content");
    h.simulated("mac", "update", 1);
    assert_eq!(h.read("events"), "");
    fs::remove_file(h.root.join("out")).unwrap();
    h.simulated("mac", "update", 0);
    assert_eq!(h.read("events"), "update\nupgrade\n");
    h.put("dot files/.git", "gitdir: absent");
    assert!(
        h.simulated("mac", "update", 1)
            .1
            .contains("Git is required")
    );
    h.simulated("mac", "no-sync", 0);
    assert_eq!(h.read("events"), "update\nupgrade\nupdate\nupgrade\n");
}

#[test]
fn update_deploys_fetched_manifest_on_first_run() {
    let h = Home::new();
    // Keep real Git restricted to a temporary publisher and clone.
    symlink("/usr/bin/git", h.bin.join("git")).unwrap();
    let git = |cwd: &str, args: &[&str]| {
        checked(
            h.cmd(Command::new("/usr/bin/git"))
                .current_dir(h.root.join(cwd))
                .args([
                    "-c",
                    "user.name=Example",
                    "-c",
                    "user.email=user@example.org",
                ])
                .args(args)
                .output()
                .unwrap(),
            0,
        );
    };
    git(
        ".",
        &["init", "-q", "--bare", "--initial-branch=main", "remote"],
    );
    git(".", &["clone", "-q", "remote", "publisher"]);
    h.put("publisher/fitz.toml", "# initial");
    let push = || {
        git("publisher", &["add", "."]);
        git("publisher", &["commit", "-qm", "publish"]);
        git("publisher", &["push", "-qu", "origin", "main"]);
    };
    push();
    fs::rename(&h.repo, h.root.join("unused")).unwrap();
    git(".", &["clone", "-q", "remote", "dot files"]);
    h.put("publisher/fitz.toml", "include=['part.toml']");
    h.put(
        "publisher/part.toml",
        "[[files]]\nmode='link'\nsource='new-file'\ntarget='~/out'",
    );
    h.put("publisher/new-file", "updated");
    push();
    h.simulated("mac", "no-sync", 0);
    assert!(!h.root.join("out").exists());
    let log = h.simulated("mac", "update", 0).0;
    assert!(log.contains("Updated configuration on main") && log.contains(" -> "));
    assert_eq!(h.read("out"), "updated");
    assert!(
        h.simulated("mac", "update", 0)
            .0
            .contains("on main is up to date")
    );
    h.simulated("mac", "status", 0);
    assert_eq!(h.read("events"), "");
}

#[test]
fn discovery_prefers_cli_then_file_then_directory_then_xdg() {
    let h = Home::new();
    let init = || {
        let mut c = h.cmd(Command::new(env!("CARGO_BIN_EXE_fitz")));
        c.arg("init")
            .env("FITZ_CONFIG_DIR", "alternate home")
            .env("FITZ_CONFIG", "file.toml")
            .env("XDG_CONFIG_HOME", h.root.join("xdg"));
        c
    };
    checked(
        init().args(["--config", "explicit.toml"]).output().unwrap(),
        0,
    );
    assert!(h.root.join("explicit.toml").is_file());
    checked(init().output().unwrap(), 0);
    assert!(h.root.join("file.toml").is_file());
    checked(init().env_remove("FITZ_CONFIG").output().unwrap(), 0);
    assert!(h.root.join("alternate home/config.toml").is_file());
    assert!(!h.root.join("xdg").exists());
}

#[test]
fn automatic_fragments_use_root_paths_and_preserve_local_files() {
    let h = Home::new();
    h.put("dot files/config.toml", "include=['conf.d/00.toml']");
    h.put("dot files/conf.d/00.toml", "include=['shared.toml']");
    h.put(
        "dot files/shared.toml",
        "[[files]]\nsource='extras/skill'\ntarget='~/first'\nmode='link'",
    );
    h.put(
        "dot files/conf.d/20.toml",
        "[[files]]\nsource='extras/skill'\ntarget='~/last'\nmode='link'",
    );
    h.put(
        "dot files/conf.d/10.toml",
        r#"[[files]]
mode = "link-files"
source = "config"
target = "${XDG_CONFIG_HOME}"
"#,
    );
    h.put("dot files/conf.d/.disabled.toml", "invalid syntax");
    h.put(".config/editor/init.local", "private");
    let run = |action| h.simulated_at("mac", action, 0, "config.toml").0;
    let plan = run("plan");
    assert_eq!(plan.matches("~/first").count(), 1);
    let middle = plan.find("~/.config/editor/init").unwrap();
    assert!(plan.find("~/first").unwrap() < middle && middle < plan.find("~/last").unwrap());
    run("apply");
    assert!(h.root.join(".config/editor/init").is_symlink());
    assert!(!h.root.join(".config/editor").is_symlink());
    assert_eq!(h.read(".config/editor/init.local"), "private");
    assert!(!run("apply").contains("link "));
    run("status");
}

#[test]
fn broken_fragments_block_the_default_entry_only() {
    let h = Home::new();
    h.put("dot files/config.toml", "[packages.brew]\nbeta='latest'");
    h.put("dot files/conf.d/bad.toml", "include=['config.toml']");
    let run = || h.simulated_at("mac", "apply", 1, "config.toml").1;
    assert!(run().contains("circular include"));
    h.put("dot files/conf.d/bad.toml", "invalid syntax");
    assert!(run().contains("bad.toml"));
    fs::rename(h.repo.join("conf.d"), h.repo.join("elsewhere")).unwrap();
    symlink("elsewhere", h.repo.join("conf.d")).unwrap();
    assert!(run().contains("symlink"));
    assert_eq!(h.read("events"), "");
    h.simulated("mac", "plan", 0);
}

#[test]
fn root_targets_reject_single_files_and_manifest_overlap() {
    let h = Home::new();
    for mode in ["link", "copy", "link-directory"] {
        h.put(
            "dot files/fitz.toml",
            &format!("[[files]]\nmode='{mode}'\nsource='extras'\ntarget='${{XDG_CONFIG_HOME}}'"),
        );
        assert!(h.simulated("mac", "plan", 1).1.contains("unsafe path"));
    }
    h.put(
        "dot files/config/dot files/fitz.toml",
        "would overwrite input",
    );
    h.put(
        "dot files/fitz.toml",
        "[[files]]\nmode='link-files'\nsource='config'\ntarget='~'",
    );
    assert!(h.simulated("mac", "apply", 1).1.contains("overlaps input"));
}

fn archive(h: &Home, name: &str, entries: &[(&str, &str)]) {
    use std::io::Write;
    let mut zip = zip::ZipWriter::new(fs::File::create(h.repo.join(name)).unwrap());
    for (file, contents) in entries {
        zip.start_file(*file, zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(contents.as_bytes()).unwrap();
    }
    zip.finish().unwrap();
}

#[test]
fn font_families_deploy_once_and_refresh_only_on_fedora() {
    for (host, selected, skipped) in [
        ("mac", "Library/Fonts", ".local/share/fonts"),
        ("fedora", ".local/share/fonts", "Library/Fonts"),
    ] {
        let h = Home::new();
        h.put(
            "dot files/fitz.toml",
            "[fonts]\nA={source='a.zip'}\nB={source='b.zip'}",
        );
        archive(
            &h,
            "a.zip",
            &[("Nested/My Font.otf", "font"), ("README", "skip")],
        );
        archive(&h, "b.zip", &[("B.TTF", "bold")]);
        h.stub("fc-cache", r#"echo "$*" >> "$HOME/events""#);
        let plan = h.simulated(host, "plan", 0).0;
        assert_eq!(plan.matches("font     ").count(), 2, "{plan}");
        assert!(!plan.contains("README"));
        h.simulated(host, "status", 1);
        assert_eq!(h.read("events"), "");
        h.simulated(host, "apply", 0);
        let folder = h.root.join(selected);
        assert_eq!(
            fs::read_to_string(folder.join("My Font.otf")).unwrap(),
            "font"
        );
        assert_eq!(fs::read_to_string(folder.join("B.TTF")).unwrap(), "bold");
        assert_eq!(fs::read_dir(&folder).unwrap().count(), 2);
        assert!(!h.root.join(skipped).exists());
        h.simulated(host, "status", 0);
        assert!(!h.simulated(host, "apply", 0).0.contains("font     "));
        assert_eq!(h.read("events"), if host == "fedora" { "-f\n" } else { "" });
        if host == "fedora" {
            archive(&h, "b.zip", &[("B.TTF", "bold"), ("C.ttf", "other")]);
            h.stub("fc-cache", "exit 3");
            assert!(h.simulated(host, "no-sync", 1).1.contains("fc-cache -f"));
        }
    }
}

#[test]
fn duplicate_zip_member_names_block_font_deployment() {
    let h = Home::new();
    h.put("dot files/fitz.toml", "[fonts]\nDemo={source='a.zip'}");
    archive(&h, "a.zip", &[("A.ttf", "first"), ("B.ttf", "second")]);

    // ZipWriter rejects duplicates. Rename both the local and central headers.
    let path = h.repo.join("a.zip");
    let mut bytes = fs::read(&path).unwrap();
    let offsets: Vec<_> = bytes
        .windows(5)
        .enumerate()
        .filter_map(|(i, name)| (name == b"B.ttf").then_some(i))
        .collect();
    assert_eq!(offsets.len(), 2);
    for offset in offsets {
        bytes[offset] = b'A';
    }
    fs::write(path, bytes).unwrap();

    let error = h.simulated("mac", "apply", 1).1;
    assert!(error.contains("duplicate file names"), "{error}");
    assert!(!h.root.join("Library/Fonts").exists());
}

#[test]
fn font_preflight_is_isolated_and_preserves_existing_files() {
    let h = Home::new();
    h.put("dot files/fitz.toml", "[fonts]\nDemo={source='a.zip'}\n[[files]]\nmode='copy'\nsource='extras/skill'\ntarget='~/.local/share/fonts/ordinary'");
    h.simulated("fedora", "plan --only files", 0);
    h.simulated("fedora", "plan --only packages", 0);
    h.simulated("fedora", "plan --only fonts", 1);
    for entries in [
        vec![("../outside.ttf", "bad")],
        vec![("notes", "text")],
        vec![("a/X.ttf", "a"), ("b/X.ttf", "b")],
    ] {
        archive(&h, "a.zip", &entries);
        h.simulated("fedora", "apply", 1);
        assert!(!h.root.join(".local").exists());
    }
    archive(&h, "a.zip", &[("A.ttf", "a"), ("B.ttf", "b")]);
    h.put(".local/share/fonts/B.ttf", "local");
    assert!(
        h.simulated("fedora", "apply", 1)
            .1
            .contains("different contents")
    );
    assert_eq!(h.read(".local/share/fonts/B.ttf"), "local");
    assert!(!h.root.join(".local/share/fonts/A.ttf").exists());
    h.put(".local/share/fonts/A.ttf", "a");
    h.put(".local/share/fonts/B.ttf", "b");
    h.simulated("fedora", "apply", 0);
    assert_eq!(h.read(".local/share/fonts/ordinary"), "text");
}

#[test]
fn remote_fonts_require_pinned_https() {
    use sha2::{Digest, Sha256};
    let h = Home::new();
    archive(&h, "a.zip", &[("A.ttf", "font")]);
    let pin = format!(
        "{:x}",
        Sha256::digest(fs::read(h.repo.join("a.zip")).unwrap())
    );
    h.stub(
        "curl",
        r#"test "$7" = https://example.org/a.zip
test "$8" = -o
/bin/cp "$HOME/dot files/a.zip" "$9""#,
    );
    for (scheme, hash, code) in [
        ("http", pin.clone(), 1),
        ("https", "0".repeat(64), 1),
        ("https", pin, 0),
    ] {
        h.put(
            "dot files/fitz.toml",
            &format!("[fonts.Demo]\nsource='{scheme}://example.org/a.zip'\nsha256='{hash}'"),
        );
        h.simulated("mac", "apply", code);
        assert_eq!(h.root.join("Library/Fonts/A.ttf").exists(), code == 0);
    }
}

#[test]
fn file_filters_are_independent_and_all_must_match() {
    let native = env::consts::ARCH;
    let other = if native == "aarch64" {
        "x86_64"
    } else {
        "aarch64"
    };
    for host in ["mac", "fedora"] {
        let h = Home::new();
        h.put(
            "dot files/fitz.toml",
            &format!(
                r#"
[[files]]
mode = "link"
source = "extras/skill"
target = "~/native"
arch = "{native}"

[[files]]
mode = "copy"
source = "extras/skill"
target = "~/distro"
distro = "fedora"

[[files]]
mode = "link-directory"
source = "extras"
target = "~/combined"
os = "linux"
distro = "fedora"
arch = "{native}"

[[files]]
mode = "link-files"
source = "absent-other-arch"
target = "~/native"
os = "linux"
distro = "fedora"
arch = "{other}"

[[files]]
mode = "copy-files"
source = "absent-other-distro"
target = "~/distro"
os = "linux"
distro = "debian"
arch = "{native}"
"#
            ),
        );
        h.simulated(host, "apply", 0);
        assert!(h.root.join("native").is_symlink());
        assert_eq!(h.root.join("distro").exists(), host == "fedora");
        assert_eq!(h.root.join("combined").is_symlink(), host == "fedora");
    }
}

#[test]
fn invalid_file_filters_block_deployment() {
    let h = Home::new();
    for (filter, error) in [
        ("platform='fedora'", "unknown field"),
        ("os='fedora'", "unknown variant"),
        ("os='macos'\ndistro='fedora'", "distro requires Linux"),
        ("distro=''", "invalid distro ID"),
        ("distro='Fedora Linux'", "invalid distro ID"),
        ("os='linux'\narch='arm64'", "invalid architecture"),
    ] {
        h.put(
            "dot files/fitz.toml",
            &format!(
                "[[files]]\nmode='link'\nsource='extras/skill'\ntarget='~/selected'\n{filter}"
            ),
        );
        let message = h.simulated("mac", "apply", 1).1;
        assert!(message.contains(error), "{filter}: {message}");
        assert!(!h.root.join("selected").exists());
    }
}

#[test]
fn only_the_standard_entry_discovers_config_local() {
    let h = Home::new();
    h.put("dot files/config.toml", "");
    h.put(
        "dot files/config.local.toml",
        "include = ['profiles/dev.toml']",
    );
    h.put(
        "dot files/profiles/dev.toml",
        "[packages.brew]\neditor='latest'",
    );
    h.put(
        "dot files/profiles/dev.local.toml",
        "[packages.brew]\nwork='latest'",
    );
    h.put("dot files/work.local.toml", "invalid");
    h.put("dot files/custom.toml", "");
    h.put("dot files/custom.local.toml", "invalid");
    let plan = h.simulated_at("mac", "plan", 0, "config.toml").0;
    assert!(plan.contains("editor") && !plan.contains("formula work"));
    h.simulated_at("mac", "status", 0, "custom.toml");
    h.put(
        "dot files/conf.d/base.toml",
        "include=['profiles/dev.local.toml']",
    );
    let plan = h.simulated_at("mac", "plan", 0, "config.toml").0;
    assert_eq!(plan.matches("formula work").count(), 1);
    assert!(plan.contains("editor"));
    h.put("dot files/config.local.toml", "include=['config.toml']");
    assert!(
        h.simulated_at("mac", "plan", 1, "config.toml")
            .1
            .contains("circular")
    );
}

#[test]
fn installers_are_filtered_literal_and_repeatable() {
    let h = Home::new();
    h.put(
        "dot files/fitz.toml",
        r#"
[installers.tool]
url="https://example.org/install"
shell="bash"
args=["--option", "two words"]
env={ DEST="${HOME}/tool path", VALUE="$(exit 1)" }
executable="~/tool path"
distro="fedora"
"#,
    );
    h.stub("curl",r#"
test "$1 $2 $3 $4 $5 $6 $7 $8" = "-q --proto =https --proto-redir =https -gfsSL https://example.org/install -o"
echo fetch >> "$HOME/events"
/bin/cat > "$9" <<'EOF'
set -eu
[[ "$1" == --option && "$2" == "two words" && "$VALUE" == '$(exit 1)' ]]
echo installed >> "$HOME/events"
echo tool > "$DEST"
/bin/chmod +x "$DEST"
EOF"#);
    h.simulated("mac", "apply", 0);
    h.simulated("fedora", "apply --only files", 0);
    assert!(
        h.simulated("fedora", "plan --only installers", 0)
            .0
            .contains("installer tool")
    );
    h.simulated("fedora", "status", 1);
    assert_eq!(h.read("events"), "");
    h.simulated("fedora", "apply --only installers", 0);
    h.simulated("fedora", "apply", 0);
    h.simulated("fedora", "no-sync", 0);
    h.simulated("fedora", "status", 0);
    assert_eq!(h.read("events"), "fetch\ninstalled\n");
}

#[test]
fn failed_downloads_never_execute_and_installers_must_provide_the_command() {
    let h = Home::new();
    h.put(
        "dot files/fitz.toml",
        "[installers.demo]\nurl='https://example.org/install'",
    );
    for (stub, error) in [
        (
            r#"echo 'echo partial >> "$HOME/events"' > "$9"; exit 18"#,
            "curl",
        ),
        ("exit 0", "empty installer"),
        (r#"echo 'exit 8' > "$9""#, "installer exited"),
        (r#"echo ':' > "$9""#, "did not provide"),
    ] {
        h.stub("curl", stub);
        let err = h.simulated("mac", "apply", 1).1;
        assert!(err.contains(error), "{err}");
        assert_eq!(h.read("events"), "");
    }
    h.stub("demo", "exit 99");
    h.simulated("mac", "apply", 0);
    for invalid in [
        "url='http://bad'",
        "url='https://test'\nshell='fish'",
        "url='https://test'\nenv={'bad-key'='value'}",
    ] {
        h.put(
            "dot files/fitz.toml",
            &format!("[installers.demo]\n{invalid}"),
        );
        h.simulated("mac", "plan", 1);
    }
}

#[test]
fn profiles_preserve_other_settings_and_do_not_deploy() {
    let h = Home::new();
    h.put("dot files/config.toml", "");
    h.put(
        "dot files/profiles/dev.toml",
        "[packages.brew]\neditor='latest'",
    );
    h.put("dot files/profiles/dev.local.toml", "invalid");
    let cli = |args: &[&str], code| {
        h.cli(
            &[&["--config", "dot files/config.toml", "profiles"][..], args].concat(),
            code,
        )
    };
    let local = "dot files/config.local.toml";
    let help = h.cli(&["profiles"], 0).0;
    assert!(
        help.contains("Usage: fitz profiles") && help.contains("status"),
        "{help}"
    );
    assert_eq!(help, h.cli(&["profiles", "--help"], 0).0);
    h.put("dot files/profiles/apps.toml", "");
    assert_eq!(cli(&["list"], 0).0, "apps\ndev\n");
    assert_eq!(cli(&["status"], 0).0, "");
    cli(&["enable", "dev"], 0);
    let added = h.read(local);
    assert!(added.contains("profiles/dev.toml"));
    cli(&["enable", "dev"], 0);
    assert_eq!(added, h.read(local));
    assert_eq!(cli(&["list"], 0).0, "apps\ndev (active)\n");
    assert_eq!(cli(&["status"], 0).0, "dev\n");
    h.put("dot files/work.toml", "");
    h.put(local,"# local\ninclude=['work.toml', 'profiles/dev.toml'] # keep\n[packages.brew]\nother = 'latest'\n");
    cli(&["disable", "dev"], 0);
    let after = h.read(local);
    for keep in ["# local", "work.toml", "# keep", "other = 'latest'"] {
        assert!(after.contains(keep), "{after}");
    }
    cli(&["disable", "dev"], 0);
    cli(&["enable", "../dev"], 1);
    h.put("dot files/profiles/bad.toml", "broken");
    cli(&["enable", "bad"], 1);
    assert_eq!(h.read(local), after);
    h.put("dot files/config.toml", "include=['profiles/dev.toml']");
    assert!(cli(&["disable", "dev"], 1).1.contains("another include"));
    assert_eq!(h.read(local), after);
    assert_eq!(h.read("events"), "");
    fs::remove_file(h.root.join(local)).unwrap();
    symlink("work.toml", h.root.join(local)).unwrap();
    cli(&["enable", "dev"], 1);
    assert_eq!(h.read("dot files/work.toml"), "");
}

#[test]
fn removed_local_profiles_warn_and_do_not_block_other_selections() {
    let h = Home::new();
    let local = "dot files/config.local.toml";
    let cli = |args: &[&str], code| {
        h.cli(
            &[&["--config", "dot files/config.toml", "profiles"][..], args].concat(),
            code,
        )
    };
    h.put("dot files/config.toml", "");
    h.put("dot files/profiles/dev.toml", "");
    let selection = "include=['profiles/retired.toml', 'profiles/dev.toml']";
    h.put(local, selection);
    let (list, warning) = cli(&["list"], 0);
    assert_eq!(list, "dev (active)\n");
    assert!(warning.contains("ignoring missing profile") && warning.contains("retired.toml"));
    assert_eq!(cli(&["status"], 0).0, "dev\n");
    for action in ["plan", "status", "apply", "no-sync"] {
        let (_, warning) = h.simulated_at("mac", action, 0, "config.toml");
        assert!(warning.contains("ignoring missing profile"), "{warning}");
    }
    assert_eq!(h.read(local), selection);
    h.put("dot files/profiles/new.toml", "");
    cli(&["enable", "new"], 0);
    assert_eq!(cli(&["status"], 0).0, "dev\nnew\n");
    cli(&["disable", "dev"], 0);
    assert_eq!(cli(&["status"], 0).0, "new\n");
    cli(&["enable", "retired"], 1);
    cli(&["disable", "retired"], 0);
    assert_eq!(cli(&["status"], 0), ("new\n".into(), String::new()));
    let cleaned = h.read(local);
    assert!(!cleaned.contains("retired"));
    assert!(
        cli(&["disable", "retired"], 1)
            .1
            .contains("unknown profile")
    );
    assert_eq!(h.read(local), cleaned);

    // Existing but malformed, non-regular or unsafe profiles are not ignored.
    h.put(local, "include=['profiles/bad.toml']");
    h.put("dot files/profiles/bad.toml", "invalid");
    cli(&["list"], 1);
    fs::remove_file(h.repo.join("profiles/bad.toml")).unwrap();
    symlink("does-not-exist", h.repo.join("profiles/bad.toml")).unwrap();
    cli(&["list"], 1);

    cli(&["disable", "bad"], 1);
    assert_eq!(h.read(local), "include=['profiles/bad.toml']");

    for include in [
        "missing.toml",
        "profiles/private.local.toml",
        "profiles/../missing.toml",
    ] {
        h.put(local, &format!("include=['{include}']"));
        cli(&["list"], 1);
    }
    h.put(local, "");
    h.put("dot files/config.toml", "include=['profiles/retired.toml']");
    cli(&["list"], 1);
    h.put("dot files/config.toml", "");
    fs::remove_dir_all(h.repo.join("profiles")).unwrap();
    h.put(local, "include=['profiles/retired.toml']");
    assert!(cli(&["list"], 0).1.contains("ignoring missing profile"));
    cli(&["disable", "retired"], 0);
    assert!(!h.read(local).contains("retired"));
    assert_eq!(h.read("events"), "");
}

#[test]
fn apt_inventory_install_update_and_failure() {
    for host in ["ubuntu", "debian", "raspbian"] {
        let h = Home::new();
        h.put("dot files/fitz.toml","[packages.apt]\nalpha='latest'\nbeta='latest'\ncommon='latest'\n[packages.dnf]\nwrong='latest'");
        h.put("inventory","alpha\tarm64\tinstalled\nbeta\tarm64\tconfig-files\nbeta\tamd64\tinstalled\ncommon\tall\tinstalled\n");
        h.stub("dpkg", "test \"$1\" = --print-architecture; echo arm64");
        h.stub(
            "dpkg-query",
            r#"test "$1" = -W
/bin/cat "$HOME/inventory""#,
        );
        h.stub(
            "sudo",
            r#"echo "$*" >> "$HOME/events"
case "$*" in
 'apt-get update --error-on=any'|'apt-get upgrade -y') ;;
 'apt-get install -y --no-remove -- beta') printf 'beta\tarm64\tinstalled\n' >> "$HOME/inventory" ;;
 *) exit 99 ;;
esac"#,
        );
        let plan = h.simulated(host, "plan", 0).0;
        assert!(
            plan.contains("install  apt beta")
                && !plan.contains("alpha")
                && !plan.contains("wrong")
        );
        h.simulated(host, "status", 1);
        h.simulated(host, "apply --only files", 0);
        assert_eq!(h.read("events"), "");
        h.simulated(host, "apply", 0);
        h.simulated(host, "apply", 0);
        h.simulated(host, "status", 0);
        assert_eq!(
            h.read("events"),
            "apt-get update --error-on=any\napt-get install -y --no-remove -- beta\n"
        );
        h.put("events", "");
        let log = h.simulated(host, "no-sync", 0).0;
        assert!(log.contains("sync skipped") && log.contains("up to date"));
        assert_eq!(
            h.read("events"),
            "apt-get update --error-on=any\napt-get upgrade -y\n"
        );
        h.stub("sudo", "exit 22");
        h.simulated(host, "update", 1);
        h.stub("dpkg-query", "exit 1");
        h.simulated(host, "plan", 1);
        h.put("dot files/fitz.toml", "[packages.apt]\n'--bad'='latest'");
        assert!(h.simulated(host, "apply", 1).1.contains("invalid Debian"));
    }
}

#[test]
fn only_clean_plans_report_no_changes() {
    let h = Home::new();
    h.put("dot files/fitz.toml", "[packages.brew]\nalpha='latest'");
    let message = "No changes needed.";
    assert!(h.simulated("mac", "plan", 0).0.contains(message));
    assert!(
        h.simulated("mac", "plan --only files", 0)
            .0
            .contains(message)
    );
    for action in ["apply", "status"] {
        assert!(!h.simulated("mac", action, 0).0.contains(message));
    }
    h.put("dot files/fitz.toml", "[packages.brew]\nbeta='latest'");
    assert!(!h.simulated("mac", "plan", 0).0.contains(message));
    h.stub("brew", "exit 1");
    assert!(!h.simulated("mac", "plan", 1).0.contains(message));
}

#[test]
fn plan_orders_vendor_rpms_before_dependent_packages_and_then_installers_and_files() {
    let h = Home::new();
    h.put(
        "dot files/fitz.toml",
        &format!(
            r#"
[packages.dnf]
vendor-cli="latest"
vendor={{arch="{}",url="https://example.org/vendor.rpm"}}
[installers.editor]
url="https://example.org/editor"
[[files]]
mode="link"
source="extras/skill"
target="~/example"
"#,
            env::consts::ARCH
        ),
    );
    let plan = h.simulated("fedora", "plan", 0).0;
    let mut lines = plan.lines().filter(|line| {
        line.starts_with("install  ")
            || line.starts_with("run      ")
            || line.starts_with("link     ")
    });
    for expected in [
        "install  rpm vendor",
        "install  dnf vendor-cli",
        "run      installer editor",
        "link     ~/example",
    ] {
        assert!(lines.next().unwrap().starts_with(expected), "{plan}");
    }
    assert_eq!(h.read("events"), "");
}

#[test]
fn pinned_rpm_requires_a_matching_signer_and_explicit_trust() {
    let h = Home::new();
    let pin = "1234567890ABCDEF1234567890ABCDEF12345678";
    let manifest = format!(
        r#"[packages.dnf.vendor]
url="https://example.org/vendor.rpm"
gpgkey={{url="https://example.org/key",fingerprint="{pin}"}}
"#
    );
    let set = |text: &str| h.put("dot files/fitz.toml", text);
    for bad in [
        manifest.replace(pin, "1234"),
        manifest.replace("https://example.org/key", "http://example.org/key"),
        manifest.replace("url=\"https://example.org/vendor.rpm\"", ""),
    ] {
        set(&bad);
        h.simulated("fedora", "plan", 1);
    }
    set(&manifest);
    h.stub("curl", r#"echo fetch >> "$HOME/events"; echo fake > "$9""#);
    h.stub(
        "rpm",
        &format!(
            r#"case "$1" in
    -qa) if [ -f "$HOME/vendor" ]; then printf 'vendor\t{}\n'; fi ;;
    -qp) printf 'vendor.{}' ;;
    -U) test "$2" = --test; test ! -f "$HOME/deps" ;;
    *) exit 91 ;;
esac"#,
            env::consts::ARCH,
            env::consts::ARCH
        ),
    );
    h.stub(
        "gpg",
        r#"case "$6" in
    --import) ;;
    --armor) test "$7" = --output; echo key > "$8" ;;
    *) exit 92 ;;
esac"#,
    );
    h.stub("rpmkeys",r#"test "$1" = --define
if [ "$2" = "_keyring rpmdb" ]; then
    test "$3" = --dbpath
    case "$5" in
        --import) exit 0 ;;
        --list) /bin/cat "$HOME/keys"; exit 0 ;;
        --define) test "$6" = "_pkgverify_level all"; test "$7" = --checksig; test -e "$HOME/valid"; exit 0 ;;
    esac
fi
test "$2" = "_pkgverify_level all"
test -e "$HOME/trusted""#);
    h.stub(
        "sudo",
        r#"echo "$*" >> "$HOME/events"
if [ "$1 $2" = "dnf makecache" ]; then exit 0; fi
test "$1 $2 $3" = 'dnf --setopt=localpkg_gpgcheck=True install'
: > "$HOME/vendor""#,
    );
    let plan = h.simulated("fedora", "plan", 0).0;
    assert!(plan.find(pin).unwrap() < plan.find("install  rpm vendor").unwrap());
    assert_eq!(h.read("events"), "");
    for bad in ["wrong".to_owned(), format!("{pin}\nextra")] {
        h.put("keys", &bad);
        assert!(
            h.simulated("fedora", "apply", 1)
                .1
                .contains("unexpected primary signing key")
        );
    }
    h.put("keys", &pin.to_lowercase());
    assert!(
        h.simulated("fedora", "apply", 1)
            .1
            .contains("pinned signature")
    );
    h.put("valid", "");
    assert!(
        h.simulated("fedora", "apply", 1)
            .1
            .contains("import declined")
    );
    assert!(h.read("events").lines().all(|l| l == "fetch"));
    h.put("trusted", "");
    h.simulated("fedora", "apply", 0);
    let events = h.read("events");
    assert!(events.contains("install --disable-repo=* -y "));
    h.simulated("fedora", "apply", 0);
    assert_eq!(h.read("events"), events);
    fs::remove_file(h.root.join("vendor")).unwrap();
    h.put("deps", "");
    h.put("events", "");
    h.simulated("fedora", "apply", 0);
    assert!(!h.read("events").contains("-y"));
}

#[test]
fn scripts_list_and_execute_only_visible_executables() {
    let h = Home::new();
    assert!(h.cli(&["script"], 0).0.contains("fitz script"));
    assert!(h.cli(&["script", "list"], 0).0.contains("No scripts found"));
    h.put("dot files/scripts/readme", "ignored");
    let scripts = h.repo.join("scripts");
    for name in ["setup/git", "a task", ".hidden", ".private/task"] {
        h.put(
            &format!("dot files/scripts/{name}"),
            r#"#!/bin/sh
test -f fitz.toml || exit 9
printf '%s\n' "$@"
exit 17
"#,
        );
        fs::set_permissions(scripts.join(name), fs::Permissions::from_mode(0o755)).unwrap();
    }
    symlink(&h.bin, scripts.join("outside")).unwrap();
    symlink("/bin/sh", scripts.join("shell")).unwrap();
    assert_eq!(h.cli(&["script", "list"], 0).0, "a task\nsetup/git\n");
    for name in [
        "readme",
        "missing",
        "setup",
        "../bin/brew",
        "/bin/sh",
        "outside/brew",
        "shell",
        ".hidden",
        ".private/task",
    ] {
        assert!(
            h.cli(&["script", "run", name], 1)
                .1
                .contains("unknown script")
        );
    }
    assert_eq!(
        h.cli(
            &[
                "script",
                "run",
                "setup/git",
                "--reset",
                "two words",
                "$HOME"
            ],
            17
        )
        .0,
        "--reset\ntwo words\n$HOME\n"
    );
    assert_eq!(
        h.cli(
            &["script", "run", "a task", "--config", "guest", "--help"],
            17
        )
        .0,
        "--config\nguest\n--help\n"
    );
    h.cli(&["script", "run"], 2);
    assert_eq!(
        h.cli(&["script", "run", "a task", "--", "--config", "guest"], 17)
            .0,
        "--config\nguest\n"
    );
}

#[test]
fn scripts_follow_manifest_selection_and_reject_linked_script_roots() {
    let h = Home::new();
    h.put("alt/config.toml", "");
    h.put("alt/scripts/example", "#!/bin/sh\nexit 0\n");
    fs::set_permissions(
        h.root.join("alt/scripts/example"),
        fs::Permissions::from_mode(0o755),
    )
    .unwrap();
    let output = h
        .cmd(Command::new(env!("CARGO_BIN_EXE_fitz")))
        .env_remove("FITZ_CONFIG")
        .env("FITZ_CONFIG_DIR", "alt")
        .args(["script", "list"])
        .output()
        .unwrap();
    assert_eq!(checked(output, 0).0, "example\n");
    h.cli(
        &["--config", "alt/config.toml", "script", "run", "example"],
        0,
    );
    symlink(h.root.join("alt/scripts"), h.repo.join("scripts")).unwrap();
    for action in [&["script", "list"][..], &["script", "run", "example"]] {
        assert!(h.cli(action, 1).1.contains("real scripts directory"));
    }
}

#[test]
fn generated_shell_completions_query_the_current_checkout_on_demand() {
    let h = Home::new();
    // Generate once before any names exist. Use the real Fitz CLI for lookup.
    for shell in ["bash", "zsh"] {
        let program = format!("/bin/{shell}");
        if !std::path::Path::new(&program).exists() {
            continue;
        }
        h.put(shell, &h.cli(&["completion", shell], 0).0);
    }
    h.put("alt/config.toml", "");
    h.put(
        "alt/config.local.toml",
        "include = [\"profiles/desktop.toml\"]\n",
    );
    h.put("alt/profiles/desktop.toml", "");
    h.put("alt/profiles/server.toml", "");
    for name in ["setup/git", "setup/with space"] {
        h.put(
            &format!("alt/scripts/{name}"),
            "#!/bin/sh\necho ran >> \"$HOME/events\"\n",
        );
        fs::set_permissions(
            h.root.join("alt/scripts").join(name),
            fs::Permissions::from_mode(0o755),
        )
        .unwrap();
    }
    h.put("alt/scripts/readme", "ignored");
    symlink(env!("CARGO_BIN_EXE_fitz"), h.bin.join("fitz")).unwrap();
    for shell in ["bash", "zsh"] {
        if !h.root.join(shell).exists() {
            continue;
        }
        let mut cmd = h.cmd(Command::new(format!("/bin/{shell}")));
        let (setup, expected) = if shell == "bash" {
            (
                r#"
source ./bash
set -u
complete_names() {
    COMP_WORDS=(fitz "$@" "")
    COMP_CWORD=$(($# + 1))
    _fitz fitz "" ""
    printf '%s\n' "${COMPREPLY[@]}"
}
"#,
                "setup/git\nsetup/with\\ space\n",
            )
        } else {
            (
                r#"
compdef() { :; }
compadd() { shift; printf '%s\n' "$@"; }
source ./zsh
complete_names() {
    words=(fitz "$@" "")
    CURRENT=$#words
    PREFIX=''
    _fitz
}
"#,
                "setup/git\nsetup/with space\n",
            )
        };
        let report = cmd
            .arg("-c")
            .arg(format!(
                r#"{setup}
FITZ_CONFIG=alt/config.toml complete_names script run
complete_names --config '~/alt/config.toml' script run
complete_names profiles --config=alt/config.toml enable
complete_names profiles disable --config alt/config.toml
"#
            ))
            .output()
            .unwrap();
        let (stdout, stderr) = checked(report, 0);
        assert_eq!(
            stdout,
            format!("{expected}{expected}server\ndesktop\n"),
            "{shell}: {stderr}"
        );
        assert!(stderr.is_empty(), "{stderr}");
    }
    assert_eq!(h.read("events"), "");
}

#[test]
fn stale_file_links_warn_until_explicitly_pruned() {
    let h = Home::new();
    h.put(
        "dot files/fitz.toml",
        "[[files]]\nmode='link-files'\nsource='tree'\ntarget='~/out'",
    );
    h.put("dot files/tree/nested/retired", "old");
    h.cli(&["apply"], 0);
    let dest = h.root.join("out/nested");
    let src = h.repo.join("tree/nested");
    fs::remove_file(src.join("retired")).unwrap();
    h.put("out/nested/local", "preserve");
    symlink(src.join("other"), dest.join("different")).unwrap();
    symlink(src.join(".DS_Store"), dest.join(".DS_Store")).unwrap();
    symlink("../missing", dest.join("relative")).unwrap();
    h.put("dot files/tree/current", "new");
    for action in ["plan", "apply", "status", "apply"] {
        let (out, err) = h.cli(&[action], 0);
        assert!(
            err.contains("dangling link") && err.contains("retired") && err.contains("--prune"),
            "{err}"
        );
        assert!(!err.contains("different") && !err.contains("relative"));
        assert!(!out.contains("No changes needed"));
        assert!(dest.join("retired").is_symlink());
    }
    let (_, warning) = h.cli(
        &["update", "--no-sync", "--no-self-update", "--only", "files"],
        0,
    );
    assert!(warning.contains("--prune"));
    assert!(dest.join("retired").is_symlink());
    h.cli(&["apply", "--only", "fonts", "--prune"], 1);
    assert_eq!(h.cli(&["plan", "--only", "fonts"], 0).1, "");
    h.put("dot files/tree/conflict", "a");
    h.put("out/conflict", "b");
    h.cli(&["apply", "--prune"], 1);
    assert!(dest.join("retired").is_symlink());
    fs::remove_file(h.repo.join("tree/conflict")).unwrap();
    let args = ["apply", "--only", "files", "--prune"];
    assert!(h.cli(&args, 0).0.contains("pruned"));
    assert!(!dest.join("retired").is_symlink());
    for name in ["different", "relative", ".DS_Store"] {
        assert!(dest.join(name).is_symlink());
    }
    assert_eq!(h.read("out/nested/local"), "preserve");
    assert_eq!(h.read("out/current"), "new");
    assert_eq!(h.cli(&args, 0), (String::new(), String::new()));
}

#[test]
fn prune_requires_a_current_rule_and_real_parents() {
    let h = Home::new();
    let entry = "dot files/fitz.toml";
    let rule = "[[files]]\nmode='link-files'\nsource='tree'\ntarget='~/out'";
    h.put(entry, rule);
    h.put("dot files/tree/last", "content");
    h.cli(&["apply"], 0);
    fs::remove_file(h.repo.join("tree/last")).unwrap();
    let args = ["apply", "--prune"];
    h.put(entry, "");
    h.cli(&args, 0);
    let out = h.root.join("out");
    assert!(out.join("last").is_symlink());
    h.put(entry, rule);
    let other = h.root.join("other");
    fs::rename(&out, &other).unwrap();
    symlink(&other, &out).unwrap();
    h.cli(&args, 1);
    assert!(other.join("last").is_symlink());
    fs::remove_file(&out).unwrap();
    fs::rename(&other, &out).unwrap();
    h.cli(&args, 0);
    assert!(!out.join("last").is_symlink());
}

#[test]
fn completions_are_declarative_and_refresh_without_rewriting_equal_files() {
    use std::os::unix::fs::MetadataExt;
    let h = Home::new();
    let manifest = "dot files/fitz.toml";
    let cache = ".local/state/fitz/completions/bash/example.bash";
    let spec =
        "[completions.bash]\nexample=['emit', 'literal $HOME', 'one']\nmissing=['not-installed']";
    h.put(manifest, spec);
    h.stub(
        "emit",
        r#"test "$1" = 'literal $HOME'
echo "$2" >> "$HOME/events"
echo "complete -W '$2' example""#,
    );
    let apply = ["apply", "--only", "completions"];
    let update = [
        "update",
        "--only",
        "completions",
        "--no-sync",
        "--no-self-update",
    ];
    assert!(
        h.cli(&["plan", "--verbose"], 0)
            .0
            .contains("generator unavailable")
    );
    assert!(h.cli(&["status"], 1).1.contains("example"));
    h.cli(&["apply", "--only", "files"], 0);
    assert_eq!(h.read("events"), "");
    h.cli(&apply, 0);
    let file = h.root.join(cache);
    let meta = fs::metadata(&file).unwrap();
    assert_eq!(meta.mode() & 0o777, 0o600);
    assert!(h.read(cache).contains("'one'"));
    assert_eq!(h.cli(&apply, 0).0, "");
    h.cli(&["status"], 0);
    assert_eq!(h.read("events"), "one\n");
    h.cli(&update, 0);
    assert_eq!(h.read("events"), "one\none\n");
    assert_eq!(meta.ino(), fs::metadata(&file).unwrap().ino());
    h.put(manifest, &spec.replace("'one'", "'two'"));
    h.cli(&apply, 0);
    let saved = h.read(cache);
    assert!(saved.contains("'two'"));
    for bad in ["exit 2", "echo ''", "echo 'broken() {'"] {
        h.stub("emit", bad);
        assert!(h.cli(&update, 1).1.contains("example.bash"));
        assert_eq!(h.read(cache), saved);
    }
    h.put("dot files/other.toml", "");
    h.cli(&["--config", "dot files/other.toml", "apply"], 0);
    assert!(file.exists());
    h.put(manifest, "");
    assert!(h.cli(&["plan"], 0).0.contains("retire"));
    h.cli(&apply, 0);
    assert!(!file.exists());
    assert_eq!(h.cli(&apply, 0).0, "");
}

#[test]
fn completion_preflight_preserves_local_files_and_rejects_bad_commands() {
    let h = Home::new();
    let manifest = "dot files/fitz.toml";
    let spec = "[completions.bash]\nexample=['emit']";
    let file = h
        .root
        .join(".local/state/fitz/completions/bash/example.bash");
    h.stub(
        "emit",
        "echo invoked >> \"$HOME/events\"; echo 'complete -W foo example'",
    );
    for invalid in [
        "example=[]",
        "example=['../emit']",
        "'../escape'=['emit']",
        "fitz=['fitz','apply']",
    ] {
        h.put(manifest, &format!("[completions.bash]\n{invalid}"));
        h.cli(&["apply"], 1);
    }
    h.put("dot files/extra.toml", &spec.replace("emit", "other"));
    h.put(manifest, &format!("include=['extra.toml']\n{spec}"));
    assert!(h.cli(&["apply"], 1).1.contains("conflicting completion"));
    h.put(manifest, spec);
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    symlink(h.root.join("events"), &file).unwrap();
    h.cli(&["apply"], 1);
    fs::remove_file(&file).unwrap();
    fs::write(&file, "local").unwrap();
    h.cli(&["apply"], 1);
    assert_eq!(fs::read_to_string(&file).unwrap(), "local");
    assert_eq!(h.read("events"), "");
    fs::remove_file(&file).unwrap();
    h.cli(&["apply"], 0);
    let edited = format!("# local\n{}", fs::read_to_string(&file).unwrap());
    fs::write(&file, &edited).unwrap();
    h.cli(&["apply"], 1);
    h.put(manifest, "");
    h.cli(&["apply"], 0);
    assert_eq!(fs::read_to_string(file).unwrap(), edited);
}

#[test]
fn installed_completion_files_follow_xdg_and_expose_real_fitz_commands() {
    let h = Home::new();
    let mut spec = String::new();
    for sh in ["bash", "zsh"] {
        spec.push_str(&format!(
            "[completions.{sh}]\nfitz=['fitz','completion','{sh}']\n"
        ));
    }
    h.put("dot files/fitz.toml", &spec);
    let base = h.root.join("state path");
    let result = h
        .cmd(Command::new(env!("CARGO_BIN_EXE_fitz")))
        .env("XDG_STATE_HOME", &base)
        .arg("apply")
        .output()
        .unwrap();
    checked(result, 0);
    let base = base.join("fitz/completions");
    assert!(
        fs::read_to_string(base.join("bash/fitz.bash"))
            .unwrap()
            .contains("_fitz_names")
    );
    if std::path::Path::new("/bin/zsh").exists() {
        assert!(
            fs::read_to_string(base.join("zsh/_fitz"))
                .unwrap()
                .starts_with("#compdef fitz")
        );
    }
}

#[test]
fn completion_filters_select_by_os_and_retire_only_the_previous_cache() {
    let h = Home::new();
    let entry = "dot files/fitz.toml";
    let file = h.root.join(".local/state/fitz/completions/bash/gh.bash");
    h.stub(
        "emit",
        r#"echo "$1" >> "$HOME/events"
echo "complete -W '$1' gh""#,
    );
    h.put(entry, "[completions.bash]\ngh=['emit','everywhere']");
    h.simulated("mac", "apply --only completions", 0);
    assert!(file.exists());
    h.put(
        entry,
        "[completions.bash]\ngh={os='linux',command=['emit','linux']}",
    );
    assert!(h.simulated("mac", "plan", 0).0.contains("retire"));
    h.simulated("mac", "apply", 0);
    assert!(!file.exists());
    h.simulated("fedora", "apply", 0);
    assert!(fs::read_to_string(&file).unwrap().contains("'linux'"));
    h.put(
        entry,
        "[completions.bash]\ngh={os='macos',command=['emit','mac']}",
    );
    h.simulated("mac", "apply", 0);
    assert_eq!(h.read("events"), "everywhere\nlinux\nmac\n");
    for bad in ["os='windows'", "os='macos', typo=true"] {
        h.put(
            entry,
            &format!("[completions.bash]\ngh={{{bad},command=['emit']}}"),
        );
        h.cli(&["plan"], 1);
    }
}

#[test]
fn installer_updates_are_explicit_scoped_and_run_before_completions() {
    let h = Home::new();
    h.put(
        "dot files/fitz.toml",
        r#"
[installers.tool]
url="https://example.org/install"
env={ INSTALL_ONLY="yes" }
update=["tool", "update", "two words", "$HOME"]
[completions.bash]
tool=["tool","completion"]
"#,
    );
    h.stub(
        "curl",
        r#"
/bin/cat > "$9" <<'EOF_INSTALL'
echo installed >> "$HOME/events"
/bin/cat > "$HOME/bin/tool" <<'EOF_TOOL'
#!/bin/sh
set -eu
case "$1" in
update)
    test -z "${INSTALL_ONLY-}"
    test "$2" = "two words"
    test "$3" = '$HOME'
    echo updated >> "$HOME/events" ;;
completion)
    echo completion >> "$HOME/events"
    echo 'complete -W test tool' ;;
*) exit 9 ;;
esac
EOF_TOOL
/bin/chmod +x "$HOME/bin/tool"
EOF_INSTALL"#,
    );
    h.simulated("mac", "no-sync --only installers", 0);
    for action in [
        "plan",
        "status --only installers",
        "apply --only installers",
        "no-sync --only files",
    ] {
        h.simulated("mac", action, 0);
    }
    assert_eq!(h.read("events"), "installed\n");
    h.simulated("mac", "no-sync --only installers", 0);
    h.simulated("mac", "no-sync", 0);
    assert_eq!(
        h.read("events"),
        "installed\nupdated\nupdated\ncompletion\n"
    );
}

#[test]
fn installer_update_uses_explicit_path_and_stops_on_failure() {
    let h = Home::new();
    h.put(
        "dot files/fitz.toml",
        r#"
[installers.tool]
url="https://example.org/install"
executable="~/bin/actual"
update=["tool","update"]
[installers.zed]
url="https://example.org/zed"
update=["zed","update"]
"#,
    );
    h.stub("actual", "exit 7");
    h.stub("tool", "exit 0");
    h.stub("zed", r#"echo unexpected >> "$HOME/events""#);
    let err = h.simulated("fedora", "no-sync", 1).1;
    assert!(
        err.contains("updating installer tool") && err.contains("actual") && err.contains("update"),
        "{err}"
    );
    assert_eq!(h.read("events"), "");
}
