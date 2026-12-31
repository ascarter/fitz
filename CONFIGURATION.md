# Configuring Fitz

Start with a single `config.toml` or organize your declarations by topic.
The [example configuration](examples/) loads shared packages and editor
settings by default. Desktop applications are an optional profile.

## Configuration discovery

The first configured location wins. An unreadable or missing file at
that location is an error.

1. `--config PATH`
2. `FITZ_CONFIG` pointing to a file
3. `$FITZ_CONFIG_DIR/config.toml`
4. `$XDG_CONFIG_HOME/fitz/config.toml`, normally `~/.config/fitz/config.toml`

Relative entry paths resolve from the current directory. Set `FITZ_CONFIG` or
`FITZ_CONFIG_DIR` to an absolute path to use the same configuration everywhere.

### Split a manifest

With `config.toml` as the entry point, Fitz also loads adjacent
`conf.d/*.toml` files in lexical order after the main file. The directory
is optional. A differently named entry point skips automatic fragment
and local manifest discovery.

The directory containing the entry manifest is the configuration root.
Includes, file sources, local font archives and DNF repository files all
resolve from that root, even in nested profiles. Use relative paths
without `..`, symlinks or `.git` components. For example, a profile in
`profiles/` refers to `config/editor/init` directly. Passing the profile
itself to `--config` instead makes `profiles/` the root.

When migrating from 0.6.0, rewrite paths in included manifests from the
entry directory and remove `expected_url` from DNF and Flatpak sources.
Preview the migrated checkout with the matching binary before deployment.

An `include` list belongs at the top level, before any table headers.
Any TOML file can serve as an entry point.

```toml
include = ["common.toml", "profiles/*.toml"]

[packages.cask]
ghostty = "latest"
```

Explicit includes are depth-first in list order. One `*` in the final
filename component matches files in lexical order, excluding hidden names
unless the pattern starts with a dot. A glob can match zero files. Missing
directories, missing literal files (except missing local profile selections
below), cycles and nesting beyond 64 files are errors. Repeated files are
read once. Identical applicable declarations coalesce and conflicts report
their origins. There is no override order.

When the entry point is `config.toml`, Fitz loads an adjacent
`config.local.toml` after any shared fragments. Use it to select profiles
for this machine and add `/config.local.toml` to your repository’s `.gitignore`.

```toml
include = ["profiles/desktop.toml", "profiles/virtualization.toml"]
```

If a literal `profiles/NAME.toml` selection no longer exists, Fitz warns
and ignores it in the adjacent `config.local.toml`. This lets machines
continue using the remaining profiles after a repository update. Run
`fitz profiles disable NAME` to remove the stale selection from the local
file. If the profile is missing and has no direct local selection, the
command reports an unknown profile.
Other missing includes, broken symlinks, invalid manifests and explicitly
enabling an unknown profile are still errors.

Profiles are ordinary manifests. The usual conflict rules apply. Other
`*.local.toml` files have no special meaning. They load only through normal
discovery such as `conf.d/*.toml` or explicit includes.

### Select profiles

Create regular files named `profiles/NAME.toml` next to the main manifest.
Use simple names like `desktop` or `dev-tools`. Hidden files, symlinks and
`*.local.toml` files are excluded from the profile list.

```sh
fitz profiles                 # Show help
fitz profiles list            # All names, with (active) on selected profiles
fitz profiles status          # Active names only, one per line
fitz profiles enable desktop
fitz profiles disable desktop
```

Listing shows which profiles are loaded, including indirect includes.
Selection requires a `config.toml` entry point. Fitz checks the resulting
include graph before atomically writing the local file. It preserves other
settings. If another include or glob would keep a profile active, edit that
include directly. Disabling a profile never removes installed resources.
Run `fitz plan` before applying changes.

## Package declarations

Use the native name as the key in each section. Fitz reads Homebrew
formulae and casks on macOS, DNF packages and user Flatpaks on Fedora,
and APT packages on Debian, Ubuntu and Raspberry Pi OS.
List a tool under each manager you use, even when its name is the same.

```toml
[packages.brew]
fd = "latest"
fzf = "latest"
"postgresql@17" = "latest"

[packages.cask]
ghostty = "latest"

[packages.apt]
fd-find = "latest"
fzf = "latest"

[packages.dnf]
fd-find = "latest"
fzf = "latest"
"@development-tools" = "latest"
vendor-cli = { arch = "x86_64" }
vendor-app = [
    { arch = "x86_64", url = "https://example.org/app.x86_64.rpm" },
    { arch = "aarch64", url = "https://example.org/app.aarch64.rpm" },
]
```

`"latest"` and `{ version = "latest" }` ask the manager to install its
current candidate when a package is missing. Any installed version
satisfies `apply`. Use `update` for upgrades.

An options table can restrict a package to one `arch`. For alternatives,
give each table a distinct architecture. Fitz selects the matching entry.
Repeated identical declarations merge. Conflicting declarations identify
both files.

### APT packages

Use native package names from configured repositories. Fitz selects APT for
`debian`, `ubuntu` and `raspbian` in `/etc/os-release`. Use the actual ID for
distro filters. Linux release binaries require amd64 or arm64 user space.
Fitz reads the local dpkg inventory for installed native and architecture-
independent packages. A foreign architecture or residual configuration alone
does not satisfy a declaration.

When packages are missing, apply refreshes the package indexes and runs
`sudo apt-get install -y --no-remove` for those packages. Failed refreshes
stop installation. Resolve repository errors before retrying. Manage third-party
repositories and signing keys separately.

### Homebrew sources

Formulae and casks share taps. Use unqualified package names and provide
the HTTPS Git URL of each tap. Fitz checks the local Git origin against
this URL, including when the tap is already installed.

```toml
[sources.brew]
"owner/tools" = { url = "https://github.com/owner/homebrew-tools" }
```

### DNF and Flatpak sources

```toml
[sources.dnf]
editor = { copr = "owner/project" }
vendor = { url = "https://example.org/vendor.repo" }
code = { file = "repos/dnf/code.repo" }

[packages.dnf]
flatpak = "latest"

[sources.flatpak]
flathub = { url = "https://dl.flathub.org/repo/flathub.flatpakrepo" }

[packages.flatpak]
"org.signal.Signal" = { remote = "flathub" }
```

Choose one of `url`, `file` or `copr` for each DNF source. A descriptor
must contain a single repository whose ID matches the declaration.
Flatpak sources use `url` and the table key names the user remote.

Fitz downloads remote descriptors over HTTPS on enrollment. Subsequent
checks use the installed configuration without fetching the descriptor
or pinning a package endpoint. Fitz checks HTTPS and enabled status,
DNF package signatures and TLS settings, and Flatpak GPG verification.
DNF handles signing keys and prompts. Review the publisher before accepting.

For a local DNF source, Fitz validates the file with DNF during planning
and uses `dnf config-manager addrepo` to install it as `<id>.repo` in the
first DNF repository directory. A different file, even a comment change,
blocks deployment. Compare the two paths in the diagnostic and back up
local changes before reconciling them. Fitz does not overwrite an existing
descriptor. Repository changes can affect future package transactions.

Use `"@group-id"` for DNF groups. A DNF package with a direct HTTPS
`url` uses a vendor RPM. Its name and architecture must match the request
and host. Optional `sha256` checks the downloaded bytes. RPM signature
verification is required even with a digest. External downloads require
curl. Privileged DNF commands use sudo.

To pin a vendor signer, add a public key URL and full primary fingerprint
to a direct RPM declaration. Verify both with the publisher first.

```toml
[packages.dnf.1password]
arch = "x86_64"
url = "https://downloads.1password.com/linux/rpm/stable/x86_64/1password-latest.rpm"
gpgkey = { url = "https://downloads.1password.com/linux/keys/1password.asc", fingerprint = "3FEF9748469ADBE15DA7CA80AC2D62742012EA22" }
```

This requires GnuPG and rpmkeys. Fitz verifies the RPM against the pinned
key in a temporary database before asking to import it system-wide if
needed. Declining or closing stdin stops deployment. Imported keys remain
trusted for future RPM transactions. If verification fails, check for key
rotation with the vendor before changing the fingerprint.

For a pinned RPM that passes an RPM test transaction, Fitz disables all
repositories and confirms the local install automatically. If dependencies
require repositories, DNF retains its prompts. Repository enrollment and
ordinary DNF transactions also retain their prompts.

The plan lists pending work in apply order. On Fedora, Fitz installs
`dnf5-plugins` first if source setup requires it, then adds repositories
and COPRs, installs vendor RPMs and refreshes metadata before installing
ordinary DNF packages and groups. This lets a vendor RPM provide the
repository for a companion CLI. Flatpak remotes precede their applications.
Vendor scripts and file deployment follow package installation.

Flatpak operates in user scope. Each application names a declared remote.
Install and update use `--assumeyes` to accept application permissions,
required runtimes and Flatpak’s preferred responses without pausing.
Review the selected applications before applying. Adding a remote remains
a separate step without automatic confirmation.
An existing Flatpak installation works independently of DNF. Declare the
`flatpak` DNF package to install the executable if needed.

## Script installers

Declare a vendor installation script by its HTTPS URL.

```toml
[installers.uv]
update = ["uv", "self", "update"]
url = "https://astral.sh/uv/install.sh"
shell = "sh"
executable = "~/.local/bin/uv"
env = { UV_INSTALL_DIR = "${HOME}/.local/bin", UV_NO_MODIFY_PATH = "1" }

[installers.rustup]
url = "https://sh.rustup.rs"
args = ["-y", "--no-modify-path"]
executable = "~/.cargo/bin/rustup"
os = "linux"
distro = "fedora"
```

Fitz checks for the installer name on PATH or, when specified, an executable at
the exact path using the same prefixes as file targets. This check does
not set the installation directory. Configure that with vendor arguments
or environment variables. A broken link or
non-executable at that path blocks deployment. The optional `os`, `distro`
and `arch` filters work like file filters.

Review `fitz plan --only installers` and the vendor scripts before applying.
Plan and status never download installers. Apply and update run installers for missing
tools in name order after packages. Fitz downloads each script completely
over HTTPS before running it as your user with `sh` (default) or `bash`.
Arguments are literal strings. Installer environment values expand only
`${HOME}`. Keep secrets out of manifests and URLs.

**Trust the source before enabling an installer.** Scripts can change upstream
and execute arbitrary code on first install, including after a Git update.
Fitz checks the exit status and executable, but cannot undo script changes.
Inspect partial installs before retrying. Existing executables skip installation.

### Installer updates

An optional `update` array names a command followed by literal arguments.
Only `fitz update` runs it, once per selected, already installed tool, before
completion generation. A missing tool is installed once without an immediate
update. Omit the field for applications that manage their own upgrades.

Fitz runs the command directly in the caller's environment. When the command
name matches the installer name, an explicit `executable` takes precedence.
Otherwise Fitz searches PATH. The installer's `shell`, `env` and `args` apply
only to installation. Review update commands before trusting a checkout.
They can run on every update, including after Git synchronization.

Use `fitz update --only installers --no-sync --no-self-update` to limit work
to installers. The vendor command decides whether an upgrade is available.
Plan and status check presence only. A failed command stops deployment.
Inspect the named tool and retry after resolving the error.
Use the vendor's tools for upgrades and removal.

## Font declarations

Declare one ZIP per family. Family names identify declarations. Fitz installs
every supported face in the selected archive, including nested directories.

```toml
[fonts]
Lilex = { source = "fonts/Lilex.zip" }
# For a remote archive replace the placeholder with its verified SHA-256.
# Example = { source = "https://example.org/Example.zip", sha256 = "<64 hex digits>" }
```

Local paths follow the file source rules. Remote sources require HTTPS,
curl and a pinned SHA-256. The digest is optional for local archives.
Commands inspecting fonts download remote archives into temporary storage
each time, including plan and status. Use local archives for offline checks.

Fitz stages nonempty TTF, OTF, TTC and OTC files by extension (up to 512 MiB
per family). Review the source and the included faces before deployment.
Only basenames are installed. Duplicate targets, conflicting local files
and symlinks block deployment. Existing identical copies are left alone.
Removing a family does not delete installed fonts.

macOS uses `~/Library/Fonts`. Linux uses `${XDG_DATA_HOME}/fonts` and
runs `fc-cache -f` once after installing any fonts. If that command fails,
the copies remain installed. Repair fontconfig and run `fc-cache -f` manually.

## File declarations

```toml
[[files]]
mode = "link-files"
source = "config"
target = "${XDG_CONFIG_HOME}"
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

### Pruning dangling links

For an active `link-files` rule, Fitz checks the destination directory
corresponding to each existing source directory, including empty ones.
A candidate must be a symlink whose stored absolute path exactly matches
the missing source at the same relative name. Fitz infers this from the
current rule. A manually created link with the same path also qualifies.

`plan`, `status`, `apply` and `update` warn about these links on stderr.
Warnings alone do not cause failure. Review them with the same configuration
you intend to apply.

```sh
fitz plan --only files
fitz apply --only files --prune
```

`--prune` is opt-in on each apply. The command still applies all selected
changes. After verification, Fitz rechecks each candidate before removing
the link. Stop if the plan includes unexpected changes. To recover a link,
restore the source and apply again.

Fitz skips copies, real files, ignored names, unrelated links and removed
rules. It does not descend into destination directories without a matching
source directory. Review those manually if you remove a whole subtree.
A missing declared source root still blocks deployment.

## Shell completions

Declare the commands to complete separately for each shell. Each value is
an executable name followed by literal arguments. The generator and the
command being completed can differ.

```toml
[completions.bash]
fitz = ["fitz", "completion", "bash"]
cargo = ["rustup", "completions", "bash", "cargo"]

[completions.zsh]
fitz = ["fitz", "completion", "zsh"]
cargo = ["rustup", "completions", "zsh", "cargo"]
gh = { os = "linux", command = ["gh", "completion", "-s", "zsh"] }
```

Review the generators and their sources before applying. They run as you
and produce shell code. Syntax validation cannot establish trust. Use
simple command names without paths. Fitz runs the argument vector directly
without shell expansion. Identical declarations merge and conflicts fail
before deployment. Fitz uses its own running binary for `fitz completion`.
Otherwise it searches absolute PATH entries. During a full deployment a
matching installer's explicit executable takes precedence if present.

```sh
fitz plan --only completions --verbose
fitz apply --only completions
fitz status --only completions
fitz update --only completions --no-sync --no-self-update
```

Plan and status inspect files without executing generators. Apply generates
missing or changed declarations after installation. Update regenerates them
even if the arguments have not changed. The last command above refreshes
only completions without Git synchronization or a Fitz upgrade.

Fitz honors declarations even when a package supplies its own completion.
Missing generators and shells are skipped. Use `--verbose` to see skips.
An array applies everywhere. Use the table form with `os = "linux"` or
`os = "macos"` to limit generation. In the example, macOS can use Homebrew's
`gh` completion. Removing or filtering out a command retires its unmodified
Fitz cache on the next apply. Open a fresh shell to use the package version.

Generated files live under `${XDG_STATE_HOME:-$HOME/.local/state}/fitz/completions`.
For Zsh put this before your existing `compinit` call, or include the last
line if you do not already initialize completion.

```zsh
fpath=("${XDG_STATE_HOME:-$HOME/.local/state}/fitz/completions/zsh" $fpath)
autoload -Uz compinit && compinit
```

For Bash, add this to your interactive `.bashrc` after system completions.

```bash
for file in "${XDG_STATE_HOME:-$HOME/.local/state}"/fitz/completions/bash/*.bash; do
    if [[ -f $file && ! -L $file ]]; then source "$file"; fi
done
unset file
```

Open a new shell after changes. Check `complete -p fitz` in Bash or
`print -r -- ${_comps[fitz]}` in Zsh. Do not source a second copy.

Each script is syntax checked before atomic publication. Unchanged output
keeps its timestamp. If generation fails, the previous file stays in place.
Fix the generator and rerun the refresh. Changing or removing a declaration
can replace or retire an unmodified cache file belonging to this entry point.
A moved checkout has a different identity. Back up conflicting local files
outside the cache before retrying.

## Commands

| Command | Behavior | Exit 0 |
|---|---|---|
| `completion <shell>` | Generate a shell completion script without loading configuration | Script written to stdout |
| `init` | Write a commented manifest | Created a new file |
| `profiles list` | Mark active profiles in the full list | Selection resolved |
| `profiles status` | Print active names only | Selection resolved, even when empty |
| `profiles enable NAME` / `profiles disable NAME` | Edit local includes only | Selection satisfied |
| `plan` | Inspect packages, installers, files and fonts | No blockers, even if changes are pending |
| `apply` | Preflight, install missing resources, deploy and verify | Requirements satisfied |
| `status` | Inspect and report drift | Requirements satisfied |
| `self update` | Update the standalone executable only | Current or upgraded |
| `update` | Update Fitz, synchronize Git when applicable, preflight, upgrade, apply and verify | Update completed and verified |

Operational errors return 1. Invalid CLI syntax returns 2. A clean plan
prints `No changes needed.` Successful
status and unchanged apply are quiet unless there are warnings. Failures go to stderr.

- `--verbose` includes satisfied items.
- `--only completions`, `--only installers`, `--only files`, `--only fonts` or `--only packages` limits inspection and deployment.
  Each scope is independent. Run an unrestricted plan before splitting work.
- `plan --diff` shows unified text diffs for conflicts, which may expose private data.
- `update --no-self-update` skips the Fitz release check.
- `update --no-sync` skips Git synchronization only. **Package upgrades still run.**

### Updating a workstation

For a standalone installation, `fitz update` checks the latest stable GitHub
release before reading the configuration, even with `--only`. A newer release
is installed and the new binary resumes the original command once, skipping
the second release check. If the check or installation fails, deployment
stops. Retry or explicitly pass `--no-self-update` to use the current binary.
A later deployment failure leaves the upgraded Fitz in place.

`fitz self update` works without a valid configuration. It reports the
running version when current or newer. Workstation updates also report Git
sync status and confirm successful verification. Both commands use the embedded
installer to verify the archive checksum and binary version and atomically
replace the standalone file. Only a single-link executable at
`~/.local/bin/fitz` is eligible. Other installations skip automatic updates
and reject explicit self-update. Use their original installation manager.

Only `update` synchronizes configuration. A plain directory works without Git.
If the entry point is inside a Git worktree, it must be tracked and the
current branch must have a configured upstream. The worktree must be clean,
including untracked files other than ignored files. Detached HEAD, ongoing
Git operations, local-only commits, divergence and fetch failures stop the
update. Fitz fetches the upstream and fast-forwards only, reporting the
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
| APT | `sudo apt-get update --error-on=any` followed by `sudo apt-get upgrade -y` |
| DNF | `sudo dnf upgrade --refresh` |
| Flatpak | `flatpak update --user --assumeyes` if available |
