//! Ventana de configuración del overlay (eframe/egui).
//!
//! Se abre con `discord-overlay-rs --configure`. Vive en el mismo ejecutable para
//! que la instalación sea un único binario; egui solo se inicializa en este modo.

use std::io::Cursor;
use std::path::PathBuf;
use std::sync::Arc;

use anyhow::{Context, Result};
use eframe::egui::{self, Align, Align2, Color32, FontId, Layout, RichText, Sense, Stroke, Vec2};

use crate::config::{Anchor, Config, Direction, Rgba, STREAMKIT_CLIENT_ID};
use crate::control;

/// Abre la ventana de configuración y bloquea hasta que se cierra.
pub fn run(path: PathBuf) -> Result<()> {
    let (config, status) = if !path.exists() {
        let mut config = Config::default();
        config.sanitize();
        (
            config,
            Status::info(format!(
                "{} aún no existe; se creará al guardar.",
                path.display()
            )),
        )
    } else {
        match Config::load(&path) {
            Ok(config) => (config, Status::info("Configuración cargada.")),
            Err(error) => {
                let mut config = Config::default();
                config.sanitize();
                (
                    config,
                    Status::error(format!(
                        "No se pudo leer {}: {error:#}\nSe muestran valores por defecto.",
                        path.display()
                    )),
                )
            }
        }
    };

    let app_id = std::env::var("DISCORD_OVERLAY_APP_ID")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| "discord-overlay-settings".to_owned());
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Configurar Rusty Overlay")
            .with_app_id(app_id)
            .with_inner_size([760.0, 800.0])
            .with_min_inner_size([480.0, 520.0])
            .with_icon(app_icon()),
        ..Default::default()
    };

    eframe::run_native(
        "Configurar Rusty Overlay",
        options,
        Box::new(move |cc| Ok(Box::new(SettingsApp::new(cc, config, path, status)))),
    )
    .map_err(|error| anyhow::anyhow!("no se pudo abrir la ventana de configuración: {error}"))
}

struct SettingsApp {
    config: Config,
    path: PathBuf,
    status: Status,
    open_section: Section,
}

impl SettingsApp {
    fn new(
        cc: &eframe::CreationContext<'_>,
        config: Config,
        path: PathBuf,
        status: Status,
    ) -> Self {
        cc.egui_ctx.set_visuals(egui::Visuals::dark());
        Self {
            config,
            path,
            status,
            open_section: Section::Layout,
        }
    }

    fn save(&mut self) {
        self.config.sanitize();
        if let Err(error) = self.config.validate_client_id() {
            self.status = Status::error(format!("{error:#}"));
            return;
        }
        if let Some(font) = &self.config.overlay.font_path {
            if !font.is_file() {
                self.status = Status::error(format!(
                    "La fuente configurada no existe: {}",
                    font.display()
                ));
                return;
            }
        }
        match Config::save(&self.path, &self.config) {
            Ok(()) => match control::send("reload") {
                Ok(()) => {
                    self.status = Status::info(
                        "Guardado y aplicado al overlay. Los cambios de Discord \
                         (Application ID, socket o token) requieren reiniciar el overlay.",
                    );
                }
                Err(_) => {
                    self.status = Status::info(format!(
                        "Guardado en {}. El overlay no está abierto; se aplicará al iniciarlo.",
                        self.path.display()
                    ));
                }
            },
            Err(error) => {
                self.status = Status::error(format!("No se pudo guardar: {error:#}"));
            }
        }
    }

    fn reload(&mut self) {
        match Config::load(&self.path) {
            Ok(config) => {
                self.config = config;
                self.status = Status::info("Configuración recargada desde disco.");
            }
            Err(error) => {
                self.status = Status::error(format!("No se pudo recargar: {error:#}"));
            }
        }
    }

    fn reset(&mut self) {
        let mut config = Config::default();
        config.sanitize();
        self.config = config;
        self.status =
            Status::info("Valores por defecto restaurados; pulsa Guardar para aplicarlos.");
    }

    fn forget_token(&mut self) {
        let path = crate::discord::token_path(&self.config.discord);
        match std::fs::remove_file(&path) {
            Ok(()) => {
                self.status = Status::info(format!(
                    "Token borrado ({}). Reinicia el overlay para que pida autorización.",
                    path.display()
                ));
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                self.status = Status::info("No había ningún token cacheado.");
            }
            Err(error) => {
                self.status = Status::error(format!("No se pudo borrar el token: {error}"));
            }
        }
    }

    fn ui_sections(&mut self, ui: &mut egui::Ui) {
        for section in Section::ALL {
            let open = self.open_section == section;
            let response = section_header(ui, open, section.title());
            if response.clicked() {
                self.open_section = section;
            }

            if open {
                ui.add_space(4.0);
                ui.indent(section.id(), |ui| match section {
                    Section::Layout => self.ui_layout(ui),
                    Section::Text => self.ui_text(ui),
                    Section::Behavior => self.ui_behavior(ui),
                    Section::Colors => self.ui_colors(ui),
                    Section::Discord => self.ui_discord(ui),
                });
                ui.add_space(10.0);
            }
        }
    }

    fn ui_layout(&mut self, ui: &mut egui::Ui) {
        let overlay = &mut self.config.overlay;
        egui::Grid::new("layout_grid")
            .num_columns(2)
            .spacing([16.0, 8.0])
            .show(ui, |ui| {
                ui.label("Anclaje");
                egui::ComboBox::from_id_salt("anchor")
                    .selected_text(anchor_label(overlay.anchor))
                    .show_ui(ui, |ui| {
                        for anchor in ALL_ANCHORS {
                            ui.selectable_value(
                                &mut overlay.anchor,
                                *anchor,
                                anchor_label(*anchor),
                            );
                        }
                    });
                ui.end_row();

                ui.label("Dirección");
                egui::ComboBox::from_id_salt("direction")
                    .selected_text(direction_label(overlay.direction))
                    .show_ui(ui, |ui| {
                        ui.selectable_value(
                            &mut overlay.direction,
                            Direction::Vertical,
                            "Vertical (lista)",
                        );
                        ui.selectable_value(
                            &mut overlay.direction,
                            Direction::Horizontal,
                            "Horizontal (fila)",
                        );
                    });
                ui.end_row();

                ui.label("Margen X");
                ui.add(
                    egui::DragValue::new(&mut overlay.margin_x)
                        .range(-4096..=4096)
                        .suffix(" px"),
                );
                ui.end_row();

                ui.label("Margen Y");
                ui.add(
                    egui::DragValue::new(&mut overlay.margin_y)
                        .range(-4096..=4096)
                        .suffix(" px"),
                );
                ui.end_row();

                ui.label("Tamaño del avatar");
                ui.add(
                    egui::DragValue::new(&mut overlay.avatar_size)
                        .range(16..=256)
                        .suffix(" px"),
                );
                ui.end_row();

                ui.label("Separación entre filas");
                ui.add(
                    egui::DragValue::new(&mut overlay.spacing)
                        .range(0..=256)
                        .suffix(" px"),
                );
                ui.end_row();

                ui.label("Padding interior");
                ui.add(
                    egui::DragValue::new(&mut overlay.padding)
                        .range(0..=256)
                        .suffix(" px"),
                );
                ui.end_row();

                ui.label("Radio de esquina");
                ui.add(
                    egui::DragValue::new(&mut overlay.corner_radius)
                        .range(0..=256)
                        .suffix(" px"),
                );
                ui.end_row();

                ui.label("Grosor del aro");
                ui.add(
                    egui::DragValue::new(&mut overlay.ring_width)
                        .range(1..=16)
                        .suffix(" px"),
                );
                ui.end_row();

                ui.label("Máximo de participantes");
                ui.add(egui::DragValue::new(&mut overlay.max_participants).range(1..=64));
                ui.end_row();
            });
    }

    fn ui_text(&mut self, ui: &mut egui::Ui) {
        let overlay = &mut self.config.overlay;
        ui.checkbox(&mut overlay.show_names, "Mostrar nombres");
        ui.add_enabled_ui(overlay.show_names, |ui| {
            color_row(ui, "Color del nombre", &mut overlay.name_color);
            egui::Grid::new("text_grid")
                .num_columns(2)
                .spacing([16.0, 8.0])
                .show(ui, |ui| {
                    ui.label("Tamaño de fuente");
                    ui.add(
                        egui::DragValue::new(&mut overlay.name_font_size)
                            .range(6.0..=72.0)
                            .speed(0.25)
                            .suffix(" px"),
                    );
                    ui.end_row();

                    ui.label("Separación avatar/nombre");
                    ui.add(
                        egui::DragValue::new(&mut overlay.name_gap)
                            .range(0..=256)
                            .suffix(" px"),
                    );
                    ui.end_row();

                    ui.label("Máximo de caracteres");
                    ui.add(egui::DragValue::new(&mut overlay.max_name_chars).range(1..=128));
                    ui.end_row();
                });

            ui.label("Fuente TTF/OTF");
            let mut font_text = overlay
                .font_path
                .as_ref()
                .map(|path| path.display().to_string())
                .unwrap_or_default();
            if ui
                .add(
                    egui::TextEdit::singleline(&mut font_text)
                        .hint_text("Detección automática (Noto/DejaVu)")
                        .desired_width(f32::INFINITY),
                )
                .changed()
            {
                overlay.font_path = if font_text.trim().is_empty() {
                    None
                } else {
                    Some(PathBuf::from(font_text.trim()))
                };
            }
        });
    }

    fn ui_behavior(&mut self, ui: &mut egui::Ui) {
        let overlay = &mut self.config.overlay;
        ui.checkbox(
            &mut overlay.only_speaking,
            "Mostrar solo a quien está hablando",
        );
        ui.checkbox(&mut overlay.include_self, "Incluir mi propio avatar");
        ui.checkbox(
            &mut overlay.show_badges,
            "Mostrar insignias de mute/ensordecido",
        );
        ui.add(
            egui::Slider::new(&mut overlay.inactive_opacity, 0.0..=1.0)
                .text("Opacidad de inactivos"),
        );
    }

    fn ui_colors(&mut self, ui: &mut egui::Ui) {
        let overlay = &mut self.config.overlay;
        color_row(ui, "Fondo del panel", &mut overlay.background);
        color_row(ui, "Borde del panel", &mut overlay.border_color);
        egui::Grid::new("border_grid")
            .num_columns(2)
            .spacing([16.0, 8.0])
            .show(ui, |ui| {
                ui.label("Grosor del borde");
                ui.add(
                    egui::DragValue::new(&mut overlay.border_width)
                        .range(0..=16)
                        .suffix(" px"),
                );
                ui.end_row();
            });

        ui.add_space(6.0);
        ui.label(RichText::new("Estados").strong());
        color_row(ui, "Inactivo", &mut self.config.state.idle);
        color_row(ui, "Hablando", &mut self.config.state.speaking);
        color_row(ui, "Muteado", &mut self.config.state.muted);
        color_row(ui, "Ensordecido", &mut self.config.state.deafened);
    }

    fn ui_discord(&mut self, ui: &mut egui::Ui) {
        ui.label(
            RichText::new(
                "Por defecto se usa la app pública de StreamKit: no hay que registrar nada. \
                 Si pones tu propia Application ID se usará OAuth2 + PKCE.",
            )
            .small()
            .weak(),
        );

        ui.label("Application ID");
        ui.add(
            egui::TextEdit::singleline(&mut self.config.discord.client_id)
                .desired_width(f32::INFINITY),
        );
        ui.horizontal_wrapped(|ui| {
            if ui.button("Usar StreamKit").clicked() {
                self.config.discord.client_id = STREAMKIT_CLIENT_ID.to_owned();
                self.status = Status::info("Application ID de StreamKit restaurada.");
            }
            if ui.button("Olvidar autorización").clicked() {
                self.forget_token();
            }
        });

        ui.add_space(6.0);
        ui.label("Redirect URI (solo app propia)");
        ui.add(
            egui::TextEdit::singleline(&mut self.config.discord.redirect_uri)
                .desired_width(f32::INFINITY),
        );

        optional_path_row(
            ui,
            "Socket IPC",
            &mut self.config.discord.socket_path,
            "Autodetección",
        );
        optional_path_row(
            ui,
            "Caché del token",
            &mut self.config.discord.token_path,
            "Por defecto en $XDG_CACHE_HOME",
        );
    }

    fn preview(&self, ui: &mut egui::Ui) {
        let overlay = &self.config.overlay;
        let state = &self.config.state;

        let scale = (64.0 / overlay.avatar_size.max(1) as f32).min(1.0);
        let avatar = overlay.avatar_size as f32 * scale;
        let padding = overlay.padding as f32 * scale;
        let spacing = overlay.spacing as f32 * scale;
        let gap = overlay.name_gap as f32 * scale;
        let font = (overlay.name_font_size * scale).max(8.0);
        let rows: usize = if overlay.only_speaking { 1 } else { 2 };
        let name_width = if overlay.show_names { 66.0 } else { 0.0 };
        let row_width = avatar
            + if overlay.show_names {
                gap + name_width
            } else {
                0.0
            };

        let (panel_width, panel_height) = match overlay.direction {
            Direction::Vertical => (
                padding * 2.0 + row_width,
                padding * 2.0 + avatar * rows as f32 + spacing * (rows.saturating_sub(1)) as f32,
            ),
            Direction::Horizontal => (
                padding * 2.0 + row_width * rows as f32 + spacing * (rows.saturating_sub(1)) as f32,
                padding * 2.0 + avatar,
            ),
        };

        let height = panel_height + 38.0;
        let (response, painter) =
            ui.allocate_painter(Vec2::new(ui.available_width(), height), Sense::hover());
        let backdrop = response.rect;
        painter.rect_filled(backdrop, egui::Rounding::same(8.0), Color32::from_gray(38));

        let origin =
            backdrop.min + egui::vec2(((backdrop.width() - panel_width) / 2.0).max(12.0), 12.0);
        let panel = egui::Rect::from_min_size(origin, egui::vec2(panel_width, panel_height));
        let radius = (overlay.corner_radius as f32 * scale).min(panel_height / 2.0);
        let rounding = egui::Rounding::same(radius);
        painter.rect_filled(panel, rounding, color32(overlay.background));
        if overlay.border_width > 0 {
            painter.rect_stroke(
                panel,
                rounding,
                Stroke::new(
                    overlay.border_width as f32 * scale,
                    color32(overlay.border_color),
                ),
            );
        }

        for index in 0..rows {
            let (x, y) = match overlay.direction {
                Direction::Vertical => (padding, padding + index as f32 * (avatar + spacing)),
                Direction::Horizontal => (padding + index as f32 * (row_width + spacing), padding),
            };
            let top_left = origin + egui::vec2(x, y);
            let center = top_left + egui::vec2(avatar / 2.0, avatar / 2.0);
            let opacity = if index == 0 {
                1.0
            } else {
                overlay.inactive_opacity
            };
            let avatar_color = if index == 0 {
                Color32::from_rgb(88, 101, 242)
            } else {
                Color32::from_rgb(155, 89, 182)
            };
            let ring_color = if index == 0 {
                color32(state.speaking)
            } else {
                color32(state.idle)
            };

            painter.circle_filled(center, avatar / 2.0, with_opacity(avatar_color, opacity));
            painter.circle_stroke(
                center,
                avatar / 2.0 - overlay.ring_width as f32 * scale / 2.0,
                Stroke::new(
                    overlay.ring_width as f32 * scale,
                    with_opacity(ring_color, opacity),
                ),
            );
            painter.text(
                center,
                Align2::CENTER_CENTER,
                if index == 0 { "A" } else { "B" },
                FontId::proportional(avatar * 0.42),
                with_opacity(Color32::WHITE, opacity),
            );

            if overlay.show_names {
                painter.text(
                    top_left + egui::vec2(avatar + gap, avatar / 2.0),
                    Align2::LEFT_CENTER,
                    if index == 0 { "Ana" } else { "Beto" },
                    FontId::proportional(font),
                    with_opacity(color32(overlay.name_color), opacity),
                );
            }
        }

        painter.text(
            egui::pos2(backdrop.left() + 12.0, backdrop.bottom() - 9.0),
            Align2::LEFT_BOTTOM,
            "Hablando / inactivo",
            FontId::proportional(11.0),
            Color32::from_gray(170),
        );
    }
}

impl eframe::App for SettingsApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if ctx.input_mut(|input| input.consume_key(egui::Modifiers::COMMAND, egui::Key::S)) {
            self.save();
        }

        egui::TopBottomPanel::top("toolbar").show(ctx, |ui| {
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.heading("Rusty Overlay");
                ui.label(RichText::new("Configuración").weak());
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if icon_button(ui, "×", "Cerrar").clicked() {
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                    if icon_button(ui, "💾", "Guardar y aplicar (Ctrl+S)").clicked() {
                        self.save();
                    }
                    if icon_button(ui, "⟳", "Recargar desde disco").clicked() {
                        self.reload();
                    }
                    if icon_button(ui, "↺", "Restaurar valores por defecto").clicked() {
                        self.reset();
                    }
                });
            });
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("Archivo:").weak());
                ui.label(
                    RichText::new(self.path.display().to_string())
                        .monospace()
                        .weak(),
                );
            });
            if !self.status.message.is_empty() {
                ui.label(
                    RichText::new(&self.status.message)
                        .color(self.status.color())
                        .small(),
                );
            }
            ui.add_space(4.0);
        });

        egui::CentralPanel::default().show(ctx, |ui| {
            if ui.available_width() >= 640.0 {
                ui.horizontal_top(|ui| {
                    let preview_width = (ui.available_width() * 0.38).clamp(240.0, 320.0);
                    let sections_width = (ui.available_width() - preview_width - 16.0).max(260.0);
                    ui.allocate_ui_with_layout(
                        egui::vec2(sections_width, ui.available_height()),
                        Layout::top_down(Align::Min),
                        |ui| {
                            egui::ScrollArea::vertical()
                                .id_salt("sections_scroll")
                                .auto_shrink([false, false])
                                .show(ui, |ui| self.ui_sections(ui));
                        },
                    );
                    ui.add_space(8.0);
                    ui.allocate_ui_with_layout(
                        egui::vec2(preview_width, ui.available_height()),
                        Layout::top_down(Align::Min),
                        |ui| {
                            egui::ScrollArea::vertical()
                                .id_salt("preview_scroll")
                                .auto_shrink([false, false])
                                .show(ui, |ui| {
                                    ui.heading(RichText::new("Vista previa").size(16.0));
                                    ui.add_space(4.0);
                                    self.preview(ui);
                                });
                        },
                    );
                });
            } else {
                egui::ScrollArea::vertical()
                    .id_salt("narrow_scroll")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.heading(RichText::new("Vista previa").size(16.0));
                        ui.add_space(4.0);
                        self.preview(ui);
                        ui.add_space(8.0);
                        self.ui_sections(ui);
                    });
            }
        });
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Section {
    Layout,
    Text,
    Behavior,
    Colors,
    Discord,
}

impl Section {
    const ALL: [Self; 5] = [
        Self::Layout,
        Self::Text,
        Self::Behavior,
        Self::Colors,
        Self::Discord,
    ];

    fn title(self) -> &'static str {
        match self {
            Self::Layout => "Posición y tamaño",
            Self::Text => "Texto",
            Self::Behavior => "Comportamiento",
            Self::Colors => "Colores",
            Self::Discord => "Discord (avanzado)",
        }
    }

    fn id(self) -> &'static str {
        match self {
            Self::Layout => "section_layout",
            Self::Text => "section_text",
            Self::Behavior => "section_behavior",
            Self::Colors => "section_colors",
            Self::Discord => "section_discord",
        }
    }
}

fn icon_button(ui: &mut egui::Ui, glyph: &str, tooltip: &str) -> egui::Response {
    ui.add(egui::Button::new(RichText::new(glyph).size(18.0)).min_size(egui::vec2(34.0, 30.0)))
        .on_hover_text(tooltip)
}

fn section_header(ui: &mut egui::Ui, open: bool, title: &str) -> egui::Response {
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 30.0), Sense::click());
    let background = if open {
        ui.visuals().selection.bg_fill
    } else if response.hovered() {
        ui.visuals().widgets.hovered.bg_fill
    } else {
        Color32::TRANSPARENT
    };
    if background != Color32::TRANSPARENT {
        ui.painter().rect_filled(rect, 4.0, background);
    }

    let text_color = if open {
        ui.visuals().selection.stroke.color
    } else {
        ui.visuals().text_color()
    };
    let center_y = rect.center().y;
    let points = if open {
        vec![
            egui::pos2(rect.left() + 13.0, center_y - 4.0),
            egui::pos2(rect.left() + 21.0, center_y - 4.0),
            egui::pos2(rect.left() + 17.0, center_y + 3.0),
        ]
    } else {
        vec![
            egui::pos2(rect.left() + 13.0, center_y - 4.0),
            egui::pos2(rect.left() + 13.0, center_y + 4.0),
            egui::pos2(rect.left() + 21.0, center_y),
        ]
    };
    ui.painter().add(egui::Shape::convex_polygon(
        points,
        text_color,
        egui::Stroke::NONE,
    ));

    let galley =
        ui.painter()
            .layout_no_wrap(title.to_owned(), FontId::proportional(15.0), text_color);
    let position = egui::pos2(rect.left() + 28.0, center_y - galley.size().y / 2.0);
    ui.painter().galley(position, galley, text_color);

    if response.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    response
}

#[derive(Debug)]
struct Status {
    message: String,
    error: bool,
}

impl Status {
    fn info(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            error: false,
        }
    }

    fn error(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            error: true,
        }
    }

    fn color(&self) -> Color32 {
        if self.error {
            Color32::from_rgb(242, 63, 67)
        } else {
            Color32::from_rgb(87, 242, 135)
        }
    }
}

const ALL_ANCHORS: &[Anchor] = &[
    Anchor::TopLeft,
    Anchor::TopCenter,
    Anchor::TopRight,
    Anchor::BottomLeft,
    Anchor::BottomCenter,
    Anchor::BottomRight,
    Anchor::LeftCenter,
    Anchor::RightCenter,
];

fn anchor_label(anchor: Anchor) -> &'static str {
    match anchor {
        Anchor::TopLeft => "Arriba izquierda",
        Anchor::TopCenter => "Arriba centro",
        Anchor::TopRight => "Arriba derecha",
        Anchor::BottomLeft => "Abajo izquierda",
        Anchor::BottomCenter => "Abajo centro",
        Anchor::BottomRight => "Abajo derecha",
        Anchor::LeftCenter => "Izquierda centro",
        Anchor::RightCenter => "Derecha centro",
    }
}

fn direction_label(direction: Direction) -> &'static str {
    match direction {
        Direction::Vertical => "Vertical (lista)",
        Direction::Horizontal => "Horizontal (fila)",
    }
}

fn color32(value: Rgba) -> Color32 {
    Color32::from_rgba_unmultiplied(value.r, value.g, value.b, value.a)
}

fn from_color32(value: Color32) -> Rgba {
    let [red, green, blue, alpha] = value.to_srgba_unmultiplied();
    Rgba::new(red, green, blue, alpha)
}

fn with_opacity(color: Color32, opacity: f32) -> Color32 {
    Color32::from_rgba_unmultiplied(
        color.r(),
        color.g(),
        color.b(),
        (f32::from(color.a()) * opacity.clamp(0.0, 1.0)).round() as u8,
    )
}

fn color_row(ui: &mut egui::Ui, label: &str, color: &mut Rgba) {
    ui.horizontal(|ui| {
        let mut value = color32(*color);
        if ui.color_edit_button_srgba(&mut value).changed() {
            *color = from_color32(value);
        }
        ui.label(label);
        ui.label(RichText::new(color.to_string()).monospace().small().weak());
    });
}

fn optional_path_row(ui: &mut egui::Ui, label: &str, value: &mut Option<PathBuf>, hint: &str) {
    ui.label(label);
    let mut text = value
        .as_ref()
        .map(|path| path.display().to_string())
        .unwrap_or_default();
    if ui
        .add(
            egui::TextEdit::singleline(&mut text)
                .hint_text(hint)
                .desired_width(f32::INFINITY),
        )
        .changed()
    {
        *value = if text.trim().is_empty() {
            None
        } else {
            Some(PathBuf::from(text.trim()))
        };
    }
}

fn app_icon() -> Arc<egui::IconData> {
    match decode_icon(include_bytes!("../assets/icon-64.png")) {
        Ok(icon) => Arc::new(icon),
        Err(error) => {
            log::warn!("no se pudo cargar el icono de la ventana: {error:#}");
            Arc::new(egui::IconData::default())
        }
    }
}

fn decode_icon(png_bytes: &[u8]) -> Result<egui::IconData> {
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

    Ok(egui::IconData {
        rgba,
        width: info.width,
        height: info.height,
    })
}
