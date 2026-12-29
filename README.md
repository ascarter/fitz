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

### Upgrade a standalone installation

Starting with 0.3.1, update the executable independently of your configuration.

```sh
fitz self update
```

`fitz update` also checks for a newer stable Fitz release before reading
your configuration. Use `fitz update --no-self-update` to skip that check.
Use the original manager for installations outside `~/.local/bin/fitz`.

#### One-time upgrade from 0.3.0 or earlier

Confirm `command -v fitz` points to the regular file `~/.local/bin/fitz`
installed by this script. For a package-managed installation use its manager.
Keep a backup for rollback. The installer checks the current binary digest
before replacing it.

```sh
bin="$HOME/.local/bin/fitz"
backup=$(mktemp "$bin.backup.XXXXXX") &&
  cp -p "$bin" "$backup" &&
  digest=$(if command -v sha256sum >/dev/null; then sha256sum; else shasum -a 256; fi < "$backup") &&
  installer=$(curl -fsSL https://ascarter.dev/fitz/install) &&
  sh -c "${installer:?Empty installer}" sh --replace-sha256 "${digest%% *}" &&
  "$bin" --version
```

Run `fitz plan` before applying changes. To roll back, restore the saved
binary with `cp -p "$backup" "$bin"` and use a compatible configuration.

### Moving to 0.4.1

Upgrade Fitz before pulling a configuration with RPM `gpgkey` declarations,
even on macOS. Versions before 0.4.1 reject that field. Versions before
0.4.0 also reject `[packages.apt]`. With standalone Fitz 0.3.1 or newer,
run `fitz self update` and confirm `fitz --version` before switching.

## Shell completion

Run `fitz completion --help` to list shells. For Zsh, add the following
after `compinit` in your `.zshrc`. No manifest is required.

```zsh
source <(fitz completion zsh)
```

## Configure your workstation

Run `fitz init` to create `~/.config/fitz/config.toml`. Use the native
package names for each platform you manage.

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

After updating Fitz, `fitz update` syncs Git configuration checkouts, upgrades
packages and applies your changes. **Upgrades cover all installed packages**
for each selected manager, including those outside your configuration.

Split shared settings into `conf.d/*.toml` and select machine-specific profiles
in `config.local.toml` alongside `config.toml`. For example, create
`profiles/desktop.toml` and run the following commands.

```sh
fitz profiles list      # Mark active profiles
fitz profiles status    # Active names only
fitz profiles enable desktop
fitz plan
fitz apply
```

Use `fitz profiles disable desktop` to stop selecting it. Selection edits
only the local include list. It never installs or removes software.

Review `fitz plan --only installers` before enabling vendor scripts. Both
apply and update can run downloaded code for missing tools. Use the vendor’s
own updater for installed tools.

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
