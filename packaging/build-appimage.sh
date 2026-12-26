#!/usr/bin/env bash
# Construye una única AppImage autocontenida en dist/.
#
#   ./packaging/build-appimage.sh
#
# Requiere cargo y curl o wget. Descarga appimagetool si no está en PATH ni en
# la variable APPIMAGETOOL. No necesita FUSE para construir la AppImage
# (APPIMAGE_EXTRACT_AND_RUN=1).
set -euo pipefail

cd "$(dirname "$0")/.."

if ! command -v cargo >/dev/null 2>&1; then
    echo "No se encontró cargo. Instala Rust (https://rustup.rs) y vuelve a intentarlo." >&2
    exit 1
fi
if ! command -v file >/dev/null 2>&1; then
    echo "No se encontró el comando 'file' (paquete 'file'), necesario para appimagetool." >&2
    exit 1
fi

HOST_ARCH="$(uname -m)"
case "$HOST_ARCH" in
    x86_64|aarch64|i686)
        ARCH="$HOST_ARCH"
        ;;
    armv7l|armhf)
        ARCH="armhf"
        ;;
    *)
        echo "Arquitectura no soportada para AppImage: $HOST_ARCH" >&2
        exit 1
        ;;
esac

VERSION="$(sed -n 's/^version = "\([^"]*\)"/\1/p' Cargo.toml | head -n 1)"
if [[ -z "$VERSION" ]]; then
    echo "No se pudo leer la versión de Cargo.toml" >&2
    exit 1
fi

echo "Compilando (release) para $ARCH..."
cargo build --release --locked

TARGET_DIR="${CARGO_TARGET_DIR:-target}"
BIN="$TARGET_DIR/release/discord-overlay-rs"
if [[ ! -x "$BIN" ]]; then
    echo "No se encontró el binario compilado en $BIN" >&2
    exit 1
fi

APPDIR="build-dir/AppDir"
rm -rf "$APPDIR"
mkdir -p \
    "$APPDIR/usr/bin" \
    "$APPDIR/usr/share/applications" \
    "$APPDIR/usr/share/icons/hicolor/scalable/apps" \
    "$APPDIR/usr/share/icons/hicolor/256x256/apps" \
    "$APPDIR/usr/share/icons/hicolor/64x64/apps" \
    "$APPDIR/usr/share/doc/discord-overlay-rs"

install -Dm755 "$BIN" "$APPDIR/usr/bin/discord-overlay-rs"
install -Dm755 packaging/AppRun "$APPDIR/AppRun"

# Archivos que necesita AppImage para la integración con el escritorio.
install -Dm644 assets/discord-overlay-rs.desktop "$APPDIR/discord-overlay-rs.desktop"
install -Dm644 assets/icon-256.png "$APPDIR/discord-overlay-rs.png"
install -Dm644 assets/icon-256.png "$APPDIR/.DirIcon"

install -Dm644 assets/discord-overlay-rs.desktop \
    "$APPDIR/usr/share/applications/discord-overlay-rs.desktop"
install -Dm644 assets/discord-overlay-settings.desktop \
    "$APPDIR/usr/share/applications/discord-overlay-settings.desktop"
install -Dm644 assets/icon.svg \
    "$APPDIR/usr/share/icons/hicolor/scalable/apps/discord-overlay-rs.svg"
install -Dm644 assets/icon-256.png \
    "$APPDIR/usr/share/icons/hicolor/256x256/apps/discord-overlay-rs.png"
install -Dm644 assets/icon-64.png \
    "$APPDIR/usr/share/icons/hicolor/64x64/apps/discord-overlay-rs.png"

# Documentación y configuración de ejemplo (no son necesarias para ejecutar).
install -Dm644 config.example.toml \
    "$APPDIR/usr/share/doc/discord-overlay-rs/config.example.toml"
install -Dm644 README.md "$APPDIR/usr/share/doc/discord-overlay-rs/README.md"
install -Dm644 README.es.md "$APPDIR/usr/share/doc/discord-overlay-rs/README.es.md"
install -Dm644 LICENSE "$APPDIR/usr/share/doc/discord-overlay-rs/LICENSE"

find_appimagetool() {
    if [[ -n "${APPIMAGETOOL:-}" ]]; then
        echo "$APPIMAGETOOL"
        return
    fi
    if command -v appimagetool >/dev/null 2>&1; then
        command -v appimagetool
        return
    fi

    local cached="build-dir/tools/appimagetool-$ARCH.AppImage"
    if [[ ! -x "$cached" ]]; then
        mkdir -p build-dir/tools
        local url="https://github.com/AppImage/appimagetool/releases/download/continuous/appimagetool-$ARCH.AppImage"
        echo "Descargando appimagetool ($ARCH)..." >&2
        if command -v curl >/dev/null 2>&1; then
            curl -fL --retry 3 -o "$cached" "$url"
        elif command -v wget >/dev/null 2>&1; then
            wget -O "$cached" "$url"
        else
            echo "Falta curl o wget para descargar appimagetool." >&2
            exit 1
        fi
        chmod +x "$cached"
    fi
    echo "$cached"
}

TOOL="$(find_appimagetool)"
mkdir -p dist
OUTPUT="dist/Rusty_Overlay-${VERSION}-${ARCH}.AppImage"
rm -f "$OUTPUT"

echo "Generando $OUTPUT..."
ARCH="$ARCH" APPIMAGE_EXTRACT_AND_RUN=1 "$TOOL" "$APPDIR" "$OUTPUT"
chmod +x "$OUTPUT"

echo
echo "AppImage generada: $OUTPUT"
