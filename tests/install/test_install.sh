#!/bin/sh
# Tests for install.sh. Runs offline: releases are served from a temp dir via file://,
# and `uname` is faked with a PATH shim so this also runs on macOS.
set -eu

ROOT=$(cd "$(dirname "$0")/../.." && pwd)
INSTALL="$ROOT/install.sh"
WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT
FAILED=0

fail() { echo "FAIL: $*"; FAILED=1; }
pass() { echo "ok:   $*"; }

# fake_uname <os> <arch>: a bin dir whose `uname` reports the given values.
fake_uname() {
    dir="$WORK/shim-$1-$2"
    mkdir -p "$dir"
    cat > "$dir/uname" <<SHIM
#!/bin/sh
case "\${1:-}" in
  -m) echo "$2" ;;
  *) echo "$1" ;;
esac
SHIM
    chmod +x "$dir/uname"
    echo "$dir"
}

sha256() {
    if command -v sha256sum >/dev/null 2>&1; then sha256sum "$@"; else shasum -a 256 "$@"; fi
}

# make_release <tag> <target> [bad]: tarball with a dummy d9s plus its .sha256.
make_release() {
    tag=$1 target=$2
    dir="$WORK/releases/$tag"
    stage="$WORK/stage-$target"
    mkdir -p "$dir" "$stage"
    printf '#!/bin/sh\necho "d9s dummy %s"\n' "$tag" > "$stage/d9s"
    chmod +x "$stage/d9s"
    name="d9s-$tag-$target.tar.gz"
    tar -czf "$dir/$name" -C "$stage" d9s
    (cd "$dir" && sha256 "$name" > "$name.sha256")
    if [ "${3:-}" = bad ]; then
        printf '%064d  %s\n' 0 "$name" > "$dir/$name.sha256"
    fi
}

run_install() { # <shim dir> <install dir> ; prints output, returns exit code
    PATH="$1:$PATH" D9S_VERSION=v0.1.0 D9S_DOWNLOAD_BASE="file://$WORK/releases" \
        D9S_INSTALL_DIR="$2" sh "$INSTALL" 2>&1
}

# 1. installs the right binary
make_release v0.1.0 x86_64-unknown-linux-musl
dest="$WORK/bin1"
if out=$(run_install "$(fake_uname Linux x86_64)" "$dest"); then
    if [ -x "$dest/d9s" ] && [ "$("$dest/d9s")" = "d9s dummy v0.1.0" ]; then
        pass "installs into D9S_INSTALL_DIR"
    else
        fail "binary missing or wrong: $out"
    fi
    case "$out" in
        *"not on your PATH"*) pass "warns when install dir is not on PATH" ;;
        *) fail "no PATH warning: $out" ;;
    esac
    perms=$(find "$dest/d9s" -perm 755 -print)
    if [ -n "$perms" ]; then pass "mode 755"; else fail "mode is not 755"; fi
else
    fail "install exited non-zero: $out"
fi

# 2. arm64 maps to aarch64 musl
make_release v0.1.0 aarch64-unknown-linux-musl
if out=$(run_install "$(fake_uname Linux arm64)" "$WORK/bin2") && [ -x "$WORK/bin2/d9s" ]; then
    pass "arm64 → aarch64-unknown-linux-musl"
else
    fail "arm64 install: $out"
fi

# 3. bad checksum: exit 1, nothing installed
rm -rf "$WORK/releases"
make_release v0.1.0 x86_64-unknown-linux-musl bad
if out=$(run_install "$(fake_uname Linux x86_64)" "$WORK/bin3"); then
    fail "bad checksum exited 0: $out"
else
    if [ ! -e "$WORK/bin3/d9s" ]; then
        pass "bad checksum exits non-zero and installs nothing"
    else
        fail "installed despite bad checksum"
    fi
    case "$out" in *checksum*) pass "says checksum" ;; *) fail "no checksum message: $out" ;; esac
fi

# 4. macOS: cargo message, exit 0
if out=$(run_install "$(fake_uname Darwin arm64)" "$WORK/bin4"); then
    case "$out" in
        *"no prebuilt binary for Darwin; install with: cargo install d9s"*) pass "Darwin prints cargo hint and exits 0" ;;
        *) fail "Darwin message: $out" ;;
    esac
    [ ! -e "$WORK/bin4/d9s" ] || fail "installed on Darwin"
else
    fail "Darwin exited non-zero: $out"
fi

# 5. unsupported arch: exit 1
if out=$(run_install "$(fake_uname Linux riscv64)" "$WORK/bin5"); then
    fail "riscv64 exited 0: $out"
else
    case "$out" in *riscv64*) pass "unsupported arch exits non-zero" ;; *) fail "arch message: $out" ;; esac
fi

# 6. no dir on PATH warning when it is on PATH
rm -rf "$WORK/releases"
make_release v0.1.0 x86_64-unknown-linux-musl
mkdir -p "$WORK/onpath"
if out=$(PATH="$WORK/onpath:$PATH" run_install "$(fake_uname Linux x86_64)" "$WORK/onpath"); then
    case "$out" in *"not on your PATH"*) fail "warned although on PATH" ;; *) pass "no warning when on PATH" ;; esac
else
    fail "on-PATH install: $out"
fi

# fake_sudo: a bin dir with a `sudo` that logs each call to $WORK/sudo.log and runs the
# command as us. To stand in for root it first makes $FAKE_SUDO_GRANT writable.
# `sh -c` lookups run with PATH=$FAKE_SUDO_PATH, to mimic sudo's secure_path.
fake_sudo() {
    dir="$WORK/shim-sudo"
    mkdir -p "$dir"
    cat > "$dir/sudo" <<'SHIM'
#!/bin/sh
echo "$*" >> "$WORK/sudo.log"
[ "${1:-}" = -v ] && exit 0
[ "${1:-}" = -n ] && shift
[ -n "${FAKE_SUDO_GRANT:-}" ] && chmod u+w "$FAKE_SUDO_GRANT"
if [ "${1:-}" = sh ] && [ -n "${FAKE_SUDO_PATH:-}" ]; then
    PATH="$FAKE_SUDO_PATH" exec "$@"
fi
exec "$@"
SHIM
    chmod +x "$dir/sudo"
    echo "$dir"
}
export WORK

# locked_dir <name>: an existing directory we cannot write to.
locked_dir() {
    mkdir -p "$WORK/$1"
    chmod 555 "$WORK/$1"
    echo "$WORK/$1"
}

# 7. default install dir is /usr/local/bin (download of a missing release fails first,
#    so nothing is written there)
if out=$(PATH="$(fake_uname Linux x86_64):$PATH" D9S_VERSION=v9.9.9 \
    D9S_DOWNLOAD_BASE="file://$WORK/releases" sh "$INSTALL" 2>&1); then
    fail "missing release exited 0: $out"
else
    case "$out" in
        *"/usr/local/bin"*) fail "touched /usr/local/bin before the download: $out" ;;
        *"download failed"*) pass "download runs before anything is installed" ;;
        *) fail "missing release message: $out" ;;
    esac
fi
# shellcheck disable=SC2016 # matching the literal source line
if grep -q 'dir="${D9S_INSTALL_DIR:-/usr/local/bin}"' "$INSTALL"; then
    pass "defaults to /usr/local/bin"
else
    fail "default install dir is not /usr/local/bin"
fi

# 8. writable dir: sudo is never called
rm -f "$WORK/sudo.log"
SUDO_SHIM=$(fake_sudo)
if out=$(run_install "$SUDO_SHIM:$(fake_uname Linux x86_64)" "$WORK/bin8"); then
    if [ -x "$WORK/bin8/d9s" ] && [ ! -e "$WORK/sudo.log" ]; then
        pass "writable dir installs without sudo"
    else
        fail "writable dir: sudo used or nothing installed: $out"
    fi
else
    fail "writable dir install: $out"
fi

# 9. locked dir: sudo -v first, then the copy through sudo
rm -f "$WORK/sudo.log"
locked=$(locked_dir bin9)
if out=$(FAKE_SUDO_GRANT="$locked" run_install "$SUDO_SHIM:$(fake_uname Linux x86_64)" "$locked"); then
    if [ -x "$locked/d9s" ] && [ "$(head -n 1 "$WORK/sudo.log")" = "-v" ] &&
        grep -q "^cp " "$WORK/sudo.log"; then
        pass "locked dir installs through sudo after sudo -v"
    else
        fail "locked dir via sudo: $out / $(cat "$WORK/sudo.log" 2>/dev/null)"
    fi
    case "$out" in *"needs root"*) pass "says why sudo is needed" ;; *) fail "no sudo reason: $out" ;; esac
else
    fail "locked dir install: $out"
fi

# 10. sudo's secure_path lacks the dir: warn with the full path
rm -f "$WORK/sudo.log"
locked=$(locked_dir bin10)
if out=$(FAKE_SUDO_GRANT="$locked" FAKE_SUDO_PATH="/usr/bin:/bin" \
    run_install "$SUDO_SHIM:$(fake_uname Linux x86_64)" "$locked"); then
    case "$out" in
        *"sudo does not search $locked"*"Run it as:"*"sudo $locked/d9s"*) pass "warns when sudo cannot find d9s" ;;
        *) fail "no secure_path warning: $out" ;;
    esac
else
    fail "secure_path install: $out"
fi

# 11. D9S_NO_SUDO=1 with a locked dir: fails, nothing installed, no sudo call
rm -f "$WORK/sudo.log"
locked=$(locked_dir bin11)
if out=$(D9S_NO_SUDO=1 run_install "$SUDO_SHIM:$(fake_uname Linux x86_64)" "$locked"); then
    fail "D9S_NO_SUDO exited 0: $out"
else
    if [ ! -e "$locked/d9s" ] && [ ! -e "$WORK/sudo.log" ]; then
        case "$out" in
            *"D9S_INSTALL_DIR"*) pass "D9S_NO_SUDO fails without sudo and names D9S_INSTALL_DIR" ;;
            *) fail "D9S_NO_SUDO message: $out" ;;
        esac
    else
        fail "D9S_NO_SUDO installed or called sudo"
    fi
fi

# 12. an older d9s earlier on PATH: warn that it hides the new install
mkdir -p "$WORK/old" "$WORK/new"
printf '#!/bin/sh\n' > "$WORK/old/d9s" && chmod +x "$WORK/old/d9s"
if out=$(PATH="$WORK/old:$WORK/new:$PATH" run_install "$(fake_uname Linux x86_64)" "$WORK/new"); then
    case "$out" in
        *"$WORK/old/d9s comes first on your PATH"*) pass "warns about an older d9s earlier on PATH" ;;
        *) fail "no shadow warning: $out" ;;
    esac
else
    fail "shadow install: $out"
fi

chmod -R u+w "$WORK"
exit $FAILED
