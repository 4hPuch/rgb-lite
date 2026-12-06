//! Acceso SMBus mediante PawnIO.
//!
//! PawnIO es un driver firmado que expone operaciones de bajo nivel a procesos
//! de usuario. rgb-lite incluye su runtime (`PawnIOLib.dll`) y el módulo
//! `SmbusPIIX4.bin` para los controladores AMD/ATI; no necesita OpenRGB ni
//! WinRing0.
//!
//! El DLL y el módulo se extraen a una carpeta temporal la primera vez y se
//! cargan desde ahí. Ambos son software independiente de OpenRGB (PawnIO,
//! LGPL-2.1); consulta `THIRD_PARTY_NOTICES.md`.

#![cfg(windows)]

use std::ffi::c_void;
use std::os::windows::ffi::OsStrExt;
use std::path::PathBuf;
use std::sync::OnceLock;

use parking_lot::Mutex;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{CloseHandle, HANDLE, HMODULE, WAIT_ABANDONED, WAIT_OBJECT_0};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows::Win32::System::Threading::{CreateMutexW, ReleaseMutex, WaitForSingleObject};

use crate::hal::smbus::SmbusTransport;
use crate::hal::HalError;

const PAWNIO_DLL: &[u8] = include_bytes!("../../assets/pawnio/PawnIOLib.dll");
const PIIX4_BLOB: &[u8] = include_bytes!("../../assets/pawnio/SmbusPIIX4.bin");
const AMDFAMILY17_BLOB: &[u8] = include_bytes!("../../assets/pawnio/AMDFamily17.bin");

// 0 = siempre ocupado (busy-wait), 1 = ocupado en esperas cortas, 2 = dormir
// siempre. Dormir añade ~50 ms por transacción y hacía que detectar la RAM
// tardara más de 10 s. Las esperas son de microsegundos; ocupar la CPU durante
// la transacción es más rápido y no afecta al resto del sistema.
const PAWNIO_SLEEPMODE_ALWAYSBUSY: u64 = 0;

/// Mutex global que comparten los programas que hablan con el SMBus del
/// chipset. PawnIO lo documenta y otros fabricantes (MSI Center, Aura) lo
/// respetan, así que tomarlo evita transacciones cruzadas.
const SMBUS_MUTEX_NAME: PCWSTR = w!("Global\\Access_SMBUS.HTP.Method");

struct SmbusMutex(HANDLE);

impl SmbusMutex {
    fn acquire() -> Option<Self> {
        let handle = unsafe { CreateMutexW(None, false, SMBUS_MUTEX_NAME) }.ok()?;
        let status = unsafe { WaitForSingleObject(handle, 2_000) };
        if status == WAIT_OBJECT_0 || status == WAIT_ABANDONED {
            Some(Self(handle))
        } else {
            unsafe {
                let _ = CloseHandle(handle);
            }
            None
        }
    }
}

impl Drop for SmbusMutex {
    fn drop(&mut self) {
        unsafe {
            let _ = ReleaseMutex(self.0);
            let _ = CloseHandle(self.0);
        }
    }
}

const PCI_MUTEX_NAME: PCWSTR = w!("Global\\Access_PCI");

struct PciMutex(HANDLE);

impl PciMutex {
    fn acquire() -> Option<Self> {
        let handle = unsafe { CreateMutexW(None, false, PCI_MUTEX_NAME) }.ok()?;
        let status = unsafe { WaitForSingleObject(handle, 500) };
        if status == WAIT_OBJECT_0 || status == WAIT_ABANDONED {
            Some(Self(handle))
        } else {
            unsafe {
                let _ = CloseHandle(handle);
            }
            None
        }
    }
}

impl Drop for PciMutex {
    fn drop(&mut self) {
        unsafe {
            let _ = ReleaseMutex(self.0);
            let _ = CloseHandle(self.0);
        }
    }
}

type HResult = i32;
type PawnHandle = *mut c_void;

type FnOpen = unsafe extern "system" fn(*mut PawnHandle) -> HResult;
type FnLoad = unsafe extern "system" fn(PawnHandle, *const u8, usize) -> HResult;
type FnExecute = unsafe extern "system" fn(
    PawnHandle,
    *const u8,
    *const u64,
    usize,
    *mut u64,
    usize,
    *mut usize,
) -> HResult;
type FnClose = unsafe extern "system" fn(PawnHandle) -> HResult;

struct PawnIoApi {
    open: FnOpen,
    load: FnLoad,
    execute: FnExecute,
    close: FnClose,
}

// Las funciones de PawnIO son seguras de llamar desde cualquier hilo; el
// acceso al bus se serializa aparte.
unsafe impl Send for PawnIoApi {}
unsafe impl Sync for PawnIoApi {}

static API: OnceLock<Result<PawnIoApi, String>> = OnceLock::new();
static SMBUS_LOCK: Mutex<()> = Mutex::new(());

fn api() -> Result<&'static PawnIoApi, String> {
    API.get_or_init(load_api)
        .as_ref()
        .map_err(|error| error.clone())
}

fn load_api() -> Result<PawnIoApi, String> {
    let dll_path = extract_dll()?;
    let wide: Vec<u16> = dll_path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();

    let module = unsafe { LoadLibraryW(PCWSTR(wide.as_ptr())) }
        .map_err(|error| format!("no se pudo cargar PawnIOLib.dll: {error}"))?;

    // El módulo se queda cargado durante toda la vida del proceso.
    let _ = MODULE.set(module.0 as usize);

    let open = resolve(module, b"pawnio_open\0")?;
    let load = resolve(module, b"pawnio_load\0")?;
    let execute = resolve(module, b"pawnio_execute\0")?;
    let close = resolve(module, b"pawnio_close\0")?;

    Ok(PawnIoApi {
        open,
        load,
        execute,
        close,
    })
}

static MODULE: OnceLock<usize> = OnceLock::new();

fn resolve<T: Copy>(module: HMODULE, name: &[u8]) -> Result<T, String> {
    let procedure = unsafe { GetProcAddress(module, windows::core::PCSTR(name.as_ptr())) }
        .ok_or_else(|| {
            let text = String::from_utf8_lossy(&name[..name.len().saturating_sub(1)]);
            format!("PawnIOLib.dll no exporta {text}")
        })?;

    debug_assert_eq!(std::mem::size_of::<T>(), std::mem::size_of::<usize>());
    Ok(unsafe { std::mem::transmute_copy(&procedure) })
}

fn extract_dll() -> Result<PathBuf, String> {
    let directory = std::env::temp_dir().join("rgb-lite-pawnio");
    std::fs::create_dir_all(&directory)
        .map_err(|error| format!("no se pudo crear {}: {error}", directory.display()))?;

    let path = directory.join("PawnIOLib.dll");
    let needs_write = std::fs::metadata(&path)
        .map(|metadata| metadata.len() != PAWNIO_DLL.len() as u64)
        .unwrap_or(true);

    if needs_write {
        std::fs::write(&path, PAWNIO_DLL)
            .map_err(|error| format!("no se pudo extraer PawnIOLib.dll: {error}"))?;
    }

    Ok(path)
}

/// Comprueba que el runtime embebido se carga y que el SMBus PIIX4 responde.
/// Lo usa `--doctor`; no escribe nada.
pub fn runtime_status() -> Result<String, String> {
    let _api = api()?;
    match PawnIoSmbus::open(0) {
        Ok(_) => Ok("PawnIOLib cargada y SMBus PIIX4 accesible".to_owned()),
        Err(error) => Err(format!("runtime cargado, pero {error}")),
    }
}

/// Lectura de la temperatura Tctl de una CPU AMD Zen (Family 17h-1Ah).
/// Usa el módulo `AMDFamily17.bin` de PawnIO y el registro SMN 0x00059800.
pub struct CpuTemperature {
    handle: PawnHandle,
}

impl CpuTemperature {
    pub fn open() -> Result<Self, String> {
        let api = api()?;
        let mut handle: PawnHandle = std::ptr::null_mut();
        let status = unsafe { (api.open)(&mut handle) };
        if status != 0 {
            return Err(hresult_message(
                status,
                "no se pudo abrir PawnIO para leer la CPU",
            ));
        }
        let load = unsafe { (api.load)(handle, AMDFAMILY17_BLOB.as_ptr(), AMDFAMILY17_BLOB.len()) };
        if load != 0 {
            unsafe {
                let _ = (api.close)(handle);
            }
            return Err(hresult_message(
                load,
                "PawnIO no pudo cargar AMDFamily17.bin (¿CPU AMD Zen?)",
            ));
        }
        Ok(Self { handle })
    }

    pub fn read(&self) -> Result<f32, String> {
        let api = api()?;
        let _pci = PciMutex::acquire().ok_or_else(|| "Access_PCI ocupado".to_owned())?;
        let mut output = [0u64; 1];
        let mut returned = 0usize;
        let name = b"ioctl_read_smn\0";
        let input = [0x0005_9800u64];
        let status = unsafe {
            (api.execute)(
                self.handle,
                name.as_ptr(),
                input.as_ptr(),
                input.len(),
                output.as_mut_ptr(),
                1,
                &mut returned,
            )
        };
        if status != 0 {
            return Err(hresult_message(status, "PawnIO no pudo leer el SMN"));
        }
        let raw = output[0] as u32;
        let mut temperature = ((raw >> 21) & 0x7ff) as f32 * 0.125;
        if raw & (1 << 19) != 0 {
            temperature -= 49.0;
        }
        if (10.0..=125.0).contains(&temperature) {
            Ok(temperature)
        } else {
            Err(format!(
                "temperatura de CPU fuera de rango ({temperature:.1} °C)"
            ))
        }
    }
}

impl Drop for CpuTemperature {
    fn drop(&mut self) {
        if let Ok(api) = api() {
            unsafe {
                let _ = (api.close)(self.handle);
            }
        }
    }
}

/// Acceso al SMBus del chipset AMD (PIIX4) a través de PawnIO.
pub struct PawnIoSmbus {
    handle: PawnHandle,
    port: u8,
}

// El handle solo se usa mientras el `Mutex` del transporte está tomado.
unsafe impl Send for PawnIoSmbus {}

impl PawnIoSmbus {
    /// Abre el bus SMBus `port` (0 o 1 en los chipset AMD).
    pub fn open(port: u8) -> Result<Self, HalError> {
        let api = api().map_err(HalError::Unavailable)?;

        let mut handle: PawnHandle = std::ptr::null_mut();
        let status = unsafe { (api.open)(&mut handle) };
        if status != 0 {
            return Err(HalError::Unavailable(hresult_message(
                status,
                "no se pudo abrir PawnIO. Ejecuta rgb-lite como administrador \
                 (o usa la tarea elevada) e instala PawnIO",
            )));
        }

        let load = unsafe { (api.load)(handle, PIIX4_BLOB.as_ptr(), PIIX4_BLOB.len()) };
        if load != 0 {
            unsafe {
                let _ = (api.close)(handle);
            }
            return Err(HalError::Unavailable(hresult_message(
                load,
                "PawnIO no pudo cargar el módulo SmbusPIIX4.bin",
            )));
        }

        let mut smbus = Self { handle, port };
        smbus.execute("ioctl_set_sleep_mode", &[PAWNIO_SLEEPMODE_ALWAYSBUSY], 0)?;
        {
            let _mutex = SmbusMutex::acquire();
            smbus.select_port()?;
        }

        tracing::info!(port, "SMBus AMD listo mediante PawnIO");
        Ok(smbus)
    }

    fn select_port(&mut self) -> Result<(), HalError> {
        self.execute("ioctl_piix4_port_sel", &[self.port as u64], 1)?;
        Ok(())
    }

    fn execute(
        &mut self,
        name: &str,
        input: &[u64],
        output_size: usize,
    ) -> Result<Vec<u64>, HalError> {
        let api = api().map_err(HalError::Unavailable)?;
        let mut output = vec![0u64; output_size.max(1)];
        let mut returned = 0usize;
        let name = format!("{name}\0");

        let status = unsafe {
            (api.execute)(
                self.handle,
                name.as_ptr(),
                input.as_ptr(),
                input.len(),
                output.as_mut_ptr(),
                output_size,
                &mut returned,
            )
        };

        if status != 0 {
            return Err(HalError::Transport(hresult_message(
                status,
                &format!("PawnIO rechazó {name}"),
            )));
        }

        output.truncate(returned.min(output_size));
        Ok(output)
    }

    /// Ejecuta un `i2c_smbus_xfer` de PawnIO.
    ///
    /// `data` se empaqueta como el `union i2c_smbus_data` de 34 bytes que
    /// espera el módulo (5 celdas de 64 bits).
    fn xfer(
        &mut self,
        address: u8,
        read: bool,
        command: u8,
        size: u8,
        data: &[u8],
    ) -> Result<Vec<u8>, HalError> {
        let _guard = SMBUS_LOCK.lock();
        let _mutex = SmbusMutex::acquire();
        self.select_port()?;

        let mut cells = [0u64; 5];
        {
            let bytes = unsafe {
                std::slice::from_raw_parts_mut(
                    cells.as_mut_ptr() as *mut u8,
                    cells.len() * std::mem::size_of::<u64>(),
                )
            };
            let count = data.len().min(bytes.len());
            bytes[..count].copy_from_slice(&data[..count]);
        }

        let input = [
            address as u64,
            read as u64,
            command as u64,
            size as u64,
            cells[0],
            cells[1],
            cells[2],
            cells[3],
            cells[4],
        ];

        let output = self.execute("ioctl_smbus_xfer", &input, 5)?;
        let mut result = vec![0u8; output.len() * 8];
        unsafe {
            std::ptr::copy_nonoverlapping(
                output.as_ptr() as *const u8,
                result.as_mut_ptr(),
                result.len(),
            );
        }
        Ok(result)
    }
}

impl Drop for PawnIoSmbus {
    fn drop(&mut self) {
        if let Ok(api) = api() {
            unsafe {
                let _ = (api.close)(self.handle);
            }
        }
    }
}

impl SmbusTransport for PawnIoSmbus {
    fn read_byte(&mut self, address: u8) -> Result<u8, HalError> {
        let output = self.xfer(address, true, 0, 1, &[])?;
        output
            .first()
            .copied()
            .ok_or_else(|| HalError::Transport("SMBus devolvió una respuesta vacía".to_owned()))
    }

    fn read_byte_data(&mut self, address: u8, command: u8) -> Result<u8, HalError> {
        let output = self.xfer(address, true, command, 2, &[])?;
        output
            .first()
            .copied()
            .ok_or_else(|| HalError::Transport("SMBus devolvió una respuesta vacía".to_owned()))
    }

    fn write_byte(&mut self, address: u8, value: u8) -> Result<(), HalError> {
        self.xfer(address, false, value, 1, &[value])?;
        Ok(())
    }

    fn write_byte_data(&mut self, address: u8, command: u8, value: u8) -> Result<(), HalError> {
        self.xfer(address, false, command, 2, &[value])?;
        Ok(())
    }

    fn write_word_data(&mut self, address: u8, command: u8, value: u16) -> Result<(), HalError> {
        self.xfer(address, false, command, 3, &value.to_le_bytes())?;
        Ok(())
    }

    fn write_block_data(&mut self, address: u8, command: u8, data: &[u8]) -> Result<(), HalError> {
        let length = data.len().min(32) as u8;
        let mut buffer = Vec::with_capacity(length as usize + 1);
        buffer.push(length);
        buffer.extend_from_slice(&data[..length as usize]);
        self.xfer(address, false, command, 5, &buffer)?;
        Ok(())
    }
}

fn hresult_message(status: i32, context: &str) -> String {
    let code = status as u32;
    let hint = match code {
        0x8007_0005 => " (acceso denegado: hace falta elevación)",
        0x8007_0006 => " (handle inválido)",
        0x8007_0032 => " (el módulo no es compatible con este chipset)",
        _ => "",
    };
    format!("{context}: HRESULT 0x{code:08X}{hint}")
}
