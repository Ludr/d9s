#!/bin/sh
# Install d9s from a GitHub release (Linux x86_64/aarch64, static musl builds).
#
#   curl -fsSL https://raw.githubusercontent.com/Ludr/d9s/main/install.sh | sh
#
# Environment:
#   D9S_VERSION        release tag to install, e.g. v0.1.8 (default: latest)
#   D9S_INSTALL_DIR    where to put the binary (default: /usr/local/bin, which root and
#                      `sudo d9s` both find; e.g. $HOME/.local/bin for a user-only install)
#   D9S_NO_SUDO        set to 1 to never run sudo; fails if D9S_INSTALL_DIR is not writable
#   D9S_DOWNLOAD_BASE  release download URL prefix (default: GitHub releases)
#
# The download and checksum check run as you. Only when the install directory is not
# writable are the final mkdir/copy run through sudo, which may ask for your password.
#
# Other platforms: cargo install d9s
set -eu

REPO="Ludr/d9s"

# Colour only on a terminal, and never with NO_COLOR (https://no-color.org).
if [ -t 1 ] && [ -z "${NO_COLOR:-}" ]; then
    bold=$(printf '\033[1m') dim=$(printf '\033[2m') green=$(printf '\033[32m')
    yellow=$(printf '\033[33m') red=$(printf '\033[31m') reset=$(printf '\033[0m')
else
    bold="" dim="" green="" yellow="" red="" reset=""
fi

# step <label> <text>: one aligned progress line.
step() { printf '  %s%-9s%s %s\n' "$dim" "$1" "$reset" "$2"; }

# warn <line> [more lines]: a warning; later lines (usually the fix) are indented under it.
warn() {
    printf '\n%swarning:%s %s\n' "$yellow" "$reset" "$1"
    shift
    for line in "$@"; do printf '         %s\n' "$line"; done
}

err() {
    printf '%serror:%s %s\n' "$red" "$reset" "$*" >&2
    exit 1
}

# pretty <path>: the path with $HOME shown as ~.
pretty() {
    case "$1" in
        "${HOME:-/nonexistent}"/*) printf '~%s' "${1#"$HOME"}" ;;
        *) printf '%s' "$1" ;;
    esac
}

os=$(uname -s)
if [ "$os" != "Linux" ]; then
    echo "no prebuilt binary for $os; install with: cargo install d9s"
    exit 0
fi

arch=$(uname -m)
case "$arch" in
    x86_64 | amd64) target="x86_64-unknown-linux-musl" ;;
    aarch64 | arm64) target="aarch64-unknown-linux-musl" ;;
    *) err "unsupported architecture: $arch (install with: cargo install d9s)" ;;
esac

# fetch <url>: write the body to stdout.
fetch() {
    if command -v curl >/dev/null 2>&1; then
        curl -fsSL "$1"
    elif command -v wget >/dev/null 2>&1; then
        wget -qO- "$1"
    else
        err "need curl or wget"
    fi
}

tag="${D9S_VERSION:-}"
if [ -z "$tag" ]; then
    tag=$(fetch "https://api.github.com/repos/$REPO/releases/latest" |
        sed -n 's/.*"tag_name"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p' | head -n 1)
    [ -n "$tag" ] || err "could not find the latest release (set D9S_VERSION)"
fi

base="${D9S_DOWNLOAD_BASE:-https://github.com/$REPO/releases/download}"
name="d9s-$tag-$target.tar.gz"
dir="${D9S_INSTALL_DIR:-/usr/local/bin}"
bin="$dir/d9s"

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT INT TERM

printf '%sInstalling d9s %s%s %s(%s)%s\n\n' "$bold" "$tag" "$reset" "$dim" "$target" "$reset"

fetch "$base/$tag/$name" >"$tmp/$name" || err "download failed: $base/$tag/$name"
fetch "$base/$tag/$name.sha256" >"$tmp/$name.sha256" || err "download failed: $base/$tag/$name.sha256"
step download "$name"

if command -v sha256sum >/dev/null 2>&1; then
    check="sha256sum -c"
elif command -v shasum >/dev/null 2>&1; then
    check="shasum -a 256 -c"
else
    err "need sha256sum or shasum to verify the download"
fi
(cd "$tmp" && $check "$name.sha256" >/dev/null 2>&1) || err "checksum mismatch for $name; nothing installed"
step verify "SHA-256 checksum matches"

tar -xzf "$tmp/$name" -C "$tmp" d9s || err "could not unpack $name"

# writable <dir>: true if we can create files in <dir>, creating it if needed. Tested by
# writing, since [ -w ] is unreliable on some filesystems.
writable() {
    mkdir -p "$1" 2>/dev/null || return 1
    probe="$1/.d9s-write-test.$$"
    (: >"$probe") 2>/dev/null || return 1
    rm -f "$probe"
}

as=""
if ! writable "$dir"; then
    if [ "${D9S_NO_SUDO:-}" = 1 ]; then
        err "cannot write to $(pretty "$dir") and D9S_NO_SUDO=1; set D9S_INSTALL_DIR=\$HOME/.local/bin or run as root"
    fi
    command -v sudo >/dev/null 2>&1 ||
        err "cannot write to $(pretty "$dir") and sudo is not installed; run as root or set D9S_INSTALL_DIR=\$HOME/.local/bin"
    step sudo "$(pretty "$dir") needs root; sudo may ask for your password"
    sudo -v || err "sudo failed; nothing installed (or set D9S_INSTALL_DIR=\$HOME/.local/bin)"
    as="sudo"
fi

$as mkdir -p "$dir" || err "could not create $(pretty "$dir")"
$as cp "$tmp/d9s" "$bin.tmp.$$" || err "could not copy d9s to $(pretty "$dir")"
$as chmod 755 "$bin.tmp.$$"
$as mv -f "$bin.tmp.$$" "$bin"
step install "$(pretty "$bin")${as:+ (with sudo)}"

printf '\n%s✓ Installed d9s %s%s\n' "$green" "$tag" "$reset"

case ":$PATH:" in
    *":$dir:"*)
        found=$(command -v d9s 2>/dev/null || true)
        if [ -n "$found" ] && [ "$found" != "$bin" ]; then
            warn "$(pretty "$found") comes first on your PATH and hides the new install." \
                "Remove it with:" "    rm $(pretty "$found")"
        fi
        ;;
    *)
        case "$dir" in
            "${HOME:-/nonexistent}"/*) path_dir="\$HOME${dir#"$HOME"}" ;;
            *) path_dir="$dir" ;;
        esac
        warn "$(pretty "$dir") is not on your PATH." \
            "Add it to your shell profile:" "    export PATH=\"$path_dir:\$PATH\""
        ;;
esac

# sudo searches its own secure_path, not yours (older RHEL/CentOS leave out /usr/local/bin).
# Only checked when sudo was used here, so the cached credentials answer without a prompt.
if [ -n "$as" ] && sudo -n true 2>/dev/null; then
    via_sudo=$(sudo -n sh -c 'command -v d9s' 2>/dev/null || true)
    if [ -z "$via_sudo" ]; then
        warn "sudo does not search $(pretty "$dir"), so 'sudo d9s' will not find it." \
            "Run it as:" "    sudo $(pretty "$bin")"
    elif [ "$via_sudo" != "$bin" ]; then
        warn "'sudo d9s' runs $(pretty "$via_sudo"), not the new install." \
            "Remove it with:" "    sudo rm $(pretty "$via_sudo")" \
            "or run the new one directly:" "    sudo $(pretty "$bin")"
    fi
fi
