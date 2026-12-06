//! Estado compartido entre GUI, bandeja y motor.
//!
//! `Core` es el único punto que toca `config.json`, los perfiles y el
//! animador. Toda la concurrencia vive aquí para que la UI no tenga que
//! pensar en candados.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

use parking_lot::{Mutex, RwLock};

use crate::aio_display::{self, AioDisplayInfo};
use crate::config::schema::{
    AioDisplayConfig, AppConfig, BackendKind, DeviceProfile, EffectsConfig, StartupMethod,
    ZoneOverlayProfile, ZoneProfile,
};
use crate::config::{self, startup};
use crate::drivers::{DeviceEntry, DeviceManager};
use crate::effects::{EffectContext, EffectSnapshot};
use crate::engine::{self, animator::Animator, Target};
use crate::hal::{Backend, ColorRgb, LedMode, OverlayState, ZoneState};
use crate::profiles::ProfileStore;

/// Servicio TCP en ejecución (API JSON o puente OpenRGB).
struct ServiceHandle {
    /// Puerto pedido en la configuración (puede ser 0 = efímero).
    requested_port: u16,
    /// Puerto real donde escucha el servicio.
    actual_port: u16,
    stop: Arc<AtomicBool>,
    handle: JoinHandle<()>,
}

impl ServiceHandle {
    fn stop_and_join(self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = self.handle.join();
    }
}

fn stop_service(slot: &mut Option<ServiceHandle>) {
    if let Some(service) = slot.take() {
        service.stop_and_join();
    }
}

pub struct Core {
    pub config_path: PathBuf,
    pub config: RwLock<AppConfig>,
    pub devices: Arc<DeviceManager>,
    pub animator: Animator,
    pub effects: Arc<EffectSnapshot>,
    pub aio_display: RwLock<Option<AioDisplayInfo>>,
    pub warnings: Vec<String>,
    pub mock: bool,
    /// Estado de cada zona al arrancar, para «restaurar al salir».
    initial: Vec<(String, usize, ZoneState)>,
    restore_on_exit: AtomicBool,
    automation_stop: Arc<AtomicBool>,
    api_service: Mutex<Option<ServiceHandle>>,
    openrgb_service: Mutex<Option<ServiceHandle>>,
    services_started: AtomicBool,
    dirty: AtomicBool,
    engine_started: bool,
    hotplug: Arc<AtomicBool>,
    hotplug_stop: Arc<AtomicBool>,
    hotplug_handle: Option<JoinHandle<()>>,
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
        let needs_migration = config.needs_migration;
        config.normalize();

        let (manager, discovery_warnings) = DeviceManager::discover(&config, mock, start_engine);
        let devices = Arc::new(manager.with_interval(config.min_write_interval_ms));
        warnings.extend(discovery_warnings);

        let profiles_changed = sync_profiles(&mut config, devices.entries());

        if mock {
            // Escena de demostración: arcoíris en ventiladores, AIO y RAM;
            // la GPU conserva su cian característico.
            for profile in &mut config.devices {
                if profile.id.starts_with("mock-fan-")
                    || profile.id == "mock-aio"
                    || profile.id == "mock-ram-a"
                    || profile.id == "mock-ram-b"
                {
                    for zone in &mut profile.zones {
                        zone.mode = LedMode::Rainbow;
                    }
                } else if profile.id == "mock-gpu" {
                    for zone in &mut profile.zones {
                        zone.color = ColorRgb::new(0, 229, 255);
                        zone.mode = LedMode::Static;
                    }
                }
            }
        }

        // Guarda los perfiles nuevos (RAM, GPU, placa, teclado) y migra el
        // esquema a v2. En modo simulación no se toca el archivo.
        if (profiles_changed || needs_migration) && !mock {
            match config::save(&config_path, &config) {
                Ok(()) => {
                    config.needs_migration = false;
                    tracing::info!(
                        dispositivos = devices.entries().len(),
                        version = config.version,
                        "config.json sincronizado"
                    );
                }
                Err(error) => warnings.push(format!(
                    "Se detectó hardware nuevo pero no se pudo guardar config.json: {error}"
                )),
            }
        }

        let effects = Arc::new(EffectSnapshot::new());
        effects.set_gain(config.effects.audio_gain as f32 / 100.0);
        effects.set_saturation(config.effects.ambilight_saturation as f32 / 100.0);
        let aio_display = RwLock::new(aio_display::discover());
        let mut animator = Animator::new(devices.clone(), effects.clone(), mock);
        if start_engine {
            animator.start();
        }

        let initial = snapshot_states(&config);
        let restore_on_exit = config.restore_on_exit;

        let hotplug = Arc::new(AtomicBool::new(false));
        let hotplug_stop = Arc::new(AtomicBool::new(false));
        let hotplug_handle = if start_engine {
            start_hotplug_monitor(hotplug.clone(), hotplug_stop.clone())
        } else {
            None
        };

        let mut core = Self {
            config_path,
            config: RwLock::new(config),
            devices,
            animator,
            effects,
            aio_display,
            warnings,
            mock,
            initial,
            restore_on_exit: AtomicBool::new(restore_on_exit),
            automation_stop: Arc::new(AtomicBool::new(false)),
            api_service: Mutex::new(None),
            openrgb_service: Mutex::new(None),
            services_started: AtomicBool::new(false),
            dirty: AtomicBool::new(false),
            engine_started: start_engine,
            hotplug,
            hotplug_stop,
            hotplug_handle,
        };

        let native_errors = core.apply_native_modes();
        if !native_errors.is_empty() {
            core.warnings.extend(
                native_errors
                    .into_iter()
                    .map(|error| format!("Modo nativo: {error}")),
            );
        }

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
            if profile.map(|profile| !profile.enabled).unwrap_or(false) {
                continue;
            }
            // Un modo nativo activo manda en el firmware; el motor software no
            // debe escribir en este dispositivo.
            if profile.and_then(|profile| profile.hardware_mode).is_some() {
                continue;
            }
            let zones = entry
                .meta
                .zones
                .iter()
                .enumerate()
                .map(|(zone, zone_meta)| {
                    let mut state = profile
                        .and_then(|profile| profile.zones.get(zone))
                        .map(ZoneProfile::state)
                        .unwrap_or_else(|| {
                            ZoneState::new(zone_meta.default_color, 100, LedMode::Static)
                        });
                    // Los teclados HID (SteelSeries, etc.) no aceptan frames
                    // animados: parpadean. En rgb-lite se quedan en estático.
                    if entry.meta.device_type == crate::hal::DeviceType::Keyboard {
                        if !matches!(state.mode, LedMode::Static | LedMode::Off) {
                            state.mode = LedMode::Static;
                        }
                        if let Some(overlay) = &mut state.overlay {
                            overlay.mode = LedMode::Static;
                        }
                    }
                    state
                })
                .collect::<Vec<_>>();
            let leds = profile
                .map(|profile| profile.leds.clone())
                .unwrap_or_default();

            targets.push(Target {
                device_id: entry.meta.id.clone(),
                zones,
                leds,
            });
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
        self.restore_software(device_id);
        let state = state.normalized();
        {
            let mut config = self.config.write();
            if let Some(profile) = config.device_mut(device_id) {
                if let Some(zone_profile) = profile.zones.get_mut(zone) {
                    zone_profile.set_state(state);
                }
            }
        }
        self.dirty.store(true, Ordering::SeqCst);
        self.refresh_engine();
    }

    pub fn set_all_zones(&self, device_id: &str, state: ZoneState) {
        self.restore_software(device_id);
        let state = state.normalized();
        {
            let mut config = self.config.write();
            if let Some(profile) = config.device_mut(device_id) {
                for zone in &mut profile.zones {
                    zone.set_state(state);
                }
            }
        }
        self.dirty.store(true, Ordering::SeqCst);
        self.refresh_engine();
    }

    /// Ranura de la vista del PC asignada a una zona (`aio`, `front_fan_1`...).
    pub fn pc_slot(&self, slot: &str) -> Option<(String, usize)> {
        self.config
            .read()
            .pc
            .target(slot)
            .map(|(device, zone)| (device.to_owned(), zone))
    }

    pub fn assign_pc_slot(&self, slot: &str, device: &str, zone: usize) {
        self.config.write().pc.assign(slot, device, zone);
        self.dirty.store(true, Ordering::SeqCst);
    }

    pub fn clear_pc_slot(&self, slot: &str) {
        self.config.write().pc.clear(slot);
        self.dirty.store(true, Ordering::SeqCst);
    }

    /// Aplica un cambio a todas las zonas de todos los dispositivos activos.
    /// Los campos `None` se dejan como estaban.
    pub fn update_all_devices(
        &self,
        color: Option<ColorRgb>,
        brightness: Option<u8>,
        mode: Option<LedMode>,
        overlay: Option<Option<OverlayState>>,
    ) {
        if color.is_none() && brightness.is_none() && mode.is_none() && overlay.is_none() {
            return;
        }

        let active: std::collections::HashSet<String> = self
            .devices
            .entries()
            .iter()
            .map(|entry| entry.meta.id.clone())
            .collect();
        let clear_leds = color.is_some() || mode.is_some() || overlay.is_some();
        let mut hardware_ids = Vec::new();

        {
            let mut config = self.config.write();
            for device in &mut config.devices {
                if !active.contains(&device.id) || !device.enabled {
                    continue;
                }
                if device.hardware_mode.take().is_some() {
                    hardware_ids.push(device.id.clone());
                }
                for zone in &mut device.zones {
                    if let Some(color) = color {
                        zone.color = color;
                    }
                    if let Some(brightness) = brightness {
                        zone.brightness = brightness.min(100);
                    }
                    if let Some(mode) = mode {
                        zone.mode = mode;
                    }
                    if let Some(overlay) = overlay {
                        zone.overlay = overlay.map(|overlay| ZoneOverlayProfile {
                            color: overlay.color,
                            opacity: overlay.opacity.min(100),
                            mode: overlay.mode,
                        });
                    }
                }
                if clear_leds {
                    device.leds.clear();
                }
            }
        }

        for id in hardware_ids {
            let _ = self.devices.set_software_mode(&id);
        }

        self.dirty.store(true, Ordering::SeqCst);
        self.refresh_engine();
    }

    /// Aplica el mismo estado completo (color, brillo y modo) a todos.
    pub fn set_all_devices(&self, state: ZoneState) {
        let state = state.normalized();
        self.update_all_devices(
            Some(state.color),
            Some(state.brightness),
            Some(state.mode),
            Some(state.overlay),
        );
    }

    /// Frame actual del dispositivo para la vista por LED: colores de zona
    /// (estáticos) más los overrides individuales.
    pub fn led_frame(&self, device_id: &str) -> Vec<ColorRgb> {
        let Some(entry) = self
            .devices
            .entries()
            .iter()
            .find(|entry| entry.meta.id == device_id)
        else {
            return Vec::new();
        };

        let config = self.config.read();
        let profile = config.device(device_id);
        let mut frame = entry.meta.frame_from_zones(&[]);

        for (zone_index, zone) in entry.meta.zones.iter().enumerate() {
            let state = profile
                .and_then(|profile| profile.zones.get(zone_index))
                .map(ZoneProfile::state)
                .unwrap_or_else(|| ZoneState::new(zone.default_color, 100, LedMode::Static));
            let color = state.color.scaled(state.brightness);
            let end = (zone.start + zone.count).min(frame.len());
            for led in zone.start..end {
                frame[led] = color;
            }
        }

        if let Some(profile) = profile {
            for (led, color) in profile.leds.iter().enumerate().take(frame.len()) {
                if let Some(color) = color {
                    let brightness = entry
                        .meta
                        .zone_for_led(led)
                        .and_then(|zone| profile.zones.get(zone))
                        .map(|zone| zone.brightness.min(100))
                        .unwrap_or(100);
                    frame[led] = color.scaled(brightness);
                }
            }
        }

        frame
    }

    /// Fija un LED concreto. El resto sigue usando el color y modo de su zona.
    pub fn set_led(&self, device_id: &str, led: usize, color: ColorRgb) {
        self.restore_software(device_id);
        let Some(entry) = self
            .devices
            .entries()
            .iter()
            .find(|entry| entry.meta.id == device_id)
        else {
            return;
        };
        let led_count = entry.meta.led_count().max(1);
        if led >= led_count {
            return;
        }

        {
            let mut config = self.config.write();
            let Some(profile) = config.device_mut(device_id) else {
                return;
            };
            if profile.leds.len() < led_count {
                profile.leds.resize(led_count, None);
            }
            profile.leds[led] = Some(color);
        }
        self.dirty.store(true, Ordering::SeqCst);
        self.refresh_engine();
    }

    pub fn clear_leds(&self, device_id: &str) {
        self.restore_software(device_id);
        {
            let mut config = self.config.write();
            if let Some(profile) = config.device_mut(device_id) {
                profile.leds.clear();
            }
        }
        self.dirty.store(true, Ordering::SeqCst);
        self.refresh_engine();
    }

    /// Fija todos los LEDs al mismo color.
    pub fn fill_leds(&self, device_id: &str, color: ColorRgb) {
        self.restore_software(device_id);
        let Some(entry) = self
            .devices
            .entries()
            .iter()
            .find(|entry| entry.meta.id == device_id)
        else {
            return;
        };
        let led_count = entry.meta.led_count().max(1);

        {
            let mut config = self.config.write();
            let Some(profile) = config.device_mut(device_id) else {
                return;
            };
            profile.leds = vec![Some(color); led_count];
        }
        self.dirty.store(true, Ordering::SeqCst);
        self.refresh_engine();
    }

    /// Aplica un frame completo de colores por LED (puente OpenRGB).
    pub fn set_led_frame(&self, device_id: &str, colors: &[ColorRgb]) {
        self.restore_software(device_id);
        let Some(entry) = self
            .devices
            .entries()
            .iter()
            .find(|entry| entry.meta.id == device_id)
        else {
            return;
        };
        let count = entry.meta.led_count().max(1);
        {
            let mut config = self.config.write();
            let Some(profile) = config.device_mut(device_id) else {
                return;
            };
            profile.leds = vec![None; count];
            for (led, color) in colors.iter().enumerate().take(count) {
                profile.leds[led] = Some(*color);
            }
        }
        self.dirty.store(true, Ordering::SeqCst);
        self.refresh_engine();
    }

    pub fn set_led_frame_by_index(&self, index: usize, colors: &[ColorRgb]) {
        let Some(id) = self
            .active_entries()
            .get(index)
            .map(|entry| entry.meta.id.clone())
        else {
            return;
        };
        self.set_led_frame(&id, colors);
    }

    pub fn set_zone_frame_by_index(&self, index: usize, zone: usize, colors: &[ColorRgb]) {
        let entries = self.active_entries();
        let Some(entry) = entries.get(index) else {
            return;
        };
        let Some(meta) = entry.meta.zones.get(zone) else {
            return;
        };
        let id = entry.meta.id.clone();
        let mut frame = self.led_frame(&id);
        for (offset, color) in colors.iter().enumerate() {
            if let Some(slot) = frame.get_mut(meta.start + offset) {
                *slot = *color;
            }
        }
        self.set_led_frame(&id, &frame);
    }

    pub fn set_single_led_by_index(&self, index: usize, led: usize, color: ColorRgb) {
        let Some(id) = self
            .active_entries()
            .get(index)
            .map(|entry| entry.meta.id.clone())
        else {
            return;
        };
        let mut frame = self.led_frame(&id);
        if let Some(slot) = frame.get_mut(led) {
            *slot = color;
            self.set_led_frame(&id, &frame);
        }
    }

    pub fn has_led_overrides(&self, device_id: &str) -> bool {
        self.config
            .read()
            .device(device_id)
            .is_some_and(|profile| profile.leds.iter().any(Option::is_some))
    }

    pub fn hardware_mode(&self, device_id: &str) -> Option<usize> {
        self.config
            .read()
            .device(device_id)
            .and_then(|profile| profile.hardware_mode)
    }

    pub fn set_hardware_mode(&self, device_id: &str, mode: Option<usize>) -> Result<(), String> {
        match mode {
            Some(index) => self
                .devices
                .set_mode(device_id, index)
                .map_err(|error| error.to_string())?,
            None => self
                .devices
                .set_software_mode(device_id)
                .map_err(|error| error.to_string())?,
        }

        {
            let mut config = self.config.write();
            if let Some(profile) = config.device_mut(device_id) {
                profile.hardware_mode = mode;
            }
        }
        self.dirty.store(true, Ordering::SeqCst);
        self.refresh_engine();
        Ok(())
    }

    pub fn save_hardware_mode(&self, device_id: &str) -> Result<(), String> {
        self.devices
            .save_mode(device_id)
            .map_err(|error| error.to_string())
    }

    /// Aplica los modos nativos guardados en la configuración.
    pub fn apply_native_modes(&self) -> Vec<String> {
        let config = self.config.read();
        let mut errors = Vec::new();

        for entry in self.devices.entries() {
            let Some(profile) = config.device(&entry.meta.id) else {
                continue;
            };
            if !profile.enabled {
                continue;
            }
            if let Some(index) = profile.hardware_mode {
                if let Err(error) = self.devices.set_mode(&entry.meta.id, index) {
                    errors.push(format!(
                        "{} no pudo activar el modo nativo: {error}",
                        entry.meta.name
                    ));
                }
            }
        }

        errors
    }

    /// Vuelve a modo software si el dispositivo estaba en un modo nativo.
    fn restore_software(&self, device_id: &str) {
        let had_hardware_mode = self
            .config
            .write()
            .device_mut(device_id)
            .and_then(|profile| profile.hardware_mode.take())
            .is_some();
        if had_hardware_mode {
            let _ = self.devices.set_software_mode(device_id);
        }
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
                if active.contains(device.id.as_str()) && device.enabled {
                    if device.hardware_mode.take().is_some() {
                        let _ = self.devices.set_software_mode(&device.id);
                    }
                    for zone in &mut device.zones {
                        zone.mode = LedMode::Off;
                    }
                    // Apagar de verdad: los overrides por LED también se van.
                    device.leds.clear();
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
        if self.mock {
            // En simulación no se escriben perfiles falsos en el archivo real.
            let mut filtered = (*config).clone();
            filtered
                .devices
                .retain(|device| !matches!(device.backend, BackendKind::Mock));
            config::save(&self.config_path, &filtered)?;
        } else {
            config::save(&self.config_path, &config)?;
        }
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
        self.sync_effect_settings();
        self.dirty.store(false, Ordering::SeqCst);
        self.refresh_engine();

        let native_errors = self.apply_native_modes();
        if let Some(first) = native_errors.first() {
            return Err(first.clone());
        }

        if !self.engine_started {
            self.apply_now()?;
        }
        Ok(())
    }

    /// Aplica el estado actual una vez, sin depender del hilo del animador.
    pub fn apply_now(&self) -> Result<(), String> {
        let mut errors = self.apply_native_modes();
        errors.extend(engine::apply_once(&self.devices, &self.targets(), 0.0));
        if let Some(first) = errors.first() {
            Err(first.clone())
        } else {
            Ok(())
        }
    }

    pub fn profile_store(&self) -> ProfileStore {
        ProfileStore::default()
    }

    pub fn list_profiles(&self) -> Result<Vec<String>, String> {
        self.profile_store().list()
    }

    pub fn save_profile(&self, name: &str) -> Result<PathBuf, String> {
        let config = self.config.read();
        self.profile_store().save(name, &config)
    }

    /// Carga un perfil, sincroniza las zonas que falten y lo aplica.
    pub fn load_profile(&self, name: &str, persist: bool) -> Result<(), String> {
        let profile = self.profile_store().load(name)?;
        {
            let mut config = self.config.write();
            profile.apply_to(&mut config);
            sync_profiles(&mut config, self.devices.entries());
        }

        let native_errors = self.apply_native_modes();

        if persist {
            self.save()?;
        } else {
            self.dirty.store(true, Ordering::SeqCst);
            self.refresh_engine();
        }

        if let Some(first) = native_errors.first() {
            return Err(first.clone());
        }

        if !self.engine_started {
            self.apply_now()?;
        }
        Ok(())
    }

    pub fn set_last_device(&self, device_id: &str) {
        self.config.write().last_device = Some(device_id.to_owned());
    }

    pub fn set_startup_prefs(&self, enabled: bool, method: StartupMethod) {
        let registered = std::env::current_exe()
            .ok()
            .map(|exe| exe.display().to_string());
        {
            let mut config = self.config.write();
            config.startup.enabled = enabled;
            config.startup.method = method;
            config.startup.configured = true;
            config.startup.registered_exe = registered;
        }
        self.dirty.store(true, Ordering::SeqCst);
    }

    /// En el primer arranque real configura el inicio automático con la tarea
    /// elevada, para que al reiniciar el equipo todo (incluida la RAM) vuelva
    /// solo. Después solo se vuelve a tocar si el `.exe` cambió de ruta.
    pub fn ensure_auto_start(&mut self) -> Result<Option<String>, String> {
        if self.mock {
            return Ok(None);
        }

        let prefs = self.config.read().startup.clone();

        if prefs.configured {
            if !prefs.enabled {
                return Ok(None);
            }

            let exe = std::env::current_exe()
                .map_err(|error| format!("no se pudo localizar el ejecutable: {error}"))?;
            let exe_text = exe.display().to_string();

            // La tarea ya apunta a este mismo ejecutable: no se ejecuta
            // schtasks ni se abre ninguna consola.
            if prefs.registered_exe.as_deref() == Some(exe_text.as_str()) {
                return Ok(None);
            }

            let message = startup::set_startup(true, prefs.method, &exe, false)?;
            self.config.write().startup.registered_exe = Some(exe_text);
            self.save()?;
            return Ok(Some(message));
        }

        // Primer arranque: tarea elevada para que la RAM arranque sola.
        let exe = std::env::current_exe()
            .map_err(|error| format!("no se pudo localizar el ejecutable: {error}"))?;
        let exe_text = exe.display().to_string();

        let message = startup::set_startup(true, StartupMethod::Task, &exe, false)?;

        {
            let mut config = self.config.write();
            config.startup.enabled = true;
            config.startup.method = StartupMethod::Task;
            config.startup.configured = true;
            config.startup.registered_exe = Some(exe_text);
        }
        self.save()?;

        Ok(Some(message))
    }

    pub fn is_dirty(&self) -> bool {
        self.dirty.load(Ordering::SeqCst)
    }

    /// Devuelve `true` una sola vez cuando cambió el hardware HID.
    pub fn take_hotplug(&self) -> bool {
        self.hotplug.swap(false, Ordering::SeqCst)
    }

    pub fn config_path(&self) -> &Path {
        &self.config_path
    }

    pub fn engine_metrics(&self) -> crate::engine::animator::EngineMetrics {
        self.animator.metrics()
    }

    pub fn device_enabled(&self, device_id: &str) -> bool {
        self.config
            .read()
            .device(device_id)
            .map(|profile| profile.enabled)
            .unwrap_or(true)
    }

    /// Paleta rápida del panel (colores válidos de `pc.palette`).
    pub fn palette(&self) -> Vec<ColorRgb> {
        self.config
            .read()
            .pc
            .palette
            .iter()
            .filter_map(|hex| ColorRgb::from_hex(hex))
            .collect()
    }

    /// Contexto de audio y ambilight del último frame del animador.
    pub fn effect_context(&self) -> EffectContext {
        self.effects.context()
    }

    /// Cambia la sensibilidad de audio y la saturación del ambilight.
    pub fn set_effects(&self, effects: EffectsConfig) {
        self.effects.set_gain(effects.audio_gain as f32 / 100.0);
        self.effects
            .set_saturation(effects.ambilight_saturation as f32 / 100.0);
        self.config.write().effects = effects;
        self.dirty.store(true, Ordering::SeqCst);
    }

    fn sync_effect_settings(&self) {
        let effects = self.config.read().effects.clone();
        self.effects.set_gain(effects.audio_gain as f32 / 100.0);
        self.effects
            .set_saturation(effects.ambilight_saturation as f32 / 100.0);
    }

    /// Pantalla LCD CP3 detectada, si sigue conectada.
    pub fn aio_display_info(&self) -> Option<AioDisplayInfo> {
        self.aio_display.read().clone()
    }

    /// Vuelve a buscar la pantalla de la AIO (por si se conectó después).
    pub fn rescan_aio_display(&self) -> Option<AioDisplayInfo> {
        let found = aio_display::discover();
        *self.aio_display.write() = found.clone();
        found
    }

    /// Guarda los ajustes del LCD en memoria; el guardado automático los
    /// escribe en `config.json`.
    pub fn set_aio_settings(&self, settings: AioDisplayConfig) {
        self.config.write().aio_display = settings;
        self.dirty.store(true, Ordering::SeqCst);
    }

    /// Añade un color al principio de la paleta, sin duplicados y con 7 slots.
    pub fn add_palette_color(&self, color: ColorRgb) {
        let hex = color.to_hex();
        {
            let mut config = self.config.write();
            if config.pc.palette.is_empty() {
                config.pc.palette = crate::config::schema::DEFAULT_PALETTE
                    .iter()
                    .map(|value| (*value).to_owned())
                    .collect();
            }
            config
                .pc
                .palette
                .retain(|existing| !existing.eq_ignore_ascii_case(&hex));
            config.pc.palette.insert(0, hex);
            config.pc.palette.truncate(7);
        }
        self.dirty.store(true, Ordering::SeqCst);
    }

    /// Dispositivos que rgb-lite controla ahora mismo (omite `enabled: false`).
    pub fn active_entries(&self) -> Vec<&DeviceEntry> {
        let config = self.config.read();
        self.devices
            .entries()
            .iter()
            .filter(|entry| {
                config
                    .device(&entry.meta.id)
                    .map(|profile| profile.enabled)
                    .unwrap_or(true)
            })
            .collect()
    }

    /// Activa o desactiva un dispositivo sin reiniciar. Desactivarlo detiene
    /// cualquier escritura del motor; útil si usa su propio software.
    pub fn set_device_enabled(&self, device_id: &str, enabled: bool) {
        {
            let mut config = self.config.write();
            let Some(profile) = config.device_mut(device_id) else {
                return;
            };
            profile.enabled = enabled;
        }
        self.dirty.store(true, Ordering::SeqCst);
        self.refresh_engine();
    }

    /// Arranca la automatización y pone en marcha los servicios TCP que estén
    /// habilitados. Idempotente. Usa referencias débiles: los hilos no impiden
    /// cerrar la app.
    pub fn start_services(self: &Arc<Self>) {
        if !self.services_started.swap(true, Ordering::SeqCst) {
            crate::automation::start(Arc::downgrade(self), self.automation_stop.clone());
        }
        for warning in self.sync_services() {
            tracing::warn!("{warning}");
        }
    }

    /// Sincroniza API local y puente OpenRGB con la configuración actual sin
    /// reiniciar la aplicación. Arranca, detiene o reinicia en caliente solo lo
    /// que haya cambiado (incluido el puerto). Devuelve avisos para la UI.
    pub fn sync_services(self: &Arc<Self>) -> Vec<String> {
        let (api_enabled, api_port, bridge_enabled, bridge_port) = {
            let config = self.config.read();
            (
                config.api.enabled,
                config.api.port,
                config.openrgb.enabled,
                config.openrgb.port,
            )
        };
        let mut warnings = Vec::new();

        {
            let mut slot = self.api_service.lock();
            let restart = match slot.as_ref() {
                Some(service) => !api_enabled || service.requested_port != api_port,
                None => api_enabled,
            };
            if restart {
                stop_service(&mut slot);
                if api_enabled {
                    let stop = Arc::new(AtomicBool::new(false));
                    match crate::api::start(Arc::downgrade(self), stop.clone(), api_port) {
                        Ok((actual_port, handle)) => {
                            tracing::info!(port = actual_port, "API local activa");
                            *slot = Some(ServiceHandle {
                                requested_port: api_port,
                                actual_port,
                                stop,
                                handle,
                            });
                        }
                        Err(error) => {
                            tracing::warn!(%error, "no se pudo activar la API local");
                            warnings.push(error);
                        }
                    }
                } else {
                    tracing::info!("API local detenida");
                }
            }
        }

        {
            let mut slot = self.openrgb_service.lock();
            let restart = match slot.as_ref() {
                Some(service) => !bridge_enabled || service.requested_port != bridge_port,
                None => bridge_enabled,
            };
            if restart {
                stop_service(&mut slot);
                if bridge_enabled {
                    let stop = Arc::new(AtomicBool::new(false));
                    match crate::openrgb::start(Arc::downgrade(self), stop.clone(), bridge_port) {
                        Ok((actual_port, handle)) => {
                            tracing::info!(port = actual_port, "puente OpenRGB activo");
                            *slot = Some(ServiceHandle {
                                requested_port: bridge_port,
                                actual_port,
                                stop,
                                handle,
                            });
                        }
                        Err(error) => {
                            tracing::warn!(%error, "no se pudo activar el puente OpenRGB");
                            warnings.push(error);
                        }
                    }
                } else {
                    tracing::info!("puente OpenRGB detenido");
                }
            }
        }

        warnings
    }

    /// Puerto real de la API local, si está escuchando.
    pub fn api_running(&self) -> Option<u16> {
        self.api_service
            .lock()
            .as_ref()
            .map(|service| service.actual_port)
    }

    /// Puerto real del puente OpenRGB, si está escuchando.
    pub fn openrgb_running(&self) -> Option<u16> {
        self.openrgb_service
            .lock()
            .as_ref()
            .map(|service| service.actual_port)
    }

    pub fn restore_on_exit(&self) -> bool {
        self.restore_on_exit.load(Ordering::SeqCst)
    }

    pub fn set_restore_on_exit(&self, enabled: bool) {
        self.restore_on_exit.store(enabled, Ordering::SeqCst);
        self.config.write().restore_on_exit = enabled;
        self.dirty.store(true, Ordering::SeqCst);
    }

    /// Devuelve cada zona al estado que tenía al arrancar la aplicación.
    pub fn restore_initial(&self) {
        let snapshot = self.initial.clone();
        {
            let mut config = self.config.write();
            for (device, zone, state) in &snapshot {
                if let Some(profile) = config.device_mut(device) {
                    if let Some(zone_profile) = profile.zones.get_mut(*zone) {
                        zone_profile.set_state(*state);
                    }
                }
            }
        }
        self.dirty.store(true, Ordering::SeqCst);
        self.refresh_engine();
    }

    /// Sustituye la configuración completa (usado por deshacer/rehacer).
    pub fn replace_config(&self, mut config: AppConfig) {
        config.normalize();
        *self.config.write() = config;
        self.sync_effect_settings();
        self.dirty.store(true, Ordering::SeqCst);
        self.refresh_engine();
    }

    pub fn shutdown(&mut self) {
        self.automation_stop.store(true, Ordering::SeqCst);
        stop_service(self.api_service.get_mut());
        stop_service(self.openrgb_service.get_mut());
        self.hotplug_stop.store(true, Ordering::SeqCst);
        if let Some(handle) = self.hotplug_handle.take() {
            let _ = handle.join();
        }
        if self.restore_on_exit() {
            self.restore_initial();
            // Deja que el motor escriba el frame restaurado antes de parar.
            std::thread::sleep(Duration::from_millis(80));
        }
        self.animator.stop();
        tracing::info!("handoff: motor detenido y estado final aplicado");
    }
}

fn snapshot_states(config: &AppConfig) -> Vec<(String, usize, ZoneState)> {
    config
        .devices
        .iter()
        .flat_map(|device| {
            device
                .zones
                .iter()
                .enumerate()
                .map(move |(zone, profile)| (device.id.clone(), zone, profile.state()))
        })
        .collect()
}

fn start_hotplug_monitor(flag: Arc<AtomicBool>, stop: Arc<AtomicBool>) -> Option<JoinHandle<()>> {
    std::thread::Builder::new()
        .name("rgb-hotplug".to_owned())
        .spawn(move || {
            let Some(initial) = crate::hal::hotplug::hid_fingerprint() else {
                return;
            };

            loop {
                // Dormimos en tramos de 1 s para poder salir rápido.
                for _ in 0..15 {
                    if stop.load(Ordering::SeqCst) {
                        return;
                    }
                    std::thread::sleep(Duration::from_secs(1));
                }

                let Some(current) = crate::hal::hotplug::hid_fingerprint() else {
                    continue;
                };
                if current != initial {
                    flag.store(true, Ordering::SeqCst);
                    tracing::info!("cambio de hardware HID detectado");
                    return;
                }
            }
        })
        .ok()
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

fn sync_profiles(config: &mut AppConfig, entries: &[DeviceEntry]) -> bool {
    let mut changed = false;

    for entry in entries {
        if config.device(&entry.meta.id).is_none() {
            let backend = match entry.meta.backend {
                Backend::Mock => BackendKind::Mock,
                Backend::EneDram => BackendKind::EneDram,
                Backend::EneMobo => BackendKind::EneMobo,
                Backend::EneGpu => BackendKind::EneGpu,
                Backend::Ite9Gpu => BackendKind::Ite9Gpu,
                Backend::MsiMystic => BackendKind::MsiMystic,
                Backend::SteelSeries => BackendKind::SteelSeries,
                // En modo real el perfil siempre existe; si no, no se inventa
                // hardware que no sabemos abrir.
                _ => BackendKind::Mock,
            };

            // Si el mismo modelo de GPU cambia de controlador (ENE <-> ITE9),
            // hereda colores y overrides del perfil anterior.
            let previous = if matches!(entry.meta.backend, Backend::EneGpu | Backend::Ite9Gpu) {
                config
                    .devices
                    .iter()
                    .position(|profile| {
                        profile.name == entry.meta.name
                            && matches!(profile.backend, BackendKind::EneGpu | BackendKind::Ite9Gpu)
                    })
                    .map(|index| config.devices.remove(index))
            } else {
                None
            };

            let mut zones = previous
                .as_ref()
                .map(|profile| profile.zones.clone())
                .unwrap_or_default();
            while zones.len() < entry.meta.zones.len() {
                let meta = &entry.meta.zones[zones.len()];
                zones.push(ZoneProfile {
                    name: meta.name.clone(),
                    color: meta.default_color,
                    brightness: 100,
                    mode: LedMode::Static,
                    overlay: None,
                });
            }
            zones.truncate(entry.meta.zones.len());

            config.devices.push(DeviceProfile {
                id: entry.meta.id.clone(),
                name: entry.meta.name.clone(),
                enabled: true,
                backend,
                zones,
                leds: previous
                    .as_ref()
                    .map(|profile| profile.leds.clone())
                    .unwrap_or_default(),
                hardware_mode: previous.as_ref().and_then(|profile| profile.hardware_mode),
            });
            changed = true;
        }

        if let Some(profile) = config.device_mut(&entry.meta.id) {
            while profile.zones.len() < entry.meta.zones.len() {
                let meta = &entry.meta.zones[profile.zones.len()];
                profile.zones.push(ZoneProfile {
                    name: meta.name.clone(),
                    color: meta.default_color,
                    brightness: 100,
                    mode: LedMode::Static,
                    overlay: None,
                });
                changed = true;
            }
        }
    }

    changed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn los_dispositivos_omitidos_no_entran_en_el_motor() {
        let core = Core::bootstrap(true, false);
        let id = core.devices.entries()[0].meta.id.clone();

        core.set_device_enabled(&id, false);
        assert!(!core.targets().iter().any(|target| target.device_id == id));
        assert!(core
            .active_entries()
            .iter()
            .all(|entry| entry.meta.id != id));

        core.set_device_enabled(&id, true);
        assert!(core.targets().iter().any(|target| target.device_id == id));
    }

    #[test]
    fn la_paleta_inserta_al_principio_y_no_duplica() {
        let core = Core::bootstrap(true, false);
        let color = ColorRgb::new(18, 52, 86);
        core.add_palette_color(color);
        assert_eq!(core.palette().first(), Some(&color));
        assert_eq!(core.palette().len(), 7);

        core.add_palette_color(color);
        assert_eq!(
            core.palette()
                .iter()
                .filter(|value| **value == color)
                .count(),
            1
        );
    }

    #[test]
    fn los_servicios_se_activan_y_desactivan_en_caliente() {
        let core = Arc::new(Core::bootstrap(true, false));
        {
            let mut config = core.config.write();
            config.api.enabled = true;
            config.api.port = 0;
            config.openrgb.enabled = true;
            config.openrgb.port = 0;
        }
        let warnings = core.sync_services();
        assert!(warnings.is_empty(), "{warnings:?}");
        assert!(core.api_running().is_some());
        assert!(core.openrgb_running().is_some());

        {
            let mut config = core.config.write();
            config.api.enabled = false;
            config.openrgb.enabled = false;
        }
        assert!(core.sync_services().is_empty());
        assert!(core.api_running().is_none());
        assert!(core.openrgb_running().is_none());
    }
}
