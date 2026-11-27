//! Estado compartido entre GUI, bandeja y motor.
//!
//! `Core` es el único punto que toca `config.json`, los perfiles y el
//! animador. Toda la concurrencia vive aquí para que la UI no tenga que
//! pensar en candados.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use parking_lot::RwLock;

use crate::config::schema::{AppConfig, BackendKind, DeviceProfile, StartupMethod, ZoneProfile};
use crate::config::{self};
use crate::drivers::{DeviceEntry, DeviceManager};
use crate::engine::{self, animator::Animator, Target};
use crate::hal::{Backend, LedMode, ZoneState};

pub struct Core {
    pub config_path: PathBuf,
    pub config: RwLock<AppConfig>,
    pub devices: Arc<DeviceManager>,
    pub animator: Animator,
    pub warnings: Vec<String>,
    pub mock: bool,
    dirty: AtomicBool,
    engine_started: bool,
}

impl Core {
    pub fn bootstrap(mock: bool, start_engine: bool) -> Self {
        let config_path = config::config_path();
        let mut warnings = Vec::new();

        let mut config = match config::load(&config_path) {
            Ok(Some(config)) => config,
            Ok(None) => {
                let config = AppConfig::default();
                if let Err(error) = config::save(&config_path, &config) {
                    warnings.push(error);
                }
                config
            }
            Err(error) => {
                warnings.push(format!(
                    "{error}. Se usan valores por defecto; guarda para reemplazar el archivo."
                ));
                backup_broken_config(&config_path, &mut warnings);
                AppConfig::default()
            }
        };
        config.normalize();

        let (manager, discovery_warnings) = DeviceManager::discover(&config, mock);
        let devices = Arc::new(manager.with_interval(config.min_write_interval_ms));
        warnings.extend(discovery_warnings);

        sync_profiles(&mut config, devices.entries());

        if mock {
            if let Err(error) = config::save(&config_path, &config) {
                warnings.push(error);
            } else {
                warnings.push(format!(
                    "Los perfiles simulados se guardaron en {}.",
                    config_path
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                ));
            }
        }

        let mut animator = Animator::new(devices.clone());
        if start_engine {
            animator.start();
        }

        let core = Self {
            config_path,
            config: RwLock::new(config),
            devices,
            animator,
            warnings,
            mock,
            dirty: AtomicBool::new(false),
            engine_started: start_engine,
        };

        if start_engine {
            core.refresh_engine();
        } else {
            let errors = engine::apply_once(&core.devices, &core.targets(), 0.0);
            if !errors.is_empty() {
                let mut warnings = core.warnings_for_errors(errors);
                // Como todavía no hay UI en este modo, al menos queda en el log.
                for warning in warnings.drain(..) {
                    tracing::warn!("{warning}");
                }
            }
        }

        core
    }

    fn warnings_for_errors(&self, errors: Vec<String>) -> Vec<String> {
        errors
            .into_iter()
            .map(|error| format!("No se pudo aplicar: {error}"))
            .collect()
    }

    pub fn targets(&self) -> Vec<Target> {
        let config = self.config.read();
        let mut targets = Vec::new();

        for entry in self.devices.entries() {
            let profile = config.device(&entry.meta.id);
            for (zone, zone_meta) in entry.meta.zones.iter().enumerate() {
                let state = profile
                    .and_then(|profile| profile.zones.get(zone))
                    .map(ZoneProfile::state)
                    .unwrap_or_else(|| {
                        ZoneState::new(zone_meta.default_color, 100, LedMode::Static)
                    });
                targets.push(Target {
                    device_id: entry.meta.id.clone(),
                    zone,
                    state,
                });
            }
        }

        targets
    }

    pub fn refresh_engine(&self) {
        self.animator.set_targets(self.targets());
    }

    pub fn zone_state(&self, device_id: &str, zone: usize) -> Option<ZoneState> {
        let config = self.config.read();
        if let Some(profile) = config.device(device_id) {
            if let Some(zone) = profile.zones.get(zone) {
                return Some(zone.state());
            }
        }

        self.devices
            .entries()
            .iter()
            .find(|entry| entry.meta.id == device_id)
            .and_then(|entry| entry.meta.zones.get(zone))
            .map(|meta| ZoneState::new(meta.default_color, 100, LedMode::Static))
    }

    pub fn set_zone(&self, device_id: &str, zone: usize, state: ZoneState) {
        let state = state.normalized();
        {
            let mut config = self.config.write();
            if let Some(profile) = config.device_mut(device_id) {
                if let Some(zone_profile) = profile.zones.get_mut(zone) {
                    zone_profile.color = state.color;
                    zone_profile.brightness = state.brightness;
                    zone_profile.mode = state.mode;
                }
            }
        }
        self.dirty.store(true, Ordering::SeqCst);
        self.refresh_engine();
    }

    pub fn set_all_zones(&self, device_id: &str, state: ZoneState) {
        let state = state.normalized();
        {
            let mut config = self.config.write();
            if let Some(profile) = config.device_mut(device_id) {
                for zone in &mut profile.zones {
                    zone.color = state.color;
                    zone.brightness = state.brightness;
                    zone.mode = state.mode;
                }
            }
        }
        self.dirty.store(true, Ordering::SeqCst);
        self.refresh_engine();
    }

    /// Apaga sin guardar: al reiniciar vuelve lo guardado.
    pub fn off_now(&self) {
        {
            let active: std::collections::HashSet<&str> = self
                .devices
                .entries()
                .iter()
                .map(|entry| entry.meta.id.as_str())
                .collect();
            let mut config = self.config.write();
            for device in &mut config.devices {
                if active.contains(device.id.as_str()) {
                    for zone in &mut device.zones {
                        zone.mode = LedMode::Off;
                    }
                }
            }
        }
        self.dirty.store(true, Ordering::SeqCst);
        self.refresh_engine();
        if !self.engine_started {
            let _ = engine::apply_once(&self.devices, &self.targets(), 0.0);
        }
    }

    pub fn save(&self) -> Result<(), String> {
        let config = self.config.read();
        config::save(&self.config_path, &config)?;
        drop(config);
        self.dirty.store(false, Ordering::SeqCst);
        self.refresh_engine();
        Ok(())
    }

    pub fn reload_and_apply(&self) -> Result<(), String> {
        let Some(mut config) = config::load(&self.config_path)? else {
            return Err(format!(
                "{} no existe todavía. Guarda primero una configuración.",
                self.config_path.display()
            ));
        };
        config.normalize();
        sync_profiles(&mut config, self.devices.entries());

        *self.config.write() = config;
        self.dirty.store(false, Ordering::SeqCst);
        self.refresh_engine();
        if !self.engine_started {
            let errors = engine::apply_once(&self.devices, &self.targets(), 0.0);
            if let Some(first) = errors.first() {
                return Err(first.clone());
            }
        }
        Ok(())
    }

    pub fn set_last_device(&self, device_id: &str) {
        self.config.write().last_device = Some(device_id.to_owned());
    }

    pub fn set_startup_prefs(&self, enabled: bool, method: StartupMethod) {
        {
            let mut config = self.config.write();
            config.startup.enabled = enabled;
            config.startup.method = method;
        }
        self.dirty.store(true, Ordering::SeqCst);
    }

    pub fn is_dirty(&self) -> bool {
        self.dirty.load(Ordering::SeqCst)
    }

    pub fn config_path(&self) -> &Path {
        &self.config_path
    }

    pub fn shutdown(&mut self) {
        self.animator.stop();
    }
}

fn backup_broken_config(path: &Path, warnings: &mut Vec<String>) {
    if !path.exists() {
        return;
    }
    let backup = path.with_extension("json.broken");
    match std::fs::copy(path, &backup) {
        Ok(_) => warnings.push(format!(
            "Copia del archivo inválido guardada en {}.",
            backup.display()
        )),
        Err(error) => warnings.push(format!(
            "No se pudo guardar una copia del config inválido: {error}"
        )),
    }
}

fn sync_profiles(config: &mut AppConfig, entries: &[DeviceEntry]) {
    for entry in entries {
        if config.device(&entry.meta.id).is_none() {
            let backend = match entry.meta.backend {
                Backend::Mock => BackendKind::Mock,
                Backend::OpenRgb => BackendKind::OpenRgb,
                // En modo real el perfil siempre existe; si no, no se inventa
                // hardware que no sabemos abrir.
                _ => BackendKind::Mock,
            };
            let zones = entry
                .meta
                .zones
                .iter()
                .map(|zone| ZoneProfile {
                    name: zone.name.clone(),
                    color: zone.default_color,
                    brightness: 100,
                    mode: LedMode::Static,
                })
                .collect();
            config.devices.push(DeviceProfile {
                id: entry.meta.id.clone(),
                name: entry.meta.name.clone(),
                enabled: true,
                backend,
                zones,
            });
        }

        if let Some(profile) = config.device_mut(&entry.meta.id) {
            while profile.zones.len() < entry.meta.zones.len() {
                let meta = &entry.meta.zones[profile.zones.len()];
                profile.zones.push(ZoneProfile {
                    name: meta.name.clone(),
                    color: meta.default_color,
                    brightness: 100,
                    mode: LedMode::Static,
                });
            }
        }
    }
}
