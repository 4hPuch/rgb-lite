//! Atajos globales Ctrl+Alt+1…9 para cargar escenas.
//!
//! Un hilo registra los atajos con `RegisterHotKey` y los convierte en
//! `TrayCommand::Scene`. No necesita ventana propia.

#![cfg(windows)]

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use windows::Win32::UI::Input::KeyboardAndMouse::{
    RegisterHotKey, UnregisterHotKey, HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT,
};
use windows::Win32::UI::WindowsAndMessaging::{PeekMessageW, MSG, PM_REMOVE, WM_HOTKEY};

use crate::ui::tray::{CommandQueue, TrayCommand};

const FIRST_ID: i32 = 0x5247; // "RG"

pub fn start(commands: CommandQueue) -> Arc<AtomicBool> {
    let stop = Arc::new(AtomicBool::new(false));
    let thread_stop = stop.clone();
    let _ = std::thread::Builder::new()
        .name("rgb-hotkeys".to_owned())
        .spawn(move || {
            let modifiers = HOT_KEY_MODIFIERS(MOD_CONTROL.0 | MOD_ALT.0 | MOD_NOREPEAT.0);
            let mut registered = Vec::new();
            for index in 0..9u32 {
                let id = FIRST_ID + index as i32;
                if unsafe { RegisterHotKey(None, id, modifiers, 0x31 + index) }.is_ok() {
                    registered.push(id);
                }
            }
            tracing::info!(
                count = registered.len(),
                "atajos globales Ctrl+Alt+1…9 registrados"
            );

            while !thread_stop.load(Ordering::SeqCst) {
                let mut message = MSG::default();
                while unsafe { PeekMessageW(&mut message, None, 0, 0, PM_REMOVE) }.as_bool() {
                    if message.message == WM_HOTKEY {
                        let id = message.wParam.0 as i32;
                        if (FIRST_ID..FIRST_ID + 9).contains(&id) {
                            let index = (id - FIRST_ID) as usize;
                            commands.lock().push_back(TrayCommand::SceneIndex(index));
                        }
                    }
                }
                std::thread::sleep(Duration::from_millis(30));
            }

            for id in registered {
                unsafe {
                    let _ = UnregisterHotKey(None, id);
                }
            }
        });
    stop
}
