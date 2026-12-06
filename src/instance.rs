//! Instancia única.
//!
//! Sin este candado, abrir el `.exe` dos veces (o la tarea del inicio más una
//! apertura manual) deja dos procesos peleando por los mismos buses, dos
//! iconos en la bandeja y varias detecciones a la vez. El mutex con nombre se
//! libera solo cuando el proceso termina.

#![cfg(windows)]

use windows::core::w;
use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_ABANDONED, WAIT_OBJECT_0};
use windows::Win32::System::Threading::{CreateMutexW, ReleaseMutex, WaitForSingleObject};
use windows::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONINFORMATION, MB_OK};

const INSTANCE_MUTEX: windows::core::PCWSTR = w!("Local\\rgb-lite-instance");

pub struct InstanceGuard(HANDLE);

/// Intenta tomar el candado durante `wait_ms`. La espera cubre el caso de
/// «Abrir ventana» desde la bandeja: la instancia sin ventana lo suelta justo
/// después de lanzar la GUI.
pub fn acquire(wait_ms: u32) -> Option<InstanceGuard> {
    let handle = unsafe { CreateMutexW(None, false, INSTANCE_MUTEX) }.ok()?;
    let status = unsafe { WaitForSingleObject(handle, wait_ms) };
    if status == WAIT_OBJECT_0 || status == WAIT_ABANDONED {
        Some(InstanceGuard(handle))
    } else {
        unsafe {
            let _ = CloseHandle(handle);
        }
        None
    }
}

impl Drop for InstanceGuard {
    fn drop(&mut self) {
        unsafe {
            let _ = ReleaseMutex(self.0);
            let _ = CloseHandle(self.0);
        }
    }
}

/// Aviso para cuando el usuario abre el `.exe` mientras ya hay una instancia.
pub fn notify_already_running() {
    unsafe {
        MessageBoxW(
            None,
            w!("Ya hay una instancia de rgb-lite en ejecución.\nUsa el icono de la bandeja para abrir la ventana."),
            w!("rgb-lite"),
            MB_OK | MB_ICONINFORMATION,
        );
    }
}
