//! Bandeja del sistema y modo sin ventana (`--apply --tray`).
//!
//! En GUI, los handlers de la bandeja despiertan a egui con
//! `Context::request_repaint`. En modo headless, despiertan el bucle de
//! mensajes de Win32 con `PostThreadMessageW`.

use std::collections::VecDeque;
use std::sync::Arc;

use parking_lot::Mutex;
use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

use crate::controller::Core;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayCommand {
    Open,
    Reapply,
    Off,
    Quit,
}

pub type CommandQueue = Arc<Mutex<VecDeque<TrayCommand>>>;

pub fn queue() -> CommandQueue {
    Arc::new(Mutex::new(VecDeque::new()))
}

/// Crea el icono y el menú. El `TrayIcon` debe mantenerse vivo.
pub fn build(
    commands: CommandQueue,
    waker: Arc<dyn Fn() + Send + Sync>,
) -> Result<TrayIcon, String> {
    let open = MenuItem::with_id("open", "Abrir ventana", true, None);
    let reapply = MenuItem::with_id("reapply", "Reaplicar guardado", true, None);
    let off = MenuItem::with_id("off", "Apagar luces", true, None);
    let quit = MenuItem::with_id("quit", "Salir", true, None);
    let separator = PredefinedMenuItem::separator();

    let menu = Menu::new();
    menu.append_items(&[&open, &reapply, &off, &separator, &quit])
        .map_err(|error| format!("no se pudo construir el menú de bandeja: {error}"))?;

    let menu_commands = commands.clone();
    let menu_waker = waker.clone();
    MenuEvent::set_event_handler(Some(Arc::new(move |event: MenuEvent| {
        let command = match event.id().0.as_str() {
            "open" => Some(TrayCommand::Open),
            "reapply" => Some(TrayCommand::Reapply),
            "off" => Some(TrayCommand::Off),
            "quit" => Some(TrayCommand::Quit),
            _ => None,
        };
        if let Some(command) = command {
            menu_commands.lock().push_back(command);
            (menu_waker)();
        }
    })));

    let icon_commands = commands;
    let icon_waker = waker;
    TrayIconEvent::set_event_handler(Some(move |event: TrayIconEvent| {
        if let TrayIconEvent::Click {
            button: MouseButton::Left,
            button_state: MouseButtonState::Up,
            ..
        } = event
        {
            icon_commands.lock().push_back(TrayCommand::Open);
            (icon_waker)();
        }
    }));

    let icon = Icon::from_rgba(icon_rgba(32), 32, 32)
        .map_err(|error| format!("icono de bandeja inválido: {error}"))?;

    TrayIconBuilder::new()
        .with_menu(Box::new(menu))
        .with_menu_on_left_click(false)
        .with_tooltip("rgb-lite")
        .with_icon(icon)
        .build()
        .map_err(|error| format!("no se pudo crear el icono de bandeja: {error}"))
}

/// Bucle sin GUI para `--apply --tray`. Aplica ya está hecho por `Core`; aquí
/// solo se atienden los comandos de la bandeja.
pub fn run_headless(core: &mut Core) -> Result<(), String> {
    let commands = queue();

    #[cfg(windows)]
    {
        use windows::Win32::Foundation::{LPARAM, WPARAM};
        use windows::Win32::System::Threading::GetCurrentThreadId;
        use windows::Win32::UI::WindowsAndMessaging::{
            DispatchMessageW, GetMessageW, PostThreadMessageW, TranslateMessage, MSG,
        };

        let thread_id = unsafe { GetCurrentThreadId() };
        let waker: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
            const WM_APP: u32 = 0x8000;
            unsafe {
                let _ = PostThreadMessageW(thread_id, WM_APP, WPARAM(0), LPARAM(0));
            }
        });

        let _tray = build(commands.clone(), waker)?;
        tracing::info!("modo bandeja activo; sin ventana");

        let mut message = MSG::default();
        loop {
            let status = unsafe { GetMessageW(&mut message, None, 0, 0) };
            if status.0 <= 0 {
                break;
            }
            unsafe {
                let _ = TranslateMessage(&message);
                DispatchMessageW(&message);
            }

            while let Some(command) = commands.lock().pop_front() {
                match command {
                    TrayCommand::Open => {
                        spawn_gui(core.mock)?;
                        return Ok(());
                    }
                    TrayCommand::Reapply => {
                        if let Err(error) = core.reload_and_apply() {
                            tracing::warn!(%error, "no se pudo reaplicar");
                        }
                    }
                    TrayCommand::Off => core.off_now(),
                    TrayCommand::Quit => return Ok(()),
                }
            }
        }
        Ok(())
    }

    #[cfg(not(windows))]
    {
        let _ = (core, commands);
        Err("el modo bandeja sin ventana solo está implementado en Windows".to_owned())
    }
}

#[cfg(windows)]
fn spawn_gui(mock: bool) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    let exe = std::env::current_exe()
        .map_err(|error| format!("no se pudo localizar el ejecutable: {error}"))?;
    let mut command = std::process::Command::new(exe);
    if mock {
        command.arg("--mock");
    }
    command
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map_err(|error| format!("no se pudo abrir la interfaz: {error}"))?;
    Ok(())
}

/// Icono: fondo oscuro redondeado con tres barras R, G y B.
pub fn icon_rgba(size: u32) -> Vec<u8> {
    let size = size.max(8) as i32;
    let mut pixels = vec![0u8; (size * size * 4) as usize];

    let radius = size / 6;
    for y in 0..size {
        for x in 0..size {
            if inside_rounded_rect(x, y, 0, 0, size - 1, size - 1, radius) {
                set_pixel(&mut pixels, size, x, y, [20, 20, 24, 255]);
            }
        }
    }

    let bar_width = (size as f32 * 0.16).round() as i32;
    let gap = (size as f32 * 0.06).round() as i32;
    let total = bar_width * 3 + gap * 2;
    let start_x = (size - total) / 2;
    let bar_height = (size as f32 * 0.52).round() as i32;
    let start_y = (size - bar_height) / 2;

    let colors = [
        [255u8, 59, 48, 255],
        [52, 199, 89, 255],
        [10, 132, 255, 255],
    ];
    for (index, color) in colors.iter().enumerate() {
        let x0 = start_x + index as i32 * (bar_width + gap);
        for y in start_y..start_y + bar_height {
            for x in x0..x0 + bar_width {
                set_pixel(&mut pixels, size, x, y, *color);
            }
        }
    }

    pixels
}

fn set_pixel(pixels: &mut [u8], size: i32, x: i32, y: i32, color: [u8; 4]) {
    if x < 0 || y < 0 || x >= size || y >= size {
        return;
    }
    let index = ((y * size + x) * 4) as usize;
    pixels[index..index + 4].copy_from_slice(&color);
}

fn inside_rounded_rect(
    x: i32,
    y: i32,
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
    radius: i32,
) -> bool {
    if x < left || y < top || x > right || y > bottom {
        return false;
    }
    let clamp_x = x.clamp(left + radius, right - radius);
    let clamp_y = y.clamp(top + radius, bottom - radius);
    let dx = x - clamp_x;
    let dy = y - clamp_y;
    dx * dx + dy * dy <= radius * radius
}
