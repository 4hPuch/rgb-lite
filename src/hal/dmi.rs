//! Lectura mínima de SMBIOS para saber el fabricante de la placa.
//!
//! Se usa solo para decidir si tiene sentido probar los controladores de
//! placa ASUS Aura (ENE en 0x40/0x4E/0x4F). No se envía nada a hardware.

#![cfg(windows)]

use windows::Win32::System::SystemInformation::{GetSystemFirmwareTable, RSMB};

/// Devuelve `(fabricante, producto)` del sistema según SMBIOS tipo 1.
pub fn system_identity() -> Option<(String, String)> {
    let size = unsafe { GetSystemFirmwareTable(RSMB, 0, None) };
    if size == 0 {
        return None;
    }

    let mut buffer = vec![0u8; size as usize];
    let read = unsafe { GetSystemFirmwareTable(RSMB, 0, Some(&mut buffer)) };
    if read == 0 {
        return None;
    }
    buffer.truncate(read as usize);

    // Cabecera RawSMBIOSData: 4 bytes de versión + 4 de longitud.
    if buffer.len() < 8 {
        return None;
    }
    let length = u32::from_le_bytes(buffer[4..8].try_into().ok()?) as usize;
    let start: usize = 8;
    let end = start.saturating_add(length).min(buffer.len());
    parse_system_identity(&buffer[start..end])
}

pub fn is_asus() -> bool {
    system_identity()
        .map(|(vendor, _)| vendor.to_ascii_lowercase().contains("asus"))
        .unwrap_or(false)
}

fn parse_system_identity(table: &[u8]) -> Option<(String, String)> {
    let mut offset = 0usize;

    while offset + 4 <= table.len() {
        let kind = table[offset];
        let length = table[offset + 1] as usize;
        if length < 4 || offset + length > table.len() {
            break;
        }

        if kind == 1 {
            let vendor_index = table[offset + 4] as usize;
            let product_index = table[offset + 5] as usize;
            let strings = offset + length;
            return Some((
                smbios_string(table, strings, vendor_index),
                smbios_string(table, strings, product_index),
            ));
        }

        let mut next = offset + length;
        while next + 1 < table.len() && !(table[next] == 0 && table[next + 1] == 0) {
            next += 1;
        }
        next = next.saturating_add(2);
        if next <= offset {
            break;
        }
        offset = next;
    }

    None
}

fn smbios_string(table: &[u8], start: usize, index: usize) -> String {
    if index == 0 || start >= table.len() {
        return String::new();
    }

    let mut current = 1usize;
    let mut offset = start;
    while offset < table.len() {
        if table[offset] == 0 && offset + 1 < table.len() && table[offset + 1] == 0 {
            break;
        }

        let end = table[offset..]
            .iter()
            .position(|byte| *byte == 0)
            .map(|position| offset + position)
            .unwrap_or(table.len());

        if current == index {
            return String::from_utf8_lossy(&table[offset..end]).into_owned();
        }

        current += 1;
        offset = end + 1;
    }

    String::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parsea_smbios_tipo_1() {
        let mut table = vec![
            1, 8, 0, 0, // tipo, longitud, handle
            1, 2, 0, 0, // fabricante, producto, versión, serial
        ];
        table.extend_from_slice(b"ASUS\0PRIME B650\0\0");

        let (vendor, product) = parse_system_identity(&table).unwrap();
        assert_eq!(vendor, "ASUS");
        assert_eq!(product, "PRIME B650");
    }
}
