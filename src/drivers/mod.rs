//! Registro de dispositivos y aplicación de estado.
//!
//! Cada dispositivo vivo está detrás de `Arc<Mutex<dyn RgbDevice>>`. Todas las
//! escrituras pasan por `BusManager`, que serializa y limita el ritmo por bus.

use std::sync::Arc;

use parking_lot::Mutex;

use crate::config::schema::{AppConfig, BackendKind};
use crate::hal::bus_manager::{BusKey, BusManager};
use crate::hal::mock_device;
use crate::hal::smbus::PawnIoSmbus;
use crate::hal::{Backend, ColorRgb, DeviceMeta, HalError, RgbDevice};

pub mod hid_fan_hub;
pub mod ram_i2c;

pub struct DeviceEntry {
    pub meta: DeviceMeta,
    pub bus: BusKey,
    device: Arc<Mutex<Box<dyn RgbDevice>>>,
}

pub struct DeviceManager {
    entries: Vec<DeviceEntry>,
    buses: BusManager,
}

impl DeviceManager {
    /// Crea los dispositivos a partir de los perfiles y, en modo real, de los
    /// controladores que expone OpenRGB. En `--mock` solo hay hardware virtual.
    pub fn discover(config: &AppConfig, mock: bool) -> (Self, Vec<String>) {
        let mut warnings = Vec::new();
        let mut entries = Vec::new();

        if mock {
            warnings.push(
                "Modo simulación: 3 dispositivos virtuales. No se toca hardware real.".to_owned(),
            );
            for (meta, device) in mock_device::demo_devices() {
                entries.push(DeviceEntry {
                    meta,
                    bus: BusKey::Mock,
                    device: Arc::new(Mutex::new(Box::new(device))),
                });
            }
        } else {
            for profile in config.devices.iter().filter(|profile| profile.enabled) {
                match &profile.backend {
                    BackendKind::Mock => {
                        tracing::info!(
                            device = %profile.id,
                            "perfil simulado omitido (usa --mock para cargarlo)"
                        );
                    }
                    BackendKind::Hid {
                        vid,
                        pid,
                        report_id,
                    } => {
                        match crate::hal::usb_hid::HidFanHub::open(
                            *vid,
                            *pid,
                            *report_id,
                            profile.zones.len(),
                        ) {
                            Ok(device) => {
                                let path = device.path().to_owned();
                                let meta = crate::hal::usb_hid::meta_from_profile(
                                    &profile.id,
                                    &profile.name,
                                    *vid,
                                    *pid,
                                    profile
                                        .zones
                                        .iter()
                                        .map(|zone| (zone.name.clone(), zone.color)),
                                );
                                entries.push(DeviceEntry {
                                    meta,
                                    bus: BusKey::hid(*vid, *pid, &path),
                                    device: Arc::new(Mutex::new(Box::new(device))),
                                });
                            }
                            Err(error) => warnings.push(format!("{}: {error}", profile.name)),
                        }
                    }
                    BackendKind::Smbus { bus, address } => match PawnIoSmbus::open(*bus) {
                        Ok(transport) => {
                            let zone_count = profile.zones.len().max(1);
                            let device = ram_i2c::RamI2cDevice::new(
                                Box::new(transport),
                                *address,
                                zone_count,
                            );
                            let meta = DeviceMeta {
                                id: profile.id.clone(),
                                name: profile.name.clone(),
                                backend: Backend::Smbus,
                                bus: format!("smbus:{bus}"),
                                zones: profile
                                    .zones
                                    .iter()
                                    .map(|zone| crate::hal::ZoneMeta {
                                        name: zone.name.clone(),
                                        default_color: zone.color,
                                    })
                                    .collect(),
                            };
                            entries.push(DeviceEntry {
                                meta,
                                bus: BusKey::Smbus(*bus),
                                device: Arc::new(Mutex::new(Box::new(device))),
                            });
                        }
                        Err(error) => warnings.push(format!(
                            "{} (SMBus {} @ 0x{:02X}): {error}",
                            profile.name, bus, address
                        )),
                    },
                    BackendKind::OpenRgb => {
                        tracing::debug!(
                            device = %profile.id,
                            "perfil OpenRGB: se redescubre en cada arranque"
                        );
                    }
                }
            }

            let openrgb_devices = crate::hal::openrgb::discover(&config.openrgb, &mut warnings);
            for (meta, device) in openrgb_devices {
                entries.push(DeviceEntry {
                    meta,
                    bus: device.bus_key(),
                    device: Arc::new(Mutex::new(Box::new(device))),
                });
            }
        }

        if entries.is_empty() && !mock {
            warnings.push(
                "No hay dispositivos activos. Conecta OpenRGB, añade perfiles HID/SMBus \
                 a config.json o prueba con --mock."
                    .to_owned(),
            );
        }

        (
            Self {
                entries,
                buses: BusManager::new(30),
            },
            warnings,
        )
    }

    pub fn with_interval(mut self, min_interval_ms: u64) -> Self {
        self.buses = BusManager::new(min_interval_ms);
        self
    }

    pub fn entries(&self) -> &[DeviceEntry] {
        &self.entries
    }

    pub fn bus_interval(&self) -> std::time::Duration {
        self.buses.min_interval()
    }

    pub fn set_zone(&self, device_id: &str, zone: usize, color: ColorRgb) -> Result<(), HalError> {
        let entry = self
            .entries
            .iter()
            .find(|entry| entry.meta.id == device_id)
            .ok_or_else(|| {
                HalError::Unavailable(format!("dispositivo desconocido: {device_id}"))
            })?;

        self.buses
            .with_bus(&entry.bus, || entry.device.lock().set_zone(zone, color))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mock_descubre_tres_dispositivos_y_escribe() {
        let (manager, warnings) = DeviceManager::discover(&AppConfig::default(), true);
        let manager = manager.with_interval(5);
        assert_eq!(manager.entries().len(), 3);
        assert!(warnings.iter().any(|w| w.contains("simulación")));
        manager
            .set_zone("mock-hub-0", 5, ColorRgb::new(1, 2, 3))
            .unwrap();
        assert!(manager.set_zone("mock-hub-0", 60, ColorRgb::WHITE).is_err());
    }
}
