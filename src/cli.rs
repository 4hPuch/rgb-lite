//! Argumentos de línea de comandos.

use clap::{Parser, ValueEnum};

use crate::config::schema::StartupMethod;

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum StartupTarget {
    /// HKCU\...\Run, sin administrador.
    Run,
    /// Tarea programada con /RL HIGHEST.
    Task,
}

impl From<StartupTarget> for StartupMethod {
    fn from(value: StartupTarget) -> Self {
        match value {
            StartupTarget::Run => Self::Run,
            StartupTarget::Task => Self::Task,
        }
    }
}

#[derive(Parser, Debug)]
#[command(
    name = "rgb-lite",
    version,
    about = "Controlador RGB portátil para Windows con GUI, bandeja y modo headless",
    long_about = None
)]
pub struct Cli {
    /// Carga config.json, aplica el estado y sale (o queda en bandeja con --tray).
    #[arg(long)]
    pub apply: bool,

    /// Fuerza la salida después de aplicar, aunque se haya pasado --tray.
    #[arg(long)]
    pub apply_exit: bool,

    /// Queda en la bandeja del sistema sin abrir ventana. Implica --apply.
    #[arg(long)]
    pub tray: bool,

    /// Usa dispositivos simulados (2 DDR5 + hub ARGB de 6 canales).
    #[arg(long)]
    pub mock: bool,

    /// Registra el inicio automático y sale, salvo que se combine con --apply/--tray.
    #[arg(long, value_enum, value_name = "MODO")]
    pub register_startup: Option<StartupTarget>,

    /// Quita el inicio automático y sale, salvo que se combine con --apply/--tray.
    #[arg(long)]
    pub unregister_startup: bool,
}

impl Cli {
    /// No abre ventana: aplica y termina, o queda en bandeja.
    pub fn headless(&self) -> bool {
        self.apply || self.tray || self.apply_exit
    }

    /// Permanece residente en la bandeja tras aplicar.
    pub fn stays_in_tray(&self) -> bool {
        self.tray && !self.apply_exit
    }
}
