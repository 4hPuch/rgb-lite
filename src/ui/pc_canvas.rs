//! Lienzo vectorial interactivo del PC y modelo de datos de sus componentes.
//!
//! El dibujo es 100 % vectorial: caja, placa, AIO, RAM, GPU y diez
//! ventiladores. Cada ventilador, el AIO, las dos RAM y la GPU son zonas
//! independientes con hover, selección y tooltip. Los colores salen de los
//! samples animados de cada zona.

use egui::{
    Align2, Color32, CornerRadius, FontId, Painter, Pos2, Rect, RichText, Sense, Shape, Stroke,
    StrokeKind, Ui, Vec2,
};

use crate::controller::Core;
use crate::drivers::DeviceEntry;
use crate::engine::effective_color_for_led_ctx;
use crate::hal::{ColorRgb, DeviceType, LedMode, ZoneState};

const SAMPLES: usize = 16;
const ACCENT: Color32 = Color32::from_rgb(120, 170, 255);

const CASE: Color32 = Color32::from_rgb(18, 20, 25);
const CASE_EDGE: Color32 = Color32::from_rgb(44, 49, 58);
const INNER: Color32 = Color32::from_rgb(11, 13, 16);
const BOARD: Color32 = Color32::from_rgb(27, 31, 39);
const BOARD_EDGE: Color32 = Color32::from_rgb(46, 52, 62);
const METAL: Color32 = Color32::from_rgb(33, 38, 46);
const METAL_HI: Color32 = Color32::from_rgb(56, 63, 74);
const DARK: Color32 = Color32::from_rgb(9, 11, 14);
const DIM_RING: Color32 = Color32::from_rgb(54, 60, 70);
const UNMAPPED_RING: Color32 = Color32::from_rgb(78, 84, 95);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PcSlotKey {
    RamA,
    RamB,
    Aio,
    Gpu,
    FrontFan1,
    FrontFan2,
    RearFan,
    Keyboard,
}

impl PcSlotKey {
    pub const ALL: [Self; 7] = [
        Self::RamA,
        Self::RamB,
        Self::Aio,
        Self::Gpu,
        Self::FrontFan1,
        Self::FrontFan2,
        Self::RearFan,
    ];

    pub const fn config_key(self) -> Option<&'static str> {
        match self {
            Self::Aio => Some("aio"),
            Self::FrontFan1 => Some("front_fan_1"),
            Self::FrontFan2 => Some("front_fan_2"),
            Self::RearFan => Some("rear_fan"),
            _ => None,
        }
    }
}

/// Una zona clicable del lienzo. Diez ventiladores, el AIO, dos RAM y la GPU.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PcZone {
    Top1,
    Top2,
    Top3,
    Side1,
    Side2,
    Side3,
    Bottom1,
    Bottom2,
    Bottom3,
    Rear,
    Aio,
    RamA,
    RamB,
    Gpu,
}

impl PcZone {
    #[allow(dead_code)]
    pub const ALL: [Self; 14] = [
        Self::Top1,
        Self::Top2,
        Self::Top3,
        Self::Side1,
        Self::Side2,
        Self::Side3,
        Self::Bottom1,
        Self::Bottom2,
        Self::Bottom3,
        Self::Rear,
        Self::Aio,
        Self::RamA,
        Self::RamB,
        Self::Gpu,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Top1 => "Top Fan 1",
            Self::Top2 => "Top Fan 2",
            Self::Top3 => "Top Fan 3",
            Self::Side1 => "Side Fan 1",
            Self::Side2 => "Side Fan 2",
            Self::Side3 => "Side Fan 3",
            Self::Bottom1 => "Bottom Fan 1",
            Self::Bottom2 => "Bottom Fan 2",
            Self::Bottom3 => "Bottom Fan 3",
            Self::Rear => "Rear Fan",
            Self::Aio => "AIO Block",
            Self::RamA => "RAM Stick A",
            Self::RamB => "RAM Stick B",
            Self::Gpu => "GPU",
        }
    }

    pub const fn slot(self) -> PcSlotKey {
        match self {
            Self::Top1 | Self::Top2 | Self::Top3 | Self::Rear => PcSlotKey::RearFan,
            Self::Side1 | Self::Side2 | Self::Side3 => PcSlotKey::FrontFan1,
            Self::Bottom1 | Self::Bottom2 | Self::Bottom3 => PcSlotKey::FrontFan2,
            Self::Aio => PcSlotKey::Aio,
            Self::RamA => PcSlotKey::RamA,
            Self::RamB => PcSlotKey::RamB,
            Self::Gpu => PcSlotKey::Gpu,
        }
    }

    /// Desfase de color entre ventiladores del mismo canal.
    pub const fn shift(self) -> usize {
        match self {
            Self::Top1 | Self::Side1 | Self::Bottom1 => 0,
            Self::Top2 | Self::Side2 | Self::Bottom2 => 5,
            Self::Top3 | Self::Side3 | Self::Bottom3 => 10,
            Self::Rear => 3,
            _ => 0,
        }
    }
}

#[derive(Clone, Debug)]
pub struct PcSlot {
    pub key: PcSlotKey,
    pub device_id: Option<String>,
    pub device_name: String,
    pub zone: usize,
    pub zone_name: String,
    pub state: Option<ZoneState>,
    pub samples: Vec<ColorRgb>,
}

impl PcSlot {
    fn empty(key: PcSlotKey) -> Self {
        Self {
            key,
            device_id: None,
            device_name: String::new(),
            zone: 0,
            zone_name: String::new(),
            state: None,
            samples: Vec::new(),
        }
    }

    pub fn is_mapped(&self) -> bool {
        self.device_id.is_some() && self.state.is_some()
    }

    pub fn mode(&self) -> LedMode {
        self.state.map(|state| state.mode).unwrap_or(LedMode::Off)
    }

    pub fn target(&self) -> Option<(&str, usize)> {
        self.device_id.as_deref().map(|device| (device, self.zone))
    }
}

#[derive(Clone, Debug)]
pub struct ZoneChoice {
    pub device_id: String,
    pub device_name: String,
    pub zone: usize,
    pub zone_name: String,
}

impl ZoneChoice {
    pub fn label(&self) -> String {
        format!("{} · {}", self.device_name, self.zone_name)
    }
}

pub struct PcScene {
    pub slots: Vec<PcSlot>,
    pub keyboard: Option<PcSlot>,
    pub choices: Vec<ZoneChoice>,
    pub time: f32,
}

impl PcScene {
    pub fn build(core: &Core, time: f32) -> Self {
        let entries = core.devices.entries();
        let pc = core.config.read().pc.clone();
        let mock = core.mock;

        let mut rams: Vec<&DeviceEntry> = entries
            .iter()
            .filter(|entry| entry.meta.device_type == DeviceType::Dram)
            .collect();
        rams.sort_by(|a, b| a.meta.id.cmp(&b.meta.id));

        let gpu = entries
            .iter()
            .find(|entry| entry.meta.device_type == DeviceType::Gpu);
        let keyboard = entries
            .iter()
            .find(|entry| entry.meta.device_type == DeviceType::Keyboard);

        let mock_target = |id: &str| {
            entries
                .iter()
                .find(|entry| entry.meta.id == id)
                .map(|entry| (entry.meta.id.clone(), 0usize))
        };

        let mut slots = Vec::with_capacity(7);
        for key in PcSlotKey::ALL {
            let target = match key {
                PcSlotKey::RamA => rams.first().map(|entry| (entry.meta.id.clone(), 0)),
                PcSlotKey::RamB => rams.get(1).map(|entry| (entry.meta.id.clone(), 0)),
                PcSlotKey::Gpu => gpu.map(|entry| (entry.meta.id.clone(), 0)),
                PcSlotKey::Aio => {
                    if mock {
                        mock_target(crate::hal::mock_device::AIO_ID)
                    } else {
                        pc.target("aio")
                            .map(|(device, zone)| (device.to_owned(), zone))
                    }
                }
                PcSlotKey::FrontFan1 => {
                    if mock {
                        mock_target(crate::hal::mock_device::FRONT_FAN_1_ID)
                    } else {
                        pc.target("front_fan_1")
                            .map(|(device, zone)| (device.to_owned(), zone))
                    }
                }
                PcSlotKey::FrontFan2 => {
                    if mock {
                        mock_target(crate::hal::mock_device::FRONT_FAN_2_ID)
                    } else {
                        pc.target("front_fan_2")
                            .map(|(device, zone)| (device.to_owned(), zone))
                    }
                }
                PcSlotKey::RearFan => {
                    if mock {
                        mock_target(crate::hal::mock_device::REAR_FAN_ID)
                    } else {
                        pc.target("rear_fan")
                            .map(|(device, zone)| (device.to_owned(), zone))
                    }
                }
                PcSlotKey::Keyboard => None,
            };

            slots.push(make_slot(core, key, target, time));
        }

        let keyboard_slot = keyboard.map(|entry| {
            make_slot(
                core,
                PcSlotKey::Keyboard,
                Some((entry.meta.id.clone(), 0)),
                time,
            )
        });

        let choices = entries
            .iter()
            .flat_map(|entry| {
                entry
                    .meta
                    .zones
                    .iter()
                    .enumerate()
                    .map(move |(zone, zone_meta)| ZoneChoice {
                        device_id: entry.meta.id.clone(),
                        device_name: entry.meta.name.clone(),
                        zone,
                        zone_name: zone_meta.name.clone(),
                    })
            })
            .collect();

        Self {
            slots,
            keyboard: keyboard_slot,
            choices,
            time,
        }
    }

    pub fn slot(&self, key: PcSlotKey) -> Option<&PcSlot> {
        self.slots.iter().find(|slot| slot.key == key)
    }

    pub fn zone_slot(&self, zone: PcZone) -> Option<&PcSlot> {
        self.slot(zone.slot())
    }
}

fn make_slot(core: &Core, key: PcSlotKey, target: Option<(String, usize)>, time: f32) -> PcSlot {
    let mut slot = PcSlot::empty(key);
    let Some((device_id, zone)) = target else {
        return slot;
    };

    let Some(entry) = core
        .devices
        .entries()
        .iter()
        .find(|entry| entry.meta.id == device_id)
    else {
        return slot;
    };
    let Some(zone_meta) = entry.meta.zones.get(zone) else {
        return slot;
    };

    let state = core
        .zone_state(&device_id, zone)
        .unwrap_or_else(|| ZoneState::new(zone_meta.default_color, 100, LedMode::Static));
    let context = core.effect_context();
    let count = zone_meta.count.max(1);
    let samples = (0..SAMPLES)
        .map(|index| {
            let led = (index * count / SAMPLES).min(count - 1);
            effective_color_for_led_ctx(&state, zone, led, count, time, &context)
        })
        .collect();

    let id = device_id.clone();
    slot.device_id = Some(device_id);
    slot.device_name = entry.meta.name.clone();
    slot.zone = zone;
    slot.zone_name = zone_meta.name.clone();
    slot.state = Some(state);
    slot.samples = samples;

    // Si hay colores por LED (por ejemplo desde el puente OpenRGB), la vista
    // muestra esos colores en lugar de la animación de zona.
    if core.has_led_overrides(&id) {
        let frame = core.led_frame(&id);
        let start = zone_meta.start;
        let count = zone_meta.count.max(1);
        slot.samples = (0..SAMPLES)
            .map(|index| {
                let led = start + (index * count / SAMPLES).min(count - 1);
                frame.get(led).copied().unwrap_or(ColorRgb::BLACK)
            })
            .collect();
    }

    slot
}

/// Dibuja la caja vectorial y devuelve la zona clickeada, si hay alguna.
pub fn show(ui: &mut Ui, scene: &PcScene, selected: Option<PcZone>) -> Option<PcZone> {
    let available = ui.available_size();
    if available.x < 120.0 || available.y < 120.0 {
        return None;
    }
    let (response, painter) = ui.allocate_painter(available, Sense::hover());
    let rect = response.rect;
    let case = fit_case(rect);

    painter.rect_filled(rect, CornerRadius::ZERO, Color32::from_rgb(11, 12, 14));

    let mut canvas = Canvas {
        ui,
        painter,
        case,
        scene,
        selected,
        clicked: None,
    };
    canvas.draw();
    canvas.clicked
}

fn fit_case(outer: Rect) -> Rect {
    let available = outer.shrink2(Vec2::new(18.0, 14.0));
    let size = available.width().min(available.height()).min(780.0);
    Rect::from_center_size(available.center(), Vec2::splat(size))
}

struct Canvas<'a> {
    ui: &'a Ui,
    painter: Painter,
    case: Rect,
    scene: &'a PcScene,
    selected: Option<PcZone>,
    clicked: Option<PcZone>,
}

impl Canvas<'_> {
    fn p(&self, x: f32, y: f32) -> Pos2 {
        Pos2::new(
            self.case.left() + x * self.case.width(),
            self.case.top() + y * self.case.height(),
        )
    }

    fn r(&self, x0: f32, y0: f32, x1: f32, y1: f32) -> Rect {
        Rect::from_min_max(self.p(x0, y0), self.p(x1, y1))
    }

    fn unit(&self) -> f32 {
        self.case.width().min(self.case.height())
    }

    fn draw(&mut self) {
        self.draw_case();
        self.draw_radiator();
        self.draw_board();
        self.draw_shroud();
        self.draw_brackets();

        self.draw_tubes();
        self.draw_top_fans();
        self.draw_rear_fan();
        self.draw_aio();
        self.draw_ram();
        self.draw_gpu();
        self.draw_side_fans();
        self.draw_bottom_fans();
    }

    fn draw_shroud(&self) {
        let shroud = self.r(0.092, 0.700, 0.706, 0.746);
        self.painter
            .rect_filled(shroud, CornerRadius::same(2), Color32::from_rgb(24, 27, 33));
        self.painter.line_segment(
            [self.p(0.096, 0.700), self.p(0.702, 0.700)],
            Stroke::new(1.0, Color32::from_rgb(48, 54, 64)),
        );
        // Rejilla de ventilación del lado izquierdo.
        for vent in 0..7 {
            let x = 0.104 + vent as f32 * 0.010;
            self.painter.line_segment(
                [self.p(x, 0.708), self.p(x, 0.738)],
                Stroke::new(1.0, Color32::from_rgb(16, 19, 24)),
            );
        }
        // Corte limpio en el borde derecho.
        self.painter.line_segment(
            [self.p(0.690, 0.704), self.p(0.690, 0.744)],
            Stroke::new(1.0, Color32::from_rgb(16, 19, 24)),
        );
    }

    fn draw_radiator(&self) {
        let rad = self.r(0.235, 0.062, 0.735, 0.112);
        self.painter
            .rect_filled(rad, CornerRadius::same(3), Color32::from_rgb(24, 28, 34));
        self.painter.rect_stroke(
            rad,
            CornerRadius::same(3),
            Stroke::new(1.0, Color32::from_rgb(44, 50, 59)),
            StrokeKind::Inside,
        );
        let mut fin = 0.245f32;
        while fin < 0.725 {
            self.painter.line_segment(
                [self.p(fin, 0.069), self.p(fin, 0.105)],
                Stroke::new(0.7, Color32::from_rgb(33, 38, 46)),
            );
            fin += 0.008;
        }
    }

    fn draw_case(&self) {
        let outer = self.r(0.035, 0.012, 0.965, 0.992);
        for layer in 1..=5 {
            self.painter.rect_filled(
                outer.expand(layer as f32 * 3.0),
                CornerRadius::same(8 + layer as u8),
                Color32::from_black_alpha(10),
            );
        }
        self.painter.rect_filled(outer, CornerRadius::same(8), CASE);
        self.painter.rect_stroke(
            outer,
            CornerRadius::same(8),
            Stroke::new(1.2, CASE_EDGE),
            StrokeKind::Inside,
        );

        // Panel lateral / fondo interior.
        self.painter.rect_filled(
            self.r(0.075, 0.052, 0.94, 0.952),
            CornerRadius::same(3),
            INNER,
        );

        // Cristal templado con un reflejo tenue en diagonal.
        let glass = self.r(0.078, 0.055, 0.937, 0.949);
        self.painter.rect_stroke(
            glass,
            CornerRadius::same(3),
            Stroke::new(1.0, Color32::from_rgb(30, 34, 41)),
            StrokeKind::Inside,
        );
        self.painter.add(Shape::convex_polygon(
            vec![
                glass.left_top(),
                Pos2::new(glass.left() + glass.width() * 0.42, glass.top()),
                Pos2::new(glass.left(), glass.top() + glass.height() * 0.52),
            ],
            Color32::from_white_alpha(4),
            Stroke::NONE,
        ));

        // Marco superior de la caja y raíles del radiador.
        self.painter
            .rect_filled(self.r(0.06, 0.02, 0.95, 0.05), CornerRadius::same(3), METAL);
        self.painter.line_segment(
            [self.p(0.10, 0.118), self.p(0.90, 0.118)],
            Stroke::new(1.0, Color32::from_rgb(40, 45, 54)),
        );

        // Suelo plano y peana.
        self.painter.rect_filled(
            self.r(0.06, 0.862, 0.94, 0.952),
            CornerRadius::same(2),
            Color32::from_rgb(20, 23, 28),
        );
        self.painter.line_segment(
            [self.p(0.09, 0.862), self.p(0.91, 0.862)],
            Stroke::new(1.0, Color32::from_rgb(42, 47, 56)),
        );
        for vent in 0..12 {
            let x = 0.11 + vent as f32 * 0.066;
            self.painter.line_segment(
                [self.p(x, 0.905), self.p(x + 0.036, 0.905)],
                Stroke::new(1.4, Color32::from_rgb(13, 15, 19)),
            );
        }
        self.painter.rect_filled(
            self.r(0.088, 0.952, 0.912, 0.968),
            CornerRadius::same(2),
            Color32::from_rgb(14, 16, 20),
        );
        for foot in [0.14f32, 0.78] {
            self.painter.rect_filled(
                self.r(foot, 0.968, foot + 0.08, 0.985),
                CornerRadius::same(2),
                DARK,
            );
        }

        // Laterales del chasis.
        self.painter.line_segment(
            [self.p(0.062, 0.06), self.p(0.062, 0.95)],
            Stroke::new(2.0, Color32::from_rgb(28, 32, 39)),
        );
        self.painter.line_segment(
            [self.p(0.938, 0.06), self.p(0.938, 0.95)],
            Stroke::new(2.0, Color32::from_rgb(28, 32, 39)),
        );
    }

    fn draw_board(&self) {
        let board = self.r(0.12, 0.10, 0.705, 0.680);
        self.painter
            .rect_filled(board, CornerRadius::same(2), BOARD);
        self.painter.rect_stroke(
            board,
            CornerRadius::same(2),
            Stroke::new(1.0, BOARD_EDGE),
            StrokeKind::Inside,
        );

        // Trazas sutiles de la placa.
        for trace in 0..9 {
            let y = 0.15 + trace as f32 * 0.052;
            self.painter.line_segment(
                [self.p(0.135, y), self.p(0.26, y)],
                Stroke::new(0.8, Color32::from_rgb(30, 35, 43)),
            );
        }
        for trace in 0..6 {
            let x = 0.60 + trace as f32 * 0.016;
            self.painter.line_segment(
                [self.p(x, 0.12), self.p(x, 0.46)],
                Stroke::new(0.8, Color32::from_rgb(29, 34, 41)),
            );
        }

        // I/O trasero y disipadores.
        self.painter.rect_filled(
            self.r(0.122, 0.102, 0.196, 0.262),
            CornerRadius::same(2),
            Color32::from_rgb(30, 35, 43),
        );
        for fin in 0..7 {
            let y = 0.115 + fin as f32 * 0.020;
            self.painter.line_segment(
                [self.p(0.128, y), self.p(0.19, y)],
                Stroke::new(1.0, Color32::from_rgb(18, 21, 26)),
            );
        }
        self.painter.rect_filled(
            self.r(0.205, 0.105, 0.345, 0.142),
            CornerRadius::same(2),
            METAL,
        );
        for fin in 0..10 {
            let x = 0.212 + fin as f32 * 0.0135;
            self.painter.line_segment(
                [self.p(x, 0.109), self.p(x, 0.138)],
                Stroke::new(1.2, Color32::from_rgb(17, 20, 25)),
            );
        }
        self.painter.rect_filled(
            self.r(0.203, 0.155, 0.242, 0.302),
            CornerRadius::same(2),
            METAL,
        );

        // Zócalo y chipset.
        self.painter.rect_filled(
            self.r(0.300, 0.300, 0.412, 0.412),
            CornerRadius::same(2),
            Color32::from_rgb(14, 17, 21),
        );
        self.painter.rect_filled(
            self.r(0.132, 0.565, 0.252, 0.672),
            CornerRadius::same(3),
            METAL,
        );
        for fin in 0..6 {
            let y = 0.576 + fin as f32 * 0.016;
            self.painter.line_segment(
                [self.p(0.138, y), self.p(0.246, y)],
                Stroke::new(0.8, Color32::from_rgb(20, 23, 29)),
            );
        }

        // Ranuras PCIe bajo la GPU.
        for slot in 0..3 {
            let y = 0.500 + slot as f32 * 0.034;
            self.painter.rect_filled(
                self.r(0.128, y, 0.694, y + 0.014),
                CornerRadius::same(1),
                Color32::from_rgb(13, 15, 19),
            );
        }

        // Conector 24 pines y pequeños headers.
        self.painter.rect_filled(
            self.r(0.672, 0.245, 0.699, 0.352),
            CornerRadius::same(1),
            Color32::from_rgb(12, 14, 18),
        );
        for pin in 0..12 {
            let y = 0.252 + pin as f32 * 0.008;
            self.painter.rect_filled(
                self.r(0.676, y, 0.695, y + 0.004),
                CornerRadius::ZERO,
                METAL_HI,
            );
        }
        for header in 0..4 {
            let y = 0.44 + header as f32 * 0.03;
            self.painter.rect_filled(
                self.r(0.64, y, 0.662, y + 0.012),
                CornerRadius::same(1),
                Color32::from_rgb(30, 35, 43),
            );
        }
    }

    fn draw_brackets(&self) {
        for slot in 0..7 {
            let y = 0.196 + slot as f32 * 0.064;
            let rect = self.r(0.078, y, 0.112, y + 0.052);
            self.painter
                .rect_filled(rect, CornerRadius::same(1), Color32::from_rgb(28, 32, 39));
            self.painter.rect_stroke(
                rect,
                CornerRadius::same(1),
                Stroke::new(0.8, Color32::from_rgb(45, 50, 60)),
                StrokeKind::Inside,
            );
            self.painter.circle_filled(
                self.p(0.095, y + 0.026),
                self.unit() * 0.0045,
                Color32::from_rgb(12, 14, 18),
            );
        }
    }

    fn draw_top_fans(&mut self) {
        let centers = [(0.320f32, 0.180f32), (0.480, 0.180), (0.640, 0.180)];
        let zones = [PcZone::Top1, PcZone::Top2, PcZone::Top3];
        for (index, (x, y)) in centers.into_iter().enumerate() {
            let zone = zones[index];
            let slot = self.scene.zone_slot(zone);
            let (samples, active, mapped) = slot_state(slot);
            let center = self.p(zone_x(x), y);
            let rx = self.unit() * 0.076;
            let ry = self.unit() * 0.030;
            let frame = Rect::from_center_size(center, Vec2::new(rx * 2.1, ry * 2.4));
            self.painter
                .rect_filled(frame, CornerRadius::same(3), Color32::from_rgb(21, 24, 29));
            self.painter.rect_stroke(
                frame,
                CornerRadius::same(3),
                Stroke::new(1.0, Color32::from_rgb(40, 45, 54)),
                StrokeKind::Inside,
            );
            self.draw_strip(
                Rect::from_center_size(
                    Pos2::new(center.x, center.y - ry * 1.75),
                    Vec2::new(rx * 1.86, self.unit() * 0.012),
                ),
                &samples,
                active,
                mapped,
                zone.shift(),
            );
            self.draw_fan_face(
                center,
                rx,
                ry,
                &samples,
                active,
                mapped,
                zone.shift() as usize,
                &zones[index],
            );
            self.zone_hit(frame, zone);
        }
    }

    fn draw_bottom_fans(&mut self) {
        let centers = [(0.285f32, 0.782f32), (0.470, 0.782), (0.655, 0.782)];
        let zones = [PcZone::Bottom1, PcZone::Bottom2, PcZone::Bottom3];
        for (index, (x, y)) in centers.into_iter().enumerate() {
            let zone = zones[index];
            let slot = self.scene.zone_slot(zone);
            let (samples, active, mapped) = slot_state(slot);
            let center = self.p(zone_x(x), y);
            let rx = self.unit() * 0.088;
            let ry = self.unit() * 0.034;
            let frame = Rect::from_center_size(center, Vec2::new(rx * 2.1, ry * 2.5));
            self.painter
                .rect_filled(frame, CornerRadius::same(3), Color32::from_rgb(21, 24, 29));
            self.painter.rect_stroke(
                frame,
                CornerRadius::same(3),
                Stroke::new(1.0, Color32::from_rgb(40, 45, 54)),
                StrokeKind::Inside,
            );
            self.draw_strip(
                Rect::from_center_size(
                    Pos2::new(center.x, center.y + ry * 1.78),
                    Vec2::new(rx * 1.86, self.unit() * 0.013),
                ),
                &samples,
                active,
                mapped,
                zone.shift(),
            );
            self.draw_fan_face(
                center,
                rx,
                ry,
                &samples,
                active,
                mapped,
                zone.shift() as usize,
                &zones[index],
            );
            self.zone_hit(frame, zone);
        }
    }

    fn draw_side_fans(&mut self) {
        let rows = [0.310f32, 0.475, 0.640];
        let zones = [PcZone::Side1, PcZone::Side2, PcZone::Side3];
        for (index, y) in rows.into_iter().enumerate() {
            let zone = zones[index];
            let slot = self.scene.zone_slot(zone);
            let (samples, active, mapped) = slot_state(slot);
            let center = self.p(0.812, y);
            let radius = self.unit() * 0.078;
            let frame = Rect::from_center_size(center, Vec2::splat(radius * 2.18));
            self.painter
                .rect_filled(frame, CornerRadius::same(6), Color32::from_rgb(22, 25, 30));
            self.painter.rect_stroke(
                frame,
                CornerRadius::same(6),
                Stroke::new(1.2, Color32::from_rgb(43, 48, 57)),
                StrokeKind::Inside,
            );
            for (dx, dy) in [
                (-0.42f32, -0.42f32),
                (0.42, -0.42),
                (-0.42, 0.42),
                (0.42, 0.42),
            ] {
                let screw = center + Vec2::new(dx * radius * 2.0, dy * radius * 2.0);
                self.painter.circle_filled(
                    screw,
                    self.unit() * 0.006,
                    Color32::from_rgb(11, 13, 16),
                );
                self.painter.circle_stroke(
                    screw,
                    self.unit() * 0.006,
                    Stroke::new(1.0, Color32::from_rgb(52, 58, 68)),
                );
                self.painter.line_segment(
                    [
                        screw + Vec2::new(-self.unit() * 0.003, 0.0),
                        screw + Vec2::new(self.unit() * 0.003, 0.0),
                    ],
                    Stroke::new(0.8, Color32::from_rgb(18, 21, 26)),
                );
            }
            self.draw_fan_face(
                center,
                radius,
                radius,
                &samples,
                active,
                mapped,
                zone.shift() as usize,
                &zones[index],
            );
            self.zone_hit(frame, zone);
        }
    }

    fn draw_rear_fan(&mut self) {
        let slot = self.scene.zone_slot(PcZone::Rear);
        let (samples, active, mapped) = slot_state(slot);
        let center = self.p(0.185, 0.318);
        let rx = self.unit() * 0.050;
        let ry = self.unit() * 0.075;
        let frame = Rect::from_center_size(center, Vec2::new(rx * 2.5, ry * 2.3));
        self.painter
            .rect_filled(frame, CornerRadius::same(5), Color32::from_rgb(21, 24, 29));
        self.painter.rect_stroke(
            frame,
            CornerRadius::same(5),
            Stroke::new(1.1, Color32::from_rgb(43, 48, 57)),
            StrokeKind::Inside,
        );
        self.draw_fan_face(
            center,
            rx,
            ry,
            &samples,
            active,
            mapped,
            PcZone::Rear.shift() as usize,
            &PcZone::Rear,
        );
        self.zone_hit(frame, PcZone::Rear);
    }

    fn draw_aio(&mut self) {
        let slot = self.scene.zone_slot(PcZone::Aio);
        let (samples, active, mapped) = slot_state(slot);
        let center = self.p(0.355, 0.355);
        let radius = self.unit() * 0.073;

        self.painter.circle_filled(center, radius * 1.10, DARK);
        self.painter
            .circle_filled(center, radius, Color32::from_rgb(26, 30, 37));
        self.painter.circle_stroke(
            center,
            radius,
            Stroke::new(self.unit() * 0.004, Color32::from_rgb(58, 65, 76)),
        );
        self.painter
            .circle_filled(center, radius * 0.80, Color32::from_rgb(15, 18, 23));

        // Anillo RGB concéntrico.
        self.draw_ring(
            center,
            radius * 0.60,
            radius * 0.60,
            self.unit() * 0.0095,
            &samples,
            active,
            mapped,
            0,
        );

        self.painter
            .circle_filled(center, radius * 0.34, Color32::from_rgb(12, 15, 19));
        self.painter.circle_stroke(
            center,
            radius * 0.34,
            Stroke::new(1.0, Color32::from_rgb(45, 51, 61)),
        );
        self.painter
            .circle_filled(center, radius * 0.10, Color32::from_rgb(28, 33, 40));

        let hit = Rect::from_center_size(center, Vec2::splat(radius * 2.3));
        let response = self
            .ui
            .interact(hit, self.ui.scope_id().with("pc-aio"), Sense::click());
        if self.selected == Some(PcZone::Aio) {
            self.painter
                .circle_stroke(center, radius * 1.12, Stroke::new(1.6, ACCENT));
        } else if response.hovered() {
            self.painter
                .circle_stroke(center, radius * 1.10, Stroke::new(1.0, Color32::WHITE));
        }
        let response = response.on_hover_ui(|ui| self.tooltip(ui, PcZone::Aio));
        if response.clicked() {
            self.clicked = Some(PcZone::Aio);
        }
    }

    fn draw_ram(&mut self) {
        self.draw_ram_stick(PcZone::RamA, 0.437, 0.474);
        self.draw_ram_stick(PcZone::RamB, 0.489, 0.526);
    }

    fn draw_ram_stick(&mut self, zone: PcZone, x0: f32, x1: f32) {
        let slot = self.scene.zone_slot(zone);
        let (samples, active, mapped) = slot_state(slot);
        let rect = self.r(x0, 0.205, x1, 0.478);
        self.painter
            .rect_filled(rect, CornerRadius::same(3), Color32::from_rgb(27, 31, 38));
        self.painter.rect_stroke(
            rect,
            CornerRadius::same(3),
            Stroke::new(1.0, Color32::from_rgb(44, 50, 60)),
            StrokeKind::Inside,
        );

        // Chips laterales.
        for chip in 0..3 {
            let y = 0.238 + chip as f32 * 0.075;
            self.painter.rect_filled(
                self.r(x0 + 0.004, y, x0 + 0.011, y + 0.030),
                CornerRadius::same(1),
                Color32::from_rgb(17, 20, 25),
            );
            self.painter.rect_filled(
                self.r(x1 - 0.011, y, x1 - 0.004, y + 0.030),
                CornerRadius::same(1),
                Color32::from_rgb(17, 20, 25),
            );
        }

        // Barra RGB vertical.
        let bar = self.r(x0 + 0.012, 0.219, x1 - 0.012, 0.464);
        self.draw_bar(bar, &samples, active, mapped, zone.shift(), true);
        self.painter.rect_stroke(
            bar.expand(1.0),
            CornerRadius::same(2),
            Stroke::new(0.8, Color32::from_rgb(12, 14, 18)),
            StrokeKind::Inside,
        );

        let hit = rect.expand2(Vec2::new(self.unit() * 0.008, self.unit() * 0.006));
        let response = self.ui.interact(
            hit,
            self.ui.scope_id().with(("pc-ram", zone as u8)),
            Sense::click(),
        );
        self.outline_zone(response, hit, zone, false);
    }

    fn draw_gpu(&mut self) {
        let slot = self.scene.zone_slot(PcZone::Gpu);
        let (samples, active, mapped) = slot_state(slot);
        let body = self.r(0.12, 0.555, 0.716, 0.660);

        // Anclaje trasero de la tarjeta.
        let bracket = self.r(0.104, 0.556, 0.122, 0.662);
        self.painter.rect_filled(
            bracket,
            CornerRadius::same(1),
            Color32::from_rgb(32, 37, 45),
        );
        self.painter.rect_stroke(
            bracket,
            CornerRadius::same(1),
            Stroke::new(0.8, Color32::from_rgb(55, 62, 73)),
            StrokeKind::Inside,
        );
        self.painter.circle_filled(
            self.p(0.113, 0.575),
            self.unit() * 0.004,
            Color32::from_rgb(12, 14, 18),
        );

        self.painter
            .rect_filled(body, CornerRadius::same(3), Color32::from_rgb(36, 42, 51));
        self.painter.rect_stroke(
            body,
            CornerRadius::same(3),
            Stroke::new(1.1, Color32::from_rgb(62, 70, 83)),
            StrokeKind::Inside,
        );
        // Backplate superior.
        self.painter.rect_filled(
            self.r(0.12, 0.555, 0.716, 0.568),
            CornerRadius::same(2),
            Color32::from_rgb(47, 54, 65),
        );
        self.painter.line_segment(
            [self.p(0.13, 0.569), self.p(0.705, 0.569)],
            Stroke::new(1.0, Color32::from_rgb(24, 28, 34)),
        );
        // Conector de alimentación en el borde superior.
        let socket = self.r(0.462, 0.545, 0.498, 0.558);
        self.painter
            .rect_filled(socket, CornerRadius::same(1), Color32::from_rgb(12, 15, 19));
        for pin in 0..6 {
            let x = 0.466 + pin as f32 * 0.0055;
            self.painter.line_segment(
                [self.p(x, 0.548), self.p(x, 0.555)],
                Stroke::new(1.0, Color32::from_rgb(90, 99, 113)),
            );
        }

        // Aletas del disipador.
        let mut fin_x = 0.145f32;
        while fin_x < 0.665 {
            self.painter.line_segment(
                [self.p(fin_x, 0.583), self.p(fin_x, 0.624)],
                Stroke::new(0.8, Color32::from_rgb(41, 47, 57)),
            );
            fin_x += 0.0045;
        }
        self.painter.rect_filled(
            self.r(0.12, 0.624, 0.716, 0.660),
            CornerRadius::same(2),
            Color32::from_rgb(31, 36, 43),
        );
        self.painter.line_segment(
            [self.p(0.125, 0.624), self.p(0.71, 0.624)],
            Stroke::new(1.0, Color32::from_rgb(62, 70, 82)),
        );

        // Detalles del shroud.
        for fin in 0..3 {
            let x = 0.19 + fin as f32 * 0.022;
            self.painter.add(Shape::convex_polygon(
                vec![
                    self.p(x, 0.636),
                    self.p(x + 0.014, 0.636),
                    self.p(x + 0.008, 0.648),
                    self.p(x - 0.006, 0.648),
                ],
                Color32::from_rgb(14, 16, 21),
                Stroke::NONE,
            ));
        }

        // Barra RGB segmentada del extremo derecho.
        let bar = self.r(0.696, 0.566, 0.710, 0.650);
        self.draw_segmented_edge(bar, &samples, active, mapped);

        // Logotipo iluminado.
        let color = if active {
            to_light(sample_color(&samples, samples.len() / 2, 0))
        } else {
            Color32::from_rgb(80, 88, 100)
        };
        self.painter.text(
            self.p(0.688, 0.655),
            Align2::RIGHT_BOTTOM,
            "REPUBLIC OF GAMERS",
            FontId::proportional((self.unit() * 0.0145).max(8.0)),
            color,
        );

        // Cable de alimentación trenzado con peine.
        let p0 = self.p(0.475, 0.555);
        let c = self.p(0.545, 0.615);
        let p1 = self.p(0.515, 0.720);
        for offset in [-0.007f32, 0.0, 0.007] {
            let pts: Vec<Pos2> = (0..=24)
                .map(|step| {
                    let t = step as f32 / 24.0;
                    let point = quadratic(p0, c, p1, t);
                    point + Vec2::new(offset * self.case.width(), 0.0)
                })
                .collect();
            self.painter.add(Shape::line(
                pts,
                Stroke::new(self.unit() * 0.005, Color32::from_rgb(8, 10, 13)),
            ));
        }
        let comb = self.r(0.487, 0.615, 0.535, 0.629);
        self.painter
            .rect_filled(comb, CornerRadius::same(2), Color32::from_rgb(70, 78, 90));
        for slot in 0..3 {
            let x = comb.left() + comb.width() * (0.18 + slot as f32 * 0.28);
            self.painter.line_segment(
                [
                    Pos2::new(x, comb.top() + 2.0),
                    Pos2::new(x, comb.bottom() - 2.0),
                ],
                Stroke::new(1.0, Color32::from_rgb(30, 34, 42)),
            );
        }

        let hit = body.expand2(Vec2::new(self.unit() * 0.004, self.unit() * 0.004));
        let response = self
            .ui
            .interact(hit, self.ui.scope_id().with("pc-gpu"), Sense::click());
        self.outline_zone(response, hit, PcZone::Gpu, false);
    }

    fn draw_tubes(&self) {
        let start_a = self.p(0.404, 0.392);
        let start_b = self.p(0.398, 0.372);
        let end_a = self.p(0.646, 0.120);
        let end_b = self.p(0.664, 0.136);
        let c1_a = self.p(0.505, 0.520);
        let c2_a = self.p(0.675, 0.430);
        let c1_b = self.p(0.470, 0.540);
        let c2_b = self.p(0.700, 0.400);

        for (from, c1, c2, to) in [(start_a, c1_a, c2_a, end_a), (start_b, c1_b, c2_b, end_b)] {
            let pts: Vec<Pos2> = (0..=40)
                .map(|step| cubic(from, c1, c2, to, step as f32 / 40.0))
                .collect();
            self.painter.add(Shape::line(
                pts.clone(),
                Stroke::new(self.unit() * 0.0135, Color32::from_rgb(6, 8, 10)),
            ));
            let shine: Vec<Pos2> = pts.iter().map(|p| *p + Vec2::new(-1.2, -1.2)).collect();
            self.painter.add(Shape::line(
                shine,
                Stroke::new(self.unit() * 0.0026, Color32::from_rgb(48, 54, 64)),
            ));
        }

        // Racores del radiador.
        for fitting in [(0.641f32, 0.118f32), (0.659, 0.134)] {
            let rect = Rect::from_center_size(
                self.p(fitting.0, fitting.1),
                Vec2::new(self.unit() * 0.028, self.unit() * 0.028),
            );
            self.painter
                .rect_filled(rect, CornerRadius::same(2), Color32::from_rgb(34, 39, 47));
            self.painter.rect_stroke(
                rect,
                CornerRadius::same(2),
                Stroke::new(1.0, Color32::from_rgb(58, 65, 76)),
                StrokeKind::Inside,
            );
        }
    }

    fn draw_fan_face(
        &mut self,
        center: Pos2,
        rx: f32,
        ry: f32,
        samples: &[ColorRgb],
        active: bool,
        mapped: bool,
        shift: usize,
        zone: &PcZone,
    ) {
        let angle = self.scene.time * 4.2 + *zone as u32 as f32 * 0.37;
        let blade_color = if mapped {
            Color32::from_rgb(41, 47, 57)
        } else {
            Color32::from_rgb(35, 40, 49)
        };
        let blade_edge = Color32::from_rgb(18, 21, 26);

        self.painter.add(Shape::convex_polygon(
            ellipse_points(center, rx * 0.94, ry * 0.94, 48),
            Color32::from_rgb(12, 15, 19),
            Stroke::NONE,
        ));

        for blade in 0..7 {
            let base = angle + blade as f32 * std::f32::consts::TAU / 7.0;
            let point = |offset: f32, radius: f32| {
                center
                    + Vec2::new(
                        (base + offset).cos() * rx * radius,
                        (base + offset).sin() * ry * radius,
                    )
            };
            self.painter.add(Shape::convex_polygon(
                vec![
                    point(0.0, 0.24),
                    point(0.22, 0.88),
                    point(0.46, 0.84),
                    point(0.30, 0.28),
                ],
                blade_color,
                Stroke::new(0.7, blade_edge),
            ));
        }

        self.painter
            .circle_filled(center, rx * 0.30, Color32::from_rgb(11, 13, 17));
        self.painter.circle_stroke(
            center,
            rx * 0.30,
            Stroke::new(1.0, Color32::from_rgb(53, 60, 71)),
        );
        self.painter
            .circle_filled(center, rx * 0.17, Color32::from_rgb(23, 27, 33));
        self.painter
            .circle_filled(center, rx * 0.07, Color32::from_rgb(12, 14, 18));

        self.draw_ring(
            center,
            rx * 0.90,
            ry * 0.90,
            self.unit() * 0.0045,
            samples,
            active,
            mapped,
            shift,
        );
    }

    fn draw_ring(
        &self,
        center: Pos2,
        rx: f32,
        ry: f32,
        width: f32,
        samples: &[ColorRgb],
        active: bool,
        mapped: bool,
        shift: usize,
    ) {
        let segments = 64;
        let main = if active {
            to_light(sample_color(samples, samples.len() / 2, shift))
        } else if mapped {
            DIM_RING
        } else {
            UNMAPPED_RING
        };
        if active {
            for (grow, alpha) in [(2.0f32, 30u8), (4.5, 14), (7.5, 6)] {
                self.painter.add(Shape::closed_line(
                    ellipse_points(center, rx + grow, ry + grow, segments),
                    Stroke::new(width * 1.4, with_alpha(main, alpha)),
                ));
            }
        }
        for segment in 0..segments {
            let a0 = segment as f32 / segments as f32 * std::f32::consts::TAU;
            let a1 = (segment + 1) as f32 / segments as f32 * std::f32::consts::TAU;
            let color = if active {
                to_light(sample_color(
                    samples,
                    segment * samples.len() / segments,
                    shift,
                ))
            } else if mapped {
                DIM_RING
            } else {
                UNMAPPED_RING
            };
            self.painter.line_segment(
                [
                    center + Vec2::new(a0.cos() * rx, a0.sin() * ry),
                    center + Vec2::new(a1.cos() * rx, a1.sin() * ry),
                ],
                Stroke::new(width, color),
            );
        }
    }

    fn draw_strip(
        &self,
        rect: Rect,
        samples: &[ColorRgb],
        active: bool,
        mapped: bool,
        shift: usize,
    ) {
        if active {
            let main = to_light(sample_color(samples, samples.len() / 2, shift));
            self.painter.rect_filled(
                rect.expand(3.0),
                CornerRadius::same(2),
                with_alpha(main, 14),
            );
        }
        let segments = 32;
        for segment in 0..segments {
            let from = segment as f32 / segments as f32;
            let to = (segment + 1) as f32 / segments as f32;
            let color = if active {
                to_light(sample_color(
                    samples,
                    segment * samples.len() / segments,
                    shift,
                ))
            } else if mapped {
                Color32::from_rgb(52, 58, 68)
            } else {
                Color32::from_rgb(74, 80, 90)
            };
            let piece = Rect::from_min_max(
                Pos2::new(rect.left() + rect.width() * from, rect.top()),
                Pos2::new(rect.left() + rect.width() * to, rect.bottom()),
            );
            self.painter
                .rect_filled(piece, CornerRadius::same(1), color);
        }
    }

    fn draw_bar(
        &self,
        rect: Rect,
        samples: &[ColorRgb],
        active: bool,
        mapped: bool,
        shift: usize,
        vertical: bool,
    ) {
        if active {
            let main = to_light(sample_color(samples, samples.len() / 2, shift));
            self.painter.rect_filled(
                rect.expand(2.5),
                CornerRadius::same(3),
                with_alpha(main, 16),
            );
        }
        let segments = 24;
        for segment in 0..segments {
            let from = segment as f32 / segments as f32;
            let to = (segment + 1) as f32 / segments as f32;
            let color = if active {
                to_light(sample_color(
                    samples,
                    segment * samples.len() / segments,
                    shift,
                ))
            } else if mapped {
                Color32::from_rgb(48, 54, 64)
            } else {
                Color32::from_rgb(72, 78, 88)
            };
            let piece = if vertical {
                Rect::from_min_max(
                    Pos2::new(rect.left(), rect.top() + rect.height() * from),
                    Pos2::new(rect.right(), rect.top() + rect.height() * to),
                )
            } else {
                Rect::from_min_max(
                    Pos2::new(rect.left() + rect.width() * from, rect.top()),
                    Pos2::new(rect.left() + rect.width() * to, rect.bottom()),
                )
            };
            self.painter
                .rect_filled(piece, CornerRadius::same(1), color);
        }
    }

    fn draw_segmented_edge(&self, rect: Rect, samples: &[ColorRgb], active: bool, mapped: bool) {
        let cells = 9;
        let gap = self.unit() * 0.004;
        let height = (rect.height() - gap * (cells as f32 - 1.0)) / cells as f32;
        if active {
            let main = to_light(sample_color(samples, samples.len() / 2, 0));
            self.painter.rect_filled(
                rect.expand(3.0),
                CornerRadius::same(3),
                with_alpha(main, 18),
            );
        }
        for cell in 0..cells {
            let color = if active {
                to_light(sample_color(samples, cell * samples.len() / cells, 0))
            } else if mapped {
                Color32::from_rgb(44, 50, 60)
            } else {
                Color32::from_rgb(70, 76, 86)
            };
            let y = rect.top() + cell as f32 * (height + gap);
            self.painter.rect_filled(
                Rect::from_min_size(Pos2::new(rect.left(), y), Vec2::new(rect.width(), height)),
                CornerRadius::same(1),
                color,
            );
        }
    }

    fn zone_hit(&mut self, rect: Rect, zone: PcZone) {
        let response = self.ui.interact(
            rect,
            self.ui.scope_id().with(("pc-fan", zone as u8)),
            Sense::click(),
        );
        self.outline_zone(response, rect, zone, true);
    }

    fn outline_zone(&mut self, response: egui::Response, rect: Rect, zone: PcZone, rounded: bool) {
        let selected = self.selected == Some(zone);
        if selected {
            if rounded {
                self.painter.rect_stroke(
                    rect.expand(2.0),
                    CornerRadius::same(7),
                    Stroke::new(1.5, ACCENT),
                    StrokeKind::Outside,
                );
            } else {
                self.painter.rect_stroke(
                    rect.expand(2.0),
                    CornerRadius::same(4),
                    Stroke::new(1.5, ACCENT),
                    StrokeKind::Outside,
                );
            }
        } else if response.hovered() {
            self.painter.rect_stroke(
                rect.expand(2.0),
                CornerRadius::same(7),
                Stroke::new(1.0, Color32::WHITE),
                StrokeKind::Outside,
            );
        }
        let response = response.on_hover_ui(|ui| self.tooltip(ui, zone));
        if response.clicked() {
            self.clicked = Some(zone);
        }
    }

    fn tooltip(&self, ui: &mut Ui, zone: PcZone) {
        ui.label(RichText::new(zone.label()).strong());
        if let Some(slot) = self.scene.zone_slot(zone) {
            if let Some(state) = slot.state {
                ui.label(
                    RichText::new(format!(
                        "{} · {} %",
                        mode_name(state.mode),
                        state.brightness
                    ))
                    .size(10.5),
                );
                ui.label(
                    RichText::new(format!("{} · {}", slot.device_name, slot.zone_name)).size(10.0),
                );
            } else {
                ui.label(RichText::new("Sin asignar. Haz clic para elegir zona.").size(10.0));
            }
        }
    }
}

fn slot_state(slot: Option<&PcSlot>) -> (Vec<ColorRgb>, bool, bool) {
    match slot {
        Some(slot) => (
            slot.samples.clone(),
            slot.is_mapped() && slot.mode() != LedMode::Off,
            slot.is_mapped(),
        ),
        None => (Vec::new(), false, false),
    }
}

fn zone_x(x: f32) -> f32 {
    x
}

fn ellipse_points(center: Pos2, rx: f32, ry: f32, segments: usize) -> Vec<Pos2> {
    (0..segments)
        .map(|index| {
            let angle = index as f32 * std::f32::consts::TAU / segments as f32;
            center + Vec2::new(angle.cos() * rx, angle.sin() * ry)
        })
        .collect()
}

fn quadratic(a: Pos2, control: Pos2, b: Pos2, t: f32) -> Pos2 {
    let u = 1.0 - t;
    let x = u * u * a.x + 2.0 * u * t * control.x + t * t * b.x;
    let y = u * u * a.y + 2.0 * u * t * control.y + t * t * b.y;
    Pos2::new(x, y)
}

fn cubic(a: Pos2, c1: Pos2, c2: Pos2, b: Pos2, t: f32) -> Pos2 {
    let u = 1.0 - t;
    let x = u * u * u * a.x + 3.0 * u * u * t * c1.x + 3.0 * u * t * t * c2.x + t * t * t * b.x;
    let y = u * u * u * a.y + 3.0 * u * u * t * c1.y + 3.0 * u * t * t * c2.y + t * t * t * b.y;
    Pos2::new(x, y)
}

fn sample_color(samples: &[ColorRgb], index: usize, shift: usize) -> ColorRgb {
    if samples.is_empty() {
        return ColorRgb::BLACK;
    }
    samples[(index + shift) % samples.len()]
}

fn to_light(color: ColorRgb) -> Color32 {
    let lift = |value: u8| (value as f32 * 0.80 + 50.0) as u8;
    Color32::from_rgb(lift(color.r), lift(color.g), lift(color.b))
}

fn with_alpha(color: Color32, alpha: u8) -> Color32 {
    Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), alpha)
}

fn mode_name(mode: LedMode) -> &'static str {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::controller::Core;

    #[test]
    fn el_mock_mapea_los_siete_componentes() {
        let core = Core::bootstrap(true, false);
        let scene = PcScene::build(&core, 0.0);
        assert_eq!(scene.slots.len(), 7);
        assert!(scene.keyboard.is_none());
        assert_eq!(
            scene
                .slot(PcSlotKey::RamA)
                .and_then(|slot| slot.device_id.as_deref()),
            Some(crate::hal::mock_device::RAM_A_ID)
        );
        assert_eq!(
            scene
                .slot(PcSlotKey::Aio)
                .and_then(|slot| slot.device_id.as_deref()),
            Some(crate::hal::mock_device::AIO_ID)
        );
    }

    #[test]
    fn las_catorce_zonas_apuntan_a_su_canal() {
        assert_eq!(PcZone::ALL.len(), 14);
        assert_eq!(PcZone::Side2.slot(), PcSlotKey::FrontFan1);
        assert_eq!(PcZone::Bottom3.slot(), PcSlotKey::FrontFan2);
        assert_eq!(PcZone::Rear.slot(), PcSlotKey::RearFan);
        assert_eq!(PcZone::Top2.slot(), PcSlotKey::RearFan);
        assert_eq!(PcZone::RamB.slot(), PcSlotKey::RamB);
    }
}
