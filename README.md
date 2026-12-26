# Rusty Overlay

**English** | [Español](README.es.md)

A native Discord voice overlay written in Rust for **Wayland**, independent of the
desktop environment. It uses `zwlr_layer_shell_v1` for a real click-through overlay on
compositors that support it (KDE Plasma/KWin, Sway, Hyprland, niri, River, Wayfire,
labwc, Mir, COSMIC…), and falls back to a standard `xdg-shell` window on compositors
without layer-shell (GNOME Mutter, Weston). No X11 is used.
It is event-driven and extremely light: it only draws a frame when the voice state
changes. No web engines, no heavy toolkits, no fixed-FPS loop.

It includes a **settings window** with a live preview and a **system tray icon**.
**No Discord application registration is required**: start it, click “Authorize”
once and you are done.

> The binary and packages are named `discord-overlay-rs` for compatibility.

## Features

- **Compositor-agnostic Wayland backend**: detects `zwlr_layer_shell_v1` and uses it
  when available; otherwise it falls back to `xdg_wm_base` (standard `xdg-shell`).
  You can force either mode with `overlay.shell = "auto" | "layer-shell" | "window"`.
- **Real click-through** using `zwlr_layer_shell_v1` on the `Overlay` layer, with an
  empty input `wl_region` and no keyboard interactivity. It never steals clicks or
  focus from borderless/fullscreen games. On compositors without layer-shell the
  fallback is a normal `xdg-shell` window (client-side decoration requested and no
  frame drawn; normal window behavior, no click-through or anchoring).
- **Monitor selection** with `overlay.output` (output name, e.g. `DP-1`) in
  layer-shell mode; empty means the compositor's active/focused output.
- **Render on demand** with [`tiny-skia`](https://crates.io/crates/tiny-skia) over
  SHM buffers (`wl_shm`). No animations, no periodic repaints.
- **Async Discord IPC**: OAuth through the public StreamKit app (or PKCE with your
  own app), `SUBSCRIBE` to `VOICE_CHANNEL_SELECT`, `VOICE_STATE_*` and
  `SPEAKING_START/STOP` for the active `channel_id`. No polling. Automatic
  reconnection with exponential backoff when Discord restarts.
- **Cached avatars**: each avatar is downloaded, decoded (PNG), circle-cropped and
  scaled once; the renderer reuses the texture.
- `Idle`, `Speaking`, `Muted` and `Deafened` states with colored rings and badges.
- **Settings GUI** with an accordion (only one section open at a time), icon buttons
  and a live preview. It adapts to the window size and is available in English and
  Spanish.
- **Tray icon** with a menu: show/hide, configure, reload and quit.
- HiDPI support using the compositor’s preferred scale.

## Screenshots

![Overlay on the desktop](screenshots/overlay.png)

![Settings window](screenshots/settings.png)

## Requirements

- Linux with a Wayland compositor.
  - **Full click-through overlay**: the compositor must support
    `zwlr_layer_shell_v1` (KDE Plasma/KWin, Sway, Hyprland, niri, River, Wayfire,
    labwc, Mir, COSMIC and other layer-shell compositors).
  - **Windowed compatibility mode**: on compositors without layer-shell (GNOME
    Mutter, Weston…) Rusty Overlay uses standard `xdg-shell`. In this mode it is a
    regular window: the compositor decides its position and focus, and anchor,
    margins, output selection and click-through do not apply.
- A recent stable Rust toolchain (tested with 1.101). Wayland headers are not
  required: `wayland-sys` is built with `dlopen` and loads `libwayland-client` at
  runtime.
- Discord Desktop running (native, Flatpak or Snap; the socket is autodetected).
- For the GUI: Wayland with EGL/OpenGL (Mesa) and DBus for the optional tray icon.
  X11 is not required. The tray icon needs a StatusNotifierItem host (KDE panel,
  waybar, etc.); on GNOME it requires an AppIndicator/KStatusNotifierItem extension,
  and the overlay works without a tray through `--configure` and the CLI.

## Install

```bash
cd rusty-overlay
./install.sh
```

This compiles the project, installs it into `~/.local/bin`, adds the application
menu entries and installs the icons. Then:

- Search for **Rusty Overlay** in the application menu and pin it to the taskbar.
- A **Configure Rusty Overlay** launcher is also installed.
- The tray icon may be placed in the **hidden area** of panels that have one. Use
  the tray overflow arrow and pin it to keep it visible. On GNOME, enable an
  AppIndicator extension or use the Configure launcher / CLI commands.

Enable autostart at login:

```bash
AUTOSTART=1 ./install.sh
```

Uninstall with `./uninstall.sh`.

You can also run it without installing:

```bash
cargo build --release
./target/release/discord-overlay-rs
```

The project builds a **single executable** (`discord-overlay-rs`) containing the
overlay, the tray icon and the GUI (`--configure`).

### AppImage (single file)

Download the latest `Rusty_Overlay-*.AppImage` from GitHub Releases, or build it
locally with:

```bash
./packaging/build-appimage.sh
```

This creates a single self-contained file in `dist/`:
`Rusty_Overlay-<version>-x86_64.AppImage`. It bundles the binary, launcher,
desktop entries, icons and documentation; no system packages are needed. Run it
with:

```bash
chmod +x dist/Rusty_Overlay-*.AppImage
./dist/Rusty_Overlay-*.AppImage
```

If FUSE 2 is not installed (`libfuse2` on Debian/Ubuntu, `fuse-libs` on Fedora),
run it with:

```bash
APPIMAGE_EXTRACT_AND_RUN=1 ./dist/Rusty_Overlay-*.AppImage
```

To add it to the application menu, use AppImageLauncher or your desktop’s AppImage
integration. The workflow
[`.github/workflows/appimage.yml`](.github/workflows/appimage.yml) builds the
AppImage on Ubuntu 22.04 (glibc 2.35) and attaches it to GitHub releases for tags
`v*`. See [`packaging/README.md`](packaging/README.md).

## First run

1. Keep Discord Desktop running.
2. Start the overlay.
3. Discord opens an authorization dialog (shown as **Discord StreamKit**).
4. Click **Authorize**.
5. The token is stored in `$XDG_CACHE_HOME/discord-overlay-rs/token.json` with
   `0600` permissions. It is not requested again unless it expires or is deleted.

The overlay hides when you are not in a voice channel and appears when there are
participants. To close it, use **Quit** in the tray, `--quit` or `SIGTERM`.

## Settings window

- From the tray: **Configure…**
- From the application menu: **Configure Rusty Overlay**
- From a terminal: `discord-overlay-rs --configure`

The window has a live preview and lets you change:

- Wayland shell mode (auto, forced layer-shell or forced xdg-shell window) and the
  target output/monitor name for layer-shell.
- Anchor (8 positions), vertical/horizontal direction, margins.
- Avatar size, spacing, padding, corner radius and ring width.
- Names: visibility, color, size, gap and truncation.
- “Only speaking” filter, inactive opacity, include your own avatar, badges.
- Panel/border colors and state colors.
- Interface language (system, English or Spanish).
- Advanced Discord options (Application ID, socket, token cache, forget authorization).

When saving, the configuration is written and the running overlay reloads without a
restart. The default configuration path is:

```
~/.config/discord-overlay-rs/config.toml
```

You can also edit the file by hand and use **Reload configuration** in the tray or
`discord-overlay-rs --reload`.

## Commands

```
discord-overlay-rs                     start the overlay
discord-overlay-rs --configure         open the settings GUI
discord-overlay-rs --toggle            show/hide the running overlay
discord-overlay-rs --show / --hide     show or hide
discord-overlay-rs --reload            reload config.toml
discord-overlay-rs --quit              quit the running instance
discord-overlay-rs --config PATH       use another configuration file
```

You can bind compositor shortcuts (KDE Plasma, GNOME, Sway, Hyprland, …) to `--toggle` and `--reload`.

## How it works without registration

Instead of asking you to create a Discord application, Rusty Overlay uses the
**public StreamKit Application ID** (`207646673902501888`), which Discord has already
authorized for the `rpc` and `rpc.voice.read` scopes. The authorization code is
exchanged for a token at Discord’s StreamKit service (`streamkit.discord.com`). This
is the same approach used by Discover and other Linux overlays; the token stays on
your machine.

### Advanced: your own application

If you prefer not to rely on StreamKit:

1. Create an application at <https://discord.com/developers/applications>.
2. OAuth2 → Redirects → add `http://localhost`.
3. OAuth2 → enable **Public Client**.
4. App Testers → add yourself.
5. In the GUI, open **Discord (advanced)** and set your Application ID.

This uses OAuth2 + PKCE against `discord.com` (no client secret).

## Architecture

```
src/
├── main.rs                  overlay + tray + CLI
├── config.rs                TOML, validation, colors, atomic saving
├── control.rs               local control socket and settings launcher
├── i18n.rs                  English/Spanish localization
├── tray.rs                  StatusNotifierItem tray icon
├── avatar.rs                avatar download/decode/scale + texture cache
├── discord.rs               domain types and avatar URLs
├── discord/
│   ├── ipc.rs               Discord local RPC framing and socket discovery
│   ├── auth.rs              StreamKit / PKCE, refresh and token cache
│   └── client.rs            handshake, auth, subscriptions and reconnection
├── overlay/
│   ├── wayland.rs           Wayland backend (layer-shell / xdg-shell), SHM, buffers and event loop
│   └── renderer.rs          layout and drawing with tiny-skia + fontdue
└── settings.rs              GUI (eframe/egui), initialized only with --configure
```

There is a **single executable**. The GUI is only initialized with
`discord-overlay-rs --configure`; in overlay mode egui/OpenGL are not started. Config
reloads use a Unix socket in `$XDG_RUNTIME_DIR/discord-overlay-rs`.

Render flow:

1. Tokio connects to the IPC, authenticates and subscribes to voice events.
2. Every change is summarized into a full channel `Snapshot`, emitted only if it
   changed.
3. The `Snapshot` reaches the main thread (Wayland) through a `calloop` channel.
4. The layout is recalculated, missing avatars are requested and the surface is
   redrawn **only if needed**. If the logical size changed, a new configure is
   requested.
5. Every state change produces exactly one Wayland commit. There are no render timers
   or `tokio::time::interval` calls in the drawing path.

Reconnection backoff uses `tokio::time::sleep`, only while disconnected.

## Verification

```bash
cargo test
cargo clippy --all-targets
cargo fmt --check
```

Tests cover IPC framing, PKCE S256, token cache permissions, voice event parsing,
state priority, layout, avatar circle masking, pixel composition, configuration
serialization/saving and the tray icon.

## Publishing

See [`docs/PUBLISHING.md`](docs/PUBLISHING.md) for GitHub releases and the Flathub
submission process, including its requirements and limitations.

## Known limitations

- Depends on Discord Desktop’s local RPC (the browser version is not supported).
- Discord may change its events or the StreamKit flow; the client logs it and keeps
  reconnecting.
- Animated avatars are requested as static PNGs (GIF is not decoded).
- No animations by design: changes are instant.
- Wayland only: X11 sessions are not supported.
- True click-through, anchoring and monitor selection rely on
  `zwlr_layer_shell_v1`. On compositors without it (GNOME Mutter, Weston) the
  fallback is a normal `xdg-shell` window that the compositor positions and focuses;
  pure Wayland has no standard overlay protocol to avoid that.
- The tray icon needs a StatusNotifierItem watcher; on GNOME it requires an
  AppIndicator/KStatusNotifierItem extension.

## Troubleshooting

| Symptom | Cause / solution |
| --- | --- |
| No authorization dialog | Open Discord Desktop and start the overlay while Discord is running. |
| Tray icon is missing | It may be in the panel’s hidden area; use the tray overflow arrow and pin it. On GNOME, install an AppIndicator/KStatusNotifierItem extension or use `--configure` / CLI commands. |
| Overlay is a normal window without click-through | The compositor has no `zwlr_layer_shell_v1` (e.g. GNOME, Weston), so `auto` fell back to `xdg-shell`. Use a layer-shell compositor for a true overlay, or set `overlay.shell = "window"` explicitly. |
| Wrong monitor | Set `overlay.output = "DP-1"` (use the name reported by your compositor, e.g. with `wayland-info`). |
| `--configure` opens nothing | Rebuild with default features (`cargo build --release`); the GUI is in the same binary. |
| “Discord rejected the StreamKit authorization” | Accept the dialog in Discord; if it does not appear, use your own Application ID. |
| No participants | You must be in a voice channel before starting or while the overlay runs. |
| Want to authorize again | GUI → Discord (advanced) → **Forget authorization**, or delete the cached token. |
| `invalid_client` with your own app | Enable **Public Client** in OAuth2. |
