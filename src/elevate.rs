//! Elevación de privilegios bajo demanda.
//!
//! PawnIO (el driver que da acceso al SMBus del chipset) solo permite abrir su
//! dispositivo a procesos elevados. La GPU NVIDIA, la placa MSI y el teclado
//! SteelSeries funcionan sin administrador; la RAM DDR5 no. Para que el usuario
//! no tenga que buscar «ejecutar como administrador», la GUI se relanza sola
//! con UAC la primera vez.

#![cfg(windows)]

use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::Security::{GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

/// ¿El proceso actual tiene el token elevado?
pub fn is_elevated() -> bool {
    unsafe {
        let mut token = HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).is_err() {
            return false;
        }

        let mut elevation = TOKEN_ELEVATION { TokenIsElevated: 0 };
        let mut returned = 0u32;
        let status = GetTokenInformation(
            token,
            TokenElevation,
            Some(&mut elevation as *mut _ as *mut core::ffi::c_void),
            std::mem::size_of::<TOKEN_ELEVATION>() as u32,
            &mut returned,
        );

        let _ = CloseHandle(token);
        status.is_ok() && elevation.TokenIsElevated != 0
    }
}

/// Relanza el ejecutable con UAC conservando los argumentos. Devuelve `Ok(())`
/// cuando Windows ya ha aceptado la solicitud; el proceso actual debe salir.
pub fn relaunch() -> Result<(), String> {
    let exe = std::env::current_exe()
        .map_err(|error| format!("no se pudo localizar el ejecutable: {error}"))?;

    let mut arguments: Vec<String> = std::env::args_os()
        .skip(1)
        .map(|arg| arg.to_string_lossy().into_owned())
        .filter(|arg| arg != "--no-elevate" && arg != "--elevated")
        .map(|arg| quote(&arg))
        .collect();
    arguments.push("--no-elevate".to_owned());
    let parameters = arguments.join(" ");

    let exe_wide = to_wide(exe.as_os_str());
    let parameters_wide = to_wide(OsStr::new(&parameters));

    let result = unsafe {
        ShellExecuteW(
            None,
            w!("runas"),
            PCWSTR(exe_wide.as_ptr()),
            PCWSTR(parameters_wide.as_ptr()),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        )
    };

    if result.0 as isize > 32 {
        Ok(())
    } else {
        Err(format!(
            "no se pudo solicitar la elevación (código {})",
            result.0 as isize
        ))
    }
}

fn to_wide(value: &OsStr) -> Vec<u16> {
    value.encode_wide().chain(std::iter::once(0)).collect()
}

/// Comillas al estilo de `CommandLineToArgvW` para que los argumentos con
/// espacios o comillas lleguen intactos al proceso elevado.
fn quote(argument: &str) -> String {
    if !argument.is_empty() && !argument.contains([' ', '\t', '"']) {
        return argument.to_owned();
    }

    let mut quoted = String::with_capacity(argument.len() + 2);
    quoted.push('"');
    for character in argument.chars() {
        if character == '"' {
            quoted.push('\\');
        }
        quoted.push(character);
    }
    quoted.push('"');
    quoted
}
