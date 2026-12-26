//! Superficie Wayland del overlay, independiente del compositor.
//!
//! - Si el compositor expone `zwlr_layer_shell_v1` (KWin, wlroots, Hyprland, niri,
//!   Mir, COSMIC…), se usa una capa `Overlay` click-through: sin interactividad de
//!   teclado y con una `wl_region` de entrada vacía, el compositor nunca entrega
//!   clics ni foco a la superficie.
//! - Si no (GNOME Mutter, Weston…), se usa una ventana `xdg-shell` estándar como
//!   modo de compatibilidad. Sin layer-shell no existe en Wayland una forma genérica
//!   de fijar posición, capa o click-through, así que la ventana se comporta como
//!   una ventana normal xdg-shell (se solicita decoración cliente y no se dibuja ninguna).
//!
//! En ambos casos el dibujado usa SHM (`wl_shm`) y solo se repinta cuando cambia el
//! estado de voz, la escala o la configuración.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;

use anyhow::{bail, Context, Result};
use calloop::channel::{Channel, Event as ChannelEvent};
use calloop::signals::{Signal, Signals};
use calloop::{EventLoop, LoopSignal};
use calloop_wayland_source::WaylandSource;
use smithay_client_toolkit::compositor::{CompositorHandler, CompositorState};
use smithay_client_toolkit::output::{OutputHandler, OutputState};
use smithay_client_toolkit::shell::wlr_layer::{
    Anchor, KeyboardInteractivity, Layer, LayerShell, LayerShellHandler, LayerSurface,
    LayerSurfaceConfigure,
};
use smithay_client_toolkit::shell::xdg::window::{
    Window, WindowConfigure, WindowDecorations, WindowHandler,
};
use smithay_client_toolkit::shell::xdg::XdgShell;
use smithay_client_toolkit::shell::WaylandSurface;
use smithay_client_toolkit::shm::{slot::SlotPool, Shm, ShmHandler};
use smithay_client_toolkit::{
    delegate_compositor, delegate_layer, delegate_output, delegate_shm, delegate_xdg_shell,
    delegate_xdg_window,
};
use tokio::sync::mpsc::UnboundedSender;
use wayland_client::globals::{registry_queue_init, GlobalListContents};
use wayland_client::protocol::{wl_output, wl_region, wl_registry, wl_shm, wl_surface};
use wayland_client::{delegate_noop, Connection, Dispatch, Proxy, QueueHandle};

use super::renderer::{Layout, Renderer};
use crate::avatar::{AvatarImage, AvatarKey, AvatarRequest};
use crate::config::{Config, ShellMode};
use crate::discord::{AppEvent, ControlCommand, Participant, Snapshot};
use crate::i18n;

delegate_compositor!(OverlayApp);
delegate_shm!(OverlayApp);
delegate_layer!(OverlayApp);
delegate_output!(OverlayApp);
delegate_xdg_shell!(OverlayApp);
delegate_xdg_window!(OverlayApp);
delegate_noop!(OverlayApp: ignore wl_region::WlRegion);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BackendKind {
    Layer,
    Window,
}

/// Rol Wayland de la superficie principal del overlay.
enum SurfaceRole {
    Layer(LayerSurface),
    Window(Window),
}

impl SurfaceRole {
    fn wl_surface(&self) -> &wl_surface::WlSurface {
        match self {
            Self::Layer(layer) => layer.wl_surface(),
            Self::Window(window) => window.wl_surface(),
        }
    }
}

pub fn run(
    config: Config,
    config_path: PathBuf,
    events: Channel<AppEvent>,
    avatar_tx: UnboundedSender<AvatarRequest>,
) -> Result<()> {
    let connection = Connection::connect_to_env()
        .context("no se pudo conectar a Wayland (comprueba WAYLAND_DISPLAY y XDG_RUNTIME_DIR)")?;
    let (globals, mut event_queue) = registry_queue_init::<OverlayApp>(&connection)
        .context("no se pudo inicializar el registro de Wayland")?;
    let qh = event_queue.handle();

    let compositor =
        CompositorState::bind(&globals, &qh).context("el compositor no expone wl_compositor")?;
    let shm = Shm::bind(&globals, &qh).context("el compositor no expone wl_shm")?;
    let output_state = OutputState::new(&globals, &qh);
    let pool = SlotPool::new(4 * 1024 * 1024, &shm)
        .map_err(|error| anyhow::anyhow!("no se pudo crear el pool SHM: {error}"))?;
    let renderer = Renderer::new(config.overlay.font_path.as_deref())?;
    let layout = renderer.layout(&[], &config.overlay, 1);

    let layer_shell = match LayerShell::bind(&globals, &qh) {
        Ok(shell) => Some(shell),
        Err(error) => {
            log::debug!("zwlr_layer_shell_v1 no disponible en este compositor: {error}");
            None
        }
    };
    let xdg_shell = match XdgShell::bind(&globals, &qh) {
        Ok(shell) => Some(shell),
        Err(error) => {
            log::debug!("xdg_wm_base no disponible en este compositor: {error}");
            None
        }
    };

    if layer_shell.is_none() && xdg_shell.is_none() {
        bail!("el compositor Wayland no expone ni zwlr_layer_shell_v1 ni xdg_wm_base");
    }

    let mut app = OverlayApp {
        config,
        config_path,
        renderer,
        compositor: Some(compositor),
        layer_shell,
        xdg_shell,
        surface: None,
        backend: BackendKind::Layer,
        shm,
        output_state,
        pool,
        avatar_tx,
        snapshot: Snapshot::default(),
        visible: Vec::new(),
        avatars: HashMap::new(),
        requested: HashSet::new(),
        failed: HashSet::new(),
        layout,
        scale: 1,
        requested_size: (0, 0),
        configured_size: None,
        window_configured: false,
        size_requests: 0,
        mapped: false,
        content_visible: false,
        user_hidden: false,
        loop_signal: None,
    };

    // Primera ronda: recibir nombres/descripciones de las salidas para poder resolver
    // `overlay.output` antes de crear la superficie.
    event_queue
        .roundtrip(&mut app)
        .context("error obteniendo las salidas de Wayland")?;

    app.initialize_surface(&qh)?;

    // Segunda ronda: esperar el configure inicial de layer-shell o xdg-shell.
    event_queue
        .roundtrip(&mut app)
        .context("error esperando el configure inicial de la superficie")?;

    if !app.shm.formats().contains(&wl_shm::Format::Argb8888) {
        bail!("el compositor no soporta buffers SHM ARGB8888");
    }

    let mut event_loop: EventLoop<OverlayApp> =
        EventLoop::try_new().context("no se pudo crear el event loop")?;
    app.loop_signal = Some(event_loop.get_signal());
    let handle = event_loop.handle();

    WaylandSource::new(connection, event_queue)
        .insert(handle.clone())
        .map_err(|error| anyhow::anyhow!("no se pudo integrar Wayland en calloop: {error:?}"))?;

    handle
        .insert_source(events, |event, _, app: &mut OverlayApp| match event {
            ChannelEvent::Msg(event) => app.handle_event(event),
            ChannelEvent::Closed => log::debug!("canal de eventos de Discord cerrado"),
        })
        .map_err(|error| anyhow::anyhow!("no se pudo registrar el canal de eventos: {error:?}"))?;

    let signals = Signals::new(&[Signal::SIGINT, Signal::SIGTERM])
        .context("no se pudo registrar el manejador de señales")?;
    let loop_signal = event_loop.get_signal();
    handle
        .insert_source(signals, move |_, _, _: &mut OverlayApp| {
            log::info!("cerrando overlay");
            loop_signal.stop();
        })
        .map_err(|error| anyhow::anyhow!("no se pudo registrar las señales: {error:?}"))?;

    let anchor = app.config.overlay.anchor;
    log::info!(
        "overlay listo (backend {}, ancla {:?}); configuración: {}",
        match app.backend {
            BackendKind::Layer => "layer-shell click-through",
            BackendKind::Window => "ventana xdg-shell",
        },
        anchor,
        app.config_path.display()
    );
    event_loop
        .run(None, &mut app, |_| {})
        .context("el event loop terminó con error")?;
    Ok(())
}

struct OverlayApp {
    config: Config,
    config_path: PathBuf,
    renderer: Renderer,
    compositor: Option<CompositorState>,
    layer_shell: Option<LayerShell>,
    xdg_shell: Option<XdgShell>,
    surface: Option<SurfaceRole>,
    backend: BackendKind,
    shm: Shm,
    output_state: OutputState,
    pool: SlotPool,
    avatar_tx: UnboundedSender<AvatarRequest>,
    snapshot: Snapshot,
    visible: Vec<Participant>,
    avatars: HashMap<AvatarKey, Arc<AvatarImage>>,
    requested: HashSet<AvatarKey>,
    failed: HashSet<AvatarKey>,
    layout: Layout,
    scale: u32,
    requested_size: (u32, u32),
    configured_size: Option<(u32, u32)>,
    window_configured: bool,
    size_requests: u8,
    mapped: bool,
    content_visible: bool,
    user_hidden: bool,
    loop_signal: Option<LoopSignal>,
}

impl OverlayApp {
    fn initialize_surface(&mut self, qh: &QueueHandle<Self>) -> Result<()> {
        let requested = self.config.overlay.shell;
        let has_layer = self.layer_shell.is_some();
        let has_xdg = self.xdg_shell.is_some();

        let backend = match requested {
            ShellMode::Auto => {
                if has_layer {
                    BackendKind::Layer
                } else if has_xdg {
                    BackendKind::Window
                } else {
                    bail!("el compositor no soporta ninguna shell Wayland compatible");
                }
            }
            ShellMode::LayerShell => {
                if has_layer {
                    BackendKind::Layer
                } else {
                    bail!(
                        "overlay.shell = \"layer-shell\" pero el compositor no expone \
                         zwlr_layer_shell_v1 (usa shell = \"auto\" o \"window\")"
                    );
                }
            }
            ShellMode::Window => {
                if has_xdg {
                    BackendKind::Window
                } else {
                    bail!("overlay.shell = \"window\" pero el compositor no expone xdg_wm_base");
                }
            }
        };

        let compositor = self
            .compositor
            .as_ref()
            .context("estado del compositor no inicializado")?
            .clone();
        let wl_surface = compositor.create_surface(qh);

        match backend {
            BackendKind::Layer => {
                let output = self.resolve_output();
                let layer_shell = self
                    .layer_shell
                    .as_ref()
                    .context("zwlr_layer_shell_v1 no disponible")?;

                // Región de entrada vacía => click-through total. Se aplica antes
                // del primer commit.
                let input_region = compositor.wl_compositor().create_region(qh, ());
                wl_surface.set_input_region(Some(&input_region));
                input_region.destroy();

                let layer = layer_shell.create_layer_surface(
                    qh,
                    wl_surface,
                    Layer::Overlay,
                    Some("discord-overlay"),
                    output.as_ref(),
                );
                let (anchor_bits, margins) = self
                    .config
                    .overlay
                    .anchor
                    .resolve(self.config.overlay.margin_x, self.config.overlay.margin_y);
                layer.set_anchor(Anchor::from_bits_truncate(anchor_bits));
                layer.set_margin(margins[0], margins[1], margins[2], margins[3]);
                layer.set_exclusive_zone(-1);
                layer.set_keyboard_interactivity(KeyboardInteractivity::None);
                layer.set_size(1, 1);
                layer.commit();
                self.surface = Some(SurfaceRole::Layer(layer));
                log::info!("backend Wayland: layer-shell (capa Overlay, click-through)");
            }
            BackendKind::Window => {
                let xdg_shell = self
                    .xdg_shell
                    .as_ref()
                    .context("xdg_wm_base no disponible")?;
                let window =
                    xdg_shell.create_window(wl_surface, WindowDecorations::RequestClient, qh);
                window.set_title("Rusty Overlay");
                window.set_app_id("discord-overlay-rs");
                window.wl_surface().commit();
                self.surface = Some(SurfaceRole::Window(window));

                if !self.config.overlay.output.trim().is_empty() {
                    log::warn!(
                        "overlay.output se ignora en modo ventana xdg-shell: \
                         el compositor decide la posición"
                    );
                }
                if requested == ShellMode::Window {
                    log::info!("backend Wayland: ventana xdg-shell (forzado por configuración)");
                } else {
                    log::warn!(
                        "el compositor no expone zwlr_layer_shell_v1; usando modo ventana \
                         xdg-shell (sin click-through, sin anclaje ni márgenes)"
                    );
                }
            }
        }

        self.backend = backend;
        Ok(())
    }

    /// Resuelve `overlay.output` a una salida `wl_output`. Vacío = elección del
    /// compositor (devuelve `None`).
    fn resolve_output(&self) -> Option<wl_output::WlOutput> {
        let wanted = self.config.overlay.output.trim();
        if wanted.is_empty() {
            return None;
        }
        let outputs: Vec<wl_output::WlOutput> = self.output_state.outputs().collect();
        let candidates: Vec<(Option<String>, Option<String>)> = outputs
            .iter()
            .map(|output| {
                self.output_state
                    .info(output)
                    .map(|info| (info.name, info.description))
                    .unwrap_or((None, None))
            })
            .collect();

        if let Some(index) = select_output(&candidates, wanted) {
            log::info!(
                "overlay.output = {wanted:?}: usando la salida {:?}",
                candidates[index].0.as_deref().unwrap_or("?")
            );
            return Some(outputs[index].clone());
        }

        let available: Vec<String> = candidates
            .iter()
            .filter_map(|(name, _)| name.clone())
            .collect();
        log::warn!(
            "no se encontró la salida {wanted:?} para overlay.output (disponibles: {}); \
             se usará la salida que elija el compositor",
            if available.is_empty() {
                "ninguna".to_owned()
            } else {
                available.join(", ")
            }
        );
        None
    }

    fn wl_surface(&self) -> &wl_surface::WlSurface {
        self.surface
            .as_ref()
            .expect("la superficie Wayland se inicializa antes del bucle de eventos")
            .wl_surface()
    }

    fn avatar_px(&self) -> u32 {
        self.config.overlay.avatar_size * self.scale
    }

    fn handle_event(&mut self, event: AppEvent) {
        match event {
            AppEvent::Voice(snapshot) => self.set_snapshot(snapshot),
            AppEvent::AvatarReady { key, image } => {
                if key.px != self.avatar_px() {
                    return;
                }
                self.requested.remove(&key);
                self.failed.remove(&key);
                self.avatars.insert(key, image);
                self.sync_surface();
            }
            AppEvent::AvatarFailed { key, reason } => {
                self.requested.remove(&key);
                self.failed.insert(key);
                log::debug!("avatar no disponible, se usa el inicial: {reason}");
            }
            AppEvent::Control(command) => self.handle_control(command),
        }
    }

    fn handle_control(&mut self, command: ControlCommand) {
        match command {
            ControlCommand::Reload => self.reload_config(),
            ControlCommand::ToggleVisibility => {
                self.user_hidden = !self.user_hidden;
                log::info!(
                    "overlay {} por el usuario",
                    if self.user_hidden {
                        "ocultado"
                    } else {
                        "mostrado"
                    }
                );
                self.sync_surface();
            }
            ControlCommand::Show => {
                self.user_hidden = false;
                self.sync_surface();
            }
            ControlCommand::Hide => {
                self.user_hidden = true;
                self.hide();
            }
            ControlCommand::Quit => {
                if let Some(signal) = &self.loop_signal {
                    signal.stop();
                }
            }
        }
    }

    fn reload_config(&mut self) {
        match Config::load(&self.config_path) {
            Ok(config) => {
                log::info!(
                    "configuración recargada desde {}",
                    self.config_path.display()
                );
                self.apply_config(config);
            }
            Err(error) => {
                log::error!(
                    "no se pudo recargar {}: {error:#}",
                    self.config_path.display()
                );
            }
        }
    }

    fn apply_config(&mut self, config: Config) {
        let renderer = match Renderer::new(config.overlay.font_path.as_deref()) {
            Ok(renderer) => renderer,
            Err(error) => {
                log::error!("configuración no aplicada, fuente inválida: {error:#}");
                return;
            }
        };

        let restart_needed = config.overlay.shell != self.config.overlay.shell
            || config.overlay.output.trim() != self.config.overlay.output.trim();
        let (anchor_bits, margins) = config
            .overlay
            .anchor
            .resolve(config.overlay.margin_x, config.overlay.margin_y);
        if let Some(SurfaceRole::Layer(layer)) = &self.surface {
            layer.set_anchor(Anchor::from_bits_truncate(anchor_bits));
            layer.set_margin(margins[0], margins[1], margins[2], margins[3]);
            layer.commit();
        }

        self.config = config;
        self.renderer = renderer;
        i18n::init(&self.config.ui.language);
        if restart_needed {
            log::warn!(
                "overlay.shell u overlay.output han cambiado; reinicia el overlay para aplicarlo"
            );
        }
        self.rebuild_layout();
        self.sync_surface();
    }

    fn set_snapshot(&mut self, snapshot: Snapshot) {
        if self.snapshot == snapshot {
            return;
        }
        self.snapshot = snapshot;
        self.rebuild_layout();
        self.sync_surface();
    }

    fn set_scale(&mut self, scale: u32) {
        let scale = scale.max(1);
        if scale == self.scale {
            return;
        }
        self.scale = scale;
        self.rebuild_layout();
        self.sync_surface();
    }

    fn rebuild_layout(&mut self) {
        self.visible = self.compute_visible();
        let layout = self
            .renderer
            .layout(&self.visible, &self.config.overlay, self.scale);
        self.layout = layout;
        self.size_requests = 0;
        self.gc_avatars();
        self.request_avatars();
    }

    fn compute_visible(&self) -> Vec<Participant> {
        let self_id = self.snapshot.self_id.as_deref();
        self.snapshot
            .participants
            .iter()
            .filter(|participant| {
                self.config.overlay.include_self || self_id != Some(participant.user_id.as_str())
            })
            .filter(|participant| !self.config.overlay.only_speaking || participant.speaking)
            .take(self.config.overlay.max_participants)
            .cloned()
            .collect()
    }

    fn gc_avatars(&mut self) {
        let px = self.avatar_px();
        let wanted: HashSet<AvatarKey> = self
            .snapshot
            .participants
            .iter()
            .filter_map(|participant| {
                participant
                    .avatar_url
                    .as_deref()
                    .map(|url| AvatarKey::new(&participant.user_id, Some(url), px))
            })
            .collect();
        self.avatars.retain(|key, _| wanted.contains(key));
        self.requested.retain(|key| wanted.contains(key));
        self.failed.retain(|key| wanted.contains(key));
    }

    fn request_avatars(&mut self) {
        let px = self.avatar_px();
        let requests: Vec<AvatarRequest> = self
            .visible
            .iter()
            .filter_map(|participant| {
                let url = participant.avatar_url.as_ref()?;
                let key = AvatarKey::new(&participant.user_id, Some(url), px);
                if self.avatars.contains_key(&key)
                    || self.requested.contains(&key)
                    || self.failed.contains(&key)
                {
                    return None;
                }
                Some(AvatarRequest {
                    key,
                    url: url.clone(),
                    px,
                })
            })
            .collect();

        for request in requests {
            let key = request.key.clone();
            if self.avatar_tx.send(request).is_ok() {
                self.requested.insert(key);
            } else {
                log::debug!("el worker de avatares no está disponible");
            }
        }
    }

    /// Ajusta el tamaño de la superficie o repinta si ya tiene el tamaño correcto.
    fn sync_surface(&mut self) {
        if self.user_hidden || !self.layout.is_visible() {
            self.hide();
            return;
        }

        match self.backend {
            BackendKind::Layer => {
                if self.configured_size != Some(self.layout.surface) {
                    self.request_size(self.layout.surface);
                    return;
                }
                self.redraw();
            }
            BackendKind::Window => {
                if !self.window_configured {
                    // Tras desmapear, xdg-shell exige repetir el commit inicial
                    // (sin búfer) y esperar el siguiente configure antes de poder
                    // volver a adjuntar un búfer.
                    self.wl_surface().commit();
                    return;
                }
                self.apply_window_size(self.layout.surface);
                self.redraw();
            }
        }
    }

    fn request_size(&mut self, size: (u32, u32)) {
        if self.requested_size == size {
            return;
        }
        let Some(SurfaceRole::Layer(layer)) = &self.surface else {
            return;
        };
        layer.set_size(size.0, size.1);
        layer.commit();
        self.requested_size = size;
        self.configured_size = None;
    }

    /// En xdg-shell el cliente fija el tamaño del búfer; las restricciones
    /// min/max mantienen la ventana ajustada al panel.
    fn apply_window_size(&mut self, size: (u32, u32)) {
        if self.requested_size == size {
            return;
        }
        let Some(SurfaceRole::Window(window)) = &self.surface else {
            return;
        };
        window.set_min_size(Some(size));
        window.set_max_size(Some(size));
        self.requested_size = size;
        self.configured_size = Some(size);
    }

    fn on_layer_configure(&mut self, width: u32, height: u32) {
        let size = if width == 0 || height == 0 {
            self.layout.surface
        } else {
            (width, height)
        };
        self.configured_size = Some(size);
        log::debug!(
            "configure de layer-shell: {size:?} (deseado {:?})",
            self.layout.surface
        );

        if !self.layout.is_visible() {
            self.hide();
            return;
        }

        if self.user_hidden {
            self.hide();
            return;
        }

        if size != self.layout.surface {
            if self.size_requests < 4 {
                self.size_requests += 1;
                log::debug!(
                    "configure {size:?} != deseado {:?}; se solicita de nuevo",
                    self.layout.surface
                );
                self.requested_size = (0, 0);
                self.request_size(self.layout.surface);
                return;
            }
            log::warn!(
                "el compositor insiste en un tamaño distinto ({size:?} != {:?}); se oculta",
                self.layout.surface
            );
            self.configured_size = None;
            self.hide();
            return;
        }

        self.redraw();
    }

    fn on_window_configure(&mut self) {
        self.window_configured = true;
        self.sync_surface();
    }

    fn hide(&mut self) {
        match self.backend {
            BackendKind::Layer => self.hide_layer(),
            BackendKind::Window => self.hide_window(),
        }
    }

    fn hide_layer(&mut self) {
        if !self.mapped || !self.content_visible {
            return;
        }
        let size = self.configured_size.unwrap_or(self.requested_size);
        if size.0 == 0 || size.1 == 0 {
            return;
        }

        // No adjuntamos un búfer nulo: en layer-shell eso desmapea la superficie
        // y algunos compositores (KWin, entre otros) no la remapean bien después,
        // perdiendo capa/ancla/márgenes. En su lugar pintamos un búfer totalmente
        // transparente.
        let width = (size.0 * self.scale) as i32;
        let height = (size.1 * self.scale) as i32;
        let stride = width * 4;
        let (buffer, canvas) =
            match self
                .pool
                .create_buffer(width, height, stride, wl_shm::Format::Argb8888)
            {
                Ok(result) => result,
                Err(error) => {
                    log::error!("no se pudo crear el búfer transparente: {error}");
                    return;
                }
            };
        canvas.fill(0);

        let surface = self.wl_surface();
        surface.set_buffer_scale(self.scale as i32);
        if let Err(error) = buffer.attach_to(surface) {
            log::error!("no se pudo adjuntar el búfer transparente: {error}");
            return;
        }
        if surface.version() >= 4 {
            surface.damage_buffer(0, 0, width, height);
        } else {
            surface.damage(0, 0, width, height);
        }
        surface.commit();
        self.mapped = true;
        self.content_visible = false;
        log::debug!("superficie oculta con búfer transparente ({width}x{height})");
    }

    fn hide_window(&mut self) {
        if !self.mapped || !self.content_visible {
            return;
        }
        let surface = self.wl_surface();
        // En xdg-shell un commit sin búfer desmapea la ventana: desaparece de la
        // pantalla y del selector de ventanas. Se vuelve a mapear al redibujar.
        surface.attach(None, 0, 0);
        surface.commit();
        self.window_configured = false;
        self.mapped = false;
        self.content_visible = false;
        log::debug!("ventana xdg-shell desmapeada");
    }

    fn redraw(&mut self) {
        if self.user_hidden || !self.layout.is_visible() {
            self.hide();
            return;
        }
        let Some(pixmap) = self.renderer.render(
            &self.visible,
            &self.avatars,
            &self.config.overlay,
            &self.config.state,
            &self.layout,
        ) else {
            self.hide();
            return;
        };

        let width = pixmap.width() as i32;
        let height = pixmap.height() as i32;
        if width <= 0 || height <= 0 {
            self.hide();
            return;
        }
        let stride = width * 4;
        let (buffer, canvas) =
            match self
                .pool
                .create_buffer(width, height, stride, wl_shm::Format::Argb8888)
            {
                Ok(result) => result,
                Err(error) => {
                    log::error!("no se pudo crear el búfer SHM: {error}");
                    return;
                }
            };

        // tiny-skia usa RGBA; wl_shm ARGB8888 en little-endian espera BGRA.
        for (destination, source) in canvas
            .chunks_exact_mut(4)
            .zip(pixmap.data().chunks_exact(4))
        {
            destination[0] = source[2];
            destination[1] = source[1];
            destination[2] = source[0];
            destination[3] = source[3];
        }

        let surface = self.wl_surface();
        surface.set_buffer_scale(self.scale as i32);
        if let Err(error) = buffer.attach_to(surface) {
            log::error!("no se pudo adjuntar el búfer: {error}");
            return;
        }
        if surface.version() >= 4 {
            surface.damage_buffer(0, 0, width, height);
        } else {
            surface.damage(0, 0, width, height);
        }
        surface.commit();
        self.mapped = true;
        self.content_visible = true;
        log::debug!(
            "frame {width}x{height} a escala {} ({} filas)",
            self.scale,
            self.layout.rows.len()
        );
        // Al soltar `buffer`, SCTK lo destruye cuando el compositor lo libera.
    }
}

/// Elige una salida por nombre exacto (sin distinguir mayúsculas) o, si no,
/// por coincidencia parcial con su descripción.
fn select_output(candidates: &[(Option<String>, Option<String>)], wanted: &str) -> Option<usize> {
    let wanted = wanted.trim();
    if wanted.is_empty() {
        return None;
    }
    if let Some(index) = candidates.iter().position(|(name, _)| {
        name.as_deref()
            .is_some_and(|name| name.eq_ignore_ascii_case(wanted))
    }) {
        return Some(index);
    }
    let wanted_lower = wanted.to_ascii_lowercase();
    candidates.iter().position(|(_, description)| {
        description
            .as_deref()
            .is_some_and(|description| description.to_ascii_lowercase().contains(&wanted_lower))
    })
}

impl CompositorHandler for OverlayApp {
    fn scale_factor_changed(
        &mut self,
        _connection: &Connection,
        _qh: &QueueHandle<Self>,
        surface: &wl_surface::WlSurface,
        new_factor: i32,
    ) {
        let is_main = self
            .surface
            .as_ref()
            .is_some_and(|role| role.wl_surface() == surface);
        if is_main {
            self.set_scale(new_factor.max(1) as u32);
        }
    }

    fn transform_changed(
        &mut self,
        _connection: &Connection,
        _qh: &QueueHandle<Self>,
        _surface: &wl_surface::WlSurface,
        _new_transform: wl_output::Transform,
    ) {
    }

    fn frame(
        &mut self,
        _connection: &Connection,
        _qh: &QueueHandle<Self>,
        _surface: &wl_surface::WlSurface,
        _time: u32,
    ) {
    }

    fn surface_enter(
        &mut self,
        _connection: &Connection,
        _qh: &QueueHandle<Self>,
        _surface: &wl_surface::WlSurface,
        _output: &wl_output::WlOutput,
    ) {
    }

    fn surface_leave(
        &mut self,
        _connection: &Connection,
        _qh: &QueueHandle<Self>,
        _surface: &wl_surface::WlSurface,
        _output: &wl_output::WlOutput,
    ) {
    }
}

impl LayerShellHandler for OverlayApp {
    fn closed(&mut self, _connection: &Connection, _qh: &QueueHandle<Self>, layer: &LayerSurface) {
        let is_main = matches!(
            &self.surface,
            Some(SurfaceRole::Layer(current)) if current == layer
        );
        if !is_main {
            return;
        }
        log::warn!("el compositor cerró la superficie layer-shell");
        self.configured_size = None;
        self.requested_size = (0, 0);
        self.mapped = false;
        self.content_visible = false;
    }

    fn configure(
        &mut self,
        _connection: &Connection,
        _qh: &QueueHandle<Self>,
        layer: &LayerSurface,
        configure: LayerSurfaceConfigure,
        _serial: u32,
    ) {
        let is_main = matches!(
            &self.surface,
            Some(SurfaceRole::Layer(current)) if current == layer
        );
        if !is_main {
            return;
        }
        // SCTK ya ha hecho ack_configure antes de llamar a este handler.
        let (width, height) = configure.new_size;
        self.on_layer_configure(width, height);
    }
}

impl WindowHandler for OverlayApp {
    fn request_close(
        &mut self,
        _connection: &Connection,
        _qh: &QueueHandle<Self>,
        window: &Window,
    ) {
        let is_main = matches!(
            &self.surface,
            Some(SurfaceRole::Window(current)) if current == window
        );
        if !is_main {
            return;
        }
        log::info!("ventana xdg-shell cerrada por el compositor; overlay oculto");
        self.user_hidden = true;
        self.hide();
    }

    fn configure(
        &mut self,
        _connection: &Connection,
        _qh: &QueueHandle<Self>,
        window: &Window,
        configure: WindowConfigure,
        _serial: u32,
    ) {
        let is_main = matches!(
            &self.surface,
            Some(SurfaceRole::Window(current)) if current == window
        );
        if !is_main {
            return;
        }
        log::debug!(
            "configure de xdg-shell: tamaño sugerido {:?}",
            configure.new_size
        );
        self.on_window_configure();
    }
}

impl ShmHandler for OverlayApp {
    fn shm_state(&mut self) -> &mut Shm {
        &mut self.shm
    }
}

impl OutputHandler for OverlayApp {
    fn output_state(&mut self) -> &mut OutputState {
        &mut self.output_state
    }

    fn new_output(
        &mut self,
        _connection: &Connection,
        _qh: &QueueHandle<Self>,
        _output: wl_output::WlOutput,
    ) {
    }

    fn update_output(
        &mut self,
        _connection: &Connection,
        _qh: &QueueHandle<Self>,
        _output: wl_output::WlOutput,
    ) {
    }

    fn output_destroyed(
        &mut self,
        _connection: &Connection,
        _qh: &QueueHandle<Self>,
        _output: wl_output::WlOutput,
    ) {
    }
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for OverlayApp {
    fn event(
        _: &mut Self,
        _: &wl_registry::WlRegistry,
        _: <wl_registry::WlRegistry as Proxy>::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        // GlobalListContents ya procesa los globales; aquí no hay nada que hacer.
    }
}

#[cfg(test)]
mod tests {
    use super::select_output;

    #[test]
    fn selects_output_by_name_then_description() {
        let outputs = vec![
            (Some("HDMI-A-1".to_owned()), Some("LG TV".to_owned())),
            (Some("DP-1".to_owned()), Some("Dell Inc. U2720Q".to_owned())),
        ];
        assert_eq!(select_output(&outputs, "dp-1"), Some(1));
        assert_eq!(select_output(&outputs, "  DP-1 "), Some(1));
        assert_eq!(select_output(&outputs, "u2720q"), Some(1));
        assert_eq!(select_output(&outputs, "lg tv"), Some(0));
        assert_eq!(select_output(&outputs, "eDP-1"), None);
        assert_eq!(select_output(&outputs, "  "), None);
    }

    #[test]
    fn handles_outputs_without_names() {
        let outputs = vec![(None, None), (Some("WL-1".to_owned()), None)];
        assert_eq!(select_output(&outputs, "WL-1"), Some(1));
        assert_eq!(select_output(&outputs, "missing"), None);
    }
}
