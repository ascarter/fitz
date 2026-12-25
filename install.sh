#!/bin/sh
# Install only the makeitso executable. No shell or host configuration changes.
set -eu
fail() { echo "makeitso: $*" >&2; exit 1; }
usage() {
    echo 'Usage: sh install.sh [--version X.Y.Z] [--sha256 HASH] [--archive PATH] [--replace-sha256 OLD_BINARY_HASH]'
}
hash_file() {
    if command -v sha256sum >/dev/null; then
        sum=$(sha256sum <"$1")
    else
        sum=$(shasum -a 256 <"$1")
    fi
    printf '%s\n' "${sum%% *}"
}
fetch() { curl -q --proto '=https' --proto-redir '=https' -fsSL "$1" -o "$2"; }
main() {
    version=0.1.0
    archive='' expected='' replace=''
    while [ "$#" -gt 0 ]; do
        case $1 in -h|--help) usage; exit 0 ;; esac
        [ "$#" -ge 2 ] || fail "Missing value for $1"
        case $1 in
            --version) version=$2 ;;
            --sha256) expected=$2 ;;
            --archive) archive=$2 ;;
            --replace-sha256) replace=$2 ;;
            *) usage >&2; exit 2 ;;
        esac
        shift 2
    done
    case $version in ''|*[!0-9.]*) fail 'Expected a numeric release version' ;; esac
    case $(uname -s)-$(uname -m) in
        Darwin-arm64) target=aarch64-apple-darwin ;;
        Linux-x86_64) target=x86_64-unknown-linux-gnu ;;
        *) fail 'Unsupported platform' ;;
    esac
    [ "$(id -u)" != 0 ] || fail 'Run as a regular user'
    case ${HOME:-} in /*) ;; *) fail 'Expected absolute HOME' ;; esac
    umask 077
    bin=$HOME/.local/bin
    dest=$bin/makeitso
    for dir in "$HOME" "$HOME/.local" "$bin"; do
        [ ! -L "$dir" ] || fail "Unexpected symlink: $dir"
    done
    [ ! -L "$dest" ] || fail "Refusing to replace a symlink: $dest"
    mkdir -p "$bin"
    work=$(mktemp -d "$bin/.makeitso-install.XXXXXXXX")
    trap 'rm -rf "$work"' EXIT
    trap 'exit 1' HUP INT TERM
    name=makeitso-$version-$target.tar.gz
    if [ -n "$archive" ]; then
        [ -n "$expected" ] || fail 'Local archives require --sha256'
        cat <"$archive" >"$work/archive"
    else
        url=https://github.com/ascarter/makeitso/releases/download/v$version/$name
        fetch "$url" "$work/archive"
        if [ -z "$expected" ]; then
            fetch "$url.sha256" "$work/checksum"
            read -r expected filename < "$work/checksum"
            [ "$filename" = "$name" ] || fail 'Wrong checksum filename'
        fi
    fi
    [ "$(hash_file "$work/archive")" = "$expected" ] || fail 'Archive checksum mismatch'
    entries=$(tar -tzf "$work/archive")
    [ "$entries" = "$(printf 'makeitso\nLICENSE')" ] || fail 'Unexpected archive contents'
    tar -xOzf "$work/archive" makeitso >"$work/makeitso"
    chmod 755 "$work/makeitso"
    [ "$("$work/makeitso" --version)" = "makeitso $version" ] || fail 'Unexpected binary version'
    if [ -e "$dest" ] || [ -L "$dest" ]; then
        [ -f "$dest" ] && [ ! -L "$dest" ] || fail "Unexpected destination: $dest"
        if cmp -s "$dest" "$work/makeitso" && [ -x "$dest" ]; then exit 0; fi
        [ -n "$replace" ] && [ "$(hash_file "$dest")" = "$replace" ] ||
            fail 'Destination exists. Use --replace-sha256 with the current standalone binary digest to replace it.'
        mv -f "$work/makeitso" "$dest"
    else
        ln "$work/makeitso" "$dest"
    fi
    echo "Installed $dest"
    case ":$PATH:" in *":$bin:"*) ;; *) echo "Add $bin to PATH to use makeitso." ;; esac
}
main "$@"
