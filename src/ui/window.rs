//! Interfaz egui. Deliberadamente compacta: dispositivos a la izquierda,
//! editor de zona a la derecha y el estado del bus siempre visible abajo.

use std::sync::Arc;

use egui::{Align, Color32, CornerRadius, Layout, RichText, Sense, Vec2, ViewportCommand};
use tray_icon::TrayIcon;

use crate::config::schema::StartupMethod;
use crate::config::startup::{self, StartupStatus};
use crate::controller::Core;
use crate::hal::{ColorRgb, LedMode};

use super::tray::{self, CommandQueue, TrayCommand};

const RED: Color32 = Color32::from_rgb(255, 69, 58);
const GREEN: Color32 = Color32::from_rgb(48, 209, 88);
const BLUE: Color32 = Color32::from_rgb(64, 156, 255);
const YELLOW: Color32 = Color32::from_rgb(255, 196, 84);
const DIM: Color32 = Color32::from_rgb(150, 150, 158);

pub fn run(mock: bool) -> Result<(), String> {
    let core = Arc::new(Core::bootstrap(mock, true));
    let icon = egui::IconData {
        rgba: tray::icon_rgba(64),
        width: 64,
        height: 64,
    };

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("rgb-lite")
            .with_inner_size([1020.0, 720.0])
            .with_min_inner_size([860.0, 580.0])
            .with_icon(Arc::new(icon)),
        ..Default::default()
    };

    eframe::run_native(
        "rgb-lite",
        options,
        Box::new(move |cc| Ok(Box::new(RgbApp::new(cc, core)) as Box<dyn eframe::App>)),
    )
    .map_err(|error| format!("no se pudo abrir la ventana: {error}"))
}

struct RgbApp {
    core: Arc<Core>,
    tray: Option<TrayIcon>,
    commands: CommandQueue,
    selected: Option<String>,
    zone: usize,
    warnings: Vec<String>,
    status: Option<(String, bool)>,
    show_startup: bool,
    startup_enabled: bool,
    startup_method: StartupMethod,
    startup_status: StartupStatus,
    quitting: bool,
}

impl RgbApp {
    fn new(cc: &eframe::CreationContext<'_>, core: Arc<Core>) -> Self {
        let mut visuals = egui::Visuals::dark();
        visuals.panel_fill = Color32::from_rgb(13, 13, 16);
        visuals.window_fill = Color32::from_rgb(20, 20, 24);
        visuals.extreme_bg_color = Color32::from_rgb(8, 8, 10);
        visuals.faint_bg_color = Color32::from_rgb(24, 24, 29);
        visuals.selection.bg_fill = Color32::from_rgb(58, 92, 210);
        visuals.widgets.active.bg_fill = Color32::from_rgb(48, 74, 165);
        cc.egui_ctx.set_visuals(visuals);

        cc.egui_ctx.all_styles_mut(|style| {
            style.text_styles.insert(
                egui::TextStyle::Body,
                egui::FontId::new(14.5, egui::FontFamily::Proportional),
            );
            style.text_styles.insert(
                egui::TextStyle::Button,
                egui::FontId::new(14.5, egui::FontFamily::Proportional),
            );
            style.text_styles.insert(
                egui::TextStyle::Small,
                egui::FontId::new(12.0, egui::FontFamily::Proportional),
            );
            style.text_styles.insert(
                egui::TextStyle::Monospace,
                egui::FontId::new(13.0, egui::FontFamily::Monospace),
            );
        });

        let mut warnings = core.warnings.clone();
        let commands = tray::queue();
        let ctx = cc.egui_ctx.clone();
        let waker: Arc<dyn Fn() + Send + Sync> = Arc::new(move || ctx.request_repaint());

        let tray = match tray::build(commands.clone(), waker) {
            Ok(tray) => Some(tray),
            Err(error) => {
                warnings.push(error);
                None
            }
        };

        let config = core.config.read();
        let startup_enabled = config.startup.enabled;
        let startup_method = config.startup.method.clone();
        drop(config);

        let mut app = Self {
            core,
            tray,
            commands,
            selected: None,
            zone: 0,
            warnings,
            status: None,
            show_startup: false,
            startup_enabled,
            startup_method,
            startup_status: startup::detect(),
            quitting: false,
        };
        app.sync_selection();
        app
    }

    fn sync_selection(&mut self) {
        let ids: Vec<String> = self
            .core
            .devices
            .entries()
            .iter()
            .map(|entry| entry.meta.id.clone())
            .collect();

        let valid = self
            .selected
            .as_ref()
            .map(|id| ids.contains(id))
            .unwrap_or(false);

        if !valid {
            let last = self.core.config.read().last_device.clone();
            self.selected = ids
                .first()
                .cloned()
                .or_else(|| last.filter(|id| ids.contains(id)));
            self.zone = 0;
        }

        if let Some(id) = &self.selected {
            if let Some(entry) = self
                .core
                .devices
                .entries()
                .iter()
                .find(|entry| &entry.meta.id == id)
            {
                let last_zone = entry.meta.zones.len().saturating_sub(1);
                self.zone = self.zone.min(last_zone);
            }
        }
    }

    fn set_status(&mut self, message: impl Into<String>, ok: bool) {
        self.status = Some((message.into(), ok));
    }

    fn save(&mut self) {
        match self.core.save() {
            Ok(()) => self.set_status("Guardado en config.json y aplicado.", true),
            Err(error) => self.set_status(error, false),
        }
    }

    fn draw(&mut self, ui: &mut egui::Ui) {
        self.sync_selection();
        self.top_bar(ui);
        self.device_sidebar(ui);
        self.status_bar(ui);

        egui::CentralPanel::default().show(ui, |ui| {
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| self.central_content(ui));
        });

        self.startup_window(ui.ctx());
    }

    fn top_bar(&mut self, ui: &mut egui::Ui) {
        egui::Panel::top("top").show(ui, |ui| {
            ui.add_space(5.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                ui.label(RichText::new("r").size(25.0).strong().color(RED));
                ui.label(RichText::new("g").size(25.0).strong().color(GREEN));
                ui.label(RichText::new("b").size(25.0).strong().color(BLUE));
                ui.label(
                    RichText::new(" lite")
                        .size(19.0)
                        .color(Color32::from_gray(190)),
                );

                ui.spacing_mut().item_spacing.x = 8.0;
                ui.add_space(12.0);
                if self.core.mock {
                    ui.label(
                        RichText::new(" SIMULACIÓN ")
                            .small()
                            .color(YELLOW)
                            .background_color(Color32::from_rgb(52, 40, 12)),
                    );
                }

                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let save = egui::Button::new(RichText::new("Guardar y aplicar").strong());
                    if ui.add(save).clicked() {
                        self.save();
                    }
                    if ui.button("Apagar").clicked() {
                        self.core.off_now();
                        self.set_status("Luces apagadas. Guarda si quieres conservarlo.", true);
                    }
                    if ui.button("Inicio automático").clicked() {
                        self.show_startup = true;
                        self.startup_status = startup::detect();
                    }
                    if self.core.is_dirty() {
                        ui.label(RichText::new("sin guardar").small().color(YELLOW));
                    }
                });
            });
            ui.add_space(5.0);
        });
    }

    fn device_sidebar(&mut self, ui: &mut egui::Ui) {
        let devices: Vec<(String, String, &'static str)> = self
            .core
            .devices
            .entries()
            .iter()
            .map(|entry| {
                (
                    entry.meta.id.clone(),
                    entry.meta.name.clone(),
                    entry.meta.backend.label(),
                )
            })
            .collect();

        egui::Panel::left("devices")
            .resizable(false)
            .exact_size(242.0)
            .show(ui, |ui| {
                ui.add_space(10.0);
                ui.label(RichText::new("Dispositivos").small().color(DIM));
                ui.add_space(4.0);
                ui.separator();
                ui.add_space(8.0);

                if devices.is_empty() {
                    ui.label(
                        RichText::new("Ninguno activo.\nUsa --mock para probar.")
                            .small()
                            .color(DIM),
                    );
                }

                egui::ScrollArea::vertical()
                    .max_height((ui.available_height() - 64.0).max(120.0))
                    .show(ui, |ui| {
                        for (id, name, backend) in &devices {
                            let selected = self.selected.as_deref() == Some(id.as_str());
                            let short = shorten(name, 24);
                            let text = format!("{short}\n{backend}");
                            let button = egui::Button::new(RichText::new(text).size(14.0))
                                .selected(selected)
                                .min_size(Vec2::new(ui.available_width(), 46.0));
                            let response = ui.add(button).on_hover_text(name);
                            if response.clicked() {
                                self.selected = Some(id.clone());
                                self.zone = 0;
                                self.core.set_last_device(id);
                            }
                            ui.add_space(4.0);
                        }
                    });
            });
    }

    fn central_content(&mut self, ui: &mut egui::Ui) {
        ui.add_space(16.0);

        if !self.warnings.is_empty() {
            egui::Frame::group(ui.style())
                .fill(Color32::from_rgb(38, 31, 14))
                .stroke(egui::Stroke::new(1.0, Color32::from_rgb(110, 84, 28)))
                .show(ui, |ui| {
                    ui.label(RichText::new("Avisos").strong().color(YELLOW));
                    for warning in &self.warnings {
                        ui.label(RichText::new(format!("• {warning}")).small().color(YELLOW));
                    }
                });
            ui.add_space(14.0);
        }

        if self.core.devices.entries().is_empty() {
            self.empty_state(ui);
            return;
        }

        let Some(meta) = self
            .selected
            .as_ref()
            .and_then(|id| {
                self.core
                    .devices
                    .entries()
                    .iter()
                    .find(|entry| &entry.meta.id == id)
            })
            .map(|entry| entry.meta.clone())
        else {
            self.empty_state(ui);
            return;
        };

        self.device_editor(ui, meta);
    }

    fn empty_state(&mut self, ui: &mut egui::Ui) {
        ui.label(
            RichText::new("No hay dispositivos activos")
                .size(26.0)
                .strong(),
        );
        ui.add_space(6.0);
        ui.label(
            "Conecta OpenRGB (se detecta y arranca automáticamente si está instalado), \
             añade perfiles HID o SMBus a config.json, o arranca con --mock para probar \
             la interfaz, la persistencia y los efectos sin tocar hardware.",
        );
        ui.add_space(12.0);
        ui.horizontal(|ui| {
            ui.monospace("rgb-lite.exe --mock");
            if ui.small_button("Copiar").clicked() {
                ui.ctx().copy_text("rgb-lite.exe --mock".to_owned());
                self.set_status("Comando copiado.", true);
            }
        });
        ui.add_space(18.0);
        ui.label(
            RichText::new(format!("Config: {}", self.core.config_path().display()))
                .small()
                .color(DIM),
        );
    }

    fn device_editor(&mut self, ui: &mut egui::Ui, meta: crate::hal::DeviceMeta) {
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.label(RichText::new(&meta.name).size(26.0).strong());
                ui.label(
                    RichText::new(format!("{}  ·  {}", meta.backend.label(), meta.bus))
                        .small()
                        .color(DIM),
                );
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.label(RichText::new(&meta.id).small().color(DIM));
            });
        });

        ui.add_space(12.0);

        if meta.zones.len() > 1 {
            ui.horizontal_wrapped(|ui| {
                for (index, zone) in meta.zones.iter().enumerate() {
                    if ui
                        .selectable_label(self.zone == index, zone.name.as_str())
                        .clicked()
                    {
                        self.zone = index;
                    }
                }
            });
            ui.add_space(6.0);
        }

        let zone_name = meta
            .zones
            .get(self.zone)
            .map(|zone| zone.name.clone())
            .unwrap_or_default();
        ui.label(RichText::new(zone_name).small().color(DIM));

        let mut state = self
            .core
            .zone_state(&meta.id, self.zone)
            .unwrap_or_default();
        let mut changed = false;

        let preview_color = state.color.scaled(state.brightness);
        let preview_height = (ui.available_height() * 0.30).clamp(122.0, 240.0);
        let (preview_rect, _) = ui.allocate_exact_size(
            Vec2::new(ui.available_width(), preview_height),
            Sense::hover(),
        );
        ui.painter()
            .rect_filled(preview_rect, CornerRadius::same(10), color32(preview_color));

        ui.add_space(12.0);
        ui.horizontal(|ui| {
            let mut rgb = state.color.to_array();
            if ui.color_edit_button_srgb(&mut rgb).changed() {
                state.color = ColorRgb::from_array(rgb);
                changed = true;
            }
            ui.label(
                RichText::new(state.color.to_hex())
                    .monospace()
                    .size(17.0)
                    .strong(),
            );
            if ui.small_button("Copiar HEX").clicked() {
                ui.ctx().copy_text(state.color.to_hex());
                self.set_status("HEX copiado.", true);
            }
            ui.label(
                RichText::new(format!(
                    "RGB {} {} {}",
                    state.color.r, state.color.g, state.color.b
                ))
                .small()
                .color(DIM),
            );
        });

        ui.add_space(10.0);
        let brightness = ui.add(
            egui::Slider::new(&mut state.brightness, 0..=100)
                .text("Brillo")
                .suffix(" %"),
        );
        if brightness.changed() {
            changed = true;
        }

        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.label("Modo");
            let before = state.mode;
            egui::ComboBox::from_id_salt(("mode", meta.id.as_str(), self.zone))
                .selected_text(state.mode.label())
                .show_ui(ui, |ui| {
                    for mode in LedMode::ALL {
                        ui.selectable_value(&mut state.mode, mode, mode.label());
                    }
                });
            if state.mode != before {
                changed = true;
            }
            if state.mode == LedMode::Off {
                ui.label(RichText::new("No se envía color.").small().color(DIM));
            }
        });

        if changed {
            self.core.set_zone(&meta.id, self.zone, state);
        }

        ui.add_space(16.0);
        ui.separator();
        ui.add_space(12.0);

        ui.horizontal(|ui| {
            if ui.button("Aplicar a todas las zonas").clicked() {
                self.core.set_all_zones(&meta.id, state);
                self.set_status("Estado aplicado a todas las zonas del dispositivo.", true);
            }
            if ui
                .add(egui::Button::new(
                    RichText::new("Guardar y aplicar").strong(),
                ))
                .clicked()
            {
                self.save();
            }
            if self.core.is_dirty() {
                ui.label(RichText::new("Cambios sin guardar").small().color(YELLOW));
            }
        });

        ui.add_space(10.0);
        let effective = state.color.scaled(state.brightness);
        ui.label(
            RichText::new(format!(
                "Color efectivo: {}  ·  modo {}",
                effective.to_hex(),
                state.mode.label()
            ))
            .small()
            .color(DIM),
        );

        ui.add_space(18.0);
        ui.separator();
        ui.add_space(10.0);
        ui.label(RichText::new("Detalles del dispositivo").small().color(DIM));
        egui::Grid::new(("details", meta.id.as_str()))
            .num_columns(2)
            .spacing([30.0, 6.0])
            .show(ui, |ui| {
                ui.label(RichText::new("Backend").small().color(DIM));
                ui.label(meta.backend.label());
                ui.end_row();

                ui.label(RichText::new("Bus").small().color(DIM));
                ui.label(&meta.bus);
                ui.end_row();

                ui.label(RichText::new("Zonas").small().color(DIM));
                ui.label(meta.zones.len().to_string());
                ui.end_row();

                ui.label(RichText::new("ID").small().color(DIM));
                ui.monospace(&meta.id);
                ui.end_row();

                ui.label(RichText::new("Límite de bus").small().color(DIM));
                ui.label(format!(
                    "{} ms",
                    self.core.devices.bus_interval().as_millis()
                ));
                ui.end_row();
            });
    }

    fn status_bar(&mut self, ui: &mut egui::Ui) {
        egui::Panel::bottom("status").show(ui, |ui| {
            ui.add_space(2.0);
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(format!(
                        "{} dispositivos",
                        self.core.devices.entries().len()
                    ))
                    .small()
                    .color(DIM),
                );
                ui.separator();
                ui.label(
                    RichText::new(format!(
                        "bus {} ms",
                        self.core.devices.bus_interval().as_millis()
                    ))
                    .small()
                    .color(DIM),
                );
                ui.separator();
                ui.label(RichText::new("config.json").small().color(DIM))
                    .on_hover_text(self.core.config_path().display().to_string());

                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if let Some((message, ok)) = &self.status {
                        let color = if *ok { GREEN } else { RED };
                        ui.label(RichText::new(message).small().color(color));
                    }
                });
            });
            ui.add_space(2.0);
        });
    }

    fn startup_window(&mut self, ctx: &egui::Context) {
        if !self.show_startup {
            return;
        }

        let mut open = self.show_startup;
        let mut enabled = self.startup_enabled;
        let mut method = self.startup_method.clone();
        let mut apply = false;
        let current = self.startup_status.summary().to_owned();

        egui::Window::new("Inicio automático")
            .open(&mut open)
            .resizable(false)
            .show(ctx, |ui| {
                ui.label("Arranca sin ventana y aplica lo guardado al entrar en Windows.");
                ui.add_space(6.0);
                ui.label(
                    RichText::new(format!("Estado actual: {current}"))
                        .small()
                        .color(DIM),
                );
                ui.add_space(8.0);
                ui.checkbox(&mut enabled, "Iniciar rgb-lite con Windows");
                ui.add_space(4.0);
                ui.radio_value(
                    &mut method,
                    StartupMethod::Run,
                    "Clave Run (sin administrador)",
                );
                ui.radio_value(&mut method, StartupMethod::Task, "Tarea programada elevada");
                ui.label(
                    RichText::new(
                        "La tarea elevada pide UAC una sola vez y es la única forma de \
                         acceder a SMBus sin volver a pedirlo en cada inicio.",
                    )
                    .small()
                    .color(DIM),
                );
                ui.add_space(8.0);
                let label = if enabled { "Activar" } else { "Desactivar" };
                if ui.button(label).clicked() {
                    apply = true;
                }
            });

        self.show_startup = open;

        if apply {
            let exe = match std::env::current_exe() {
                Ok(exe) => exe,
                Err(error) => {
                    self.set_status(format!("No se pudo localizar el .exe: {error}"), false);
                    return;
                }
            };

            match startup::set_startup(enabled, method.clone(), &exe, self.core.mock) {
                Ok(message) => {
                    self.startup_enabled = enabled;
                    self.startup_method = method.clone();
                    self.core.set_startup_prefs(enabled, method);
                    if let Err(error) = self.core.save() {
                        self.set_status(format!("{message} (aviso: {error})"), true);
                    } else {
                        self.set_status(message, true);
                    }
                }
                Err(error) => self.set_status(error, false),
            }
            self.startup_status = startup::detect();
        }
    }

    fn handle_commands(&mut self, ctx: &egui::Context) {
        loop {
            let command = { self.commands.lock().pop_front() };
            let Some(command) = command else {
                break;
            };

            match command {
                TrayCommand::Open => {
                    ctx.send_viewport_cmd(ViewportCommand::Visible(true));
                    ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
                    ctx.send_viewport_cmd(ViewportCommand::Focus);
                }
                TrayCommand::Reapply => match self.core.reload_and_apply() {
                    Ok(()) => {
                        self.sync_selection();
                        self.set_status("Configuración recargada y aplicada.", true);
                    }
                    Err(error) => self.set_status(error, false),
                },
                TrayCommand::Off => {
                    self.core.off_now();
                    self.set_status("Luces apagadas desde la bandeja (sin guardar).", true);
                }
                TrayCommand::Quit => {
                    self.quitting = true;
                    ctx.send_viewport_cmd(ViewportCommand::Close);
                }
            }
            ctx.request_repaint();
        }
    }
}

impl eframe::App for RgbApp {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if ctx.input(|input| input.viewport().close_requested()) && !self.quitting {
            // Sin bandeja, cerrar debe cerrar de verdad: ocultar la ventana
            // dejaría el proceso inaccesible.
            if self.tray.is_some() {
                ctx.send_viewport_cmd(ViewportCommand::CancelClose);
                ctx.send_viewport_cmd(ViewportCommand::Visible(false));
                if let Some(tray) = &self.tray {
                    let _ = tray.set_tooltip(Some("rgb-lite. Clic para abrir."));
                }
            }
        }

        self.handle_commands(ctx);
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.draw(ui);
    }
}

fn color32(color: ColorRgb) -> Color32 {
    Color32::from_rgb(color.r, color.g, color.b)
}

fn shorten(text: &str, max_chars: usize) -> String {
    let mut chars = text.chars();
    let short: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{short}…")
    } else {
        short
    }
}
