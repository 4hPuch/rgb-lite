//! Automatización por aplicación e inactividad.
//!
//! Cada segundo mira el proceso en primer plano y el tiempo desde la última
//! entrada. Si coincide con una escena, carga su perfil. Las escenas son
//! perfiles normales de `profiles/`, así que también se pueden aplicar a mano.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Weak};
use std::time::Duration;

use crate::config::schema::AutomationConfig;
use crate::controller::Core;

pub fn start(core: Weak<Core>, stop: Arc<AtomicBool>) {
    let _ = std::thread::Builder::new()
        .name("rgb-automation".to_owned())
        .spawn(move || run(core, stop));
}

fn run(weak: Weak<Core>, stop: Arc<AtomicBool>) {
    let mut current: Option<String> = None;
    loop {
        for _ in 0..10 {
            if stop.load(Ordering::SeqCst) {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }

        let Some(core) = weak.upgrade() else {
            return;
        };
        let automation = core.config.read().automation.clone();
        if !automation.enabled {
            current = None;
            continue;
        }

        let app = foreground_process();
        let idle = idle_seconds();
        let target = target_scene(&automation, app.as_deref(), idle);
        if target == current {
            continue;
        }

        match &target {
            Some(name) => match core.load_profile(name, false) {
                Ok(()) => {
                    tracing::info!(scene = %name, app = ?app, idle, "escena automática aplicada");
                    current = target;
                }
                Err(error) => {
                    tracing::warn!(scene = %name, %error, "no se pudo cargar la escena");
                    current = None;
                }
            },
            None => current = None,
        }
    }
}

/// Decide la escena para un proceso y un tiempo de inactividad.
pub fn target_scene(
    automation: &AutomationConfig,
    app: Option<&str>,
    idle_secs: u64,
) -> Option<String> {
    if let Some(app) = app {
        let stem = normalize(app);
        if let Some(scene) = automation.scenes.iter().find(|scene| {
            scene
                .apps
                .iter()
                .any(|candidate| normalize(candidate) == stem)
        }) {
            return Some(scene.name.clone());
        }
    }
    if automation.idle_after_secs > 0
        && idle_secs >= automation.idle_after_secs
        && automation.idle_scene.is_some()
    {
        return automation.idle_scene.clone();
    }
    automation.fallback_scene.clone()
}

fn normalize(name: &str) -> String {
    let name = name.trim().to_lowercase();
    name.strip_suffix(".exe").unwrap_or(&name).to_owned()
}

#[cfg(windows)]
fn foreground_process() -> Option<String> {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32,
        PROCESS_QUERY_LIMITED_INFORMATION,
    };
    use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};

    unsafe {
        let window = GetForegroundWindow();
        if window.is_invalid() {
            return None;
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(window, Some(&mut pid));
        if pid == 0 {
            return None;
        }
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buffer = [0u16; 1024];
        let mut size = buffer.len() as u32;
        let result = QueryFullProcessImageNameW(
            process,
            PROCESS_NAME_WIN32,
            windows::core::PWSTR(buffer.as_mut_ptr()),
            &mut size,
        );
        let _ = CloseHandle(process);
        if result.is_err() {
            return None;
        }
        let path = String::from_utf16_lossy(&buffer[..size as usize]);
        path.rsplit(['\\', '/']).next().map(str::to_owned)
    }
}

#[cfg(not(windows))]
fn foreground_process() -> Option<String> {
    None
}

#[cfg(windows)]
fn idle_seconds() -> u64 {
    use windows::Win32::System::SystemInformation::GetTickCount64;
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};

    unsafe {
        let mut info = LASTINPUTINFO {
            cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32,
            dwTime: 0,
        };
        if GetLastInputInfo(&mut info).as_bool() {
            GetTickCount64().saturating_sub(info.dwTime as u64) / 1000
        } else {
            0
        }
    }
}

#[cfg(not(windows))]
fn idle_seconds() -> u64 {
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn automation() -> AutomationConfig {
        AutomationConfig {
            enabled: true,
            scenes: vec![
                crate::config::schema::SceneConfig {
                    name: "Juego".to_owned(),
                    apps: vec!["game.exe".to_owned(), "launcher".to_owned()],
                    hotkey: None,
                },
                crate::config::schema::SceneConfig {
                    name: "Trabajo".to_owned(),
                    apps: vec!["code".to_owned()],
                    hotkey: None,
                },
            ],
            fallback_scene: Some("Noche".to_owned()),
            idle_scene: Some("Reposo".to_owned()),
            idle_after_secs: 60,
        }
    }

    #[test]
    fn la_aplicacion_gana_al_fallback() {
        assert_eq!(
            target_scene(&automation(), Some("GAME.EXE"), 0).as_deref(),
            Some("Juego")
        );
        assert_eq!(
            target_scene(&automation(), Some("code.exe"), 0).as_deref(),
            Some("Trabajo")
        );
        assert_eq!(
            target_scene(&automation(), Some("explorer.exe"), 0).as_deref(),
            Some("Noche")
        );
    }

    #[test]
    fn la_inactividad_gana_al_fallback() {
        assert_eq!(
            target_scene(&automation(), Some("explorer.exe"), 61).as_deref(),
            Some("Reposo")
        );
    }
}
