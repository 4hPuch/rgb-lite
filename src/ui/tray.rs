//! Bandeja del sistema y modo sin ventana (`--apply --tray`).
//!
//! En GUI, los handlers de la bandeja despiertan a egui con
//! `Context::request_repaint`. En modo headless, despiertan el bucle de
//! mensajes de Win32 con `PostThreadMessageW`.

use std::collections::VecDeque;
use std::sync::Arc;

use parking_lot::Mutex;
use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem, Submenu};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

use crate::controller::Core;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TrayCommand {
    Open,
    Reapply,
    Rescan,
    Off,
    Scene(String),
    SceneIndex(usize),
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
    scenes: &[String],
) -> Result<TrayIcon, String> {
    let menu = build_menu(scenes)?;

    let menu_commands = commands.clone();
    let menu_waker = waker.clone();
    MenuEvent::set_event_handler(Some(Arc::new(move |event: MenuEvent| {
        let id = event.id().0.as_str();
        let command = if let Some(name) = id.strip_prefix("scene:") {
            (name != "none").then(|| TrayCommand::Scene(name.to_owned()))
        } else {
            match id {
                "open" => Some(TrayCommand::Open),
                "reapply" => Some(TrayCommand::Reapply),
                "rescan" => Some(TrayCommand::Rescan),
                "off" => Some(TrayCommand::Off),
                "quit" => Some(TrayCommand::Quit),
                _ => None,
            }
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

/// Reemplaza el menú de la bandeja para reflejar las escenas actuales.
pub fn refresh_scenes(tray: &TrayIcon, scenes: &[String]) -> Result<(), String> {
    let menu = build_menu(scenes)?;
    tray.set_menu(Some(Box::new(menu)));
    Ok(())
}

fn build_menu(scenes: &[String]) -> Result<Menu, String> {
    let open = MenuItem::with_id("open", "Abrir ventana", true, None);
    let reapply = MenuItem::with_id("reapply", "Reaplicar guardado", true, None);
    let rescan = MenuItem::with_id("rescan", "Re-detectar hardware", true, None);
    let off = MenuItem::with_id("off", "Apagar luces", true, None);
    let quit = MenuItem::with_id("quit", "Salir", true, None);
    let separator = PredefinedMenuItem::separator();

    let scenes_menu = Submenu::new("Escenas", true);
    if scenes.is_empty() {
        let empty = MenuItem::with_id("scene:none", "Sin escenas guardadas", false, None);
        scenes_menu
            .append(&empty)
            .map_err(|error| format!("no se pudo construir el submenú de escenas: {error}"))?;
    } else {
        for (index, name) in scenes.iter().enumerate() {
            let label = if index < 9 {
                format!("{name}    Ctrl+{}", index + 1)
            } else {
                name.clone()
            };
            let item = MenuItem::with_id(format!("scene:{name}"), label, true, None);
            scenes_menu
                .append(&item)
                .map_err(|error| format!("no se pudo añadir la escena a la bandeja: {error}"))?;
        }
    }

    let menu = Menu::new();
    menu.append_items(&[
        &open,
        &scenes_menu,
        &reapply,
        &rescan,
        &off,
        &separator,
        &quit,
    ])
    .map_err(|error| format!("no se pudo construir el menú de bandeja: {error}"))?;
    Ok(menu)
}

/// Bucle sin GUI para `--apply --tray`. Aplica ya está hecho por `Core`; aquí
/// solo se atienden los comandos de la bandeja.
pub fn run_headless(core: &Core) -> Result<(), String> {
    let commands = queue();
    #[cfg(windows)]
    let _hotkeys = crate::hotkeys::start(commands.clone());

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

        let scene_names: Vec<String> = core
            .config
            .read()
            .automation
            .scenes
            .iter()
            .map(|scene| scene.name.clone())
            .collect();
        let _tray = build(commands.clone(), waker, &scene_names)?;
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

            if core.take_hotplug() {
                tracing::warn!(
                    "cambio de hardware detectado; usa «Re-detectar» en el menú de la bandeja"
                );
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
                    TrayCommand::Rescan => {
                        let _ = crate::restart_app(core.mock, true);
                    }
                    TrayCommand::Off => core.off_now(),
                    TrayCommand::Scene(name) => {
                        if let Err(error) = core.load_profile(&name, false) {
                            tracing::warn!(%error, scene = %name, "no se pudo aplicar la escena");
                        }
                    }
                    TrayCommand::SceneIndex(index) => {
                        let name = core
                            .config
                            .read()
                            .automation
                            .scenes
                            .get(index)
                            .map(|scene| scene.name.clone());
                        if let Some(name) = name {
                            if let Err(error) = core.load_profile(&name, false) {
                                tracing::warn!(%error, scene = %name, "no se pudo aplicar la escena");
                            }
                        }
                    }
                    TrayCommand::Quit => {
                        crate::schedule_forced_exit(5);
                        return Ok(());
                    }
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

/// Icono: cuadrado redondeado oscuro con tres píldoras R, G y B y su halo.
///
/// Reproduce en coordenadas normalizadas el icono de `assets/icon-source.png`
/// (lienzo de 2000×2000 con margen transparente), así que mantiene el mismo
/// aspecto a 16, 32 o 256 px sin cargar ninguna imagen.
pub fn icon_rgba(size: u32) -> Vec<u8> {
    let size = size.max(8) as usize;
    let inv = 1.0 / size as f32;
    let aa = inv;
    let mut pixels = vec![0u8; size * size * 4];

    const BG: [f32; 3] = [20.0, 21.0, 23.0];
    // (centro x, alto, color) sobre el lienzo completo, margen incluido.
    const BARS: [(f32, f32, [f32; 3]); 3] = [
        (0.3375, 0.347, [255.0, 55.0, 46.0]),
        (0.5000, 0.500, [52.0, 197.0, 85.0]),
        (0.6625, 0.271, [0.0, 121.0, 254.0]),
    ];
    const BAR_W: f32 = 0.075;
    const BAR_R: f32 = BAR_W * 0.5;
    const CENTER_Y: f32 = 0.5;
    const GLOW_R: f32 = 0.075;
    const GLOW_A: f32 = 0.24;
    const RECT_HALF: f32 = 0.39925;
    const RECT_R: f32 = 0.165;

    for y in 0..size {
        for x in 0..size {
            let px = (x as f32 + 0.5) * inv;
            let py = (y as f32 + 0.5) * inv;

            let qx = (px - 0.5).abs() - (RECT_HALF - RECT_R);
            let qy = (py - CENTER_Y).abs() - (RECT_HALF - RECT_R);
            let outside = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt();
            let sdf = outside + qx.max(qy).min(0.0) - RECT_R;
            let bg_alpha = (0.5 - sdf / aa).clamp(0.0, 1.0);
            if bg_alpha <= 0.0 {
                continue;
            }

            let mut color = BG;

            // Halo aditivo, antes de dibujar las barras.
            for (cx, height, bar_color) in BARS {
                let distance = capsule_distance(px, py, cx, height, BAR_R);
                if distance < GLOW_R {
                    let t = 1.0 - distance.max(0.0) / GLOW_R;
                    let alpha = GLOW_A * t * t;
                    color[0] += bar_color[0] * alpha;
                    color[1] += bar_color[1] * alpha;
                    color[2] += bar_color[2] * alpha;
                }
            }

            // Barras sólidas con borde suavizado.
            for (cx, height, bar_color) in BARS {
                let distance = capsule_distance(px, py, cx, height, BAR_R);
                let alpha = (0.5 - distance / aa).clamp(0.0, 1.0);
                if alpha > 0.0 {
                    color[0] += (bar_color[0] - color[0]) * alpha;
                    color[1] += (bar_color[1] - color[1]) * alpha;
                    color[2] += (bar_color[2] - color[2]) * alpha;
                }
            }

            let index = (y * size + x) * 4;
            pixels[index] = color[0].clamp(0.0, 255.0).round() as u8;
            pixels[index + 1] = color[1].clamp(0.0, 255.0).round() as u8;
            pixels[index + 2] = color[2].clamp(0.0, 255.0).round() as u8;
            pixels[index + 3] = (bg_alpha * 255.0).round() as u8;
        }
    }

    pixels
}

/// Distancia con signo a una cápsula vertical centrada en `(cx, CENTER_Y)`.
/// Negativa dentro de la barra; positiva fuera.
fn capsule_distance(px: f32, py: f32, cx: f32, height: f32, radius: f32) -> f32 {
    let dx = px - cx;
    let dy = (py - 0.5).abs() - (height * 0.5 - radius);
    if dy > 0.0 {
        (dx * dx + dy * dy).sqrt() - radius
    } else {
        dx.abs() - radius
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn el_submenu_lista_las_escenas_con_su_indice() {
        let scenes = vec!["Noche".to_owned(), "Juego".to_owned()];
        let menu = build_menu(&scenes).expect("menú válido");
        let submenu = menu
            .items()
            .iter()
            .find_map(|item| item.as_submenu().cloned())
            .expect("submenú de escenas");
        assert_eq!(submenu.text(), "Escenas");

        let items = submenu.items();
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].id().0, "scene:Noche");
        assert_eq!(items[1].id().0, "scene:Juego");
        assert!(items[0].as_menuitem().unwrap().text().contains("Ctrl+1"));
        assert!(items[1].as_menuitem().unwrap().text().contains("Ctrl+2"));
    }
}
