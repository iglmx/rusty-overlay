#!/usr/bin/env bash
# Construye los paquetes nativos .deb y .rpm a partir del proyecto actual.
#
# Requiere:
#   cargo install cargo-deb cargo-generate-rpm --locked
#
# Nota: lo ideal es ejecutar cada paquete en su distro (Debian para .deb,
# Fedora para .rpm) para que las dependencias de glibc sean las correctas.
# El workflow de .github/workflows/packages.yml hace precisamente eso.
set -euo pipefail

cd "$(dirname "$0")/.."

for tool in cargo-deb cargo-generate-rpm; do
    if ! command -v "$tool" >/dev/null 2>&1; then
        echo "Falta $tool. Instálalo con:" >&2
        echo "  cargo install cargo-deb cargo-generate-rpm --locked" >&2
        exit 1
    fi
done

mkdir -p dist
cargo build --release
cargo deb --no-build --output dist
cargo generate-rpm --output dist

echo
echo "Paquetes generados:"
ls -lh dist/*.deb dist/*.rpm
