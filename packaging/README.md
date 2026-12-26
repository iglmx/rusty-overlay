# Empaquetado nativo

El proyecto produce **un único ejecutable**:

```bash
cargo build --release
# target/release/discord-overlay-rs
```

Ese binario contiene el overlay, la bandeja y la GUI (`--configure`).

## Debian / Ubuntu

Genera el `.deb` en un sistema Debian (preferiblemente la misma versión que el
destino, para que `libc6` sea correcta):

```bash
cargo install cargo-deb --locked
cargo build --release
cargo deb --no-build --output dist
sudo apt install ./dist/discord-overlay-rs_*_amd64.deb
```

Dependencias declaradas: `libwayland-client0`, `libwayland-egl1`, `libegl1`,
`libgl1`, `libglvnd0`, `libxkbcommon0`, `fonts-dejavu-core`, `libgcc-s1` y
`libc6` (detectada automáticamente). No se declaran bibliotecas de X11: la
aplicación es solo Wayland.

## Fedora

Genera el `.rpm` en un sistema Fedora:

```bash
cargo install cargo-generate-rpm --locked
cargo build --release
cargo generate-rpm --output dist
sudo dnf install ./dist/discord-overlay-rs-*.x86_64.rpm
```

Dependencias declaradas: `libwayland-client`, `libwayland-egl`, `libglvnd-egl`,
`libxkbcommon`, `xkeyboard-config` y `dejavu-sans-fonts`. Las dependencias de
glibc se detectan automáticamente.

## Por qué compilar en cada distro

El binario usa `dlopen` para Wayland/EGL/GL, pero sigue enlazado contra la
glibc del sistema donde se compila. Un binario compilado en Debian 13 pide
`GLIBC_2.39`; funcionará en Fedora 40+ y Debian 13+, pero no en Debian 12.
Por eso el workflow `.github/workflows/packages.yml` compila en contenedores de
cada distro y sube los artefactos:

- `debian:bookworm` → `.deb` compatible con Debian 12 y 13
- `fedora:latest` → `.rpm` para Fedora actual

## Script local

Si solo quieres generar ambos paquetes en tu máquina:

```bash
./packaging/build-packages.sh
```

Los archivos quedan en `dist/`.
