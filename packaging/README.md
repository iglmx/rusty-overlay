# Empaquetado AppImage

El proyecto produce **un único ejecutable** y una **única AppImage** portátil:

```bash
cargo build --release
# target/release/discord-overlay-rs
```

Ese binario contiene el overlay, la bandeja y la GUI (`--configure`). La AppImage
solo añade el lanzador (`AppRun`), el `.desktop`, los iconos y la documentación.

## Construir la AppImage

```bash
./packaging/build-appimage.sh
```

El script:

1. Compila el binario en modo release (`cargo build --release --locked`).
2. Prepara un `AppDir` en `build-dir/AppDir` con el binario, `packaging/AppRun`,
   lanzadores, iconos y documentación.
3. Descarga `appimagetool` si no está en `PATH` ni en la variable `APPIMAGETOOL`.
4. Genera `dist/Rusty_Overlay-<versión>-<arch>.AppImage`.

Requiere `cargo` y `curl` o `wget`. No hace falta FUSE para construirla: el script
ejecuta `appimagetool` con `APPIMAGE_EXTRACT_AND_RUN=1`.

Para usar un `appimagetool` ya descargado:

```bash
APPIMAGETOOL=/ruta/a/appimagetool ./packaging/build-appimage.sh
```

## Ejecutar la AppImage

```bash
chmod +x dist/Rusty_Overlay-*.AppImage
./dist/Rusty_Overlay-*.AppImage
```

La AppImage usa el runtime de Wayland, los drivers gráficos y las fuentes del
sistema; no incluye bibliotecas de X11 ni de escritorio. En sistemas sin FUSE 2
instalado (`libfuse2` en Debian/Ubuntu, `fuse-libs` en Fedora) se puede ejecutar
sin montarla:

```bash
APPIMAGE_EXTRACT_AND_RUN=1 ./dist/Rusty_Overlay-*.AppImage
```

La configuración y el token se siguen guardando en las rutas XDG normales del
usuario (`~/.config/discord-overlay-rs/config.toml` y
`~/.cache/discord-overlay-rs/token.json`), por lo que son compartidos entre la
AppImage y cualquier ejecución desde el código fuente.

Al abrir la ventana de configuración desde la bandeja, la AppImage se relanza a sí
misma usando la variable `APPIMAGE` que exporta el runtime.

Para integrarla en el menú de aplicaciones del escritorio puedes usar
AppImageLauncher o la herramienta de integración de tu distribución.

## Compatibilidad de glibc

El binario usa `dlopen` para Wayland/EGL/GL, pero sigue enlazado contra la glibc
del sistema donde se compila. Por eso el workflow
[`.github/workflows/appimage.yml`](../.github/workflows/appimage.yml) compila en
Ubuntu 22.04 (glibc 2.35): la AppImage resultante funciona en Debian 12+,
Ubuntu 22.04+ y Fedora recientes. Si la compilas en una distro más nueva, el
mínimo de glibc sube.

El workflow se ejecuta al subir un tag `v*`, comprueba que la AppImage arranca
(`--version`) y la adjunta a la release de GitHub.
