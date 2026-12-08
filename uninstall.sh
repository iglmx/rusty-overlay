#!/usr/bin/env bash
# Desinstala los archivos creados por install.sh.
set -euo pipefail

PREFIX="${PREFIX:-$HOME/.local}"
CONFIG_DIR="${XDG_CONFIG_HOME:-$HOME/.config}"
AUTOSTART_DIR="$CONFIG_DIR/autostart"

rm -f "$PREFIX/bin/discord-overlay-rs" \
      "$PREFIX/share/applications/discord-overlay-rs.desktop" \
      "$PREFIX/share/applications/discord-overlay-settings.desktop" \
      "$PREFIX/share/icons/hicolor/scalable/apps/discord-overlay-rs.svg" \
      "$PREFIX/share/icons/hicolor/256x256/apps/discord-overlay-rs.png" \
      "$PREFIX/share/icons/hicolor/64x64/apps/discord-overlay-rs.png" \
      "$AUTOSTART_DIR/discord-overlay-rs.desktop"

echo "Archivos desinstalados. Tu configuración y token en"
echo "  $CONFIG_DIR/discord-overlay-rs"
echo "  ${XDG_CACHE_HOME:-$HOME/.cache}/discord-overlay-rs"
echo "se han conservado; bórralos a mano si quieres eliminarlos."
