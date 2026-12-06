//! Carga y guardado portable de la configuración.

pub mod schema;
pub mod startup;

pub use schema::*;

use std::fs;
use std::path::{Path, PathBuf};

use crate::config::schema::CONFIG_VERSION;

fn executable_dir() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf))
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_else(|| PathBuf::from("."))
}

fn env_path(key: &str) -> Option<PathBuf> {
    std::env::var_os(key)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

/// Carpeta base de los datos portátiles (la del `.exe` o la del config
/// personalizado).
pub fn base_dir() -> PathBuf {
    config_path()
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(executable_dir)
}

/// `config.json` junto al `.exe`. `RGB_LITE_CONFIG` permite usar otra ruta en
/// pruebas o en instalaciones de solo lectura.
pub fn config_path() -> PathBuf {
    env_path("RGB_LITE_CONFIG").unwrap_or_else(|| executable_dir().join("config.json"))
}

/// Carpeta de perfiles. `RGB_LITE_PROFILES` permite separarla del ejecutable.
pub fn profiles_dir() -> PathBuf {
    env_path("RGB_LITE_PROFILES").unwrap_or_else(|| base_dir().join("profiles"))
}

pub fn log_path() -> PathBuf {
    env_path("RGB_LITE_LOG").unwrap_or_else(|| executable_dir().join("rgb-lite.log"))
}

/// `Ok(None)` significa que el archivo no existe todavía.
pub fn load(path: &Path) -> Result<Option<AppConfig>, String> {
    if !path.exists() {
        return Ok(None);
    }
    let text = fs::read_to_string(path)
        .map_err(|error| format!("no se pudo leer {}: {error}", path.display()))?;
    let text = text.trim_start_matches('\u{feff}');
    let mut config: AppConfig = serde_json::from_str(text)
        .map_err(|error| format!("JSON inválido en {}: {error}", path.display()))?;
    config.needs_migration = config.version < CONFIG_VERSION;
    config.normalize();
    Ok(Some(config))
}

/// Escritura atómica: primero el temporal, luego el reemplazo.
pub fn save(path: &Path, config: &AppConfig) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|error| format!("no se pudo crear {}: {error}", parent.display()))?;
    }

    let text = serde_json::to_string_pretty(config)
        .map_err(|error| format!("no se pudo serializar la configuración: {error}"))?;

    let temp = path.with_extension("json.tmp");
    fs::write(&temp, text)
        .map_err(|error| format!("no se pudo escribir {}: {error}", temp.display()))?;

    if let Err(error) = fs::rename(&temp, path) {
        let _ = fs::remove_file(&temp);
        return Err(format!("no se pudo reemplazar {}: {error}", path.display()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guarda_y_carga() {
        let dir = std::env::temp_dir().join(format!(
            "rgb-lite-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.json");

        let config = AppConfig::default();
        save(&path, &config).unwrap();
        let loaded = load(&path).unwrap().unwrap();
        assert_eq!(loaded, config);

        let _ = fs::remove_dir_all(&dir);
    }
}
