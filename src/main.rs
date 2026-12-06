#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

//! rgb-lite: controlador RGB mínimo para Windows.
//!
//! - GUI nativa con egui.
//! - `--apply` / `--tray` headless para el inicio automático.
//! - `--mock` para probar sin hardware.
//! - Configuración portable en `config.json` junto al ejecutable.

mod aio_display;
mod aio_overlay;
mod api;
mod automation;
mod cli;
mod config;
mod controller;
mod diagnostics;
mod drivers;
mod effects;
#[cfg(windows)]
mod elevate;
mod engine;
mod hal;
#[cfg(windows)]
mod hotkeys;
#[cfg(windows)]
mod instance;
mod openrgb;
mod profiles;
mod sensors;
mod ui;

use std::path::PathBuf;
use std::sync::Arc;

use clap::Parser;
use parking_lot::Mutex;
use tracing_subscriber::EnvFilter;

use cli::Cli;
use config::startup;
use controller::Core;
use hal::{ColorRgb, LedMode};
use profiles::ProfileStore;

fn main() {
    #[cfg(windows)]
    attach_console();

    init_logging();

    // Handoff ante pánico: al menos deja rastro en el log y no se pierde el
    // diagnóstico. El cierre normal pasa por `Core::shutdown`.
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        tracing::error!("pánico no controlado: {info}");
        default_hook(info);
    }));

    let cli = match Cli::try_parse() {
        Ok(cli) => cli,
        Err(error) => {
            let _ = error.print();
            tracing::error!("{error}");
            std::process::exit(2);
        }
    };

    if let Err(error) = run(cli) {
        tracing::error!("{error}");
        eprintln!("rgb-lite: {error}");
        std::process::exit(1);
    }
}

fn run(cli: Cli) -> Result<(), String> {
    // La RAM DDR5 vive detrás del SMBus del chipset y PawnIO solo lo expone a
    // procesos elevados. En la GUI y en --probe pedimos UAC automáticamente
    // para que el usuario no tenga que buscar «ejecutar como administrador».
    // En `--apply`/`--tray` no se pide: para eso está la tarea programada.
    #[cfg(windows)]
    if !cli.no_elevate
        && !cli.mock
        && (!cli.headless() || cli.probe || cli.needs_hardware())
        && !elevate::is_elevated()
    {
        match elevate::relaunch() {
            Ok(()) => {
                tracing::info!("relanzando con permisos de administrador para acceder al SMBus");
                return Ok(());
            }
            Err(error) => {
                tracing::warn!("{error}; se continúa sin acceso a la RAM por SMBus");
            }
        }
    }

    if cli.register_startup.is_some() && cli.unregister_startup {
        return Err("--register-startup y --unregister-startup no se pueden combinar".to_owned());
    }

    let mut did_startup_action = false;

    if let Some(target) = cli.register_startup {
        let exe = current_exe()?;
        let message = startup::set_startup(true, target.into(), &exe, cli.mock)?;
        tracing::info!("{message}");
        println!("{message}");
        persist_startup_prefs(true, target.into())?;
        did_startup_action = true;
    }

    if cli.unregister_startup {
        let exe = current_exe()?;
        let message =
            startup::set_startup(false, config::schema::StartupMethod::Run, &exe, cli.mock)?;
        tracing::info!("{message}");
        println!("{message}");
        persist_startup_prefs(false, config::schema::StartupMethod::Run)?;
        did_startup_action = true;
    }

    if did_startup_action && !cli.headless() {
        return Ok(());
    }

    // Una sola instancia residente. Evita dos iconos, dos animadores y dos
    // procesos compitiendo por el SMBus/HID cuando se abre el .exe dos veces.
    #[cfg(windows)]
    let _instance = if !cli.probe && (!cli.headless() || cli.stays_in_tray()) {
        match instance::acquire(2_500) {
            Some(guard) => Some(guard),
            None => {
                tracing::warn!("ya hay otra instancia de rgb-lite en ejecución");
                if !cli.headless() {
                    instance::notify_already_running();
                }
                return Ok(());
            }
        }
    } else {
        None
    };

    if cli.doctor {
        let report = diagnostics::run(cli.mock);
        report.print(cli.json);
        if !report.ok {
            std::process::exit(1);
        }
        return Ok(());
    }

    if cli.probe {
        return run_probe(cli);
    }

    if cli.wants_cli() {
        return run_cli(cli);
    }

    if cli.headless() {
        run_headless(cli)
    } else {
        ui::window::run(cli.mock)
    }
}

/// Red de seguridad para «Salir»: si la UI o el cierre del animador se quedan
/// atascados, el proceso termina igualmente pasados unos segundos.
pub(crate) fn schedule_forced_exit(seconds: u64) {
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_secs(seconds));
        std::process::exit(0);
    });
}

/// Reinicia el proceso para volver a detectar hardware. Es la forma segura de
/// reenumerar sin reconstruir el `DeviceManager` en caliente.
pub(crate) fn restart_app(mock: bool, tray: bool) -> Result<(), String> {
    let exe = std::env::current_exe()
        .map_err(|error| format!("no se pudo localizar el ejecutable: {error}"))?;
    let mut command = std::process::Command::new(exe);
    if mock {
        command.arg("--mock");
    }
    if tray {
        command.arg("--apply").arg("--tray");
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
        if !elevate::is_elevated() {
            command.arg("--no-elevate");
        }
    }
    command
        .spawn()
        .map_err(|error| format!("no se pudo reiniciar rgb-lite: {error}"))?;
    std::process::exit(0);
}

fn run_cli(cli: Cli) -> Result<(), String> {
    let store = ProfileStore::default();

    // Operaciones que no necesitan hardware.
    if !cli.needs_hardware() {
        if let Some(name) = &cli.save_profile {
            let path = config::config_path();
            let config = config::load(&path)?
                .ok_or_else(|| format!("{} no existe todavía", path.display()))?;
            let saved = store.save(name, &config)?;
            if !cli.json {
                println!("Perfil guardado en {}", saved.display());
            }
        }
        if let Some(name) = &cli.delete_profile {
            store.delete(name)?;
            if !cli.json {
                println!("Perfil borrado: {name}");
            }
        }
        if cli.list_profiles {
            if !cli.json {
                println!("Carpeta de perfiles: {}", store.dir().display());
            }
            print_profile_list(&store.list()?, cli.json);
        }
        return Ok(());
    }

    let mut core = Core::bootstrap(cli.mock, false);
    for warning in &core.warnings {
        tracing::warn!("{warning}");
        if !cli.json {
            println!("aviso: {warning}");
        }
    }

    if cli.read {
        print_readback(&core, cli.json);
        core.shutdown();
        return Ok(());
    }

    let has_changes = cli.device.is_some()
        || cli.all
        || cli.color.is_some()
        || cli.brightness.is_some()
        || cli.mode.is_some()
        || cli.profile.is_some();

    if cli.list_devices {
        print_devices(&core, cli.json);
        if !has_changes {
            core.shutdown();
            return Ok(());
        }
    }

    if let Some(name) = &cli.profile {
        core.load_profile(name, false)?;
        if !cli.json {
            println!("Perfil cargado: {name}");
        }
    }

    if cli.all {
        apply_all_options(&core, &cli)?;
    } else if let Some(key) = &cli.device {
        apply_device_options(&core, key, &cli)?;
    } else if cli.color.is_some()
        || cli.brightness.is_some()
        || cli.mode.is_some()
        || cli.hardware_mode.is_some()
        || cli.software_mode
    {
        return Err(
            "--color/--brightness/--mode/--hardware-mode/--software-mode necesitan --device o --all"
                .to_owned(),
        );
    }

    core.apply_now()?;
    if cli.save {
        core.save()?;
        if !cli.json {
            println!("Estado guardado en {}", core.config_path().display());
        }
    }
    if let Some(name) = &cli.save_profile {
        let path = core.save_profile(name)?;
        if !cli.json {
            println!("Perfil guardado en {}", path.display());
        }
    }
    if let Some(name) = &cli.delete_profile {
        core.profile_store().delete(name)?;
        if !cli.json {
            println!("Perfil borrado: {name}");
        }
    }
    if cli.list_profiles {
        print_profile_list(&core.list_profiles()?, cli.json);
    }

    core.shutdown();
    Ok(())
}

fn print_readback(core: &Core, json: bool) {
    let mut values = Vec::new();

    for entry in core.devices.entries() {
        for zone in 0..entry.meta.zones.len() {
            let read = core.devices.read_zone(&entry.meta.id, zone);
            if json {
                values.push(serde_json::json!({
                    "device": entry.meta.id,
                    "name": entry.meta.name,
                    "zone": zone,
                    "color": read.as_ref().ok().map(|color| color.to_hex()),
                    "error": read.as_ref().err().map(|error| error.to_string()),
                }));
            } else {
                match read {
                    Ok(color) => println!(
                        "{}  zona {} ({}): {}",
                        entry.meta.id,
                        zone,
                        entry.meta.zones[zone].name,
                        color.to_hex()
                    ),
                    Err(error) => println!(
                        "{}  zona {} ({}): sin lectura ({error})",
                        entry.meta.id, zone, entry.meta.zones[zone].name
                    ),
                }
            }
        }
    }

    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&values).unwrap_or_else(|_| "[]".to_owned())
        );
    }
}

fn print_profile_list(names: &[String], json: bool) {
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(names).unwrap_or_else(|_| "[]".to_owned())
        );
    } else if names.is_empty() {
        println!("No hay perfiles guardados.");
    } else {
        println!("Perfiles ({}):", names.len());
        for name in names {
            println!("  {name}");
        }
    }
}

fn print_devices(core: &Core, json: bool) {
    let entries = core.devices.entries();
    if json {
        let values = entries
            .iter()
            .enumerate()
            .map(|(index, entry)| {
                serde_json::json!({
                    "index": index,
                    "id": entry.meta.id,
                    "name": entry.meta.name,
                    "vendor": entry.meta.vendor,
                    "model": entry.meta.model,
                    "serial": entry.meta.serial,
                    "location": entry.meta.location,
                    "type": entry.meta.device_type.label(),
                    "backend": entry.meta.backend.label(),
                    "bus": entry.meta.bus,
                    "leds": entry.meta.led_count(),
                    "modes": entry.meta.modes.len(),
                    "zones": entry.meta.zones.iter().map(|zone| serde_json::json!({
                        "name": zone.name,
                        "start": zone.start,
                        "count": zone.count,
                    })).collect::<Vec<_>>(),
                })
            })
            .collect::<Vec<_>>();
        println!(
            "{}",
            serde_json::to_string_pretty(&values).unwrap_or_else(|_| "[]".to_owned())
        );
        return;
    }

    #[cfg(windows)]
    if let Some((vendor, product)) = crate::hal::dmi::system_identity() {
        println!("Placa: {} {}", vendor.trim(), product.trim());
        println!();
    }

    for (index, entry) in entries.iter().enumerate() {
        let vendor = entry.meta.vendor.trim();
        let model = entry.meta.model.trim();
        let identity = if vendor.is_empty()
            || model
                .to_ascii_lowercase()
                .starts_with(&vendor.to_ascii_lowercase())
        {
            model.to_owned()
        } else {
            format!("{vendor} {model}")
        };

        println!("{index:>2}  {}  {}", entry.meta.id, entry.meta.name);
        println!(
            "    {} · {} · {} · {} LEDs / {} zonas / {} modos",
            identity,
            entry.meta.backend.label(),
            entry.meta.device_type.label(),
            entry.meta.led_count(),
            entry.meta.zones.len(),
            entry.meta.modes.len()
        );
        println!("    bus: {}  serial: {}", entry.meta.bus, entry.meta.serial);
        for (zone_index, zone) in entry.meta.zones.iter().enumerate() {
            println!(
                "      zona {zone_index}: {} (LEDs {}..{})",
                zone.name,
                zone.start,
                zone.start + zone.count
            );
        }
    }
}

fn apply_all_options(core: &Core, cli: &Cli) -> Result<(), String> {
    if cli.hardware_mode.is_some() || cli.software_mode {
        return Err("--hardware-mode/--software-mode no se combinan con --all".to_owned());
    }
    if cli.color.is_none() && cli.brightness.is_none() && cli.mode.is_none() {
        return Err("--all necesita --color, --brightness o --mode".to_owned());
    }

    let color = match &cli.color {
        Some(text) => Some(
            parse_colors(text)?
                .into_iter()
                .next()
                .ok_or_else(|| "no hay ningún color en --color".to_owned())?,
        ),
        None => None,
    };
    let brightness = cli.brightness.map(|value| value.min(100));
    let mode = cli.mode.map(LedMode::from);

    core.update_all_devices(color, brightness, mode, None);
    core.apply_now()?;

    if !cli.json {
        let color_text = color
            .map(|color| color.to_hex())
            .unwrap_or_else(|| "sin cambio".to_owned());
        let brightness_text = brightness
            .map(|brightness| format!("{brightness} %"))
            .unwrap_or_else(|| "sin cambio".to_owned());
        let mode_text = mode.map(|mode| mode.label()).unwrap_or("sin cambio");
        println!(
            "Todos los dispositivos: color {color_text}, brillo {brightness_text}, modo {mode_text}"
        );
    }

    Ok(())
}

fn apply_device_options(core: &Core, key: &str, cli: &Cli) -> Result<(), String> {
    let entries = core.devices.entries();
    let index = key
        .parse::<usize>()
        .ok()
        .filter(|index| *index < entries.len())
        .or_else(|| entries.iter().position(|entry| entry.meta.id == key))
        .ok_or_else(|| format!("dispositivo desconocido: {key}"))?;
    let entry = entries
        .get(index)
        .ok_or_else(|| format!("índice de dispositivo fuera de rango: {index}"))?;
    let device_id = entry.meta.id.clone();
    let zone_count = entry.meta.zones.len();

    if cli.software_mode {
        core.set_hardware_mode(&device_id, None)?;
        core.apply_now()?;
        if !cli.json {
            println!("{device_id}: control por software (modo directo)");
        }
        return Ok(());
    }

    if let Some(text) = &cli.hardware_mode {
        if entry.meta.modes.is_empty() {
            return Err(format!("{device_id} no tiene modos nativos"));
        }
        let mode_index = text
            .parse::<usize>()
            .ok()
            .filter(|index| *index < entry.meta.modes.len())
            .or_else(|| {
                entry
                    .meta
                    .modes
                    .iter()
                    .position(|mode| mode.name.eq_ignore_ascii_case(text))
            })
            .ok_or_else(|| format!("modo nativo desconocido: {text}"))?;
        let mode_name = entry.meta.modes[mode_index].name.clone();
        core.set_hardware_mode(&device_id, Some(mode_index))?;
        if !cli.json {
            println!("{device_id}: modo nativo {mode_name}");
        }
        return Ok(());
    }

    if cli.color.is_none() && cli.brightness.is_none() && cli.mode.is_none() {
        if !cli.json {
            println!(
                "{index}  {device_id}  {}  [{}] {} · {} LEDs / {} zonas",
                entry.meta.name,
                entry.meta.backend.label(),
                entry.meta.device_type.label(),
                entry.meta.led_count(),
                zone_count
            );
            for (zone_index, zone) in entry.meta.zones.iter().enumerate() {
                println!(
                    "      zona {zone_index}: {} (LEDs {}..{})",
                    zone.name,
                    zone.start,
                    zone.start + zone.count
                );
            }
        }
        return Ok(());
    }

    let zones = match cli.zone {
        Some(zone) if zone < zone_count => vec![zone],
        Some(zone) => {
            return Err(format!(
                "zona {zone} fuera de rango (0..{})",
                zone_count.saturating_sub(1)
            ))
        }
        None => (0..zone_count).collect(),
    };
    if zones.is_empty() {
        return Err(format!("{device_id} no tiene zonas"));
    }

    let colors = match &cli.color {
        Some(text) => Some(parse_colors(text)?),
        None => None,
    };
    let mode = cli.mode.map(LedMode::from);
    let brightness = cli.brightness.map(|value| value.min(100));

    for (position, zone) in zones.iter().enumerate() {
        let mut state = core.zone_state(&device_id, *zone).unwrap_or_default();
        if let Some(colors) = &colors {
            state.color = colors[if colors.len() == 1 {
                0
            } else {
                position % colors.len()
            }];
        }
        if let Some(mode) = mode {
            state.mode = mode;
        }
        if let Some(brightness) = brightness {
            state.brightness = brightness;
        }
        core.set_zone(&device_id, *zone, state);
    }

    if !cli.json {
        println!("{device_id}: {} zona(s) actualizadas", zones.len());
    }
    Ok(())
}

fn parse_colors(text: &str) -> Result<Vec<ColorRgb>, String> {
    let colors = text
        .split(',')
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .map(|part| ColorRgb::from_hex(part).ok_or_else(|| format!("color inválido: {part}")))
        .collect::<Result<Vec<_>, _>>()?;

    if colors.is_empty() {
        Err("no hay ningún color en --color".to_owned())
    } else {
        Ok(colors)
    }
}

fn run_probe(cli: Cli) -> Result<(), String> {
    if cli.mock {
        return Err("--probe necesita hardware real; no lo combines con --mock".to_owned());
    }

    let mut core = Core::bootstrap(false, false);
    for warning in &core.warnings {
        tracing::warn!("{warning}");
        if !cli.json {
            println!("aviso: {warning}");
        }
    }

    let count = core.devices.entries().len();
    if count == 0 {
        println!("No se detectó hardware RGB.");
        core.shutdown();
        return Ok(());
    }

    let outcomes = core.devices.probe();

    if cli.json {
        let values = outcomes
            .iter()
            .map(|outcome| {
                serde_json::json!({
                    "device": outcome.device_id,
                    "name": outcome.device_name,
                    "zone": outcome.zone,
                    "written": outcome.written.to_hex(),
                    "write_ok": outcome.write.is_ok(),
                    "write_error": outcome.write.as_ref().err().map(|error| error.to_string()),
                    "read": outcome.read.as_ref().ok().map(|color| color.to_hex()),
                    "read_error": outcome.read.as_ref().err().map(|error| error.to_string()),
                })
            })
            .collect::<Vec<_>>();
        println!(
            "{}",
            serde_json::to_string_pretty(&values).unwrap_or_else(|_| "[]".to_owned())
        );
    } else {
        println!("Comprobando {count} dispositivo(s): se escribe un color y se lee de vuelta.");
        println!(
            "{:<34} {:>4}  {:>8}  {:<28} {}",
            "dispositivo", "zona", "escrito", "estado", "leído"
        );

        for outcome in &outcomes {
            let write = match &outcome.write {
                Ok(()) => "escritura OK".to_owned(),
                Err(error) => format!("error: {error}"),
            };
            let read = match &outcome.read {
                Ok(color) => color.to_hex(),
                Err(error) => {
                    if outcome.write.is_ok() {
                        format!("sin lectura ({error})")
                    } else {
                        "-".to_owned()
                    }
                }
            };

            println!(
                "{:<34} {:>4}  {:>8}  {:<28} {}",
                truncate(&outcome.device_name, 34),
                outcome.zone,
                outcome.written.to_hex(),
                write,
                read
            );
            tracing::info!(
                device = %outcome.device_id,
                zone = outcome.zone,
                written = %outcome.written.to_hex(),
                read = %read,
                "probe"
            );
        }
    }

    let failures = outcomes
        .iter()
        .filter(|outcome| outcome.write.is_err())
        .count();

    if let Err(error) = core.reload_and_apply() {
        println!("No se pudo restaurar el estado guardado: {error}");
    }
    core.shutdown();

    if failures > 0 {
        Err(format!(
            "{failures} zona(s) no aceptaron la escritura de prueba"
        ))
    } else {
        println!("Comprobación terminada. Se restauró el estado de config.json.");
        Ok(())
    }
}

fn truncate(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_owned();
    }
    let short: String = text.chars().take(max.saturating_sub(1)).collect();
    format!("{short}…")
}

fn run_headless(cli: Cli) -> Result<(), String> {
    let stays_in_tray = cli.stays_in_tray();
    let core = Arc::new(Core::bootstrap(cli.mock, stays_in_tray));

    for warning in &core.warnings {
        tracing::warn!("{warning}");
    }
    core.start_services();

    if stays_in_tray {
        tracing::info!(
            "modo bandeja: {} dispositivos, intervalo {} ms",
            core.devices.entries().len(),
            core.devices.bus_interval().as_millis()
        );
        #[cfg(windows)]
        let _ = &core;
        let result = ui::tray::run_headless(&core);
        if let Ok(mut core) = Arc::try_unwrap(core) {
            core.shutdown();
        }
        result
    } else {
        tracing::info!(
            "estado aplicado una vez: {} dispositivos",
            core.devices.entries().len()
        );
        if let Ok(mut core) = Arc::try_unwrap(core) {
            core.shutdown();
        }
        Ok(())
    }
}

fn current_exe() -> Result<PathBuf, String> {
    std::env::current_exe().map_err(|error| format!("no se pudo localizar el ejecutable: {error}"))
}

/// Refleja en `config.json` lo que se acaba de registrar desde la CLI, para
/// que la GUI sepa que el inicio automático ya está decidido.
fn persist_startup_prefs(
    enabled: bool,
    method: config::schema::StartupMethod,
) -> Result<(), String> {
    let path = config::config_path();
    let Some(mut config) = config::load(&path)? else {
        return Ok(());
    };
    config.startup.enabled = enabled;
    config.startup.method = method;
    config.startup.configured = true;
    config.startup.registered_exe = std::env::current_exe()
        .ok()
        .map(|exe| exe.display().to_string());
    config::save(&path, &config)
}

#[cfg(windows)]
fn attach_console() {
    use windows::Win32::System::Console::{AttachConsole, ATTACH_PARENT_PROCESS};
    unsafe {
        let _ = AttachConsole(ATTACH_PARENT_PROCESS);
    }
}

#[derive(Clone)]
struct LogSink(Arc<Mutex<Option<std::fs::File>>>);

impl std::io::Write for LogSink {
    fn write(&mut self, buffer: &[u8]) -> std::io::Result<usize> {
        match self.0.lock().as_mut() {
            Some(file) => file.write(buffer),
            None => std::io::stderr().write(buffer),
        }
    }

    fn flush(&mut self) -> std::io::Result<()> {
        match self.0.lock().as_mut() {
            Some(file) => file.flush(),
            None => std::io::stderr().flush(),
        }
    }
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for LogSink {
    type Writer = LogSink;

    fn make_writer(&'a self) -> Self::Writer {
        self.clone()
    }
}

fn init_logging() {
    let path = config::log_path();
    const MAX_LOG_BYTES: u64 = 2 * 1024 * 1024;

    if let Ok(metadata) = std::fs::metadata(&path) {
        if metadata.len() > MAX_LOG_BYTES {
            let backup = path.with_extension("log.1");
            let _ = std::fs::remove_file(&backup);
            let _ = std::fs::rename(&path, &backup);
        }
    }

    let file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .ok();

    if file.is_none() {
        eprintln!(
            "rgb-lite: no se pudo abrir el log en {}; se usará stderr",
            path.display()
        );
    }

    let sink = LogSink(Arc::new(Mutex::new(file)));
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));

    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(sink)
        .with_ansi(false)
        .with_target(true)
        .try_init();

    tracing::debug!("log en {}", path.display());
}
