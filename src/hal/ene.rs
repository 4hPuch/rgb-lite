//! Controlador nativo para los chips ENE SMBus usados por RAM DDR5 y GPU
//! ASUS ROG/TUF.
//!
//! Protocolo (independiente de OpenRGB):
//! - Para acceder a un registro de 16 bits se escribe la palabra con bytes
//!   intercambiados en el registro 0x00 y después se lee/escribe el valor en
//!   0x81/0x01.
//! - Los colores directos viven en 0x8000 (1.ª generación) o 0x8100 (2.ª) en
//!   orden R, B, G.
//! - El modo directo se activa escribiendo 1 en 0x8020 y aplicando en 0x80A0.

#![cfg(windows)]

use std::sync::Arc;

use parking_lot::Mutex;

use crate::hal::bus_manager::BusKey;
use crate::hal::nvapi::{NvApi, NvApiI2c};
use crate::hal::pawnio::PawnIoSmbus;
use crate::hal::smbus::SmbusTransport;
use crate::hal::{
    sequential_leds, Backend, ColorRgb, DeviceMeta, DeviceType, HalError, ModeInfo, RgbDevice,
    ZoneInfo,
};

pub type SharedSmbus = Arc<Mutex<Box<dyn SmbusTransport>>>;

const ENE_REG_DEVICE_NAME: u16 = 0x1000;
const ENE_REG_CONFIG_TABLE: u16 = 0x1C00;
const ENE_REG_COLORS_DIRECT: u16 = 0x8000;
const ENE_REG_DIRECT: u16 = 0x8020;
const ENE_REG_MODE: u16 = 0x8021;
const ENE_REG_SPEED: u16 = 0x8022;
const ENE_REG_DIRECTION: u16 = 0x8023;
const ENE_REG_APPLY: u16 = 0x80A0;
const ENE_REG_SLOT_INDEX: u16 = 0x80F8;
const ENE_REG_I2C_ADDRESS: u16 = 0x80F9;
const ENE_REG_COLORS_DIRECT_V2: u16 = 0x8100;

/// Modos de firmware ENE (valor del registro 0x8021).
const ENE_HW_MODES: [(&str, u8); 6] = [
    ("Apagado", 0),
    ("Estático", 1),
    ("Respiración", 2),
    ("Parpadeo", 3),
    ("Ciclo de color", 4),
    ("Arcoíris", 5),
];

fn hardware_modes() -> Vec<ModeInfo> {
    ENE_HW_MODES
        .iter()
        .map(|(name, value)| ModeInfo {
            name: (*name).to_owned(),
            value: *value as u32,
            speed: 2,
            speed_min: 0,
            speed_max: 4,
            brightness: 100,
            brightness_min: 0,
            brightness_max: 100,
            direction: 0,
            colors: Vec::new(),
            per_led: false,
        })
        .collect()
}

const ENE_CFG_CHANNEL_V1: usize = 0x13;
const ENE_CFG_CHANNEL_V2: usize = 0x1B;

const ENE_MAX_LEDS: usize = 90;

const RAM_ADDRESSES: [u8; 16] = [
    0x70, 0x71, 0x72, 0x73, 0x74, 0x75, 0x76, 0x77, 0x4F, 0x66, 0x67, 0x39, 0x3A, 0x3B, 0x3C, 0x3D,
];

const AURA_MOBO_ADDRESSES: [u8; 3] = [0x40, 0x4E, 0x4F];

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum EneKind {
    Ram,
    Gpu,
    Mobo,
}

struct EneProfile {
    version: String,
    direct_reg: u16,
    led_count: usize,
    zone_counts: [u8; 8],
    channels: [u8; 8],
}

impl EneProfile {
    fn is_ram_version(version: &str) -> bool {
        version.starts_with("DIMM_LED") || version.starts_with("AUDA0")
    }

    fn is_mobo_version(version: &str) -> bool {
        version.starts_with("AUMA0") || version == "LED-0116"
    }

    fn from_registers(version: String, config: &[u8; 64]) -> Result<Self, HalError> {
        let mut led_count = config[2] as usize;

        let (direct_reg, channel_cfg) = match version.as_str() {
            "LED-0116" | "DIMM_LED-0102" | "DIMM_LED-0103" | "AUMA0-E8K4-0101" => {
                (ENE_REG_COLORS_DIRECT, ENE_CFG_CHANNEL_V1)
            }
            "AUDA0-E6K5-0101" => (ENE_REG_COLORS_DIRECT_V2, ENE_CFG_CHANNEL_V1),
            "AUMA0-E6K5-0104" | "AUMA0-E6K5-0105" | "AUMA0-E6K5-0106" => {
                (ENE_REG_COLORS_DIRECT_V2, ENE_CFG_CHANNEL_V2)
            }
            "AUMA0-E6K5-0107" | "AUMA0-E6K5-1110" | "AUMA0-E6K5-1111" | "AUMA0-E6K5-1107"
            | "AUMA0-E6K5-0008" | "AUMA0-E6K5-1113" | "AUMA0-E6K5-1114" => {
                led_count = config[3] as usize;
                (ENE_REG_COLORS_DIRECT_V2, ENE_CFG_CHANNEL_V2)
            }
            _ => {
                return Err(HalError::Unsupported(format!(
                    "modelo ENE desconocido: {version}"
                )))
            }
        };

        if led_count == 0 || led_count > ENE_MAX_LEDS {
            return Err(HalError::Protocol(format!(
                "número de LEDs ENE fuera de rango: {led_count}"
            )));
        }

        let mut zone_counts = [0u8; 8];
        let mut channels = [0u8; 8];
        for (index, slot) in zone_counts.iter_mut().enumerate() {
            *slot = config[3 + index];
            channels[index] = config[channel_cfg + index];
        }

        Ok(Self {
            version,
            direct_reg,
            led_count,
            zone_counts,
            channels,
        })
    }

    fn zone_name(&self, index: usize, kind: EneKind) -> String {
        let channel = self.channels[index];
        match kind {
            EneKind::Ram => match channel {
                0x8A | 0x05 | 0x0E => "Difusor".to_owned(),
                _ => format!("Zona {}", index + 1),
            },
            EneKind::Gpu => match channel {
                0x8A | 0x05 | 0x0E => "GPU".to_owned(),
                0x88 => "Backplate".to_owned(),
                0x86 | 0x91 => "ARGB".to_owned(),
                0x87 => "ARGB 2".to_owned(),
                _ if index == 0 => "GPU".to_owned(),
                _ => format!("Zona {}", index + 1),
            },
            EneKind::Mobo => match channel {
                0x84 => "Audio".to_owned(),
                0x85 => "Back I/O".to_owned(),
                0x88 => "Backplate".to_owned(),
                0x82 | 0x83 => "Centro".to_owned(),
                0x8A | 0x05 | 0x0E => "DRAM".to_owned(),
                0x8B => "PCIe".to_owned(),
                0x86 | 0x91 => "Cabecera RGB".to_owned(),
                0x87 => "Cabecera RGB 2".to_owned(),
                _ => format!("Zona {}", index + 1),
            },
        }
    }

    fn zone_ranges_for(&self, kind: EneKind) -> Vec<(usize, usize, String)> {
        let mut ranges = Vec::new();
        let mut start = 0usize;
        for index in 0..8 {
            let count = self.zone_counts[index] as usize;
            if count == 0 {
                continue;
            }
            let count = count.min(self.led_count.saturating_sub(start));
            if count == 0 {
                break;
            }
            ranges.push((start, count, self.zone_name(index, kind)));
            start += count;
        }

        if ranges.is_empty() {
            ranges.push((0, self.led_count, "Iluminación".to_owned()));
        }

        ranges
    }
}

fn ene_read(
    transport: &mut dyn SmbusTransport,
    address: u8,
    register: u16,
) -> Result<u8, HalError> {
    let swapped = (register << 8) | (register >> 8);
    transport.write_word_data(address, 0x00, swapped)?;
    transport.read_byte_data(address, 0x81)
}

fn ene_write(
    transport: &mut dyn SmbusTransport,
    address: u8,
    register: u16,
    value: u8,
) -> Result<(), HalError> {
    let swapped = (register << 8) | (register >> 8);
    transport.write_word_data(address, 0x00, swapped)?;
    transport.write_byte_data(address, 0x01, value)
}

fn ene_write_block(
    transport: &mut dyn SmbusTransport,
    address: u8,
    register: u16,
    data: &[u8],
) -> Result<(), HalError> {
    let swapped = (register << 8) | (register >> 8);
    transport.write_word_data(address, 0x00, swapped)?;
    if transport.write_block_data(address, 0x03, data).is_err() {
        // Algunos chipsets rechazan el block write; OpenRGB usa el mismo
        // reintento byte a byte. El registro 0x01 ya apunta al destino.
        for byte in data {
            transport.write_byte_data(address, 0x01, *byte)?;
        }
    }
    Ok(())
}

fn test_controller(
    transport: &mut dyn SmbusTransport,
    address: u8,
) -> Result<EneProfile, HalError> {
    // Un dispositivo ENE puede no contestar al primer byte; probamos también
    // el registro 0x00, como hacen los detectores conocidos.
    if transport.read_byte(address).is_err() && transport.read_byte_data(address, 0x00).is_err() {
        return Err(HalError::Unavailable(format!(
            "no hay dispositivo en 0x{address:02X}"
        )));
    }

    for offset in 0..16u8 {
        let expected = offset;
        let value = transport.read_byte_data(address, 0xA0 + offset)?;
        if value != expected {
            return Err(HalError::Protocol(format!(
                "0x{address:02X} no parece ENE (registro 0x{:02X}: {value:02X})",
                0xA0 + offset
            )));
        }
    }

    let mut version_bytes = [0u8; 16];
    for (index, byte) in version_bytes.iter_mut().enumerate() {
        *byte = ene_read(transport, address, ENE_REG_DEVICE_NAME + index as u16)?;
    }
    let version = String::from_utf8_lossy(&version_bytes)
        .trim_end_matches('\0')
        .trim()
        .to_owned();

    if version.starts_with("Micron") {
        return Err(HalError::Unsupported("módulo Micron ignorado".to_owned()));
    }

    let mut config = [0u8; 64];
    for (index, byte) in config.iter_mut().enumerate() {
        *byte = ene_read(transport, address, ENE_REG_CONFIG_TABLE + index as u16)?;
    }

    EneProfile::from_registers(version, &config)
}

/// Dispositivo ENE listo para escribir colores.
pub struct EneDevice {
    transport: SharedSmbus,
    address: u8,
    direct_reg: u16,
    led_count: usize,
    ranges: Vec<(usize, usize)>,
    colors: Vec<ColorRgb>,
    bus_key: BusKey,
    label: String,
}

impl EneDevice {
    fn open(
        transport: SharedSmbus,
        address: u8,
        profile: &EneProfile,
        kind: EneKind,
        bus_key: BusKey,
        name: String,
    ) -> Result<Self, HalError> {
        let zones = profile.zone_ranges_for(kind);
        let ranges = zones
            .iter()
            .map(|(start, count, _)| (*start, *count))
            .collect();

        let mut device = Self {
            transport,
            address,
            direct_reg: profile.direct_reg,
            led_count: profile.led_count,
            ranges,
            colors: vec![ColorRgb::BLACK; profile.led_count],
            bus_key,
            label: name,
        };

        device.set_direct(true)?;
        Ok(device)
    }

    fn set_direct(&mut self, enabled: bool) -> Result<(), HalError> {
        let mut transport = self.transport.lock();
        ene_write(
            transport.as_mut(),
            self.address,
            ENE_REG_DIRECT,
            u8::from(enabled),
        )?;
        ene_write(transport.as_mut(), self.address, ENE_REG_APPLY, 0x01)?;
        Ok(())
    }

    fn write_led(
        &self,
        transport: &mut dyn SmbusTransport,
        led: usize,
        color: ColorRgb,
    ) -> Result<(), HalError> {
        let register = self.direct_reg + (led as u16 * 3);
        ene_write_block(
            transport,
            self.address,
            register,
            &[color.r, color.b, color.g],
        )
    }

    fn read_led_value(
        &self,
        transport: &mut dyn SmbusTransport,
        led: usize,
    ) -> Result<ColorRgb, HalError> {
        // Orden físico del chip: R en +0, B en +1, G en +2.
        let register = self.direct_reg + (led as u16 * 3);
        let r = ene_read(transport, self.address, register)?;
        let b = ene_read(transport, self.address, register + 1)?;
        let g = ene_read(transport, self.address, register + 2)?;
        Ok(ColorRgb { r, g, b })
    }

    pub fn bus_key(&self) -> BusKey {
        self.bus_key.clone()
    }

    pub fn debug_info(&self) -> String {
        format!(
            "{} (0x{:02X}, {} LEDs, {})",
            self.label, self.address, self.led_count, self.bus_key
        )
    }
}

impl RgbDevice for EneDevice {
    fn set_zone(&mut self, zone: usize, color: ColorRgb) -> Result<(), HalError> {
        let (start, count) = *self.ranges.get(zone).ok_or(HalError::InvalidZone(zone))?;
        let end = (start + count).min(self.colors.len());
        if start >= end {
            return Err(HalError::InvalidZone(zone));
        }

        let leds = (start..end).map(|led| (led, color)).collect::<Vec<_>>();
        self.set_leds(&leds)
    }

    fn set_leds(&mut self, leds: &[(usize, ColorRgb)]) -> Result<(), HalError> {
        let changed = leds
            .iter()
            .filter(|(led, color)| *led < self.colors.len() && self.colors[*led] != *color)
            .copied()
            .collect::<Vec<_>>();
        if changed.is_empty() {
            return Ok(());
        }

        let mut transport = self.transport.lock();
        for (led, color) in &changed {
            self.write_led(transport.as_mut(), *led, *color)?;
            self.colors[*led] = *color;
        }
        ene_write(transport.as_mut(), self.address, ENE_REG_APPLY, 0x01)?;
        Ok(())
    }

    fn set_all(&mut self, colors: &[ColorRgb]) -> Result<(), HalError> {
        let leds = colors
            .iter()
            .enumerate()
            .take(self.colors.len())
            .map(|(led, color)| (led, *color))
            .collect::<Vec<_>>();
        self.set_leds(&leds)
    }

    fn set_mode(&mut self, mode: usize) -> Result<(), HalError> {
        let Some((_name, value)) = ENE_HW_MODES.get(mode) else {
            return Err(HalError::Unsupported(format!(
                "modo ENE {mode} fuera de rango"
            )));
        };

        let mut transport = self.transport.lock();
        ene_write(transport.as_mut(), self.address, ENE_REG_MODE, *value)?;
        ene_write(transport.as_mut(), self.address, ENE_REG_SPEED, 0x02)?;
        ene_write(transport.as_mut(), self.address, ENE_REG_DIRECTION, 0x00)?;
        ene_write(transport.as_mut(), self.address, ENE_REG_APPLY, 0x01)?;
        // Desactiva el modo directo para que mande el firmware.
        ene_write(transport.as_mut(), self.address, ENE_REG_DIRECT, 0x00)?;
        ene_write(transport.as_mut(), self.address, ENE_REG_APPLY, 0x01)?;
        self.colors.fill(ColorRgb::BLACK);
        Ok(())
    }

    fn set_software_mode(&mut self) -> Result<(), HalError> {
        self.set_direct(true)?;
        // Fuerza a reescribir todos los LEDs en el siguiente frame.
        self.colors.fill(ColorRgb::BLACK);
        Ok(())
    }

    fn save_mode(&mut self) -> Result<(), HalError> {
        let mut transport = self.transport.lock();
        ene_write(transport.as_mut(), self.address, ENE_REG_APPLY, 0xAA)
    }

    fn read_zone(&mut self, zone: usize) -> Result<ColorRgb, HalError> {
        let (start, _count) = *self.ranges.get(zone).ok_or(HalError::InvalidZone(zone))?;
        if start >= self.led_count {
            return Err(HalError::InvalidZone(zone));
        }

        let mut transport = self.transport.lock();
        self.read_led_value(transport.as_mut(), start)
    }

    fn read_led(&mut self, led: usize) -> Result<ColorRgb, HalError> {
        if led >= self.led_count {
            return Err(HalError::InvalidZone(led));
        }
        let mut transport = self.transport.lock();
        self.read_led_value(transport.as_mut(), led)
    }
}

/// Detecta módulos DDR5 con controlador ENE. Devuelve los dispositivos y
/// advertencias accionables.
pub fn discover_ram(warnings: &mut Vec<String>) -> Vec<(DeviceMeta, EneDevice)> {
    let transport = match PawnIoSmbus::open(0) {
        Ok(transport) => transport,
        Err(error) => {
            warnings.push(format!(
                "RAM por SMBus deshabilitada: {error}. Instala PawnIO y ejecuta como \
                 administrador (o usa la tarea elevada)."
            ));
            return Vec::new();
        }
    };

    let shared: SharedSmbus = Arc::new(Mutex::new(Box::new(transport)));
    remap_ddr5(&shared);

    let mut devices = Vec::new();
    for address in RAM_ADDRESSES {
        if let Some((meta, device)) = open_ram_device(&shared, address, devices.len(), warnings) {
            devices.push((meta, device));
        }
    }

    devices
}

fn open_ram_device(
    shared: &SharedSmbus,
    address: u8,
    index: usize,
    warnings: &mut Vec<String>,
) -> Option<(DeviceMeta, EneDevice)> {
    let profile = {
        let mut bus = shared.lock();
        match test_controller(bus.as_mut(), address) {
            Ok(profile) => profile,
            Err(_) => return None,
        }
    };

    if !EneProfile::is_ram_version(&profile.version) {
        // Un controlador Aura/GPU en una dirección de RAM no debe
        // registrarse como módulo DDR5.
        return None;
    }

    let zones = profile.zone_ranges_for(EneKind::Ram);
    let name = format!("DDR5 RGB (ENE) {}", index + 1);
    let id = format!(
        "ene-dram-{}-{:02x}",
        profile.version.replace(' ', "-"),
        address
    );
    let zone_infos = zones
        .iter()
        .enumerate()
        .map(|(zone_index, (start, count, zone_name))| {
            ZoneInfo::range(
                zone_name.clone(),
                default_palette(index + zone_index),
                *start,
                *count,
            )
        })
        .collect::<Vec<_>>();
    let mut meta = DeviceMeta::new(
        &id,
        &name,
        "ENE",
        DeviceType::Dram,
        Backend::EneDram,
        format!("smbus:0@0x{address:02X}"),
        zone_infos,
        sequential_leds(profile.led_count, 0),
    );
    meta.modes = hardware_modes();

    match EneDevice::open(
        shared.clone(),
        address,
        &profile,
        EneKind::Ram,
        BusKey::Smbus(0),
        name,
    ) {
        Ok(device) => {
            tracing::info!(
                %id,
                info = %device.debug_info(),
                version = %profile.version,
                "RAM ENE detectada"
            );
            Some((meta, device))
        }
        Err(error) => {
            warnings.push(format!(
                "RAM ENE en 0x{address:02X}: no se pudo activar el modo directo: {error}"
            ));
            None
        }
    }
}

/// Detecta controladores ENE de placas ASUS Aura. Solo se prueban las
/// direcciones conocidas si SMBIOS identifica la placa como ASUS.
pub fn discover_mobo(warnings: &mut Vec<String>) -> Vec<(DeviceMeta, EneDevice)> {
    if !crate::hal::dmi::is_asus() {
        return Vec::new();
    }

    let transport = match PawnIoSmbus::open(0) {
        Ok(transport) => transport,
        Err(_) => return Vec::new(),
    };
    let shared: SharedSmbus = Arc::new(Mutex::new(Box::new(transport)));
    let mut devices = Vec::new();

    for address in AURA_MOBO_ADDRESSES {
        let profile = {
            let mut bus = shared.lock();
            match test_controller(bus.as_mut(), address) {
                Ok(profile) => profile,
                Err(_) => continue,
            }
        };

        let zones = profile.zone_ranges_for(EneKind::Mobo);
        if !EneProfile::is_mobo_version(&profile.version) {
            continue;
        }
        let name = format!("ASUS Aura (ENE) 0x{address:02X}");
        let id = format!(
            "ene-mobo-{}-{address:02x}",
            profile.version.replace(' ', "-")
        );
        let zone_infos = zones
            .iter()
            .enumerate()
            .map(|(index, (start, count, zone_name))| {
                ZoneInfo::range(zone_name.clone(), default_palette(index), *start, *count)
            })
            .collect::<Vec<_>>();
        let mut meta = DeviceMeta::new(
            &id,
            &name,
            "ASUS",
            DeviceType::Motherboard,
            Backend::EneMobo,
            format!("smbus:0@0x{address:02X}"),
            zone_infos,
            sequential_leds(profile.led_count, 0),
        );
        meta.modes = hardware_modes();

        match EneDevice::open(
            shared.clone(),
            address,
            &profile,
            EneKind::Mobo,
            BusKey::Smbus(0),
            name,
        ) {
            Ok(device) => {
                tracing::info!(
                    %id,
                    address = format_args!("0x{address:02X}"),
                    version = %profile.version,
                    "placa ASUS Aura ENE detectada"
                );
                devices.push((meta, device));
            }
            Err(error) => warnings.push(format!(
                "Placa Aura ENE en 0x{address:02X}: no se pudo activar: {error}"
            )),
        }
    }

    devices
}

fn remap_ddr5(shared: &SharedSmbus) {
    let mut bus = shared.lock();

    if bus.read_byte(0x77).is_err() {
        return;
    }

    for slot in 0..8u8 {
        if bus.read_byte(0x77).is_err() {
            break;
        }

        let mut target = None;
        for address in RAM_ADDRESSES {
            if bus.read_byte(address).is_err() {
                target = Some(address);
                break;
            }
        }

        let Some(address) = target else {
            break;
        };

        tracing::debug!(
            slot,
            address = format_args!("0x{address:02X}"),
            "reasignando dirección SMBus de módulo DDR5"
        );
        let _ = ene_write(bus.as_mut(), 0x77, ENE_REG_SLOT_INDEX, slot);
        let _ = ene_write(bus.as_mut(), 0x77, ENE_REG_I2C_ADDRESS, address << 1);
    }
}

/// Detecta el controlador ENE del puerto I2C de una GPU NVIDIA.
pub fn discover_gpu(warnings: &mut Vec<String>) -> Vec<(DeviceMeta, EneDevice)> {
    let api = match NvApi::load() {
        Ok(api) => api,
        Err(error) => {
            tracing::debug!("{error}");
            return Vec::new();
        }
    };

    let mut devices = Vec::new();
    for gpu in api.physical_gpus() {
        let address = 0x67;
        let transport = NvApiI2c::new(api.clone(), gpu.clone());
        let shared: SharedSmbus = Arc::new(Mutex::new(Box::new(transport)));

        let profile = {
            let mut bus = shared.lock();
            match test_controller(bus.as_mut(), address) {
                Ok(profile) => profile,
                Err(_) => continue,
            }
        };

        let zones = profile.zone_ranges_for(EneKind::Gpu);
        let name = if gpu.subsystem_id & 0xFFFF == 0x1043 {
            format!("ASUS {}", gpu.name)
        } else {
            format!("{} (ENE)", gpu.name)
        };
        let id = format!(
            "ene-gpu-{:04x}-{:04x}",
            gpu.device_id & 0xFFFF,
            gpu.subsystem_id & 0xFFFF
        );
        let zone_infos = zones
            .iter()
            .enumerate()
            .map(|(index, (start, count, zone_name))| {
                ZoneInfo::range(
                    zone_name.clone(),
                    default_palette(devices.len() + index),
                    *start,
                    *count,
                )
            })
            .collect::<Vec<_>>();
        let meta = DeviceMeta::new(
            &id,
            &name,
            if gpu.subsystem_id & 0xFFFF == 0x1043 {
                "ASUS"
            } else {
                "ENE"
            },
            DeviceType::Gpu,
            Backend::EneGpu,
            format!("nvapi:{}", gpu.index),
            zone_infos,
            sequential_leds(profile.led_count, 0),
        );
        let mut meta = meta;
        meta.modes = hardware_modes();

        match EneDevice::open(
            shared,
            address,
            &profile,
            EneKind::Gpu,
            BusKey::NvApi(gpu.index),
            name,
        ) {
            Ok(device) => {
                tracing::info!(
                    %id,
                    gpu = %gpu.name,
                    info = %device.debug_info(),
                    "GPU ENE detectada"
                );
                devices.push((meta, device));
            }
            Err(error) => warnings.push(format!(
                "GPU {}: controlador ENE encontrado pero no se pudo activar: {error}",
                gpu.name
            )),
        }
    }

    devices
}

fn default_palette(index: usize) -> ColorRgb {
    const PALETTE: [ColorRgb; 6] = [
        ColorRgb::new(0, 130, 110),
        ColorRgb::new(110, 70, 255),
        ColorRgb::new(255, 110, 30),
        ColorRgb::new(0, 150, 255),
        ColorRgb::new(255, 60, 120),
        ColorRgb::new(120, 200, 40),
    ];
    PALETTE[index % PALETTE.len()]
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[derive(Clone, Debug, PartialEq, Eq)]
    enum Op {
        Word(u8, u16),
        Byte(u8, u8),
        Block(u8, Vec<u8>),
    }

    #[derive(Default)]
    struct FakeBus {
        ops: Arc<Mutex<Vec<Op>>>,
        read_bytes: Vec<u8>,
        read_index: usize,
    }

    impl SmbusTransport for FakeBus {
        fn read_byte(&mut self, _address: u8) -> Result<u8, HalError> {
            Ok(0)
        }

        fn read_byte_data(&mut self, _address: u8, _command: u8) -> Result<u8, HalError> {
            let value = self.read_bytes.get(self.read_index).copied().unwrap_or(0);
            self.read_index += 1;
            Ok(value)
        }

        fn write_byte(&mut self, _address: u8, value: u8) -> Result<(), HalError> {
            self.ops.lock().push(Op::Byte(0x01, value));
            Ok(())
        }

        fn write_byte_data(
            &mut self,
            _address: u8,
            command: u8,
            value: u8,
        ) -> Result<(), HalError> {
            self.ops.lock().push(Op::Byte(command, value));
            Ok(())
        }

        fn write_word_data(
            &mut self,
            _address: u8,
            _command: u8,
            value: u16,
        ) -> Result<(), HalError> {
            self.ops.lock().push(Op::Word(0x00, value));
            Ok(())
        }

        fn write_block_data(
            &mut self,
            _address: u8,
            _command: u8,
            data: &[u8],
        ) -> Result<(), HalError> {
            self.ops.lock().push(Op::Block(0x03, data.to_vec()));
            Ok(())
        }
    }

    fn sample_profile() -> EneProfile {
        let mut zone_counts = [0u8; 8];
        zone_counts[0] = 3;
        let mut channels = [0u8; 8];
        channels[0] = 0x8A;
        EneProfile {
            version: "AUDA0-E6K5-0101".to_owned(),
            direct_reg: ENE_REG_COLORS_DIRECT_V2,
            led_count: 3,
            zone_counts,
            channels,
        }
    }

    #[test]
    fn escribe_colores_en_orden_r_b_g_y_aplica() {
        let ops = Arc::new(Mutex::new(Vec::new()));
        let bus: SharedSmbus = Arc::new(Mutex::new(Box::new(FakeBus {
            ops: ops.clone(),
            ..FakeBus::default()
        })));

        let mut device = EneDevice::open(
            bus,
            0x71,
            &sample_profile(),
            EneKind::Ram,
            BusKey::Smbus(0),
            "RAM".into(),
        )
        .unwrap();
        ops.lock().clear();

        device.set_zone(0, ColorRgb::new(1, 2, 3)).unwrap();

        let recorded = ops.lock().clone();
        assert_eq!(
            recorded,
            vec![
                Op::Word(0x00, 0x0081),         // registro 0x8100 con bytes intercambiados
                Op::Block(0x03, vec![1, 3, 2]), // R, B, G
                Op::Word(0x00, 0x0381),         // registro 0x8103
                Op::Block(0x03, vec![1, 3, 2]),
                Op::Word(0x00, 0x0681), // registro 0x8106
                Op::Block(0x03, vec![1, 3, 2]),
                Op::Word(0x00, 0xA080), // APPLY
                Op::Byte(0x01, 0x01),
            ]
        );
    }

    #[test]
    fn lee_colores_en_orden_r_b_g() {
        let bus: SharedSmbus = Arc::new(Mutex::new(Box::new(FakeBus {
            // R=5, B=6, G=7 en el primer LED.
            read_bytes: vec![5, 6, 7],
            ..FakeBus::default()
        })));

        let mut device = EneDevice::open(
            bus,
            0x71,
            &sample_profile(),
            EneKind::Ram,
            BusKey::Smbus(0),
            "RAM".into(),
        )
        .unwrap();

        assert_eq!(device.read_zone(0).unwrap(), ColorRgb::new(5, 7, 6));
    }

    #[test]
    fn distingue_versiones_ram_y_placa() {
        assert!(EneProfile::is_ram_version("AUDA0-E6K5-0101"));
        assert!(EneProfile::is_ram_version("DIMM_LED-0102"));
        assert!(!EneProfile::is_ram_version("AUMA0-E6K5-0104"));

        assert!(EneProfile::is_mobo_version("AUMA0-E6K5-0104"));
        assert!(EneProfile::is_mobo_version("LED-0116"));
        assert!(!EneProfile::is_mobo_version("AUDA0-E6K5-0101"));
    }

    #[test]
    fn activa_modo_nativo_y_vuelve_a_directo() {
        let ops = Arc::new(Mutex::new(Vec::new()));
        let bus: SharedSmbus = Arc::new(Mutex::new(Box::new(FakeBus {
            ops: ops.clone(),
            ..FakeBus::default()
        })));

        let mut device = EneDevice::open(
            bus,
            0x71,
            &sample_profile(),
            EneKind::Ram,
            BusKey::Smbus(0),
            "RAM".into(),
        )
        .unwrap();
        ops.lock().clear();

        // Índice 2 = Respiración (valor 2).
        device.set_mode(2).unwrap();
        assert_eq!(
            ops.lock().clone(),
            vec![
                Op::Word(0x00, 0x2180),
                Op::Byte(0x01, 2),
                Op::Word(0x00, 0x2280),
                Op::Byte(0x01, 2),
                Op::Word(0x00, 0x2380),
                Op::Byte(0x01, 0),
                Op::Word(0x00, 0xA080),
                Op::Byte(0x01, 1),
                Op::Word(0x00, 0x2080),
                Op::Byte(0x01, 0),
                Op::Word(0x00, 0xA080),
                Op::Byte(0x01, 1),
            ]
        );

        ops.lock().clear();
        device.set_software_mode().unwrap();
        assert_eq!(
            ops.lock().clone(),
            vec![
                Op::Word(0x00, 0x2080),
                Op::Byte(0x01, 1),
                Op::Word(0x00, 0xA080),
                Op::Byte(0x01, 1),
            ]
        );

        ops.lock().clear();
        device.save_mode().unwrap();
        assert_eq!(
            ops.lock().clone(),
            vec![Op::Word(0x00, 0xA080), Op::Byte(0x01, 0xAA)]
        );
    }
}
