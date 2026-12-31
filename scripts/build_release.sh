#!/usr/bin/env bash
# Builds the archive of the nightly release and refuses to make one that would break an update.
# Installed copies, also those of the GTK version, unpack it and swap the programs in, so its name
# and its folders must stay as they are. Writes to the current folder.
#
# Usage: GIT_HASH=<commit> scripts/build_release.sh
#
# `cargo install-app` sets BOXXY_LOCAL_BUILD=1, as its archive only has to run on this system.
set -euo pipefail

# The glibc of Fedora 44, which builds the release. Older systems can't run the app. The agent of
# the Flatpak also runs on older ones, so it has to do with less.
declare -A MAX_GLIBC=([boxxy-terminal]="2.43" [boxxy-agent]="2.39")
# All other libraries are loaded at run time, if they are there.
ALLOWED_LIBS="libc.so.6 libm.so.6 libgcc_s.so.1 libdl.so.2 libpthread.so.0 librt.so.1 ld-linux-x86-64.so.2"
# The updater of the GTK version gives up after 120 seconds.
MAX_ARCHIVE_MB=100

fail() {
    echo "ERROR: $*" >&2
    exit 1
}

REPO_DIR="$(cd "$(dirname "$0")/.." && pwd)"
OUT_DIR="$PWD"
TARGET_DIR="${CARGO_TARGET_DIR:-$REPO_DIR/target}"
NAME="boxxy-terminal-nightly-linux-x86_64"
ARCHIVE="$OUT_DIR/$NAME.tar.gz"
DESKTOP_FILE="share/applications/dev.boxxy.BoxxyTerminal.desktop"
ICON="share/icons/hicolor/scalable/apps/dev.boxxy.BoxxyTerminal.png"

[ "$(uname -m)" = "x86_64" ] || fail "only x86_64 is supported"
[[ "${GIT_HASH:-}" =~ ^[0-9a-f]{7,40}$ ]] || fail "GIT_HASH must be the commit that is built"

# Shows up in What's New, and tells the versions apart. Every part of Boxxy uses seven digits.
export GIT_HASH="${GIT_HASH:0:7}"
# The nightly of rust-toolchain.toml is only for development.
export RUSTUP_TOOLCHAIN="stable"
export CARGO_PROFILE_RELEASE_STRIP="symbols"
export CARGO_PROFILE_RELEASE_LTO="${CARGO_PROFILE_RELEASE_LTO:-thin}"
export CARGO_PROFILE_RELEASE_CODEGEN_UNITS="${CARGO_PROFILE_RELEASE_CODEGEN_UNITS:-1}"
# Otherwise it links to the library of the system that builds it, which few others have.
export AWS_LC_SYS_USE_SYSTEM=0

cd "$REPO_DIR"
tree="$(cargo tree --locked -p boxxy-app -p boxxy-agent -e normal --prefix none)"
if grep -E '^(openssl(-sys)?|native-tls) v' <<<"$tree"; then
    fail "the system's TLS library is used"
fi
cargo build --release --locked -p boxxy-app -p boxxy-agent

for program in boxxy-terminal boxxy-agent; do
    file="$TARGET_DIR/release/$program"
    [ -x "$file" ] || fail "$file is missing"

    libs="$(readelf -d "$file" | sed -n 's/.*(NEEDED).*\[\(.*\)\]/\1/p')"
    [ -n "$libs" ] || fail "could not read the libraries of $program"
    for lib in $libs; do
        [[ " $ALLOWED_LIBS " == *" $lib "* ]] || fail "$program needs $lib, which users may not have"
    done

    if [ "${BOXXY_LOCAL_BUILD:-}" != 1 ]; then
        scripts/check_glibc.sh "$file" "${MAX_GLIBC[$program]}"
    fi
    echo "$program: $(tr '\n' ' ' <<<"$libs")"
done

STAGE="$(mktemp -d)"
trap 'rm -rf "$STAGE"' EXIT
install -Dm755 -t "$STAGE/$NAME/bin" "$TARGET_DIR/release/boxxy-terminal" "$TARGET_DIR/release/boxxy-agent"
install -Dm644 flatpak/dev.boxxy.BoxxyTerminal.desktop "$STAGE/$NAME/$DESKTOP_FILE"
install -Dm644 resources/icons/dev.boxxy.BoxxyTerminal.png "$STAGE/$NAME/$ICON"
tar --owner=0 --group=0 --numeric-owner -C "$STAGE" -cf - "$NAME" | gzip -9 >"$ARCHIVE"
rm -rf "${STAGE:?}/$NAME"

# Checks what users will get, not what went in.
tar -xzf "$ARCHIVE" -C "$STAGE"
[ "$(ls "$STAGE")" = "$NAME" ] || fail "the archive must have one folder, $NAME"
for file in "$DESKTOP_FILE" "$ICON"; do
    [ -s "$STAGE/$NAME/$file" ] || fail "the archive has no $file"
done
export HOME="$STAGE/home"
mkdir "$HOME"
version="$("$STAGE/$NAME/bin/boxxy-terminal" +version)" || fail "boxxy-terminal does not start"
grep -q "$GIT_HASH" <<<"$version" || fail "boxxy-terminal is not of $GIT_HASH: $version"
version="$("$STAGE/$NAME/bin/boxxy-agent" --version)" || fail "boxxy-agent does not start"
grep -q "$GIT_HASH" <<<"$version" || fail "boxxy-agent is not of $GIT_HASH: $version"

size=$(($(stat -c %s "$ARCHIVE") / 1000000))
[ "$size" -le "$MAX_ARCHIVE_MB" ] || fail "the archive has $size MB, more than $MAX_ARCHIVE_MB"

# Only the checksum: the GTK version reads the whole file.
sha256sum "$ARCHIVE" | cut -d ' ' -f 1 >"$ARCHIVE.sha256"
echo "OK: $ARCHIVE ($size MB)"
