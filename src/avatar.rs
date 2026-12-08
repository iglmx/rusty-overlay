//! Descarga, decodificación y escalado de avatares.
//!
//! Cada avatar se decodifica y se recorta en círculo **una sola vez**; el renderizador reutiliza
//! la textura en cada repintado. Los píxeles se guardan premultiplicados para poder mezclarlos
//! directamente sobre el búfer de Wayland.

use std::io::{Cursor, Read};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{bail, Context, Result};
use calloop::channel::Sender;
use tokio::sync::{mpsc::UnboundedReceiver, Semaphore};

use crate::discord::AppEvent;

const MAX_DOWNLOAD_BYTES: u64 = 8 * 1024 * 1024;
const MAX_SOURCE_SIDE: u32 = 4096;

/// Clave de caché de una textura concreta.
///
/// `source` es la URL (o `"initials"`) para invalidar la caché si el usuario cambia de avatar.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct AvatarKey {
    pub user_id: String,
    pub source: String,
    pub px: u32,
}

impl AvatarKey {
    pub fn new(user_id: &str, source: Option<&str>, px: u32) -> Self {
        Self {
            user_id: user_id.to_owned(),
            source: source.unwrap_or("initials").to_owned(),
            px,
        }
    }
}

#[derive(Debug, Clone)]
pub struct AvatarRequest {
    pub key: AvatarKey,
    pub url: String,
    pub px: u32,
}

/// Avatar ya recortado en círculo y escalado a `px × px`.
#[derive(Clone)]
pub struct AvatarImage {
    pub width: u32,
    pub height: u32,
    /// RGBA premultiplicado, `width * height * 4` bytes.
    pub pixels: Vec<u8>,
}

impl std::fmt::Debug for AvatarImage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AvatarImage")
            .field("width", &self.width)
            .field("height", &self.height)
            .finish_non_exhaustive()
    }
}

/// Worker asíncrono de avatares. Limita la descarga concurrente para no saturar la red.
pub async fn run(
    mut requests: UnboundedReceiver<AvatarRequest>,
    events: Sender<AppEvent>,
    timeout: Duration,
) {
    let semaphore = Arc::new(Semaphore::new(4));

    while let Some(request) = requests.recv().await {
        let Ok(permit) = semaphore.clone().acquire_owned().await else {
            break;
        };
        let events = events.clone();
        tokio::spawn(async move {
            let key = request.key.clone();
            let result = tokio::task::spawn_blocking(move || fetch_avatar(&request, timeout)).await;
            drop(permit);

            match result {
                Ok(Ok(image)) => {
                    let _ = events.send(AppEvent::AvatarReady {
                        key,
                        image: Arc::new(image),
                    });
                }
                Ok(Err(error)) => {
                    log::debug!("no se pudo cargar el avatar {}: {error:#}", key.user_id);
                    let _ = events.send(AppEvent::AvatarFailed {
                        key,
                        reason: format!("{error:#}"),
                    });
                }
                Err(error) => {
                    log::warn!("la tarea de avatar falló: {error}");
                    let _ = events.send(AppEvent::AvatarFailed {
                        key,
                        reason: format!("tarea de avatar cancelada: {error}"),
                    });
                }
            }
        });
    }
}

fn fetch_avatar(request: &AvatarRequest, timeout: Duration) -> Result<AvatarImage> {
    let agent = ureq::AgentBuilder::new()
        .timeout(timeout)
        .user_agent(concat!("discord-overlay-rs/", env!("CARGO_PKG_VERSION")))
        .build();
    let response = agent
        .get(&request.url)
        .call()
        .with_context(|| format!("GET {}", request.url))?;
    let mut bytes = Vec::new();
    response
        .into_reader()
        .take(MAX_DOWNLOAD_BYTES + 1)
        .read_to_end(&mut bytes)
        .context("error leyendo el avatar")?;
    if bytes.len() as u64 > MAX_DOWNLOAD_BYTES {
        bail!("el avatar supera el límite de descarga");
    }
    prepare_avatar(&bytes, request.px)
}

/// Decodifica un PNG y lo deja listo para dibujar.
pub fn prepare_avatar(png_bytes: &[u8], px: u32) -> Result<AvatarImage> {
    let (width, height, rgba) = decode_png(png_bytes)?;
    if px == 0 {
        bail!("tamaño de avatar inválido");
    }
    let pixels = scale_crop_circle(&rgba, width, height, px);
    Ok(AvatarImage {
        width: px,
        height: px,
        pixels,
    })
}

fn decode_png(bytes: &[u8]) -> Result<(u32, u32, Vec<u8>)> {
    let mut decoder = png::Decoder::new(Cursor::new(bytes));
    decoder.set_transformations(
        png::Transformations::EXPAND | png::Transformations::STRIP_16 | png::Transformations::ALPHA,
    );
    let mut reader = decoder.read_info().context("PNG de avatar inválido")?;
    let mut buffer = vec![0_u8; reader.output_buffer_size()];
    let info = reader
        .next_frame(&mut buffer)
        .context("no se pudo decodificar el PNG del avatar")?;
    buffer.truncate(info.buffer_size());

    if info.width == 0
        || info.height == 0
        || info.width > MAX_SOURCE_SIDE
        || info.height > MAX_SOURCE_SIDE
    {
        bail!(
            "dimensiones de avatar fuera de rango: {}x{}",
            info.width,
            info.height
        );
    }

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
        other => bail!("formato de color PNG no soportado: {other:?}"),
    };

    Ok((info.width, info.height, rgba))
}

/// Recorta el centro cuadrado, escala con interpolación bilineal y aplica una máscara circular.
fn scale_crop_circle(src: &[u8], width: u32, height: u32, px: u32) -> Vec<u8> {
    let side = width.min(height);
    let offset_x = (width - side) / 2;
    let offset_y = (height - side) / 2;

    let mut scaled = vec![0_u8; (px as usize) * (px as usize) * 4];
    if side == 1 {
        let index = ((offset_y * width + offset_x) * 4) as usize;
        for pixel in scaled.chunks_exact_mut(4) {
            pixel.copy_from_slice(&src[index..index + 4]);
        }
    } else {
        for y in 0..px {
            let source_y =
                ((y as f32 + 0.5) * side as f32 / px as f32 - 0.5).clamp(0.0, side as f32 - 1.0);
            let y0 = source_y.floor() as u32;
            let y1 = (y0 + 1).min(side - 1);
            let wy = source_y - y0 as f32;

            for x in 0..px {
                let source_x = ((x as f32 + 0.5) * side as f32 / px as f32 - 0.5)
                    .clamp(0.0, side as f32 - 1.0);
                let x0 = source_x.floor() as u32;
                let x1 = (x0 + 1).min(side - 1);
                let wx = source_x - x0 as f32;

                let sample = |sx: u32, sy: u32| -> [f32; 4] {
                    let index = (((sy + offset_y) * width + sx + offset_x) * 4) as usize;
                    [
                        f32::from(src[index]),
                        f32::from(src[index + 1]),
                        f32::from(src[index + 2]),
                        f32::from(src[index + 3]),
                    ]
                };
                let p00 = sample(x0, y0);
                let p10 = sample(x1, y0);
                let p01 = sample(x0, y1);
                let p11 = sample(x1, y1);

                let mut pixel = [0_u8; 4];
                for channel in 0..4 {
                    let top = p00[channel] * (1.0 - wx) + p10[channel] * wx;
                    let bottom = p01[channel] * (1.0 - wx) + p11[channel] * wx;
                    pixel[channel] = (top * (1.0 - wy) + bottom * wy).round() as u8;
                }
                let index = ((y * px + x) * 4) as usize;
                scaled[index..index + 4].copy_from_slice(&pixel);
            }
        }
    }

    // Máscara circular con 1 px de antialiasing y premultiplicado.
    let center = (px as f32 - 1.0) / 2.0;
    let radius = px as f32 / 2.0 - 0.5;
    for y in 0..px {
        for x in 0..px {
            let dx = x as f32 - center;
            let dy = y as f32 - center;
            let distance = (dx * dx + dy * dy).sqrt();
            let coverage = (radius - distance + 0.5).clamp(0.0, 1.0);
            let index = ((y * px + x) * 4) as usize;
            let alpha = (f32::from(scaled[index + 3]) * coverage).round() as u8;
            let red = premultiply(scaled[index], alpha);
            let green = premultiply(scaled[index + 1], alpha);
            let blue = premultiply(scaled[index + 2], alpha);
            scaled[index..index + 4].copy_from_slice(&[red, green, blue, alpha]);
        }
    }

    scaled
}

fn premultiply(channel: u8, alpha: u8) -> u8 {
    ((u32::from(channel) * u32::from(alpha) + 127) / 255) as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    fn encode_png(width: u32, height: u32, pixels: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut out, width, height);
            encoder.set_color(png::ColorType::Rgba);
            encoder.set_depth(png::BitDepth::Eight);
            let mut writer = encoder.write_header().unwrap();
            writer.write_image_data(pixels).unwrap();
        }
        out
    }

    #[test]
    fn decodes_scales_and_masks_avatar() {
        let (width, height) = (4_u32, 4_u32);
        let mut source = vec![0_u8; (width * height * 4) as usize];
        for pixel in source.chunks_exact_mut(4) {
            pixel.copy_from_slice(&[255, 0, 0, 255]);
        }
        let png = encode_png(width, height, &source);

        let avatar = prepare_avatar(&png, 16).unwrap();
        assert_eq!(avatar.width, 16);
        assert_eq!(avatar.height, 16);
        assert_eq!(avatar.pixels.len(), 16 * 16 * 4);

        // Centro opaco y rojo premultiplicado.
        let center = ((8 * 16 + 8) * 4) as usize;
        assert_eq!(&avatar.pixels[center..center + 4], &[255, 0, 0, 255]);

        // Esquinas fuera del círculo: completamente transparentes.
        assert_eq!(avatar.pixels[3], 0);
        let last = avatar.pixels.len() - 1;
        assert_eq!(avatar.pixels[last], 0);
    }

    #[test]
    fn keeps_solid_color_when_scaling() {
        let source = [0_u8, 255, 0, 255].repeat(9);
        let pixels = scale_crop_circle(&source, 3, 3, 8);
        let center = ((4 * 8 + 4) * 4) as usize;
        assert_eq!(&pixels[center..center + 4], &[0, 255, 0, 255]);
    }

    #[test]
    fn rejects_invalid_png_and_zero_size() {
        assert!(prepare_avatar(b"not png", 16).is_err());
        let png = encode_png(1, 1, &[0, 0, 0, 255]);
        assert!(prepare_avatar(&png, 0).is_err());
    }

    #[test]
    fn crops_non_square_source_from_the_center() {
        // 3x1: píxel central verde, extremos rojos. Al recortar el cuadrado central debe
        // quedar verde.
        let source = [255, 0, 0, 255, 0, 255, 0, 255, 255, 0, 0, 255];
        let pixels = scale_crop_circle(&source, 3, 1, 4);
        let center = ((2 * 4 + 2) * 4) as usize;
        assert_eq!(&pixels[center..center + 4], &[0, 255, 0, 255]);
    }

    #[test]
    fn avatar_keys_distinguish_source_and_size() {
        let a = AvatarKey::new("1", Some("url"), 48);
        let b = AvatarKey::new("1", Some("url"), 96);
        let c = AvatarKey::new("1", None, 48);
        assert_ne!(a, b);
        assert_ne!(a, c);
        assert_eq!(a, AvatarKey::new("1", Some("url"), 48));
    }
}
