//! Comunicación con Discord mediante su RPC local (IPC sobre Unix socket).
//!
//! El flujo es 100 % dirigido por eventos: tras el `READY` nos suscribimos a los eventos de
//! voz y pedimos una sola vez el canal seleccionado. No hay polling.

use std::path::PathBuf;
use std::sync::Arc;

use crate::avatar::{AvatarImage, AvatarKey};
use crate::config::DiscordConfig;

mod auth;
mod client;
pub mod ipc;

pub use client::run;

/// Ruta del token OAuth cacheado (útil para la GUI).
pub fn token_path(config: &DiscordConfig) -> PathBuf {
    auth::token_path(config)
}

/// Participante del canal de voz, tal y como lo pinta el overlay.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Participant {
    pub user_id: String,
    pub display_name: String,
    pub avatar_url: Option<String>,
    pub mute: bool,
    pub deaf: bool,
    pub speaking: bool,
}

/// Foto completa del canal de voz. Se emite solo cuando cambia algo relevante.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Snapshot {
    pub participants: Vec<Participant>,
    pub self_id: Option<String>,
    pub channel_id: Option<String>,
}

impl Snapshot {
    pub fn is_empty(&self) -> bool {
        self.participants.is_empty()
    }
}

/// Eventos que viajan desde el runtime de Tokio al bucle Wayland.
#[derive(Debug, Clone)]
pub enum AppEvent {
    Voice(Snapshot),
    AvatarReady {
        key: AvatarKey,
        image: Arc<AvatarImage>,
    },
    AvatarFailed {
        key: AvatarKey,
        reason: String,
    },
    /// Comandos de la bandeja, la GUI o `--toggle`/`--reload`/...
    Control(ControlCommand),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ControlCommand {
    Reload,
    ToggleVisibility,
    Show,
    Hide,
    Quit,
}

/// Construye la URL del avatar en el CDN de Discord.
///
/// Para avatares animados se pide la variante PNG estática: el renderizador no decodifica GIF.
/// Si el usuario no tiene avatar se usa el avatar por defecto que corresponde a su ID.
pub fn avatar_url(user_id: &str, avatar_hash: Option<&str>) -> Option<String> {
    match avatar_hash.filter(|hash| !hash.is_empty()) {
        Some(hash) => Some(format!(
            "https://cdn.discordapp.com/avatars/{user_id}/{hash}.png?size=256"
        )),
        None => {
            let id = user_id.parse::<u64>().ok()?;
            let index = (id >> 22) % 6;
            Some(format!(
                "https://cdn.discordapp.com/embed/avatars/{index}.png?size=256"
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_custom_and_default_avatar_urls() {
        assert_eq!(
            avatar_url("42", Some("abc")).as_deref(),
            Some("https://cdn.discordapp.com/avatars/42/abc.png?size=256")
        );
        let default = avatar_url("42", None).unwrap();
        assert!(default.starts_with("https://cdn.discordapp.com/embed/avatars/"));
        assert!(default.ends_with(".png?size=256"));
        assert_eq!(avatar_url("42", Some("")), avatar_url("42", None));
    }
}
