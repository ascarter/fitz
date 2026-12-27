# Releasing Fitz

[GitHub Actions](.github/workflows/check.yml) builds and tests each branch
push, pull request and manual run. A pushed `vX.Y.Z` tag also triggers
publication after all three native builds pass.

## Prepare

1. Set the version in `Cargo.toml` and the installer default in `install.sh`.
   Run `cargo check` to update `Cargo.lock`.
2. Optionally write `releases/vX.Y.Z.md`. GitHub prepends these highlights
   to its generated change notes.
3. Run the [developer checks](README.md#developer) and rehearse packaging
   and publication locally.

   ```sh
   scripts/package
   scripts/test-installer
   scripts/test-release
   ```

   The installer test uses a temporary home and simulates downloads,
   self-replacement and resumption of the original update command. The release
   rehearsal uses a stand-in for the GitHub CLI.
4. Commit the changes, push to `main` and wait for the checks to pass.
   Build Linux artifacts on Ubuntu 22.04 to keep their glibc requirements
   compatible with Debian 12. Test the packaged binaries on both architectures
   before changing the build image.
   The macOS runner runs the demo. Both Linux runners run
   `scripts/test-fedora` and `scripts/test-apt` in disposable Fedora, Debian
   and Ubuntu containers. Run `scripts/test-apt ubuntu:24.04` for Ubuntu.
   To run these tests locally, use a Linux build, Docker or a compatible `CONTAINER_RUNTIME`,
   and network access.

## Publish

From the tested commit, create and push the matching tag. For example,
to publish version 0.4.0, run these commands.

```sh
git tag -a v0.4.0 -m "Fitz v0.4.0"
git push origin refs/tags/v0.4.0
```

The workflow rebuilds the tag on Apple Silicon macOS, Linux AMD64 and
Linux ARM64. The publication job uses the repository token to run
[`scripts/release`](scripts/release). It checks the tag against the Cargo
version, verifies the three archive checksums and creates a GitHub Release.
An existing release stays intact.

## Verify

Check the [release](https://github.com/ascarter/fitz/releases/latest) for the
notes, `install.sh`, three `fitz-X.Y.Z-<target>.tar.gz` archives and their
`.sha256` files. Each archive contains `fitz` and the MIT license.

The Cloudflare rule for `https://ascarter.dev/fitz/install` redirects to
`https://github.com/ascarter/fitz/releases/latest/download/install.sh`.
Keep the asset name stable. After GitHub marks the release as latest,
compare the public installer with the tagged file from the clean checkout.

```sh
curl -fsSL https://ascarter.dev/fitz/install | cmp - install.sh
```
