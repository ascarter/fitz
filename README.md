# Fitz

*Make yourself at home.*

Describe your workstation in TOML. Fitz installs packages with native
package managers, deploys configuration files and installs font families from ZIP archives.

## Install

Fitz supports macOS on Apple Silicon (Homebrew) and Fedora (DNF5 and Flatpak).

```sh
curl -fsSL https://ascarter.dev/fitz/install | sh
```

The installer puts `fitz` in `~/.local/bin`. Make sure that directory is
on your `PATH`.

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

[packages.dnf]
neovim = "latest"
ripgrep = "latest"
```

```sh
fitz plan     # Preview changes
fitz apply    # Install missing packages and deploy files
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

`fitz update` syncs your configuration if you keep it in Git, then upgrades
packages and applies your changes. **Upgrades cover all installed packages**
for each selected manager, including those outside your configuration.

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
