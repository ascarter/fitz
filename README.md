# Outpost

*Make yourself at home.*

Describe a workstation in TOML. Preview changes, install missing packages
with native managers, and link or copy configuration files. The deployed
workstation runs independently of Outpost. No daemon, shims or shell
activation are required.

This is a development build for Apple Silicon macOS and conventional
DNF5 Fedora. Fedora Atomic is unsupported. Supply the native package
managers you need and run `outpost` as a regular user. Review manifests,
included files and third-party sources before using them.

## Try it in a temporary home

With stable Rust installed, run these commands from the project root.

```sh
cargo build --locked --release
scripts/demo
```

The demo creates a temporary home and loads the [example manifest](examples/config.toml).
It previews one link and one copy, applies both, verifies them and checks that
a second apply is quiet. The preview and deployment show the same destinations.
The demo removes the temporary home on exit. It uses no Git or package commands.

## Install a release

Starting with v0.1.0, each [GitHub Release](https://github.com/ascarter/outpost/releases)
includes an installer, three native archives and their SHA-256 checksums.
Download `install.sh` from the desired release, review it, and run it as a
regular user. To install the latest published release, use these commands.

```sh
curl -fL https://github.com/ascarter/outpost/releases/latest/download/install.sh -o install.sh
# Review install.sh before running it.
sh install.sh
~/.local/bin/outpost --version
```

The installer selects the archive for the current machine and verifies its
checksum. It installs only `~/.local/bin/outpost` and leaves shell startup
files alone. To pin a release, pass `--version X.Y.Z`. To verify against
an independently obtained digest, pass `--sha256 HASH`. To replace an
existing standalone installation, supply `--replace-sha256` with the current
binary's digest.

| Platform | Rust target |
|---|---|
| Apple Silicon macOS | `aarch64-apple-darwin` |
| Linux AMD64 | `x86_64-unknown-linux-gnu` |
| Linux ARM64 | `aarch64-unknown-linux-gnu` |

Both Linux builds target conventional DNF-based Fedora. A Linux archive does
not imply compatibility with other distributions.

## Install from source

The Cargo package is `outpost-cli` and the executable is `outpost`.
The `outpost` package on crates.io belongs to another project. If you
already have an `outpost` command, check its location with
`command -v outpost` before installing.

Run these commands from a checkout of `ascarter/outpost`.

```sh
cargo install --locked --path .
outpost --version
```

## Configure a workstation

Use `target/release/outpost` until the binary is on PATH. Run
`outpost init` for an optional, commented starter file. It refuses to
overwrite a file. You can also create `~/.config/outpost/config.toml`
yourself. No checkout, registration or separate host settings are required.

```toml
[packages]
neovim = "latest"
ripgrep = "latest"
```

```sh
outpost plan
outpost apply
outpost status --verbose
```

The first configured location wins. An unreadable or missing file at
that location is an error.

1. `--config PATH`
2. `OUTPOST_CONFIG` pointing to a file
3. `$OUTPOST_CONFIG_DIR/config.toml`
4. `$XDG_CONFIG_HOME/outpost/config.toml`, normally `~/.config/outpost/config.toml`

Explicit relative entry points resolve from the current directory. There is
no automatic search up the directory tree. Set an absolute environment
variable to use the same entry point from every directory.

### Split a manifest

With `config.toml` as the entry point, Outpost also loads adjacent
`conf.d/*.toml` files in lexical order after the main file. The directory
is optional. Both the main file and these fragments resolve includes and
file sources from the directory containing `config.toml`. Other included
files resolve paths from their own directory. A differently named entry
point loads only its explicit includes.

An `include` list belongs at the top level, before any table headers.
Any TOML file can serve as an entry point.

```toml
include = ["common.toml", "optional/*.toml"]

[brew.casks]
ghostty = "latest"
```

Explicit includes are depth-first in list order. One `*` in the final
filename component matches files in lexical order, excluding hidden names
unless the pattern starts with a dot. A glob can match zero files. Missing
directories, missing literal files, cycles and nesting beyond 64 files
are errors. Repeated files are read once. Identical applicable declarations
coalesce and conflicts report their origins. There is no override order.

Schema version 1 is implicit. Unknown fields and unsupported versions
are errors. To migrate the earlier preview, put the base declarations in
`config.toml` and move always-on fragments into `conf.d/`. Include optional
files explicitly. Replace any Homebrew bundle with formula, cask and tap
declarations. There is no host registration, approval file or local database.
Review changes before pulling a configuration that deploys shell startup files.

## Commands

| Command | Behavior | Exit 0 |
|---|---|---|
| `init` | Write a commented manifest | Created a new file |
| `plan` | Inspect packages and file targets | No blockers, even if changes are pending |
| `apply` | Preflight, install missing resources, deploy and verify | Requirements satisfied |
| `status` | Inspect and report drift | Requirements satisfied |
| `update` | Synchronize Git when applicable, preflight, upgrade, apply and verify | Update completed and verified |

Operational errors return 1. Invalid CLI syntax returns 2. Successful
status and unchanged apply are quiet. Failures go to stderr.

- `--verbose` includes satisfied items.
- `--only files` or `--only packages` limits inspection and deployment.
  Each scope is independent. Run an unrestricted plan before splitting work.
- `plan --diff` shows unified text diffs for conflicts, which may expose private data.
- `update --no-sync` skips Git synchronization. **Package upgrades still run.**

### Updating a workstation

Only `update` synchronizes configuration. A plain directory works without Git.
If the entry point is inside a Git worktree, it must be tracked and the
current branch must have a configured upstream. The worktree must be clean,
including untracked files other than ignored files. Detached HEAD, ongoing
Git operations, local-only commits, divergence and fetch failures stop the
update. Outpost fetches the upstream and fast-forwards only, reporting the
old and new revisions. It does not stash, merge divergent history, switch
branches or synchronize other repositories referenced by includes.

The new manifest is loaded immediately after synchronization. Git changes
are already visible through existing links at that point. A later failure
does not roll back Git, package transactions or earlier file operations.
Review the error and run `plan` before retrying.

**Upgrades affect every installed package managed by each selected manager**,
including packages absent from the manifest. A manager participates when the
resolved selection contains packages or sources for it.
A file-only update still synchronizes Git and skips package managers.

| Selected manager | Upgrade commands |
|---|---|
| Homebrew | `brew update` followed by `brew upgrade` |
| DNF | `sudo dnf upgrade --refresh` |
| Flatpak | `flatpak update --user` if available |

Use `apply` for provisioning without a general upgrade. Outpost has no
self-update or automatic pruning.

## Package declarations

The shared `[packages]` table uses Homebrew formulae on macOS and DNF on
Fedora. The key is the default native package name. `"latest"` requests
an unpinned package. During `apply`, any installed version satisfies it.
A missing package uses the current native candidate. Version pins are
unsupported. Native managers resolve dependencies.

```toml
[packages]
fzf = "latest"
fd = [
    { manager = "brew" },
    { manager = "dnf", name = "fd-find" },
]

[brew.packages]
"postgresql@17" = "latest"

[brew.casks]
ghostty = "latest"

[dnf.packages]
"@development-tools" = "latest"
vendor-cli = { arch = "x86_64" }
vendor-app = [
    { arch = "x86_64", url = "https://example.org/app.x86_64.rpm" },
    { arch = "aarch64", url = "https://example.org/app.aarch64.rpm" },
]
```

A table can set `manager`, `name`, `arch` and `version`. An empty table
also requests an unpinned package. Manager sections supply the manager
implicitly. `cask = true` selects a Homebrew cask. Arrays describe
alternatives for a single logical package. The host may match zero
or one alternative. Overlapping alternatives are errors. On Fedora,
both DNF and Flatpak are applicable.

### Homebrew

Use unqualified formula and cask names. Add a tap by its native name,
optionally specifying a custom HTTPS origin. Checking an explicit tap
origin uses Git to read that tap's local configuration.

```toml
[brew.packages]
fzf = "latest"

[brew.casks]
ghostty = "latest"

[brew.sources]
"owner/tap" = {}
```

### DNF and Flatpak sources

```toml
[dnf.sources]
editor = { copr = "owner/project" }
vendor = { url = "https://example.org/vendor.repo", expected_url = "https://example.org/repo/$basearch" }

[dnf.packages]
flatpak = "latest"

[flatpak.sources]
flathub = { url = "https://dl.flathub.org/repo/flathub.flatpakrepo" }

[flatpak.packages]
"org.signal.Signal" = { remote = "flathub" }
```

For DNF descriptors the key must match the repository ID. For Flatpak
the key names the user remote. `url` locates the HTTPS descriptor.
Optional `expected_url` additionally checks the effective repository URL.
DNF expands `$basearch` in that expectation. Without it, inspection checks
the named source's HTTPS and verification settings but cannot confirm
the intended endpoint. Review publishers, keys and source URLs before
enrollment. Added sources can affect future native transactions.

Use `"@group-id"` for DNF groups. A DNF package with a direct HTTPS
`url` uses a vendor RPM. Its name and architecture must match the request
and host. Optional `sha256` checks the downloaded bytes. RPM signature
verification is required even with a digest. External downloads require
curl. Privileged DNF commands use sudo and retain native prompts.

Flatpak operates in user scope. Each application names a declared remote.
An existing Flatpak installation works independently of DNF. Declare the
`flatpak` DNF package to install the executable if needed.

## File declarations

```toml
[[files]]
mode = "link-files"
source = "config"
target = "${XDG_CONFIG_HOME}"

[[files]]
mode = "copy-flat"
source = "fonts"
target = "~/Library/Fonts"
os = "macos"

[[files]]
mode = "copy-flat"
source = "fonts"
target = "${XDG_DATA_HOME}/fonts"
os = "linux"
```

| Mode | Source | Result |
|---|---|---|
| `link` | Regular file | Absolute symlink at the exact target |
| `link-files` | Directory | One link per file preserving subdirectories |
| `link-directory` | Directory | A single directory link exposing the entire tree |
| `copy` | Regular file | New regular file at the exact target |
| `copy-files` | Directory | One copy per file preserving subdirectories |
| `copy-flat` | Directory | Copies by basename, rejecting collisions |

Each file mode supports three optional filters. All specified filters must
match. Omit a filter to accept any value. Unmatched rules skip source
lookup and target checks.

| Filter | Matches |
|---|---|
| `os` | `macos` or `linux` |
| `distro` | Exact Linux distribution ID, such as `fedora` |
| `arch` | `aarch64` or `x86_64` |

For example, combine `distro = "fedora"` and `arch = "x86_64"` for a file
specific to x86-64 Fedora. A distribution implies Linux. Pairing it with
`os = "macos"` is an error. Fedora is currently the only supported Linux
distribution. To migrate old rules, replace `platform = "macos"` with
`os = "macos"` and `platform = "fedora"` with `distro = "fedora"`.
For portable Linux rules such as fonts, use `os = "linux"` alone.

Targets must start with `~/`, `${XDG_CONFIG_HOME}/`,
`${XDG_DATA_HOME}/` or `${XDG_BIN_HOME}/`. Defaults are `~/.config`,
`~/.local/share` and `~/.local/bin`. Use real paths for sources and target
parents. Source and target overlap and nested targets are rejected.

For `link-files`, `copy-files` and `copy-flat`, a bare prefix such as
`${XDG_CONFIG_HOME}` or `~` is also valid. In the example above,
`config/zsh/.zshrc` becomes a link at `~/.config/zsh/.zshrc` by default.
The directory stays real and an unrelated local `zshrc.local` stays in place.

Recursive modes include dotfiles, untracked files and Git-ignored files.
They skip `.git`, `.hg`, `.svn`, `.DS_Store`, `Thumbs.db` and `._*`.
They reject symlinks and special files. Choose source directories carefully.
A whole-directory link exposes everything inside, including future additions.

**Automatic adoption** replaces an independent, byte-identical regular file
with a symlink when a file link is requested. Plan reports `adopt` first.
The source controls future contents and permissions. A different regular
file, hard link intended for adoption, broken link or unexpected symlink
blocks deployment. Identical copies are satisfied. New copies are private,
non-executable files. A reported saved original must be reviewed before retrying.

## Build, test and install

```sh
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked --all-targets
scripts/package
scripts/test-installer
scripts/test-release
```

Use `sh install.sh --archive PATH --sha256 HASH` for a local archive.
The release rehearsal uses temporary files and a stub GitHub CLI. It never
contacts GitHub.

## GitHub Actions and releases

Branch pushes, pull requests and manual runs build and test all three targets
on native GitHub runners. These runs retain build artifacts for inspection.
The macOS runner runs the demo. Both Linux runners exercise the built binary
in a native Fedora container, checking inventory and file deployment.
Running `scripts/test-fedora` locally requires a Linux build, Docker or a
compatible `CONTAINER_RUNTIME`, and network access. Vendor enrollment and
host upgrades need separate disposable-machine testing.

### Publish a release

1. Set the version in `Cargo.toml` and the default in `install.sh`. Run
   `cargo check` to refresh `Cargo.lock`. The installer test checks that its
   default matches the built binary.
2. Optionally add `releases/vX.Y.Z.md` with highlights or migration notes.
   GitHub generates change notes automatically and prepends your highlights.
3. Commit the release changes and push them to `main`. Once the checks pass,
   tag that commit and push the tag. For the first release, use the following
   commands from the tested commit.

   ```sh
   git tag -a v0.1.0 -m "Outpost v0.1.0"
   git push origin refs/tags/v0.1.0
   ```

Pushing a stable `vX.Y.Z` tag triggers publication. The workflow rebuilds
and tests the tagged commit on all three runners. Only the release job
receives write access, using the repository's built-in GitHub token.
It verifies the version and each archive checksum before creating a
published GitHub Release with `install.sh`, one
`outpost-X.Y.Z-<target>.tar.gz` per platform and the three matching
`.sha256` files. Each archive contains the executable and the MIT license.
The workflow does not replace an existing release.

[MIT license](LICENSE)
