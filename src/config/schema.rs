//! Esquema serializable de `config.json`.
//!
//! El archivo vive junto al ejecutable. No se usa AppData ni el registro para
//! los datos de iluminación.

use serde::{Deserialize, Serialize};

pub use crate::hal::{ColorRgb, LedMode};

pub const CONFIG_VERSION: u32 = 1;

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

fn default_openrgb_host() -> String {
    "127.0.0.1".to_owned()
}

fn default_openrgb_port() -> u16 {
    6742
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
    /// Descubierto en tiempo de ejecución mediante OpenRGB.
    OpenRgb,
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
}

impl ZoneProfile {
    pub fn state(&self) -> crate::hal::ZoneState {
        crate::hal::ZoneState::new(self.color, self.brightness.min(100), self.mode)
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
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenRgbPrefs {
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default = "default_true")]
    pub auto_start: bool,
    #[serde(default = "default_openrgb_host")]
    pub host: String,
    #[serde(default = "default_openrgb_port")]
    pub port: u16,
    /// Ruta a OpenRGB.exe; si está vacía se buscan las ubicaciones habituales.
    #[serde(default)]
    pub exe_path: Option<String>,
}

impl Default for OpenRgbPrefs {
    fn default() -> Self {
        Self {
            enabled: true,
            auto_start: true,
            host: default_openrgb_host(),
            port: default_openrgb_port(),
            exe_path: None,
        }
    }
}

impl OpenRgbPrefs {
    pub fn address(&self) -> String {
        format!("{}:{}", self.host, self.port)
    }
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
    pub openrgb: OpenRgbPrefs,
    #[serde(default)]
    pub last_device: Option<String>,
    #[serde(default)]
    pub devices: Vec<DeviceProfile>,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            version: CONFIG_VERSION,
            min_write_interval_ms: default_interval(),
            startup: StartupPrefs::default(),
            openrgb: OpenRgbPrefs::default(),
            last_device: None,
            devices: Vec::new(),
        }
    }
}

impl AppConfig {
    pub fn normalize(&mut self) {
        self.min_write_interval_ms = self.min_write_interval_ms.clamp(5, 500);
        for device in &mut self.devices {
            for zone in &mut device.zones {
                zone.brightness = zone.brightness.min(100);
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
                }],
            }],
            ..AppConfig::default()
        };

        let json = serde_json::to_string_pretty(&config).unwrap();
        let parsed: AppConfig = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed, config);
        assert!(json.contains("\"#FF4D00\""));
        assert!(json.contains("\"breathing\""));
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
}
