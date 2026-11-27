#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

//! rgb-lite: controlador RGB mínimo para Windows.
//!
//! - GUI nativa con egui.
//! - `--apply` / `--tray` headless para el inicio automático.
//! - `--mock` para probar sin hardware.
//! - Configuración portable en `config.json` junto al ejecutable.

mod cli;
mod config;
mod controller;
mod drivers;
mod engine;
mod hal;
mod ui;

use std::path::PathBuf;
use std::sync::Arc;

use clap::Parser;
use parking_lot::Mutex;
use tracing_subscriber::EnvFilter;

use cli::Cli;
use config::startup;
use controller::Core;

fn main() {
    #[cfg(windows)]
    attach_console();

    init_logging();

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
    if cli.register_startup.is_some() && cli.unregister_startup {
        return Err("--register-startup y --unregister-startup no se pueden combinar".to_owned());
    }

    let mut did_startup_action = false;

    if let Some(target) = cli.register_startup {
        let exe = current_exe()?;
        let message = startup::set_startup(true, target.into(), &exe, cli.mock)?;
        tracing::info!("{message}");
        println!("{message}");
        did_startup_action = true;
    }

    if cli.unregister_startup {
        let exe = current_exe()?;
        let message =
            startup::set_startup(false, config::schema::StartupMethod::Run, &exe, cli.mock)?;
        tracing::info!("{message}");
        println!("{message}");
        did_startup_action = true;
    }

    if did_startup_action && !cli.headless() {
        return Ok(());
    }

    if cli.headless() {
        run_headless(cli)
    } else {
        ui::window::run(cli.mock)
    }
}

fn run_headless(cli: Cli) -> Result<(), String> {
    let stays_in_tray = cli.stays_in_tray();
    let mut core = Core::bootstrap(cli.mock, stays_in_tray);

    for warning in &core.warnings {
        tracing::warn!("{warning}");
    }

    if stays_in_tray {
        tracing::info!(
            "modo bandeja: {} dispositivos, intervalo {} ms",
            core.devices.entries().len(),
            core.devices.bus_interval().as_millis()
        );
        let result = ui::tray::run_headless(&mut core);
        core.shutdown();
        result
    } else {
        tracing::info!(
            "estado aplicado una vez: {} dispositivos",
            core.devices.entries().len()
        );
        core.shutdown();
        Ok(())
    }
}

fn current_exe() -> Result<PathBuf, String> {
    std::env::current_exe().map_err(|error| format!("no se pudo localizar el ejecutable: {error}"))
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
