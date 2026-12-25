# makeitso

*Make it so.*

Describe a workstation in TOML. Preview changes, install missing packages
with native managers, and link or copy configuration files. The deployed
workstation runs independently of makeitso. No daemon, shims or shell
activation are required.

This is a development build for Apple Silicon macOS and conventional
DNF5 Fedora. Fedora Atomic is unsupported. Supply the native package
managers you need and run makeitso as a regular user. Review manifests,
included files and third-party sources before using them.

## Try it in a temporary home

With stable Rust installed, run these commands from the project root.

```sh
cargo build --locked --release
scripts/demo
```

The demo creates a temporary home and loads the [example manifest](examples/makeitso.toml).
It previews one link and one copy, applies both, verifies them and checks that
a second apply is quiet. The preview and deployment show the same destinations.
The demo removes the temporary home on exit. It uses no Git or package commands.

## Configure a workstation

Use `target/release/makeitso` until the binary is on PATH. Run
`makeitso init` for an optional, commented starter file. It refuses to
overwrite a file. You can also create `~/.config/dotfiles/makeitso.toml`
yourself. No checkout, registration or separate host settings are required.

```toml
[packages]
neovim = "latest"
ripgrep = "latest"
```

```sh
makeitso plan
makeitso apply
makeitso status --verbose
```

The first configured location wins. An unreadable or missing file at
that location is an error.

1. `--config PATH`
2. `MAKEITSO_CONFIG` pointing to a file
3. `$XDG_CONFIG_HOME/dotfiles/makeitso.toml`, normally `~/.config/dotfiles/makeitso.toml`

Explicit relative entry points resolve from the current directory. There is
no automatic search up the directory tree. Set an absolute environment
variable to use the same entry point from every directory.

### Split a manifest

An `include` list belongs at the top level, before any table headers.
Any TOML file can serve as an entry point.

```toml
include = ["common.toml", "makeitso.d/*.toml"]

[brew.casks]
ghostty = "latest"
```

Paths for includes, file sources and Brewfiles resolve from the declaring
file. A file in `makeitso.d/` can reference `../config/editor`. Includes
are depth-first in list order. One `*` in the final filename component
matches files in lexical order, excluding hidden names unless the pattern
starts with a dot. An existing directory may have no matches. Missing
directories, missing literal files, cycles and nesting beyond 64 files
are errors. Repeated files are read once. Identical applicable declarations
coalesce and conflicts report their origins. There is no override order.

Schema version 1 is implicit. Unknown fields and unsupported versions
are errors. To migrate the earlier preview, select a root manifest, include
the desired files explicitly, and adjust paths relative to their declaring
files. Remove the old host settings, profile selectors and adoption flag.
Use the sections below for packages and sources.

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
update. Makeitso fetches the upstream and fast-forwards only, reporting the
old and new revisions. It does not stash, merge divergent history, switch
branches or synchronize other repositories referenced by includes.

The new manifest is loaded immediately after synchronization. Git changes
are already visible through existing links at that point. A later failure
does not roll back Git, package transactions or earlier file operations.
Review the error and run `plan` before retrying.

**Upgrades affect every installed package managed by each selected manager**,
including packages absent from the manifest. A manager participates when the
resolved selection contains packages or sources for it, including Brewfiles.
A file-only update still synchronizes Git and skips package managers.

| Selected manager | Upgrade commands |
|---|---|
| Homebrew | `brew update` followed by `brew upgrade` |
| DNF | `sudo dnf upgrade --refresh` |
| Flatpak | `flatpak update --user` if available |

Use `apply` for provisioning without a general upgrade. Makeitso has no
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
[brew]
brewfiles = ["packages/Brewfile"]

[brew.sources]
"owner/tap" = {}
```

**Brewfiles execute Ruby even during checks.** Review the file and its
dependencies first. Run `shasum -a 256 packages/Brewfile` in the configuration
directory. Pin the digest separately on this machine in
`$XDG_CONFIG_HOME/makeitso/trust.toml`, normally `~/.config/makeitso/trust.toml`.
Use the absolute path and lowercase SHA-256 shown by the diagnostic.

```toml
[brewfiles]
"/absolute/path/to/packages/Brewfile" = "replace-with-reviewed-sha256"
```

Keep trust settings outside the downloaded configuration. A changed file
needs renewed review. The pin covers only the named file. Bundle checks
and installs use `--no-upgrade`. Avoid declaring the same package directly
and through a Brewfile.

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
source = "config/editor"
target = "${XDG_CONFIG_HOME}/editor"

[[files]]
mode = "copy-flat"
source = "fonts"
target = "~/Library/Fonts"
platform = "macos"
```

| Mode | Source | Result |
|---|---|---|
| `link` | Regular file | Absolute symlink at the exact target |
| `link-files` | Directory | One link per file preserving subdirectories |
| `link-directory` | Directory | A single directory link exposing the entire tree |
| `copy` | Regular file | New regular file at the exact target |
| `copy-files` | Directory | One copy per file preserving subdirectories |
| `copy-flat` | Directory | Copies by basename, rejecting collisions |

Optional `platform` (`macos`, `fedora`) and `arch` (`aarch64`, `x86_64`)
filter mappings. Targets must start with `~/`, `${XDG_CONFIG_HOME}/`,
`${XDG_DATA_HOME}/` or `${XDG_BIN_HOME}/`. Defaults are `~/.config`,
`~/.local/share` and `~/.local/bin`. Use real paths for sources and target
parents. Source and target overlap and nested targets are rejected.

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
```

Tests use temporary homes, local Git repositories and isolated command
stubs. CI builds Apple Silicon and Linux x86_64 archives in `target/dist`.
It runs the demo on macOS and `scripts/test-fedora` on Linux using a
disposable Fedora container. The Fedora check requires Docker or a
compatible `CONTAINER_RUNTIME`, network access and a Linux x86_64 build.
It checks real inventory and file deployment. Vendor enrollment and host
upgrades require separate disposable-machine testing.

For a local release archive, use `sh install.sh --archive PATH --sha256 HASH`.
For a published version, use `sh install.sh --version X.Y.Z` with an optional
independently verified `--sha256`. The installer places the executable in
`~/.local/bin/makeitso` without modifying shell startup files. To replace
a standalone installation supply `--replace-sha256` with its current digest.
CI retains build artifacts and does not publish a release.

[MIT license](LICENSE)
