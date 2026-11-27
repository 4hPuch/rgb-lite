//! Backend SMBus/I2C modular.
//!
//! # Estado de esta implementación
//!
//! Windows no permite SMBus desde user mode sin un driver firmado. `WinRing0`
//! está bloqueado por Windows Defender y no se usa aquí. El camino previsto es
//! **PawnIO**, que expone operaciones de bajo nivel con un módulo firmado y se
//! puede cargar desde user mode.
//!
//! Este archivo deja:
//! - el trait [`SmbusTransport`] que implementa cualquier transporte real;
//! - [`PawnIoSmbus`], la detección de PawnIO y un adaptador *scaffold* que
//!   devuelve un error claro mientras no exista el módulo concreto;
//! - la documentación de los pasos para completarlo sin tocar el resto del
//!   proyecto.
//!
//! Ninguna ruta de este archivo escribe en puertos de E/S directamente. Si
//! PawnIO no está disponible, el programa sigue funcionando con HID y mock.

use std::path::PathBuf;

use crate::hal::HalError;

/// Operaciones mínimas que necesita un driver RGB SMBus.
#[allow(dead_code)]
pub trait SmbusTransport: Send {
    fn write_byte(&mut self, address: u8, command: u8, value: u8) -> Result<(), HalError>;
    fn write_block(&mut self, address: u8, command: u8, data: &[u8]) -> Result<(), HalError>;
    fn read_byte(&mut self, address: u8, command: u8) -> Result<u8, HalError>;
}

/// Adaptador PawnIO.
///
/// Para hacerlo real:
/// 1. Instala el driver PawnIO (servicio + `PawnIO.sys` firmado).
/// 2. Coloca `PawnIO.dll` junto al `.exe` o en `System32`, y el módulo
///    SMBus (`*.bin`) que corresponda a tu chipset.
/// 3. Sustituye los cuerpos de `write_byte`/`write_block`/`read_byte` por las
///    llamadas al módulo (`pawnio_open`, `pawnio_load`, `pawnio_execute`,
///    `pawnio_close`) mediante `LoadLibraryW`/`GetProcAddress`.
/// 4. Abre el dispositivo con el `--apply` de una tarea elevada o ejecuta
///    `rgb-lite.exe` como administrador una vez.
///
/// Los nombres de registro y el protocolo de cada módulo RAM (ENE, Corsair,
/// etc.) son específicos del fabricante. El driver de `drivers/ram_i2c.rs`
/// solo compone los bytes; aquí se resuelve el transporte.
#[allow(dead_code)]
pub struct PawnIoSmbus {
    #[allow(dead_code)]
    bus: u8,
    #[allow(dead_code)]
    module: PathBuf,
}

impl PawnIoSmbus {
    /// Busca el runtime de PawnIO en las ubicaciones habituales.
    pub fn detect() -> Option<PathBuf> {
        let mut candidates = Vec::new();

        if let Ok(exe) = std::env::current_exe() {
            if let Some(dir) = exe.parent() {
                candidates.push(dir.join("PawnIO.dll"));
                candidates.push(dir.join("PawnIO.sys"));
            }
        }

        if let Some(system_root) = std::env::var_os("SystemRoot") {
            let system_root = PathBuf::from(system_root);
            candidates.push(system_root.join("System32").join("PawnIO.dll"));
            candidates.push(
                system_root
                    .join("System32")
                    .join("drivers")
                    .join("PawnIO.sys"),
            );
        }

        candidates.into_iter().find(|path| path.exists())
    }

    /// Abre un adaptador SMBus.
    ///
    /// Hoy devuelve `Unavailable` con un mensaje accionable: la detección es
    /// real, la ejecución del módulo todavía no está implementada. Esto evita
    /// escribir a ciegas en un bus que puede colgar el equipo.
    pub fn open(bus: u8) -> Result<Self, HalError> {
        let message = match Self::detect() {
            Some(module) => format!(
                "PawnIO detectado en {}; falta cargar el módulo SMBus específico. \
                 Edita src/hal/smbus.rs para conectar tu módulo y los registros del fabricante.",
                module.display()
            ),
            None => {
                "PawnIO no está instalado (o PawnIO.dll no está junto al .exe ni en System32). \
                     Sin PawnIO no hay acceso SMBus seguro; HID y --mock siguen funcionando."
                    .to_owned()
            }
        };
        let _ = bus;
        Err(HalError::Unavailable(message))
    }

    #[allow(dead_code)]
    pub fn bus(&self) -> u8 {
        self.bus
    }

    #[allow(dead_code)]
    pub fn module(&self) -> &PathBuf {
        &self.module
    }
}

impl SmbusTransport for PawnIoSmbus {
    fn write_byte(&mut self, _address: u8, _command: u8, _value: u8) -> Result<(), HalError> {
        Err(HalError::Unsupported(
            "transporte PawnIO sin módulo SMBus conectado".to_owned(),
        ))
    }

    fn write_block(&mut self, _address: u8, _command: u8, _data: &[u8]) -> Result<(), HalError> {
        Err(HalError::Unsupported(
            "transporte PawnIO sin módulo SMBus conectado".to_owned(),
        ))
    }

    fn read_byte(&mut self, _address: u8, _command: u8) -> Result<u8, HalError> {
        Err(HalError::Unsupported(
            "transporte PawnIO sin módulo SMBus conectado".to_owned(),
        ))
    }
}
