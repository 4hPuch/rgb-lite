//! Capa de abstracción de hardware.
//!
//! Los drivers solo reciben un color final ya escalado por brillo. Los efectos
//! (respiración, arcoíris) viven en `engine`, no en cada driver, para que
//! cualquier dispositivo funcione igual.

pub mod bus_manager;
pub mod mock_device;
pub mod openrgb;
pub mod smbus;
pub mod usb_hid;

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
}

impl LedMode {
    pub const ALL: [Self; 4] = [Self::Static, Self::Off, Self::Breathing, Self::Rainbow];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Static => "Estático",
            Self::Off => "Apagado",
            Self::Breathing => "Respiración",
            Self::Rainbow => "Arcoíris",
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
}

impl ZoneState {
    pub const fn new(color: ColorRgb, brightness: u8, mode: LedMode) -> Self {
        Self {
            color,
            brightness,
            mode,
        }
    }

    pub fn normalized(mut self) -> Self {
        self.brightness = self.brightness.min(100);
        self
    }
}

impl Default for ZoneState {
    fn default() -> Self {
        Self {
            color: ColorRgb::WHITE,
            brightness: 100,
            mode: LedMode::Static,
        }
    }
}

/// Tipo de backend que usa un dispositivo, para mostrarlo en la UI.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Backend {
    Mock,
    Hid,
    Smbus,
    OpenRgb,
}

impl Backend {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Mock => "simulado",
            Self::Hid => "USB HID",
            Self::Smbus => "SMBus / I2C",
            Self::OpenRgb => "OpenRGB",
        }
    }
}

/// Metadatos de una zona física.
#[derive(Clone, Debug)]
pub struct ZoneMeta {
    pub name: String,
    pub default_color: ColorRgb,
}

/// Metadatos de un dispositivo detectado.
#[derive(Clone, Debug)]
pub struct DeviceMeta {
    pub id: String,
    pub name: String,
    pub backend: Backend,
    pub bus: String,
    pub zones: Vec<ZoneMeta>,
}

/// Un controlador RGB vivo. Se guarda detrás de un mutex por dispositivo y
/// siempre se escribe a través de `DeviceManager`, que además limita el ritmo
/// del bus.
pub trait RgbDevice: Send {
    fn set_zone(&mut self, zone: usize, color: ColorRgb) -> Result<(), HalError>;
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
