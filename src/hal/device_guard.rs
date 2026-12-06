//! Guardia de dispositivo basada en un archivo bloqueado en exclusiva.
//!
//! No puede impedir que el software del fabricante abra el HID (no comparte
//! nuestro candado), pero sí evita que dos procesos rgb-lite/OpenRGB que
//! respeten el mismo esquema escriban a la vez. El candado es el handle
//! abierto con `share_mode(0)`; se libera solo al cerrar el proceso.

use std::collections::hash_map::DefaultHasher;
use std::fs::{File, OpenOptions};
use std::hash::{Hash, Hasher};

pub struct DeviceGuard {
    _file: File,
}

impl DeviceGuard {
    pub fn acquire(device_id: &str) -> Result<Self, String> {
        let directory = std::env::temp_dir().join("rgb-lite-guards");
        std::fs::create_dir_all(&directory)
            .map_err(|error| format!("no se pudo crear {}: {error}", directory.display()))?;

        let mut hasher = DefaultHasher::new();
        device_id.hash(&mut hasher);
        let path = directory.join(format!("device-{:016x}.lock", hasher.finish()));

        let mut options = OpenOptions::new();
        options.create(true).read(true).write(true);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            // 0 = sin compartir: otro proceso no puede abrir el mismo archivo.
            options.share_mode(0);
        }

        let file = options.open(&path).map_err(|error| {
            format!(
                "dispositivo ocupado por otra instancia ({}): {error}",
                path.display()
            )
        })?;

        Ok(Self { _file: file })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn el_segundo_candado_falla_hasta_liberar() {
        let id = format!(
            "test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        );

        let first = DeviceGuard::acquire(&id).unwrap();
        assert!(DeviceGuard::acquire(&id).is_err());
        drop(first);
        assert!(DeviceGuard::acquire(&id).is_ok());
    }
}
