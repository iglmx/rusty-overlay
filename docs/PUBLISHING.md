# Publicar en GitHub y Flathub

Esta guía es para publicar **este proyecto** como repositorio público y, más adelante,
como app Flatpak en Flathub. Incluye los puntos que suelen bloquear una submission.

> Importante: Flathub tiene una política sobre contenido generado por IA. El código
> y la documentación de este proyecto se han desarrollado con asistencia de IA. Debes
> revisarlo, entenderlo y **declararlo** en la submission. El manifiesto de Flatpak
> que envíes **no debe ser generado por IA**: escríbelo/revisalo tú mismo siguiendo la
> documentación oficial. No uses un agente para abrir el PR, escribir el título,
> descripción, comentarios de revisión ni respuestas.

## 1. GitHub

### 1.1. Antes de crear el repo

- Elige un nombre de proyecto. Para Flathub, evita un nombre que parezca oficial de
  Discord: `Discord Overlay` puede interpretarse como uso de marca. Algo como
  `Rusty Overlay` o `Rusty Voice Overlay` es más seguro; en la descripción puedes
  decir «overlay de voz para Discord».
- Decide la licencia (ahora mismo: MIT) y revisa `LICENSE`.
- Revisa que no haya datos personales en capturas, configs o logs.
- El repo ya tiene:
  - `README.md`
  - `LICENSE`
  - `config.example.toml`
  - `screenshots/overlay.png` y `screenshots/settings.png`
  - `.github/workflows/appimage.yml` (AppImage y release al etiquetar)

### 1.2. Crear el repositorio y subirlo

```bash
cd /ruta/a/rusty-overlay

# Una sola vez: identidad de Git
git config --global user.name "Tu Nombre"
git config --global user.email "tu@email"

# Inicializar y primer commit
git init -b main
git add .
git commit -m "Initial commit: Rusty Overlay"

# Crear el repo en GitHub (web) y luego:
git remote add origin git@github.com:TU_USUARIO/rusty-overlay.git
git push -u origin main
```

También puedes usar GitHub CLI si lo instalas:

```bash
gh auth login
gh repo create rusty-overlay --public --source=. --remote=origin --push
```

### 1.3. Release y AppImage

El workflow `.github/workflows/appimage.yml` se ejecuta al subir un tag `v*`:

```bash
git tag v0.2.0
git push origin v0.2.0
```

Construye una única AppImage x86_64 (`Rusty_Overlay-<versión>-x86_64.AppImage`) en
Ubuntu 22.04 (compatible con Debian 12+, Ubuntu 22.04+ y Fedora recientes), la
comprueba y la adjunta a una release de GitHub.

Comprueba la pestaña **Actions** y los **Releases** del repo.

## 2. Flathub: requisitos que afectan a este proyecto

Antes de preparar el PR, lee la documentación oficial:

- Requisitos: <https://docs.flathub.org/docs/for-app-authors/requirements>
- Submission: <https://docs.flathub.org/docs/for-app-authors/submission>
- Metainfo: <https://docs.flathub.org/docs/for-app-authors/metainfo-guidelines>

### 2.1. Bloqueos o riesgos importantes

1. **Localización.** Flathub exige una localización completa al inglés de la
   interfaz, el archivo `.desktop`, el metainfo y la documentación visible. La app ya
   tiene inglés y español (inglés como base, detección del locale y selector en la
   GUI), el README principal está en inglés y los `.desktop` incluyen cadenas `[es]`.
   Mantén las traducciones completas al añadir textos nuevos.

2. **Política de IA.** Debes declarar el uso de IA en el código/documentación. El
   manifiesto de Flatpak que envíes no puede ser generado por IA. No abras el PR ni
   escribas la descripción/respuestas con un agente. Revisa y reescribe el manifiesto
   manualmente.

3. **Historial de desarrollo.** Flathub puede rechazar proyectos muy nuevos o sin
   historial de mantenimiento. Publica en GitHub, crea releases/tags, consigue uso
   real y mantén commits antes de enviar.

4. **Aplicación ligada al entorno.** Este overlay requiere un compositor Wayland
   (idealmente con `zwlr_layer_shell_v1` para el modo overlay click-through; en GNOME
   o Weston usa una ventana `xdg-shell` de respaldo) y Discord Desktop. Flathub
   estudia estos casos individualmente (hay apps similares, como Discover Overlay).
   Explica claramente la dependencia y el valor diferencial.

5. **Posible duplicado.** Ya existen Discover Overlay y Overlayed. En el PR explica
   qué aporta este proyecto: Rust nativo, un solo binario, bajo consumo, capa
   `Overlay` click-through y configuración integrada.

6. **Marca.** No uses el logo oficial de Discord ni un nombre que sugiera afiliación.
   Usa un icono propio (ya incluido) y una descripción «para Discord».

### 2.2. ID de aplicación

Elige un ID reverse-DNS controlado por ti:

```
io.github.TU_USUARIO.rusty_overlay
```

- Debe estar en minúsculas.
- No uses guiones; usa `_` si hace falta.
- El `.desktop`, el icono, el metainfo y el `app-id` del manifiesto deben coincidir.
- El proyecto ya permite fijar el `app_id` de la ventana con la variable
  `DISCORD_OVERLAY_APP_ID`; el manifiesto debe pasarla para que la GUI y la bandeja
  usen el icono correcto dentro del sandbox.

### 2.3. Archivos necesarios en la submission

- Manifiesto Flatpak en la raíz del PR, nombrado `<app-id>.yml`.
- `flathub.json` con `only-arches` si solo soportas `x86_64`.
- `cargo-sources.json` generado desde `Cargo.lock` (sin red durante el build).
- Metainfo AppStream en inglés, con capturas.
- Desktop file e iconos con el nombre del app ID.
- Capturas accesibles por HTTPS. Ya hay dos en `screenshots/`; puedes usarlas o
  reemplazarlas por capturas reales.

### 2.4. Permisos que necesitará el manifiesto

El overlay usa el socket IPC local de Discord, la bandeja StatusNotifierItem
(StatusNotifierWatcher) y red para el token de StreamKit y los avatares. Los permisos
mínimos a valorar son:

```yaml
- --share=network
- --socket=wayland
- --socket=fallback-x11  # solo si el runtime de Electron/eframe lo necesita; la app es Wayland
- --share=ipc
- --device=dri
- --filesystem=xdg-run/discord-ipc-0
- --filesystem=xdg-run/app/com.discordapp.Discord:create
- --talk-name=org.kde.StatusNotifierWatcher
- --own-name=org.kde.StatusNotifierItem-2-1
- --env=DISCORD_OVERLAY_APP_ID=<app-id>
```

Notas:

- `org.kde.StatusNotifierItem-2-1` puede ser necesario para la bandeja en KDE; si tu
  versión de ksni funciona sin él, quita ese permiso. El nombre del servicio es el
  estándar de StatusNotifierItem, no una dependencia de KDE.
- `--filesystem=...Discord` es para Discord instalado como Flatpak. Para Discord
  nativo basta `xdg-run/discord-ipc-0`.
- Si Flathub considera demasiado amplios los permisos de ficheros, una alternativa
  es añadir transporte WebSocket RPC (`127.0.0.1:6463`) y usar solo `--share=network`,
  como hace Discover. Es trabajo adicional.
- Explica cada permiso en el PR.

### 2.5. Preparar el build Flatpak

Instala las herramientas:

```bash
flatpak remote-add --if-not-exists --user flathub \
  https://dl.flathub.org/repo/flathub.flatpakrepo
flatpak install -y --user flathub org.flatpak.Builder
```

Genera las dependencias de Cargo sin red:

```bash
python3 -m venv .flatpak-venv
. .flatpak-venv/bin/activate
pip install aiohttp

git clone https://github.com/flathub/flatpak-builder-tools.git /tmp/flatpak-builder-tools
python3 /tmp/flatpak-builder-tools/cargo/flatpak-cargo-generator.py \
  Cargo.lock -o cargo-sources.json
```

El manifiesto debe compilar en el SDK de Freedesktop con la extensión de Rust:

```yaml
runtime: org.freedesktop.Platform
runtime-version: '25.08'   # usa la versión estable actual en Flathub
sdk: org.freedesktop.Sdk
sdk-extensions:
  - org.freedesktop.Sdk.Extension.rust-stable
```

En el módulo:

```yaml
buildsystem: simple
build-options:
  append-path: /usr/lib/sdk/rust-stable/bin
  env:
    CARGO_HOME: /run/build/rusty-overlay/cargo
build-commands:
  - cargo build --release --offline
  - install -Dm755 target/release/discord-overlay-rs /app/bin/discord-overlay-rs
  # instala .desktop, metainfo e iconos con el nombre del app ID
```

El manifiesto final lo debes escribir/revisar tú; no copies uno generado por IA.

### 2.6. Probar y validar

```bash
flatpak run --command=flathub-build org.flatpak.Builder --install <manifest>

flatpak run <app-id>
flatpak run <app-id> --configure

flatpak run --command=flatpak-builder-lint org.flatpak.Builder manifest <manifest>
flatpak run --command=flatpak-builder-lint org.flatpak.Builder repo repo

appstreamcli validate --explain <app-id>.metainfo.xml
desktop-file-validate <app-id>.desktop
```

Corrige los errores del linter antes de enviar.

### 2.7. Enviar el PR a Flathub

1. Haz fork de <https://github.com/flathub/flathub> sin marcar «Copy the master
   branch only».
2. Clona la rama `new-pr`:

   ```bash
   git clone --branch=new-pr git@github.com:TU_USUARIO/flathub.git
   cd flathub
   git checkout -b rusty-overlay new-pr
   ```

3. Añade los archivos requeridos (manifiesto, `cargo-sources.json`, `flathub.json`).
4. Haz commit y push.
5. Abre el PR **contra `new-pr`**, no contra `master`.
   Título: `Add io.github.TU_USUARIO.rusty_overlay`.
6. En la descripción:
   - Qué hace la app y por qué no es un duplicado.
   - Dependencias del host (Discord Desktop) y entorno (compositor Wayland; indicar
     que el overlay click-through requiere `zwlr_layer_shell_v1`).
   - Justificación de cada permiso.
   - Declaración de uso de IA.
   - Capturas y enlace al repo.
7. Cuando la revisión lo pida, comenta `bot, build` para lanzar el build de prueba.
8. Atiende los comentarios; no cierres el PR para corregir cosas.

Si se aprueba, Flathub crea un repo bajo `flathub/<app-id>` y te invita. Acepta la
invitación en menos de una semana y mantén el manifiesto actualizado.

## 3. Orden recomendado

1. Revisa nombre/marca, licencia y README.
2. Publica en GitHub y crea el primer release `v0.1.0`.
3. Revisa que cualquier texto nuevo tenga traducción al inglés y actualiza los
   metadatos AppStream/desktop bilingües.
4. Prepara el manifiesto Flatpak manualmente y pruébalo con `org.flatpak.Builder`.
5. Genera `cargo-sources.json`.
6. Pasa los linters.
7. Envía el PR a `new-pr` con la declaración de IA y la justificación de permisos.
