# Rusty Overlay

**Español** | [English](README.md)

Rusty Overlay es un overlay de voz nativo para Discord, escrito en Rust y pensado
para **Wayland**, sin depender del entorno de escritorio. Usa `zwlr_layer_shell_v1`
para un overlay click-through real en los compositores que lo soportan (KDE
Plasma/KWin, Sway, Hyprland, niri, River, Wayfire, labwc, Mir, COSMIC…) y recurre a
una ventana `xdg-shell` estándar en los compositores sin layer-shell (GNOME Mutter,
Weston). No usa X11.

> El binario y los paquetes se llaman `discord-overlay-rs` por compatibilidad.

Es ultraligero y 100 % dirigido por eventos: dibuja un frame solo
cuando cambia el estado de voz, sin motores web, sin toolkits pesados y sin bucles a
FPS fijos.

Incluye **ventana de configuración** con vista previa e **icono de bandeja** para
controlarlo. **No hay que registrar ninguna aplicación de Discord**: arrancas,
pulsas «Autorizar» una vez y listo.

## Características

- **Backend Wayland independiente del compositor**: detecta `zwlr_layer_shell_v1` y
  lo usa si está disponible; si no, recurre a `xdg_wm_base` (estándar `xdg-shell`).
  Puedes forzar cualquiera de los dos con `overlay.shell = "auto" | "layer-shell"
  | "window"`.
- **Click-through real** mediante `zwlr_layer_shell_v1` en la capa `Overlay`, con
  `wl_region` de entrada vacía y sin interactividad de teclado. No roba clics ni foco
  a juegos borderless o fullscreen. En compositores sin layer-shell el respaldo es
  una ventana `xdg-shell` normal (se solicita decoración cliente y no se dibuja
  ninguna; comportamiento de ventana normal, sin click-through ni anclaje).
- **Selección de monitor** con `overlay.output` (nombre de salida, p. ej. `DP-1`) en
  modo layer-shell; vacío significa la salida activa/enfocada que elija el
  compositor.
- **Renderizado bajo demanda** con [`tiny-skia`](https://crates.io/crates/tiny-skia)
  sobre buffers SHM (`wl_shm`). No hay animaciones ni repintados periódicos.
- **IPC asíncrono con Discord**: OAuth contra la app pública de StreamKit (o PKCE con
  una app propia), `SUBSCRIBE` a `VOICE_CHANNEL_SELECT`, `VOICE_STATE_*` y
  `SPEAKING_START/STOP` con el `channel_id` activo. Sin polling. Si Discord se
  reinicia, el cliente se reconecta con backoff exponencial.
- **Avatares cacheados**: cada avatar se descarga, decodifica (PNG), recorta en
  círculo y escala una sola vez; el renderizador reutiliza la textura.
- Estados `Idle`, `Speaking`, `Muted` y `Deafened`, con color de aro e insignias.
- **GUI de configuración** con acordeón (solo una sección abierta a la vez), botones
  de icono y vista previa en vivo. Se adapta al tamaño de la ventana: dos columnas
  con vista previa a la derecha en ventanas anchas y disposición apilada en estrechas.
  Disponible en **inglés y español** (detección del sistema o selector manual).
- **Icono de bandeja** con menú: mostrar/ocultar, configurar, recargar y salir.
- Soporte de HiDPI usando la escala preferida por el compositor.

## Capturas

![Overlay sobre el escritorio](screenshots/overlay.png)

![Ventana de configuración](screenshots/settings.es.png)

## Requisitos

- Linux con un compositor Wayland.
  - **Overlay click-through completo**: el compositor debe soportar
    `zwlr_layer_shell_v1` (KDE Plasma/KWin, Sway, Hyprland, niri, River, Wayfire,
    labwc, Mir, COSMIC y otros compositores con layer-shell).
  - **Modo ventana de compatibilidad**: en compositores sin layer-shell (GNOME
    Mutter, Weston…) Rusty Overlay usa `xdg-shell` estándar. En este modo es una
    ventana normal: el compositor decide su posición y foco, y el anclaje, los
    márgenes, la selección de salida y el click-through no se aplican.
- Rust estable reciente (probado con 1.101). No hacen falta cabeceras de Wayland:
  `wayland-sys` se compila con `dlopen` y carga `libwayland-client` en tiempo de
  ejecución.
- Discord Desktop abierto (nativo, Flatpak o Snap; el socket se autodetecta).
- Para la GUI: Wayland con EGL/OpenGL (Mesa) y DBus para el icono de bandeja
  opcional. No hace falta X11. El icono de bandeja necesita un host
  StatusNotifierItem (panel de KDE, waybar, etc.); en GNOME requiere una extensión
  AppIndicator/KStatusNotifierItem, y el overlay funciona sin bandeja con
  `--configure` y los comandos CLI.

## Instalar

```bash
cd discord-overlay-rs
./install.sh
```

Esto compila, instala en `~/.local/bin`, deja los lanzadores en el menú de
aplicaciones e instala los iconos. Después:

- Busca **Discord Overlay** en el menú y fíjalo en la barra de tareas/panel.
- También aparece un lanzador **Configurar Discord Overlay**.
- El icono de bandeja puede quedar en la **zona oculta** de los paneles que la
  tengan; pulsa la flecha del sistema de bandejas y ancla el icono para tenerlo
  siempre visible. En GNOME, activa una extensión AppIndicator o usa el lanzador de
  configuración / los comandos CLI.

Arranque automático al iniciar sesión:

```bash
AUTOSTART=1 ./install.sh
```

Para desinstalar: `./uninstall.sh`.

También puedes ejecutarlo sin instalar:

```bash
cargo build --release
./target/release/discord-overlay-rs
```

El proyecto genera **un único ejecutable** (`discord-overlay-rs`) que incluye overlay,
bandeja y GUI (`--configure`).

### AppImage (un solo archivo)

Descarga la última `Rusty_Overlay-*.AppImage` desde las releases de GitHub, o
constrúyela en local con:

```bash
./packaging/build-appimage.sh
```

Genera un único archivo autocontenido en `dist/`:
`Rusty_Overlay-<versión>-x86_64.AppImage`. Incluye el binario, el lanzador, los
lanzadores de escritorio, los iconos y la documentación; no necesita paquetes del
sistema. Ejecútala con:

```bash
chmod +x dist/Rusty_Overlay-*.AppImage
./dist/Rusty_Overlay-*.AppImage
```

Si no tienes FUSE 2 instalado (`libfuse2` en Debian/Ubuntu, `fuse-libs` en
Fedora), ejecútala con:

```bash
APPIMAGE_EXTRACT_AND_RUN=1 ./dist/Rusty_Overlay-*.AppImage
```

Para añadirla al menú de aplicaciones usa AppImageLauncher o la integración de
AppImage de tu escritorio. El workflow
[`.github/workflows/appimage.yml`](.github/workflows/appimage.yml) construye la
AppImage en Ubuntu 22.04 (glibc 2.35) y la adjunta a las releases de GitHub al subir
un tag `v*`. Más detalles en [`packaging/README.md`](packaging/README.md).

## Primera ejecución

1. Ten Discord Desktop abierto.
2. Arranca el overlay.
3. Discord abrirá un diálogo de autorización (aparece como **Discord StreamKit**).
4. Pulsa **Autorizar**.
5. El token se guarda en `$XDG_CACHE_HOME/discord-overlay-rs/token.json` con permisos
   `0600`; no se vuelve a pedir salvo que caduque o lo borres.

El overlay se oculta cuando no estás en un canal de voz y aparece cuando hay
participantes. Para cerrarlo, usa «Salir» en la bandeja, `--quit` o `SIGTERM`.

## Ventana de configuración

- Desde la bandeja: **Configurar…**
- Desde el menú: **Configurar Discord Overlay**
- Desde terminal: `discord-overlay-rs --configure`

La ventana tiene vista previa en vivo y permite cambiar:

- Modo de superficie Wayland (automático, forzar layer-shell o forzar ventana
  xdg-shell) y nombre de la salida/monitor para layer-shell.
- Anclaje (8 posiciones), dirección vertical/horizontal, márgenes.
- Tamaño de avatar, separación, padding, radio de esquinas y grosor del aro.
- Nombres: visibilidad, color, tamaño, separación y truncado.
- Filtro «solo quien habla», opacidad de inactivos, incluir tu avatar, insignias.
- Colores del panel, borde y de cada estado.
- Opciones avanzadas de Discord (Application ID, socket, caché del token, olvidar
  autorización).

Al guardar se escribe la configuración y el overlay en ejecución se recarga solo, sin
reiniciarlo. La configuración se guarda por defecto en:

```
~/.config/discord-overlay-rs/config.toml
```

También puedes editar ese archivo a mano y usar **Recargar configuración** en la
bandeja, o `discord-overlay-rs --reload`.

## Comandos

```
discord-overlay-rs                     inicia el overlay
discord-overlay-rs --configure         abre la GUI
discord-overlay-rs --toggle            muestra/oculta el overlay en ejecución
discord-overlay-rs --show / --hide     muestra u oculta
discord-overlay-rs --reload            recarga config.toml
discord-overlay-rs --quit              cierra la instancia en ejecución
discord-overlay-rs --config RUTA       usa otra configuración
```

Se pueden asignar atajos de teclado del compositor (KDE Plasma, GNOME, Sway, Hyprland…) a `--toggle` y `--reload`.

## Cómo funciona sin registro

En lugar de pedirte que crees una aplicación de Discord, se usa la **Application ID
pública de StreamKit** (`207646673902501888`), que Discord ya tiene autorizada para
los scopes `rpc` y `rpc.voice.read`. El código de autorización que devuelve Discord
se intercambia por un token en el servicio de Discord (`streamkit.discord.com`). Es
el mismo enfoque que usan Discover y otros overlays de Linux: el token se queda en
tu equipo.

### Modo avanzado: tu propia aplicación

Si prefieres no depender de la app de StreamKit:

1. Crea una aplicación en <https://discord.com/developers/applications>.
2. OAuth2 → Redirects → añade `http://localhost`.
3. OAuth2 → activa **Public Client**.
4. App Testers → añádete a ti mismo.
5. En la GUI, pestaña **Discord (avanzado)**, pon tu Application ID.

En ese caso se usa OAuth2 + PKCE contra `discord.com` (sin client secret).

## Arquitectura

```
src/
├── main.rs                  overlay + bandeja + comandos CLI
├── config.rs                TOML, validación, colores y guardado atómico
├── control.rs               socket local (reload/toggle/quit) y lanzar la GUI
├── tray.rs                  icono StatusNotifierItem con menú
├── avatar.rs                descarga/decodificación/escalado + caché de texturas
├── discord.rs               tipos de dominio y URL de avatares
├── discord/
│   ├── ipc.rs               framing del RPC local y descubrimiento del socket
│   ├── auth.rs              StreamKit / PKCE, refresh y caché del token
│   └── client.rs            handshake, autenticación, suscripciones y reconexión
├── overlay/
│   ├── wayland.rs           backend Wayland (layer-shell / xdg-shell), SHM, búferes y bucle de eventos
│   └── renderer.rs          layout y dibujo con tiny-skia + fontdue
├── settings.rs              GUI (eframe/egui), se inicializa solo con --configure
└── tray.rs                  icono StatusNotifierItem con menú
```

Hay **un único ejecutable**. La GUI se inicializa únicamente con
`discord-overlay-rs --configure`; en modo overlay egui/OpenGL no se arrancan. El
intercambio de configuración se hace por un socket Unix en
`$XDG_RUNTIME_DIR/discord-overlay-rs`.

Flujo de renderizado:

1. Tokio conecta al IPC, autentica y se suscribe a los eventos de voz.
2. Cada cambio se resume en un `Snapshot` completo del canal y se emite solo si
   cambió.
3. El `Snapshot` llega por un canal de `calloop` al hilo principal (Wayland).
4. Se recalcula el layout, se piden avatares que falten y se redibuja **solo si
   hace falta**. Si el tamaño lógico cambió, se pide un nuevo `configure`.
5. Cada cambio de estado produce exactamente un commit de Wayland. No hay timers
   de render ni `tokio::time::interval` en la ruta de dibujo.

El backoff de reconexión usa `tokio::time::sleep`, solo mientras no hay conexión.

## Verificación

```bash
cargo test
cargo clippy --all-targets
cargo fmt --check
```

Las pruebas cubren framing del IPC, PKCE S256, caché del token con permisos `0600`,
parseo de eventos de voz, prioridad de estados, layout, máscara circular de avatares,
composición de píxeles, serialización/guardado de la configuración e icono de
bandeja.

## Limitaciones conocidas

- Solo Wayland: no se soportan sesiones X11.
- El click-through real, el anclaje y la selección de monitor dependen de
  `zwlr_layer_shell_v1`. En compositores sin él (GNOME Mutter, Weston) el respaldo
  es una ventana `xdg-shell` normal que el compositor coloca y enfoca; Wayland puro
  no tiene un protocolo estándar de overlays que lo evite.
- El icono de bandeja necesita un watcher StatusNotifierItem; en GNOME requiere una
  extensión AppIndicator/KStatusNotifierItem.
- Depende del RPC local de Discord Desktop (la versión web no está soportada).
- Discord puede cambiar sus eventos o el flujo de StreamKit; el cliente lo registra
  y sigue reconectando.
- Los avatares animados se piden como PNG estático (no se decodifica GIF).
- Sin animaciones por diseño: los cambios son instantáneos.

## Problemas frecuentes

| Síntoma | Causa / solución |
| --- | --- |
| No aparece el diálogo de autorización | Abre Discord Desktop y arranca el overlay con Discord ya iniciado. |
| El icono de bandeja no se ve | Puede estar en la zona oculta del panel; usa la flecha del sistema de bandejas y ancla el icono. En GNOME, instala una extensión AppIndicator/KStatusNotifierItem o usa `--configure` / los comandos CLI. |
| El overlay aparece como ventana normal sin click-through | El compositor no tiene `zwlr_layer_shell_v1` (p. ej. GNOME, Weston), así que `auto` usó el respaldo `xdg-shell`. Usa un compositor con layer-shell para un overlay real o pon `overlay.shell = "window"` explícitamente. |
| Aparece en el monitor equivocado | Define `overlay.output = "DP-1"` (nombre que reporta tu compositor, por ejemplo con `wayland-info`). |
| `--configure` no abre nada | Recompila con las features por defecto (`cargo build --release`); la GUI está en el mismo binario. |
| «Discord rechazó la autorización de StreamKit» | Acepta el diálogo dentro de Discord; si no aparece, usa tu propia Application ID. |
| No aparecen participantes | Debes estar en un canal de voz antes de arrancar o mientras corre el overlay. |
| Quiero volver a autorizar | GUI → Discord (avanzado) → **Olvidar autorización**, o borra el token cacheado. |
| `invalid_client` en modo app propia | Activa **Public Client** en OAuth2. |
