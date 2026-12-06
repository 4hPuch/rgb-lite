//! Argumentos de línea de comandos.

use clap::{Parser, ValueEnum};

use crate::config::schema::StartupMethod;
use crate::hal::LedMode;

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

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum ModeArg {
    Static,
    Off,
    Breathing,
    Rainbow,
    Wave,
    Gradient,
    Comet,
    Chase,
}

impl From<ModeArg> for LedMode {
    fn from(value: ModeArg) -> Self {
        match value {
            ModeArg::Static => Self::Static,
            ModeArg::Off => Self::Off,
            ModeArg::Breathing => Self::Breathing,
            ModeArg::Rainbow => Self::Rainbow,
            ModeArg::Wave => Self::Wave,
            ModeArg::Gradient => Self::Gradient,
            ModeArg::Comet => Self::Comet,
            ModeArg::Chase => Self::Chase,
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

    /// Escribe un color de prueba en cada zona y lo lee de vuelta (RAM/GPU).
    #[arg(long)]
    pub probe: bool,

    /// No pide elevación al abrir la GUI (la RAM por SMBus no estará disponible).
    #[arg(long)]
    pub no_elevate: bool,

    /// Lista los dispositivos detectados y sale.
    #[arg(long)]
    pub list_devices: bool,

    /// Dispositivo por ID o índice para las opciones de color/modo/brillo.
    #[arg(long, value_name = "ID")]
    pub device: Option<String>,

    /// Aplica color/brillo/modo a todos los dispositivos activos.
    #[arg(long, conflicts_with_all = ["device", "zone"])]
    pub all: bool,

    /// Zona concreta (por defecto, todas las del dispositivo).
    #[arg(long, value_name = "N")]
    pub zone: Option<usize>,

    /// Color #RRGGBB o lista separada por comas (#RRGGBB,#RRGGBB).
    #[arg(long, value_name = "HEX")]
    pub color: Option<String>,

    /// Brillo de 0 a 100.
    #[arg(long, value_name = "0-100")]
    pub brightness: Option<u8>,

    /// Modo de efecto.
    #[arg(long, value_enum)]
    pub mode: Option<ModeArg>,

    /// Activa un modo nativo del firmware por nombre o índice.
    #[arg(long, value_name = "NOMBRE|N", conflicts_with = "software_mode")]
    pub hardware_mode: Option<String>,

    /// Vuelve al control por software (modo directo).
    #[arg(long, conflicts_with = "hardware_mode")]
    pub software_mode: bool,

    /// Guarda los cambios en config.json.
    #[arg(long)]
    pub save: bool,

    /// Lista los perfiles guardados y sale.
    #[arg(long)]
    pub list_profiles: bool,

    /// Guarda el estado actual como perfil.
    #[arg(long, value_name = "NOMBRE")]
    pub save_profile: Option<String>,

    /// Borra un perfil guardado.
    #[arg(long, value_name = "NOMBRE")]
    pub delete_profile: Option<String>,

    /// Carga un perfil y lo aplica.
    #[arg(long, value_name = "NOMBRE")]
    pub profile: Option<String>,

    /// Salida JSON para --list-devices y --probe.
    #[arg(long)]
    pub json: bool,

    /// Lee y muestra el color actual de cada zona (diagnóstico).
    #[arg(long)]
    pub read: bool,

    /// Diagnóstico del entorno: configuración, permisos, PawnIO, NVAPI, HID.
    #[arg(long)]
    pub doctor: bool,
}

impl Cli {
    /// No abre ventana: aplica y termina, o queda en bandeja.
    pub fn headless(&self) -> bool {
        self.apply || self.tray || self.apply_exit || self.probe || self.doctor || self.wants_cli()
    }

    /// Permanece residente en la bandeja tras aplicar.
    pub fn stays_in_tray(&self) -> bool {
        self.tray && !self.apply_exit
    }

    /// Hay una operación de CLI distinta de la GUI/bandeja.
    pub fn wants_cli(&self) -> bool {
        self.list_devices
            || self.doctor
            || self.device.is_some()
            || self.all
            || self.zone.is_some()
            || self.color.is_some()
            || self.brightness.is_some()
            || self.mode.is_some()
            || self.hardware_mode.is_some()
            || self.software_mode
            || self.save
            || self.list_profiles
            || self.save_profile.is_some()
            || self.delete_profile.is_some()
            || self.profile.is_some()
            || self.read
    }

    /// La operación necesita detectar hardware (y por tanto puede necesitar
    /// elevación para la RAM).
    pub fn needs_hardware(&self) -> bool {
        self.list_devices
            || self.device.is_some()
            || self.all
            || self.zone.is_some()
            || self.color.is_some()
            || self.brightness.is_some()
            || self.mode.is_some()
            || self.hardware_mode.is_some()
            || self.software_mode
            || self.profile.is_some()
            || self.read
    }
}
