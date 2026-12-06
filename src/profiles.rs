//! Perfiles portátiles en `profiles/*.json`.
//!
//! Un perfil guarda el estado de los dispositivos (colores, brillo y modo por
//! zona) y el último dispositivo seleccionado. No guarda preferencias de
//! arranque ni datos del sistema: eso vive en `config.json`.

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::config::schema::{AppConfig, DeviceProfile};

pub const PROFILE_VERSION: u32 = 1;

fn default_version() -> u32 {
    PROFILE_VERSION
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProfileFile {
    #[serde(default = "default_version")]
    pub version: u32,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub devices: Vec<DeviceProfile>,
    #[serde(default)]
    pub last_device: Option<String>,
}

impl ProfileFile {
    pub fn from_config(name: &str, config: &AppConfig) -> Self {
        Self {
            version: PROFILE_VERSION,
            name: name.to_owned(),
            devices: config.devices.clone(),
            last_device: config.last_device.clone(),
        }
    }

    pub fn apply_to(&self, config: &mut AppConfig) {
        config.devices = self.devices.clone();
        config.last_device = self.last_device.clone();
        config.active_profile = Some(self.name.clone());
        config.normalize();
    }
}

/// Almacén de perfiles. Por defecto vive en `./profiles` junto al `.exe`.
#[derive(Clone, Debug)]
pub struct ProfileStore {
    dir: PathBuf,
}

impl Default for ProfileStore {
    fn default() -> Self {
        Self::new(crate::config::profiles_dir())
    }
}

impl ProfileStore {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn list(&self) -> Result<Vec<String>, String> {
        if !self.dir.exists() {
            return Ok(Vec::new());
        }

        let mut names = fs::read_dir(&self.dir)
            .map_err(|error| format!("no se pudo leer {}: {error}", self.dir.display()))?
            .filter_map(Result::ok)
            .filter(|entry| {
                entry
                    .path()
                    .extension()
                    .is_some_and(|extension| extension.eq_ignore_ascii_case("json"))
            })
            .filter_map(|entry| {
                entry
                    .path()
                    .file_stem()
                    .map(|stem| stem.to_string_lossy().into_owned())
            })
            .collect::<Vec<_>>();
        names.sort();
        Ok(names)
    }

    pub fn save(&self, name: &str, config: &AppConfig) -> Result<PathBuf, String> {
        let safe = sanitize_name(name);
        if safe.is_empty() {
            return Err("el nombre del perfil no es válido".to_owned());
        }

        fs::create_dir_all(&self.dir)
            .map_err(|error| format!("no se pudo crear {}: {error}", self.dir.display()))?;

        let profile = ProfileFile::from_config(&safe, config);
        let text = serde_json::to_string_pretty(&profile)
            .map_err(|error| format!("no se pudo serializar el perfil: {error}"))?;

        let path = self.dir.join(format!("{safe}.json"));
        let temp = self.dir.join(format!("{safe}.json.tmp"));
        fs::write(&temp, text)
            .map_err(|error| format!("no se pudo escribir {}: {error}", temp.display()))?;

        if let Err(error) = fs::rename(&temp, &path) {
            let _ = fs::remove_file(&temp);
            return Err(format!("no se pudo reemplazar {}: {error}", path.display()));
        }

        Ok(path)
    }

    pub fn load(&self, name: &str) -> Result<ProfileFile, String> {
        let path = self.path_for(name);
        let text = fs::read_to_string(&path)
            .map_err(|error| format!("no se pudo leer el perfil {}: {error}", path.display()))?;
        let profile: ProfileFile = serde_json::from_str(text.trim_start_matches('\u{feff}'))
            .map_err(|error| format!("perfil inválido {}: {error}", path.display()))?;

        if profile.version > PROFILE_VERSION {
            return Err(format!(
                "el perfil {} usa una versión más nueva ({})",
                path.display(),
                profile.version
            ));
        }

        Ok(profile)
    }

    pub fn delete(&self, name: &str) -> Result<(), String> {
        let path = self.path_for(name);
        if !path.exists() {
            return Err(format!("el perfil {} no existe", path.display()));
        }
        fs::remove_file(&path)
            .map_err(|error| format!("no se pudo borrar {}: {error}", path.display()))
    }

    pub fn path_for(&self, name: &str) -> PathBuf {
        self.dir.join(format!("{}.json", sanitize_name(name)))
    }
}

/// Nombre seguro para el sistema de archivos, sin rutas ni caracteres raros.
pub fn sanitize_name(name: &str) -> String {
    let mut safe = String::with_capacity(name.len());
    for character in name.trim().chars() {
        let invalid = matches!(
            character,
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' | '\0'
        );
        if invalid || character.is_control() {
            safe.push('_');
        } else {
            safe.push(character);
        }
    }

    let safe = safe.trim().trim_matches('.').trim().to_owned();
    let mut safe = safe.chars().take(48).collect::<String>();
    if safe.is_empty() {
        safe = "perfil".to_owned();
    }
    safe
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::schema::{BackendKind, ZoneProfile};
    use crate::hal::{ColorRgb, LedMode};

    fn temp_dir() -> PathBuf {
        std::env::temp_dir().join(format!(
            "rgb-lite-profiles-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ))
    }

    #[test]
    fn guarda_carga_lista_y_borra() {
        let dir = temp_dir();
        let store = ProfileStore::new(&dir);
        let mut config = AppConfig::default();
        config.devices.push(DeviceProfile {
            id: "demo".to_owned(),
            name: "Demo".to_owned(),
            enabled: true,
            backend: BackendKind::Mock,
            zones: vec![ZoneProfile {
                name: "Zona".to_owned(),
                color: ColorRgb::from_hex("#112233").unwrap(),
                brightness: 80,
                mode: LedMode::Static,
                overlay: None,
            }],
            leds: Vec::new(),
            hardware_mode: None,
        });

        let path = store.save("Mi Perfil", &config).unwrap();
        assert!(path.exists());
        assert_eq!(store.list().unwrap(), vec!["Mi Perfil".to_owned()]);

        let loaded = store.load("Mi Perfil").unwrap();
        assert_eq!(loaded.devices, config.devices);

        let mut restored = AppConfig::default();
        loaded.apply_to(&mut restored);
        assert_eq!(restored.devices, config.devices);
        assert_eq!(restored.active_profile.as_deref(), Some("Mi Perfil"));

        store.delete("Mi Perfil").unwrap();
        assert!(store.list().unwrap().is_empty());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn sanea_nombres_peligrosos() {
        assert_eq!(sanitize_name("../x:y"), "_x_y");
        assert_eq!(sanitize_name("   "), "perfil");
    }
}
