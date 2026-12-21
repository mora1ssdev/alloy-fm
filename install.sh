#!/usr/bin/env bash
# Builds and installs Alloy.
#
# Usage:
#   ./install.sh                          # user install in ~/.local
#   PREFIX=/usr/local sudo ./install.sh    # system-wide install
set -euo pipefail

PREFIX=${PREFIX:-$HOME/.local}
BINDIR=${BINDIR:-$PREFIX/bin}
APPDIR=${APPDIR:-$PREFIX/share/applications}
ICONDIR=${ICONDIR:-$PREFIX/share/icons/hicolor/scalable/apps}

cd "$(dirname "$0")"

cargo build --release

install -Dm755 target/release/alloy-fm "$BINDIR/alloy-fm"
install -Dm644 assets/org.alloyfm.Alloy.desktop \
    "$APPDIR/org.alloyfm.Alloy.desktop"
install -Dm644 assets/org.alloyfm.Alloy.svg \
    "$ICONDIR/org.alloyfm.Alloy.svg"

if command -v update-desktop-database >/dev/null 2>&1; then
    update-desktop-database -q "$APPDIR" 2>/dev/null || true
fi
if command -v gtk-update-icon-cache >/dev/null 2>&1; then
    gtk-update-icon-cache -q "$PREFIX/share/icons/hicolor" 2>/dev/null || true
fi

cat <<EOF
Alloy installed in $PREFIX.

Make it the default file manager:
  xdg-mime default org.alloyfm.Alloy.desktop inode/directory

Hyprland keybind example:
  bind = \$mainMod, E, exec, alloy-fm
EOF
