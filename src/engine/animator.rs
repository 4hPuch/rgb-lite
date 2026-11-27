//! Hilo de animación. Se despierta con cada cambio de estado y, si el modo es
//! estático, no vuelve a escribir hasta que algo cambia.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use parking_lot::{Condvar, Mutex};

use crate::drivers::DeviceManager;
use crate::engine::{effective_color, Target};
use crate::hal::ColorRgb;

pub struct Animator {
    targets: Arc<Mutex<Vec<Target>>>,
    wake: Arc<Condvar>,
    running: Arc<AtomicBool>,
    devices: Arc<DeviceManager>,
    handle: Option<JoinHandle<()>>,
}

impl Animator {
    pub fn new(devices: Arc<DeviceManager>) -> Self {
        Self {
            targets: Arc::new(Mutex::new(Vec::new())),
            wake: Arc::new(Condvar::new()),
            running: Arc::new(AtomicBool::new(false)),
            devices,
            handle: None,
        }
    }

    pub fn start(&mut self) {
        if self.handle.is_some() {
            return;
        }
        self.running.store(true, Ordering::SeqCst);

        let targets = self.targets.clone();
        let wake = self.wake.clone();
        let running = self.running.clone();
        let devices = self.devices.clone();

        self.handle = thread::Builder::new()
            .name("rgb-animator".to_owned())
            .spawn(move || {
                run_loop(devices, targets, wake, running);
            })
            .ok();
    }

    pub fn set_targets(&self, targets: Vec<Target>) {
        *self.targets.lock() = targets;
        self.wake.notify_all();
    }

    pub fn stop(&mut self) {
        self.running.store(false, Ordering::SeqCst);
        self.wake.notify_all();
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for Animator {
    fn drop(&mut self) {
        self.stop();
    }
}

fn run_loop(
    devices: Arc<DeviceManager>,
    targets: Arc<Mutex<Vec<Target>>>,
    wake: Arc<Condvar>,
    running: Arc<AtomicBool>,
) {
    let started = Instant::now();
    let mut applied: HashMap<(String, usize), ColorRgb> = HashMap::new();
    let mut failed: HashSet<(String, usize)> = HashSet::new();

    while running.load(Ordering::SeqCst) {
        let snapshot = targets.lock().clone();
        let now = started.elapsed().as_secs_f32();

        for target in &snapshot {
            let color = effective_color(&target.state, target.zone, now);
            let key = (target.device_id.clone(), target.zone);

            if applied.get(&key) == Some(&color) {
                continue;
            }

            match devices.set_zone(&target.device_id, target.zone, color) {
                Ok(()) => {
                    applied.insert(key.clone(), color);
                    if failed.remove(&key) {
                        tracing::info!(
                            device = %target.device_id,
                            zone = target.zone,
                            "escritura recuperada"
                        );
                    }
                }
                Err(error) => {
                    if failed.insert(key) {
                        tracing::warn!(
                            device = %target.device_id,
                            zone = target.zone,
                            %error,
                            "no se pudo escribir; se reintentará"
                        );
                    }
                }
            }
        }

        if !snapshot.is_empty() {
            let active: HashSet<(String, usize)> = snapshot
                .iter()
                .map(|target| (target.device_id.clone(), target.zone))
                .collect();
            applied.retain(|key, _| active.contains(key));
        }

        let mut guard = targets.lock();
        let is_dynamic = guard.iter().any(|target| {
            matches!(
                target.state.mode,
                crate::hal::LedMode::Breathing | crate::hal::LedMode::Rainbow
            )
        });
        let timeout = if is_dynamic {
            Duration::from_millis(40)
        } else if failed.is_empty() {
            // Estático o apagado: no hay nada que refrescar hasta que la UI
            // avise con `notify_all`.
            Duration::from_secs(3600)
        } else {
            // Reintento lento si un dispositivo falló.
            Duration::from_secs(1)
        };
        if guard.is_empty() {
            wake.wait_for(&mut guard, Duration::from_secs(3600));
        } else {
            wake.wait_for(&mut guard, timeout);
        }
    }
}
