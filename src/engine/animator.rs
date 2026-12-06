//! Hilo de animación.
//!
//! El reloj de efectos corre a 60 Hz y la escritura por bus es **no
//! bloqueante**: si un bus todavía está en su intervalo mínimo, ese frame se
//! salta y el resto sigue. Así un SMBus lento no arrastra a un HID rápido ni
//! provoca tirones en los efectos.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use parking_lot::{Condvar, Mutex};

use crate::drivers::DeviceManager;
use crate::effects::{AmbilightFrame, AmbilightSampler, AudioSampler, EffectSnapshot};
use crate::engine::{build_frames_with_context, Target};
use crate::hal::ColorRgb;

/// Presupuesto de un frame de efectos a 60 Hz.
const FRAME_BUDGET: Duration = Duration::from_millis(16);
/// En estático solo despertamos para detectar reanudación/cambios.
const IDLE_TICK: Duration = Duration::from_millis(100);

#[derive(Clone, Copy, Debug, Default)]
pub struct EngineMetrics {
    pub ticks: u64,
    pub late_ticks: u64,
    pub writes: u64,
    pub skipped: u64,
    pub last_tick_us: u64,
    pub avg_tick_us: u64,
}

impl EngineMetrics {
    pub fn late_ratio(&self) -> f32 {
        if self.ticks == 0 {
            0.0
        } else {
            self.late_ticks as f32 / self.ticks as f32
        }
    }
}

#[derive(Default)]
struct Counters {
    ticks: AtomicU64,
    late: AtomicU64,
    writes: AtomicU64,
    skipped: AtomicU64,
    last_us: AtomicU64,
    total_us: AtomicU64,
}

pub struct Animator {
    targets: Arc<Mutex<Vec<Target>>>,
    version: Arc<AtomicU64>,
    wake: Arc<Condvar>,
    running: Arc<AtomicBool>,
    devices: Arc<DeviceManager>,
    effects: Arc<EffectSnapshot>,
    counters: Arc<Counters>,
    handle: Option<JoinHandle<()>>,
    mock: bool,
}

impl Animator {
    pub fn new(devices: Arc<DeviceManager>, effects: Arc<EffectSnapshot>, mock: bool) -> Self {
        Self {
            targets: Arc::new(Mutex::new(Vec::new())),
            version: Arc::new(AtomicU64::new(0)),
            wake: Arc::new(Condvar::new()),
            running: Arc::new(AtomicBool::new(false)),
            devices,
            effects,
            counters: Arc::new(Counters::default()),
            handle: None,
            mock,
        }
    }

    pub fn start(&mut self) {
        if self.handle.is_some() {
            return;
        }
        self.running.store(true, Ordering::SeqCst);

        let targets = self.targets.clone();
        let version = self.version.clone();
        let wake = self.wake.clone();
        let running = self.running.clone();
        let devices = self.devices.clone();
        let effects = self.effects.clone();
        let counters = self.counters.clone();
        let mock = self.mock;

        self.handle = thread::Builder::new()
            .name("rgb-animator".to_owned())
            .spawn(move || {
                run_loop(
                    devices, targets, version, wake, running, effects, counters, mock,
                );
            })
            .ok();
    }

    pub fn set_targets(&self, targets: Vec<Target>) {
        *self.targets.lock() = targets;
        self.version.fetch_add(1, Ordering::SeqCst);
        self.wake.notify_all();
    }

    pub fn metrics(&self) -> EngineMetrics {
        let ticks = self.counters.ticks.load(Ordering::Relaxed);
        let total = self.counters.total_us.load(Ordering::Relaxed);
        EngineMetrics {
            ticks,
            late_ticks: self.counters.late.load(Ordering::Relaxed),
            writes: self.counters.writes.load(Ordering::Relaxed),
            skipped: self.counters.skipped.load(Ordering::Relaxed),
            last_tick_us: self.counters.last_us.load(Ordering::Relaxed),
            avg_tick_us: if ticks == 0 { 0 } else { total / ticks },
        }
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
    version: Arc<AtomicU64>,
    wake: Arc<Condvar>,
    running: Arc<AtomicBool>,
    effects: Arc<EffectSnapshot>,
    counters: Arc<Counters>,
    mock: bool,
) {
    let started = Instant::now();
    let mut applied: HashMap<String, Vec<ColorRgb>> = HashMap::new();
    let mut failed: HashSet<String> = HashSet::new();
    let mut last_system = system_tick();
    let mut next_frame = Instant::now();
    let mut audio = AudioSampler::new(mock);
    let mut ambilight = AmbilightSampler::new();

    while running.load(Ordering::SeqCst) {
        let frame_start = Instant::now();
        let seen_version = version.load(Ordering::SeqCst);

        // Reanudación tras suspensión: los dispositivos pueden haberse
        // reiniciado; forzamos reescritura.
        let system = system_tick();
        if system.saturating_sub(last_system) > 15_000 {
            applied.clear();
            failed.clear();
            tracing::info!("posible reanudación del sistema; reaplicando estado");
        }
        last_system = system;

        let snapshot = targets.lock().clone();
        let now = started.elapsed().as_secs_f32();
        let needs_audio = snapshot
            .iter()
            .any(|target| target.zones.iter().any(|state| state.needs_audio()));
        let needs_ambilight = snapshot
            .iter()
            .any(|target| target.zones.iter().any(|state| state.needs_ambilight()));
        let audio_level = if needs_audio { audio.sample() } else { 0.0 };
        let screen = if needs_ambilight {
            ambilight.sample(Duration::from_millis(100))
        } else {
            AmbilightFrame::default()
        };
        effects.publish(audio_level, screen);
        let context = effects.context();
        let frames = build_frames_with_context(&devices, &snapshot, now, &context);

        for (device_id, frame) in &frames {
            if applied.get(device_id) == Some(frame) {
                continue;
            }

            match devices.try_set_frame(device_id, frame) {
                Some(Ok(())) => {
                    applied.insert(device_id.clone(), frame.clone());
                    counters.writes.fetch_add(1, Ordering::Relaxed);
                    if failed.remove(device_id) {
                        tracing::info!(device = %device_id, "escritura recuperada");
                    }
                }
                Some(Err(error)) => {
                    counters.skipped.fetch_add(1, Ordering::Relaxed);
                    if failed.insert(device_id.clone()) {
                        tracing::warn!(
                            device = %device_id,
                            %error,
                            "no se pudo escribir; se reintentará"
                        );
                    }
                }
                None => {
                    // Bus en su intervalo mínimo: se reintenta en el próximo
                    // tick sin bloquear el reloj de efectos.
                    counters.skipped.fetch_add(1, Ordering::Relaxed);
                }
            }
        }

        if !frames.is_empty() {
            let active: HashSet<String> = frames.iter().map(|(id, _)| id.clone()).collect();
            applied.retain(|key, _| active.contains(key));
            failed.retain(|key| active.contains(key));
        }

        let elapsed = frame_start.elapsed();
        counters.ticks.fetch_add(1, Ordering::Relaxed);
        counters
            .last_us
            .store(elapsed.as_micros() as u64, Ordering::Relaxed);
        counters
            .total_us
            .fetch_add(elapsed.as_micros() as u64, Ordering::Relaxed);
        if elapsed > FRAME_BUDGET {
            counters.late.fetch_add(1, Ordering::Relaxed);
        }

        let mut guard = targets.lock();
        let is_dynamic = guard
            .iter()
            .any(|target| target.zones.iter().any(|state| state.is_dynamic()));

        let timeout = if guard.is_empty() {
            IDLE_TICK * 2
        } else if is_dynamic {
            next_frame += FRAME_BUDGET;
            let now = Instant::now();
            if next_frame <= now {
                next_frame = now + FRAME_BUDGET;
                Duration::from_millis(1)
            } else {
                next_frame - now
            }
        } else if failed.is_empty() {
            next_frame = Instant::now();
            IDLE_TICK
        } else {
            next_frame = Instant::now();
            Duration::from_secs(1)
        };

        // Si los targets cambiaron durante el frame, no esperamos: el cambio
        // ya está a punto de aplicarse.
        if version.load(Ordering::SeqCst) != seen_version {
            continue;
        }

        wake.wait_for(&mut guard, timeout);
    }
}

fn system_tick() -> u64 {
    #[cfg(windows)]
    unsafe {
        windows::Win32::System::SystemInformation::GetTickCount64()
    }
    #[cfg(not(windows))]
    {
        0
    }
}
