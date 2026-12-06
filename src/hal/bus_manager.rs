//! Serialización de buses y limitador de escritura.
//!
//! El objetivo es que arrastrar un slider durante dos segundos no genere
//! cientos de escrituras por milisegundo. Cada bus físico tiene su propio
//! candado y su propio `last_write`, así un HID lento no bloquea a un SMBus
//! distinto.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use parking_lot::Mutex;

/// Identifica un bus físico. Las claves son estables durante la ejecución.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum BusKey {
    Mock,
    /// Un HID concreto, identificado por su ruta (o VID/PID si no hay ruta).
    Hid(String),
    /// Número de adaptador SMBus.
    Smbus(u8),
    /// Puerto I2C de una GPU NVIDIA, por índice.
    NvApi(u32),
}

impl BusKey {
    pub fn hid(vid: u16, pid: u16, path: &str) -> Self {
        Self::Hid(format!("{vid:04X}:{pid:04X}:{path}"))
    }
}

impl std::fmt::Display for BusKey {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Mock => write!(formatter, "mock"),
            Self::Hid(path) => write!(formatter, "hid:{path}"),
            Self::Smbus(bus) => write!(formatter, "smbus:{bus}"),
            Self::NvApi(index) => write!(formatter, "nvapi:{index}"),
        }
    }
}

struct BusSlot {
    /// `None` hasta la primera escritura.
    last_write: Mutex<Option<Instant>>,
}

/// Candado por bus con intervalo mínimo de escritura configurable.
pub struct BusManager {
    min_interval: Duration,
    slots: Mutex<HashMap<BusKey, Arc<BusSlot>>>,
}

impl BusManager {
    pub fn new(min_interval_ms: u64) -> Self {
        Self {
            min_interval: Duration::from_millis(min_interval_ms.clamp(5, 500)),
            slots: Mutex::new(HashMap::new()),
        }
    }

    pub fn min_interval(&self) -> Duration {
        self.min_interval
    }

    /// Ejecuta `write` respetando el candado del bus y el intervalo mínimo.
    /// Bloquea el hilo llamante solo lo necesario; por eso todas las
    /// escrituras pasan por el hilo del animador.
    pub fn with_bus<T>(&self, key: &BusKey, write: impl FnOnce() -> T) -> T {
        let slot = {
            let mut slots = self.slots.lock();
            slots
                .entry(key.clone())
                .or_insert_with(|| {
                    Arc::new(BusSlot {
                        last_write: Mutex::new(None),
                    })
                })
                .clone()
        };

        let mut last_write = slot.last_write.lock();
        if let Some(previous) = *last_write {
            let elapsed = previous.elapsed();
            if elapsed < self.min_interval {
                std::thread::sleep(self.min_interval - elapsed);
            }
        }

        let result = write();
        *last_write = Some(Instant::now());
        result
    }
    /// Intenta escribir sin bloquear: devuelve `None` si el bus todavía no
    /// admite otra escritura. El animador lo usa a 60 Hz para no frenar el
    /// reloj de efectos por culpa de un bus lento.
    pub fn try_with_bus<T>(&self, key: &BusKey, write: impl FnOnce() -> T) -> Option<T> {
        let slot = {
            let mut slots = self.slots.lock();
            slots
                .entry(key.clone())
                .or_insert_with(|| {
                    Arc::new(BusSlot {
                        last_write: Mutex::new(None),
                    })
                })
                .clone()
        };

        let mut last_write = slot.last_write.lock();
        if let Some(previous) = *last_write {
            if previous.elapsed() < self.min_interval {
                return None;
            }
        }

        let result = write();
        *last_write = Some(Instant::now());
        Some(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn throttle_respeta_el_intervalo() {
        let buses = BusManager::new(20);
        let key = BusKey::Mock;
        let start = Instant::now();
        buses.with_bus(&key, || ());
        buses.with_bus(&key, || ());
        assert!(start.elapsed() >= Duration::from_millis(18));
    }

    #[test]
    fn buses_distintos_no_se_bloquean_entre_si() {
        let buses = BusManager::new(200);
        let start = Instant::now();
        buses.with_bus(&BusKey::Smbus(0), || ());
        buses.with_bus(&BusKey::Smbus(1), || ());
        assert!(start.elapsed() < Duration::from_millis(100));
    }

    #[test]
    fn try_with_bus_no_bloquea_si_el_bus_esta_ocupado() {
        let buses = BusManager::new(500);
        let key = BusKey::Mock;
        assert!(buses.try_with_bus(&key, || 1).is_some());
        assert!(buses.try_with_bus(&key, || 2).is_none());
    }
}
