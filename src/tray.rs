//! Icono de bandeja (StatusNotifierItem) con menú para controlar el overlay.

use std::io::Cursor;

use anyhow::{Context, Result};
use calloop::channel::Sender;
use ksni::{Handle, Icon, MenuItem, Tray, TrayMethods};

use crate::control;
use crate::discord::{AppEvent, ControlCommand};
use crate::i18n;

pub struct OverlayTray {
    events: Sender<AppEvent>,
    icon: Vec<Icon>,
}

impl Tray for OverlayTray {
    const MENU_ON_ACTIVATE: bool = false;

    fn id(&self) -> String {
        "discord-overlay-rs".into()
    }

    fn title(&self) -> String {
        "Rusty Overlay".into()
    }

    fn icon_name(&self) -> String {
        std::env::var("DISCORD_OVERLAY_APP_ID")
            .ok()
            .filter(|value| !value.trim().is_empty())
            .unwrap_or_else(|| "discord-overlay-rs".to_owned())
    }

    fn icon_pixmap(&self) -> Vec<Icon> {
        self.icon.clone()
    }

    fn activate(&mut self, _x: i32, _y: i32) {
        let _ = self
            .events
            .send(AppEvent::Control(ControlCommand::ToggleVisibility));
    }

    fn menu(&self) -> Vec<MenuItem<Self>> {
        use ksni::menu::*;

        vec![
            StandardItem {
                label: i18n::t("Show / hide overlay", "Mostrar u ocultar overlay").into(),
                icon_name: "view-visible".into(),
                activate: Box::new(|this: &mut Self| {
                    let _ = this
                        .events
                        .send(AppEvent::Control(ControlCommand::ToggleVisibility));
                }),
                ..Default::default()
            }
            .into(),
            StandardItem {
                label: i18n::t("Configure…", "Configurar…").into(),
                icon_name: "preferences-system".into(),
                activate: Box::new(|_| {
                    if let Err(error) = control::open_settings(None) {
                        log::error!("{error:#}");
                    }
                }),
                ..Default::default()
            }
            .into(),
            StandardItem {
                label: i18n::t("Reload configuration", "Recargar configuración").into(),
                icon_name: "view-refresh".into(),
                activate: Box::new(|this: &mut Self| {
                    let _ = this.events.send(AppEvent::Control(ControlCommand::Reload));
                }),
                ..Default::default()
            }
            .into(),
            MenuItem::Separator,
            StandardItem {
                label: i18n::t("Quit", "Salir").into(),
                icon_name: "application-exit".into(),
                activate: Box::new(|this: &mut Self| {
                    if this
                        .events
                        .send(AppEvent::Control(ControlCommand::Quit))
                        .is_err()
                    {
                        std::process::exit(0);
                    }
                }),
                ..Default::default()
            }
            .into(),
        ]
    }
}

/// Registra el icono en la bandeja del sistema.
pub async fn spawn(events: Sender<AppEvent>) -> Result<Handle<OverlayTray>> {
    let tray = OverlayTray {
        events,
        icon: load_icon(),
    };
    tray.spawn().await.context(i18n::t(
        "could not register the tray icon (is StatusNotifierWatcher/DBus available?)",
        "no se pudo registrar el icono de bandeja (¿StatusNotifierWatcher/DBus no disponible?)",
    ))
}

fn load_icon() -> Vec<Icon> {
    match decode_icon(include_bytes!("../assets/icon-64.png")) {
        Ok(icon) => vec![icon],
        Err(error) => {
            log::warn!("no se pudo cargar el icono de bandeja: {error:#}");
            Vec::new()
        }
    }
}

fn decode_icon(png_bytes: &[u8]) -> Result<Icon> {
    let mut decoder = png::Decoder::new(Cursor::new(png_bytes));
    decoder.set_transformations(
        png::Transformations::EXPAND | png::Transformations::STRIP_16 | png::Transformations::ALPHA,
    );
    let mut reader = decoder.read_info().context("PNG de icono inválido")?;
    let mut buffer = vec![0_u8; reader.output_buffer_size()];
    let info = reader
        .next_frame(&mut buffer)
        .context("no se pudo decodificar el icono")?;
    buffer.truncate(info.buffer_size());

    let rgba = match info.color_type {
        png::ColorType::Rgba => buffer,
        png::ColorType::Rgb => {
            let mut out = Vec::with_capacity((info.width * info.height * 4) as usize);
            for pixel in buffer.chunks_exact(3) {
                out.extend_from_slice(&[pixel[0], pixel[1], pixel[2], 255]);
            }
            out
        }
        png::ColorType::GrayscaleAlpha => {
            let mut out = Vec::with_capacity((info.width * info.height * 4) as usize);
            for pixel in buffer.chunks_exact(2) {
                out.extend_from_slice(&[pixel[0], pixel[0], pixel[0], pixel[1]]);
            }
            out
        }
        png::ColorType::Grayscale => {
            let mut out = Vec::with_capacity((info.width * info.height * 4) as usize);
            for pixel in buffer {
                out.extend_from_slice(&[pixel, pixel, pixel, 255]);
            }
            out
        }
        other => anyhow::bail!("formato de icono no soportado: {other:?}"),
    };

    // StatusNotifierItem usa ARGB32 en orden de red: A, R, G, B.
    let mut data = Vec::with_capacity(rgba.len());
    for pixel in rgba.chunks_exact(4) {
        data.extend_from_slice(&[pixel[3], pixel[0], pixel[1], pixel[2]]);
    }

    Ok(Icon {
        width: info.width as i32,
        height: info.height as i32,
        data,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundled_icon_decodes_as_argb() {
        let icon = decode_icon(include_bytes!("../assets/icon-64.png")).unwrap();
        assert_eq!(icon.width, 64);
        assert_eq!(icon.height, 64);
        assert_eq!(icon.data.len(), 64 * 64 * 4);
        // Esquina transparente del cuadrado redondeado.
        assert_eq!(icon.data[0], 0);
    }
}
