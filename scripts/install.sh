#!/usr/bin/env sh
# Builds Nexus in release mode and installs it for the current user:
#   ~/.local/bin/{nexus,nexus-validate,nexus-init}
#   ~/.local/share/applications/nexus.desktop
#   ~/.local/share/icons/hicolor/512x512/apps/nexus.png
#
#   scripts/install.sh              build and install
#   scripts/install.sh --uninstall  remove what was installed
set -eu

cd "$(dirname "$0")/.."
BIN_DIR="${XDG_BIN_HOME:-$HOME/.local/bin}"
DATA_DIR="${XDG_DATA_HOME:-$HOME/.local/share}"
APP_DIR="$DATA_DIR/applications"
ICON_DIR="$DATA_DIR/icons/hicolor/512x512/apps"
BINARIES="nexus nexus-validate nexus-init"

refresh_caches() {
    command -v update-desktop-database >/dev/null 2>&1 && update-desktop-database "$APP_DIR" >/dev/null 2>&1 || true
    command -v gtk-update-icon-cache >/dev/null 2>&1 && gtk-update-icon-cache -q -t "$DATA_DIR/icons/hicolor" >/dev/null 2>&1 || true
}

if [ "${1:-}" = "--uninstall" ]; then
    for b in $BINARIES; do rm -f "$BIN_DIR/$b"; done
    rm -f "$APP_DIR/nexus.desktop" "$ICON_DIR/nexus.png"
    refresh_caches
    echo "Nexus removed. Your projects and their .nexus/ folders are untouched."
    exit 0
fi

cargo build --release --locked
mkdir -p "$BIN_DIR" "$APP_DIR" "$ICON_DIR"
for b in $BINARIES; do install -m 755 "target/release/$b" "$BIN_DIR/$b"; done
install -m 644 assets/icon.png "$ICON_DIR/nexus.png"
# Point Exec at the installed binary so the launcher works without ~/.local/bin on PATH.
sed "s|^Exec=nexus|Exec=$BIN_DIR/nexus|" packaging/nexus.desktop > "$APP_DIR/nexus.desktop"
chmod 644 "$APP_DIR/nexus.desktop"
refresh_caches

echo "Installed Nexus to $BIN_DIR (launcher: $APP_DIR/nexus.desktop)."
case ":$PATH:" in
    *":$BIN_DIR:"*) ;;
    *) echo "Note: $BIN_DIR is not on your PATH; add it to run nexus from a terminal." ;;
esac
