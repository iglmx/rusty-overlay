# Rusty Overlay

**Español** | [English](README.md)

Rusty Overlay es un overlay de voz nativo para Discord, escrito en Rust y pensado
para **KDE Plasma Wayland (KWin)**.

> El binario y los paquetes se llaman `discord-overlay-rs` por compatibilidad.

Es ultraligero y 100 % dirigido por eventos: dibuja un frame solo
cuando cambia el estado de voz, sin motores web, sin toolkits pesados y sin bucles a
FPS fijos.

Incluye **ventana de configuración** con vista previa e **icono de bandeja** para
controlarlo. **No hay que registrar ninguna aplicación de Discord**: arrancas,
pulsas «Autorizar» una vez y listo.

## Características

- **Click-through real** mediante `zwlr_layer_shell_v1` en la capa `Overlay`, con
  `wl_region` de entrada vacía y sin interactividad de teclado. No roba clics ni foco
  a juegos borderless o fullscreen.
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

- Linux con KDE Plasma en Wayland y KWin (el compositor debe soportar
  `zwlr_layer_shell_v1`; KWin lo hace).
- Rust estable reciente (probado con 1.100). No hacen falta cabeceras de Wayland:
  `wayland-sys` se compila con `dlopen` y carga `libwayland-client` en tiempo de
  ejecución.
- Discord Desktop abierto (nativo, Flatpak o Snap; el socket se autodetecta).
- Para la GUI: soporte OpenGL (lo normal en KDE) y DBus para el icono de bandeja.

## Instalar

```bash
cd discord-overlay-rs
./install.sh
```

Esto compila, instala en `~/.local/bin`, deja los lanzadores en el menú de
aplicaciones e instala los iconos. Después:

- Busca **Discord Overlay** en el menú y fíjalo en la barra de tareas/panel.
- También aparece un lanzador **Configurar Discord Overlay**.
- El icono de bandeja puede quedar en la **zona oculta** del panel; pulsa la flecha
  del sistema de bandejas y ancla el icono para tenerlo siempre visible.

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

### Paquetes nativos (.deb y .rpm)

```bash
./packaging/build-packages.sh
```

Genera `dist/*.deb` y `dist/*.rpm` con el binario, lanzadores, iconos y documentos.
Instalación:

```bash
# Debian / Ubuntu
sudo apt install ./dist/discord-overlay-rs_*_amd64.deb

# Fedora
sudo dnf install ./dist/discord-overlay-rs-*.x86_64.rpm
```

Para compatibilidad amplia, lo ideal es compilar cada paquete en su distro. El
workflow [`.github/workflows/packages.yml`](.github/workflows/packages.yml) construye
`.deb` en Debian 12 (compatible con 13) y `.rpm` en Fedora. Más detalles en
[`packaging/README.md`](packaging/README.md).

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

Se pueden asignar atajos de teclado de KDE a `--toggle` y `--reload`.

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
│   ├── wayland.rs           layer-shell, SHM, búferes y bucle de eventos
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

## Problemas frecuentes

| Síntoma | Causa / solución |
| --- | --- |
| No aparece el diálogo de autorización | Abre Discord Desktop y arranca el overlay con Discord ya iniciado. |
| El icono de bandeja no se ve | Puede estar en la zona oculta del panel; usa la flecha del sistema de bandejas y ancla el icono. |
| `--configure` no abre nada | Recompila con las features por defecto (`cargo build --release`); la GUI está en el mismo binario. |
| «Discord rechazó la autorización de StreamKit» | Acepta el diálogo dentro de Discord; si no aparece, usa tu propia Application ID. |
| No aparecen participantes | Debes estar en un canal de voz antes de arrancar o mientras corre el overlay. |
| Quiero volver a autorizar | GUI → Discord (avanzado) → **Olvidar autorización**, o borra el token cacheado. |
| `invalid_client` en modo app propia | Activa **Public Client** en OAuth2. |
