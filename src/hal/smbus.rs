//! Transporte SMBus/I2C.
//!
//! Cada familia de hardware implementa este trait. Los drivers solo componen
//! los bytes; el transporte se encarga del bus y de la plataforma. En Windows
//! el transporte real es [`crate::hal::pawnio::PawnIoSmbus`] (AMD PIIX4) o
//! [`crate::hal::nvapi::NvApiI2c`] (puerto I2C de las GPU NVIDIA).

/// Operaciones SMBus que necesita un driver RGB.
pub trait SmbusTransport: Send {
    /// Lee un byte sin dirección de registro (SMBus Read Byte).
    fn read_byte(&mut self, address: u8) -> Result<u8, crate::hal::HalError>;

    /// Lee un byte de un registro (SMBus Read Byte Data).
    fn read_byte_data(&mut self, address: u8, command: u8) -> Result<u8, crate::hal::HalError>;

    /// Escribe un byte sin registro (SMBus Write Byte).
    #[allow(dead_code)]
    fn write_byte(&mut self, address: u8, value: u8) -> Result<(), crate::hal::HalError>;

    /// Escribe un byte en un registro (SMBus Write Byte Data).
    fn write_byte_data(
        &mut self,
        address: u8,
        command: u8,
        value: u8,
    ) -> Result<(), crate::hal::HalError>;

    /// Escribe una palabra de 16 bits (SMBus Write Word Data).
    fn write_word_data(
        &mut self,
        address: u8,
        command: u8,
        value: u16,
    ) -> Result<(), crate::hal::HalError>;

    /// Escribe un bloque de hasta 32 bytes (SMBus Write Block Data).
    fn write_block_data(
        &mut self,
        address: u8,
        command: u8,
        data: &[u8],
    ) -> Result<(), crate::hal::HalError>;

    /// Compatibilidad con el driver RAM de plantilla.
    fn write_block(
        &mut self,
        address: u8,
        command: u8,
        data: &[u8],
    ) -> Result<(), crate::hal::HalError> {
        self.write_block_data(address, command, data)
    }
}
