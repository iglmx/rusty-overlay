//! Carga y validación de la configuración (`config.toml`).

use std::fmt;
use std::io::Write;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::str::FromStr;

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};

use crate::i18n;

/// Color RGBA de 8 bits. Se escribe en TOML como `"#rrggbb"` o `"#rrggbbaa"`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rgba {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Rgba {
    pub const fn new(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self { r, g, b, a }
    }

    /// Multiplica el canal alfa, usado para atenuar participantes inactivos.
    pub fn scale_alpha(self, factor: f32) -> Self {
        let a = (f32::from(self.a) * factor.clamp(0.0, 1.0)).round() as u8;
        Self { a, ..self }
    }

    pub fn to_tiny_skia(self) -> tiny_skia::Color {
        tiny_skia::Color::from_rgba8(self.r, self.g, self.b, self.a)
    }

    pub fn to_tiny_skia_with_alpha(self, alpha: f32) -> tiny_skia::Color {
        self.scale_alpha(alpha).to_tiny_skia()
    }
}

impl Default for Rgba {
    fn default() -> Self {
        Self::new(255, 255, 255, 255)
    }
}

impl FromStr for Rgba {
    type Err = String;

    fn from_str(value: &str) -> std::result::Result<Self, Self::Err> {
        let hex = value.trim().trim_start_matches('#');
        let parse =
            |s: &str| u8::from_str_radix(s, 16).map_err(|_| format!("color inválida: {value:?}"));
        match hex.len() {
            3 => Ok(Self::new(
                parse(&hex[0..1].repeat(2))?,
                parse(&hex[1..2].repeat(2))?,
                parse(&hex[2..3].repeat(2))?,
                255,
            )),
            4 => Ok(Self::new(
                parse(&hex[0..1].repeat(2))?,
                parse(&hex[1..2].repeat(2))?,
                parse(&hex[2..3].repeat(2))?,
                parse(&hex[3..4].repeat(2))?,
            )),
            6 => Ok(Self::new(
                parse(&hex[0..2])?,
                parse(&hex[2..4])?,
                parse(&hex[4..6])?,
                255,
            )),
            8 => Ok(Self::new(
                parse(&hex[0..2])?,
                parse(&hex[2..4])?,
                parse(&hex[4..6])?,
                parse(&hex[6..8])?,
            )),
            _ => Err(format!(
                "color inválida {value:?}: usa #rgb, #rrggbb o #rrggbbaa"
            )),
        }
    }
}

impl<'de> Deserialize<'de> for Rgba {
    fn deserialize<D>(deserializer: D) -> std::result::Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let value = String::deserialize(deserializer)?;
        value.parse().map_err(serde::de::Error::custom)
    }
}

impl Serialize for Rgba {
    fn serialize<S>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        serializer.serialize_str(&self.to_string())
    }
}

impl fmt::Display for Rgba {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "#{:02x}{:02x}{:02x}{:02x}",
            self.r, self.g, self.b, self.a
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum Anchor {
    TopLeft,
    TopCenter,
    #[default]
    TopRight,
    BottomLeft,
    BottomCenter,
    BottomRight,
    LeftCenter,
    RightCenter,
}

impl Anchor {
    /// Devuelve los flags de anclaje de layer-shell y los márgenes (top, right, bottom, left).
    pub fn resolve(self, margin_x: i32, margin_y: i32) -> (u32, [i32; 4]) {
        // Los valores coinciden con `zwlr_layer_surface_v1::Anchor`.
        const TOP: u32 = 1;
        const BOTTOM: u32 = 2;
        const LEFT: u32 = 4;
        const RIGHT: u32 = 8;

        match self {
            Self::TopLeft => (TOP | LEFT, [margin_y, 0, 0, margin_x]),
            Self::TopCenter => (TOP, [margin_y, 0, 0, 0]),
            Self::TopRight => (TOP | RIGHT, [margin_y, margin_x, 0, 0]),
            Self::BottomLeft => (BOTTOM | LEFT, [0, 0, margin_y, margin_x]),
            Self::BottomCenter => (BOTTOM, [0, 0, margin_y, 0]),
            Self::BottomRight => (BOTTOM | RIGHT, [0, margin_x, margin_y, 0]),
            Self::LeftCenter => (LEFT, [0, 0, 0, margin_x]),
            Self::RightCenter => (RIGHT, [0, 0, 0, margin_x]),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum Direction {
    #[default]
    Vertical,
    Horizontal,
}

/// Tipo de superficie Wayland usada para dibujar el overlay.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum ShellMode {
    /// Usa `zwlr_layer_shell_v1` si el compositor lo exporta; si no, `xdg-shell`.
    #[default]
    Auto,
    /// Fuerza una superficie layer-shell click-through (capa `Overlay`).
    LayerShell,
    /// Fuerza una ventana `xdg-shell` normal (sin click-through ni anclaje).
    Window,
}

/// Application ID pública de Discord StreamKit.
///
/// Discord la tiene autorizada para los scopes `rpc` y `rpc.voice.read`, así que un
/// overlay local puede leer el estado de voz sin que el usuario registre su propia
/// aplicación. Es el mismo enfoque que usan Discover y otros overlays de Linux.
pub const STREAMKIT_CLIENT_ID: &str = "207646673902501888";

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct DiscordConfig {
    /// Application ID usada para el handshake del RPC local.
    ///
    /// Por defecto es la app pública de StreamKit (sin registro). Si pones tu propia
    /// Application ID se usará el flujo OAuth PKCE contra discord.com.
    pub client_id: String,
    /// Ruta explícita al socket `discord-ipc-N`; si se omite se autodetecta.
    pub socket_path: Option<PathBuf>,
    /// Solo para el modo con aplicación propia (PKCE).
    pub redirect_uri: String,
    /// Ruta del token OAuth cacheado. Por defecto en `$XDG_CACHE_HOME`.
    pub token_path: Option<PathBuf>,
    pub reconnect_min_ms: u64,
    pub reconnect_max_ms: u64,
}

impl Default for DiscordConfig {
    fn default() -> Self {
        Self {
            client_id: STREAMKIT_CLIENT_ID.to_owned(),
            socket_path: None,
            redirect_uri: "http://localhost".to_owned(),
            token_path: None,
            reconnect_min_ms: 500,
            reconnect_max_ms: 15_000,
        }
    }
}

impl DiscordConfig {
    /// El client ID se puede sobrescribir con `DISCORD_OVERLAY_CLIENT_ID`.
    pub fn resolved_client_id(&self) -> Option<String> {
        let from_env = std::env::var("DISCORD_OVERLAY_CLIENT_ID").unwrap_or_default();
        let value = if from_env.trim().is_empty() {
            self.client_id.trim()
        } else {
            from_env.trim()
        };
        if value.is_empty() {
            None
        } else {
            Some(value.to_owned())
        }
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct OverlayConfig {
    pub anchor: Anchor,
    pub margin_x: i32,
    pub margin_y: i32,
    pub direction: Direction,
    /// Backend de superficie Wayland (`auto`, `layer-shell` o `window`).
    pub shell: ShellMode,
    /// Nombre de la salida (monitor) donde mostrar el overlay; vacío = la que elija
    /// el compositor. Solo se aplica con layer-shell.
    pub output: String,
    pub avatar_size: u32,
    pub spacing: u32,
    pub padding: u32,
    pub corner_radius: u32,
    pub background: Rgba,
    pub border_color: Rgba,
    pub border_width: u32,
    pub show_names: bool,
    pub name_color: Rgba,
    pub name_font_size: f32,
    pub name_gap: u32,
    pub max_name_chars: usize,
    pub font_path: Option<PathBuf>,
    pub only_speaking: bool,
    pub inactive_opacity: f32,
    pub include_self: bool,
    pub show_badges: bool,
    pub ring_width: u32,
    pub max_participants: usize,
}

impl Default for OverlayConfig {
    fn default() -> Self {
        Self {
            anchor: Anchor::TopRight,
            margin_x: 24,
            margin_y: 24,
            direction: Direction::Vertical,
            shell: ShellMode::Auto,
            output: String::new(),
            avatar_size: 48,
            spacing: 8,
            padding: 10,
            corner_radius: 14,
            background: Rgba::new(30, 31, 34, 210),
            border_color: Rgba::new(255, 255, 255, 26),
            border_width: 1,
            show_names: true,
            name_color: Rgba::new(242, 243, 245, 255),
            name_font_size: 14.0,
            name_gap: 10,
            max_name_chars: 22,
            font_path: None,
            only_speaking: false,
            inactive_opacity: 0.55,
            include_self: true,
            show_badges: true,
            ring_width: 3,
            max_participants: 32,
        }
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct StateConfig {
    pub idle: Rgba,
    pub speaking: Rgba,
    pub muted: Rgba,
    pub deafened: Rgba,
}

impl Default for StateConfig {
    fn default() -> Self {
        Self {
            idle: Rgba::new(128, 132, 142, 255),
            speaking: Rgba::new(35, 165, 90, 255),
            muted: Rgba::new(242, 63, 67, 255),
            deafened: Rgba::new(240, 178, 50, 255),
        }
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct UiConfig {
    /// `auto` (locale del sistema), `en` o `es`.
    pub language: String,
}

impl Default for UiConfig {
    fn default() -> Self {
        Self {
            language: "auto".to_owned(),
        }
    }
}

#[derive(Debug, Clone, Deserialize, Serialize, Default)]
#[serde(default)]
pub struct Config {
    pub discord: DiscordConfig,
    pub overlay: OverlayConfig,
    pub state: StateConfig,
    pub ui: UiConfig,
}

impl Config {
    /// Carga `path`. Si el archivo no existe devuelve un error con instrucciones.
    pub fn load(path: &Path) -> Result<Self> {
        let raw = std::fs::read_to_string(path)
            .with_context(|| format!("no se pudo leer {}", path.display()))?;
        let mut config: Self = toml::from_str(&raw)
            .with_context(|| format!("configuración inválida en {}", path.display()))?;
        config.sanitize();
        Ok(config)
    }

    /// Ajusta valores fuera de rango para que el renderizador nunca reciba datos peligrosos.
    pub fn sanitize(&mut self) {
        if self.discord.resolved_client_id().is_none() {
            log::warn!(
                "discord.client_id está vacío: deja la Application ID de StreamKit \
                 o pon la de tu propia aplicación"
            );
        }
        if self.discord.reconnect_min_ms < 100 {
            self.discord.reconnect_min_ms = 100;
        }
        if self.discord.reconnect_max_ms < self.discord.reconnect_min_ms {
            self.discord.reconnect_max_ms = self.discord.reconnect_min_ms;
        }

        let overlay = &mut self.overlay;
        overlay.margin_x = overlay.margin_x.clamp(-4096, 4096);
        overlay.margin_y = overlay.margin_y.clamp(-4096, 4096);
        overlay.output = overlay.output.trim().to_owned();
        overlay.avatar_size = overlay.avatar_size.clamp(16, 256);
        overlay.spacing = overlay.spacing.min(256);
        overlay.padding = overlay.padding.min(256);
        overlay.corner_radius = overlay.corner_radius.min(256);
        overlay.border_width = overlay.border_width.min(16);
        overlay.name_font_size = overlay.name_font_size.clamp(6.0, 72.0);
        overlay.name_gap = overlay.name_gap.min(256);
        overlay.max_name_chars = overlay.max_name_chars.clamp(1, 128);
        overlay.inactive_opacity = overlay.inactive_opacity.clamp(0.0, 1.0);
        overlay.ring_width = overlay.ring_width.clamp(1, 16);
        overlay.max_participants = overlay.max_participants.clamp(1, 64);
        if overlay
            .font_path
            .as_ref()
            .is_some_and(|path| path.as_os_str().is_empty())
        {
            overlay.font_path = None;
        }
    }

    pub fn validate_client_id(&self) -> Result<String> {
        let Some(client_id) = self.discord.resolved_client_id() else {
            bail!(i18n::t(
                "discord.client_id is empty: keep the StreamKit ID or set your own Application ID",
                "discord.client_id está vacío: deja el ID de StreamKit o pon tu propia Application ID"
            ));
        };
        if !client_id.chars().all(|c| c.is_ascii_digit()) || client_id.len() < 15 {
            bail!(i18n::t(
                "discord.client_id must be numeric (Discord Application ID)",
                "discord.client_id debe ser numérico (Application ID de Discord)"
            ));
        }
        Ok(client_id)
    }

    /// Escribe la configuración completa en TOML de forma atómica.
    ///
    /// La ventana de configuración reescribe el archivo entero, así que los
    /// comentarios manuales se pierden; el contenido sí se conserva.
    pub fn save(path: &Path, config: &Config) -> Result<()> {
        let toml_body = toml::to_string_pretty(config)
            .context("no se pudo serializar la configuración a TOML")?;
        let body = format!(
            "# Configuración de discord-overlay-rs\n\
             # Generada por la ventana de configuración; puedes editarla a mano.\n\n\
             {toml_body}"
        );

        if let Some(parent) = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
        {
            if !parent.exists() {
                std::fs::create_dir_all(parent)
                    .with_context(|| format!("no se pudo crear {}", parent.display()))?;
                let _ = std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700));
            }
        }

        let temporary = path.with_extension("toml.tmp");
        let result = (|| -> Result<()> {
            let mut file = std::fs::OpenOptions::new()
                .create(true)
                .truncate(true)
                .write(true)
                .mode(0o600)
                .open(&temporary)
                .with_context(|| format!("no se pudo escribir {}", temporary.display()))?;
            let _ = std::fs::set_permissions(&temporary, std::fs::Permissions::from_mode(0o600));
            file.write_all(body.as_bytes())
                .context("no se pudo escribir la configuración")?;
            file.flush().context("no se pudo volcar la configuración")?;
            file.sync_all().ok();
            std::fs::rename(&temporary, path).with_context(|| {
                format!("no se pudo mover la configuración a {}", path.display())
            })?;
            Ok(())
        })();
        if result.is_err() {
            let _ = std::fs::remove_file(&temporary);
        }
        result
    }
}

/// Ruta estándar de configuración: `$XDG_CONFIG_HOME/discord-overlay-rs/config.toml`
/// (o `~/.config/discord-overlay-rs/config.toml`).
pub fn default_config_path() -> PathBuf {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("discord-overlay-rs").join("config.toml")
}

/// Ruta de configuración a usar si no se pasó `--config`.
///
/// Prioriza la ruta XDG; si no existe pero hay un `config.toml` en el directorio
/// actual, respeta ese archivo (compatibilidad con la primera versión).
pub fn resolve_config_path() -> PathBuf {
    let standard = default_config_path();
    if standard.exists() {
        return standard;
    }
    let legacy = PathBuf::from("config.toml");
    if legacy.exists() {
        return legacy;
    }
    standard
}

/// Busca una fuente sans-serif razonable si el usuario no configuró `font_path`.
pub fn discover_font() -> Result<PathBuf> {
    const CANDIDATES: &[&str] = &[
        "/usr/share/fonts/truetype/noto/NotoSans-Regular.ttf",
        "/usr/share/fonts/noto/NotoSans-Regular.ttf",
        "/usr/share/fonts/google-noto/NotoSans-Regular.ttf",
        "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
        "/usr/share/fonts/TTF/DejaVuSans.ttf",
        "/usr/share/fonts/dejavu/DejaVuSans.ttf",
        "/usr/share/fonts/truetype/liberation/LiberationSans-Regular.ttf",
        "/usr/share/fonts/liberation/LiberationSans-Regular.ttf",
        "/usr/share/fonts/truetype/freefont/FreeSans.ttf",
        "/usr/share/fonts/gnu-free/FreeSans.ttf",
    ];
    for path in CANDIDATES {
        let path = PathBuf::from(path);
        if path.is_file() {
            return Ok(path);
        }
    }
    if let Some(path) = fontconfig_match() {
        return Ok(path);
    }
    bail!(
        "no se encontró una fuente sans-serif. Define overlay.font_path en config.toml \
         (por ejemplo /usr/share/fonts/truetype/dejavu/DejaVuSans.ttf)"
    )
}

/// Último recurso portable: pregunta a fontconfig (`fc-match`) por una sans-serif.
fn fontconfig_match() -> Option<PathBuf> {
    let output = std::process::Command::new("fc-match")
        .args(["-f", "%{file}", "sans-serif"])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let path = PathBuf::from(String::from_utf8_lossy(&output.stdout).trim());
    let extension = path
        .extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| ext.to_ascii_lowercase());
    if !matches!(extension.as_deref(), Some("ttf" | "otf")) {
        return None;
    }
    path.is_file().then_some(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_colors() {
        assert_eq!(
            "#fff".parse::<Rgba>().unwrap(),
            Rgba::new(255, 255, 255, 255)
        );
        assert_eq!(
            "#112233".parse::<Rgba>().unwrap(),
            Rgba::new(0x11, 0x22, 0x33, 255)
        );
        assert_eq!(
            "#11223344".parse::<Rgba>().unwrap(),
            Rgba::new(0x11, 0x22, 0x33, 0x44)
        );
        assert_eq!(
            "#abcd".parse::<Rgba>().unwrap(),
            Rgba::new(0xaa, 0xbb, 0xcc, 0xdd)
        );
        assert!("#12".parse::<Rgba>().is_err());
        assert!("not-a-color".parse::<Rgba>().is_err());
    }

    #[test]
    fn alpha_scaling_multiplies_existing_alpha() {
        let color = Rgba::new(10, 20, 30, 128);
        assert_eq!(color.scale_alpha(0.5).a, 64);
        let scaled = color.to_tiny_skia_with_alpha(0.5);
        assert!((scaled.alpha() - 64.0 / 255.0).abs() < 0.01);
    }

    #[test]
    fn anchors_resolve_to_layer_shell_flags() {
        let (anchor, margins) = Anchor::TopRight.resolve(24, 12);
        assert_eq!(anchor, 1 | 8);
        assert_eq!(margins, [12, 24, 0, 0]);

        let (anchor, _) = Anchor::BottomCenter.resolve(24, 12);
        assert_eq!(anchor, 2);
    }

    #[test]
    fn sanitizes_out_of_range_values() {
        let mut config = Config::default();
        config.overlay.avatar_size = 1;
        config.overlay.inactive_opacity = 3.0;
        config.overlay.max_participants = 9999;
        config.discord.reconnect_min_ms = 10;
        config.discord.reconnect_max_ms = 5;
        config.sanitize();
        assert_eq!(config.overlay.avatar_size, 16);
        assert_eq!(config.overlay.inactive_opacity, 1.0);
        assert_eq!(config.overlay.max_participants, 64);
        assert_eq!(config.discord.reconnect_min_ms, 100);
        assert_eq!(config.discord.reconnect_max_ms, 100);
    }

    #[test]
    fn example_config_is_valid() {
        let config: Config = toml::from_str(include_str!("../config.example.toml")).unwrap();
        assert!(config.discord.resolved_client_id().is_some());
        assert_eq!(config.overlay.anchor, Anchor::TopRight);
        assert!(config.overlay.max_participants > 0);
    }

    #[test]
    fn default_config_uses_streamkit_without_registration() {
        let config = Config::default();
        assert_eq!(
            config.discord.resolved_client_id().as_deref(),
            Some(STREAMKIT_CLIENT_ID)
        );
        assert_eq!(config.ui.language, "auto");
        assert!(config.validate_client_id().is_ok());
    }

    #[test]
    fn serializes_and_saves_configuration_round_trip() {
        let mut config = Config::default();
        config.overlay.anchor = Anchor::BottomLeft;
        config.overlay.direction = Direction::Horizontal;
        config.overlay.background = Rgba::new(1, 2, 3, 4);
        config.overlay.only_speaking = true;
        config.overlay.font_path = Some(PathBuf::from("/tmp/fuente.ttf"));

        let encoded = toml::to_string_pretty(&config).unwrap();
        assert!(encoded.contains("#01020304"), "{encoded}");
        let decoded: Config = toml::from_str(&encoded).unwrap();
        assert_eq!(decoded.overlay.anchor, Anchor::BottomLeft);
        assert_eq!(decoded.overlay.direction, Direction::Horizontal);
        assert_eq!(decoded.overlay.background, Rgba::new(1, 2, 3, 4));
        assert!(decoded.overlay.only_speaking);
        assert_eq!(
            decoded.overlay.font_path.as_deref(),
            Some(Path::new("/tmp/fuente.ttf"))
        );

        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "discord-overlay-config-{}-{nanos}",
            std::process::id()
        ));
        let path = dir.join("config.toml");
        Config::save(&path, &config).unwrap();
        let loaded = Config::load(&path).unwrap();
        assert_eq!(loaded.overlay.anchor, Anchor::BottomLeft);
        assert_eq!(loaded.overlay.background, Rgba::new(1, 2, 3, 4));
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn default_config_path_is_under_xdg_config() {
        let path = default_config_path();
        assert!(path.ends_with("discord-overlay-rs/config.toml"));
    }

    #[test]
    fn parses_full_toml() {
        let config: Config = toml::from_str(
            r##"
            [discord]
            client_id = "123456789012345678"

            [overlay]
            anchor = "bottom-right"
            direction = "horizontal"
            background = "#00000080"

            [state]
            speaking = "#00ff00"
            "##,
        )
        .unwrap();
        assert_eq!(config.overlay.anchor, Anchor::BottomRight);
        assert_eq!(config.overlay.direction, Direction::Horizontal);
        assert_eq!(config.overlay.background, Rgba::new(0, 0, 0, 0x80));
        assert_eq!(config.state.speaking, Rgba::new(0, 255, 0, 255));
    }

    #[test]
    fn shell_mode_and_output_round_trip() {
        let mut config: Config = toml::from_str(
            r#"
            [overlay]
            shell = "layer-shell"
            output = "  DP-1  "
            "#,
        )
        .unwrap();
        config.sanitize();
        assert_eq!(config.overlay.shell, ShellMode::LayerShell);
        assert_eq!(config.overlay.output, "DP-1");

        let defaults = Config::default();
        assert_eq!(defaults.overlay.shell, ShellMode::Auto);
        assert!(defaults.overlay.output.is_empty());

        let mut window = Config::default();
        window.overlay.shell = ShellMode::Window;
        let encoded = toml::to_string_pretty(&window).unwrap();
        assert!(encoded.contains("shell = \"window\""), "{encoded}");
        let decoded: Config = toml::from_str(&encoded).unwrap();
        assert_eq!(decoded.overlay.shell, ShellMode::Window);
    }
}
