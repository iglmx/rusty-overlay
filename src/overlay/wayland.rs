//! Superficie Wayland click-through usando `zwlr_layer_shell_v1`.
//!
//! Capa `Overlay`, sin interactividad de teclado y con una `wl_region` de entrada vacía:
//! el compositor nunca entrega clics ni foco a esta superficie, por lo que funciona sobre
//! juegos borderless/fullscreen.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;

use anyhow::{Context, Result};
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
use smithay_client_toolkit::shell::WaylandSurface;
use smithay_client_toolkit::shm::{slot::SlotPool, Shm, ShmHandler};
use smithay_client_toolkit::{delegate_compositor, delegate_layer, delegate_output, delegate_shm};
use tokio::sync::mpsc::UnboundedSender;
use wayland_client::globals::{registry_queue_init, GlobalListContents};
use wayland_client::protocol::{wl_output, wl_region, wl_registry, wl_shm, wl_surface};
use wayland_client::{delegate_noop, Connection, Dispatch, Proxy, QueueHandle};

use super::renderer::{Layout, Renderer};
use crate::avatar::{AvatarImage, AvatarKey, AvatarRequest};
use crate::config::Config;
use crate::discord::{AppEvent, ControlCommand, Participant, Snapshot};
use crate::i18n;

delegate_compositor!(OverlayApp);
delegate_shm!(OverlayApp);
delegate_layer!(OverlayApp);
delegate_output!(OverlayApp);
delegate_noop!(OverlayApp: ignore wl_region::WlRegion);

pub fn run(
    config: Config,
    config_path: PathBuf,
    events: Channel<AppEvent>,
    avatar_tx: UnboundedSender<AvatarRequest>,
) -> Result<()> {
    let connection = Connection::connect_to_env()
        .context("no se pudo conectar a Wayland (¿la sesión es Wayland/KWin?)")?;
    let (globals, mut event_queue) = registry_queue_init::<OverlayApp>(&connection)
        .context("no se pudo inicializar el registro de Wayland")?;
    let qh = event_queue.handle();

    let compositor =
        CompositorState::bind(&globals, &qh).context("el compositor no expone wl_compositor")?;
    let shm = Shm::bind(&globals, &qh).context("el compositor no expone wl_shm")?;
    let layer_shell = LayerShell::bind(&globals, &qh).context(
        "el compositor no soporta zwlr_layer_shell_v1 (KWin Plasma Wayland sí lo soporta)",
    )?;
    let output_state = OutputState::new(&globals, &qh);

    let wl_surface = compositor.create_surface(&qh);
    // Región de entrada vacía => click-through total. Se aplica antes del primer commit.
    let input_region = compositor.wl_compositor().create_region(&qh, ());
    wl_surface.set_input_region(Some(&input_region));
    input_region.destroy();

    let layer = layer_shell.create_layer_surface(
        &qh,
        wl_surface,
        Layer::Overlay,
        Some("discord-overlay"),
        None,
    );
    let (anchor_bits, margins) = config
        .overlay
        .anchor
        .resolve(config.overlay.margin_x, config.overlay.margin_y);
    layer.set_anchor(Anchor::from_bits_truncate(anchor_bits));
    layer.set_margin(margins[0], margins[1], margins[2], margins[3]);
    layer.set_exclusive_zone(-1);
    layer.set_keyboard_interactivity(KeyboardInteractivity::None);
    layer.set_size(1, 1);
    layer.commit();

    let pool = SlotPool::new(4 * 1024 * 1024, &shm)
        .map_err(|error| anyhow::anyhow!("no se pudo crear el pool SHM: {error}"))?;
    let renderer = Renderer::new(config.overlay.font_path.as_deref())?;
    let layout = renderer.layout(&[], &config.overlay, 1);
    let anchor = config.overlay.anchor;

    let mut app = OverlayApp {
        config,
        config_path,
        renderer,
        shm,
        output_state,
        layer,
        pool,
        avatar_tx,
        snapshot: Snapshot::default(),
        visible: Vec::new(),
        avatars: HashMap::new(),
        requested: HashSet::new(),
        failed: HashSet::new(),
        layout,
        scale: 1,
        requested_size: (1, 1),
        configured_size: None,
        size_requests: 0,
        mapped: false,
        content_visible: false,
        user_hidden: false,
        loop_signal: None,
    };

    // Procesa el primer configure antes de entrar en el bucle.
    event_queue
        .roundtrip(&mut app)
        .context("error esperando el primer configure de layer-shell")?;

    if !app.shm.formats().contains(&wl_shm::Format::Argb8888) {
        anyhow::bail!("el compositor no soporta buffers SHM ARGB8888");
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

    log::info!(
        "overlay listo (ancla {:?}, capa overlay, click-through); configuración: {}",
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
    shm: Shm,
    output_state: OutputState,
    layer: LayerSurface,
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
    size_requests: u8,
    mapped: bool,
    content_visible: bool,
    user_hidden: bool,
    loop_signal: Option<LoopSignal>,
}

impl OverlayApp {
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

        let (anchor_bits, margins) = config
            .overlay
            .anchor
            .resolve(config.overlay.margin_x, config.overlay.margin_y);
        self.layer
            .set_anchor(Anchor::from_bits_truncate(anchor_bits));
        self.layer
            .set_margin(margins[0], margins[1], margins[2], margins[3]);
        self.layer.commit();

        self.config = config;
        self.renderer = renderer;
        i18n::init(&self.config.ui.language);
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

        if self.configured_size != Some(self.layout.surface) {
            self.request_size(self.layout.surface);
            return;
        }
        self.redraw();
    }

    fn request_size(&mut self, size: (u32, u32)) {
        if self.requested_size != size {
            self.layer.set_size(size.0, size.1);
            self.layer.commit();
            self.requested_size = size;
            self.configured_size = None;
        }
    }

    fn on_configure(&mut self, width: u32, height: u32) {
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

    fn hide(&mut self) {
        if !self.mapped || !self.content_visible {
            return;
        }
        let size = self.configured_size.unwrap_or(self.requested_size);
        if size.0 == 0 || size.1 == 0 {
            return;
        }

        // No adjuntamos un búfer nulo: layer-shell desmapearía la superficie y
        // perdería capa/ancla/márgenes, y KWin no la remapea bien después.
        // En su lugar pintamos un búfer totalmente transparente.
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

        let surface = self.layer.wl_surface();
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

        let surface = self.layer.wl_surface();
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

impl CompositorHandler for OverlayApp {
    fn scale_factor_changed(
        &mut self,
        _connection: &Connection,
        _qh: &QueueHandle<Self>,
        surface: &wl_surface::WlSurface,
        new_factor: i32,
    ) {
        if surface == self.layer.wl_surface() {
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
    fn closed(&mut self, _connection: &Connection, _qh: &QueueHandle<Self>, _layer: &LayerSurface) {
        log::warn!("el compositor cerró la superficie layer-shell");
        self.configured_size = None;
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
        if layer != &self.layer {
            return;
        }
        // SCTK ya ha hecho ack_configure antes de llamar a este handler.
        let (width, height) = configure.new_size;
        self.on_configure(width, height);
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
