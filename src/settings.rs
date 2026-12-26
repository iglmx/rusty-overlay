//! Ventana de configuración del overlay (eframe/egui).
//!
//! Se abre con `discord-overlay-rs --configure`. Vive en el mismo ejecutable para
//! que la instalación sea un único binario; egui solo se inicializa en este modo.

use std::io::Cursor;
use std::path::PathBuf;
use std::sync::Arc;

use anyhow::{Context, Result};
use eframe::egui::{self, Align, Align2, Color32, FontId, Layout, RichText, Sense, Stroke, Vec2};

use crate::config::{Anchor, Config, Direction, Rgba, ShellMode, STREAMKIT_CLIENT_ID};
use crate::control;
use crate::i18n;

/// Abre la ventana de configuración y bloquea hasta que se cierra.
pub fn run(path: PathBuf) -> Result<()> {
    let (config, status) = if !path.exists() {
        let mut config = Config::default();
        config.sanitize();
        (
            config,
            Status::info(format!(
                "{} {}",
                path.display(),
                i18n::t(
                    "does not exist yet; it will be created when you save.",
                    "aún no existe; se creará al guardar."
                )
            )),
        )
    } else {
        match Config::load(&path) {
            Ok(config) => (
                config,
                Status::info(i18n::t("Configuration loaded.", "Configuración cargada.")),
            ),
            Err(error) => {
                let mut config = Config::default();
                config.sanitize();
                (
                    config,
                    Status::error(format!(
                        "{} {}: {error:#}\n{}",
                        i18n::t("Could not read", "No se pudo leer"),
                        path.display(),
                        i18n::t("Showing defaults.", "Se muestran valores por defecto.")
                    )),
                )
            }
        }
    };

    i18n::init(&config.ui.language);

    let app_id = std::env::var("DISCORD_OVERLAY_APP_ID")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| "discord-overlay-settings".to_owned());
    let title = i18n::t("Configure Rusty Overlay", "Configurar Rusty Overlay");
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(title)
            .with_app_id(app_id)
            .with_inner_size([760.0, 800.0])
            .with_min_inner_size([480.0, 520.0])
            .with_icon(app_icon()),
        ..Default::default()
    };

    eframe::run_native(
        title,
        options,
        Box::new(move |cc| Ok(Box::new(SettingsApp::new(cc, config, path, status)))),
    )
    .map_err(|error| anyhow::anyhow!("could not open settings window: {error}"))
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
                    "{}: {}",
                    i18n::t(
                        "The configured font does not exist",
                        "La fuente configurada no existe"
                    ),
                    font.display()
                ));
                return;
            }
        }
        match Config::save(&self.path, &self.config) {
            Ok(()) => match control::send("reload") {
                Ok(()) => {
                    self.status = Status::info(i18n::t(
                        "Saved and applied. Discord changes (Application ID, socket or token) \
                         require restarting the overlay.",
                        "Guardado y aplicado. Los cambios de Discord (Application ID, socket o \
                         token) requieren reiniciar el overlay.",
                    ));
                }
                Err(_) => {
                    self.status = Status::info(format!(
                        "{}{}: {}",
                        i18n::t("Saved to ", "Guardado en "),
                        self.path.display(),
                        i18n::t(
                            "the overlay is not running; it will be applied on start",
                            "el overlay no está abierto; se aplicará al iniciarlo"
                        )
                    ));
                }
            },
            Err(error) => {
                self.status = Status::error(format!(
                    "{}: {error:#}",
                    i18n::t("Could not save", "No se pudo guardar")
                ));
            }
        }
    }

    fn reload(&mut self) {
        match Config::load(&self.path) {
            Ok(config) => {
                self.config = config;
                i18n::init(&self.config.ui.language);
                self.status = Status::info(i18n::t(
                    "Configuration reloaded from disk.",
                    "Configuración recargada desde disco.",
                ));
            }
            Err(error) => {
                self.status = Status::error(format!(
                    "{}: {error:#}",
                    i18n::t("Could not reload", "No se pudo recargar")
                ));
            }
        }
    }

    fn reset(&mut self) {
        let mut config = Config::default();
        config.sanitize();
        self.config = config;
        i18n::init(&self.config.ui.language);
        self.status = Status::info(i18n::t(
            "Defaults restored; press Save to apply them.",
            "Valores por defecto restaurados; pulsa Guardar para aplicarlos.",
        ));
    }

    fn forget_token(&mut self) {
        let path = crate::discord::token_path(&self.config.discord);
        match std::fs::remove_file(&path) {
            Ok(()) => {
                self.status = Status::info(format!(
                    "{} ({}). {}",
                    i18n::t("Token deleted", "Token borrado"),
                    path.display(),
                    i18n::t(
                        "Restart the overlay to request authorization again.",
                        "Reinicia el overlay para que pida autorización."
                    )
                ));
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                self.status = Status::info(i18n::t(
                    "There was no cached token.",
                    "No había ningún token cacheado.",
                ));
            }
            Err(error) => {
                self.status = Status::error(format!(
                    "{}: {error}",
                    i18n::t("Could not delete the token", "No se pudo borrar el token")
                ));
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
                    Section::Interface => self.ui_interface(ui),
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
                ui.label(i18n::t("Anchor", "Anclaje"));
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

                ui.label(i18n::t("Wayland shell", "Capa Wayland"));
                egui::ComboBox::from_id_salt("shell")
                    .selected_text(shell_label(overlay.shell))
                    .show_ui(ui, |ui| {
                        for shell in ALL_SHELLS {
                            ui.selectable_value(&mut overlay.shell, *shell, shell_label(*shell));
                        }
                    });
                ui.end_row();

                ui.label(i18n::t("Output", "Salida"));
                ui.add(
                    egui::TextEdit::singleline(&mut overlay.output)
                        .hint_text(i18n::t("Auto (active monitor)", "Auto (monitor activo)"))
                        .desired_width(160.0),
                );
                ui.end_row();

                ui.label(i18n::t("Direction", "Dirección"));
                egui::ComboBox::from_id_salt("direction")
                    .selected_text(direction_label(overlay.direction))
                    .show_ui(ui, |ui| {
                        ui.selectable_value(
                            &mut overlay.direction,
                            Direction::Vertical,
                            i18n::t("Vertical (list)", "Vertical (lista)"),
                        );
                        ui.selectable_value(
                            &mut overlay.direction,
                            Direction::Horizontal,
                            i18n::t("Horizontal (row)", "Horizontal (fila)"),
                        );
                    });
                ui.end_row();

                ui.label(i18n::t("Margin X", "Margen X"));
                ui.add(
                    egui::DragValue::new(&mut overlay.margin_x)
                        .range(-4096..=4096)
                        .suffix(" px"),
                );
                ui.end_row();

                ui.label(i18n::t("Margin Y", "Margen Y"));
                ui.add(
                    egui::DragValue::new(&mut overlay.margin_y)
                        .range(-4096..=4096)
                        .suffix(" px"),
                );
                ui.end_row();

                ui.label(i18n::t("Avatar size", "Tamaño del avatar"));
                ui.add(
                    egui::DragValue::new(&mut overlay.avatar_size)
                        .range(16..=256)
                        .suffix(" px"),
                );
                ui.end_row();

                ui.label(i18n::t("Row spacing", "Separación entre filas"));
                ui.add(
                    egui::DragValue::new(&mut overlay.spacing)
                        .range(0..=256)
                        .suffix(" px"),
                );
                ui.end_row();

                ui.label(i18n::t("Inner padding", "Padding interior"));
                ui.add(
                    egui::DragValue::new(&mut overlay.padding)
                        .range(0..=256)
                        .suffix(" px"),
                );
                ui.end_row();

                ui.label(i18n::t("Corner radius", "Radio de esquina"));
                ui.add(
                    egui::DragValue::new(&mut overlay.corner_radius)
                        .range(0..=256)
                        .suffix(" px"),
                );
                ui.end_row();

                ui.label(i18n::t("Ring width", "Grosor del aro"));
                ui.add(
                    egui::DragValue::new(&mut overlay.ring_width)
                        .range(1..=16)
                        .suffix(" px"),
                );
                ui.end_row();

                ui.label(i18n::t("Max participants", "Máximo de participantes"));
                ui.add(egui::DragValue::new(&mut overlay.max_participants).range(1..=64));
                ui.end_row();
            });
        ui.label(
            RichText::new(i18n::t(
                "Anchor, margins, output and click-through require layer-shell. The window \
                 fallback uses xdg-shell and lets the compositor place and focus it.",
                "El anclaje, los márgenes, la salida y el click-through requieren layer-shell. \
                 El modo ventana usa xdg-shell y deja que el compositor lo coloque y enfoque.",
            ))
            .small()
            .weak(),
        );
    }

    fn ui_text(&mut self, ui: &mut egui::Ui) {
        let overlay = &mut self.config.overlay;
        ui.checkbox(
            &mut overlay.show_names,
            i18n::t("Show names", "Mostrar nombres"),
        );
        ui.add_enabled_ui(overlay.show_names, |ui| {
            color_row(
                ui,
                i18n::t("Name color", "Color del nombre"),
                &mut overlay.name_color,
            );
            egui::Grid::new("text_grid")
                .num_columns(2)
                .spacing([16.0, 8.0])
                .show(ui, |ui| {
                    ui.label(i18n::t("Font size", "Tamaño de fuente"));
                    ui.add(
                        egui::DragValue::new(&mut overlay.name_font_size)
                            .range(6.0..=72.0)
                            .speed(0.25)
                            .suffix(" px"),
                    );
                    ui.end_row();

                    ui.label(i18n::t("Avatar/name gap", "Separación avatar/nombre"));
                    ui.add(
                        egui::DragValue::new(&mut overlay.name_gap)
                            .range(0..=256)
                            .suffix(" px"),
                    );
                    ui.end_row();

                    ui.label(i18n::t("Max characters", "Máximo de caracteres"));
                    ui.add(egui::DragValue::new(&mut overlay.max_name_chars).range(1..=128));
                    ui.end_row();
                });

            ui.label(i18n::t("TTF/OTF font", "Fuente TTF/OTF"));
            let mut font_text = overlay
                .font_path
                .as_ref()
                .map(|path| path.display().to_string())
                .unwrap_or_default();
            if ui
                .add(
                    egui::TextEdit::singleline(&mut font_text)
                        .hint_text(i18n::t(
                            "Auto-detect (Noto/DejaVu)",
                            "Detección automática (Noto/DejaVu)",
                        ))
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
            i18n::t(
                "Show only the person speaking",
                "Mostrar solo a quien está hablando",
            ),
        );
        ui.checkbox(
            &mut overlay.include_self,
            i18n::t("Include my own avatar", "Incluir mi propio avatar"),
        );
        ui.checkbox(
            &mut overlay.show_badges,
            i18n::t(
                "Show mute/deafen badges",
                "Mostrar insignias de mute/ensordecido",
            ),
        );
        ui.add(
            egui::Slider::new(&mut overlay.inactive_opacity, 0.0..=1.0)
                .text(i18n::t("Inactive opacity", "Opacidad de inactivos")),
        );
    }

    fn ui_colors(&mut self, ui: &mut egui::Ui) {
        let overlay = &mut self.config.overlay;
        color_row(
            ui,
            i18n::t("Panel background", "Fondo del panel"),
            &mut overlay.background,
        );
        color_row(
            ui,
            i18n::t("Panel border", "Borde del panel"),
            &mut overlay.border_color,
        );
        egui::Grid::new("border_grid")
            .num_columns(2)
            .spacing([16.0, 8.0])
            .show(ui, |ui| {
                ui.label(i18n::t("Border width", "Grosor del borde"));
                ui.add(
                    egui::DragValue::new(&mut overlay.border_width)
                        .range(0..=16)
                        .suffix(" px"),
                );
                ui.end_row();
            });

        ui.add_space(6.0);
        ui.label(RichText::new(i18n::t("States", "Estados")).strong());
        color_row(ui, i18n::t("Idle", "Inactivo"), &mut self.config.state.idle);
        color_row(
            ui,
            i18n::t("Speaking", "Hablando"),
            &mut self.config.state.speaking,
        );
        color_row(
            ui,
            i18n::t("Muted", "Muteado"),
            &mut self.config.state.muted,
        );
        color_row(
            ui,
            i18n::t("Deafened", "Ensordecido"),
            &mut self.config.state.deafened,
        );
    }

    fn ui_interface(&mut self, ui: &mut egui::Ui) {
        ui.label(i18n::t("Language", "Idioma"));
        egui::ComboBox::from_id_salt("language")
            .selected_text(language_label(&self.config.ui.language))
            .show_ui(ui, |ui| {
                for (value, english, spanish) in [
                    ("auto", "System (auto)", "Sistema (auto)"),
                    ("en", "English", "English"),
                    ("es", "Español", "Español"),
                ] {
                    if ui
                        .selectable_value(
                            &mut self.config.ui.language,
                            value.to_owned(),
                            i18n::t(english, spanish),
                        )
                        .changed()
                    {
                        i18n::init(&self.config.ui.language);
                        self.status = Status::info(i18n::t(
                            "Language changed. Restart the overlay to update the tray menu.",
                            "Idioma cambiado. Reinicia el overlay para actualizar el menú de bandeja.",
                        ));
                    }
                }
            });
        ui.label(
            RichText::new(i18n::t(
                "The tray menu updates after the overlay reloads.",
                "El menú de bandeja se actualiza al recargar el overlay.",
            ))
            .small()
            .weak(),
        );
    }

    fn ui_discord(&mut self, ui: &mut egui::Ui) {
        ui.label(
            RichText::new(i18n::t(
                "The public StreamKit app is used by default: no registration is required. \
                 If you set your own Application ID, OAuth2 + PKCE will be used.",
                "Por defecto se usa la app pública de StreamKit: no hay que registrar nada. \
                 Si pones tu propia Application ID se usará OAuth2 + PKCE.",
            ))
            .small()
            .weak(),
        );

        ui.label("Application ID");
        ui.add(
            egui::TextEdit::singleline(&mut self.config.discord.client_id)
                .desired_width(f32::INFINITY),
        );
        ui.horizontal_wrapped(|ui| {
            if ui
                .button(i18n::t("Use StreamKit", "Usar StreamKit"))
                .clicked()
            {
                self.config.discord.client_id = STREAMKIT_CLIENT_ID.to_owned();
                self.status = Status::info(i18n::t(
                    "StreamKit Application ID restored.",
                    "Application ID de StreamKit restaurada.",
                ));
            }
            if ui
                .button(i18n::t("Forget authorization", "Olvidar autorización"))
                .clicked()
            {
                self.forget_token();
            }
        });

        ui.add_space(6.0);
        ui.label(i18n::t(
            "Redirect URI (own app only)",
            "Redirect URI (solo app propia)",
        ));
        ui.add(
            egui::TextEdit::singleline(&mut self.config.discord.redirect_uri)
                .desired_width(f32::INFINITY),
        );

        optional_path_row(
            ui,
            i18n::t("IPC socket", "Socket IPC"),
            &mut self.config.discord.socket_path,
            i18n::t("Autodetect", "Autodetección"),
        );
        optional_path_row(
            ui,
            i18n::t("Token cache", "Caché del token"),
            &mut self.config.discord.token_path,
            i18n::t(
                "Defaults to $XDG_CACHE_HOME",
                "Por defecto en $XDG_CACHE_HOME",
            ),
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
            i18n::t("Speaking / inactive", "Hablando / inactivo"),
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
                ui.label(RichText::new(i18n::t("Settings", "Configuración")).weak());
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if icon_button(ui, "×", i18n::t("Close", "Cerrar")).clicked() {
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                    if icon_button(
                        ui,
                        "💾",
                        i18n::t("Save and apply (Ctrl+S)", "Guardar y aplicar (Ctrl+S)"),
                    )
                    .clicked()
                    {
                        self.save();
                    }
                    if icon_button(ui, "⟳", i18n::t("Reload from disk", "Recargar desde disco"))
                        .clicked()
                    {
                        self.reload();
                    }
                    if icon_button(
                        ui,
                        "↺",
                        i18n::t("Restore defaults", "Restaurar valores por defecto"),
                    )
                    .clicked()
                    {
                        self.reset();
                    }
                });
            });
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(i18n::t("File:", "Archivo:")).weak());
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
                                    ui.heading(
                                        RichText::new(i18n::t("Preview", "Vista previa"))
                                            .size(16.0),
                                    );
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
                        ui.heading(RichText::new(i18n::t("Preview", "Vista previa")).size(16.0));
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
    Interface,
}

impl Section {
    const ALL: [Self; 6] = [
        Self::Layout,
        Self::Text,
        Self::Behavior,
        Self::Colors,
        Self::Discord,
        Self::Interface,
    ];

    fn title(self) -> &'static str {
        match self {
            Self::Layout => i18n::t("Position & size", "Posición y tamaño"),
            Self::Text => i18n::t("Text", "Texto"),
            Self::Behavior => i18n::t("Behavior", "Comportamiento"),
            Self::Colors => i18n::t("Colors", "Colores"),
            Self::Discord => i18n::t("Discord (advanced)", "Discord (avanzado)"),
            Self::Interface => i18n::t("Interface", "Interfaz"),
        }
    }

    fn id(self) -> &'static str {
        match self {
            Self::Layout => "section_layout",
            Self::Text => "section_text",
            Self::Behavior => "section_behavior",
            Self::Colors => "section_colors",
            Self::Discord => "section_discord",
            Self::Interface => "section_interface",
        }
    }
}

fn language_label(preference: &str) -> &'static str {
    match preference.to_ascii_lowercase().as_str() {
        "en" | "eng" | "english" => "English",
        "es" | "spa" | "spanish" | "español" => "Español",
        _ => i18n::t("System (auto)", "Sistema (auto)"),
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

const ALL_SHELLS: &[ShellMode] = &[ShellMode::Auto, ShellMode::LayerShell, ShellMode::Window];

fn shell_label(shell: ShellMode) -> &'static str {
    match shell {
        ShellMode::Auto => i18n::t("Auto (recommended)", "Automática (recomendada)"),
        ShellMode::LayerShell => i18n::t(
            "Layer-shell (click-through overlay)",
            "Layer-shell (overlay click-through)",
        ),
        ShellMode::Window => i18n::t("Window (xdg-shell)", "Ventana (xdg-shell)"),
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
        Anchor::TopLeft => i18n::t("Top left", "Arriba izquierda"),
        Anchor::TopCenter => i18n::t("Top center", "Arriba centro"),
        Anchor::TopRight => i18n::t("Top right", "Arriba derecha"),
        Anchor::BottomLeft => i18n::t("Bottom left", "Abajo izquierda"),
        Anchor::BottomCenter => i18n::t("Bottom center", "Abajo centro"),
        Anchor::BottomRight => i18n::t("Bottom right", "Abajo derecha"),
        Anchor::LeftCenter => i18n::t("Left center", "Izquierda centro"),
        Anchor::RightCenter => i18n::t("Right center", "Derecha centro"),
    }
}

fn direction_label(direction: Direction) -> &'static str {
    match direction {
        Direction::Vertical => i18n::t("Vertical (list)", "Vertical (lista)"),
        Direction::Horizontal => i18n::t("Horizontal (row)", "Horizontal (fila)"),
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
