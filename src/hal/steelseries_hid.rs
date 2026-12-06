//! Teclados SteelSeries Apex mediante USB HID.
//!
//! Soporta el protocolo directo de los Apex Pro TKL Gen 3 (PID 0x1642). Se
//! envía un único informe con todos los LEDs del teclado; el motor de rgb-lite
//! calcula el color final.

use hidapi::{HidApi, HidDevice};

use crate::hal::{
    Backend, ColorRgb, DeviceMeta, DeviceType, HalError, LedInfo, RgbDevice, ZoneInfo,
};

const STEELSERIES_VID: u16 = 0x1038;
const APEX_PRO_TKL_GEN3_PID: u16 = 0x1642;

const PACKET_LENGTH: usize = 643;
const INIT_PACKET_ID: u8 = 0x4B;
const DIRECT_PACKET_ID: u8 = 0x40;

/// Códigos de tecla del protocolo directo de SteelSeries Apex.
const KEYS: [u8; 112] = [
    0x04, 0x05, 0x06, 0x07, 0x08, 0x09, 0x0A, 0x0B, 0x0C, 0x0D, 0x0E, 0x0F, 0x10, 0x11, 0x12, 0x13,
    0x14, 0x15, 0x16, 0x17, 0x18, 0x19, 0x1A, 0x1B, 0x1C, 0x1D, 0x1E, 0x1F, 0x20, 0x21, 0x22, 0x23,
    0x24, 0x25, 0x26, 0x27, 0x28, 0x29, 0x2A, 0x2B, 0x2C, 0x2D, 0x2E, 0x2F, 0x30, 0x32, 0x33, 0x34,
    0x35, 0x36, 0x37, 0x38, 0x39, 0x3A, 0x3B, 0x3C, 0x3D, 0x3E, 0x3F, 0x40, 0x41, 0x42, 0x43, 0x44,
    0x45, 0x46, 0x47, 0x48, 0x49, 0x4A, 0x4B, 0x4C, 0x4D, 0x4E, 0x4F, 0x50, 0x51, 0x52, 0x64, 0xE0,
    0xE1, 0xE2, 0xE3, 0xE4, 0xE5, 0xE6, 0xE7, 0xF0, 0x31, 0x87, 0x88, 0x89, 0x8A, 0x8B, 0x53, 0x54,
    0x55, 0x56, 0x57, 0x58, 0x59, 0x5A, 0x5B, 0x5C, 0x5D, 0x5E, 0x5F, 0x60, 0x61, 0x62, 0x63, 0xFB,
];

pub struct SteelSeriesDevice {
    device: HidDevice,
    path: String,
    colors: Vec<ColorRgb>,
}

impl SteelSeriesDevice {
    pub fn path(&self) -> &str {
        &self.path
    }

    fn send_frame(&mut self) -> Result<(), HalError> {
        let mut packet = [0u8; PACKET_LENGTH];
        packet[0] = 0x00;
        packet[1] = DIRECT_PACKET_ID;
        packet[2] = KEYS.len() as u8;

        for (index, key) in KEYS.iter().enumerate() {
            let color = self.colors.get(index).copied().unwrap_or(ColorRgb::BLACK);
            let offset = 3 + index * 4;
            packet[offset] = *key;
            packet[offset + 1] = color.r;
            packet[offset + 2] = color.g;
            packet[offset + 3] = color.b;
        }

        self.device
            .send_feature_report(&packet)
            .map_err(|error| HalError::Transport(format!("SteelSeries: {error}")))
    }
}

impl RgbDevice for SteelSeriesDevice {
    fn set_zone(&mut self, zone: usize, color: ColorRgb) -> Result<(), HalError> {
        if zone != 0 {
            return Err(HalError::InvalidZone(zone));
        }
        self.colors.fill(color);
        self.send_frame()
    }

    fn set_leds(&mut self, leds: &[(usize, ColorRgb)]) -> Result<(), HalError> {
        for (led, color) in leds {
            let slot = self
                .colors
                .get_mut(*led)
                .ok_or(HalError::InvalidZone(*led))?;
            *slot = *color;
        }
        self.send_frame()
    }

    fn set_all(&mut self, colors: &[ColorRgb]) -> Result<(), HalError> {
        for (slot, color) in self.colors.iter_mut().zip(colors.iter()) {
            *slot = *color;
        }
        self.send_frame()
    }
}

/// Detecta el Apex Pro TKL Gen 3 y lo deja en modo directo.
pub fn discover(warnings: &mut Vec<String>) -> Vec<(DeviceMeta, SteelSeriesDevice)> {
    let api = match HidApi::new() {
        Ok(api) => api,
        Err(error) => {
            warnings.push(format!("SteelSeries HID: HIDAPI no disponible: {error}"));
            return Vec::new();
        }
    };

    let candidates: Vec<_> = api
        .device_list()
        .filter(|info| {
            info.vendor_id() == STEELSERIES_VID
                && info.product_id() == APEX_PRO_TKL_GEN3_PID
                && info.interface_number() == 1
        })
        .map(|info| info.path().to_string_lossy().into_owned())
        .collect();

    let mut devices = Vec::new();
    for path in candidates {
        let info = match api
            .device_list()
            .find(|info| info.path().to_string_lossy() == path)
        {
            Some(info) => info,
            None => continue,
        };

        let device = match info.open_device(&api) {
            Ok(device) => device,
            Err(error) => {
                warnings.push(format!("SteelSeries Apex Pro TKL Gen 3: {error}"));
                continue;
            }
        };

        let mut init = [0u8; 65];
        init[0] = 0x00;
        init[1] = INIT_PACKET_ID;
        if let Err(error) = device.send_feature_report(&init) {
            warnings.push(format!(
                "SteelSeries Apex Pro TKL Gen 3: no se pudo activar el modo directo: {error}"
            ));
            continue;
        }

        let id = "steelseries-apex-pro-tkl-gen3".to_owned();
        let leds = KEYS
            .iter()
            .enumerate()
            .map(|(index, key)| LedInfo {
                name: format!("Tecla 0x{key:02X}"),
                value: index as u32,
            })
            .collect::<Vec<_>>();
        let meta = DeviceMeta::new(
            &id,
            "SteelSeries Apex Pro TKL Gen 3",
            "SteelSeries",
            DeviceType::Keyboard,
            Backend::SteelSeries,
            format!("hid:1038:1642:{path}"),
            vec![ZoneInfo::range(
                "Teclado",
                ColorRgb::new(0, 150, 255),
                0,
                KEYS.len(),
            )],
            leds,
        );

        tracing::info!(%id, path = %path, "teclado SteelSeries detectado");
        devices.push((
            meta,
            SteelSeriesDevice {
                device,
                path,
                colors: vec![ColorRgb::BLACK; KEYS.len()],
            },
        ));
    }

    devices
}
