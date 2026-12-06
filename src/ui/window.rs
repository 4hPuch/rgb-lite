//! Interfaz egui. Lienzo minimalista del PC a la izquierda y panel de control
//! compacto a la derecha; las funciones de sistema viven en «Ajustes» y el
//! editor por zona/LED en «Avanzado».

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, TryRecvError};
use std::sync::Arc;
use std::time::{Duration, Instant};

use egui::{
    Align, Align2, Color32, CornerRadius, FontId, Layout, Pos2, Rect, RichText, Sense, Stroke,
    StrokeKind, Vec2, ViewportCommand,
};
use tray_icon::TrayIcon;

use crate::aio_display::{self, PreparedAioImage};
use crate::config::schema::{
    AioDisplayConfig, AioFit, AppConfig, EffectsConfig, SceneConfig, StartupMethod,
    TemperatureLayout, TemperatureOverlayConfig, DEFAULT_PALETTE as PRESETS,
};
use crate::config::startup::{self, StartupStatus};
use crate::controller::Core;
use crate::hal::{ColorRgb, DeviceType, LedMode, OverlayState, ZoneState};

use super::pc_canvas::{self, PcScene, PcSlot, PcSlotKey, PcZone, ZoneChoice};
use super::tray::{self, CommandQueue, TrayCommand};

const BG: Color32 = Color32::from_rgb(13, 14, 17);
const PANEL: Color32 = Color32::from_rgb(20, 21, 23);
const CARD: Color32 = Color32::from_rgb(24, 26, 31);
const BORDER: Color32 = Color32::from_rgb(38, 41, 48);
const PILL: Color32 = Color32::from_rgb(34, 36, 42);
const ACCENT: Color32 = Color32::from_rgb(47, 91, 234);
const RED: Color32 = Color32::from_rgb(255, 59, 48);
const GREEN: Color32 = Color32::from_rgb(52, 199, 89);
const BLUE: Color32 = Color32::from_rgb(10, 132, 255);
const YELLOW: Color32 = Color32::from_rgb(255, 196, 84);
const DIM: Color32 = Color32::from_rgb(140, 145, 156);
/// Alcance de los controles: un componente, todos los ventiladores, las RAM
/// o todos los slots del PC.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Scope {
    Zone,
    AllFans,
    Ram,
    All,
}

impl Scope {
    const fn label(self) -> &'static str {
        match self {
            Self::Zone => "Componente",
            Self::AllFans => "All Fans",
            Self::Ram => "RAM",
            Self::All => "All",
        }
    }

    fn slots(self, selected: Option<PcSlotKey>) -> Vec<PcSlotKey> {
        match self {
            Self::Zone => selected.into_iter().collect(),
            Self::AllFans => vec![
                PcSlotKey::FrontFan1,
                PcSlotKey::FrontFan2,
                PcSlotKey::RearFan,
            ],
            Self::Ram => vec![PcSlotKey::RamA, PcSlotKey::RamB],
            Self::All => PcSlotKey::ALL.to_vec(),
        }
    }
}

pub fn run(mock: bool) -> Result<(), String> {
    tracing::debug!("ui::window::run: abriendo ventana");
    let icon = egui::IconData {
        rgba: tray::icon_rgba(256),
        width: 256,
        height: 256,
    };

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("RGB-Lite")
            .with_inner_size([1240.0, 800.0])
            .with_min_inner_size([1040.0, 700.0])
            .with_icon(Arc::new(icon)),
        ..Default::default()
    };

    eframe::run_native(
        "rgb-lite",
        options,
        Box::new(move |cc| Ok(Box::new(RgbApp::new(cc, mock)) as Box<dyn eframe::App>)),
    )
    .map_err(|error| format!("no se pudo abrir la ventana: {error}"))
}

/// Bootstrap completo en el hilo de detección. La GUI ya está visible.
fn bootstrap_core(mock: bool) -> Core {
    let mut core = Core::bootstrap(mock, true);

    if !mock {
        match core.ensure_auto_start() {
            Ok(Some(message)) => tracing::info!("{message}"),
            Ok(None) => {}
            Err(error) => {
                let already_configured = core.config.read().startup.configured;
                if already_configured {
                    tracing::debug!("no se pudo refrescar el inicio automático: {error}");
                } else {
                    core.warnings.push(format!(
                        "No se pudo activar el inicio automático: {error}. Abre «Ajustes» \
                         (...) para reintentarlo."
                    ));
                }
            }
        }
    }

    core
}

struct RgbApp {
    core: Option<Arc<Core>>,
    detection: Option<Receiver<Core>>,
    detecting: bool,
    detect_started: Instant,
    detection_error: Option<String>,
    tray: Option<TrayIcon>,
    commands: CommandQueue,
    selected: Option<String>,
    selected_slot: Option<PcSlotKey>,
    selected_zone: Option<PcZone>,
    scope: Scope,
    sync_all: bool,
    speed: u8,
    custom_color: ColorRgb,
    color_seed: Option<ColorRgb>,
    custom_dirty: bool,
    ui_dirty: bool,
    undo: Vec<AppConfig>,
    redo: Vec<AppConfig>,
    last_snapshot: Instant,
    show_doctor: bool,
    doctor: Option<crate::diagnostics::Report>,
    show_scenes: bool,
    scenes_loaded: bool,
    scenes: Vec<SceneConfig>,
    tray_scenes: Vec<String>,
    new_scene: String,
    show_effects: bool,
    effects_audio_gain: u16,
    effects_ambilight_saturation: u8,
    effects_loaded: bool,
    show_aio: bool,
    aio_source: Option<PathBuf>,
    aio_image: Option<PreparedAioImage>,
    aio_texture: Option<egui::TextureHandle>,
    aio_fit: AioFit,
    aio_offset_x: i16,
    aio_offset_y: i16,
    aio_original_source: Option<PathBuf>,
    aio_preview_source: Option<image::DynamicImage>,
    aio_preview_frames: Vec<aio_display::PreviewFrame>,
    aio_preview_index: usize,
    aio_preview_next: Instant,
    aio_last_drag_refresh: Instant,
    aio_brightness: u8,
    aio_rotation: u16,
    aio_temperatures: TemperatureOverlayConfig,
    aio_temperature_snapshot: crate::sensors::TemperatureSnapshot,
    aio_temperature_rx: Receiver<crate::sensors::TemperatureSnapshot>,
    aio_overlay_dragging: bool,
    aio_status: Option<(String, bool)>,
    aio_busy: bool,
    aio_rx: Option<Receiver<Result<(), String>>>,
    aio_preparing: bool,
    aio_prepare_rx: Option<Receiver<Result<(PathBuf, PreparedAioImage), String>>>,
    aio_prepare_source: Option<PathBuf>,
    aio_auto_sending: bool,
    aio_auto_rx: Option<Receiver<Result<(), String>>>,
    aio_last_auto_send: Instant,
    aio_pending: Option<AioDisplayConfig>,
    aio_cancel: Option<Arc<AtomicBool>>,
    aio_started: Instant,
    aio_reset: bool,
    aio_timeout: Duration,
    automation_enabled: bool,
    fallback_scene: String,
    idle_scene: String,
    idle_after: u64,
    api_enabled: bool,
    api_port: u16,
    api_token: String,
    openrgb_enabled: bool,
    openrgb_port: u16,
    ui_time: f32,
    last_tick: Instant,
    tween: HashMap<PcSlotKey, Vec<ColorRgb>>,
    zone: usize,
    led_view: bool,
    warnings: Vec<String>,
    status: Option<(String, bool)>,
    show_profiles: bool,
    show_advanced: bool,
    show_settings: bool,
    show_color: bool,
    profile_name: String,
    profile_list: Vec<String>,
    startup_enabled: bool,
    startup_method: StartupMethod,
    startup_status: StartupStatus,
    quitting: bool,
}

impl RgbApp {
    fn new(cc: &eframe::CreationContext<'_>, mock: bool) -> Self {
        tracing::debug!("RgbApp::new: inicializando UI");
        let mut visuals = egui::Visuals::dark();
        visuals.panel_fill = BG;
        visuals.window_fill = PANEL;
        visuals.extreme_bg_color = Color32::from_rgb(8, 8, 10);
        visuals.faint_bg_color = PILL;
        visuals.selection.bg_fill = ACCENT;
        visuals.widgets.active.bg_fill = ACCENT;
        visuals.widgets.inactive.bg_fill = PILL;
        visuals.widgets.hovered.bg_fill = Color32::from_rgb(48, 48, 54);
        visuals.widgets.inactive.corner_radius = CornerRadius::same(14);
        visuals.widgets.hovered.corner_radius = CornerRadius::same(14);
        visuals.widgets.active.corner_radius = CornerRadius::same(14);
        visuals.window_corner_radius = CornerRadius::same(18);
        visuals.menu_corner_radius = CornerRadius::same(14);
        cc.egui_ctx.set_visuals(visuals);

        cc.egui_ctx.all_styles_mut(|style| {
            style.spacing.item_spacing = Vec2::new(8.0, 7.0);
            style.spacing.button_padding = Vec2::new(10.0, 5.0);
            style.interaction.selectable_labels = false;
            style.text_styles.insert(
                egui::TextStyle::Body,
                egui::FontId::new(14.5, egui::FontFamily::Proportional),
            );
            style.text_styles.insert(
                egui::TextStyle::Button,
                egui::FontId::new(14.0, egui::FontFamily::Proportional),
            );
            style.text_styles.insert(
                egui::TextStyle::Small,
                egui::FontId::new(11.5, egui::FontFamily::Proportional),
            );
            style.text_styles.insert(
                egui::TextStyle::Monospace,
                egui::FontId::new(12.5, egui::FontFamily::Monospace),
            );
        });

        let commands = tray::queue();
        #[cfg(windows)]
        let _hotkeys = crate::hotkeys::start(commands.clone());
        let ctx = cc.egui_ctx.clone();
        let waker: Arc<dyn Fn() + Send + Sync> = Arc::new(move || ctx.request_repaint());

        let mut warnings = Vec::new();
        let tray = match tray::build(commands.clone(), waker, &[]) {
            Ok(tray) => Some(tray),
            Err(error) => {
                warnings.push(error);
                None
            }
        };

        let (tx, rx) = std::sync::mpsc::channel();
        let repaint_ctx = cc.egui_ctx.clone();
        let spawn = std::thread::Builder::new()
            .name("rgb-detect".to_owned())
            .spawn(move || {
                tracing::debug!("worker de detección iniciado");
                let core = bootstrap_core(mock);
                let _ = tx.send(core);
                repaint_ctx.request_repaint();
            });

        let (detection, detecting, detection_error) = match spawn {
            Ok(_) => (Some(rx), true, None),
            Err(error) => (
                None,
                false,
                Some(format!("no se pudo iniciar la detección: {error}")),
            ),
        };

        let (temperature_tx, temperature_rx) = channel();
        let _ = std::thread::Builder::new()
            .name("temperatures".to_owned())
            .spawn(move || {
                let reader = crate::sensors::SensorReader::new();
                let first = reader.read();
                tracing::info!(
                    cpu = ?first.cpu,
                    gpu = ?first.gpu,
                    "temperaturas iniciales"
                );
                let _ = temperature_tx.send(first);
                loop {
                    let _ = temperature_tx.send(reader.read());
                    std::thread::sleep(Duration::from_secs(2));
                }
            });

        Self {
            core: None,
            detection,
            detecting,
            detect_started: Instant::now(),
            detection_error,
            tray,
            commands,
            selected: None,
            selected_slot: None,
            selected_zone: None,
            scope: Scope::Zone,
            sync_all: false,
            speed: 55,
            custom_color: ColorRgb::new(52, 211, 153),
            color_seed: None,
            custom_dirty: false,
            ui_dirty: false,
            undo: Vec::new(),
            redo: Vec::new(),
            last_snapshot: Instant::now(),
            show_doctor: false,
            doctor: None,
            show_scenes: false,
            scenes_loaded: false,
            scenes: Vec::new(),
            tray_scenes: Vec::new(),
            new_scene: String::new(),
            show_effects: false,
            effects_audio_gain: 100,
            effects_ambilight_saturation: 130,
            effects_loaded: false,
            show_aio: false,
            aio_source: None,
            aio_image: None,
            aio_texture: None,
            aio_fit: AioFit::Fill,
            aio_offset_x: 0,
            aio_offset_y: 0,
            aio_original_source: None,
            aio_preview_source: None,
            aio_preview_frames: Vec::new(),
            aio_preview_index: 0,
            aio_preview_next: Instant::now(),
            aio_last_drag_refresh: Instant::now(),
            aio_brightness: 100,
            aio_rotation: 0,
            aio_temperatures: TemperatureOverlayConfig::default(),
            aio_temperature_snapshot: crate::sensors::TemperatureSnapshot::default(),
            aio_temperature_rx: temperature_rx,
            aio_overlay_dragging: false,
            aio_status: None,
            aio_busy: false,
            aio_rx: None,
            aio_preparing: false,
            aio_prepare_rx: None,
            aio_prepare_source: None,
            aio_auto_sending: false,
            aio_auto_rx: None,
            aio_last_auto_send: Instant::now(),
            aio_pending: None,
            aio_cancel: None,
            aio_started: Instant::now(),
            aio_reset: false,
            aio_timeout: Duration::from_secs(20),
            automation_enabled: false,
            fallback_scene: String::new(),
            idle_scene: String::new(),
            idle_after: 300,
            api_enabled: false,
            api_port: 6743,
            api_token: String::new(),
            openrgb_enabled: false,
            openrgb_port: 6742,
            ui_time: 0.0,
            last_tick: Instant::now(),
            tween: HashMap::new(),
            zone: 0,
            led_view: false,
            warnings,
            status: None,
            show_profiles: false,
            show_advanced: false,
            show_settings: false,
            show_color: false,
            profile_name: String::new(),
            profile_list: Vec::new(),
            startup_enabled: false,
            startup_method: StartupMethod::Run,
            startup_status: StartupStatus::default(),
            quitting: false,
        }
    }

    fn poll_detection(&mut self, ctx: &egui::Context) {
        let Some(receiver) = &self.detection else {
            return;
        };

        match receiver.try_recv() {
            Ok(core) => {
                self.detection = None;
                self.detecting = false;
                self.install_core(core);
                ctx.request_repaint();
            }
            Err(TryRecvError::Empty) => {
                ctx.request_repaint_after(Duration::from_millis(100));
            }
            Err(TryRecvError::Disconnected) => {
                self.detection = None;
                self.detecting = false;
                self.detection_error =
                    Some("la detección terminó sin devolver dispositivos".to_owned());
                ctx.request_repaint();
            }
        }
    }

    fn install_core(&mut self, core: Core) {
        let core = Arc::new(core);
        let mut warnings = core.warnings.clone();
        warnings.extend(self.warnings.iter().cloned());
        self.warnings = warnings;
        tracing::info!(
            dispositivos = core.devices.entries().len(),
            "detección completada; interfaz lista"
        );

        let configured_method = core.config.read().startup.method.clone();
        let status = startup::detect();
        self.startup_enabled = status.run_key || status.task;
        self.startup_method = if status.task {
            StartupMethod::Task
        } else {
            configured_method
        };
        self.startup_status = status;
        self.speed = core.config.read().pc.speed.clamp(0, 100);
        {
            let effects = core.config.read().effects.clone();
            self.effects_audio_gain = effects.audio_gain;
            self.effects_ambilight_saturation = effects.ambilight_saturation;
            self.effects_loaded = true;
        }
        {
            let aio = core.config.read().aio_display.clone();
            self.aio_brightness = aio.brightness;
            self.aio_rotation = aio.rotation;
            self.aio_fit = aio.fit;
            self.aio_offset_x = aio.offset_x;
            self.aio_offset_y = aio.offset_y;
            self.aio_temperatures = aio.temperatures;
            if let Some(path) = aio.last_image {
                let path = resolve_aio_path(&path);
                if path.exists() {
                    self.load_aio_image_path(&path, false);
                }
            } else if let Ok(image) = aio_display::default_image() {
                self.aio_image = Some(image);
                self.aio_preview_source = None;
                self.aio_texture = None;
            }
        }
        self.custom_color = core
            .config
            .read()
            .pc
            .custom_color
            .clone()
            .and_then(|hex| ColorRgb::from_hex(&hex))
            .unwrap_or_else(|| ColorRgb::new(52, 211, 153));

        self.scenes = core.config.read().automation.scenes.clone();
        core.start_services();
        self.core = Some(core);
        self.sync_tray_scenes();
        self.sync_selection();
        if self.selected_zone.is_none() {
            let scene = PcScene::build(self.core.as_ref().expect("core recién instalado"), 0.0);
            if scene
                .slot(PcSlotKey::Aio)
                .map(|slot| slot.is_mapped())
                .unwrap_or(false)
            {
                self.select_zone(PcZone::Aio, &scene);
            } else if let Some(slot) = scene.slots.iter().find(|slot| slot.is_mapped()) {
                self.select_zone(
                    match slot.key {
                        PcSlotKey::FrontFan1 => PcZone::Side1,
                        PcSlotKey::FrontFan2 => PcZone::Bottom1,
                        PcSlotKey::RearFan => PcZone::Top1,
                        PcSlotKey::RamA => PcZone::RamA,
                        PcSlotKey::RamB => PcZone::RamB,
                        PcSlotKey::Gpu => PcZone::Gpu,
                        _ => PcZone::Aio,
                    },
                    &scene,
                );
            }
        }
    }

    fn sync_selection(&mut self) {
        let Some(core) = self.core.clone() else {
            return;
        };

        let ids: Vec<String> = core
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
        // Al hacer clic en un componente sin asignar no hay dispositivo
        // seleccionado, pero queremos conservar esa ranura para poder asignarla.
        let keep_unmapped = self.selected.is_none() && self.selected_slot.is_some();

        if !valid && !keep_unmapped {
            let last = core.config.read().last_device.clone();
            self.selected = ids
                .first()
                .cloned()
                .or_else(|| last.filter(|id| ids.contains(id)));
            self.zone = 0;
        }

        if let Some(id) = &self.selected {
            if let Some(entry) = core
                .devices
                .entries()
                .iter()
                .find(|entry| &entry.meta.id == id)
            {
                let last_zone = entry.meta.zones.len().saturating_sub(1);
                self.zone = self.zone.min(last_zone);
            }
        }

        let scene = PcScene::build(&core, 0.0);
        if let Some(id) = &self.selected {
            if let Some(slot) = scene
                .slots
                .iter()
                .find(|slot| slot.device_id.as_deref() == Some(id.as_str()))
            {
                self.selected_slot = Some(slot.key);
                self.zone = slot.zone;
                return;
            }
            if let Some(keyboard) = &scene.keyboard {
                if keyboard.device_id.as_deref() == Some(id.as_str()) {
                    self.selected_slot = Some(PcSlotKey::Keyboard);
                    return;
                }
            }
        }

        if self.selected_slot.is_none() {
            let preferred = [
                PcSlotKey::Gpu,
                PcSlotKey::RamA,
                PcSlotKey::RamB,
                PcSlotKey::Aio,
                PcSlotKey::FrontFan1,
            ];
            if let Some(slot) = preferred
                .iter()
                .find_map(|key| scene.slot(*key))
                .filter(|slot| slot.is_mapped())
            {
                self.selected_slot = Some(slot.key);
                self.selected = slot.device_id.clone();
                self.zone = slot.zone;
            }
        }
    }

    fn build_scene(&self, time: f32) -> Option<PcScene> {
        self.core.as_ref().map(|core| PcScene::build(core, time))
    }

    fn select_slot(&mut self, key: PcSlotKey, scene: &PcScene) {
        self.selected_slot = Some(key);
        if let Some(zone) = self.selected_zone {
            if zone.slot() != key {
                self.selected_zone = None;
            }
        }
        let slot = if key == PcSlotKey::Keyboard {
            scene.keyboard.as_ref()
        } else {
            scene.slot(key)
        };

        if let Some(slot) = slot {
            if slot.is_mapped() {
                self.selected = slot.device_id.clone();
                self.zone = slot.zone;
                self.led_view = false;
                if let Some(core) = &self.core {
                    if let Some(id) = &self.selected {
                        core.set_last_device(id);
                    }
                }
            } else {
                self.selected = None;
            }
        }
    }

    fn sync_slot_with_selection(&mut self, scene: &PcScene) {
        if let Some(key) = self.selected_slot {
            if let Some(slot) = scene.slot(key) {
                if slot.is_mapped()
                    && slot.device_id.as_deref() == self.selected.as_deref()
                    && slot.zone == self.zone
                {
                    return;
                }
            }
        }

        if let Some(slot) = scene.slots.iter().find(|slot| {
            slot.is_mapped()
                && slot.device_id.as_deref() == self.selected.as_deref()
                && slot.zone == self.zone
        }) {
            self.selected_slot = Some(slot.key);
            return;
        }
        if let Some(keyboard) = &scene.keyboard {
            if keyboard.device_id.as_deref() == self.selected.as_deref() {
                self.selected_slot = Some(PcSlotKey::Keyboard);
            }
        }
    }

    fn set_status(&mut self, message: impl Into<String>, ok: bool) {
        self.status = Some((message.into(), ok));
    }

    fn persist(&mut self, announce: bool) {
        let Some(core) = self.core.clone() else {
            return;
        };
        core.config.write().pc.speed = self.speed;
        core.config.write().pc.custom_color = Some(self.custom_color.to_hex());
        self.ui_dirty = false;
        match core.save() {
            Ok(()) => {
                if announce {
                    self.set_status("Guardado en config.json y aplicado.", true);
                }
            }
            Err(error) => self.set_status(error, false),
        }
    }

    fn save(&mut self) {
        self.persist(true);
    }

    fn draw(&mut self, ui: &mut egui::Ui, frame: &eframe::Frame) {
        if self.core.is_none() {
            self.splash(ui);
            return;
        }

        if !ui.ctx().memory(|memory| memory.focused().is_some()) {
            let (undo, redo) = ui.input(|input| {
                (
                    input.modifiers.command && input.key_pressed(egui::Key::Z),
                    input.modifiers.command && input.key_pressed(egui::Key::Y),
                )
            });
            if undo {
                self.undo();
            }
            if redo {
                self.redo();
            }

            let scene_index = ui.input(|input| {
                if !input.modifiers.command {
                    return None;
                }
                [
                    egui::Key::Num1,
                    egui::Key::Num2,
                    egui::Key::Num3,
                    egui::Key::Num4,
                    egui::Key::Num5,
                    egui::Key::Num6,
                    egui::Key::Num7,
                    egui::Key::Num8,
                    egui::Key::Num9,
                ]
                .into_iter()
                .position(|key| input.key_pressed(key))
            });
            if let Some(index) = scene_index {
                if let Some(core) = &self.core {
                    let name = core
                        .config
                        .read()
                        .automation
                        .scenes
                        .get(index)
                        .map(|scene| scene.name.clone());
                    if let Some(name) = name {
                        if let Err(error) = core.load_profile(&name, false) {
                            self.set_status(error, false);
                        }
                    }
                }
            }
        }

        self.sync_selection();

        let now = Instant::now();
        let dt = (now - self.last_tick).as_secs_f32().clamp(0.0, 0.10);
        self.last_tick = now;
        let speed = 0.35 + self.speed as f32 / 100.0 * 1.25;
        self.ui_time += dt * speed;

        let mut scene = match self.build_scene(self.ui_time) {
            Some(scene) => scene,
            None => return,
        };
        self.tween_scene(&mut scene, dt);
        self.sync_slot_with_selection(&scene);

        egui::CentralPanel::default()
            .frame(egui::Frame::NONE.fill(BG))
            .show(ui, |ui| {
                let full = ui.available_size();
                let margin = 18.0;
                let panel_width = 384.0;
                let gap = 18.0;
                let left_width = (full.x - panel_width - gap - margin * 2.0).max(320.0);
                let content_height = (full.y - margin * 2.0).max(320.0);

                ui.add_space(margin);
                ui.with_layout(Layout::left_to_right(Align::Min), |ui| {
                    ui.add_space(margin);
                    ui.allocate_ui(Vec2::new(left_width, content_height), |ui| {
                        if let Some(zone) = pc_canvas::show(ui, &scene, self.selected_zone) {
                            self.select_zone(zone, &scene);
                        }
                    });
                    ui.add_space(gap);
                    ui.allocate_ui(Vec2::new(panel_width, content_height), |ui| {
                        self.panel(ui, &scene);
                    });
                });
            });

        self.settings_window(ui.ctx());
        self.profiles_window(ui.ctx());
        self.advanced_window(ui.ctx());
        self.color_window(ui.ctx());
        self.doctor_window(ui.ctx());
        self.scenes_window(ui.ctx());
        self.effects_window(ui.ctx());
        self.aio_window(ui.ctx(), frame);
        self.poll_aio(ui.ctx());
        if self.show_aio {
            self.tick_aio_preview(ui.ctx());
        }

        // Una imagen soltada sobre la ventana se prepara para el LCD de la AIO.
        let dropped = ui.ctx().input(|input| {
            input
                .raw
                .dropped_files
                .iter()
                .map(|file| file.path().to_path_buf())
                .collect::<Vec<_>>()
        });
        if let Some(path) = dropped.iter().find(|path| path.is_file()) {
            self.load_aio_image_path(path, true);
            self.show_aio = true;
        }

        // Guardado automático al terminar una interacción (clic, arrastre,
        // selector de color): así el color personalizado y el resto de cambios
        // quedan registrados sin un botón extra.
        if ui.input(|input| input.pointer.any_released())
            && (self.ui_dirty
                || self
                    .core
                    .as_ref()
                    .map(|core| core.is_dirty())
                    .unwrap_or(false))
        {
            self.persist(false);
        }

        ui.ctx().request_repaint_after(Duration::from_millis(16));
    }

    /// Interpola los colores mostrados hacia el estado real de cada zona.
    fn tween_scene(&mut self, scene: &mut PcScene, dt: f32) {
        let factor = (dt / 0.30).clamp(0.0, 1.0);
        for slot in &mut scene.slots {
            let entry = self
                .tween
                .entry(slot.key)
                .or_insert_with(|| slot.samples.clone());
            if entry.len() != slot.samples.len() {
                entry.clone_from(&slot.samples);
            }
            for (display, target) in entry.iter_mut().zip(slot.samples.iter()) {
                *display = ColorRgb::new(
                    lerp_channel(display.r, target.r, factor),
                    lerp_channel(display.g, target.g, factor),
                    lerp_channel(display.b, target.b, factor),
                );
            }
            slot.samples.clone_from(entry);
        }
    }

    fn select_zone(&mut self, zone: PcZone, scene: &PcScene) {
        self.scope = Scope::Zone;
        self.selected_zone = Some(zone);
        self.select_slot(zone.slot(), scene);
    }

    fn splash(&mut self, ui: &mut egui::Ui) {
        egui::CentralPanel::default().show(ui, |ui| {
            ui.vertical_centered(|ui| {
                ui.add_space((ui.available_height() * 0.20).max(40.0));
                ui.label(RichText::new("rgb").size(42.0).strong().color(BLUE));
                ui.label(
                    RichText::new("lite")
                        .size(30.0)
                        .color(Color32::from_gray(190)),
                );
                ui.add_space(20.0);
                ui.add(egui::Spinner::new().size(30.0));
                ui.add_space(14.0);

                let (message, color) = match (&self.detection_error, self.detecting) {
                    (Some(error), _) => (error.as_str(), RED),
                    (None, true) => ("Detectando hardware…", Color32::from_gray(215)),
                    (None, false) => ("Sin dispositivos detectados", YELLOW),
                };
                ui.label(RichText::new(message).size(17.0).color(color));

                if self.detecting {
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new(format!(
                            "{:.1} s · RAM DDR5 · GPU · placa · teclado",
                            self.detect_started.elapsed().as_secs_f32()
                        ))
                        .small()
                        .color(DIM),
                    );
                }

                ui.add_space(24.0);
                if ui.button("Salir").clicked() {
                    self.quitting = true;
                    ui.ctx().send_viewport_cmd(ViewportCommand::Close);
                    crate::schedule_forced_exit(5);
                }
            });
        });
    }

    fn panel(&mut self, ui: &mut egui::Ui, scene: &PcScene) {
        let rect = ui.available_rect_before_wrap();
        ui.painter()
            .rect_filled(rect, CornerRadius::same(22), PANEL);
        ui.painter().rect_stroke(
            rect,
            CornerRadius::same(22),
            Stroke::new(1.0, BORDER),
            StrokeKind::Inside,
        );
        let inner = rect.shrink(20.0);
        let footer_height = 26.0;
        let content = Rect::from_min_max(
            inner.min,
            Pos2::new(inner.max.x, inner.max.y - footer_height),
        );
        ui.scope_builder(
            egui::UiBuilder::new()
                .max_rect(content)
                .layout(Layout::top_down(Align::Min)),
            |ui| {
                ui.set_min_height(content.height());
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                    .show(ui, |ui| self.panel_content(ui, scene));
            },
        );

        let divider_y = content.bottom() + 7.0;
        ui.painter().line_segment(
            [
                Pos2::new(inner.left(), divider_y),
                Pos2::new(inner.right(), divider_y),
            ],
            Stroke::new(1.0, Color32::from_rgb(32, 35, 42)),
        );

        let devices = self
            .core
            .as_ref()
            .map(|core| core.devices.entries().len())
            .unwrap_or(0);
        let dirty = self.ui_dirty
            || self
                .core
                .as_ref()
                .map(|core| core.is_dirty())
                .unwrap_or(false);
        let (text, color) = if let Some((message, ok)) = &self.status {
            (message.clone(), if *ok { GREEN } else { RED })
        } else if dirty {
            (
                "Cambios pendientes".to_owned(),
                Color32::from_rgb(120, 128, 142),
            )
        } else {
            (format!("rgb-lite · {devices} dispositivos"), DIM)
        };
        let footer = Rect::from_min_max(
            Pos2::new(inner.left(), divider_y + 3.0),
            Pos2::new(inner.right(), inner.bottom()),
        );
        ui.scope_builder(
            egui::UiBuilder::new()
                .max_rect(footer)
                .layout(Layout::left_to_right(Align::Center)),
            |ui| {
                ui.add(egui::Label::new(RichText::new(text).size(9.5).color(color)).truncate());
            },
        );
    }

    fn target_label(&self) -> &'static str {
        match self.scope {
            Scope::Zone => self.selected_zone.map(PcZone::label).unwrap_or("Ninguno"),
            other => other.label(),
        }
    }

    fn target_slot<'a>(&self, scene: &'a PcScene) -> Option<&'a PcSlot> {
        let key = match self.scope {
            Scope::AllFans => Some(PcSlotKey::FrontFan1),
            Scope::Ram => Some(PcSlotKey::RamA),
            Scope::All => Some(PcSlotKey::Aio),
            Scope::Zone => self.selected_zone.map(PcZone::slot).or(self.selected_slot),
        }?;
        if key == PcSlotKey::Keyboard {
            scene.keyboard.as_ref()
        } else {
            scene.slot(key)
        }
    }

    fn panel_content(&mut self, ui: &mut egui::Ui, scene: &PcScene) {
        let Some(core) = self.core.clone() else {
            return;
        };
        let label = self.target_label();
        let slot = self.target_slot(scene);
        let state = slot.and_then(|slot| slot.state);
        let mapped = slot.map(|slot| slot.is_mapped()).unwrap_or(false);

        ui.horizontal(|ui| {
            emblem(ui, 36.0);
            ui.add_space(2.0);
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 1.0;
                ui.label(RichText::new("RGB-Lite").size(20.0).strong());
                ui.label(
                    RichText::new("Portable Hardware Lighting")
                        .size(9.0)
                        .color(DIM),
                );
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if sync_pill(ui, self.sync_all).clicked() {
                    self.sync_all = !self.sync_all;
                    if self.sync_all {
                        if let Some(state) = state {
                            core.set_all_devices(state);
                            self.set_status("Sincronizado con todos los dispositivos.", true);
                        }
                    }
                }
                ui.add_space(4.0);
                if icon_pill(ui, "···").on_hover_text("Ajustes").clicked() {
                    self.show_settings = true;
                }
            });
        });

        ui.add_space(11.0);
        divider(ui);
        ui.add_space(11.0);

        ui.horizontal(|ui| {
            ui.label(
                RichText::new("OBJETIVO ACTIVO")
                    .size(8.5)
                    .strong()
                    .color(DIM),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if self.selected_zone == Some(PcZone::Aio) {
                    let info = core.aio_display_info();
                    let detected = info.is_some();
                    let label = if detected { "LCD 240×320" } else { "LCD" };
                    let color = if detected { GREEN } else { DIM };
                    let hover = info.as_ref().map(|info| info.label()).unwrap_or_else(|| {
                        "No se detecta la pantalla CP3. Abrir para buscar".to_owned()
                    });
                    if ui
                        .add(
                            egui::Button::new(RichText::new(label).size(8.5).color(color))
                                .fill(PILL)
                                .corner_radius(10)
                                .min_size(Vec2::new(64.0, 18.0)),
                        )
                        .on_hover_text(hover)
                        .clicked()
                    {
                        self.show_aio = true;
                    }
                    ui.add_space(5.0);
                }
                target_badge(ui, label);
            });
        });
        ui.add_space(7.0);
        target_card(ui, label, state, mapped);

        if !mapped {
            if let Some(slot) = slot {
                ui.add_space(12.0);
                self.assignment(ui, scene, slot.key);
            }
            return;
        }

        ui.add_space(9.0);
        let gap = 8.0;
        let quick_width = ((ui.available_width() - gap * 2.0) / 3.0).max(58.0);
        ui.horizontal(|ui| {
            for (scope, text) in [
                (Scope::AllFans, "All Fans (10)"),
                (Scope::Ram, "RAM (2)"),
                (Scope::All, "All (14)"),
            ] {
                if action_button(ui, quick_width, text, self.scope == scope).clicked() {
                    self.scope = scope;
                    self.selected_zone = None;
                }
            }
        });

        ui.add_space(15.0);
        ui.horizontal(|ui| {
            ui.label(RichText::new("COLOR RGB").size(8.5).strong().color(DIM));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.label(
                    RichText::new("Transición suave activa")
                        .size(8.5)
                        .color(Color32::from_rgb(92, 100, 116)),
                );
            });
        });
        ui.add_space(6.0);

        let current = state.map(|state| state.color).unwrap_or(ColorRgb::BLACK);
        if custom_color_card(ui, self.custom_color, current == self.custom_color) {
            self.color_seed = Some(self.custom_color);
            self.show_color = true;
        }

        ui.add_space(8.0);
        let mut palette = core.palette();
        if palette.is_empty() {
            palette = PRESETS
                .iter()
                .filter_map(|hex| ColorRgb::from_hex(hex))
                .collect();
        }
        let mut new_color = None;
        let count = palette.len().max(1) as f32;
        let gap = 6.0;
        let size = ((ui.available_width() - gap * (count - 1.0)) / count).clamp(24.0, 46.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            for color in palette {
                if swatch_square(ui, color, current == color, size) {
                    new_color = Some(color);
                }
            }
        });
        if let Some(color) = new_color {
            self.apply_selected(scene, |state| state.color = color);
        }

        ui.add_space(13.0);
        let current_mode = state.map(|state| state.mode);
        let mut new_mode = None;
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("MODO DE ILUMINACIÓN")
                    .size(8.5)
                    .strong()
                    .color(DIM),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.menu_button(RichText::new("Más efectos").size(8.5).color(DIM), |ui| {
                    for mode in [LedMode::Gradient, LedMode::Comet, LedMode::Chase] {
                        if ui
                            .selectable_label(current_mode == Some(mode), effect_name(mode))
                            .clicked()
                        {
                            new_mode = Some(mode);
                            ui.close();
                        }
                    }
                    ui.separator();
                    for mode in [
                        LedMode::AudioPulse,
                        LedMode::AudioBars,
                        LedMode::Ambilight,
                        LedMode::AmbilightEdge,
                    ] {
                        if ui
                            .selectable_label(current_mode == Some(mode), effect_name(mode))
                            .clicked()
                        {
                            new_mode = Some(mode);
                            ui.close();
                        }
                    }
                    ui.separator();
                    if ui.button("Ajustes de efectos…").clicked() {
                        self.show_effects = true;
                        ui.close();
                    }
                });
            });
        });
        ui.add_space(6.0);
        let mode_width = ((ui.available_width() - gap * 2.0) / 3.0).max(64.0);
        let half_width = ((ui.available_width() - gap) / 2.0).max(74.0);
        ui.horizontal(|ui| {
            for (mode, name) in [
                (LedMode::Static, "Static"),
                (LedMode::Breathing, "Breathing"),
                (LedMode::Rainbow, "RainbowCycle"),
            ] {
                if action_button(ui, mode_width, name, current_mode == Some(mode)).clicked() {
                    new_mode = Some(mode);
                }
            }
        });
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            for (mode, name) in [(LedMode::Wave, "ColorWave"), (LedMode::Off, "Off")] {
                if action_button(ui, half_width, name, current_mode == Some(mode)).clicked() {
                    new_mode = Some(mode);
                }
            }
        });
        if let Some(mode) = new_mode {
            self.apply_selected(scene, |state| state.mode = mode);
        }

        ui.add_space(12.0);
        self.devices_section(ui, scene);

        ui.add_space(12.0);
        self.light_card(ui, scene, state);
    }

    fn devices_section(&mut self, ui: &mut egui::Ui, scene: &PcScene) {
        let Some(core) = self.core.clone() else {
            return;
        };
        let entries = core.devices.entries();
        let mut chips = Vec::new();
        for entry in entries {
            let same_type = entries
                .iter()
                .filter(|other| other.meta.device_type == entry.meta.device_type)
                .count();
            let index = entries
                .iter()
                .take_while(|other| other.meta.id != entry.meta.id)
                .filter(|other| other.meta.device_type == entry.meta.device_type)
                .count()
                + 1;
            let color = core
                .zone_state(&entry.meta.id, 0)
                .map(|state| state.color)
                .unwrap_or(ColorRgb::BLACK);
            chips.push(DeviceChip {
                id: entry.meta.id.clone(),
                label: chip_label(entry, index, same_type),
                name: entry.meta.name.clone(),
                kind: entry.meta.device_type.label(),
                zones: entry.meta.zones.len(),
                color,
                enabled: core.device_enabled(&entry.meta.id),
            });
        }

        ui.horizontal(|ui| {
            ui.label(RichText::new("DISPOSITIVOS").size(8.5).strong().color(DIM));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.label(
                    RichText::new(format!("{}", chips.len()))
                        .size(9.0)
                        .color(DIM),
                );
            });
        });
        ui.add_space(6.0);

        let mut clicked = None;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = Vec2::new(6.0, 6.0);
            for chip in &chips {
                if device_chip(ui, chip).clicked() {
                    clicked = Some(chip.id.clone());
                }
            }
        });

        if let Some(id) = clicked {
            self.open_device(&id, scene);
        }
    }

    fn open_device(&mut self, id: &str, scene: &PcScene) {
        self.selected = Some(id.to_owned());
        self.zone = 0;
        if let Some(slot) = scene
            .slots
            .iter()
            .find(|slot| slot.device_id.as_deref() == Some(id))
        {
            if let Some(zone) = zone_for_slot(slot.key) {
                self.select_zone(zone, scene);
                return;
            }
        }
        self.show_advanced = true;
    }

    fn light_card(&mut self, ui: &mut egui::Ui, scene: &PcScene, state: Option<ZoneState>) {
        let brightness = state.map(|state| state.brightness).unwrap_or(0);
        let factor = 0.35 + self.speed as f32 / 100.0 * 1.25;
        let card_width = ui.available_width();
        egui::Frame::NONE
            .fill(CARD)
            .stroke(Stroke::new(1.0, BORDER))
            .corner_radius(11)
            .inner_margin(egui::Margin::symmetric(12, 8))
            .show(ui, |ui| {
                ui.set_min_width(card_width - 26.0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Brillo").size(10.0));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(
                            RichText::new(format!("{brightness}%"))
                                .size(9.5)
                                .strong()
                                .color(Color32::from_rgb(225, 228, 235)),
                        );
                    });
                });
                let mut value = brightness;
                if minimal_slider(ui, &mut value) {
                    self.apply_selected(scene, |state| state.brightness = value);
                }
                ui.add_space(5.0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Velocidad de animación").size(10.0));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(
                            RichText::new(format!("{factor:.1}x"))
                                .size(9.5)
                                .strong()
                                .color(Color32::from_rgb(225, 228, 235)),
                        );
                    });
                });
                let mut speed = self.speed;
                if minimal_slider(ui, &mut speed) {
                    self.speed = speed;
                    self.ui_dirty = true;
                }
            });
    }

    fn assignment(&mut self, ui: &mut egui::Ui, scene: &PcScene, key: PcSlotKey) {
        let Some(core) = self.core.clone() else {
            return;
        };
        let Some(config_key) = key.config_key() else {
            ui.add_space(16.0);
            ui.label(
                RichText::new("No hay hardware de este tipo conectado.")
                    .size(11.5)
                    .color(DIM),
            );
            return;
        };

        ui.add_space(16.0);
        ui.label(RichText::new("Sin zona asignada.").size(11.5).color(DIM));
        ui.label(
            RichText::new("Elige qué header controla este componente (JARGB 1, JARGB 2, etc.).")
                .size(10.5)
                .color(DIM),
        );
        ui.add_space(4.0);

        let mut pick: Option<ZoneChoice> = None;
        ui.menu_button(RichText::new("Asignar zona…").size(11.5), |ui| {
            for choice in &scene.choices {
                if ui.button(choice.label()).clicked() {
                    pick = Some(choice.clone());
                    ui.close();
                }
            }
        });

        if let Some(choice) = pick {
            core.assign_pc_slot(config_key, &choice.device_id, choice.zone);
            self.selected = Some(choice.device_id.clone());
            self.zone = choice.zone;
            self.selected_slot = Some(key);
            self.set_status(
                "Componente asignado. Pulsa Guardar y aplicar para conservarlo.",
                true,
            );
        }

        if core.pc_slot(config_key).is_some() {
            if ui.button("Quitar asignación").clicked() {
                core.clear_pc_slot(config_key);
                self.set_status("Asignación eliminada.", true);
            }
        }

        ui.add_space(14.0);
        if ui
            .add(
                egui::Button::new(
                    RichText::new("Guardar y aplicar")
                        .size(12.5)
                        .strong()
                        .color(Color32::BLACK),
                )
                .fill(Color32::WHITE)
                .corner_radius(18)
                .min_size(Vec2::new(ui.available_width(), 38.0)),
            )
            .clicked()
        {
            self.save();
        }
        if let Some((message, ok)) = &self.status {
            ui.add_space(4.0);
            ui.label(
                RichText::new(message)
                    .size(10.0)
                    .color(if *ok { GREEN } else { RED }),
            );
        }
    }

    fn apply_selected(&mut self, scene: &PcScene, mut change: impl FnMut(&mut ZoneState)) {
        let Some(core) = self.core.clone() else {
            return;
        };
        self.record_undo(&core);
        let mut updates = Vec::new();
        for key in self.scope.slots(self.selected_slot) {
            let slot = if key == PcSlotKey::Keyboard {
                scene.keyboard.as_ref()
            } else {
                scene.slot(key)
            };
            let Some(slot) = slot else {
                continue;
            };
            let Some((device, zone)) = slot.target() else {
                continue;
            };
            let mut state = core.zone_state(device, zone).unwrap_or_default();
            change(&mut state);
            updates.push((device.to_owned(), zone, state));
        }
        let last = updates.len().saturating_sub(1);
        for (index, (device, zone, state)) in updates.into_iter().enumerate() {
            if self.sync_all && index == last {
                core.update_all_devices(
                    Some(state.color),
                    Some(state.brightness),
                    Some(state.mode),
                    Some(state.overlay),
                );
            } else {
                core.set_zone(&device, zone, state);
            }
        }
    }

    fn record_undo(&mut self, core: &Core) {
        if self.last_snapshot.elapsed() < Duration::from_millis(450) {
            return;
        }
        self.undo.push(core.config.read().clone());
        if self.undo.len() > 40 {
            self.undo.remove(0);
        }
        self.redo.clear();
        self.last_snapshot = Instant::now();
    }

    fn undo(&mut self) {
        let Some(core) = self.core.clone() else {
            return;
        };
        let Some(previous) = self.undo.pop() else {
            return;
        };
        let current = core.config.read().clone();
        self.redo.push(current);
        core.replace_config(previous);
        self.last_snapshot = Instant::now();
        self.set_status("Cambio deshecho.", true);
    }

    fn redo(&mut self) {
        let Some(core) = self.core.clone() else {
            return;
        };
        let Some(next) = self.redo.pop() else {
            return;
        };
        let current = core.config.read().clone();
        self.undo.push(current);
        core.replace_config(next);
        self.last_snapshot = Instant::now();
        self.set_status("Cambio rehecho.", true);
    }

    fn load_scenes(&mut self, core: &Core) {
        let config = core.config.read();
        self.scenes = config.automation.scenes.clone();
        self.automation_enabled = config.automation.enabled;
        self.fallback_scene = config.automation.fallback_scene.clone().unwrap_or_default();
        self.idle_scene = config.automation.idle_scene.clone().unwrap_or_default();
        self.idle_after = config.automation.idle_after_secs;
        self.api_enabled = config.api.enabled;
        self.api_port = config.api.port;
        self.api_token = config.api.token.clone().unwrap_or_default();
        self.openrgb_enabled = config.openrgb.enabled;
        self.openrgb_port = config.openrgb.port;
        self.scenes_loaded = true;
    }

    /// Mantiene el submenú «Escenas» de la bandeja al día.
    fn sync_tray_scenes(&mut self) {
        let names: Vec<String> = self.scenes.iter().map(|scene| scene.name.clone()).collect();
        if names == self.tray_scenes {
            return;
        }
        let result = match &self.tray {
            Some(tray) => tray::refresh_scenes(tray, &names),
            None => Ok(()),
        };
        self.tray_scenes = names;
        if let Err(error) = result {
            self.set_status(error, false);
        }
    }

    /// Aplica los cambios de API/puente al instante, sin reiniciar la app.
    fn apply_services(&mut self, core: &Arc<Core>) {
        {
            let mut config = core.config.write();
            config.api.enabled = self.api_enabled;
            config.api.port = self.api_port;
            config.api.token =
                (!self.api_token.trim().is_empty()).then(|| self.api_token.trim().to_owned());
            config.openrgb.enabled = self.openrgb_enabled;
            config.openrgb.port = self.openrgb_port;
        }
        let mut warnings = core.sync_services();
        if let Err(error) = core.save() {
            warnings.push(error);
        }
        if warnings.is_empty() {
            let api = if self.api_enabled {
                core.api_running()
                    .map(|port| format!("API 127.0.0.1:{port}"))
                    .unwrap_or_else(|| "API sin puerto".to_owned())
            } else {
                "API off".to_owned()
            };
            let bridge = if self.openrgb_enabled {
                core.openrgb_running()
                    .map(|port| format!("OpenRGB 127.0.0.1:{port}"))
                    .unwrap_or_else(|| "OpenRGB sin puerto".to_owned())
            } else {
                "OpenRGB off".to_owned()
            };
            self.set_status(format!("Servicios: {api} · {bridge}."), true);
        } else {
            self.set_status(warnings.join(" · "), false);
        }
    }

    /// Copia la imagen o vídeo elegido a `aio/` y lo prepara para el LCD.
    fn load_aio_image_path(&mut self, path: &Path, store: bool) {
        let path = if store {
            match aio_display::store_image(&crate::config::base_dir(), path) {
                Ok(path) => path,
                Err(error) => {
                    self.aio_status = Some((error, false));
                    return;
                }
            }
        } else {
            path.to_path_buf()
        };
        if store {
            self.aio_fit = AioFit::Fit;
            self.aio_offset_x = 0;
            self.aio_offset_y = 0;
        }
        // Los GIF animados se convierten a MP4 para que el LCD los reproduzca.
        if aio_display::is_animated_gif(&path) {
            self.start_aio_optimize(path);
            return;
        }
        // Un vídeo nuevo (o uno guardado por una versión anterior) se convierte
        // a 240×320/30 fps. Los MP4 ya optimizados se cargan directamente.
        if aio_display::is_video_path(&path) {
            if store || !aio_display::is_optimized_video(&path) {
                self.start_aio_optimize(path);
            } else {
                self.apply_aio_media(path);
            }
            return;
        }
        if aio_display::is_image_path(&path) || aio_display::looks_like_image(&path) {
            self.apply_aio_media(path);
            return;
        }
        // Extensión desconocida: puede ser un vídeo con un nombre raro. Se
        // intenta convertir antes de descartarlo.
        self.start_aio_optimize(path);
    }

    fn install_aio_image(&mut self, mut image: PreparedAioImage) {
        self.aio_preview_frames = std::mem::take(&mut image.preview_frames);
        self.aio_preview_index = 0;
        let delay = self
            .aio_preview_frames
            .first()
            .map(|frame| frame.delay_ms.max(20))
            .unwrap_or(1000);
        self.aio_preview_next = Instant::now() + Duration::from_millis(u64::from(delay));
        self.aio_image = Some(image);
        self.aio_texture = None;
    }

    /// Carga en la vista previa una imagen o un vídeo ya preparado.
    fn apply_aio_media(&mut self, path: PathBuf) {
        match aio_display::prepare_media(&path, self.aio_fit, self.aio_offset_x, self.aio_offset_y)
        {
            Ok(image) => {
                let is_video = image.extension == "mp4";
                self.aio_original_source = if is_video {
                    aio_original_path(&path)
                } else {
                    Some(path.clone())
                };
                self.aio_preview_source = image.preview.clone();
                self.aio_source = Some(path);
                self.install_aio_image(image);
                self.aio_status = Some((
                    if is_video {
                        "Vídeo preparado. Pulsa «Enviar a pantalla».".to_owned()
                    } else {
                        "Imagen preparada. Pulsa «Enviar a pantalla».".to_owned()
                    },
                    true,
                ));
            }
            Err(error) => self.aio_status = Some((error, false)),
        }
    }

    fn aio_source_is_still(&self) -> bool {
        self.aio_source
            .as_ref()
            .map(|path| !aio_display::is_video_path(path) && !aio_display::is_animated_gif(path))
            .unwrap_or(false)
    }

    /// Recalcula solo la imagen estática mientras se arrastra el encuadre.
    fn refresh_aio_preview(&mut self) {
        if self.aio_busy {
            return;
        }
        if self.aio_source_is_still() {
            let Some(path) = self.aio_source.clone() else {
                return;
            };
            match aio_display::prepare_image(
                &path,
                self.aio_fit,
                self.aio_offset_x,
                self.aio_offset_y,
            ) {
                Ok(image) => {
                    self.aio_image = Some(image);
                    self.aio_texture = None;
                }
                Err(error) => self.aio_status = Some((error, false)),
            }
            return;
        }
        let Some(thumbnail) = self.aio_preview_source.clone() else {
            return;
        };
        let rgba = aio_display::render_preview(
            &thumbnail,
            AioFit::Fill,
            self.aio_offset_x,
            self.aio_offset_y,
        );
        if let Some(image) = &mut self.aio_image {
            let (width, height) = rgba.dimensions();
            image.rgba = rgba.into_raw();
            image.width = width;
            image.height = height;
            self.aio_texture = None;
        }
    }

    /// Aplica el encuadre al soltar: las imágenes se recalculan al momento y
    /// los vídeos/GIF se vuelven a convertir con el nuevo recorte.
    fn commit_aio_offset(&mut self) {
        let Some(original) = self.aio_original_source.clone() else {
            self.refresh_aio_preview();
            return;
        };
        if aio_display::is_video_path(&original) || aio_display::is_animated_gif(&original) {
            self.start_aio_optimize(original);
        } else {
            self.refresh_aio_preview();
        }
    }

    fn reset_aio_offset(&mut self) {
        self.aio_offset_x = 0;
        self.aio_offset_y = 0;
        self.commit_aio_offset();
    }

    /// Optimiza el vídeo en segundo plano para que el CP3 no lo reproduzca
    /// lento. Si falla, se mantiene el MP4 original como respaldo.
    fn start_aio_optimize(&mut self, input: PathBuf) {
        if self.aio_busy {
            self.aio_status = Some((
                "Espera a que termine el envío antes de cambiar el contenido.".to_owned(),
                false,
            ));
            return;
        }
        let output = aio_display::optimized_video_path(&input);
        let fit = self.aio_fit;
        let offset_x = self.aio_offset_x;
        let offset_y = self.aio_offset_y;
        let fallback = input.clone();
        let source = input.clone();
        let original = input.clone();
        let thread_output = output.clone();
        let (tx, rx) = channel();
        let spawn = std::thread::Builder::new()
            .name("aio-video-opt".to_owned())
            .spawn(move || {
                let result =
                    aio_display::optimize_video(&input, &thread_output, fit, offset_x, offset_y)
                        .and_then(|()| {
                            aio_display::prepare_media(&thread_output, fit, offset_x, offset_y)
                                .map(|image| (thread_output, image))
                        });
                let _ = tx.send(result);
            });
        match spawn {
            Ok(_) => {
                self.aio_source = Some(source);
                self.aio_original_source = Some(original);
                self.aio_preview_source = None;
                self.aio_preview_frames.clear();
                self.aio_preview_index = 0;
                self.aio_image = None;
                self.aio_texture = None;
                self.aio_prepare_rx = Some(rx);
                self.aio_prepare_source = Some(fallback);
                self.aio_preparing = true;
                self.aio_busy = true;
                self.aio_cancel = None;
                self.aio_started = Instant::now();
                self.aio_timeout = Duration::from_secs(180);
                self.aio_pending = None;
                self.aio_status = Some(("Optimizando vídeo a 240×320 y 30 fps…".to_owned(), true));
            }
            Err(error) => {
                self.aio_status = Some((
                    format!("no se pudo iniciar la optimización: {error}"),
                    false,
                ));
            }
        }
    }

    fn aio_settings(&self) -> AioDisplayConfig {
        let base = crate::config::base_dir();
        let last_image = self.aio_source.as_ref().map(|path| {
            path.strip_prefix(&base)
                .map(|relative| relative.to_string_lossy().to_string())
                .unwrap_or_else(|_| path.display().to_string())
        });
        AioDisplayConfig {
            brightness: self.aio_brightness,
            rotation: self.aio_rotation,
            fit: self.aio_fit,
            offset_x: self.aio_offset_x,
            offset_y: self.aio_offset_y,
            temperatures: self.aio_temperatures.clone(),
            last_image,
        }
    }

    fn ensure_aio_texture(&mut self, ctx: &egui::Context) {
        if self.aio_texture.is_some() {
            return;
        }
        let Some(image) = &self.aio_image else {
            return;
        };
        let color = egui::ColorImage::from_rgba_unmultiplied(
            [image.width as usize, image.height as usize],
            &image.rgba,
        );
        self.aio_texture =
            Some(ctx.load_texture("aio-lcd-preview", color, egui::TextureOptions::LINEAR));
    }

    fn start_aio_send(&mut self, core: &Arc<Core>) {
        if self.aio_busy || self.aio_auto_sending {
            if self.aio_auto_sending {
                self.aio_status = Some((
                    "Actualizando temperaturas; espera un momento…".to_owned(),
                    true,
                ));
            }
            return;
        }
        if self.aio_source.is_none() {
            self.aio_status = Some((
                "Carga una imagen o un vídeo antes de enviar.".to_owned(),
                false,
            ));
            return;
        }
        let Some(info) = core.aio_display_info() else {
            self.aio_status = Some(("No hay pantalla CP3 detectada.".to_owned(), false));
            return;
        };
        let Some(image) = &self.aio_image else {
            self.aio_status = Some(("Elige una imagen primero.".to_owned(), false));
            return;
        };
        let mut data = image.data.clone();
        let mut extension = image.extension;
        if self.aio_temperatures.enabled && extension != "mp4" {
            let Some(mut canvas) =
                image::RgbaImage::from_raw(image.width, image.height, image.rgba.clone())
            else {
                self.aio_status = Some((
                    "No se pudo componer la superposición de temperaturas.".to_owned(),
                    false,
                ));
                return;
            };
            crate::aio_overlay::draw_temperature_overlay(
                &mut canvas,
                &self.aio_temperature_snapshot,
                &self.aio_temperatures,
            );
            match aio_display::encode_canvas(&canvas) {
                Ok((encoded, encoded_extension)) => {
                    data = encoded;
                    extension = encoded_extension;
                }
                Err(error) => {
                    self.aio_status = Some((error, false));
                    return;
                }
            }
        }
        let filename = format!("rgb-lite.{extension}");
        let size_label = if data.len() >= 1024 * 1024 {
            format!("{:.2} MB", data.len() as f32 / (1024.0 * 1024.0))
        } else {
            format!("{:.1} KB", data.len() as f32 / 1024.0)
        };
        let overlay_video = self.aio_temperatures.enabled && extension == "mp4";
        let source_path = self.aio_source.clone();
        let overlay_snapshot = self.aio_temperature_snapshot;
        let overlay_config = self.aio_temperatures.clone();
        let timeout = if overlay_video {
            Duration::from_secs(180)
        } else if extension == "mp4" {
            Duration::from_secs(20)
        } else {
            Duration::from_secs(10)
        };
        let port = info.port.clone();
        let brightness = self.aio_brightness;
        let rotation = self.aio_rotation;
        let cancel = Arc::new(AtomicBool::new(false));
        let thread_cancel = cancel.clone();
        let (tx, rx) = channel();
        let spawn = std::thread::Builder::new()
            .name("aio-lcd".to_owned())
            .spawn(move || {
                let result = if overlay_video {
                    source_path
                        .ok_or_else(|| "no se encontró el vídeo de origen".to_owned())
                        .and_then(|source| {
                            let temp = crate::config::base_dir()
                                .join("aio")
                                .join("overlay-send.mp4");
                            let result = aio_display::bake_temperature_overlay_video(
                                &source,
                                &temp,
                                &overlay_snapshot,
                                &overlay_config,
                            )
                            .and_then(|()| {
                                std::fs::read(&temp)
                                    .map_err(|error| format!("no se pudo leer el vídeo: {error}"))
                            })
                            .and_then(|data| {
                                aio_display::send_image(
                                    &port,
                                    brightness,
                                    rotation,
                                    &data,
                                    &filename,
                                    &thread_cancel,
                                )
                            });
                            let _ = std::fs::remove_file(&temp);
                            result
                        })
                } else {
                    aio_display::send_image(
                        &port,
                        brightness,
                        rotation,
                        &data,
                        &filename,
                        &thread_cancel,
                    )
                };
                let _ = tx.send(result);
            });
        match spawn {
            Ok(_) => {
                self.aio_rx = Some(rx);
                self.aio_busy = true;
                self.aio_cancel = Some(cancel);
                self.aio_started = Instant::now();
                self.aio_reset = false;
                self.aio_timeout = timeout;
                self.aio_pending = Some(self.aio_settings());
                self.aio_status = Some((
                    if overlay_video {
                        "Aplicando temperaturas y enviando a la pantalla…".to_owned()
                    } else {
                        format!(
                            "Enviando {size_label} ({}) a la pantalla…",
                            extension.to_uppercase()
                        )
                    },
                    true,
                ));
            }
            Err(error) => {
                self.aio_status = Some((format!("no se pudo iniciar el envío: {error}"), false));
            }
        }
    }

    fn start_aio_power(&mut self, core: &Arc<Core>, on: bool) {
        if self.aio_busy {
            return;
        }
        let Some(info) = core.aio_display_info() else {
            self.aio_status = Some(("No hay pantalla CP3 detectada.".to_owned(), false));
            return;
        };
        let port = info.port.clone();
        let (tx, rx) = channel();
        let spawn = std::thread::Builder::new()
            .name("aio-lcd-power".to_owned())
            .spawn(move || {
                let _ = tx.send(aio_display::set_power(&port, on));
            });
        match spawn {
            Ok(_) => {
                self.aio_rx = Some(rx);
                self.aio_busy = true;
                self.aio_cancel = None;
                self.aio_started = Instant::now();
                self.aio_reset = false;
                self.aio_timeout = Duration::from_secs(20);
                self.aio_pending = None;
                self.aio_status = Some((
                    if on {
                        "Encendiendo pantalla…".to_owned()
                    } else {
                        "Apagando pantalla…".to_owned()
                    },
                    true,
                ));
            }
            Err(error) => {
                self.aio_status = Some((format!("no se pudo iniciar el envío: {error}"), false));
            }
        }
    }

    fn start_aio_reset(&mut self, core: &Arc<Core>) {
        if self.aio_busy {
            return;
        }
        let Some(info) = core.aio_display_info() else {
            self.aio_status = Some(("No hay pantalla CP3 detectada.".to_owned(), false));
            return;
        };
        let (tx, rx) = channel();
        let spawn = std::thread::Builder::new()
            .name("aio-lcd-reset".to_owned())
            .spawn(move || {
                let _ = tx.send(aio_display::reset_device(&info));
            });
        match spawn {
            Ok(_) => {
                self.aio_rx = Some(rx);
                self.aio_busy = true;
                self.aio_cancel = None;
                self.aio_started = Instant::now();
                self.aio_reset = true;
                self.aio_timeout = Duration::from_secs(20);
                self.aio_pending = None;
                self.aio_status = Some(("Reiniciando el puerto de la pantalla…".to_owned(), true));
            }
            Err(error) => {
                self.aio_status = Some((format!("no se pudo iniciar el reinicio: {error}"), false));
            }
        }
    }

    fn poll_aio_auto(&mut self) {
        let result = match self.aio_auto_rx.as_ref().map(Receiver::try_recv) {
            Some(Ok(result)) => Some(result),
            Some(Err(TryRecvError::Disconnected)) => {
                Some(Err("el envío automático terminó inesperadamente".to_owned()))
            }
            Some(Err(TryRecvError::Empty)) | None => None,
        };
        let Some(result) = result else {
            return;
        };
        self.aio_auto_rx = None;
        self.aio_auto_sending = false;
        self.aio_last_auto_send = Instant::now();
        if let Err(error) = result {
            tracing::warn!("envío automático de temperaturas: {error}");
        }
    }

    fn maybe_auto_send(&mut self) {
        let seconds = self.aio_temperatures.auto_refresh_secs;
        if seconds == 0
            || !self.aio_temperatures.enabled
            || self.aio_busy
            || self.aio_auto_sending
            || !self.aio_source_is_still()
            || self.aio_last_auto_send.elapsed() < Duration::from_secs(u64::from(seconds))
        {
            return;
        }
        let Some(core) = self.core.clone() else {
            return;
        };
        let Some(info) = core.aio_display_info() else {
            return;
        };
        let Some(image) = &self.aio_image else {
            return;
        };
        let Some(mut canvas) =
            image::RgbaImage::from_raw(image.width, image.height, image.rgba.clone())
        else {
            return;
        };
        crate::aio_overlay::draw_temperature_overlay(
            &mut canvas,
            &self.aio_temperature_snapshot,
            &self.aio_temperatures,
        );
        let Ok((data, extension)) = aio_display::encode_canvas(&canvas) else {
            return;
        };
        let filename = format!("rgb-lite.{extension}");
        let port = info.port;
        let brightness = self.aio_brightness;
        let rotation = self.aio_rotation;
        let (tx, rx) = channel();
        let spawn = std::thread::Builder::new()
            .name("aio-auto".to_owned())
            .spawn(move || {
                let cancel = AtomicBool::new(false);
                let _ = tx.send(aio_display::send_image_quiet(
                    &port, brightness, rotation, &data, &filename, &cancel,
                ));
            });
        if spawn.is_ok() {
            self.aio_auto_rx = Some(rx);
            self.aio_auto_sending = true;
            self.aio_last_auto_send = Instant::now();
        }
    }

    fn tick_aio_preview(&mut self, ctx: &egui::Context) {
        if self.aio_busy || self.aio_preview_frames.len() < 2 {
            return;
        }
        if ctx.input(|input| input.pointer.primary_down()) {
            return;
        }
        let now = Instant::now();
        if now < self.aio_preview_next {
            ctx.request_repaint_after(self.aio_preview_next - now);
            return;
        }
        self.aio_preview_index = (self.aio_preview_index + 1) % self.aio_preview_frames.len();
        let frame = &self.aio_preview_frames[self.aio_preview_index];
        if let Some(image) = &mut self.aio_image {
            image.rgba.clone_from(&frame.rgba);
            image.width = aio_display::WIDTH;
            image.height = aio_display::HEIGHT;
            self.aio_texture = None;
        }
        let delay = Duration::from_millis(u64::from(frame.delay_ms.max(20)));
        self.aio_preview_next = now + delay;
        ctx.request_repaint_after(delay);
    }

    fn poll_aio_prepare(&mut self, ctx: &egui::Context) {
        if self.aio_started.elapsed() > self.aio_timeout {
            self.aio_preparing = false;
            self.aio_prepare_rx = None;
            self.aio_busy = false;
            if let Some(path) = self.aio_prepare_source.take() {
                if aio_display::is_mp4_path(&path) || aio_display::is_gif_path(&path) {
                    let is_gif = aio_display::is_gif_path(&path);
                    match aio_display::prepare_media(
                        &path,
                        self.aio_fit,
                        self.aio_offset_x,
                        self.aio_offset_y,
                    ) {
                        Ok(image) => {
                            self.aio_original_source = Some(path.clone());
                            self.aio_preview_source = image.preview.clone();
                            self.aio_source = Some(path);
                            self.install_aio_image(image);
                            let message = if is_gif {
                                "La conversión del GIF tardó demasiado; se usará el primer fotograma."
                            } else {
                                "La optimización tardó demasiado; se usará el vídeo original."
                            };
                            self.aio_status = Some((message.to_owned(), false));
                            self.set_status(message, false);
                        }
                        Err(error) => {
                            self.aio_status = Some((error.clone(), false));
                            self.set_status(error, false);
                        }
                    }
                } else {
                    let message =
                        "La conversión del vídeo tardó demasiado. Prueba con un MP4/H.264.";
                    self.aio_status = Some((message.to_owned(), false));
                    self.set_status(message, false);
                }
            }
            return;
        }

        let result = match self.aio_prepare_rx.as_ref().map(Receiver::try_recv) {
            Some(Ok(result)) => Some(result),
            Some(Err(TryRecvError::Disconnected)) => Some(Err(
                "el hilo de optimización terminó inesperadamente".to_owned(),
            )),
            Some(Err(TryRecvError::Empty)) | None => None,
        };
        let Some(result) = result else {
            ctx.request_repaint_after(Duration::from_millis(80));
            return;
        };

        self.aio_preparing = false;
        self.aio_prepare_rx = None;
        self.aio_busy = false;
        let fallback = self.aio_prepare_source.take();
        match result {
            Ok((path, image)) => {
                self.aio_preview_source = image.preview.clone();
                self.aio_source = Some(path);
                self.install_aio_image(image);
                self.aio_status = Some((
                    "Vídeo preparado para la pantalla. Pulsa «Enviar a pantalla».".to_owned(),
                    true,
                ));
            }
            Err(error) => {
                let Some(path) = fallback else {
                    self.aio_status = Some((error.clone(), false));
                    self.set_status(error, false);
                    return;
                };
                if aio_display::is_mp4_path(&path) || aio_display::is_gif_path(&path) {
                    let is_gif = aio_display::is_gif_path(&path);
                    match aio_display::prepare_media(
                        &path,
                        self.aio_fit,
                        self.aio_offset_x,
                        self.aio_offset_y,
                    ) {
                        Ok(image) => {
                            self.aio_original_source = Some(path.clone());
                            self.aio_preview_source = image.preview.clone();
                            self.aio_source = Some(path);
                            self.install_aio_image(image);
                            let message = if is_gif {
                                format!(
                                    "No se pudo animar el GIF ({error}). Se enviará el primer \
                                     fotograma."
                                )
                            } else {
                                format!(
                                    "No se pudo optimizar el vídeo ({error}). Se enviará el \
                                     original; puede reproducirse lento."
                                )
                            };
                            self.aio_status = Some((message, false));
                        }
                        Err(error) => {
                            self.aio_status = Some((error.clone(), false));
                            self.set_status(error, false);
                        }
                    }
                } else {
                    let message = format!(
                        "No se pudo convertir el vídeo ({error}). Prueba con un MP4/H.264."
                    );
                    self.aio_status = Some((message.clone(), false));
                    self.set_status(message, false);
                }
            }
        }
    }

    fn poll_aio(&mut self, ctx: &egui::Context) {
        if self.aio_preparing {
            self.poll_aio_prepare(ctx);
            return;
        }
        if !self.aio_busy {
            return;
        }
        if self.aio_started.elapsed() > self.aio_timeout {
            if let Some(cancel) = &self.aio_cancel {
                cancel.store(true, Ordering::Relaxed);
            }
            self.aio_busy = false;
            self.aio_rx = None;
            self.aio_cancel = None;
            if self.aio_reset {
                self.aio_reset = false;
                let message = "No se pudo reiniciar el puerto de la pantalla.";
                self.aio_status = Some((message.to_owned(), false));
                self.set_status(message, false);
            } else if let Some(core) = self.core.clone() {
                self.aio_status = Some((
                    "El puerto COM3 no responde. Cierra CPS Display si está abierto; \
                     reiniciando la pantalla…"
                        .to_owned(),
                    true,
                ));
                self.start_aio_reset(&core);
            } else {
                let message = "El puerto no responde y no hay pantalla detectada.";
                self.aio_status = Some((message.to_owned(), false));
                self.set_status(message, false);
            }
            return;
        }
        let result = match self.aio_rx.as_ref().map(Receiver::try_recv) {
            Some(Ok(result)) => Some(result),
            Some(Err(TryRecvError::Disconnected)) => Some(Err(
                "el hilo de la pantalla terminó inesperadamente".to_owned(),
            )),
            Some(Err(TryRecvError::Empty)) | None => None,
        };
        let Some(result) = result else {
            ctx.request_repaint_after(Duration::from_millis(80));
            return;
        };

        self.aio_busy = false;
        self.aio_rx = None;
        self.aio_cancel = None;
        if self.aio_reset {
            self.aio_reset = false;
            match result {
                Ok(()) => {
                    if let Some(core) = &self.core {
                        core.rescan_aio_display();
                    }
                    self.aio_status = Some((
                        "Pantalla reiniciada. Pulsa Enviar para recargar la imagen.".to_owned(),
                        true,
                    ));
                    self.set_status("Puerto de la pantalla reiniciado.", true);
                }
                Err(error) => {
                    self.aio_status = Some((error.clone(), false));
                    self.set_status(error, false);
                }
            }
            return;
        }
        match result {
            Ok(()) => {
                self.aio_status = Some(("Pantalla actualizada correctamente.".to_owned(), true));
                self.set_status("Pantalla AIO actualizada.", true);
                if let Some(settings) = self.aio_pending.take() {
                    if let Some(core) = &self.core {
                        core.set_aio_settings(settings);
                        let _ = core.save();
                    }
                }
            }
            Err(error) => {
                self.aio_status = Some((error.clone(), false));
                self.set_status(error, false);
            }
        }
    }

    fn aio_window(&mut self, ctx: &egui::Context, frame: &eframe::Frame) {
        if !self.show_aio {
            return;
        }
        let Some(core) = self.core.clone() else {
            self.show_aio = false;
            return;
        };
        let info = core.aio_display_info();
        let mut open = self.show_aio;
        let mut fit_changed = false;
        let mut settings_changed = false;
        let mut offset_changed = false;

        egui::Window::new("Pantalla AIO")
            .open(&mut open)
            .resizable(false)
            .default_width(570.0)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("PCCOOLER CPS DS360").size(14.0).strong());
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if let Some(info) = &info {
                            ui.label(
                                RichText::new(format!("240×320 · {}", info.port))
                                    .size(9.0)
                                    .color(DIM),
                            );
                        }
                    });
                });

                if info.is_none() {
                    ui.add_space(8.0);
                    ui.label(
                        RichText::new(
                            "No se detecta la pantalla. Conecta el cable USB interno del bloque \
                             a un header USB 2.0 de la placa.",
                        )
                        .size(10.0)
                        .color(DIM),
                    );
                    if ui.button("Buscar de nuevo").clicked() {
                        if core.rescan_aio_display().is_some() {
                            self.set_status("Pantalla AIO detectada.", true);
                        } else {
                            self.set_status("No se encontró la pantalla CP3.", false);
                        }
                    }
                    return;
                }

                ui.add_space(8.0);
                ui.horizontal_top(|ui| {
                    ui.vertical(|ui| {
                        let (rect, response) = ui
                            .allocate_exact_size(Vec2::new(180.0, 240.0), Sense::click_and_drag());
                        let scale_x = rect.width() / aio_display::WIDTH as f32;
                        let scale_y = rect.height() / aio_display::HEIGHT as f32;
                        let mut overlay_galley = None;
                        let mut overlay_bbox = None;
                        if self.aio_temperatures.enabled {
                            let text = crate::aio_overlay::temperature_text(
                                &self.aio_temperature_snapshot,
                                self.aio_temperatures.layout,
                            );
                            let mut font_size =
                                f32::from(self.aio_temperatures.size.max(8)) * scale_y;
                            let max_width = (rect.width() - 20.0).max(24.0);
                            let mut galley = ui.painter().layout_no_wrap(
                                text.clone(),
                                FontId::proportional(font_size),
                                Color32::WHITE,
                            );
                            for _ in 0..6 {
                                if galley.rect.width() <= max_width {
                                    break;
                                }
                                font_size *= max_width / galley.rect.width();
                                galley = ui.painter().layout_no_wrap(
                                    text.clone(),
                                    FontId::proportional(font_size.max(8.0)),
                                    Color32::WHITE,
                                );
                            }
                            let pos = rect.min
                                + Vec2::new(
                                    f32::from(self.aio_temperatures.x) * scale_x,
                                    f32::from(self.aio_temperatures.y) * scale_y,
                                );
                            let angle = f32::from(self.aio_temperatures.rotation).to_radians();
                            let width = galley.rect.width();
                            let height = galley.rect.height();
                            let (sin, cos) = angle.sin_cos();
                            let mut minimum = Vec2::new(f32::MAX, f32::MAX);
                            let mut maximum = Vec2::new(f32::MIN, f32::MIN);
                            for (x, y) in [(0.0, 0.0), (width, 0.0), (0.0, height), (width, height)]
                            {
                                let rotated = Vec2::new(x * cos - y * sin, x * sin + y * cos);
                                minimum = minimum.min(rotated);
                                maximum = maximum.max(rotated);
                            }
                            overlay_bbox =
                                Some(Rect::from_min_max(pos + minimum, pos + maximum).expand(4.0));
                            overlay_galley = Some((galley, pos, angle));
                        }
                        let pointer = ui.input(|input| input.pointer.interact_pos());
                        if response.drag_started() {
                            self.aio_overlay_dragging = self.aio_temperatures.enabled
                                && pointer
                                    .zip(overlay_bbox)
                                    .map(|(pointer, bounds)| bounds.contains(pointer))
                                    .unwrap_or(false);
                        }
                        if response.dragged()
                            && !self.aio_busy
                            && self.aio_image.is_some()
                            && self.aio_source.is_some()
                        {
                            let delta = response.drag_delta();
                            let step_x =
                                (delta.x * aio_display::WIDTH as f32 / rect.width()).round() as i32;
                            let step_y = (delta.y * aio_display::HEIGHT as f32 / rect.height())
                                .round() as i32;
                            if self.aio_overlay_dragging {
                                let (max_x, max_y) = overlay_bbox
                                    .map(|bounds| {
                                        let width = ((bounds.width() - 8.0) / scale_x).max(1.0);
                                        let height = ((bounds.height() - 8.0) / scale_y).max(1.0);
                                        (
                                            (aio_display::WIDTH as f32 - width).max(0.0) as i32,
                                            (aio_display::HEIGHT as f32 - height).max(0.0) as i32,
                                        )
                                    })
                                    .unwrap_or((
                                        aio_display::WIDTH as i32,
                                        aio_display::HEIGHT as i32,
                                    ));
                                self.aio_temperatures.x =
                                    (i32::from(self.aio_temperatures.x) + step_x).clamp(0, max_x)
                                        as i16;
                                self.aio_temperatures.y =
                                    (i32::from(self.aio_temperatures.y) + step_y).clamp(0, max_y)
                                        as i16;
                                settings_changed = true;
                            } else if step_x != 0 || step_y != 0 {
                                self.aio_offset_x =
                                    (i32::from(self.aio_offset_x) + step_x).clamp(-240, 240) as i16;
                                self.aio_offset_y =
                                    (i32::from(self.aio_offset_y) + step_y).clamp(-320, 320) as i16;
                                offset_changed = true;
                                if self.aio_last_drag_refresh.elapsed() > Duration::from_millis(70)
                                {
                                    self.aio_last_drag_refresh = Instant::now();
                                    self.refresh_aio_preview();
                                }
                                if !self.aio_source_is_still() {
                                    self.aio_status =
                                        Some(("Suelta para aplicar el encuadre…".to_owned(), true));
                                }
                            }
                        }
                        if response.drag_stopped() {
                            if self.aio_overlay_dragging {
                                self.aio_overlay_dragging = false;
                                settings_changed = true;
                            } else {
                                self.commit_aio_offset();
                            }
                        }
                        ui.painter()
                            .rect_filled(rect, CornerRadius::same(8), Color32::BLACK);
                        if self.aio_image.is_some() {
                            self.ensure_aio_texture(ui.ctx());
                        }
                        if let Some(texture) = &self.aio_texture {
                            ui.painter().image(
                                texture.id(),
                                rect,
                                Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                                Color32::WHITE,
                            );
                        } else {
                            ui.painter().text(
                                rect.center(),
                                Align2::CENTER_CENTER,
                                "240 × 320\nElige una imagen",
                                FontId::proportional(12.0),
                                DIM,
                            );
                        }
                        if let Some((galley, pos, angle)) = overlay_galley {
                            let painter = ui.painter().with_clip_rect(rect);
                            if let Some(bounds) = overlay_bbox {
                                painter.rect_filled(
                                    bounds,
                                    CornerRadius::same(3),
                                    Color32::from_black_alpha(120),
                                );
                            }
                            for offset in [Vec2::new(1.0, 1.0), Vec2::new(-1.0, 1.0)] {
                                painter.add(
                                    egui::epaint::TextShape::new(
                                        pos + offset,
                                        galley.clone(),
                                        Color32::from_black_alpha(200),
                                    )
                                    .with_angle(angle),
                                );
                            }
                            painter.add(
                                egui::epaint::TextShape::new(pos, galley, Color32::WHITE)
                                    .with_angle(angle),
                            );
                        }
                        ui.painter().rect_stroke(
                            rect,
                            CornerRadius::same(8),
                            Stroke::new(1.0, BORDER),
                            StrokeKind::Outside,
                        );
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new(format!(
                                "Rotación {}° · Brillo {}%",
                                self.aio_rotation, self.aio_brightness
                            ))
                            .size(8.5)
                            .color(DIM),
                        );
                        ui.label(
                            RichText::new("Arrastra la vista previa para encuadrar.")
                                .size(8.0)
                                .color(DIM),
                        );
                        if ui
                            .add_enabled(
                                !self.aio_busy && self.aio_source.is_some(),
                                egui::Button::new(RichText::new("Centrar").size(9.0))
                                    .min_size(Vec2::new(180.0, 20.0)),
                            )
                            .clicked()
                        {
                            self.reset_aio_offset();
                            offset_changed = true;
                        }
                    });

                    ui.add_space(14.0);
                    ui.vertical(|ui| {
                        ui.label(RichText::new("Imagen").size(10.5).strong());
                        let name = if let Some(path) = &self.aio_source {
                            path.file_name()
                                .map(|name| name.to_string_lossy().to_string())
                                .unwrap_or_else(|| "Imagen".to_owned())
                        } else if self.aio_image.is_some() {
                            "Logo de ejemplo".to_owned()
                        } else {
                            "Sin imagen".to_owned()
                        };
                        ui.label(RichText::new(name).size(9.0).color(DIM));
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 6.0;
                            if ui
                                .add_sized(
                                    Vec2::new(112.0, 28.0),
                                    egui::Button::new(RichText::new("Examinar…").size(10.0)),
                                )
                                .clicked()
                            {
                                let mut extensions = aio_display::IMAGE_EXTENSIONS.to_vec();
                                extensions.extend_from_slice(aio_display::VIDEO_EXTENSIONS);
                                if let Some(path) = rfd::FileDialog::new()
                                    .set_parent(frame)
                                    .add_filter("Imagen o vídeo", &extensions)
                                    .add_filter("Todos los archivos", &["*"])
                                    .pick_file()
                                {
                                    self.load_aio_image_path(&path, true);
                                }
                            }
                            if ui
                                .add_sized(
                                    Vec2::new(112.0, 28.0),
                                    egui::Button::new(RichText::new("Usar ejemplo").size(10.0)),
                                )
                                .clicked()
                            {
                                match aio_display::default_image() {
                                    Ok(image) => {
                                        self.aio_image = Some(image);
                                        self.aio_source = None;
                                        self.aio_original_source = None;
                                        self.aio_preview_source = None;
                                        self.aio_preview_frames.clear();
                                        self.aio_texture = None;
                                        self.aio_offset_x = 0;
                                        self.aio_offset_y = 0;
                                        self.aio_status =
                                            Some(("Imagen de ejemplo preparada.".to_owned(), true));
                                    }
                                    Err(error) => self.aio_status = Some((error, false)),
                                }
                            }
                        });
                        ui.label(
                            RichText::new(
                                "También puedes arrastrar una imagen, un vídeo o un GIF. \
                                 El vídeo/GIF se adapta a 240×320 y 30 fps.",
                            )
                            .size(8.5)
                            .color(DIM),
                        );

                        ui.add_space(6.0);
                        egui::Grid::new("aio-settings")
                            .num_columns(2)
                            .spacing([10.0, 6.0])
                            .show(ui, |ui| {
                                ui.label(RichText::new("Ajuste").size(9.5).color(DIM));
                                let before = self.aio_fit;
                                egui::ComboBox::from_id_salt("aio-fit")
                                    .width(160.0)
                                    .selected_text(aio_fit_label(self.aio_fit))
                                    .show_ui(ui, |ui| {
                                        for fit in [AioFit::Fit, AioFit::Fill, AioFit::Stretch] {
                                            ui.selectable_value(
                                                &mut self.aio_fit,
                                                fit,
                                                aio_fit_label(fit),
                                            );
                                        }
                                    });
                                if self.aio_fit != before {
                                    fit_changed = true;
                                    settings_changed = true;
                                }
                                ui.end_row();

                                ui.label(RichText::new("Rotación").size(9.5).color(DIM));
                                let before = self.aio_rotation;
                                egui::ComboBox::from_id_salt("aio-rotation")
                                    .width(160.0)
                                    .selected_text(format!("{}°", self.aio_rotation))
                                    .show_ui(ui, |ui| {
                                        for angle in [0u16, 90, 180, 270] {
                                            ui.selectable_value(
                                                &mut self.aio_rotation,
                                                angle,
                                                format!("{angle}°"),
                                            );
                                        }
                                    });
                                if self.aio_rotation != before {
                                    settings_changed = true;
                                }
                                ui.end_row();
                            });
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("Brillo").size(9.5).color(DIM));
                            ui.spacing_mut().slider_width = 172.0;
                            ui.add(
                                egui::Slider::new(&mut self.aio_brightness, 0..=100)
                                    .show_value(false),
                            );
                            ui.label(
                                RichText::new(format!("{} %", self.aio_brightness))
                                    .size(9.5)
                                    .color(DIM),
                            );
                        });
                        if ui.input(|input| input.pointer.any_released()) {
                            settings_changed = true;
                        }

                        ui.add_space(6.0);
                        if ui
                            .checkbox(
                                &mut self.aio_temperatures.enabled,
                                RichText::new("Temperaturas CPU / GPU").size(9.5),
                            )
                            .changed()
                        {
                            settings_changed = true;
                        }
                        if self.aio_temperatures.enabled {
                            ui.horizontal(|ui| {
                                ui.label(RichText::new("Fuente").size(9.0).color(DIM));
                                if ui.small_button("-").clicked() {
                                    self.aio_temperatures.size =
                                        self.aio_temperatures.size.saturating_sub(2).max(8);
                                    settings_changed = true;
                                }
                                ui.spacing_mut().slider_width = 58.0;
                                if ui
                                    .add(
                                        egui::Slider::new(&mut self.aio_temperatures.size, 8..=48)
                                            .show_value(false),
                                    )
                                    .changed()
                                {
                                    settings_changed = true;
                                }
                                if ui.small_button("+").clicked() {
                                    self.aio_temperatures.size =
                                        (self.aio_temperatures.size + 2).min(48);
                                    settings_changed = true;
                                }
                                ui.label(
                                    RichText::new(format!("{} px", self.aio_temperatures.size))
                                        .size(9.0)
                                        .color(DIM),
                                );
                            });
                            ui.horizontal(|ui| {
                                ui.label(RichText::new("Rotación").size(9.0).color(DIM));
                                let before = self.aio_temperatures.rotation;
                                egui::ComboBox::from_id_salt("aio-temp-rotation")
                                    .width(64.0)
                                    .selected_text(format!("{}°", self.aio_temperatures.rotation))
                                    .show_ui(ui, |ui| {
                                        for angle in [0u16, 90, 180, 270] {
                                            ui.selectable_value(
                                                &mut self.aio_temperatures.rotation,
                                                angle,
                                                format!("{angle}°"),
                                            );
                                        }
                                    });
                                if self.aio_temperatures.rotation != before {
                                    settings_changed = true;
                                }
                                ui.label(RichText::new("Disposición").size(9.0).color(DIM));
                                let before = self.aio_temperatures.layout;
                                egui::ComboBox::from_id_salt("aio-temp-layout")
                                    .width(142.0)
                                    .selected_text(temperature_layout_label(
                                        self.aio_temperatures.layout,
                                    ))
                                    .show_ui(ui, |ui| {
                                        for layout in [
                                            TemperatureLayout::Stacked,
                                            TemperatureLayout::SideBySide,
                                        ] {
                                            ui.selectable_value(
                                                &mut self.aio_temperatures.layout,
                                                layout,
                                                temperature_layout_label(layout),
                                            );
                                        }
                                    });
                                if self.aio_temperatures.layout != before {
                                    settings_changed = true;
                                }
                            });
                            ui.horizontal(|ui| {
                                ui.label(RichText::new("Actualizar LCD").size(9.0).color(DIM));
                                let before = self.aio_temperatures.auto_refresh_secs;
                                let text = if self.aio_temperatures.auto_refresh_secs == 0 {
                                    "Desactivado".to_owned()
                                } else {
                                    format!("Cada {} s", self.aio_temperatures.auto_refresh_secs)
                                };
                                egui::ComboBox::from_id_salt("aio-temp-refresh")
                                    .width(112.0)
                                    .selected_text(text)
                                    .show_ui(ui, |ui| {
                                        for seconds in [0u16, 1, 2, 5, 10, 30] {
                                            let label = if seconds == 0 {
                                                "Desactivado".to_owned()
                                            } else {
                                                format!("Cada {seconds} s")
                                            };
                                            ui.selectable_value(
                                                &mut self.aio_temperatures.auto_refresh_secs,
                                                seconds,
                                                label,
                                            );
                                        }
                                    });
                                if self.aio_temperatures.auto_refresh_secs != before {
                                    settings_changed = true;
                                }
                            });
                            ui.label(
                                RichText::new(
                                    "Arrastra el texto sobre la vista previa. La actualización \
                                     automática solo se aplica a imágenes fijas.",
                                )
                                .size(8.0)
                                .color(DIM),
                            );
                        }

                        ui.add_space(8.0);
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 6.0;
                            if ui
                                .add_enabled(
                                    !self.aio_busy
                                        && self.aio_image.is_some()
                                        && self.aio_source.is_some(),
                                    egui::Button::new(
                                        RichText::new("Enviar")
                                            .size(10.5)
                                            .strong()
                                            .color(Color32::BLACK),
                                    )
                                    .fill(Color32::WHITE)
                                    .corner_radius(14)
                                    .min_size(Vec2::new(100.0, 30.0)),
                                )
                                .on_hover_text("Enviar la imagen a la pantalla")
                                .clicked()
                            {
                                self.start_aio_send(&core);
                            }
                            if ui
                                .add_enabled(
                                    !self.aio_busy,
                                    egui::Button::new(RichText::new("Encender").size(10.0))
                                        .min_size(Vec2::new(100.0, 30.0)),
                                )
                                .clicked()
                            {
                                self.start_aio_power(&core, true);
                            }
                            if ui
                                .add_enabled(
                                    !self.aio_busy,
                                    egui::Button::new(RichText::new("Apagar").size(10.0))
                                        .min_size(Vec2::new(100.0, 30.0)),
                                )
                                .clicked()
                            {
                                self.start_aio_power(&core, false);
                            }
                        });
                        if self.aio_busy {
                            ui.add_space(4.0);
                            ui.horizontal(|ui| {
                                ui.spinner();
                                ui.label(
                                    RichText::new(if self.aio_preparing {
                                        "Optimizando vídeo…"
                                    } else {
                                        "Trabajando…"
                                    })
                                    .size(9.0)
                                    .color(DIM),
                                );
                                if self.aio_cancel.is_some()
                                    && ui.small_button("Cancelar").clicked()
                                {
                                    if let Some(cancel) = &self.aio_cancel {
                                        cancel.store(true, Ordering::Relaxed);
                                    }
                                    self.aio_status = Some(("Cancelando envío…".to_owned(), true));
                                }
                            });
                        }
                        if let Some((message, ok)) = &self.aio_status {
                            ui.add_space(4.0);
                            ui.label(RichText::new(message).size(9.0).color(if *ok {
                                GREEN
                            } else {
                                RED
                            }));
                        }
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new(
                                "El brillo y la rotación se aplican junto con la imagen. \
                                 Cierra el software CPS si lo tienes abierto.",
                            )
                            .size(8.5)
                            .color(DIM),
                        );
                        ui.add_space(2.0);
                        if ui
                            .add_enabled(
                                !self.aio_busy,
                                egui::Button::new(RichText::new("Reiniciar pantalla").size(9.0))
                                    .min_size(Vec2::new(130.0, 22.0)),
                            )
                            .on_hover_text(
                                "Reinicia el dispositivo USB CP3 por software. \
                                 No hace falta desenchufar el AIO.",
                            )
                            .clicked()
                        {
                            self.start_aio_reset(&core);
                        }
                    });
                });
            });

        if settings_changed || offset_changed {
            core.set_aio_settings(self.aio_settings());
            self.ui_dirty = true;
        }
        if fit_changed && !self.aio_busy {
            let source = self
                .aio_original_source
                .clone()
                .or_else(|| self.aio_source.clone());
            if let Some(path) = source {
                if aio_display::is_video_path(&path) || aio_display::is_animated_gif(&path) {
                    self.start_aio_optimize(path);
                } else {
                    self.load_aio_image_path(&path, false);
                }
            }
        }
        self.show_aio = open;
        if self.show_aio {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
    }

    fn persist_scenes(&mut self, core: &Core) {
        {
            let mut config = core.config.write();
            config.automation.enabled = self.automation_enabled;
            config.automation.scenes = self.scenes.clone();
            config.automation.fallback_scene =
                (!self.fallback_scene.is_empty()).then(|| self.fallback_scene.clone());
            config.automation.idle_scene =
                (!self.idle_scene.is_empty()).then(|| self.idle_scene.clone());
            config.automation.idle_after_secs = self.idle_after.max(10);
            config.api.enabled = self.api_enabled;
            config.api.port = self.api_port;
            config.api.token =
                (!self.api_token.trim().is_empty()).then(|| self.api_token.trim().to_owned());
            config.openrgb.enabled = self.openrgb_enabled;
            config.openrgb.port = self.openrgb_port;
        }
        match core.save() {
            Ok(()) => self.set_status("Escenas y automatización guardadas.", true),
            Err(error) => self.set_status(error, false),
        }
    }

    fn scenes_window(&mut self, ctx: &egui::Context) {
        if !self.show_scenes {
            return;
        }
        let Some(core) = self.core.clone() else {
            self.show_scenes = false;
            return;
        };
        if !self.scenes_loaded {
            self.load_scenes(&core);
        }
        let mut open = self.show_scenes;
        let mut services_changed = false;

        egui::Window::new("Escenas")
            .open(&mut open)
            .resizable(false)
            .default_width(430.0)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Nueva escena").size(10.0).color(DIM));
                    ui.add(
                        egui::TextEdit::singleline(&mut self.new_scene)
                            .hint_text("Juego, Trabajo, Noche…")
                            .desired_width(150.0),
                    );
                    let can_save = !self.new_scene.trim().is_empty();
                    if ui
                        .add_enabled(can_save, egui::Button::new("Guardar estado actual"))
                        .clicked()
                    {
                        let name = self.new_scene.trim().to_owned();
                        match core.save_profile(&name) {
                            Ok(_) => {
                                if !self.scenes.iter().any(|scene| scene.name == name) {
                                    self.scenes.push(SceneConfig {
                                        name: name.clone(),
                                        apps: Vec::new(),
                                        hotkey: None,
                                    });
                                }
                                self.new_scene.clear();
                                self.set_status(format!("Escena «{name}» guardada."), true);
                            }
                            Err(error) => self.set_status(error, false),
                        }
                    }
                });
                ui.label(
                    RichText::new("Las escenas son perfiles en profiles/*.json.")
                        .size(9.0)
                        .color(DIM),
                );

                ui.add_space(8.0);
                ui.checkbox(
                    &mut self.automation_enabled,
                    "Cambiar de escena según la aplicación en primer plano",
                );

                let names: Vec<String> =
                    self.scenes.iter().map(|scene| scene.name.clone()).collect();
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Respaldo").size(10.0).color(DIM));
                    egui::ComboBox::from_id_salt("scene-fallback")
                        .selected_text(if self.fallback_scene.is_empty() {
                            "(ninguna)"
                        } else {
                            &self.fallback_scene
                        })
                        .show_ui(ui, |ui| {
                            ui.selectable_value(
                                &mut self.fallback_scene,
                                String::new(),
                                "(ninguna)",
                            );
                            for name in &names {
                                ui.selectable_value(&mut self.fallback_scene, name.clone(), name);
                            }
                        });
                });
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Inactividad").size(10.0).color(DIM));
                    egui::ComboBox::from_id_salt("scene-idle")
                        .selected_text(if self.idle_scene.is_empty() {
                            "(ninguna)"
                        } else {
                            &self.idle_scene
                        })
                        .show_ui(ui, |ui| {
                            ui.selectable_value(&mut self.idle_scene, String::new(), "(ninguna)");
                            for name in &names {
                                ui.selectable_value(&mut self.idle_scene, name.clone(), name);
                            }
                        });
                    ui.add(
                        egui::DragValue::new(&mut self.idle_after)
                            .range(10..=3600)
                            .suffix(" s"),
                    );
                });

                ui.add_space(6.0);
                if ui
                    .checkbox(
                        &mut self.api_enabled,
                        "API local en 127.0.0.1 (para scripts/Stream Deck)",
                    )
                    .changed()
                {
                    services_changed = true;
                }
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Puerto").size(10.0).color(DIM));
                    let port = ui.add(egui::DragValue::new(&mut self.api_port).range(1024..=65535));
                    if port.drag_stopped() || port.lost_focus() {
                        services_changed = true;
                    }
                    ui.label(RichText::new("Token opcional").size(10.0).color(DIM));
                    let token = ui.add(
                        egui::TextEdit::singleline(&mut self.api_token)
                            .desired_width(130.0)
                            .password(true),
                    );
                    if token.changed() {
                        core.config.write().api.token = (!self.api_token.trim().is_empty())
                            .then(|| self.api_token.trim().to_owned());
                    }
                });
                if self.api_enabled {
                    let text = match core.api_running() {
                        Some(port) => format!("Activo en 127.0.0.1:{port}. Se aplica al instante."),
                        None => "No se pudo abrir el puerto; revisa que esté libre.".to_owned(),
                    };
                    ui.label(RichText::new(text).size(9.0).color(DIM));
                }

                ui.horizontal(|ui| {
                    if ui
                        .checkbox(
                            &mut self.openrgb_enabled,
                            "Puente OpenRGB (SDK 6742) para apps de terceros",
                        )
                        .changed()
                    {
                        services_changed = true;
                    }
                    ui.label(RichText::new("Puerto").size(10.0).color(DIM));
                    let port =
                        ui.add(egui::DragValue::new(&mut self.openrgb_port).range(1024..=65535));
                    if port.drag_stopped() || port.lost_focus() {
                        services_changed = true;
                    }
                });
                if self.openrgb_enabled {
                    let text = match core.openrgb_running() {
                        Some(port) => {
                            format!("Activo solo en 127.0.0.1:{port}. Se aplica al instante.")
                        }
                        None => "No se pudo abrir el puerto; revisa que esté libre.".to_owned(),
                    };
                    ui.label(RichText::new(text).size(9.0).color(DIM));
                }

                ui.separator();
                let mut apply = None;
                let mut remove = None;
                for (index, scene) in self.scenes.iter_mut().enumerate() {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(&scene.name).size(11.5).strong());
                        if index < 9 {
                            ui.label(
                                RichText::new(format!("Ctrl+{}", index + 1))
                                    .size(9.0)
                                    .color(DIM),
                            );
                        }
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui.small_button("Quitar").clicked() {
                                remove = Some(index);
                            }
                            if ui.small_button("Aplicar").clicked() {
                                apply = Some(scene.name.clone());
                            }
                        });
                    });
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Apps").size(9.0).color(DIM));
                        let mut apps = scene.apps.join(", ");
                        if ui
                            .add(
                                egui::TextEdit::singleline(&mut apps)
                                    .hint_text("game.exe, code.exe")
                                    .desired_width(300.0),
                            )
                            .changed()
                        {
                            scene.apps = apps
                                .split(',')
                                .map(str::trim)
                                .filter(|app| !app.is_empty())
                                .map(str::to_owned)
                                .collect();
                        }
                    });
                    ui.add_space(4.0);
                }
                if let Some(index) = remove {
                    self.scenes.remove(index);
                }
                if let Some(name) = apply {
                    match core.load_profile(&name, false) {
                        Ok(()) => self.set_status(format!("Escena «{name}» aplicada."), true),
                        Err(error) => self.set_status(error, false),
                    }
                }

                ui.separator();
                if ui
                    .add(
                        egui::Button::new(
                            RichText::new("Guardar escenas y automatización")
                                .size(11.5)
                                .strong()
                                .color(Color32::BLACK),
                        )
                        .fill(Color32::WHITE)
                        .corner_radius(14)
                        .min_size(Vec2::new(ui.available_width(), 34.0)),
                    )
                    .clicked()
                {
                    self.persist_scenes(&core);
                }
                if let Some((message, ok)) = &self.status {
                    ui.label(
                        RichText::new(message)
                            .size(9.5)
                            .color(if *ok { GREEN } else { RED }),
                    );
                }
            });

        self.show_scenes = open;
        self.sync_tray_scenes();
        if services_changed {
            self.apply_services(&core);
        }
    }

    fn effects_window(&mut self, ctx: &egui::Context) {
        if !self.show_effects {
            return;
        }
        let Some(core) = self.core.clone() else {
            self.show_effects = false;
            return;
        };
        if !self.effects_loaded {
            let effects = core.config.read().effects.clone();
            self.effects_audio_gain = effects.audio_gain;
            self.effects_ambilight_saturation = effects.ambilight_saturation;
            self.effects_loaded = true;
        }
        let mut open = self.show_effects;
        let mut changed = false;
        let mut close = false;

        egui::Window::new("Efectos")
            .open(&mut open)
            .resizable(false)
            .default_width(430.0)
            .show(ctx, |ui| {
                ui.label(
                    RichText::new("Audio reactivo")
                        .size(11.5)
                        .strong()
                        .color(Color32::WHITE),
                );
                ui.label(
                    RichText::new(
                        "Lee el medidor de la mezcla de reproducción de Windows. \
                         No graba audio ni pide permisos.",
                    )
                    .size(9.0)
                    .color(DIM),
                );
                ui.add_space(4.0);
                if ui
                    .add(
                        egui::Slider::new(&mut self.effects_audio_gain, 10..=300)
                            .suffix(" %")
                            .text("Sensibilidad"),
                    )
                    .changed()
                {
                    changed = true;
                }

                let context = core.effect_context();
                ui.add_space(3.0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Nivel").size(9.0).color(DIM));
                    let width = (ui.available_width() - 46.0).max(80.0);
                    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 9.0), Sense::hover());
                    ui.painter().rect_filled(rect, CornerRadius::same(4), PILL);
                    let filled = Rect::from_min_size(
                        rect.min,
                        Vec2::new(rect.width() * context.audio.clamp(0.0, 1.0), rect.height()),
                    );
                    ui.painter()
                        .rect_filled(filled, CornerRadius::same(4), GREEN);
                    ui.label(
                        RichText::new(format!("{:.0} %", context.audio * 100.0))
                            .size(9.0)
                            .color(DIM),
                    );
                });

                ui.add_space(12.0);
                ui.label(
                    RichText::new("Ambilight")
                        .size(11.5)
                        .strong()
                        .color(Color32::WHITE),
                );
                ui.label(
                    RichText::new(
                        "Captura la pantalla a baja resolución (10 veces por segundo) \
                         y tiñe los LEDs con el color medio.",
                    )
                    .size(9.0)
                    .color(DIM),
                );
                ui.add_space(4.0);
                if ui
                    .add(
                        egui::Slider::new(&mut self.effects_ambilight_saturation, 0..=200)
                            .suffix(" %")
                            .text("Saturación"),
                    )
                    .changed()
                {
                    changed = true;
                }
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Pantalla").size(9.0).color(DIM));
                    let (rect, _) = ui.allocate_exact_size(Vec2::new(46.0, 16.0), Sense::hover());
                    ui.painter().rect_filled(
                        rect,
                        CornerRadius::same(4),
                        color32(context.ambilight.average),
                    );
                    ui.monospace(context.ambilight.average.to_hex());
                });

                if changed {
                    core.set_effects(EffectsConfig {
                        audio_gain: self.effects_audio_gain,
                        ambilight_saturation: self.effects_ambilight_saturation,
                    });
                    ctx.request_repaint_after(Duration::from_millis(40));
                }

                ui.add_space(10.0);
                ui.separator();
                ui.horizontal(|ui| {
                    if ui.small_button("Restablecer").clicked() {
                        let defaults = EffectsConfig::default();
                        self.effects_audio_gain = defaults.audio_gain;
                        self.effects_ambilight_saturation = defaults.ambilight_saturation;
                        core.set_effects(defaults);
                    }
                    if ui.small_button("Cerrar").clicked() {
                        close = true;
                    }
                    ui.label(
                        RichText::new(
                            "Elige Audio reactivo o Ambilight en «Más efectos» para verlos.",
                        )
                        .size(9.0)
                        .color(DIM),
                    );
                });
            });

        self.show_effects = open && !close;
        if self.show_effects {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
    }

    fn doctor_window(&mut self, ctx: &egui::Context) {
        if !self.show_doctor {
            return;
        }
        let mut open = self.show_doctor;
        egui::Window::new("Diagnóstico")
            .open(&mut open)
            .resizable(false)
            .default_width(470.0)
            .show(ctx, |ui| {
                let Some(report) = &self.doctor else {
                    ui.label("Sin diagnóstico.");
                    return;
                };
                ui.label(
                    RichText::new(format!("rgb-lite {} · {}", report.version, report.mode))
                        .size(10.0)
                        .color(DIM),
                );
                ui.add_space(6.0);
                for check in &report.checks {
                    let (tag, color) = match check.level {
                        crate::diagnostics::Level::Ok => ("OK", GREEN),
                        crate::diagnostics::Level::Warn => ("AVISO", YELLOW),
                        crate::diagnostics::Level::Fail => ("ERROR", RED),
                    };
                    ui.horizontal_wrapped(|ui| {
                        ui.label(
                            RichText::new(format!("[{tag}]"))
                                .size(9.5)
                                .monospace()
                                .color(color),
                        );
                        ui.label(RichText::new(check.name).size(10.5).strong());
                        ui.label(RichText::new(&check.detail).size(10.0).color(DIM));
                    });
                    if let Some(fix) = check.fix {
                        ui.label(
                            RichText::new(format!("      → {fix}"))
                                .size(9.0)
                                .color(Color32::from_rgb(120, 128, 142)),
                        );
                    }
                }
                ui.separator();
                ui.label(
                    RichText::new(format!(
                        "{} correctos · {} avisos · {} errores",
                        report.checks.len() - report.errors() - report.warnings(),
                        report.warnings(),
                        report.errors()
                    ))
                    .size(10.0)
                    .strong()
                    .color(if report.ok { GREEN } else { RED }),
                );
            });
        self.show_doctor = open;
    }

    fn color_window(&mut self, ctx: &egui::Context) {
        if !self.show_color {
            return;
        }
        let Some(core) = self.core.clone() else {
            self.show_color = false;
            return;
        };
        let Some(scene) = self.build_scene(0.0) else {
            self.show_color = false;
            return;
        };
        let Some(key) = self.selected_slot else {
            self.show_color = false;
            return;
        };
        let slot = if key == PcSlotKey::Keyboard {
            scene.keyboard.as_ref()
        } else {
            scene.slot(key)
        };
        let Some(slot) = slot else {
            self.show_color = false;
            return;
        };
        let Some((device, zone)) = slot.target() else {
            self.show_color = false;
            return;
        };
        let mut state = core.zone_state(device, zone).unwrap_or_default();
        let seed = self.color_seed.unwrap_or(state.color);
        let mut picked = Color32::from_rgb(seed.r, seed.g, seed.b);
        let mut open = self.show_color;
        let mut changed = false;
        let mut added = false;

        egui::Window::new("Color personalizado")
            .open(&mut open)
            .resizable(false)
            .default_width(440.0)
            .show(ctx, |ui| {
                let picker_width = (ui.available_width() - 4.0).clamp(280.0, 410.0);
                ui.spacing_mut().slider_width = picker_width;
                if egui::color_picker::color_picker_color32(
                    ui,
                    &mut picked,
                    egui::color_picker::Alpha::Opaque,
                ) {
                    changed = true;
                }
                ui.horizontal(|ui| {
                    let (rect, _) = ui.allocate_exact_size(Vec2::new(28.0, 20.0), Sense::hover());
                    ui.painter()
                        .rect_filled(rect, CornerRadius::same(4), picked);
                    ui.monospace(ColorRgb::new(picked.r(), picked.g(), picked.b()).to_hex());
                });
                ui.add_space(6.0);
                if ui
                    .add(
                        egui::Button::new(
                            RichText::new("Añadir color al panel")
                                .size(11.5)
                                .strong()
                                .color(Color32::BLACK),
                        )
                        .fill(Color32::WHITE)
                        .corner_radius(14)
                        .min_size(Vec2::new(ui.available_width(), 34.0)),
                    )
                    .clicked()
                {
                    let color = ColorRgb::new(picked.r(), picked.g(), picked.b());
                    core.add_palette_color(color);
                    self.custom_color = color;
                    self.custom_dirty = true;
                    added = true;
                }
                ui.add_space(3.0);
                ui.label(
                    RichText::new("Los colores añadidos sustituyen a los del panel, del más nuevo al más antiguo.")
                        .size(9.0)
                        .color(DIM),
                );
            });

        if added {
            self.set_status("Color añadido a la paleta del panel.", true);
        }

        if changed {
            state.color = ColorRgb::new(picked.r(), picked.g(), picked.b());
            self.color_seed = Some(state.color);
            self.custom_color = state.color;
            self.custom_dirty = true;
            self.apply_selected(&scene, |target| target.color = state.color);
        }

        let was_open = self.show_color;
        self.show_color = open;
        if was_open && !open {
            self.color_seed = None;
            if self.custom_dirty {
                core.config.write().pc.custom_color = Some(self.custom_color.to_hex());
                self.custom_dirty = false;
                match core.save() {
                    Ok(()) => self.set_status("Color personalizado guardado.", true),
                    Err(error) => self.set_status(error, false),
                }
            }
        }
    }

    fn settings_window(&mut self, ctx: &egui::Context) {
        if !self.show_settings {
            return;
        }
        let Some(core) = self.core.clone() else {
            self.show_settings = false;
            return;
        };
        let mut open = self.show_settings;

        egui::Window::new("Ajustes")
            .open(&mut open)
            .resizable(false)
            .default_width(340.0)
            .show(ctx, |ui| {
                self.startup_controls(ui);
                ui.add_space(10.0);
                ui.separator();
                ui.label(RichText::new("SISTEMA").size(11.0).color(DIM));
                ui.horizontal_wrapped(|ui| {
                    if ui.button("Perfiles…").clicked() {
                        self.show_profiles = true;
                        self.profile_list = core.list_profiles().unwrap_or_default();
                    }
                    if ui.button("Avanzado…").clicked() {
                        self.show_advanced = true;
                    }
                    if ui
                        .button("Escenas…")
                        .on_hover_text("Perfiles automáticos por aplicación e inactividad")
                        .clicked()
                    {
                        self.scenes_loaded = false;
                        self.show_scenes = true;
                    }
                    if ui
                        .button("Efectos…")
                        .on_hover_text("Sensibilidad de audio y saturación del ambilight")
                        .clicked()
                    {
                        self.effects_loaded = false;
                        self.show_effects = true;
                    }
                    if ui.button("Re-detectar").clicked() {
                        if let Err(error) = crate::restart_app(core.mock, false) {
                            self.set_status(error, false);
                        }
                    }
                    if ui.button("Apagar").clicked() {
                        core.off_now();
                        self.set_status("Luces apagadas.", true);
                    }
                    #[cfg(windows)]
                    if !core.mock
                        && !crate::elevate::is_elevated()
                        && ui.button("Administrador").clicked()
                    {
                        match crate::elevate::relaunch() {
                            Ok(()) => std::process::exit(0),
                            Err(error) => self.set_status(error, false),
                        }
                    }
                });
                ui.separator();
                ui.label(RichText::new("ESTADO").size(11.0).color(DIM));
                ui.horizontal_wrapped(|ui| {
                    let can_undo = !self.undo.is_empty();
                    let can_redo = !self.redo.is_empty();
                    if ui
                        .add_enabled(can_undo, egui::Button::new("Deshacer"))
                        .on_hover_text("Ctrl+Z")
                        .clicked()
                    {
                        self.undo();
                    }
                    if ui
                        .add_enabled(can_redo, egui::Button::new("Rehacer"))
                        .on_hover_text("Ctrl+Y")
                        .clicked()
                    {
                        self.redo();
                    }
                    if ui
                        .button("Restaurar estado inicial")
                        .on_hover_text("Devuelve cada zona al estado que tenía al abrir la app")
                        .clicked()
                    {
                        core.restore_initial();
                        self.set_status("Estado inicial restaurado.", true);
                    }
                    if ui.button("Diagnóstico").clicked() {
                        self.doctor = Some(crate::diagnostics::run(core.mock));
                        self.show_doctor = true;
                    }
                });
                let mut restore = core.restore_on_exit();
                if ui
                    .checkbox(&mut restore, "Restaurar estado inicial al salir")
                    .changed()
                {
                    core.set_restore_on_exit(restore);
                }

                ui.separator();
                let metrics = core.engine_metrics();
                ui.label(
                    RichText::new(format!(
                        "{} dispositivos · bus {} ms · motor {:.0} µs medio ({} µs último) · {:.1}% tardíos · {} ticks · {} escrituras · {} saltos",
                        core.devices.entries().len(),
                        core.devices.bus_interval().as_millis(),
                        metrics.avg_tick_us,
                        metrics.last_tick_us,
                        metrics.late_ratio() * 100.0,
                        metrics.ticks,
                        metrics.writes,
                        metrics.skipped
                    ))
                    .size(10.0)
                    .color(DIM),
                );
                ui.label(
                    RichText::new(core.config_path().display().to_string())
                        .size(10.0)
                        .color(DIM),
                );

                let visible_warnings: Vec<&String> = self
                    .warnings
                    .iter()
                    .filter(|warning| !warning.starts_with("Modo simulación"))
                    .collect();
                if !visible_warnings.is_empty() {
                    ui.separator();
                    ui.label(RichText::new("AVISOS").size(11.0).color(DIM));
                    for warning in visible_warnings {
                        ui.label(
                            RichText::new(format!("• {warning}"))
                                .size(10.0)
                                .color(YELLOW),
                        );
                    }
                }
            });

        self.show_settings = open;
    }

    fn startup_controls(&mut self, ui: &mut egui::Ui) {
        ui.label(RichText::new("INICIO").size(11.0).color(DIM));
        if self.core.as_ref().map(|core| core.mock).unwrap_or(false) {
            ui.label(
                RichText::new("El inicio automático se configura en modo real (sin --mock).")
                    .size(10.5)
                    .color(DIM),
            );
            ui.label(
                RichText::new(self.startup_status.summary())
                    .size(10.0)
                    .color(DIM),
            );
            return;
        }

        let mut enabled = self.startup_enabled;
        if ui
            .checkbox(&mut enabled, "Iniciar con Windows")
            .on_hover_text("Abre rgb-lite en la bandeja y aplica lo guardado al entrar en Windows")
            .changed()
        {
            self.apply_startup(enabled);
        }

        ui.horizontal(|ui| {
            ui.label(RichText::new("Método").size(10.5).color(DIM));
            let mut method = self.startup_method.clone();
            egui::ComboBox::from_id_salt("startup-method")
                .selected_text(match self.startup_method {
                    StartupMethod::Run => "Clave Run",
                    StartupMethod::Task => "Tarea elevada",
                })
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut method, StartupMethod::Run, "Clave Run");
                    ui.selectable_value(&mut method, StartupMethod::Task, "Tarea elevada");
                });
            if method != self.startup_method {
                self.startup_method = method;
                if self.startup_enabled {
                    self.apply_startup(true);
                }
            }
        });
        ui.label(
            RichText::new(self.startup_status.summary())
                .size(10.0)
                .color(DIM),
        );
    }

    fn apply_startup(&mut self, enabled: bool) {
        let Some(core) = self.core.clone() else {
            return;
        };
        let exe = match std::env::current_exe() {
            Ok(exe) => exe,
            Err(error) => {
                self.startup_enabled = !enabled;
                self.set_status(format!("No se pudo localizar el .exe: {error}"), false);
                return;
            }
        };
        let method = self.startup_method.clone();
        match startup::set_startup(enabled, method.clone(), &exe, core.mock) {
            Ok(message) => {
                self.startup_enabled = enabled;
                core.set_startup_prefs(enabled, method);
                if let Err(error) = core.save() {
                    self.set_status(format!("{message} (aviso: {error})"), true);
                } else {
                    self.set_status(message, true);
                }
            }
            Err(error) => {
                self.startup_enabled = !enabled;
                self.set_status(error, false);
            }
        }
        self.startup_status = startup::detect();
    }

    fn advanced_window(&mut self, ctx: &egui::Context) {
        if !self.show_advanced {
            return;
        }
        let Some(core) = self.core.clone() else {
            self.show_advanced = false;
            return;
        };

        let mut open = self.show_advanced;
        egui::Window::new("Editor avanzado")
            .open(&mut open)
            .default_width(760.0)
            .default_height(560.0)
            .resizable(true)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Dispositivo").small().color(DIM));
                    let selected_name = self
                        .selected
                        .as_ref()
                        .and_then(|id| {
                            core.devices
                                .entries()
                                .iter()
                                .find(|entry| &entry.meta.id == id)
                                .map(|entry| entry.meta.name.clone())
                        })
                        .unwrap_or_else(|| "Ninguno".to_owned());
                    let mut chosen = None;
                    egui::ComboBox::from_id_salt("advanced-device")
                        .selected_text(selected_name)
                        .width(340.0)
                        .show_ui(ui, |ui| {
                            for entry in core.devices.entries() {
                                if ui
                                    .selectable_label(
                                        self.selected.as_deref() == Some(entry.meta.id.as_str()),
                                        &entry.meta.name,
                                    )
                                    .clicked()
                                {
                                    chosen = Some(entry.meta.id.clone());
                                }
                            }
                        });
                    if let Some(id) = chosen {
                        self.selected = Some(id);
                        self.zone = 0;
                        self.selected_slot = None;
                    }

                    if let Some(id) = self.selected.clone() {
                        let enabled = core
                            .config
                            .read()
                            .device(&id)
                            .map(|profile| profile.enabled)
                            .unwrap_or(true);
                        let mut value = enabled;
                        if ui
                            .checkbox(&mut value, "Controlar con RGB-Lite")
                            .on_hover_text(
                                "Desactívalo si el dispositivo usa su propio software (por \
                                 ejemplo SteelSeries GG). No se le enviará ningún frame.",
                            )
                            .changed()
                        {
                            core.set_device_enabled(&id, value);
                            if value {
                                self.set_status(
                                    "Dispositivo activado; rgb-lite vuelve a controlarlo.",
                                    true,
                                );
                            } else {
                                self.set_status(
                                    "Dispositivo omitido; su software vuelve a mandar.",
                                    true,
                                );
                            }
                        }
                        if !enabled {
                            ui.label(RichText::new("Omitido").size(9.5).color(YELLOW));
                        }
                    }
                });
                ui.separator();
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        let meta = self.selected.as_ref().and_then(|id| {
                            core.devices
                                .entries()
                                .iter()
                                .find(|entry| &entry.meta.id == id)
                                .map(|entry| entry.meta.clone())
                        });
                        if let Some(meta) = meta {
                            self.device_editor(ui, meta);
                        } else {
                            self.empty_state(ui);
                        }
                    });
            });
        self.show_advanced = open;
    }
    fn empty_state(&mut self, ui: &mut egui::Ui) {
        let Some(core) = self.core.clone() else {
            return;
        };
        ui.label(
            RichText::new("No hay dispositivos activos")
                .size(26.0)
                .strong(),
        );
        ui.add_space(6.0);
        ui.label(
            "No se detectó hardware compatible. rgb-lite habla directamente con la placa \
             (MSI Mystic Light), el teclado (SteelSeries), la RAM DDR5 y las GPU ASUS/MSI \
             (ITE9) por SMBus/I2C, sin OpenRGB. La RAM necesita PawnIO instalado y permisos \
             para el SMBus: ejecuta como administrador o usa la tarea elevada. También \
             puedes arrancar con --mock para probar la interfaz sin tocar hardware.",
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
            RichText::new(format!("Config: {}", core.config_path().display()))
                .small()
                .color(DIM),
        );
    }

    fn device_editor(&mut self, ui: &mut egui::Ui, meta: crate::hal::DeviceMeta) {
        let Some(core) = self.core.clone() else {
            return;
        };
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

        let mut state = core.zone_state(&meta.id, self.zone).unwrap_or_default();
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

        ui.add_space(8.0);
        let mut has_overlay = state.overlay.is_some();
        if ui
            .checkbox(&mut has_overlay, "Capa extra (se suma al efecto base)")
            .changed()
        {
            state.overlay =
                has_overlay.then(|| OverlayState::new(state.color, 45, LedMode::AudioPulse));
            changed = true;
        }
        if let Some(overlay) = &mut state.overlay {
            ui.horizontal(|ui| {
                ui.label(RichText::new("Modo de la capa").size(10.0).color(DIM));
                let before = overlay.mode;
                egui::ComboBox::from_id_salt(("overlay-mode", meta.id.as_str(), self.zone))
                    .selected_text(overlay.mode.label())
                    .show_ui(ui, |ui| {
                        for mode in LedMode::ALL {
                            ui.selectable_value(&mut overlay.mode, mode, mode.label());
                        }
                    });
                if overlay.mode != before {
                    changed = true;
                }
                if ui
                    .add(
                        egui::Slider::new(&mut overlay.opacity, 0..=100)
                            .text("Opacidad")
                            .suffix(" %"),
                    )
                    .changed()
                {
                    changed = true;
                }
            });
            ui.horizontal(|ui| {
                ui.label(RichText::new("Color de la capa").size(10.0).color(DIM));
                let mut rgb = overlay.color.to_array();
                if ui.color_edit_button_srgb(&mut rgb).changed() {
                    overlay.color = ColorRgb::from_array(rgb);
                    changed = true;
                }
                ui.monospace(overlay.color.to_hex());
                if ui.small_button("Usar color base").clicked() {
                    overlay.color = state.color;
                    changed = true;
                }
            });
        }

        if changed {
            core.set_zone(&meta.id, self.zone, state);
        }

        ui.add_space(16.0);
        ui.separator();
        ui.add_space(12.0);

        ui.horizontal(|ui| {
            if ui.button("Aplicar a todas las zonas").clicked() {
                core.set_all_zones(&meta.id, state);
                self.set_status("Estado aplicado a todas las zonas del dispositivo.", true);
            }
            if ui.button("Aplicar a todos los dispositivos").clicked() {
                core.set_all_devices(state);
                self.set_status("Estado aplicado a todos los dispositivos.", true);
            }
            if ui
                .add(egui::Button::new(
                    RichText::new("Guardar y aplicar").strong(),
                ))
                .clicked()
            {
                self.save();
            }
            if core.is_dirty() {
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

        ui.add_space(12.0);
        ui.separator();
        ui.add_space(8.0);

        if !meta.modes.is_empty() {
            ui.label(RichText::new("Modo nativo del firmware").small().color(DIM));
            let current = core.hardware_mode(&meta.id);
            let selected = current
                .and_then(|index| meta.modes.get(index))
                .map(|mode| mode.name.as_str())
                .unwrap_or("Software (directo)");
            let mut choice = current;
            egui::ComboBox::from_id_salt(("hwmode", meta.id.as_str()))
                .selected_text(selected)
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut choice, None, "Software (directo)");
                    for (index, mode) in meta.modes.iter().enumerate() {
                        ui.selectable_value(&mut choice, Some(index), &mode.name);
                    }
                });
            if choice != current {
                match core.set_hardware_mode(&meta.id, choice) {
                    Ok(()) => self.set_status("Modo nativo actualizado.", true),
                    Err(error) => self.set_status(error, false),
                }
            }
            if let Some(index) = current {
                if let Some(mode) = meta.modes.get(index) {
                    ui.label(
                        RichText::new(format!(
                            "Activo: {} · sigue funcionando sin la app",
                            mode.name
                        ))
                        .small()
                        .color(YELLOW),
                    );
                }
                if ui.button("Guardar en el dispositivo").clicked() {
                    match core.save_hardware_mode(&meta.id) {
                        Ok(()) => self.set_status("Modo guardado en el dispositivo.", true),
                        Err(error) => self.set_status(error, false),
                    }
                }
                ui.label(
                    RichText::new("Cambia a Software para editar colores.")
                        .small()
                        .color(DIM),
                );
            }
            ui.add_space(8.0);
        }

        ui.horizontal(|ui| {
            ui.checkbox(&mut self.led_view, "Editar LEDs");
            if core.has_led_overrides(&meta.id) {
                if ui.button("Restablecer LEDs").clicked() {
                    core.clear_leds(&meta.id);
                    self.set_status("LEDs restablecidos al color de su zona.", true);
                }
                if ui.button("Rellenar todos").clicked() {
                    core.fill_leds(&meta.id, state.color);
                    self.set_status("Todos los LEDs rellenados con el color actual.", true);
                }
            }
        });

        if self.led_view {
            let frame = core.led_frame(&meta.id);
            let per_row = if frame.len() > 64 { 16 } else { 8 };
            egui::Grid::new(("leds", meta.id.as_str()))
                .num_columns(per_row)
                .spacing([3.0, 3.0])
                .show(ui, |ui| {
                    for (index, color) in frame.iter().enumerate() {
                        let (rect, response) =
                            ui.allocate_exact_size(Vec2::splat(18.0), Sense::click());
                        ui.painter()
                            .rect_filled(rect, CornerRadius::same(3), color32(*color));
                        let response = response.on_hover_text(format!(
                            "LED {}\n{}",
                            index + 1,
                            color.to_hex()
                        ));
                        if response.clicked() {
                            core.set_led(&meta.id, index, state.color);
                        }
                        if (index + 1) % per_row == 0 {
                            ui.end_row();
                        }
                    }
                });
        }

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
                ui.label(format!("{} ms", core.devices.bus_interval().as_millis()));
                ui.end_row();
            });
    }

    fn profiles_window(&mut self, ctx: &egui::Context) {
        if !self.show_profiles {
            return;
        }
        let Some(core) = self.core.clone() else {
            self.show_profiles = false;
            return;
        };

        let mut open = self.show_profiles;
        let mut load = None;
        let mut delete = None;

        egui::Window::new("Perfiles")
            .open(&mut open)
            .resizable(false)
            .show(ctx, |ui| {
                ui.label(
                    "Los perfiles guardan colores, brillo y modo por zona. \
                     Se guardan junto al ejecutable, en la carpeta profiles.",
                );
                if let Some(active) = core.config.read().active_profile.clone() {
                    ui.label(
                        RichText::new(format!("Perfil activo: {active}"))
                            .small()
                            .color(DIM),
                    );
                }
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    ui.text_edit_singleline(&mut self.profile_name);
                    if ui.button("Guardar como").clicked() {
                        match core.save_profile(&self.profile_name) {
                            Ok(path) => {
                                self.profile_list = core.list_profiles().unwrap_or_default();
                                self.set_status(
                                    format!("Perfil guardado en {}", path.display()),
                                    true,
                                );
                            }
                            Err(error) => self.set_status(error, false),
                        }
                    }
                });
                ui.add_space(8.0);
                ui.separator();
                ui.add_space(4.0);

                if self.profile_list.is_empty() {
                    ui.label("No hay perfiles guardados.");
                } else {
                    for name in &self.profile_list {
                        ui.horizontal(|ui| {
                            if ui.button("Cargar").clicked() {
                                load = Some(name.clone());
                            }
                            if ui.button("Borrar").clicked() {
                                delete = Some(name.clone());
                            }
                            ui.label(name);
                        });
                    }
                }

                if let Some(name) = &load {
                    match core.load_profile(name, true) {
                        Ok(()) => {
                            self.sync_selection();
                            self.set_status(format!("Perfil cargado: {name}"), true);
                        }
                        Err(error) => self.set_status(error, false),
                    }
                }
                if let Some(name) = &delete {
                    match core.profile_store().delete(name) {
                        Ok(()) => {
                            self.profile_list = core.list_profiles().unwrap_or_default();
                            self.set_status(format!("Perfil borrado: {name}"), true);
                        }
                        Err(error) => self.set_status(error, false),
                    }
                }
            });

        self.show_profiles = open;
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
                TrayCommand::Reapply => {
                    let Some(core) = self.core.clone() else {
                        self.set_status("Detectando hardware…", true);
                        continue;
                    };
                    match core.reload_and_apply() {
                        Ok(()) => {
                            self.sync_selection();
                            self.set_status("Configuración recargada y aplicada.", true);
                        }
                        Err(error) => self.set_status(error, false),
                    }
                }
                TrayCommand::Rescan => {
                    let Some(core) = self.core.clone() else {
                        self.set_status("Detectando hardware…", true);
                        continue;
                    };
                    if let Err(error) = crate::restart_app(core.mock, false) {
                        self.set_status(error, false);
                    }
                }
                TrayCommand::Scene(name) => {
                    let Some(core) = self.core.clone() else {
                        continue;
                    };
                    match core.load_profile(&name, false) {
                        Ok(()) => self.set_status(format!("Escena «{name}» aplicada."), true),
                        Err(error) => self.set_status(error, false),
                    }
                }
                TrayCommand::SceneIndex(index) => {
                    let Some(core) = self.core.clone() else {
                        continue;
                    };
                    let name = core
                        .config
                        .read()
                        .automation
                        .scenes
                        .get(index)
                        .map(|scene| scene.name.clone());
                    if let Some(name) = name {
                        match core.load_profile(&name, false) {
                            Ok(()) => self.set_status(format!("Escena «{name}» aplicada."), true),
                            Err(error) => self.set_status(error, false),
                        }
                    }
                }
                TrayCommand::Off => {
                    let Some(core) = self.core.clone() else {
                        self.set_status("Detectando hardware…", true);
                        continue;
                    };
                    core.off_now();
                    self.set_status("Luces apagadas desde la bandeja (sin guardar).", true);
                }
                TrayCommand::Quit => {
                    self.quitting = true;
                    ctx.send_viewport_cmd(ViewportCommand::Close);
                    crate::schedule_forced_exit(5);
                }
            }
            ctx.request_repaint();
        }
    }
}

impl eframe::App for RgbApp {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        while let Ok(snapshot) = self.aio_temperature_rx.try_recv() {
            self.aio_temperature_snapshot = snapshot;
            ctx.request_repaint();
        }
        self.poll_aio_auto();
        self.maybe_auto_send();
        if self.aio_temperatures.enabled && self.aio_temperatures.auto_refresh_secs > 0 {
            ctx.request_repaint_after(Duration::from_millis(250));
        }
        self.poll_detection(ctx);

        if let Some(core) = self.core.clone() {
            if core.take_hotplug() {
                let warning = "Se detectó un cambio de hardware HID. Usa «Re-detectar» \
                               para actualizar la lista de dispositivos.";
                if !self.warnings.iter().any(|item| item == warning) {
                    self.warnings.push(warning.to_owned());
                }
                self.set_status(warning, true);
            }
        }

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

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        self.draw(ui, frame);
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        if let Some(core) = self.core.take() {
            if let Ok(mut core) = Arc::try_unwrap(core) {
                core.shutdown();
            }
        }
    }
}

fn color32(color: ColorRgb) -> Color32 {
    Color32::from_rgb(color.r, color.g, color.b)
}

fn rgba(color: Color32, alpha: u8) -> Color32 {
    Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), alpha)
}

fn divider(ui: &mut egui::Ui) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 1.0), Sense::hover());
    ui.painter()
        .rect_filled(rect, CornerRadius::ZERO, Color32::from_rgb(35, 38, 45));
}

fn sync_pill(ui: &mut egui::Ui, on: bool) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::new(88.0, 28.0), Sense::click());
    let painter = ui.painter();
    painter.rect_filled(
        rect,
        CornerRadius::same(14),
        if on {
            Color32::from_rgb(32, 44, 70)
        } else {
            Color32::from_rgb(30, 32, 38)
        },
    );
    painter.rect_stroke(
        rect,
        CornerRadius::same(14),
        Stroke::new(
            1.0,
            if on {
                Color32::from_rgb(58, 86, 140)
            } else {
                BORDER
            },
        ),
        StrokeKind::Inside,
    );
    let dot = Pos2::new(rect.left() + 14.0, rect.center().y);
    if on {
        painter.circle_filled(dot, 6.0, rgba(ACCENT, 55));
        painter.circle_filled(dot, 4.0, Color32::from_rgb(130, 165, 255));
    } else {
        painter.circle_stroke(dot, 4.0, Stroke::new(1.2, Color32::from_rgb(120, 126, 138)));
    }
    painter.text(
        Pos2::new(rect.left() + 24.0, rect.center().y),
        Align2::LEFT_CENTER,
        "Sync All",
        FontId::proportional(9.5),
        if on {
            Color32::WHITE
        } else {
            Color32::from_rgb(185, 190, 200)
        },
    );
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn target_badge(ui: &mut egui::Ui, text: &str) {
    egui::Frame::NONE
        .fill(Color32::from_rgb(20, 31, 52))
        .stroke(Stroke::new(1.0, Color32::from_rgb(44, 70, 118)))
        .corner_radius(9)
        .inner_margin(egui::Margin::symmetric(8, 3))
        .show(ui, |ui| {
            ui.label(
                RichText::new(text)
                    .size(9.0)
                    .strong()
                    .color(Color32::from_rgb(150, 180, 255)),
            );
        });
}

fn target_card(ui: &mut egui::Ui, label: &str, state: Option<ZoneState>, mapped: bool) {
    let width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 46.0), Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(rect, CornerRadius::same(10), Color32::from_rgb(25, 27, 32));
    painter.rect_stroke(
        rect,
        CornerRadius::same(10),
        Stroke::new(1.0, BORDER),
        StrokeKind::Inside,
    );

    let color = state.map(|state| state.color).unwrap_or(ColorRgb::BLACK);
    let dot = Pos2::new(rect.left() + 15.0, rect.center().y);
    if mapped {
        painter.circle_filled(dot, 6.5, rgba(color32(color), 42));
        painter.circle_filled(dot, 4.2, color32(color));
    } else {
        painter.circle_stroke(dot, 4.2, Stroke::new(1.1, DIM));
    }

    painter.text(
        Pos2::new(rect.left() + 28.0, rect.top() + 10.0),
        Align2::LEFT_TOP,
        label,
        FontId::proportional(12.0),
        Color32::WHITE,
    );
    let subtitle = match state {
        Some(state) => format!("{} · {}%", effect_name(state.mode), state.brightness),
        None => "Sin asignar".to_owned(),
    };
    painter.text(
        Pos2::new(rect.left() + 28.0, rect.bottom() - 10.0),
        Align2::LEFT_BOTTOM,
        subtitle,
        FontId::proportional(8.8),
        DIM,
    );
    if let Some(state) = state {
        painter.text(
            Pos2::new(rect.right() - 12.0, rect.center().y),
            Align2::RIGHT_CENTER,
            state.color.to_hex(),
            FontId::monospace(8.5),
            Color32::from_rgb(142, 148, 161),
        );
    }
}

fn action_button(ui: &mut egui::Ui, width: f32, text: &str, selected: bool) -> egui::Response {
    ui.add_sized(
        Vec2::new(width, 26.0),
        egui::Button::new(RichText::new(text).size(9.5).color(if selected {
            Color32::WHITE
        } else {
            Color32::from_rgb(200, 205, 214)
        }))
        .fill(if selected {
            Color32::from_rgb(30, 42, 66)
        } else {
            Color32::from_rgb(24, 26, 31)
        })
        .stroke(Stroke::new(
            1.0,
            if selected {
                Color32::from_rgb(52, 80, 132)
            } else {
                BORDER
            },
        ))
        .corner_radius(9),
    )
}

fn custom_color_card(ui: &mut egui::Ui, color: ColorRgb, active: bool) -> bool {
    let width = ui.available_width();
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, 42.0), Sense::click());
    let painter = ui.painter();
    painter.rect_filled(rect, CornerRadius::same(10), Color32::from_rgb(25, 27, 32));
    painter.rect_stroke(
        rect,
        CornerRadius::same(10),
        Stroke::new(
            1.0,
            if active {
                rgba(color32(color), 120)
            } else {
                BORDER
            },
        ),
        StrokeKind::Inside,
    );

    let swatch = Rect::from_min_size(
        Pos2::new(rect.left() + 10.0, rect.center().y - 13.0),
        Vec2::splat(26.0),
    );
    painter.rect_filled(
        swatch.expand(3.0),
        CornerRadius::same(9),
        rgba(color32(color), 30),
    );
    painter.rect_filled(swatch, CornerRadius::same(7), color32(color));
    painter.rect_stroke(
        swatch,
        CornerRadius::same(7),
        Stroke::new(1.0, Color32::from_white_alpha(34)),
        StrokeKind::Inside,
    );

    let text_x = swatch.right() + 10.0;
    painter.text(
        Pos2::new(text_x, rect.top() + 9.0),
        Align2::LEFT_TOP,
        "Selector personalizado",
        FontId::proportional(9.8),
        Color32::from_rgb(226, 229, 236),
    );
    painter.text(
        Pos2::new(text_x, rect.bottom() - 8.0),
        Align2::LEFT_BOTTOM,
        color.to_hex(),
        FontId::monospace(8.2),
        DIM,
    );
    painter.text(
        Pos2::new(rect.right() - 12.0, rect.center().y),
        Align2::RIGHT_CENTER,
        "›",
        FontId::proportional(16.0),
        Color32::from_rgb(110, 116, 130),
    );

    response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .clicked()
}

fn swatch_square(ui: &mut egui::Ui, color: ColorRgb, selected: bool, size: f32) -> bool {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(size), Sense::click());
    let painter = ui.painter();
    let radius = ((size * 0.27).round() as u8).max(4);
    painter.rect_filled(rect, CornerRadius::same(radius), color32(color));
    if selected {
        painter.rect_stroke(
            rect.expand(2.0),
            CornerRadius::same(radius + 2),
            Stroke::new(1.5, Color32::WHITE),
            StrokeKind::Outside,
        );
    } else if response.hovered() {
        painter.rect_stroke(
            rect.expand(2.0),
            CornerRadius::same(radius + 2),
            Stroke::new(1.0, Color32::from_white_alpha(150)),
            StrokeKind::Outside,
        );
    }
    response.on_hover_text(color.to_hex()).clicked()
}

struct DeviceChip {
    id: String,
    label: String,
    name: String,
    kind: &'static str,
    zones: usize,
    color: ColorRgb,
    enabled: bool,
}

fn chip_label(entry: &crate::drivers::DeviceEntry, index: usize, same_type: usize) -> String {
    let name = entry.meta.name.to_lowercase();
    let base = match entry.meta.device_type {
        DeviceType::Motherboard => "Placa",
        DeviceType::Dram => "RAM",
        DeviceType::Gpu => "GPU",
        DeviceType::Keyboard => "Teclado",
        DeviceType::Cooler => "AIO",
        DeviceType::Light | DeviceType::LedStrip => {
            if name.contains("fan") || name.contains("vent") {
                "Fan"
            } else {
                "Luz"
            }
        }
        DeviceType::Mouse => "Ratón",
        _ => "Equipo",
    };
    if same_type > 1 {
        format!("{base} {index}")
    } else {
        base.to_owned()
    }
}

fn device_chip(ui: &mut egui::Ui, chip: &DeviceChip) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::new(62.0, 24.0), Sense::click());
    let painter = ui.painter();
    let hovered = response.hovered();
    painter.rect_filled(
        rect,
        CornerRadius::same(8),
        if hovered {
            Color32::from_rgb(30, 32, 39)
        } else {
            Color32::from_rgb(24, 26, 31)
        },
    );
    painter.rect_stroke(
        rect,
        CornerRadius::same(8),
        Stroke::new(
            1.0,
            if hovered {
                Color32::from_rgb(62, 68, 81)
            } else {
                BORDER
            },
        ),
        StrokeKind::Inside,
    );
    let dot = Pos2::new(rect.left() + 9.0, rect.center().y);
    let (dot_color, text_color) = if chip.enabled {
        (color32(chip.color), Color32::from_rgb(214, 218, 226))
    } else {
        (Color32::from_rgb(72, 76, 86), DIM)
    };
    painter.circle_filled(dot, 4.5, rgba(dot_color, 38));
    painter.circle_filled(dot, 2.8, dot_color);
    painter.text(
        Pos2::new(rect.left() + 16.0, rect.center().y),
        Align2::LEFT_CENTER,
        &chip.label,
        FontId::proportional(8.5),
        text_color,
    );
    response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(format!(
            "{}\n{} · {} zonas{}",
            chip.name,
            chip.kind,
            chip.zones,
            if chip.enabled {
                ""
            } else {
                "\nOmitido: usa su propio software"
            }
        ))
}

fn resolve_aio_path(path: &str) -> PathBuf {
    let path = PathBuf::from(path);
    if path.is_absolute() {
        path
    } else {
        crate::config::base_dir().join(path)
    }
}

/// Recupera el archivo original a partir de `source-opt.mp4`.
fn aio_original_path(optimized: &Path) -> Option<PathBuf> {
    let stem = optimized.file_stem()?.to_string_lossy();
    let base = stem.strip_suffix("-opt")?;
    for extension in aio_display::VIDEO_EXTENSIONS
        .iter()
        .copied()
        .chain(std::iter::once("gif"))
    {
        let candidate = optimized.with_file_name(format!("{base}.{extension}"));
        if candidate.exists() {
            return Some(candidate);
        }
    }
    None
}

fn temperature_layout_label(layout: TemperatureLayout) -> &'static str {
    match layout {
        TemperatureLayout::Stacked => "Una encima de otra",
        TemperatureLayout::SideBySide => "Una al lado de otra",
    }
}

fn aio_fit_label(fit: AioFit) -> &'static str {
    match fit {
        AioFit::Fit => "Ajustar",
        AioFit::Fill => "Rellenar",
        AioFit::Stretch => "Estirar",
    }
}

fn effect_name(mode: LedMode) -> &'static str {
    match mode {
        LedMode::Static => "Static",
        LedMode::Breathing => "Breathing",
        LedMode::Rainbow => "RainbowCycle",
        LedMode::Wave => "ColorWave",
        LedMode::Gradient => "Gradient",
        LedMode::Comet => "Comet",
        LedMode::Chase => "Chase",
        LedMode::AudioPulse => "Audio reactivo",
        LedMode::AudioBars => "Ecualizador",
        LedMode::Ambilight => "Ambilight",
        LedMode::AmbilightEdge => "Ambilight bordes",
        LedMode::Off => "Off",
    }
}

fn zone_for_slot(key: PcSlotKey) -> Option<PcZone> {
    match key {
        PcSlotKey::FrontFan1 => Some(PcZone::Side1),
        PcSlotKey::FrontFan2 => Some(PcZone::Bottom1),
        PcSlotKey::RearFan => Some(PcZone::Top1),
        PcSlotKey::Aio => Some(PcZone::Aio),
        PcSlotKey::RamA => Some(PcZone::RamA),
        PcSlotKey::RamB => Some(PcZone::RamB),
        PcSlotKey::Gpu => Some(PcZone::Gpu),
        PcSlotKey::Keyboard => None,
    }
}

fn lerp_channel(a: u8, b: u8, t: f32) -> u8 {
    (a as f32 + (b as f32 - a as f32) * t)
        .round()
        .clamp(0.0, 255.0) as u8
}

fn emblem(ui: &mut egui::Ui, size: f32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(rect, CornerRadius::same(9), Color32::from_rgb(18, 19, 22));
    painter.rect_stroke(
        rect,
        CornerRadius::same(9),
        Stroke::new(1.0, BORDER),
        StrokeKind::Inside,
    );
    let bars = [(RED, 19.0f32), (GREEN, 14.0), (BLUE, 9.0)];
    let width = 5.0;
    let gap = 4.5;
    let total = width * 3.0 + gap * 2.0;
    let left = rect.center().x - total / 2.0;
    let bottom = rect.center().y + 10.5;
    for (index, (color, height)) in bars.iter().enumerate() {
        let x = left + index as f32 * (width + gap);
        let bar = Rect::from_min_max(Pos2::new(x, bottom - height), Pos2::new(x + width, bottom));
        painter.rect_filled(bar.expand(3.0), CornerRadius::same(4), rgba(*color, 26));
        painter.rect_filled(bar, CornerRadius::same(2), *color);
    }
}

fn icon_pill(ui: &mut egui::Ui, text: &str) -> egui::Response {
    ui.add(
        egui::Button::new(RichText::new(text).size(13.0))
            .fill(PILL)
            .corner_radius(15)
            .min_size(Vec2::splat(30.0)),
    )
}

fn minimal_slider(ui: &mut egui::Ui, value: &mut u8) -> bool {
    let width = ui.available_width();
    let (rect, mut response) =
        ui.allocate_exact_size(Vec2::new(width, 24.0), Sense::click_and_drag());
    let track = Rect::from_center_size(rect.center(), Vec2::new(width, 4.0));
    let t = *value as f32 / 100.0;
    let knob_x = track.left() + t * track.width();

    ui.painter()
        .rect_filled(track, CornerRadius::same(2), Color32::from_rgb(55, 55, 61));
    if knob_x > track.left() {
        ui.painter().rect_filled(
            Rect::from_min_max(track.left_top(), Pos2::new(knob_x, track.bottom())),
            CornerRadius::same(2),
            Color32::WHITE,
        );
    }
    ui.painter()
        .circle_filled(Pos2::new(knob_x, track.center().y), 7.0, Color32::WHITE);

    if response.dragged() || response.clicked() {
        if let Some(pos) = response.interact_pointer_pos() {
            let t = ((pos.x - track.left()) / track.width()).clamp(0.0, 1.0);
            let new = (t * 100.0).round() as u8;
            if new != *value {
                *value = new;
                response.mark_changed();
            }
        }
    }

    response.changed()
}
