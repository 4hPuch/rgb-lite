//! Dispositivos virtuales para probar UI, persistencia y efectos sin tocar
//! hardware real.
//!
//! Son los siete componentes de la vista del PC: dos módulos de RAM, el bloque
//! del AIO, la GPU y tres ventiladores. Cada uno tiene una zona con varios LEDs
//! para que los efectos espaciales se vean en el lienzo.

use crate::hal::{
    sequential_leds, ColorRgb, DeviceMeta, DeviceType, HalError, RgbDevice, ZoneInfo,
};

pub const RAM_A_ID: &str = "mock-ram-a";
pub const RAM_B_ID: &str = "mock-ram-b";
pub const AIO_ID: &str = "mock-aio";
pub const GPU_ID: &str = "mock-gpu";
pub const FRONT_FAN_1_ID: &str = "mock-fan-front-1";
pub const FRONT_FAN_2_ID: &str = "mock-fan-front-2";
pub const REAR_FAN_ID: &str = "mock-fan-rear";

pub struct MockDevice {
    applied: Vec<ColorRgb>,
}

impl MockDevice {
    pub fn new(led_count: usize) -> Self {
        Self {
            applied: vec![ColorRgb::BLACK; led_count],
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

    fn set_leds(&mut self, leds: &[(usize, ColorRgb)]) -> Result<(), HalError> {
        for (led, color) in leds {
            let slot = self
                .applied
                .get_mut(*led)
                .ok_or(HalError::InvalidZone(*led))?;
            *slot = *color;
        }
        Ok(())
    }

    fn set_all(&mut self, colors: &[ColorRgb]) -> Result<(), HalError> {
        for (slot, color) in self.applied.iter_mut().zip(colors.iter()) {
            *slot = *color;
        }
        Ok(())
    }
}

fn component(
    id: &str,
    name: &str,
    device_type: DeviceType,
    zone_name: &str,
    color: &str,
    led_count: usize,
) -> (DeviceMeta, MockDevice) {
    let color = ColorRgb::from_hex(color).expect("hex válido");
    let meta = DeviceMeta::new(
        id,
        name,
        "rgb-lite",
        device_type,
        crate::hal::Backend::Mock,
        "mock",
        vec![ZoneInfo::range(zone_name, color, 0, led_count)],
        sequential_leds(led_count, 0),
    );
    (meta, MockDevice::new(led_count))
}

/// Dos sticks de RAM, AIO, GPU y tres ventiladores.
pub fn demo_devices() -> Vec<(DeviceMeta, MockDevice)> {
    vec![
        component(
            RAM_A_ID,
            "RAM Stick A",
            DeviceType::Dram,
            "Difusor",
            "#00E5FF",
            12,
        ),
        component(
            RAM_B_ID,
            "RAM Stick B",
            DeviceType::Dram,
            "Difusor",
            "#FF375F",
            12,
        ),
        component(
            AIO_ID,
            "AIO Block",
            DeviceType::Cooler,
            "Anillo",
            "#BF5AF2",
            16,
        ),
        component(GPU_ID, "GPU", DeviceType::Gpu, "Iluminación", "#0A84FF", 16),
        component(
            FRONT_FAN_1_ID,
            "Front Fan 1",
            DeviceType::Light,
            "Anillo",
            "#FF9500",
            8,
        ),
        component(
            FRONT_FAN_2_ID,
            "Front Fan 2",
            DeviceType::Light,
            "Anillo",
            "#30D158",
            8,
        ),
        component(
            REAR_FAN_ID,
            "Rear Fan",
            DeviceType::Light,
            "Anillo",
            "#FF3B30",
            8,
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn el_demo_tiene_los_siete_componentes() {
        let devices = demo_devices();
        assert_eq!(devices.len(), 7);
        for (meta, _) in &devices {
            assert_eq!(meta.zones.len(), 1);
            assert!(meta.zones[0].count > 1);
        }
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
