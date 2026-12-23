#!/usr/bin/env sh
# Installs the latest nightly of Boxxy Terminal to ~/.local/boxxy-terminal, where it updates
# itself from then on:
#   curl -sSf https://raw.githubusercontent.com/boxxy-dev/boxxy/main/scripts/install.sh | sh
set -eu

RELEASE_URL="${BOXXY_RELEASE_URL:-https://github.com/boxxy-dev/boxxy/releases/download/nightly}"
INSTALL_DIR="$HOME/.local/boxxy-terminal"
BIN_DIR="$HOME/.local/bin"
DESKTOP_DIR="$HOME/.local/share/applications"

fail() {
    echo "$*" >&2
    exit 1
}

download() {
    if command -v curl >/dev/null 2>&1; then
        curl -fL "$1" -o "$2"
    elif command -v wget >/dev/null 2>&1; then
        wget -O "$2" "$1"
    else
        fail "Could not find 'curl' or 'wget' in your path."
    fi
}

main() {
    [ "$(uname -s)" = "Linux" ] || fail "Boxxy Terminal currently only supports Linux."
    [ "$(uname -m)" = "x86_64" ] || fail "There is no build of Boxxy Terminal for $(uname -m) yet."

    name="boxxy-terminal-nightly-linux-x86_64"
    temp="$(mktemp -d "${TMPDIR:-/tmp}/boxxy-XXXXXX")"
    trap 'rm -rf "$temp"' EXIT

    echo "Downloading the latest nightly..."
    download "$RELEASE_URL/$name.tar.gz" "$temp/boxxy.tar.gz" || fail "The download failed."
    download "$RELEASE_URL/$name.tar.gz.sha256" "$temp/sha256" || fail "The download failed."
    echo "$(cut -d ' ' -f 1 "$temp/sha256")  $temp/boxxy.tar.gz" | sha256sum -c - >/dev/null 2>&1 ||
        fail "The download is damaged. Please try again."

    echo "Extracting..."
    tar -xzf "$temp/boxxy.tar.gz" -C "$temp"
    new="$temp/$name"
    # Nothing is replaced by a version that does not run here.
    "$new/bin/boxxy-terminal" +version >/dev/null && "$new/bin/boxxy-agent" --version >/dev/null ||
        fail "Boxxy Terminal does not run on this system. Nothing was changed."

    mkdir -p "$INSTALL_DIR/bin" "$BIN_DIR" "$DESKTOP_DIR"
    for program in boxxy-agent boxxy-terminal; do
        # Renaming also works while the old one runs.
        cp "$new/bin/$program" "$INSTALL_DIR/bin/$program.new"
        mv -f "$INSTALL_DIR/bin/$program.new" "$INSTALL_DIR/bin/$program"
        rm -f "$INSTALL_DIR/bin/$program.old"
        ln -sf "$INSTALL_DIR/bin/$program" "$BIN_DIR/$program"
    done
    cp -r "$new/share" "$INSTALL_DIR/"

    echo "Installing desktop entry..."
    icon="$INSTALL_DIR/share/icons/hicolor/scalable/apps/dev.boxxy.BoxxyTerminal.png"
    sed -e "s|^Exec=boxxy-terminal|Exec=$INSTALL_DIR/bin/boxxy-terminal|" \
        -e "s|^Icon=.*|Icon=$icon|" \
        "$INSTALL_DIR/share/applications/dev.boxxy.BoxxyTerminal.desktop" \
        >"$DESKTOP_DIR/dev.boxxy.BoxxyTerminal.desktop"

    echo ""
    echo "Boxxy Terminal has been installed successfully!"
    echo "You can run it with: boxxy-terminal"
    echo "If Boxxy is open, close all of its windows first to get the new version."

    case ":$PATH:" in
        *":$BIN_DIR:"*) ;;
        *)
            echo ""
            echo "NOTE: $BIN_DIR is not in your PATH."
            echo "Please add it to your shell config (~/.bashrc, ~/.zshrc, or config.fish):"
            echo "export PATH=\"\$HOME/.local/bin:\$PATH\""
            ;;
    esac
}

main "$@"
