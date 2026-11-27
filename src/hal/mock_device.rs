//! Dispositivos virtuales para probar UI, persistencia y efectos sin tocar
//! hardware real.

use crate::hal::{ColorRgb, DeviceMeta, HalError, RgbDevice, ZoneMeta};

pub const RAM_0_ID: &str = "mock-ram-0";
pub const RAM_1_ID: &str = "mock-ram-1";
pub const HUB_ID: &str = "mock-hub-0";

pub struct MockDevice {
    applied: Vec<ColorRgb>,
}

impl MockDevice {
    pub fn new(zone_count: usize) -> Self {
        Self {
            applied: vec![ColorRgb::BLACK; zone_count],
        }
    }

    /// Último color escrito, útil en tests.
    #[cfg(test)]
    pub fn last(&self) -> &[ColorRgb] {
        &self.applied
    }
}

impl RgbDevice for MockDevice {
    fn set_zone(&mut self, zone: usize, color: ColorRgb) -> Result<(), HalError> {
        let slot = self
            .applied
            .get_mut(zone)
            .ok_or(HalError::InvalidZone(zone))?;
        *slot = color;
        tracing::trace!(zone, color = %color.to_hex(), "mock: escritura simulada");
        Ok(())
    }
}

/// Dos módulos DDR5 y un hub ARGB de seis canales.
pub fn demo_devices() -> Vec<(DeviceMeta, MockDevice)> {
    let ram_0_color = ColorRgb::from_hex("#00E5FF").expect("hex válido");
    let ram_1_color = ColorRgb::from_hex("#FF375F").expect("hex válido");

    let ram_0 = DeviceMeta {
        id: RAM_0_ID.to_owned(),
        name: "DDR5 simulada 1".to_owned(),
        backend: crate::hal::Backend::Mock,
        bus: "mock".to_owned(),
        zones: vec![ZoneMeta {
            name: "Difusor".to_owned(),
            default_color: ram_0_color,
        }],
    };

    let ram_1 = DeviceMeta {
        id: RAM_1_ID.to_owned(),
        name: "DDR5 simulada 2".to_owned(),
        backend: crate::hal::Backend::Mock,
        bus: "mock".to_owned(),
        zones: vec![ZoneMeta {
            name: "Difusor".to_owned(),
            default_color: ram_1_color,
        }],
    };

    let hub_colors = [
        "#FF3B30", "#FF9500", "#FFD60A", "#30D158", "#0A84FF", "#BF5AF2",
    ];
    let hub = DeviceMeta {
        id: HUB_ID.to_owned(),
        name: "Hub ARGB 6 canales (simulado)".to_owned(),
        backend: crate::hal::Backend::Mock,
        bus: "mock".to_owned(),
        zones: hub_colors
            .iter()
            .enumerate()
            .map(|(index, hex)| ZoneMeta {
                name: format!("Canal {}", index + 1),
                default_color: ColorRgb::from_hex(hex).expect("hex válido"),
            })
            .collect(),
    };

    vec![
        (ram_0, MockDevice::new(1)),
        (ram_1, MockDevice::new(1)),
        (hub, MockDevice::new(6)),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn todos_los_colores_del_demo_son_validos() {
        let devices = demo_devices();
        assert_eq!(devices.len(), 3);
        assert_eq!(devices[2].0.zones.len(), 6);
    }

    #[test]
    fn escribe_y_valida_zonas() {
        let mut device = MockDevice::new(2);
        device.set_zone(0, ColorRgb::new(1, 2, 3)).unwrap();
        assert_eq!(device.last()[0], ColorRgb::new(1, 2, 3));
        assert!(matches!(
            device.set_zone(9, ColorRgb::WHITE),
            Err(HalError::InvalidZone(9))
        ));
    }
}
