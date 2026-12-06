//! Registro de dispositivos y aplicación de estado.
//!
//! Cada dispositivo vivo está detrás de `Arc<Mutex<dyn RgbDevice>>`. Todas las
//! escrituras pasan por `BusManager`, que serializa y limita el ritmo por bus.

use std::sync::Arc;

use parking_lot::Mutex;

use crate::config::schema::{AppConfig, BackendKind};
use crate::hal::bus_manager::{BusKey, BusManager};
use crate::hal::device_guard::DeviceGuard;
use crate::hal::mock_device;
use crate::hal::pawnio::PawnIoSmbus;
use crate::hal::{
    sequential_leds, Backend, ColorRgb, DeviceMeta, DeviceType, HalError, RgbDevice, ZoneInfo,
};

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
    _guards: Vec<DeviceGuard>,
}

impl DeviceManager {
    /// Crea los dispositivos a partir de los perfiles y de la detección
    /// nativa (ENE, MSI, SteelSeries). En `--mock` solo hay hardware virtual.
    /// `exclusive` toma el candado de dispositivo (GUI/bandeja residente).
    pub fn discover(config: &AppConfig, mock: bool, exclusive: bool) -> (Self, Vec<String>) {
        let mut warnings = Vec::new();
        let mut entries = Vec::new();

        if mock {
            warnings.push(
                "Modo simulación: 7 componentes virtuales. No se toca hardware real.".to_owned(),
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
                            let zone_infos = profile
                                .zones
                                .iter()
                                .enumerate()
                                .map(|(index, zone)| {
                                    ZoneInfo::single(zone.name.clone(), zone.color, index)
                                })
                                .collect::<Vec<_>>();
                            let meta = DeviceMeta::new(
                                &profile.id,
                                &profile.name,
                                "SMBus",
                                DeviceType::Unknown,
                                Backend::Smbus,
                                format!("smbus:{bus}"),
                                zone_infos.clone(),
                                sequential_leds(zone_infos.len(), 0),
                            );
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
                    BackendKind::EneDram
                    | BackendKind::EneMobo
                    | BackendKind::EneGpu
                    | BackendKind::Ite9Gpu
                    | BackendKind::MsiMystic
                    | BackendKind::SteelSeries => {
                        tracing::debug!(
                            device = %profile.id,
                            "perfil detectado automáticamente; se redescubre en cada arranque"
                        );
                    }
                    BackendKind::Legacy => {
                        tracing::debug!(
                            device = %profile.id,
                            "perfil de una versión anterior: se ignora"
                        );
                    }
                }
            }

            // Detección nativa de hardware real, sin intermediarios.
            for (meta, device) in crate::hal::ene::discover_ram(&mut warnings) {
                entries.push(DeviceEntry {
                    meta,
                    bus: device.bus_key(),
                    device: Arc::new(Mutex::new(Box::new(device))),
                });
            }

            for (meta, device) in crate::hal::ene::discover_mobo(&mut warnings) {
                entries.push(DeviceEntry {
                    meta,
                    bus: device.bus_key(),
                    device: Arc::new(Mutex::new(Box::new(device))),
                });
            }

            let ite9_devices = crate::hal::ite9::discover(&mut warnings);
            let has_ite9 = !ite9_devices.is_empty();
            for (meta, device) in ite9_devices {
                entries.push(DeviceEntry {
                    meta,
                    bus: device.bus_key(),
                    device: Arc::new(Mutex::new(Box::new(device))),
                });
            }

            // Respaldo para tarjetas ASUS más antiguas, que sí usan ENE en 0x67.
            if !has_ite9 {
                for (meta, device) in crate::hal::ene::discover_gpu(&mut warnings) {
                    entries.push(DeviceEntry {
                        meta,
                        bus: device.bus_key(),
                        device: Arc::new(Mutex::new(Box::new(device))),
                    });
                }
            }

            for (meta, device) in crate::hal::msi_hid::discover(&mut warnings) {
                entries.push(DeviceEntry {
                    meta,
                    bus: BusKey::Hid(device.path().to_owned()),
                    device: Arc::new(Mutex::new(Box::new(device))),
                });
            }

            for (meta, device) in crate::hal::steelseries_hid::discover(&mut warnings) {
                entries.push(DeviceEntry {
                    meta,
                    bus: BusKey::Hid(device.path().to_owned()),
                    device: Arc::new(Mutex::new(Box::new(device))),
                });
            }
        }

        // Respeta `enabled: false` en perfiles manuales (no se abren), pero
        // mantiene visibles los dispositivos detectados automáticamente para
        // poder reactivarlos desde el editor. El motor y el puente OpenRGB ya
        // filtran por `enabled` antes de escribir.
        entries.retain(|entry| {
            let Some(profile) = config.device(&entry.meta.id) else {
                return true;
            };
            if profile.enabled {
                return true;
            }
            !matches!(
                profile.backend,
                BackendKind::Hid { .. } | BackendKind::Smbus { .. }
            )
        });

        #[cfg(windows)]
        if !mock {
            for name in crate::hal::vendor::running_conflicts() {
                warnings.push(format!(
                    "{name} está en ejecución y puede competir por los dispositivos; \
                     ciérralo si algo no responde."
                ));
            }
        }

        let mut guards = Vec::new();
        if exclusive {
            let mut kept = Vec::with_capacity(entries.len());
            for entry in entries.drain(..) {
                match DeviceGuard::acquire(&entry.meta.id) {
                    Ok(guard) => {
                        guards.push(guard);
                        kept.push(entry);
                    }
                    Err(error) => {
                        warnings.push(format!("{}: {error}", entry.meta.name));
                    }
                }
            }
            entries = kept;
        }

        if entries.is_empty() && !mock {
            warnings.push(
                "No hay dispositivos activos. Para RAM/GPU hace falta PawnIO y ejecutar \
                 como administrador (o la tarea elevada). También puedes añadir perfiles \
                 HID/SMBus a config.json o probar con --mock."
                    .to_owned(),
            );
        }

        (
            Self {
                entries,
                buses: BusManager::new(30),
                _guards: guards,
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

    /// Escribe un frame completo de LEDs y aplica los cambios en una sola
    /// transacción por dispositivo (si el driver lo permite).
    pub fn set_frame(&self, device_id: &str, colors: &[ColorRgb]) -> Result<(), HalError> {
        let entry = self
            .entries
            .iter()
            .find(|entry| entry.meta.id == device_id)
            .ok_or_else(|| {
                HalError::Unavailable(format!("dispositivo desconocido: {device_id}"))
            })?;

        self.buses.with_bus(&entry.bus, || {
            let mut device = entry.device.lock();
            device.set_all(colors)?;
            device.flush()
        })
    }

    /// Igual que `set_frame`, pero no bloquea si el bus está en su intervalo
    /// mínimo. `None` significa "todavía no toca"; el animador reintenta en el
    /// siguiente tick sin perder el reloj de 60 Hz.
    pub fn try_set_frame(
        &self,
        device_id: &str,
        colors: &[ColorRgb],
    ) -> Option<Result<(), HalError>> {
        let entry = self.entries.iter().find(|entry| entry.meta.id == device_id);
        let Some(entry) = entry else {
            return Some(Err(HalError::Unavailable(format!(
                "dispositivo desconocido: {device_id}"
            ))));
        };

        self.buses.try_with_bus(&entry.bus, || {
            let mut device = entry.device.lock();
            device.set_all(colors)?;
            device.flush()
        })
    }

    /// Escribe solo los LEDs indicados.
    #[allow(dead_code)]
    pub fn set_leds(&self, device_id: &str, leds: &[(usize, ColorRgb)]) -> Result<(), HalError> {
        let entry = self
            .entries
            .iter()
            .find(|entry| entry.meta.id == device_id)
            .ok_or_else(|| {
                HalError::Unavailable(format!("dispositivo desconocido: {device_id}"))
            })?;

        self.buses.with_bus(&entry.bus, || {
            let mut device = entry.device.lock();
            device.set_leds(leds)?;
            device.flush()
        })
    }

    /// Activa un modo nativo del firmware.
    pub fn set_mode(&self, device_id: &str, mode: usize) -> Result<(), HalError> {
        let entry = self
            .entries
            .iter()
            .find(|entry| entry.meta.id == device_id)
            .ok_or_else(|| {
                HalError::Unavailable(format!("dispositivo desconocido: {device_id}"))
            })?;

        self.buses
            .with_bus(&entry.bus, || entry.device.lock().set_mode(mode))
    }

    /// Devuelve el dispositivo al modo directo (control por software).
    pub fn set_software_mode(&self, device_id: &str) -> Result<(), HalError> {
        let entry = self
            .entries
            .iter()
            .find(|entry| entry.meta.id == device_id)
            .ok_or_else(|| {
                HalError::Unavailable(format!("dispositivo desconocido: {device_id}"))
            })?;

        self.buses
            .with_bus(&entry.bus, || entry.device.lock().set_software_mode())
    }

    /// Guarda el modo activo en la memoria del dispositivo.
    pub fn save_mode(&self, device_id: &str) -> Result<(), HalError> {
        let entry = self
            .entries
            .iter()
            .find(|entry| entry.meta.id == device_id)
            .ok_or_else(|| {
                HalError::Unavailable(format!("dispositivo desconocido: {device_id}"))
            })?;

        self.buses
            .with_bus(&entry.bus, || entry.device.lock().save_mode())
    }

    #[allow(dead_code)]
    pub fn read_zone(&self, device_id: &str, zone: usize) -> Result<ColorRgb, HalError> {
        let entry = self
            .entries
            .iter()
            .find(|entry| entry.meta.id == device_id)
            .ok_or_else(|| {
                HalError::Unavailable(format!("dispositivo desconocido: {device_id}"))
            })?;

        self.buses
            .with_bus(&entry.bus, || entry.device.lock().read_zone(zone))
    }

    /// Escribe un color de prueba y lo vuelve a leer. Sirve para
    /// comprobar que un controlador (RAM/GPU) recibe y guarda lo que se le
    /// envía sin tener que mirar el hardware.
    pub fn probe(&self) -> Vec<ProbeOutcome> {
        let mut outcomes = Vec::new();
        let probes = [
            ColorRgb::new(255, 0, 0),
            ColorRgb::new(0, 255, 0),
            ColorRgb::new(0, 0, 255),
            ColorRgb::new(255, 128, 0),
            ColorRgb::new(0, 200, 255),
            ColorRgb::new(200, 0, 255),
        ];

        for entry in &self.entries {
            for zone in 0..entry.meta.zones.len() {
                let written = probes[zone % probes.len()];
                let write = self.set_zone(&entry.meta.id, zone, written);
                let read = self.read_zone(&entry.meta.id, zone);

                outcomes.push(ProbeOutcome {
                    device_id: entry.meta.id.clone(),
                    device_name: entry.meta.name.clone(),
                    zone,
                    written,
                    write,
                    read,
                });
            }
        }

        outcomes
    }
}

/// Resultado de una comprobación de escritura/lectura.
#[derive(Clone, Debug)]
pub struct ProbeOutcome {
    pub device_id: String,
    pub device_name: String,
    pub zone: usize,
    pub written: ColorRgb,
    pub write: Result<(), HalError>,
    pub read: Result<ColorRgb, HalError>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mock_descubre_siete_componentes_y_escribe() {
        let (manager, warnings) = DeviceManager::discover(&AppConfig::default(), true, false);
        let manager = manager.with_interval(5);
        assert_eq!(manager.entries().len(), 7);
        assert!(warnings.iter().any(|w| w.contains("simulación")));
        manager
            .set_zone("mock-gpu", 0, ColorRgb::new(1, 2, 3))
            .unwrap();
        assert!(manager.set_zone("mock-gpu", 60, ColorRgb::WHITE).is_err());

        let frame = vec![ColorRgb::new(9, 8, 7); 16];
        manager.set_frame("mock-gpu", &frame).unwrap();
        manager
            .set_leds("mock-gpu", &[(0, ColorRgb::new(7, 7, 7))])
            .unwrap();
        assert!(manager.set_frame("no-existe", &frame).is_err());
    }
}
