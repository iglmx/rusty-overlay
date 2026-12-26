#!/usr/bin/env bash
# Instala discord-overlay-rs y su configuración de escritorio en ~/.local.
#
#   ./install.sh              instala overlay, GUI, iconos y lanzadores
#   AUTOSTART=1 ./install.sh  además lo arranca al iniciar sesión
#
# Variables opcionales:
#   PREFIX   prefijo de instalación (por defecto "$HOME/.local")
set -euo pipefail

cd "$(dirname "$0")"

PREFIX="${PREFIX:-$HOME/.local}"
BINDIR="$PREFIX/bin"
APPDIR="$PREFIX/share/applications"
ICONBASE="$PREFIX/share/icons/hicolor"
AUTOSTART_DIR="${XDG_CONFIG_HOME:-$HOME/.config}/autostart"

if ! command -v cargo >/dev/null 2>&1; then
    echo "No se encontró cargo. Instala Rust (https://rustup.rs) y vuelve a intentarlo." >&2
    exit 1
fi

echo "Compilando (release)..."
cargo build --release

install -Dm755 target/release/discord-overlay-rs "$BINDIR/discord-overlay-rs"

install -Dm644 assets/icon.svg "$ICONBASE/scalable/apps/discord-overlay-rs.svg"
install -Dm644 assets/icon-256.png "$ICONBASE/256x256/apps/discord-overlay-rs.png"
install -Dm644 assets/icon-64.png "$ICONBASE/64x64/apps/discord-overlay-rs.png"

install_entry() {
    local source="$1"
    local destination="$2"
    install -d "$(dirname "$destination")"
    sed -e "s|^Exec=discord-overlay-rs|Exec=$BINDIR/discord-overlay-rs|" \
        "$source" > "$destination"
    chmod 644 "$destination"
}

install_entry assets/discord-overlay-rs.desktop "$APPDIR/discord-overlay-rs.desktop"
install_entry assets/discord-overlay-settings.desktop "$APPDIR/discord-overlay-settings.desktop"

if [[ "${AUTOSTART:-0}" == "1" ]]; then
    install_entry assets/discord-overlay-rs.desktop "$AUTOSTART_DIR/discord-overlay-rs.desktop"
    echo "Arranque automático activado en $AUTOSTART_DIR/discord-overlay-rs.desktop"
fi

# Refrescar menús/cachés si las herramientas del escritorio están disponibles.
command -v update-desktop-database >/dev/null 2>&1 && update-desktop-database "$APPDIR" >/dev/null 2>&1 || true
command -v gtk-update-icon-cache >/dev/null 2>&1 && gtk-update-icon-cache -f -t "$ICONBASE" >/dev/null 2>&1 || true
command -v kbuildsycoca6 >/dev/null 2>&1 && kbuildsycoca6 --noincremental >/dev/null 2>&1 || true

echo
echo "Instalado en $PREFIX"
echo "  - Busca «Rusty Overlay» en el menú de aplicaciones y fíjalo en la barra."
echo "  - El icono de bandeja puede quedar en la zona oculta del panel;"
echo "    muestra el resto con la flecha del sistema de bandejas y ancla el icono."
echo "  - La configuración se guarda en ${XDG_CONFIG_HOME:-$HOME/.config}/discord-overlay-rs/config.toml"
echo "  - Para autorizar la primera vez, abre Discord y arranca el overlay."
