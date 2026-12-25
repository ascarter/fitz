# makeitso

*Make it so.*

Describe a workstation in a Git checkout. Preview pending changes, install
missing packages with Homebrew or DNF and deploy tracked files into your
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

The demo stages the [examples](examples/) in a temporary Git checkout, runs
the release binary against an isolated home, verifies the resulting link and
copy, repeats apply and removes the temporary home. It skips all packages.

## Configure a host

Create `~/.config/makeitso/config.toml` or pass `--config PATH`. The default
respects XDG_CONFIG_HOME. The local settings select a stable, existing Git
checkout and the roles to deploy.

```toml
schema_version = 1
roles = ["base"]
adopt_identical = false

[repository]
path = "~/.local/share/dotfiles"
```

In that checkout, create `roles/base.toml` and stage it along with the files
it references. One role can carry package and file requirements together.

```toml
schema_version = 1

[brew]
formulae = ["ripgrep", "neovim"]

[dnf]
packages = ["ripgrep", "neovim"]

[[files]]
source = "config/nvim"
target = "${XDG_CONFIG_HOME}/nvim"
mode = "link-files"
```

Only the manager for the current platform is selected. All role files and
sources are relative to the checkout root. Discovery uses Git's index,
including staged additions, and reads current working-tree bytes. Review
the repository before use. Changes in linked files become visible
immediately, including changes made by a later Git pull.

```sh
makeitso roles list
makeitso plan
makeitso plan --diff
makeitso apply
makeitso status --verbose
```

Use the built executable at `target/release/makeitso` until it is on PATH.
Repeat `--role NAME` to replace the configured roles for one invocation.
Use `--only files` or `--only packages` to limit both inspection and writes.
A scoped run checks only that scope. Run a full plan before splitting work.
A clean status or unchanged apply is quiet. Use `--verbose` for details.

| Command | Exit 0 | Exit 1 |
| --- | --- | --- |
| `roles list` | Discovered tracked role names | Could not read the catalog |
| `plan` | Feasible, including pending changes | Blocker or inspection failure |
| `apply` | Requirements verified | Conflict, failed transaction or failed verification |
| `status` | All selected items satisfied | Drift or inspection failure |

Clap returns 2 for invalid CLI syntax. Diagnostics go to stderr. Unknown roles,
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

Use simple unqualified `[brew]` names under `formulae` and `casks`. To
delegate a tracked native Brewfile, add `brewfiles = ["packages/Brewfile"]`
under `[brew]`. Homebrew executes Ruby even during checks. After reviewing the
file, explicitly pin its SHA-256 in the **local host config**.

```toml
[trusted_brewfiles]
"packages/Brewfile" = "replace-with-reviewed-lowercase-sha256"
```

Use `shasum -a 256 packages/Brewfile` in the checkout to calculate the hash.
Re-review changes before updating the pin. This checks the named file only.
A Brewfile can execute other code. Bundle checks and installs use
`--no-upgrade`. Avoid declaring the same dependency directly and in a bundle.

For Fedora, `[dnf]` accepts `packages`, `groups` (without an @ prefix) and
`copr` arrays. The [desktop example](examples/roles/desktop.toml) demonstrates
community sources and user Flatpaks. Set `x86_64 = ["some-package"]` under
`[dnf.packages_by_arch]` for architecture-specific additions. A repository
`baseurl` may contain the literal `$basearch`, which resolves to the target
architecture. Review publishers and trust settings
before enabling sources. Enabling a repository also affects future updates.

| Array of tables | Required fields |
| --- | --- |
| `[[dnf.repos]]` | `id`, HTTPS descriptor `url`, expected effective `baseurl` |
| `[[dnf.rpms]]` | `name`, HTTPS `url`, `arch`. Optional `sha256` |
| `[[dnf.remotes]]` | `name`, HTTPS descriptor `url`, expected Flatpak `repo_url` |
| `[[dnf.flatpaks]]` | `remote` declared in the selection and application `id` |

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
