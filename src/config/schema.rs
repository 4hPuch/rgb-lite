//! Esquema serializable de `config.json`.
//!
//! El archivo vive junto al ejecutable. No se usa AppData ni el registro para
//! los datos de iluminación.

use serde::{Deserialize, Serialize};

pub use crate::hal::{ColorRgb, LedMode};

pub const CONFIG_VERSION: u32 = 3;

/// Paleta inicial del panel. Al añadir un color personalizado se inserta al
/// principio y se conservan los siete últimos.
pub const DEFAULT_PALETTE: [&str; 7] = [
    "#00E5FF", "#FF3B30", "#34C759", "#0A84FF", "#BF5AF2", "#FF9500", "#FFFFFF",
];

fn default_version() -> u32 {
    CONFIG_VERSION
}

fn default_interval() -> u64 {
    30
}

fn default_brightness() -> u8 {
    100
}

fn default_true() -> bool {
    true
}

/// Descripción del hardware de un perfil.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum BackendKind {
    /// Solo tiene efecto con `--mock`.
    Mock,
    Hid {
        vid: u16,
        pid: u16,
        #[serde(default)]
        report_id: u8,
    },
    Smbus {
        bus: u8,
        address: u8,
    },
    /// RAM DDR5 con controlador ENE detectada automáticamente.
    EneDram,
    /// GPU con controlador ENE detectada automáticamente.
    EneGpu,
    /// GPU con controlador ITE9 detectada automáticamente.
    Ite9Gpu,
    /// Placa MSI Mystic Light detectada automáticamente.
    MsiMystic,
    /// Placa ASUS Aura con controlador ENE detectada automáticamente.
    EneMobo,
    /// Teclado SteelSeries detectado automáticamente.
    SteelSeries,
    /// Perfil de una versión anterior con un backend que ya no existe.
    #[serde(other)]
    Legacy,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StartupMethod {
    /// HKCU\Software\Microsoft\Windows\CurrentVersion\Run (sin administrador).
    #[default]
    Run,
    /// Tarea programada elevada, creada una vez con UAC.
    Task,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StartupPrefs {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub method: StartupMethod,
    /// `true` cuando el usuario ya eligió (o rgb-lite configuró el arranque
    /// automático en el primer arranque). Evita reactivarlo si lo desactivó.
    #[serde(default)]
    pub configured: bool,
    /// Ruta del `.exe` que quedó registrada en la tarea o en la clave Run.
    /// Solo se vuelve a llamar a `schtasks` si el ejecutable se movió.
    #[serde(default)]
    pub registered_exe: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ZoneProfile {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub color: ColorRgb,
    #[serde(default = "default_brightness")]
    pub brightness: u8,
    #[serde(default)]
    pub mode: LedMode,
    /// Capa opcional que se suma al efecto base.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub overlay: Option<ZoneOverlayProfile>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ZoneOverlayProfile {
    #[serde(default)]
    pub color: ColorRgb,
    #[serde(default = "default_brightness")]
    pub opacity: u8,
    #[serde(default)]
    pub mode: LedMode,
}

impl ZoneProfile {
    pub fn state(&self) -> crate::hal::ZoneState {
        let mut state = crate::hal::ZoneState::new(self.color, self.brightness.min(100), self.mode);
        state.overlay = self.overlay.as_ref().map(|overlay| {
            crate::hal::OverlayState::new(overlay.color, overlay.opacity.min(100), overlay.mode)
        });
        state
    }

    pub fn set_state(&mut self, state: crate::hal::ZoneState) {
        self.color = state.color;
        self.brightness = state.brightness.min(100);
        self.mode = state.mode;
        self.overlay = state.overlay.map(|overlay| ZoneOverlayProfile {
            color: overlay.color,
            opacity: overlay.opacity.min(100),
            mode: overlay.mode,
        });
    }
}

/// Asignación de los componentes de la vista del PC a zonas reales.
/// Las ranuras de RAM, GPU y teclado se detectan solas; el AIO y los
/// ventiladores se asignan a mano porque el hardware no dice qué hay
/// conectado a cada header.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PcConfig {
    #[serde(default)]
    pub slots: Vec<PcSlotProfile>,
    /// Velocidad de las animaciones (0-100).
    #[serde(default = "default_speed")]
    pub speed: u8,
    /// Último color personalizado elegido en el selector (`#RRGGBB`).
    #[serde(default)]
    pub custom_color: Option<String>,
    /// Paleta rápida del panel. Los colores nuevos se insertan al principio.
    #[serde(default)]
    pub palette: Vec<String>,
}

fn default_speed() -> u8 {
    55
}

impl Default for PcConfig {
    fn default() -> Self {
        Self {
            slots: Vec::new(),
            speed: default_speed(),
            custom_color: None,
            palette: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PcSlotProfile {
    /// `aio`, `front_fan_1`, `front_fan_2` o `rear_fan`.
    pub slot: String,
    pub device: String,
    #[serde(default)]
    pub zone: usize,
}

impl PcConfig {
    pub fn target(&self, slot: &str) -> Option<(&str, usize)> {
        self.slots
            .iter()
            .find(|entry| entry.slot == slot)
            .map(|entry| (entry.device.as_str(), entry.zone))
    }

    pub fn assign(&mut self, slot: &str, device: &str, zone: usize) {
        self.clear(slot);
        self.slots.push(PcSlotProfile {
            slot: slot.to_owned(),
            device: device.to_owned(),
            zone,
        });
    }

    pub fn clear(&mut self, slot: &str) {
        self.slots.retain(|entry| entry.slot != slot);
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceProfile {
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    pub backend: BackendKind,
    #[serde(default)]
    pub zones: Vec<ZoneProfile>,
    /// Colores individuales por LED. `None` deja que el LED siga el color de
    /// su zona; `Some` lo fija y tiene prioridad.
    #[serde(default)]
    pub leds: Vec<Option<ColorRgb>>,
    /// Índice del modo nativo del firmware activo. `None` = control por software.
    #[serde(default)]
    pub hardware_mode: Option<usize>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppConfig {
    #[serde(default = "default_version")]
    pub version: u32,
    #[serde(default = "default_interval")]
    pub min_write_interval_ms: u64,
    #[serde(default)]
    pub startup: StartupPrefs,
    #[serde(default)]
    pub last_device: Option<String>,
    #[serde(default)]
    pub active_profile: Option<String>,
    #[serde(default)]
    pub pc: PcConfig,
    #[serde(default)]
    pub devices: Vec<DeviceProfile>,
    #[serde(default)]
    pub automation: AutomationConfig,
    #[serde(default)]
    pub api: ApiConfig,
    #[serde(default)]
    pub openrgb: OpenRgbConfig,
    #[serde(default)]
    pub effects: EffectsConfig,
    #[serde(default)]
    pub aio_display: AioDisplayConfig,
    /// Al cerrar, devuelve cada zona al estado que tenía al arrancar.
    #[serde(default)]
    pub restore_on_exit: bool,
    /// Marca interna: el archivo en disco venía de una versión anterior.
    #[serde(skip)]
    pub needs_migration: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AutomationConfig {
    /// Activa el cambio automático de escena por aplicación o inactividad.
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub scenes: Vec<SceneConfig>,
    /// Escena cuando no coincide ninguna aplicación.
    #[serde(default)]
    pub fallback_scene: Option<String>,
    /// Escena tras `idle_after_secs` sin teclado/ratón.
    #[serde(default)]
    pub idle_scene: Option<String>,
    #[serde(default = "default_idle_after")]
    pub idle_after_secs: u64,
}

impl Default for AutomationConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            scenes: Vec::new(),
            fallback_scene: None,
            idle_scene: None,
            idle_after_secs: default_idle_after(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SceneConfig {
    /// Nombre del perfil en `profiles/<name>.json`.
    pub name: String,
    /// Procesos (sin `.exe` o con él) que activan la escena.
    #[serde(default)]
    pub apps: Vec<String>,
    /// Atajo mostrado en la UI, por ejemplo `Ctrl+1`.
    #[serde(default)]
    pub hotkey: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApiConfig {
    /// Servidor JSON local en 127.0.0.1 (desactivado por defecto).
    #[serde(default)]
    pub enabled: bool,
    #[serde(default = "default_api_port")]
    pub port: u16,
    /// Si se define, las peticiones deben incluir `"token"`.
    #[serde(default)]
    pub token: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenRgbConfig {
    /// Puente SDK compatible con OpenRGB (desactivado por defecto).
    #[serde(default)]
    pub enabled: bool,
    #[serde(default = "default_openrgb_port")]
    pub port: u16,
}

/// Ajustes globales de los efectos v2 (audio reactivo y ambilight).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EffectsConfig {
    /// Sensibilidad del audio en porcentaje (10-300).
    #[serde(default = "default_audio_gain")]
    pub audio_gain: u16,
    /// Saturación aplicada a los colores de pantalla (0-200).
    #[serde(default = "default_ambilight_saturation")]
    pub ambilight_saturation: u8,
}

fn default_audio_gain() -> u16 {
    100
}

fn default_ambilight_saturation() -> u8 {
    130
}

impl Default for EffectsConfig {
    fn default() -> Self {
        Self {
            audio_gain: default_audio_gain(),
            ambilight_saturation: default_ambilight_saturation(),
        }
    }
}

/// Ajustes del LCD de la AIO CPS/PCCOOLER DS360.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AioDisplayConfig {
    #[serde(default = "default_brightness")]
    pub brightness: u8,
    #[serde(default)]
    pub rotation: u16,
    #[serde(default)]
    pub fit: AioFit,
    /// Desplazamiento del encuadre en píxeles del LCD (positivo = derecha/abajo).
    #[serde(default)]
    pub offset_x: i16,
    #[serde(default)]
    pub offset_y: i16,
    /// Superposición de temperaturas CPU/GPU.
    #[serde(default)]
    pub temperatures: TemperatureOverlayConfig,
    /// Última imagen elegida (ruta absoluta o relativa al ejecutable).
    #[serde(default)]
    pub last_image: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TemperatureLayout {
    /// CPU arriba, GPU debajo.
    #[default]
    Stacked,
    /// CPU y GPU en la misma línea.
    SideBySide,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TemperatureOverlayConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default = "default_temperature_x")]
    pub x: i16,
    #[serde(default = "default_temperature_y")]
    pub y: i16,
    #[serde(default = "default_temperature_size")]
    pub size: u16,
    #[serde(default)]
    pub rotation: u16,
    #[serde(default)]
    pub layout: TemperatureLayout,
    /// Reenvía la imagen con temperaturas actualizadas cada N segundos.
    /// 0 desactiva la actualización automática.
    #[serde(default = "default_temperature_refresh")]
    pub auto_refresh_secs: u16,
}

fn default_temperature_refresh() -> u16 {
    2
}

fn default_temperature_x() -> i16 {
    10
}

fn default_temperature_y() -> i16 {
    10
}

fn default_temperature_size() -> u16 {
    16
}

impl Default for TemperatureOverlayConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            x: default_temperature_x(),
            y: default_temperature_y(),
            size: default_temperature_size(),
            rotation: 0,
            layout: TemperatureLayout::Stacked,
            auto_refresh_secs: default_temperature_refresh(),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AioFit {
    /// Imagen completa con bandas.
    Fit,
    /// Rellena la pantalla y recorta.
    #[default]
    Fill,
    /// Estira sin mantener proporción.
    Stretch,
}

impl Default for AioDisplayConfig {
    fn default() -> Self {
        Self {
            brightness: default_brightness(),
            rotation: 0,
            fit: AioFit::default(),
            offset_x: 0,
            offset_y: 0,
            temperatures: TemperatureOverlayConfig::default(),
            last_image: None,
        }
    }
}

fn default_idle_after() -> u64 {
    300
}

impl Default for ApiConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            port: default_api_port(),
            token: None,
        }
    }
}

fn default_api_port() -> u16 {
    6743
}

fn default_openrgb_port() -> u16 {
    6742
}

impl Default for OpenRgbConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            port: default_openrgb_port(),
        }
    }
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            version: CONFIG_VERSION,
            min_write_interval_ms: default_interval(),
            startup: StartupPrefs::default(),
            last_device: None,
            active_profile: None,
            pc: PcConfig::default(),
            devices: Vec::new(),
            automation: AutomationConfig::default(),
            api: ApiConfig::default(),
            openrgb: OpenRgbConfig::default(),
            effects: EffectsConfig::default(),
            aio_display: AioDisplayConfig::default(),
            restore_on_exit: false,
            needs_migration: false,
        }
    }
}

impl AppConfig {
    pub fn normalize(&mut self) {
        // Migración v1 -> v2: los campos nuevos son opcionales, así que basta
        // con actualizar la versión y sanear los valores existentes.
        self.version = CONFIG_VERSION;
        self.min_write_interval_ms = self.min_write_interval_ms.clamp(5, 500);
        self.effects.audio_gain = self.effects.audio_gain.clamp(10, 300);
        self.effects.ambilight_saturation = self.effects.ambilight_saturation.min(200);
        self.aio_display.brightness = self.aio_display.brightness.min(100);
        self.aio_display.offset_x = self.aio_display.offset_x.clamp(-240, 240);
        self.aio_display.offset_y = self.aio_display.offset_y.clamp(-320, 320);
        let temperatures = &mut self.aio_display.temperatures;
        temperatures.x = temperatures.x.clamp(0, 240);
        temperatures.y = temperatures.y.clamp(0, 320);
        temperatures.size = temperatures.size.clamp(8, 48);
        temperatures.auto_refresh_secs = temperatures.auto_refresh_secs.min(60);
        if !matches!(temperatures.rotation, 0 | 90 | 180 | 270) {
            temperatures.rotation = 0;
        }
        if !matches!(self.aio_display.rotation, 0 | 90 | 180 | 270) {
            self.aio_display.rotation = 0;
        }
        for device in &mut self.devices {
            for zone in &mut device.zones {
                zone.brightness = zone.brightness.min(100);
                if let Some(overlay) = &mut zone.overlay {
                    overlay.opacity = overlay.opacity.min(100);
                }
            }
        }
    }

    pub fn device(&self, id: &str) -> Option<&DeviceProfile> {
        self.devices.iter().find(|device| device.id == id)
    }

    pub fn device_mut(&mut self, id: &str) -> Option<&mut DeviceProfile> {
        self.devices.iter_mut().find(|device| device.id == id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_roundtrip() {
        let config = AppConfig {
            min_write_interval_ms: 40,
            devices: vec![DeviceProfile {
                id: "demo".to_owned(),
                name: "Demo".to_owned(),
                enabled: true,
                backend: BackendKind::Hid {
                    vid: 0x1234,
                    pid: 0x5678,
                    report_id: 0,
                },
                zones: vec![ZoneProfile {
                    name: "Canal 1".to_owned(),
                    color: ColorRgb::from_hex("#FF4D00").unwrap(),
                    brightness: 70,
                    mode: LedMode::Breathing,
                    overlay: Some(ZoneOverlayProfile {
                        color: ColorRgb::new(0, 0, 255),
                        opacity: 40,
                        mode: LedMode::AudioPulse,
                    }),
                }],
                leds: Vec::new(),
                hardware_mode: None,
            }],
            ..AppConfig::default()
        };

        let json = serde_json::to_string_pretty(&config).unwrap();
        let parsed: AppConfig = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed, config);
        assert!(json.contains("\"#FF4D00\""));
        assert!(json.contains("\"breathing\""));
        assert!(json.contains("\"overlay\""));
        assert!(json.contains("\"audio_pulse\""));
    }

    #[test]
    fn intervalos_fuera_de_rango_se_normalizan() {
        let mut config = AppConfig {
            min_write_interval_ms: 2,
            ..AppConfig::default()
        };
        config.normalize();
        assert_eq!(config.min_write_interval_ms, 5);
    }

    #[test]
    fn perfiles_antiguos_o_desconocidos_se_ignoran() {
        let json = r#"{
            "version": 1,
            "openrgb": { "enabled": true, "port": 6742 },
            "devices": [
                { "id": "viejo", "backend": { "kind": "openrgb", "index": 0 }, "zones": [] },
                { "id": "raro", "backend": { "kind": "inventado", "x": 1 }, "zones": [] }
            ]
        }"#;

        let config: AppConfig = serde_json::from_str(json).unwrap();
        assert_eq!(config.devices.len(), 2);
        assert!(matches!(config.devices[0].backend, BackendKind::Legacy));
        assert!(matches!(config.devices[1].backend, BackendKind::Legacy));
    }

    #[test]
    fn migra_versiones_antiguas_y_deja_pc_vacio() {
        let json = r#"{ "version": 2, "devices": [] }"#;
        let mut config: AppConfig = serde_json::from_str(json).unwrap();
        assert_eq!(config.version, 2);
        config.normalize();
        assert_eq!(config.version, CONFIG_VERSION);
        assert_eq!(config.active_profile, None);
        assert!(config.pc.slots.is_empty());
    }

    #[test]
    fn asigna_y_limpia_ranuras_del_pc() {
        let mut pc = PcConfig::default();
        pc.assign("aio", "msi-mystic", 2);
        assert_eq!(pc.target("aio"), Some(("msi-mystic", 2)));

        pc.assign("aio", "otro", 1);
        assert_eq!(pc.slots.len(), 1);
        assert_eq!(pc.target("aio"), Some(("otro", 1)));

        pc.assign("rear_fan", "msi-mystic", 3);
        assert_eq!(pc.slots.len(), 2);

        pc.clear("aio");
        assert_eq!(pc.target("aio"), None);
        assert_eq!(pc.target("rear_fan"), Some(("msi-mystic", 3)));
    }
}
