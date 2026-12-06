//! Huella de los dispositivos HID conectados.
//!
//! Se compara periódicamente para avisar de que el hardware cambió. No
//! reconstruye el `DeviceManager`: el usuario pulsa **Re-detectar** para
//! reiniciar la enumeración.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

/// `None` si HIDAPI no está disponible; evita falsos positivos.
pub fn hid_fingerprint() -> Option<u64> {
    let api = hidapi::HidApi::new().ok()?;
    let mut entries = api
        .device_list()
        .map(|info| {
            format!(
                "{:04X}:{:04X}:{}",
                info.vendor_id(),
                info.product_id(),
                info.path().to_string_lossy()
            )
        })
        .collect::<Vec<_>>();
    entries.sort();

    let mut hasher = DefaultHasher::new();
    entries.hash(&mut hasher);
    Some(hasher.finish())
}
