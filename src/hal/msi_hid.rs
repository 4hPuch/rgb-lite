//! Placas MSI Mystic Light por USB HID.
//!
//! Implementa el paquete de 185 bytes que usan las placas MSI recientes
//! (incluida la MAG B650 Tomahawk WiFi, PID 0x7D75). Solo se usan modos
//! estáticos por zona: los efectos animados los calcula el motor de rgb-lite.

use hidapi::{HidApi, HidDevice};

use crate::hal::{
    sequential_leds, Backend, ColorRgb, DeviceMeta, DeviceType, HalError, RgbDevice, ZoneInfo,
};

const REPORT_ID: u8 = 0x52;
const PACKET_LEN: usize = 185;
const SAVE_OFFSET: usize = 184;
const ONBOARD_OFFSET: usize = 74;

const ZONE_STATIC: u8 = 1;
const COLOR_FLAG_CUSTOM: u8 = 0x80;
const COLOR_FLAG_SYNC_ONBOARD: u8 = 0x01;
const BRIGHTNESS_100: u8 = 10 << 2;

#[derive(Clone, Copy)]
enum MsiZone {
    JRgb1,
    JRgb2,
    JRainbow1,
    JRainbow2,
}

impl MsiZone {
    fn offset(self, mixed: bool) -> usize {
        match self {
            Self::JRgb1 => 1,
            // En placas >= 0x7D03 el campo de JRGB2 se reutiliza como
            // on_board_led_6; es lo que hace el firmware.
            Self::JRgb2 if mixed => 134,
            Self::JRgb2 => 174,
            Self::JRainbow1 => 31,
            Self::JRainbow2 => 42,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::JRgb1 => "JRGB 1",
            Self::JRgb2 => "JRGB 2",
            Self::JRainbow1 => "JARGB 1",
            Self::JRainbow2 => "JARGB 2",
        }
    }
}

pub struct MsiMysticDevice {
    device: HidDevice,
    packet: [u8; PACKET_LEN],
    zones: Vec<MsiZone>,
    mixed: bool,
    path: String,
}

impl MsiMysticDevice {
    pub fn path(&self) -> &str {
        &self.path
    }
}

impl RgbDevice for MsiMysticDevice {
    fn set_zone(&mut self, zone: usize, color: ColorRgb) -> Result<(), HalError> {
        self.write_zone_packet(zone, color)?;
        self.commit()
    }

    fn set_leds(&mut self, leds: &[(usize, ColorRgb)]) -> Result<(), HalError> {
        for (led, color) in leds {
            self.write_zone_packet(*led, *color)?;
        }
        self.commit()
    }

    fn set_all(&mut self, colors: &[ColorRgb]) -> Result<(), HalError> {
        for (zone, color) in colors.iter().take(self.zones.len()).enumerate() {
            self.write_zone_packet(zone, *color)?;
        }
        self.commit()
    }
}

impl MsiMysticDevice {
    fn write_zone_packet(&mut self, zone: usize, color: ColorRgb) -> Result<(), HalError> {
        let msi_zone = *self.zones.get(zone).ok_or(HalError::InvalidZone(zone))?;
        write_zone(&mut self.packet, msi_zone.offset(self.mixed), color);

        if matches!(msi_zone, MsiZone::JRgb1 | MsiZone::JRgb2) {
            write_zone(&mut self.packet, ONBOARD_OFFSET, color);
            self.packet[ONBOARD_OFFSET + 8] |= COLOR_FLAG_SYNC_ONBOARD;
        }
        Ok(())
    }

    fn commit(&mut self) -> Result<(), HalError> {
        self.packet[SAVE_OFFSET] = 0;
        self.device
            .send_feature_report(&self.packet)
            .map_err(|error| HalError::Transport(format!("MSI Mystic Light: {error}")))
    }
}

fn write_zone(packet: &mut [u8; PACKET_LEN], offset: usize, color: ColorRgb) {
    if offset + 10 > packet.len() {
        return;
    }
    packet[offset] = ZONE_STATIC;
    packet[offset + 1] = color.r;
    packet[offset + 2] = color.g;
    packet[offset + 3] = color.b;
    packet[offset + 4] = BRIGHTNESS_100;
    packet[offset + 5] = color.r;
    packet[offset + 6] = color.g;
    packet[offset + 7] = color.b;
    packet[offset + 8] = COLOR_FLAG_CUSTOM;
    packet[offset + 9] = 0;
}

fn zones_for(pid: u16) -> Vec<MsiZone> {
    match pid {
        // Familias B650/X670/Z790 con JRGB1, JRGB2, JARGB1 y JARGB2.
        0x7D75 | 0x7D76 | 0x7D77 | 0x7D78 | 0x7E12 | 0x7E24 | 0x7E26 | 0x7E27 | 0x7E30 | 0x0076 => {
            vec![
                MsiZone::JRgb1,
                MsiZone::JRgb2,
                MsiZone::JRainbow1,
                MsiZone::JRainbow2,
            ]
        }
        // Placas con JRGB1, JARGB1, JARGB2 y a veces JRGB2.
        0x7C75 | 0x7C80 | 0x7C84 | 0x7C91 | 0x7C94 | 0x7D15 | 0x7D32 | 0x7D41 | 0x7D42 | 0x7D54
        | 0x7D91 | 0x7D96 | 0x7D97 => vec![MsiZone::JRgb1, MsiZone::JRainbow1, MsiZone::JRainbow2],
        _ => vec![MsiZone::JRgb1, MsiZone::JRainbow1, MsiZone::JRainbow2],
    }
}

fn board_name(pid: u16) -> String {
    match pid {
        0x7D75 => "MSI MAG B650 Tomahawk WiFi".to_owned(),
        0x7D76 => "MSI MAG B650M Mortar WiFi".to_owned(),
        0x7D77 => "MSI PRO B650M-A WiFi".to_owned(),
        0x7D78 => "MSI PRO B650-P WiFi".to_owned(),
        0x7E12 => "MSI MAG X670E Tomahawk WiFi".to_owned(),
        0x0076 => "MSI MAG X670E Tomahawk WiFi".to_owned(),
        0x7E24 => "MSI B650M Gaming Plus WiFi".to_owned(),
        0x7E26 => "MSI B650 Gaming Plus WiFi".to_owned(),
        _ => format!("MSI Mystic Light {:04X}", pid),
    }
}

/// Detecta placas MSI compatibles con el paquete de 185 bytes.
pub fn discover(warnings: &mut Vec<String>) -> Vec<(DeviceMeta, MsiMysticDevice)> {
    let api = match HidApi::new() {
        Ok(api) => api,
        Err(error) => {
            warnings.push(format!("MSI Mystic Light: HIDAPI no disponible: {error}"));
            return Vec::new();
        }
    };

    let candidates: Vec<_> = api
        .device_list()
        .filter(|info| {
            info.vendor_id() == 0x1462 && info.usage_page() == 0x0001 && info.usage() == 0x0000
        })
        .map(|info| {
            (
                info.path().to_string_lossy().into_owned(),
                info.product_id(),
                info.interface_number(),
            )
        })
        .collect();

    let mut devices = Vec::new();
    for (path, pid, _interface) in candidates {
        let info = match api
            .device_list()
            .find(|info| info.path().to_string_lossy() == path)
        {
            Some(info) => info,
            None => continue,
        };

        let device = match info.open_device(&api) {
            Ok(device) => device,
            Err(_) => continue,
        };

        let mut probe = [0u8; 200];
        probe[0] = REPORT_ID;
        let length = match device.get_feature_report(&mut probe) {
            Ok(length) => length,
            Err(_) => continue,
        };
        if length != PACKET_LEN && length != PACKET_LEN + 1 {
            continue;
        }

        let mut packet = [0u8; PACKET_LEN];
        packet.copy_from_slice(&probe[..PACKET_LEN]);
        let zones = zones_for(pid);
        let name = board_name(pid);
        let id = format!("msi-mystic-{pid:04x}");
        let zone_infos = zones
            .iter()
            .enumerate()
            .map(|(index, zone)| ZoneInfo::single(zone.name(), default_palette(index), index))
            .collect::<Vec<_>>();
        let meta = DeviceMeta::new(
            &id,
            &name,
            "MSI",
            DeviceType::Motherboard,
            Backend::MsiMystic,
            format!("hid:1462:{pid:04X}:{path}"),
            zone_infos.clone(),
            sequential_leds(zone_infos.len(), 0),
        );

        tracing::info!(%id, %name, path = %path, "placa MSI Mystic Light detectada");
        devices.push((
            meta,
            MsiMysticDevice {
                device,
                packet,
                zones,
                mixed: pid >= 0x7D03,
                path,
            },
        ));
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
