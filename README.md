# Fitz

*Make yourself at home.*

Describe your workstation in TOML. Fitz installs packages with native
package managers, runs [vendor installers](CONFIGURATION.md#script-installers) for missing apps,
deploys configuration files and installs font families from ZIP archives.

## Install

Fitz supports macOS on Apple Silicon (Homebrew) and 64-bit Linux on x86 or ARM.
Use DNF5 and Flatpak on Fedora or APT on Debian, Ubuntu and Raspberry Pi OS.

```sh
curl -fsSL https://ascarter.dev/fitz/install | sh
```

The installer puts `fitz` in `~/.local/bin`. Make sure that directory is
on your `PATH`.

## Configure your workstation

Run `fitz init` to create `~/.config/fitz/config.toml`. Uncomment the
packages you want in the generated file. Fitz uses the native package
names for each platform.

```toml
[packages.brew]
neovim = "latest"
ripgrep = "latest"

[packages.apt]
neovim = "latest"
ripgrep = "latest"

[packages.dnf]
neovim = "latest"
ripgrep = "latest"
```

```sh
fitz plan     # Preview changes
fitz apply    # Install missing packages, tools and fonts and deploy files
fitz status   # Check for drift
```

To manage your Neovim configuration, put your files in
`~/.config/fitz/nvim/` and add this rule to `config.toml`.

```toml
[[files]]
source = "nvim"
target = "${XDG_CONFIG_HOME}/nvim"
mode = "link-files"
```

Run `fitz plan` and `fitz apply` again. Fitz links each file into
`~/.config/nvim/`, leaving other files in place.

If you remove a file from a linked tree, Fitz warns about its dangling
link. Review the list with `fitz plan --only files`. To deploy any pending
file changes and remove matching dangling links, run
`fitz apply --only files --prune`. See [pruning limits](CONFIGURATION.md#pruning-dangling-links).

## Local scripts

Put executable files in `scripts/` beside your manifest. No declaration
is required. Run them explicitly from any directory.

```sh
fitz script list
fitz script run setup/tailscale
fitz script run setup/git --reset
```

Names are relative to `scripts/`, including subdirectories. Fitz skips
hidden entries and symlinks. Only run scripts you trust. Fitz executes
the selected file directly from the manifest's parent directory with
your terminal, environment and exit status. Place Fitz options before the script name.
Subsequent flags belong to the script. An optional leading `--` is stripped. Scripts use the usual manifest lookup
including `--config` and `FITZ_CONFIG_DIR`. Neither `apply` nor `update`
runs these scripts automatically.

## Optional profiles

Fitz loads `conf.d/*.toml` automatically. Put optional settings in
`profiles/NAME.toml` and select them per machine. Try the
[desktop example](examples/profiles/desktop.toml) by saving it as
`~/.config/fitz/profiles/desktop.toml`.

```sh
fitz profiles list
fitz profiles enable desktop
fitz plan
fitz apply
```

`fitz profiles disable desktop` removes the local selection. Profile commands
edit only `config.local.toml` and never install or remove software.

If you configure vendor scripts, review `fitz plan --only installers` before
applying. Both `apply` and `update` can run downloaded code for missing tools.

## Updates

`fitz self update` updates the standalone executable. `fitz update` also
syncs your Git configuration checkout, upgrades **all installed packages**
for each selected manager and applies your configuration. For installed tools,
it runs only the [update commands](CONFIGURATION.md#installer-updates) you
declare in their installer entries.

## Shell completion

Cache the commands you use by adding their generators to `config.toml`.

```toml
[completions.bash]
fitz = ["fitz", "completion", "bash"]

[completions.zsh]
fitz = ["fitz", "completion", "zsh"]
```

Run `fitz apply --only completions` and [configure your shell](CONFIGURATION.md#shell-completions)
once. `fitz update` refreshes the scripts. The standalone `fitz completion`
command still works without a configuration.

Both shells look up
executable names for `fitz script run` when you press Tab. They suggest
inactive profiles for `fitz profiles enable` and active ones for
`fitz profiles disable`. The lookup honors the selected configuration
and never runs the scripts. Run `fitz completion --help` for other shells.

See the [configuration guide](CONFIGURATION.md) for package sources,
file rules and configuration discovery, or browse the [examples](examples/).

## Developer

With stable Rust installed, build and test from the project root.

```sh
cargo build --release --locked
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked --all-targets
```

Run `scripts/demo` to try `target/release/fitz` in a temporary home.
To install from source, run `cargo install --locked --path .`.

[MIT license](LICENSE)
