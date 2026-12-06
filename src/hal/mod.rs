//! Capa de abstracción de hardware.
//!
//! Los drivers solo reciben un color final ya escalado por brillo. Los efectos
//! (respiración, arcoíris) viven en `engine`, no en cada driver, para que
//! cualquier dispositivo funcione igual.

pub mod bus_manager;
pub mod device_guard;
#[cfg(windows)]
pub mod dmi;
#[cfg(windows)]
pub mod ene;
pub mod hotplug;
#[cfg(windows)]
pub mod ite9;
pub mod mock_device;
pub mod msi_hid;
#[cfg(windows)]
pub mod nvapi;
#[cfg(windows)]
pub mod pawnio;
pub mod smbus;
pub mod steelseries_hid;
pub mod usb_hid;
#[cfg(windows)]
pub mod vendor;

use std::fmt;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// Color RGB de 8 bits por canal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ColorRgb {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl ColorRgb {
    pub const BLACK: Self = Self { r: 0, g: 0, b: 0 };
    pub const WHITE: Self = Self {
        r: 255,
        g: 255,
        b: 255,
    };

    #[allow(dead_code)]
    pub const fn new(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b }
    }

    pub const fn from_array(rgb: [u8; 3]) -> Self {
        Self {
            r: rgb[0],
            g: rgb[1],
            b: rgb[2],
        }
    }

    pub const fn to_array(self) -> [u8; 3] {
        [self.r, self.g, self.b]
    }

    /// Acepta `#RRGGBB` y `RRGGBB`.
    pub fn from_hex(input: &str) -> Option<Self> {
        let hex = input.trim().trim_start_matches('#');
        if hex.len() != 6 || !hex.is_ascii() {
            return None;
        }
        let value = u32::from_str_radix(hex, 16).ok()?;
        Some(Self {
            r: ((value >> 16) & 0xFF) as u8,
            g: ((value >> 8) & 0xFF) as u8,
            b: (value & 0xFF) as u8,
        })
    }

    #[allow(dead_code)]
    pub fn is_black(self) -> bool {
        self.r == 0 && self.g == 0 && self.b == 0
    }
    pub fn to_hex(self) -> String {
        format!("#{:02X}{:02X}{:02X}", self.r, self.g, self.b)
    }

    /// Escala el color por un brillo de 0 a 100.
    pub fn scaled(self, brightness: u8) -> Self {
        let pct = brightness.min(100) as u32;
        Self {
            r: ((self.r as u32 * pct) / 100) as u8,
            g: ((self.g as u32 * pct) / 100) as u8,
            b: ((self.b as u32 * pct) / 100) as u8,
        }
    }
}

impl Default for ColorRgb {
    fn default() -> Self {
        Self::BLACK
    }
}

impl Serialize for ColorRgb {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.to_hex())
    }
}

impl<'de> Deserialize<'de> for ColorRgb {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        Self::from_hex(&text)
            .ok_or_else(|| serde::de::Error::custom(format!("color inválido: {text}")))
    }
}

/// Modo de un canal o zona.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LedMode {
    #[default]
    Static,
    Off,
    Breathing,
    Rainbow,
    Wave,
    Gradient,
    Comet,
    Chase,
    /// Pulso de color con el nivel de la mezcla de audio del sistema.
    AudioPulse,
    /// Ecualizador espacial: barras que siguen el nivel de audio.
    AudioBars,
    /// Color medio de la pantalla (ambilight).
    Ambilight,
    /// Ambilight espacial: izquierda/derecha según la posición del LED.
    AmbilightEdge,
}

impl LedMode {
    pub const ALL: [Self; 12] = [
        Self::Static,
        Self::Off,
        Self::Breathing,
        Self::Rainbow,
        Self::Wave,
        Self::Gradient,
        Self::Comet,
        Self::Chase,
        Self::AudioPulse,
        Self::AudioBars,
        Self::Ambilight,
        Self::AmbilightEdge,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Static => "Estático",
            Self::Off => "Apagado",
            Self::Breathing => "Respiración",
            Self::Rainbow => "Arcoíris",
            Self::Wave => "Onda",
            Self::Gradient => "Degradado",
            Self::Comet => "Cometa",
            Self::Chase => "Persecución",
            Self::AudioPulse => "Audio reactivo",
            Self::AudioBars => "Ecualizador",
            Self::Ambilight => "Ambilight",
            Self::AmbilightEdge => "Ambilight bordes",
        }
    }

    /// Efectos que necesitan muestrear audio o pantalla en cada frame.
    pub const fn needs_audio(self) -> bool {
        matches!(self, Self::AudioPulse | Self::AudioBars)
    }

    pub const fn needs_ambilight(self) -> bool {
        matches!(self, Self::Ambilight | Self::AmbilightEdge)
    }

    /// Efectos cuyo color cambia con el tiempo (evita dormir el animador).
    pub const fn is_dynamic(self) -> bool {
        !matches!(self, Self::Static | Self::Off)
    }
}

/// Capa opcional que se suma al efecto base de una zona.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OverlayState {
    pub color: ColorRgb,
    pub opacity: u8,
    pub mode: LedMode,
}

impl OverlayState {
    pub const fn new(color: ColorRgb, opacity: u8, mode: LedMode) -> Self {
        Self {
            color,
            opacity,
            mode,
        }
    }
}

/// Estado configurado de una zona. El color es la base; el brillo se aplica
/// al calcular el color efectivo.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ZoneState {
    pub color: ColorRgb,
    pub brightness: u8,
    pub mode: LedMode,
    /// Segunda capa opcional (audio, ambilight, onda...) que se suma al color.
    pub overlay: Option<OverlayState>,
}

impl ZoneState {
    pub const fn new(color: ColorRgb, brightness: u8, mode: LedMode) -> Self {
        Self {
            color,
            brightness,
            mode,
            overlay: None,
        }
    }

    pub fn normalized(mut self) -> Self {
        self.brightness = self.brightness.min(100);
        if let Some(overlay) = &mut self.overlay {
            overlay.opacity = overlay.opacity.min(100);
        }
        self
    }

    pub fn needs_audio(&self) -> bool {
        self.mode.needs_audio()
            || self
                .overlay
                .is_some_and(|overlay| overlay.mode.needs_audio())
    }

    pub fn needs_ambilight(&self) -> bool {
        self.mode.needs_ambilight()
            || self
                .overlay
                .is_some_and(|overlay| overlay.mode.needs_ambilight())
    }

    pub fn is_dynamic(&self) -> bool {
        self.mode.is_dynamic()
            || self
                .overlay
                .is_some_and(|overlay| overlay.mode.is_dynamic())
    }
}

impl Default for ZoneState {
    fn default() -> Self {
        Self {
            color: ColorRgb::WHITE,
            brightness: 100,
            mode: LedMode::Static,
            overlay: None,
        }
    }
}

/// Tipo de backend que usa un dispositivo, para mostrarlo en la UI.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Backend {
    Mock,
    Hid,
    Smbus,
    /// RAM DDR5 con controlador ENE, acceso SMBus nativo.
    EneDram,
    /// Placa ASUS Aura con controlador ENE por SMBus.
    EneMobo,
    /// GPU con controlador ENE en el I2C de NVIDIA (modelos antiguos).
    EneGpu,
    /// GPU con controlador ITE9 en el I2C de NVIDIA (40/50 series).
    Ite9Gpu,
    /// Placa MSI Mystic Light por USB HID.
    MsiMystic,
    /// Teclado SteelSeries Apex por USB HID.
    SteelSeries,
}

impl Backend {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Mock => "simulado",
            Self::Hid => "USB HID",
            Self::Smbus => "SMBus / I2C",
            Self::EneDram => "ENE SMBus · RAM",
            Self::EneMobo => "ENE SMBus · Placa",
            Self::EneGpu => "ENE I2C · GPU",
            Self::Ite9Gpu => "ITE9 I2C · GPU",
            Self::MsiMystic => "MSI Mystic Light",
            Self::SteelSeries => "SteelSeries HID",
        }
    }

    #[allow(dead_code)]
    pub const fn device_type(self) -> DeviceType {
        match self {
            Self::Mock => DeviceType::Virtual,
            Self::Hid => DeviceType::Unknown,
            Self::Smbus => DeviceType::Dram,
            Self::EneDram => DeviceType::Dram,
            Self::EneMobo => DeviceType::Motherboard,
            Self::EneGpu | Self::Ite9Gpu => DeviceType::Gpu,
            Self::MsiMystic => DeviceType::Motherboard,
            Self::SteelSeries => DeviceType::Keyboard,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeviceType {
    #[default]
    Unknown,
    Motherboard,
    Dram,
    Gpu,
    Cooler,
    LedStrip,
    Keyboard,
    Mouse,
    Mousemat,
    Headset,
    Gamepad,
    Light,
    Speaker,
    Virtual,
    Storage,
    Case,
    Microphone,
    Accessory,
    Keypad,
    Laptop,
    Monitor,
}

impl DeviceType {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Unknown => "Desconocido",
            Self::Motherboard => "Placa base",
            Self::Dram => "Memoria RAM",
            Self::Gpu => "Gráfica",
            Self::Cooler => "Refrigeración",
            Self::LedStrip => "Tira LED",
            Self::Keyboard => "Teclado",
            Self::Mouse => "Ratón",
            Self::Mousemat => "Alfombrilla",
            Self::Headset => "Auriculares",
            Self::Gamepad => "Mando",
            Self::Light => "Luz",
            Self::Speaker => "Altavoz",
            Self::Virtual => "Virtual",
            Self::Storage => "Almacenamiento",
            Self::Case => "Caja",
            Self::Microphone => "Micrófono",
            Self::Accessory => "Accesorio",
            Self::Keypad => "Teclado numérico",
            Self::Laptop => "Portátil",
            Self::Monitor => "Monitor",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ZoneType {
    #[default]
    Single,
    Linear,
    Matrix,
    LinearLoop,
    MatrixLoopX,
    MatrixLoopY,
    Segmented,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MatrixMap {
    pub width: u32,
    pub height: u32,
    /// Índices de LED dentro de la zona; `u32::MAX` para huecos.
    pub data: Vec<u32>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SegmentInfo {
    pub name: String,
    pub start: usize,
    pub count: usize,
    pub kind: ZoneType,
    pub matrix: Option<MatrixMap>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LedInfo {
    pub name: String,
    /// Valor libre para el driver (código de tecla, índice de canal, etc.).
    pub value: u32,
}

/// Zona física o lógica de un dispositivo. `start`/`count` apuntan al vector
/// global de LEDs del dispositivo.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ZoneInfo {
    pub name: String,
    pub default_color: ColorRgb,
    pub kind: ZoneType,
    pub start: usize,
    pub count: usize,
    pub segments: Vec<SegmentInfo>,
    pub matrix: Option<MatrixMap>,
}

impl ZoneInfo {
    pub fn single(name: impl Into<String>, default_color: ColorRgb, start: usize) -> Self {
        Self {
            name: name.into(),
            default_color,
            kind: ZoneType::Single,
            start,
            count: 1,
            segments: Vec::new(),
            matrix: None,
        }
    }

    pub fn range(
        name: impl Into<String>,
        default_color: ColorRgb,
        start: usize,
        count: usize,
    ) -> Self {
        Self {
            name: name.into(),
            default_color,
            kind: ZoneType::Linear,
            start,
            count: count.max(1),
            segments: Vec::new(),
            matrix: None,
        }
    }
}

impl Default for ZoneInfo {
    fn default() -> Self {
        Self {
            name: String::new(),
            default_color: ColorRgb::BLACK,
            kind: ZoneType::Single,
            start: 0,
            count: 1,
            segments: Vec::new(),
            matrix: None,
        }
    }
}

/// Modo nativo del firmware (respiración, rainbow, etc.). En esta fase la
/// mayoría de dispositivos lo dejan vacío; el motor software sigue mandando.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModeInfo {
    pub name: String,
    pub value: u32,
    pub speed: u32,
    pub speed_min: u32,
    pub speed_max: u32,
    pub brightness: u8,
    pub brightness_min: u8,
    pub brightness_max: u8,
    pub direction: u8,
    pub colors: Vec<ColorRgb>,
    pub per_led: bool,
}

/// Metadatos de un dispositivo detectado.
#[derive(Clone, Debug)]
pub struct DeviceMeta {
    pub id: String,
    pub name: String,
    pub vendor: String,
    pub model: String,
    pub serial: String,
    pub location: String,
    pub device_type: DeviceType,
    pub backend: Backend,
    pub bus: String,
    pub zones: Vec<ZoneInfo>,
    pub leds: Vec<LedInfo>,
    pub modes: Vec<ModeInfo>,
}

#[allow(dead_code)]
pub type DeviceDescriptor = DeviceMeta;

impl DeviceMeta {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        id: impl Into<String>,
        name: impl Into<String>,
        vendor: impl Into<String>,
        device_type: DeviceType,
        backend: Backend,
        bus: impl Into<String>,
        zones: Vec<ZoneInfo>,
        leds: Vec<LedInfo>,
    ) -> Self {
        let name = name.into();
        let bus = bus.into();
        Self {
            id: id.into(),
            model: name.clone(),
            name,
            vendor: vendor.into(),
            serial: String::new(),
            location: bus.clone(),
            device_type,
            backend,
            bus,
            zones,
            leds,
            modes: Vec::new(),
        }
    }

    pub fn led_count(&self) -> usize {
        self.leds.len()
    }

    /// Expande un color por zona al vector completo de LEDs del dispositivo.
    pub fn frame_from_zones(&self, zone_colors: &[ColorRgb]) -> Vec<ColorRgb> {
        let count = self
            .led_count()
            .max(
                self.zones
                    .iter()
                    .map(|zone| zone.start + zone.count)
                    .max()
                    .unwrap_or(0),
            )
            .max(1);
        let mut frame = vec![ColorRgb::BLACK; count];

        for (index, zone) in self.zones.iter().enumerate() {
            let color = zone_colors
                .get(index)
                .copied()
                .unwrap_or(zone.default_color);
            let end = (zone.start + zone.count).min(frame.len());
            for led in zone.start..end {
                frame[led] = color;
            }
        }

        frame
    }

    pub fn zone_for_led(&self, led: usize) -> Option<usize> {
        self.zones
            .iter()
            .position(|zone| led >= zone.start && led < zone.start + zone.count)
    }
}

pub fn sequential_leds(count: usize, value_offset: u32) -> Vec<LedInfo> {
    (0..count)
        .map(|index| LedInfo {
            name: format!("LED {}", index + 1),
            value: value_offset + index as u32,
        })
        .collect()
}

/// Un controlador RGB vivo. Se guarda detrás de un mutex por dispositivo y
/// siempre se escribe a través de `DeviceManager`, que además limita el ritmo
/// del bus.
pub trait RgbDevice: Send {
    /// Compatibilidad con la UI y los perfiles por zona.
    fn set_zone(&mut self, zone: usize, color: ColorRgb) -> Result<(), HalError>;

    /// Escribe solo los LEDs indicados. El driver decide cómo agrupar.
    fn set_leds(&mut self, leds: &[(usize, ColorRgb)]) -> Result<(), HalError>;

    /// Escribe el frame completo de LEDs del dispositivo.
    fn set_all(&mut self, colors: &[ColorRgb]) -> Result<(), HalError>;

    /// Aplica los cambios pendientes (si el driver los acumula).
    fn flush(&mut self) -> Result<(), HalError> {
        Ok(())
    }

    /// Lee el color actual de una zona. Solo lo implementan los controladores
    /// que permiten leer sus registros (ENE SMBus/I2C). Los backends de solo
    /// escritura devuelven `Unsupported`.
    fn read_zone(&mut self, zone: usize) -> Result<ColorRgb, HalError> {
        let _ = zone;
        Err(HalError::Unsupported(
            "este backend no permite leer colores".to_owned(),
        ))
    }

    /// Lee un LED concreto.
    #[allow(dead_code)]
    fn read_led(&mut self, led: usize) -> Result<ColorRgb, HalError> {
        let _ = led;
        Err(HalError::Unsupported(
            "este backend no permite leer LEDs".to_owned(),
        ))
    }

    /// Activa un modo nativo del firmware, si el dispositivo lo soporta.
    #[allow(dead_code)]
    fn set_mode(&mut self, mode: usize) -> Result<(), HalError> {
        let _ = mode;
        Err(HalError::Unsupported(
            "este backend no tiene modos de hardware".to_owned(),
        ))
    }

    /// Vuelve al control por software (modo directo).
    fn set_software_mode(&mut self) -> Result<(), HalError> {
        Err(HalError::Unsupported(
            "este backend no permite volver al modo directo".to_owned(),
        ))
    }

    /// Guarda el modo activo en la memoria no volátil del dispositivo.
    #[allow(dead_code)]
    fn save_mode(&mut self) -> Result<(), HalError> {
        Err(HalError::Unsupported(
            "este backend no permite guardar modos".to_owned(),
        ))
    }

    /// Redimensiona una zona ARGB configurable.
    #[allow(dead_code)]
    fn configure_zone(&mut self, zone: usize, count: usize) -> Result<(), HalError> {
        let _ = (zone, count);
        Err(HalError::Unsupported(
            "este backend no permite redimensionar zonas".to_owned(),
        ))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HalError {
    /// El backend no está disponible (driver ausente, sin permisos, etc.).
    Unavailable(String),
    /// Fallo de transporte (HID, bus, sistema operativo).
    Transport(String),
    /// El dispositivo no responde con el protocolo esperado.
    Protocol(String),
    InvalidZone(usize),
    Unsupported(String),
}

impl fmt::Display for HalError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unavailable(message) => write!(f, "no disponible: {message}"),
            Self::Transport(message) => write!(f, "transporte: {message}"),
            Self::Protocol(message) => write!(f, "protocolo: {message}"),
            Self::InvalidZone(zone) => write!(f, "zona {zone} fuera de rango"),
            Self::Unsupported(message) => write!(f, "no soportado: {message}"),
        }
    }
}

impl std::error::Error for HalError {}

impl From<hidapi::HidError> for HalError {
    fn from(error: hidapi::HidError) -> Self {
        Self::Transport(error.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> DeviceMeta {
        DeviceMeta::new(
            "demo",
            "Demo",
            "rgb-lite",
            DeviceType::Virtual,
            Backend::Mock,
            "mock",
            vec![
                ZoneInfo::range("Zona A", ColorRgb::new(255, 0, 0), 0, 2),
                ZoneInfo::single("Zona B", ColorRgb::new(0, 0, 255), 2),
            ],
            sequential_leds(3, 0),
        )
    }

    #[test]
    fn expande_colores_de_zona_a_leds() {
        let meta = sample();
        let frame = meta.frame_from_zones(&[ColorRgb::new(0, 255, 0)]);
        assert_eq!(frame.len(), 3);
        assert_eq!(frame[0], ColorRgb::new(0, 255, 0));
        assert_eq!(frame[1], ColorRgb::new(0, 255, 0));
        // La zona sin color explícito usa su color por defecto.
        assert_eq!(frame[2], ColorRgb::new(0, 0, 255));
    }

    #[test]
    fn localiza_la_zona_de_un_led() {
        let meta = sample();
        assert_eq!(meta.zone_for_led(0), Some(0));
        assert_eq!(meta.zone_for_led(1), Some(0));
        assert_eq!(meta.zone_for_led(2), Some(1));
        assert_eq!(meta.zone_for_led(3), None);
    }
}
