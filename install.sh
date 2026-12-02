#!/bin/sh
# Install d9s from a GitHub release (Linux x86_64/aarch64, static musl builds).
#
#   curl -fsSL https://raw.githubusercontent.com/Ludr/d9s/main/install.sh | sh
#
# Environment:
#   D9S_VERSION        release tag to install, e.g. v0.1.1 (default: latest)
#   D9S_INSTALL_DIR    where to put the binary (default: $HOME/.local/bin)
#   D9S_DOWNLOAD_BASE  release download URL prefix (default: GitHub releases)
#
# Other platforms: cargo install d9s
set -eu

REPO="Ludr/d9s"

err() {
    echo "d9s install: $*" >&2
    exit 1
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
dir="${D9S_INSTALL_DIR:-$HOME/.local/bin}"

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT INT TERM

echo "downloading d9s $tag ($target)"
fetch "$base/$tag/$name" >"$tmp/$name" || err "download failed: $base/$tag/$name"
fetch "$base/$tag/$name.sha256" >"$tmp/$name.sha256" || err "download failed: $base/$tag/$name.sha256"

if command -v sha256sum >/dev/null 2>&1; then
    check="sha256sum -c"
elif command -v shasum >/dev/null 2>&1; then
    check="shasum -a 256 -c"
else
    err "need sha256sum or shasum to verify the download"
fi
(cd "$tmp" && $check "$name.sha256" >/dev/null 2>&1) || err "checksum mismatch for $name; nothing installed"

tar -xzf "$tmp/$name" -C "$tmp" d9s || err "could not unpack $name"
mkdir -p "$dir"
cp "$tmp/d9s" "$dir/d9s.tmp.$$"
chmod 755 "$dir/d9s.tmp.$$"
mv -f "$dir/d9s.tmp.$$" "$dir/d9s"
echo "installed d9s $tag to $dir/d9s"

case ":$PATH:" in
    *":$dir:"*) ;;
    *) echo "warning: $dir is not on your PATH; add it, e.g. export PATH=\"$dir:\$PATH\"" ;;
esac
