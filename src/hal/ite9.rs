//! Controlador RGB ITE9 de las GPU MSI de 40 y 50 series.
//!
//! Las GPU ASUS usan ENE en `0x67` (ver `ene.rs`); el ITE9 de `0x68` es el
//! controlador de MSI.
//!
//! - `0x2E = 0` y `0x22 = 0x1C` preparan el controlador.
//! - `0x30`, `0x31`, `0x32` son R, G y B.
//! - `0x36` es el brillo (20 = 20 %, 100 = 100 %).
//! - `0x22 = 0x13` aplica el modo estático.
//!
//! Es una única zona para toda la iluminación de la tarjeta.

#![cfg(windows)]

use std::sync::Arc;
use std::time::Duration;

use parking_lot::Mutex;

use crate::hal::bus_manager::BusKey;
use crate::hal::nvapi::{NvApi, NvApiI2c};
use crate::hal::smbus::SmbusTransport;
use crate::hal::{
    sequential_leds, Backend, ColorRgb, DeviceMeta, DeviceType, HalError, RgbDevice, ZoneInfo,
};

const ADDRESS: u8 = 0x68;
const REG_UNKNOWN: u8 = 0x2E;
const REG_MODE: u8 = 0x22;
const REG_RED: u8 = 0x30;
const REG_GREEN: u8 = 0x31;
const REG_BLUE: u8 = 0x32;
const REG_BRIGHTNESS: u8 = 0x36;
const MODE_IDLE: u8 = 0x1C;
const MODE_STATIC: u8 = 0x13;
const BRIGHTNESS_MAX: u8 = 100;

/// Modos conocidos del ITE9; se usan solo como comprobación de detección.
const KNOWN_MODES: [u8; 21] = [
    0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09, 0x0A, 0x0B, 0x0C, 0x0D, 0x0F, 0x11, 0x13,
    0x14, 0x15, 0x16, 0x1A, 0x1C,
];

pub struct Ite9Gpu {
    transport: Arc<Mutex<Box<dyn SmbusTransport>>>,
    last: Option<ColorRgb>,
    bus_key: BusKey,
}

impl Ite9Gpu {
    pub fn bus_key(&self) -> BusKey {
        self.bus_key.clone()
    }

    fn write(transport: &mut dyn SmbusTransport, register: u8, value: u8) -> Result<(), HalError> {
        transport.write_byte_data(ADDRESS, register, value)?;
        std::thread::sleep(Duration::from_millis(20));
        Ok(())
    }

    fn apply(&mut self, color: ColorRgb) -> Result<(), HalError> {
        let mut bus = self.transport.lock();

        Self::write(bus.as_mut(), REG_UNKNOWN, 0x00)?;
        Self::write(bus.as_mut(), REG_MODE, MODE_IDLE)?;
        Self::write(bus.as_mut(), REG_RED, color.r)?;
        Self::write(bus.as_mut(), REG_GREEN, color.g)?;
        Self::write(bus.as_mut(), REG_BLUE, color.b)?;
        Self::write(bus.as_mut(), REG_BRIGHTNESS, BRIGHTNESS_MAX)?;
        Self::write(bus.as_mut(), REG_MODE, MODE_STATIC)?;

        self.last = Some(color);
        Ok(())
    }
}

impl RgbDevice for Ite9Gpu {
    fn set_zone(&mut self, zone: usize, color: ColorRgb) -> Result<(), HalError> {
        if zone != 0 {
            return Err(HalError::InvalidZone(zone));
        }
        if self.last == Some(color) {
            return Ok(());
        }
        self.apply(color)
    }

    fn set_leds(&mut self, leds: &[(usize, ColorRgb)]) -> Result<(), HalError> {
        let color = leds
            .iter()
            .find(|(led, _)| *led == 0)
            .map(|(_, color)| *color)
            .or_else(|| leds.first().map(|(_, color)| *color))
            .unwrap_or(ColorRgb::BLACK);
        if self.last == Some(color) {
            return Ok(());
        }
        self.apply(color)
    }

    fn set_all(&mut self, colors: &[ColorRgb]) -> Result<(), HalError> {
        let color = colors.first().copied().unwrap_or(ColorRgb::BLACK);
        if self.last == Some(color) {
            return Ok(());
        }
        self.apply(color)
    }

    fn read_zone(&mut self, zone: usize) -> Result<ColorRgb, HalError> {
        if zone != 0 {
            return Err(HalError::InvalidZone(zone));
        }

        let mut bus = self.transport.lock();
        std::thread::sleep(Duration::from_millis(20));
        let r = bus.read_byte_data(ADDRESS, REG_RED)?;
        let g = bus.read_byte_data(ADDRESS, REG_GREEN)?;
        let b = bus.read_byte_data(ADDRESS, REG_BLUE)?;
        Ok(ColorRgb::new(r, g, b))
    }

    fn read_led(&mut self, led: usize) -> Result<ColorRgb, HalError> {
        if led != 0 {
            return Err(HalError::InvalidZone(led));
        }
        self.read_zone(0)
    }
}

fn probe(transport: &mut dyn SmbusTransport) -> bool {
    // El ITE9 entra en un modo de bajo consumo en el que todas las lecturas
    // devuelven 0x00. La secuencia de despertar es la misma que la de
    // programación: 0x2E = 0 y 0x22 = IDLE.
    if transport
        .write_byte_data(ADDRESS, REG_UNKNOWN, 0x00)
        .is_err()
    {
        return false;
    }
    std::thread::sleep(Duration::from_millis(20));
    if transport
        .write_byte_data(ADDRESS, REG_MODE, MODE_IDLE)
        .is_err()
    {
        return false;
    }
    std::thread::sleep(Duration::from_millis(20));

    // El ITE9 puede tardar unos milisegundos en volver a responder después de
    // que otro programa (o una prueba anterior) haya escrito en el bus.
    for _ in 0..8 {
        match transport.read_byte_data(ADDRESS, REG_MODE) {
            Ok(mode) => {
                let brightness = transport.read_byte_data(ADDRESS, REG_BRIGHTNESS).ok();
                tracing::debug!(
                    mode = format_args!("0x{mode:02X}"),
                    brightness = ?brightness.map(|value| format!("0x{value:02X}")),
                    "probando ITE9 en 0x68"
                );
                let plausible = KNOWN_MODES.contains(&mode) || (0x01..=0x3F).contains(&mode);
                if plausible && brightness.is_some_and(|value| value <= BRIGHTNESS_MAX) {
                    return true;
                }
            }
            Err(error) => {
                tracing::debug!(%error, "lectura ITE9 falló");
            }
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    false
}

/// Detecta el ITE9 de cada GPU NVIDIA y devuelve una zona por tarjeta.
pub fn discover(_warnings: &mut Vec<String>) -> Vec<(DeviceMeta, Ite9Gpu)> {
    let api = match NvApi::load() {
        Ok(api) => api,
        Err(error) => {
            tracing::debug!("{error}");
            return Vec::new();
        }
    };

    let gpus = api.physical_gpus();
    tracing::debug!(count = gpus.len(), "GPU NVIDIA encontradas para ITE9");
    let mut devices = Vec::new();
    for gpu in gpus {
        // Solo MSI usa el ITE9 en 0x68. Las ASUS ROG/TUF usan ENE en 0x67
        // (ver `ene::discover_gpu`), que es el controlador que realmente
        // cambia la iluminación de la tarjeta.
        let subvendor = gpu.subsystem_id & 0xFFFF;
        if subvendor != 0x1462 {
            continue;
        }

        let transport = NvApiI2c::new(api.clone(), gpu.clone());
        let shared: Arc<Mutex<Box<dyn SmbusTransport>>> = Arc::new(Mutex::new(Box::new(transport)));

        let detected = {
            let mut bus = shared.lock();
            probe(bus.as_mut())
        };
        if !detected {
            continue;
        }

        let name = format!("MSI {}", gpu.name);
        let id = format!(
            "ite9-gpu-{:04x}-{:04x}",
            gpu.device_id & 0xFFFF,
            gpu.subsystem_id & 0xFFFF
        );
        let meta = DeviceMeta::new(
            &id,
            &name,
            "MSI",
            DeviceType::Gpu,
            Backend::Ite9Gpu,
            format!("nvapi:{}", gpu.index),
            vec![ZoneInfo::single("GPU", ColorRgb::new(255, 110, 30), 0)],
            sequential_leds(1, 0),
        );

        tracing::info!(
            %id,
            gpu = %gpu.name,
            address = format_args!("0x{ADDRESS:02X}"),
            "GPU ITE9 detectada"
        );

        devices.push((
            meta,
            Ite9Gpu {
                transport: shared,
                last: None,
                bus_key: BusKey::NvApi(gpu.index),
            },
        ));
    }

    if devices.is_empty() {
        tracing::debug!("No se encontró ITE9 en ninguna GPU NVIDIA");
    }

    devices
}
