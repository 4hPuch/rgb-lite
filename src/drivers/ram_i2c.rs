//! Plantilla de driver SMBus/I2C para módulos de memoria RGB.
//!
//! El transporte (PawnIO u otro) está en `hal/smbus.rs`. Este driver solo
//! compone los bytes y valida la zona. Los registros son **de plantilla**:
//! cada familia (ENE SMBus, Corsair, Kingston, etc.) usa comandos distintos.
//!
//! Antes de usar direcciones reales:
//! - confirma la dirección con el datasheet o con un dump SMBus;
//! - no escribas en direcciones ocupadas por el SPD (0x50–0x57);
//! - prueba primero con `--mock` y después con una sola zona y brillo bajo.
//!
//! El bus se protege en `DeviceManager`, así que este driver no necesita
//! candados propios.

use crate::hal::smbus::SmbusTransport;
use crate::hal::{ColorRgb, HalError, RgbDevice};

/// TODO: comando de escritura directa por LED del fabricante.
pub const CMD_DIRECT: u8 = 0x01;

pub struct RamI2cDevice {
    transport: Box<dyn SmbusTransport>,
    address: u8,
    zone_count: usize,
}

impl RamI2cDevice {
    pub fn new(transport: Box<dyn SmbusTransport>, address: u8, zone_count: usize) -> Self {
        Self {
            transport,
            address,
            zone_count: zone_count.max(1),
        }
    }
}

impl RgbDevice for RamI2cDevice {
    fn set_zone(&mut self, zone: usize, color: ColorRgb) -> Result<(), HalError> {
        if zone >= self.zone_count {
            return Err(HalError::InvalidZone(zone));
        }

        // Plantilla ENE-like: [zona, r, g, b] tras el comando directo.
        // Ajusta el orden, el brillo y el checksum al protocolo real.
        let payload = [zone as u8, color.r, color.g, color.b];
        self.transport
            .write_block(self.address, CMD_DIRECT, &payload)
    }

    fn set_leds(&mut self, leds: &[(usize, ColorRgb)]) -> Result<(), HalError> {
        for (led, color) in leds {
            self.set_zone(*led, *color)?;
        }
        Ok(())
    }

    fn set_all(&mut self, colors: &[ColorRgb]) -> Result<(), HalError> {
        for (zone, color) in colors.iter().take(self.zone_count).enumerate() {
            self.set_zone(zone, *color)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct RecordingSmbus {
        writes: Vec<(u8, u8, Vec<u8>)>,
    }

    impl SmbusTransport for RecordingSmbus {
        fn read_byte(&mut self, _address: u8) -> Result<u8, HalError> {
            Err(HalError::Unsupported("no usado".to_owned()))
        }

        fn read_byte_data(&mut self, _address: u8, _command: u8) -> Result<u8, HalError> {
            Err(HalError::Unsupported("no usado".to_owned()))
        }

        fn write_byte(&mut self, _address: u8, _value: u8) -> Result<(), HalError> {
            Err(HalError::Unsupported("no usado".to_owned()))
        }

        fn write_byte_data(
            &mut self,
            _address: u8,
            _command: u8,
            _value: u8,
        ) -> Result<(), HalError> {
            Err(HalError::Unsupported("no usado".to_owned()))
        }

        fn write_word_data(
            &mut self,
            _address: u8,
            _command: u8,
            _value: u16,
        ) -> Result<(), HalError> {
            Err(HalError::Unsupported("no usado".to_owned()))
        }

        fn write_block_data(
            &mut self,
            address: u8,
            command: u8,
            data: &[u8],
        ) -> Result<(), HalError> {
            self.writes.push((address, command, data.to_vec()));
            Ok(())
        }
    }

    #[test]
    fn compone_el_paquete_por_zona() {
        let transport = RecordingSmbus::default();
        let mut device = RamI2cDevice::new(Box::new(transport), 0x70, 4);
        device.set_zone(2, ColorRgb::new(10, 20, 30)).unwrap();
        assert!(device.set_zone(9, ColorRgb::WHITE).is_err());
    }
}
