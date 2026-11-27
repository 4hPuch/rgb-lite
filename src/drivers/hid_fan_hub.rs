//! Driver USB HID para hubs ARGB.
//!
//! La implementación reutiliza el adaptador genérico de `hal/usb_hid.rs` y
//! documenta dónde cambiar el protocolo. Un hub típico expone varios canales
//! y espera un informe con `[report_id, comando, canal, r, g, b, ...]`.
//!
//! Para un dispositivo real:
//! 1. Pon su `vid`/`pid` y `report_id` en `config.json`.
//! 2. Ajusta `CMD_SET_ZONE`, `REPORT_LEN` y el orden de campos en
//!    `hal/usb_hid.rs`.
//! 3. Si necesita `send_feature_report` o un checksum, hazlo en `set_zone`.
//!
//! No se hace polling ni se lee del dispositivo: evita conflictos con el
//! software del fabricante y mantiene el bucle de escritura predecible.

#[allow(unused_imports)]
pub use crate::hal::usb_hid::HidFanHub;
