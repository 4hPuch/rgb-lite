//! Inicio automático en Windows.
//!
//! Dos mecanismos:
//! - **Run key** (HKCU): no necesita administrador, solo HID y mock.
//! - **Tarea programada** con `/RL HIGHEST`: se crea una vez como
//!   administrador y arranca elevada sin UAC en cada inicio de sesión, que es
//!   lo que necesita SMBus.
//!
//! La creación de la tarea usa `schtasks.exe` con ventana oculta. Es el mismo
//! objeto de Windows que crearía COM (`ITaskService`) con bastante menos
//! código y más estable entre versiones.

use std::path::Path;
use std::process::{Command, Stdio};

use crate::config::schema::StartupMethod;

pub const RUN_VALUE: &str = "rgb-lite";
pub const TASK_NAME: &str = "rgb-lite";
const RUN_KEY_PATH: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StartupStatus {
    pub run_key: bool,
    pub task: bool,
}

impl StartupStatus {
    pub fn summary(self) -> &'static str {
        match (self.run_key, self.task) {
            (true, true) => "Run y tarea activos",
            (true, false) => "Clave Run activa",
            (false, true) => "Tarea programada activa",
            (false, false) => "Desactivado",
        }
    }
}

/// Línea de comandos que se registra en Windows.
pub fn startup_command(exe: &Path, mock: bool) -> String {
    if mock {
        format!("\"{}\" --apply --tray --mock", exe.display())
    } else {
        format!("\"{}\" --apply --tray", exe.display())
    }
}

#[cfg(windows)]
fn hidden_command(program: &str) -> Command {
    use std::os::windows::process::CommandExt;
    let mut command = Command::new(program);
    command.creation_flags(CREATE_NO_WINDOW);
    command
}

#[cfg(not(windows))]
fn hidden_command(program: &str) -> Command {
    Command::new(program)
}

fn command_output(command: &mut Command, what: &str) -> Result<(), String> {
    let output = command
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .map_err(|error| format!("{what}: no se pudo ejecutar el comando: {error}"))?;

    if output.status.success() {
        return Ok(());
    }

    let stderr = String::from_utf8_lossy(&output.stderr);
    let detail = stderr.trim();
    if detail.is_empty() {
        Err(format!("{what}: el comando terminó con {}", output.status))
    } else {
        Err(format!("{what}: {detail}"))
    }
}

#[cfg(windows)]
fn query_run_key() -> Option<String> {
    use windows::core::HSTRING;
    use windows::Win32::Foundation::ERROR_SUCCESS;
    use windows::Win32::System::Registry::{
        RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER, KEY_QUERY_VALUE,
    };

    unsafe {
        let mut key = HKEY::default();
        let status = RegOpenKeyExW(
            HKEY_CURRENT_USER,
            &HSTRING::from(RUN_KEY_PATH),
            None,
            KEY_QUERY_VALUE,
            &mut key,
        );
        if status != ERROR_SUCCESS {
            return None;
        }

        let name = HSTRING::from(RUN_VALUE);
        let mut size = 0u32;
        let status = RegQueryValueExW(key, &name, None, None, None, Some(&mut size));
        let _ = RegCloseKey(key);

        if status == ERROR_SUCCESS {
            Some(String::new())
        } else {
            None
        }
    }
}

#[cfg(not(windows))]
fn query_run_key() -> Option<String> {
    None
}

#[cfg(windows)]
fn set_run_key(exe: &Path, mock: bool) -> Result<(), String> {
    use windows::core::HSTRING;
    use windows::Win32::Foundation::ERROR_SUCCESS;
    use windows::Win32::System::Registry::{
        RegCloseKey, RegOpenKeyExW, RegSetValueExW, HKEY, HKEY_CURRENT_USER, KEY_QUERY_VALUE,
        KEY_SET_VALUE, REG_SZ,
    };

    let command = startup_command(exe, mock);
    let wide: Vec<u16> = command.encode_utf16().chain(std::iter::once(0)).collect();
    let bytes = unsafe { std::slice::from_raw_parts(wide.as_ptr().cast::<u8>(), wide.len() * 2) };

    unsafe {
        let mut key = HKEY::default();
        let status = RegOpenKeyExW(
            HKEY_CURRENT_USER,
            &HSTRING::from(RUN_KEY_PATH),
            None,
            KEY_SET_VALUE | KEY_QUERY_VALUE,
            &mut key,
        );
        if status != ERROR_SUCCESS {
            return Err(format!(
                "no se pudo abrir HKCU\\{RUN_KEY_PATH} (código {})",
                status.0
            ));
        }

        let status = RegSetValueExW(key, &HSTRING::from(RUN_VALUE), None, REG_SZ, Some(bytes));
        let _ = RegCloseKey(key);

        if status != ERROR_SUCCESS {
            return Err(format!(
                "no se pudo escribir la clave Run (código {})",
                status.0
            ));
        }
    }
    Ok(())
}

#[cfg(not(windows))]
fn set_run_key(_exe: &Path, _mock: bool) -> Result<(), String> {
    Err("el inicio automático solo está implementado en Windows".to_owned())
}

#[cfg(windows)]
fn delete_run_key() -> Result<(), String> {
    use windows::core::HSTRING;
    use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
    use windows::Win32::System::Registry::{
        RegCloseKey, RegDeleteValueW, RegOpenKeyExW, HKEY, HKEY_CURRENT_USER, KEY_SET_VALUE,
    };

    unsafe {
        let mut key = HKEY::default();
        let status = RegOpenKeyExW(
            HKEY_CURRENT_USER,
            &HSTRING::from(RUN_KEY_PATH),
            None,
            KEY_SET_VALUE,
            &mut key,
        );
        if status == ERROR_FILE_NOT_FOUND {
            return Ok(());
        }
        if status != ERROR_SUCCESS {
            return Err(format!(
                "no se pudo abrir HKCU\\{RUN_KEY_PATH} (código {})",
                status.0
            ));
        }

        let status = RegDeleteValueW(key, &HSTRING::from(RUN_VALUE));
        let _ = RegCloseKey(key);

        if status != ERROR_SUCCESS && status != ERROR_FILE_NOT_FOUND {
            return Err(format!(
                "no se pudo borrar la clave Run (código {})",
                status.0
            ));
        }
    }
    Ok(())
}

#[cfg(not(windows))]
fn delete_run_key() -> Result<(), String> {
    Ok(())
}

pub fn task_installed() -> bool {
    hidden_command("schtasks")
        .args(["/Query", "/TN", TASK_NAME])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|status| status.success())
        .unwrap_or(false)
}

fn create_task(exe: &Path, mock: bool) -> Result<(), String> {
    let task_command = startup_command(exe, mock);
    command_output(
        hidden_command("schtasks")
            .arg("/Create")
            .arg("/TN")
            .arg(TASK_NAME)
            .arg("/SC")
            .arg("ONLOGON")
            .arg("/RL")
            .arg("HIGHEST")
            .arg("/DELAY")
            .arg("0000:05")
            .arg("/TR")
            .arg(&task_command)
            .arg("/F"),
        "crear la tarea programada (requiere ejecutar como administrador)",
    )
}

fn delete_task() -> Result<(), String> {
    command_output(
        hidden_command("schtasks")
            .arg("/Delete")
            .arg("/TN")
            .arg(TASK_NAME)
            .arg("/F"),
        "borrar la tarea programada",
    )
}

pub fn detect() -> StartupStatus {
    StartupStatus {
        run_key: query_run_key().is_some(),
        task: task_installed(),
    }
}

/// Activa o desactiva el inicio automático. Al activar un método se retira el
/// otro para no lanzar dos instancias al iniciar sesión.
pub fn set_startup(
    enabled: bool,
    method: StartupMethod,
    exe: &Path,
    mock: bool,
) -> Result<String, String> {
    if !enabled {
        delete_run_key()?;
        if task_installed() {
            delete_task()?;
        }
        return Ok("Inicio automático desactivado.".to_owned());
    }

    match method {
        StartupMethod::Run => {
            set_run_key(exe, mock)?;
            let mut note = format!(
                "Inicio con la clave Run registrado: {}",
                startup_command(exe, mock)
            );
            if task_installed() {
                match delete_task() {
                    Ok(()) => note.push_str(" (tarea elevada retirada)"),
                    Err(error) => {
                        note.push_str(&format!(" (aviso: no se pudo retirar la tarea: {error})"))
                    }
                }
            }
            Ok(note)
        }
        StartupMethod::Task => {
            create_task(exe, mock)?;
            let _ = delete_run_key();
            Ok(format!(
                "Tarea programada elevada creada: {}",
                startup_command(exe, mock)
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn comando_cita_la_ruta() {
        let command = startup_command(Path::new(r"C:\Program Files\rgb lite\rgb-lite.exe"), false);
        assert!(command.starts_with('"'));
        assert!(command.contains("--apply --tray"));
        assert!(command.contains(r"C:\Program Files"));
    }

    #[test]
    fn comando_mock_anade_bandera() {
        let command = startup_command(Path::new(r"C:\rgb\rgb-lite.exe"), true);
        assert!(command.contains("--mock"));
    }
}
