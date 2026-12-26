//! `discord-overlay-rs`: overlay de voz nativo para Discord sobre Wayland
//! (layer-shell click-through con respaldo xdg-shell para cualquier compositor).

#![forbid(unsafe_code)]

pub mod avatar;
pub mod config;
pub mod control;
pub mod discord;
pub mod i18n;
pub mod overlay;
#[cfg(feature = "gui")]
pub mod settings;
pub mod tray;
