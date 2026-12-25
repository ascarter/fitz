# makeitso

*Make it so.*

Describe a workstation in a Git checkout. Preview pending changes, install
missing packages with Homebrew, DNF or Flatpak and deploy tracked files into your
home directory. After deployment there is no background process, shell
activation or runtime dependency on makeitso.

This is a local development build. The initial targets are Apple Silicon
macOS and conventional DNF5 Fedora. Fedora Atomic is unsupported. Native
package transactions and new Fedora sources still need disposable-machine
testing. No public release is required to try the demo.

## Try it without provisioning your workstation

With stable Rust and Git installed, run these commands from the project root
as an ordinary user on a supported platform.

```sh
cargo build --release --locked
scripts/demo
```

The demo stages the [examples](examples/) in a temporary Git checkout,
generates a host config with `init` and lists the available profiles.
It previews the base profile, then deploys one link and one copy. Each
destination appears twice because `plan` previews what `apply` will do.
It verifies both with `status`, checks a second apply is quiet and deletes
the temporary home on exit. All deployment commands use `--only files`.
No package manager, network, sudo or personal checkout is involved.

## Configure a host

Run `makeitso init` once to create `~/.config/makeitso/config.toml`.
The default checkout is `~/.config/dotfiles`. Both paths respect
`XDG_CONFIG_HOME`. You can create the settings before cloning the repo.
Init never clones, deploys, trusts Brewfiles or overwrites existing settings.
Edit the file directly for subsequent changes.

```toml
schema_version = 1
profiles = ["base"]
adopt_identical = false

[repository]
path = "${XDG_CONFIG_HOME}/dotfiles"
```

To use a different checkout or select multiple profiles when initializing,
run `makeitso init --repository "$HOME/src/dotfiles" --profile base --profile desktop`.
An explicit selection replaces the default. Supply `--config PATH` on each
command to use a different host file. Keep the checkout stable because links
point to absolute paths. Moving a checkout requires a separate link migration.

This revision changes the unreleased preview format. Replace `roles` with
`profiles` in the host file and rename the tracked directory to `profiles/`.
Convert package declarations as shown below. The CLI uses `profile list` and
repeatable `--profile`.

In that checkout, create `profiles/base.toml` and stage it along with the files
it references. One profile can carry package and file requirements together.

```toml
schema_version = 1

[packages.brew]
ripgrep = {}
neovim = {}

[packages.dnf]
ripgrep = {}
neovim = {}

[[files]]
source = "config/nvim"
target = "${XDG_CONFIG_HOME}/nvim"
mode = "link-files"
```

Only managers for the current platform are selected. All profile files and
sources are relative to the checkout root. Discovery uses Git's index,
including staged additions, and reads current working-tree bytes. Review
the repository before use. Changes in linked files become visible
immediately, including changes made by a later Git pull.

```sh
makeitso profile list
makeitso plan
makeitso plan --diff
makeitso apply
makeitso status --verbose
```

Use the built executable at `target/release/makeitso` until it is on PATH.
Repeat `--profile NAME` to replace the configured profiles for one invocation.
Use `--only files` or `--only packages` to limit both inspection and writes.
A scoped run checks only that scope. Run a full plan before splitting work.
A clean status or unchanged apply is quiet. Use `--verbose` for details.

| Command | Exit 0 | Exit 1 |
| --- | --- | --- |
| `init` | Created a new config | Invalid settings or could not create file |
| `profile list` | Discovered tracked profile names | Could not read the catalog |
| `plan` | Feasible, including pending changes | Blocker or inspection failure |
| `apply` | Requirements verified | Conflict, failed transaction or failed verification |
| `status` | All selected items satisfied | Drift or inspection failure |

Clap returns 2 for invalid CLI syntax. Diagnostics go to stderr. Unknown profiles,
schema errors and unreadable inputs are operational errors. Outputs from
`--diff` may contain private data. Review before sharing.

## File declarations

| Mode | Source | Deployment |
| --- | --- | --- |
| `link` | File | Absolute symlink at the exact target |
| `link-files` | Directory | One link per tracked file, preserving subdirectories |
| `link-directory` | Directory | Single directory symlink exposing all contents, even untracked files |
| `copy` | File | New regular file at the exact target |
| `copy-files` | Directory | One copy per tracked file, preserving subdirectories |
| `copy-flat` | Directory | Copies by basename, rejecting duplicates |

Optional `platform` (`macos`, `fedora`) and `arch` (`aarch64`, `x86_64`) filter
each mapping. Targets must begin with `~/`, `${XDG_CONFIG_HOME}/`,
`${XDG_DATA_HOME}/` or `${XDG_BIN_HOME}/`. Defaults are `~/.config`,
`~/.local/share` and `~/.local/bin`. Use real, absolute checkout and parent
paths. Sources and destination ancestors cannot be symlinks.

The default protects existing regular files. With `adopt_identical = true`
in the host file, an independent, byte-identical regular file may be
exchanged for a symlink. The source then controls permissions and contents.
Hard links are excluded. Back up anything you intend to adopt. A conflicting
or broken link, a changed copy or different local contents require manual
review. New copies are private files, without executable permissions.

Apply preflights all selected resources before running installers, checks
file targets again before writing and verifies the result. A plan cannot
predict a native dependency transaction. Completed changes remain after a
failure. Resolve the reported problem and run plan again. If adoption
reports a saved original, inspect that path before retrying. Removing a
declaration never removes an old link, copy or package.

## Package declarations

Each key names a native package. Empty options (`{}`) mean **ensure
installed**. An installed package satisfies the requirement. A missing
package uses the manager’s current candidate. There is no `version` or
`latest` policy. Native upgrades and version locks remain separate.

### Homebrew

Use unqualified names. Quote names containing dots or `@`. A cask has
`cask = true`. Use the independent `brewfiles` list for native bundles.

```toml
[packages]
brewfiles = ["packages/Brewfile"]

[packages.brew]
ripgrep = {}
ghostty = { cask = true }
```

Homebrew executes Ruby even during checks. After reviewing the
file, explicitly pin its SHA-256 in the **local host config**.

```toml
[trusted_brewfiles]
"packages/Brewfile" = "replace-with-reviewed-lowercase-sha256"
```

Use `shasum -a 256 packages/Brewfile` in the checkout to calculate the hash.
Re-review changes before updating the pin. This checks the named file only.
A Brewfile can execute other code. Bundle checks and installs use
`--no-upgrade`. Avoid declaring the same dependency directly and in a bundle.

### DNF

```toml
[packages.dnf]
neovim = {}
"@virtualization" = {}
vendor-cli = { arch = "x86_64" }
vendor-app = [
  { arch = "x86_64", url = "https://example.org/app.x86_64.rpm" },
  { arch = "aarch64", url = "https://example.org/app.aarch64.rpm" },
]
```

Use a quoted `"@group-id"` for `dnf install @group-id`. Without a URL,
DNF uses configured sources. An HTTPS `url` selects an RPM for that key.
Its name and architecture must match the declaration and host. A single
table may omit `arch` to apply on either host. An array requires a distinct
`arch` per entry. An unmatched package is skipped. Optional `sha256` checks
downloaded RPM bytes. These replace the old `groups`, `packages_by_arch`
and `rpms` lists.

For community repositories, set `copr = ["owner/project"]` in
`[sources.dnf]`. Each `[[sources.dnf.repos]]` entry specifies an `id`,
HTTPS descriptor `url` and expected effective `baseurl`. The literal
`$basearch` in a base URL resolves to the host architecture. Review
publishers and trust settings before enabling sources. Enabling a
repository also affects future updates.

### Flatpak

```toml
[packages.flatpak.remotes.flathub]
url = "https://dl.flathub.org/repo/flathub.flatpakrepo"
repo_url = "https://dl.flathub.org/repo/"

[packages.flatpak.apps]
"org.signal.Signal" = { remote = "flathub" }
```

Flatpak operates in user scope. Each app names a declared remote. Its
`url` supplies the descriptor and `repo_url` is the expected repository.
A Flatpak-only profile can use an existing Flatpak installation directly.
On Fedora, declare `flatpak = {}` under `[packages.dnf]` to install the
executable first if needed. See the [desktop example](examples/profiles/desktop.toml).

External downloads require curl. Local RPM installation requires signature
verification even with a pinned digest. Review the vendor key separately.
Run as a regular user. Only privileged DNF operations use sudo. There is
no automatic Git sync, general package upgrade or CLI self-update.

## Build and test

```sh
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked --all-targets
scripts/package
scripts/test-installer
```

Integration tests substitute executables on an isolated PATH. The workflow
builds release archives and SHA-256 files in `target/dist` and retains them
as CI artifacts. It never publishes a release. The generic Linux runner
checks the simulated providers. Native Fedora verification is separate.

For a local archive, pass `sh install.sh --archive PATH --sha256 HASH`.
For a published release the installer uses GitHub assets for the requested
`--version X.Y.Z`. Pin `--sha256` independently for additional assurance.
The installer places a single executable at `~/.local/bin/makeitso`.
To replace a prior standalone version, supply `--replace-sha256` with the
old binary's digest. Keep package-managed installations under their
manager. Removing a standalone binary leaves your deployed files intact.
