//! Renderizado bajo demanda con `tiny-skia` sobre un búfer SHM de Wayland.
//!
//! No hay bucle de frames: `render` solo se llama cuando cambia el snapshot de voz, cuando
//! llega un avatar o cuando el compositor cambia el tamaño/la escala de la superficie.

use std::collections::HashMap;
use std::f32::consts::PI;
use std::path::Path as FsPath;
use std::sync::Arc;

use anyhow::{Context, Result};
use fontdue::{Font, FontSettings};
use tiny_skia::{
    Color as SkiaColor, FillRule, LineCap, LineJoin, Paint, Path, PathBuilder, Pixmap, Rect,
    Stroke, Transform,
};

use crate::avatar::{AvatarImage, AvatarKey};
use crate::config::{discover_font, Direction, OverlayConfig, Rgba};
use crate::discord::Participant;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Idle,
    Speaking,
    Muted,
    Deafened,
}

/// Prioridad visual: ensordecido > muteado > hablando > inactivo.
pub fn status_of(participant: &Participant) -> Status {
    if participant.deaf {
        Status::Deafened
    } else if participant.mute {
        Status::Muted
    } else if participant.speaking {
        Status::Speaking
    } else {
        Status::Idle
    }
}

impl Status {
    pub fn color(self, state: &crate::config::StateConfig) -> Rgba {
        match self {
            Self::Idle => state.idle,
            Self::Speaking => state.speaking,
            Self::Muted => state.muted,
            Self::Deafened => state.deafened,
        }
    }

    pub fn is_active(self) -> bool {
        !matches!(self, Self::Idle)
    }
}

#[derive(Debug, Clone)]
pub struct Row {
    pub participant_index: usize,
    pub x: u32,
    pub y: u32,
    pub name: String,
}

#[derive(Debug, Clone)]
pub struct Layout {
    /// Tamaño en coordenadas lógicas de la superficie (lo que pide layer-shell).
    pub surface: (u32, u32),
    /// Tamaño real del búfer en píxeles (`surface * scale`).
    pub pixmap: (u32, u32),
    pub avatar_px: u32,
    pub padding_px: u32,
    pub name_gap_px: u32,
    pub font_px: f32,
    pub ring_px: f32,
    pub scale: u32,
    pub rows: Vec<Row>,
}

impl Layout {
    pub fn is_visible(&self) -> bool {
        !self.rows.is_empty() && self.surface.0 > 0 && self.surface.1 > 0
    }
}

struct Glyph {
    width: usize,
    height: usize,
    xmin: i32,
    ymin: i32,
    advance: f32,
    bitmap: Vec<u8>,
}

pub struct Renderer {
    font: Font,
    glyphs: HashMap<(char, u32), Glyph>,
}

impl Renderer {
    pub fn new(font_path: Option<&FsPath>) -> Result<Self> {
        let path = match font_path {
            Some(path) => path.to_path_buf(),
            None => discover_font()?,
        };
        let bytes = std::fs::read(&path)
            .with_context(|| format!("no se pudo leer la fuente {}", path.display()))?;
        let font = Font::from_bytes(bytes, FontSettings::default())
            .map_err(|error| anyhow::anyhow!("fuente inválida {}: {error}", path.display()))?;
        log::info!("fuente del overlay: {}", path.display());
        Ok(Self {
            font,
            glyphs: HashMap::new(),
        })
    }

    fn line_metrics(&self, px: f32) -> (f32, f32) {
        if let Some(metrics) = self.font.horizontal_line_metrics(px) {
            (metrics.ascent, metrics.descent)
        } else {
            (px * 0.8, -px * 0.2)
        }
    }

    fn text_width(&self, text: &str, px: f32) -> f32 {
        text.chars()
            .map(|character| self.font.metrics(character, px).advance_width)
            .sum()
    }

    fn truncate_name(&self, name: &str, max_chars: usize) -> String {
        let count = name.chars().count();
        if count <= max_chars {
            return name.to_owned();
        }
        let mut truncated: String = name.chars().take(max_chars.saturating_sub(1)).collect();
        truncated.push('…');
        truncated
    }

    /// Calcula el tamaño de la superficie y la posición de cada fila.
    pub fn layout(
        &self,
        participants: &[Participant],
        config: &OverlayConfig,
        scale: u32,
    ) -> Layout {
        let scale = scale.max(1);
        let avatar_px = config.avatar_size * scale;
        let padding_px = config.padding * scale;
        let spacing_px = config.spacing * scale;
        let name_gap_px = config.name_gap * scale;
        let font_px = config.name_font_size * scale as f32;
        let ring_px = (config.ring_width.max(1) * scale) as f32;

        if participants.is_empty() {
            return Layout {
                surface: (0, 0),
                pixmap: (0, 0),
                avatar_px,
                padding_px,
                name_gap_px,
                font_px,
                ring_px,
                scale,
                rows: Vec::new(),
            };
        }

        let mut prepared = Vec::with_capacity(participants.len());
        for (index, participant) in participants.iter().enumerate() {
            let name = if config.show_names {
                self.truncate_name(&participant.display_name, config.max_name_chars)
            } else {
                String::new()
            };
            let text_px = if config.show_names {
                self.text_width(&name, font_px).ceil() as u32
            } else {
                0
            };
            let row_width = avatar_px
                + if config.show_names {
                    name_gap_px + text_px
                } else {
                    0
                };
            prepared.push((index, name, row_width));
        }

        let (mut panel_width, mut panel_height, mut rows) = match config.direction {
            Direction::Vertical => {
                let max_width = prepared
                    .iter()
                    .map(|(_, _, width)| *width)
                    .max()
                    .unwrap_or(avatar_px);
                let height = avatar_px * prepared.len() as u32
                    + spacing_px * prepared.len().saturating_sub(1) as u32;
                let mut rows = Vec::with_capacity(prepared.len());
                let mut y = padding_px;
                for (index, name, _) in prepared {
                    rows.push(Row {
                        participant_index: index,
                        x: padding_px,
                        y,
                        name,
                    });
                    y += avatar_px + spacing_px;
                }
                (max_width, height, rows)
            }
            Direction::Horizontal => {
                let max_height = avatar_px;
                let width = prepared
                    .iter()
                    .map(|(_, _, row_width)| *row_width)
                    .sum::<u32>()
                    + spacing_px * prepared.len().saturating_sub(1) as u32;
                let mut rows = Vec::with_capacity(prepared.len());
                let mut x = padding_px;
                for (index, name, row_width) in prepared {
                    rows.push(Row {
                        participant_index: index,
                        x,
                        y: padding_px,
                        name,
                    });
                    x += row_width + spacing_px;
                }
                (width, max_height, rows)
            }
        };

        panel_width += padding_px * 2;
        panel_height += padding_px * 2;

        // Dimensiones lógicas con redondeo hacia arriba para que el contenido quepa.
        let surface = (
            panel_width.div_ceil(scale).max(1),
            panel_height.div_ceil(scale).max(1),
        );
        // Protección contra configuraciones absurdas (fuente gigante, 64 participantes...).
        let surface = (surface.0.min(16_384), surface.1.min(16_384));

        rows.shrink_to_fit();

        Layout {
            surface,
            pixmap: (surface.0 * scale, surface.1 * scale),
            avatar_px,
            padding_px,
            name_gap_px,
            font_px,
            ring_px,
            scale,
            rows,
        }
    }

    /// Dibuja el overlay completo. Devuelve `None` si no hay nada que mostrar.
    pub fn render(
        &mut self,
        participants: &[Participant],
        avatars: &HashMap<AvatarKey, Arc<AvatarImage>>,
        config: &OverlayConfig,
        state: &crate::config::StateConfig,
        layout: &Layout,
    ) -> Option<Pixmap> {
        if !layout.is_visible() {
            return None;
        }
        let mut pixmap = Pixmap::new(layout.pixmap.0, layout.pixmap.1)?;
        pixmap.fill(SkiaColor::TRANSPARENT);

        let radius = (config.corner_radius * layout.scale) as f32;
        if let Some(path) = rounded_rect_path(
            0.0,
            0.0,
            layout.pixmap.0 as f32,
            layout.pixmap.1 as f32,
            radius,
        ) {
            if config.background.a > 0 {
                fill_path(
                    &mut pixmap,
                    &path,
                    config.background.to_tiny_skia(),
                    FillRule::Winding,
                );
            }
            if config.border_width > 0 && config.border_color.a > 0 {
                let width = (config.border_width * layout.scale) as f32;
                stroke_path(
                    &mut pixmap,
                    &path,
                    config.border_color.to_tiny_skia(),
                    width,
                );
            }
        }

        for row in &layout.rows {
            let Some(participant) = participants.get(row.participant_index) else {
                continue;
            };
            let status = status_of(participant);
            let opacity = if status.is_active() {
                1.0
            } else {
                config.inactive_opacity
            };
            let avatar_key = AvatarKey::new(
                &participant.user_id,
                participant.avatar_url.as_deref(),
                layout.avatar_px,
            );

            match avatars.get(&avatar_key) {
                Some(avatar) if avatar.width == layout.avatar_px => {
                    blit_avatar(&mut pixmap, avatar, row.x as i32, row.y as i32, opacity);
                }
                _ => {
                    self.draw_initials(&mut pixmap, participant, row, layout, opacity);
                }
            }

            let color = status.color(state);
            draw_ring(
                &mut pixmap,
                row.x as f32 + layout.avatar_px as f32 / 2.0,
                row.y as f32 + layout.avatar_px as f32 / 2.0,
                layout.avatar_px as f32 / 2.0 - layout.ring_px / 2.0,
                layout.ring_px,
                color,
                opacity,
            );

            if config.show_badges && matches!(status, Status::Muted | Status::Deafened) {
                draw_badge(&mut pixmap, row, layout, status, color, config.background);
            }

            if config.show_names && !row.name.is_empty() {
                let (ascent, descent) = self.line_metrics(layout.font_px);
                let baseline =
                    row.y as f32 + layout.avatar_px as f32 / 2.0 + (ascent + descent) / 2.0;
                self.draw_text(
                    &mut pixmap,
                    &row.name,
                    (row.x + layout.avatar_px + layout.name_gap_px) as f32,
                    baseline,
                    layout.font_px,
                    config.name_color.scale_alpha(opacity),
                );
            }
        }

        Some(pixmap)
    }

    fn draw_initials(
        &mut self,
        pixmap: &mut Pixmap,
        participant: &Participant,
        row: &Row,
        layout: &Layout,
        opacity: f32,
    ) {
        let size = layout.avatar_px as f32;
        let center_x = row.x as f32 + size / 2.0;
        let center_y = row.y as f32 + size / 2.0;
        let color = color_for_user(&participant.user_id);
        if let Some(path) = PathBuilder::from_circle(center_x, center_y, size / 2.0 - 0.5) {
            fill_path(
                pixmap,
                &path,
                color.to_tiny_skia_with_alpha(opacity),
                FillRule::Winding,
            );
        }

        let initial = participant
            .display_name
            .chars()
            .find(|character| character.is_alphanumeric())
            .unwrap_or('?')
            .to_uppercase()
            .next()
            .unwrap_or('?');
        let font_px = (size * 0.42).max(8.0);
        let text = initial.to_string();
        let width = self.text_width(&text, font_px);
        let (ascent, descent) = self.line_metrics(font_px);
        let baseline = center_y + (ascent + descent) / 2.0;
        self.draw_text(
            pixmap,
            &text,
            center_x - width / 2.0,
            baseline,
            font_px,
            Rgba::new(255, 255, 255, 255).scale_alpha(opacity),
        );
    }

    fn draw_text(
        &mut self,
        pixmap: &mut Pixmap,
        text: &str,
        x: f32,
        baseline: f32,
        px: f32,
        color: Rgba,
    ) -> f32 {
        if px <= 0.0 || color.a == 0 {
            return 0.0;
        }
        let px_key = px.round().max(1.0) as u32;
        let mut pen_x = x;
        for character in text.chars() {
            let key = (character, px_key);
            if !self.glyphs.contains_key(&key) {
                let (metrics, bitmap) = self.font.rasterize(character, px_key as f32);
                self.glyphs.insert(
                    key,
                    Glyph {
                        width: metrics.width,
                        height: metrics.height,
                        xmin: metrics.xmin,
                        ymin: metrics.ymin,
                        advance: metrics.advance_width,
                        bitmap,
                    },
                );
            }

            let Some(glyph) = self.glyphs.get(&key) else {
                continue;
            };
            let glyph_x = (pen_x + glyph.xmin as f32).round() as i32;
            let glyph_y = (baseline - glyph.ymin as f32 - glyph.height as f32).round() as i32;
            blend_glyph(pixmap, glyph, glyph_x, glyph_y, color);
            pen_x += glyph.advance;
        }
        pen_x - x
    }
}

fn color_for_user(user_id: &str) -> Rgba {
    const PALETTE: &[Rgba] = &[
        Rgba::new(88, 101, 242, 255),
        Rgba::new(235, 69, 158, 255),
        Rgba::new(87, 242, 135, 255),
        Rgba::new(254, 231, 92, 255),
        Rgba::new(237, 66, 69, 255),
        Rgba::new(0, 176, 244, 255),
        Rgba::new(155, 89, 182, 255),
        Rgba::new(230, 126, 34, 255),
    ];
    let mut hash = 2_166_136_261_u32;
    for byte in user_id.bytes() {
        hash ^= u32::from(byte);
        hash = hash.wrapping_mul(16_777_619);
    }
    PALETTE[hash as usize % PALETTE.len()]
}

fn fill_path(pixmap: &mut Pixmap, path: &Path, color: tiny_skia::Color, rule: FillRule) {
    let mut paint = Paint::default();
    paint.set_color(color);
    pixmap.fill_path(path, &paint, rule, Transform::identity(), None);
}

fn stroke_path(pixmap: &mut Pixmap, path: &Path, color: tiny_skia::Color, width: f32) {
    let mut paint = Paint::default();
    paint.set_color(color);
    let stroke = Stroke {
        width,
        line_cap: LineCap::Round,
        line_join: LineJoin::Round,
        ..Stroke::default()
    };
    pixmap.stroke_path(path, &paint, &stroke, Transform::identity(), None);
}

fn draw_ring(
    pixmap: &mut Pixmap,
    center_x: f32,
    center_y: f32,
    radius: f32,
    width: f32,
    color: Rgba,
    opacity: f32,
) {
    if radius <= 0.0 || width <= 0.0 {
        return;
    }
    if let Some(path) = PathBuilder::from_circle(center_x, center_y, radius) {
        stroke_path(pixmap, &path, color.to_tiny_skia_with_alpha(opacity), width);
    }
}

fn draw_badge(
    pixmap: &mut Pixmap,
    row: &Row,
    layout: &Layout,
    status: Status,
    color: Rgba,
    background: Rgba,
) {
    let avatar = layout.avatar_px as f32;
    let center_x = row.x as f32 + avatar * 0.80;
    let center_y = row.y as f32 + avatar * 0.80;
    let radius = (avatar * 0.21).max(5.0);

    // Aro del color del panel para separar la insignia del avatar.
    if let Some(path) = PathBuilder::from_circle(center_x, center_y, radius + 1.5) {
        fill_path(
            pixmap,
            &path,
            background.to_tiny_skia_with_alpha(0.95),
            FillRule::Winding,
        );
    }
    if let Some(path) = PathBuilder::from_circle(center_x, center_y, radius) {
        fill_path(pixmap, &path, color.to_tiny_skia(), FillRule::Winding);
    }

    let unit = radius * 2.0;
    let white = SkiaColor::from_rgba8(255, 255, 255, 255);
    match status {
        Status::Muted => draw_mic_icon(pixmap, center_x, center_y, unit, white, color),
        Status::Deafened => draw_headphone_icon(pixmap, center_x, center_y, unit, white, color),
        _ => {}
    }
}

fn draw_mic_icon(
    pixmap: &mut Pixmap,
    cx: f32,
    cy: f32,
    unit: f32,
    color: SkiaColor,
    knockout: Rgba,
) {
    if let Some(path) = rounded_rect_path(
        cx - unit * 0.11,
        cy - unit * 0.29,
        unit * 0.22,
        unit * 0.36,
        unit * 0.11,
    ) {
        fill_path(pixmap, &path, color, FillRule::Winding);
    }

    let mut builder = PathBuilder::new();
    arc(&mut builder, cx, cy - unit * 0.02, unit * 0.23, 0.0, PI);
    if let Some(path) = builder.finish() {
        stroke_path(pixmap, &path, color, unit * 0.07);
    }

    let mut stand = PathBuilder::new();
    stand.move_to(cx, cy + unit * 0.21);
    stand.line_to(cx, cy + unit * 0.32);
    stand.move_to(cx - unit * 0.10, cy + unit * 0.32);
    stand.line_to(cx + unit * 0.10, cy + unit * 0.32);
    if let Some(path) = stand.finish() {
        stroke_path(pixmap, &path, color, unit * 0.07);
    }

    slash(pixmap, cx, cy, unit, knockout);
}

fn draw_headphone_icon(
    pixmap: &mut Pixmap,
    cx: f32,
    cy: f32,
    unit: f32,
    color: SkiaColor,
    knockout: Rgba,
) {
    let mut builder = PathBuilder::new();
    arc(
        &mut builder,
        cx,
        cy + unit * 0.04,
        unit * 0.29,
        PI,
        2.0 * PI,
    );
    if let Some(path) = builder.finish() {
        stroke_path(pixmap, &path, color, unit * 0.09);
    }

    for side in [-1.0_f32, 1.0] {
        if let Some(path) = rounded_rect_path(
            cx + side * unit * 0.29 - unit * 0.075,
            cy - unit * 0.01,
            unit * 0.15,
            unit * 0.25,
            unit * 0.07,
        ) {
            fill_path(pixmap, &path, color, FillRule::Winding);
        }
    }

    slash(pixmap, cx, cy, unit, knockout);
}

fn slash(pixmap: &mut Pixmap, cx: f32, cy: f32, unit: f32, knockout: Rgba) {
    let mut builder = PathBuilder::new();
    builder.move_to(cx - unit * 0.34, cy - unit * 0.34);
    builder.line_to(cx + unit * 0.34, cy + unit * 0.34);
    if let Some(path) = builder.finish() {
        // El trazo usa el color de la insignia para "cortar" el icono blanco.
        stroke_path(pixmap, &path, knockout.to_tiny_skia(), unit * 0.16);
    }
}

/// Añade un arco circular al path actual. `start` y `end` en radianes, Y hacia abajo.
fn arc(builder: &mut PathBuilder, cx: f32, cy: f32, radius: f32, start: f32, end: f32) {
    let delta = end - start;
    if delta.abs() < 1e-4 {
        return;
    }
    let segments = (delta.abs() / (PI / 2.0)).ceil() as usize;
    let step = delta / segments as f32;

    let start_x = cx + radius * start.cos();
    let start_y = cy + radius * start.sin();
    builder.move_to(start_x, start_y);

    let mut angle = start;
    for _ in 0..segments {
        let next = angle + step;
        let k = 4.0 / 3.0 * (step / 4.0).tan();
        let (sin_a, cos_a) = angle.sin_cos();
        let (sin_b, cos_b) = next.sin_cos();
        let p0x = cx + radius * cos_a;
        let p0y = cy + radius * sin_a;
        let p3x = cx + radius * cos_b;
        let p3y = cy + radius * sin_b;
        let c1x = p0x - k * radius * sin_a;
        let c1y = p0y + k * radius * cos_a;
        let c2x = p3x + k * radius * sin_b;
        let c2y = p3y - k * radius * cos_b;
        builder.cubic_to(c1x, c1y, c2x, c2y, p3x, p3y);
        angle = next;
    }
}

pub fn rounded_rect_path(x: f32, y: f32, width: f32, height: f32, radius: f32) -> Option<Path> {
    if width <= 0.0 || height <= 0.0 {
        return None;
    }
    let radius = radius.max(0.0).min(width / 2.0).min(height / 2.0);
    if radius < 0.5 {
        return Rect::from_xywh(x, y, width, height).map(PathBuilder::from_rect);
    }

    let mut builder = PathBuilder::new();
    builder.move_to(x + radius, y);
    builder.line_to(x + width - radius, y);
    builder.quad_to(x + width, y, x + width, y + radius);
    builder.line_to(x + width, y + height - radius);
    builder.quad_to(x + width, y + height, x + width - radius, y + height);
    builder.line_to(x + radius, y + height);
    builder.quad_to(x, y + height, x, y + height - radius);
    builder.line_to(x, y + radius);
    builder.quad_to(x, y, x + radius, y);
    builder.close();
    builder.finish()
}

fn blend_glyph(pixmap: &mut Pixmap, glyph: &Glyph, x: i32, y: i32, color: Rgba) {
    if glyph.width == 0 || glyph.height == 0 {
        return;
    }
    let width = pixmap.width() as i32;
    let height = pixmap.height() as i32;
    let data = pixmap.data_mut();
    let color_alpha = f32::from(color.a) / 255.0;
    let red = f32::from(color.r);
    let green = f32::from(color.g);
    let blue = f32::from(color.b);

    for row in 0..glyph.height {
        let py = y + row as i32;
        if py < 0 || py >= height {
            continue;
        }
        for column in 0..glyph.width {
            let px = x + column as i32;
            if px < 0 || px >= width {
                continue;
            }
            let coverage = f32::from(glyph.bitmap[row * glyph.width + column]) / 255.0;
            let alpha = coverage * color_alpha;
            if alpha <= 0.0 {
                continue;
            }
            let index = ((py * width + px) * 4) as usize;
            let inverse = 1.0 - alpha;
            data[index] = (red * alpha + f32::from(data[index]) * inverse)
                .round()
                .clamp(0.0, 255.0) as u8;
            data[index + 1] = (green * alpha + f32::from(data[index + 1]) * inverse)
                .round()
                .clamp(0.0, 255.0) as u8;
            data[index + 2] = (blue * alpha + f32::from(data[index + 2]) * inverse)
                .round()
                .clamp(0.0, 255.0) as u8;
            data[index + 3] = ((alpha * 255.0 + f32::from(data[index + 3]) * inverse)
                .round()
                .clamp(0.0, 255.0)) as u8;
        }
    }
}

fn blit_avatar(pixmap: &mut Pixmap, avatar: &AvatarImage, x: i32, y: i32, opacity: f32) {
    let width = pixmap.width() as i32;
    let height = pixmap.height() as i32;
    let data = pixmap.data_mut();
    let avatar_w = avatar.width as i32;
    let avatar_h = avatar.height as i32;
    let opacity = opacity.clamp(0.0, 1.0);

    for row in 0..avatar_h {
        let py = y + row;
        if py < 0 || py >= height {
            continue;
        }
        for column in 0..avatar_w {
            let px = x + column;
            if px < 0 || px >= width {
                continue;
            }
            let source = ((row * avatar_w + column) * 4) as usize;
            let src_alpha = f32::from(avatar.pixels[source + 3]) / 255.0 * opacity;
            if src_alpha <= 0.0 {
                continue;
            }
            let target = ((py * width + px) * 4) as usize;
            let inverse = 1.0 - src_alpha;
            for channel in 0..3 {
                let src = f32::from(avatar.pixels[source + channel]) * opacity;
                data[target + channel] = (src + f32::from(data[target + channel]) * inverse)
                    .round()
                    .clamp(0.0, 255.0) as u8;
            }
            data[target + 3] = ((src_alpha * 255.0 + f32::from(data[target + 3]) * inverse)
                .round()
                .clamp(0.0, 255.0)) as u8;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::StateConfig;
    use std::collections::HashMap;

    fn participant(id: &str, name: &str, speaking: bool) -> Participant {
        Participant {
            user_id: id.to_owned(),
            display_name: name.to_owned(),
            avatar_url: None,
            mute: false,
            deaf: false,
            speaking,
        }
    }

    fn renderer() -> Option<Renderer> {
        Renderer::new(None).ok()
    }

    #[test]
    fn status_priority_is_deafened_muted_speaking_idle() {
        let mut p = participant("1", "A", false);
        assert_eq!(status_of(&p), Status::Idle);
        p.speaking = true;
        assert_eq!(status_of(&p), Status::Speaking);
        p.mute = true;
        assert_eq!(status_of(&p), Status::Muted);
        p.deaf = true;
        assert_eq!(status_of(&p), Status::Deafened);
    }

    #[test]
    fn vertical_layout_stacks_rows() {
        let Some(renderer) = renderer() else {
            return;
        };
        let config = OverlayConfig::default();
        let participants = [
            participant("1", "Ana", false),
            participant("2", "Beto", true),
        ];
        let layout = renderer.layout(&participants, &config, 1);
        assert_eq!(layout.rows.len(), 2);
        assert!(layout.surface.0 >= config.padding * 2 + config.avatar_size);
        assert!(layout.rows[1].y > layout.rows[0].y);
        assert!(layout.surface.1 >= config.padding * 2 + config.avatar_size * 2);
    }

    #[test]
    fn horizontal_layout_places_rows_side_by_side() {
        let Some(renderer) = renderer() else {
            return;
        };
        let config = OverlayConfig {
            direction: Direction::Horizontal,
            ..OverlayConfig::default()
        };
        let participants = [
            participant("1", "Ana", false),
            participant("2", "Beto", true),
        ];
        let layout = renderer.layout(&participants, &config, 2);
        assert_eq!(layout.rows.len(), 2);
        assert!(layout.rows[1].x > layout.rows[0].x);
        assert_eq!(layout.rows[0].y, layout.rows[1].y);
        assert_eq!(layout.surface.0 * 2, layout.pixmap.0);
    }

    #[test]
    fn empty_layout_is_not_visible() {
        let Some(renderer) = renderer() else {
            return;
        };
        let layout = renderer.layout(&[], &OverlayConfig::default(), 1);
        assert!(!layout.is_visible());
        assert_eq!(layout.surface, (0, 0));
    }

    #[test]
    fn renders_panel_and_rows() {
        let Some(mut renderer) = renderer() else {
            return;
        };
        let config = OverlayConfig::default();
        let state = StateConfig::default();
        let participants = [
            participant("1", "Ana", false),
            participant("2", "Beto", true),
        ];
        let layout = renderer.layout(&participants, &config, 2);
        let pixmap = renderer
            .render(&participants, &HashMap::new(), &config, &state, &layout)
            .unwrap();
        assert_eq!(pixmap.width(), layout.pixmap.0);
        assert_eq!(pixmap.height(), layout.pixmap.1);
        // El fondo del panel es oscuro y opaco en el centro.
        let center = pixmap
            .pixel(layout.pixmap.0 / 2, layout.pixmap.1 / 2)
            .unwrap();
        assert!(center.alpha() > 100);
        // La esquina exterior está fuera del radio redondeado.
        assert_eq!(pixmap.pixel(0, 0).unwrap().alpha(), 0);
    }

    #[test]
    fn avatar_pixels_are_composited() {
        let Some(mut renderer) = renderer() else {
            return;
        };
        let config = OverlayConfig::default();
        let state = StateConfig::default();
        let participants = [participant("1", "Ana", true)];
        let layout = renderer.layout(&participants, &config, 1);
        let key = AvatarKey::new("1", None, layout.avatar_px);
        let avatar = AvatarImage {
            width: layout.avatar_px,
            height: layout.avatar_px,
            pixels: [255_u8, 0, 0, 255].repeat((layout.avatar_px * layout.avatar_px) as usize),
        };
        let mut avatars = HashMap::new();
        avatars.insert(key, Arc::new(avatar));
        let pixmap = renderer
            .render(&participants, &avatars, &config, &state, &layout)
            .unwrap();
        let center = pixmap
            .pixel(
                layout.rows[0].x + layout.avatar_px / 2,
                layout.rows[0].y + layout.avatar_px / 2,
            )
            .unwrap();
        assert!(center.red() > 200);
        assert!(center.green() < 40);
    }
}
