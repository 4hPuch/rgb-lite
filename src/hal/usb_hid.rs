//! Backend USB HID.
//!
//! `HidFanHub` implementa un protocolo de plantilla, no un protocolo de un
//! fabricante concreto. Los bytes exactos cambian entre chips (Nuvoton,
//! ITE, ENE, Holtek...). Ajusta las constantes marcadas con `TODO` cuando
//! conozcas el informe de tu controladora.
//!
//! La escritura siempre pasa por `DeviceManager`, que aplica el limitador
//! del bus; aquí no se hace `sleep` ni reintentos agresivos.

use hidapi::{HidApi, HidDevice};

use crate::hal::{
    sequential_leds, Backend, ColorRgb, DeviceMeta, DeviceType, HalError, RgbDevice, ZoneInfo,
};

/// Informe de 64 bytes + byte de report id. Cambia según el descriptor HID.
const REPORT_LEN: usize = 65;
/// TODO: comando de escritura directa de color de la controladora.
const CMD_SET_ZONE: u8 = 0x01;

pub struct HidFanHub {
    device: HidDevice,
    report_id: u8,
    zone_count: usize,
    path: String,
}

impl HidFanHub {
    pub fn open(vid: u16, pid: u16, report_id: u8, zone_count: usize) -> Result<Self, HalError> {
        let api = HidApi::new().map_err(|error| {
            HalError::Unavailable(format!("no se pudo inicializar HIDAPI: {error}"))
        })?;

        let info = api
            .device_list()
            .find(|candidate| candidate.vendor_id() == vid && candidate.product_id() == pid)
            .ok_or_else(|| {
                HalError::Unavailable(format!(
                    "no se encontró HID {vid:04X}:{pid:04X} (cerrado, en uso o ID incorrecto)"
                ))
            })?;

        let path = info.path().to_string_lossy().into_owned();
        let device = info.open_device(&api).map_err(|error| {
            HalError::Transport(format!("no se pudo abrir {vid:04X}:{pid:04X}: {error}"))
        })?;

        tracing::info!(vid = %format!("{vid:04X}"), pid = %format!("{pid:04X}"), %path, "HID abierto");

        Ok(Self {
            device,
            report_id,
            zone_count: zone_count.max(1),
            path,
        })
    }

    pub fn path(&self) -> &str {
        &self.path
    }

    /// Utilidad de diagnóstico: lista los HID presentes con sus IDs.
    #[allow(dead_code)]
    pub fn enumerate_summary() -> Result<Vec<String>, HalError> {
        let api = HidApi::new().map_err(|error| {
            HalError::Unavailable(format!("no se pudo inicializar HIDAPI: {error}"))
        })?;
        Ok(api
            .device_list()
            .map(|info| {
                let product = info.product_string().unwrap_or("sin nombre");
                format!(
                    "{:04X}:{:04X}  {}  {}",
                    info.vendor_id(),
                    info.product_id(),
                    product,
                    info.path().to_string_lossy()
                )
            })
            .collect())
    }
}

impl HidFanHub {
    fn write_zone(&mut self, zone: usize, color: ColorRgb) -> Result<(), HalError> {
        if zone >= self.zone_count {
            return Err(HalError::InvalidZone(zone));
        }

        // Plantilla de paquete:
        // [report_id, cmd, zone, r, g, b, 0, 0, ...]
        let mut packet = [0u8; REPORT_LEN];
        packet[0] = self.report_id;
        packet[1] = CMD_SET_ZONE;
        packet[2] = zone as u8;
        packet[3] = color.r;
        packet[4] = color.g;
        packet[5] = color.b;

        let written = self.device.write(&packet)?;
        if written == 0 {
            return Err(HalError::Protocol(
                "el dispositivo aceptó 0 bytes de la escritura HID".to_owned(),
            ));
        }
        Ok(())
    }
}

impl RgbDevice for HidFanHub {
    fn set_zone(&mut self, zone: usize, color: ColorRgb) -> Result<(), HalError> {
        self.write_zone(zone, color)
    }

    fn set_leds(&mut self, leds: &[(usize, ColorRgb)]) -> Result<(), HalError> {
        for (led, color) in leds {
            self.write_zone(*led, *color)?;
        }
        Ok(())
    }

    fn set_all(&mut self, colors: &[ColorRgb]) -> Result<(), HalError> {
        for (zone, color) in colors.iter().take(self.zone_count).enumerate() {
            self.write_zone(zone, *color)?;
        }
        Ok(())
    }
}

/// Construye metadatos a partir de un perfil de configuración.
pub fn meta_from_profile(
    id: &str,
    name: &str,
    vid: u16,
    pid: u16,
    zones: impl Iterator<Item = (String, ColorRgb)>,
) -> DeviceMeta {
    let zones = zones
        .enumerate()
        .map(|(index, (zone_name, default_color))| {
            ZoneInfo::single(zone_name, default_color, index)
        })
        .collect::<Vec<_>>();
    DeviceMeta::new(
        id,
        name,
        format!("USB {vid:04X}:{pid:04X}"),
        DeviceType::Unknown,
        Backend::Hid,
        format!("hid:{vid:04X}:{pid:04X}"),
        zones.clone(),
        sequential_leds(zones.len(), 0),
    )
}
