//! I2C sobre las GPU NVIDIA mediante NvAPI.
//!
//! Las tarjetas ASUS con controlador ENE exponen su RGB en el puerto I2C 1 de
//! la GPU, dirección 0x67. NvAPI (`nvapi64.dll`, instalado con el driver de
//! NVIDIA) permite leer y escribir en ese bus sin depender de OpenRGB.
//!
//! Las estructuras y los IDs de función son los de la interfaz pública
//! `NvAPI_I2CReadEx` / `NvAPI_I2CWriteEx`; no se enlaza ninguna librería.

#![cfg(windows)]

use std::ffi::c_void;
use std::sync::Arc;

use windows::core::{s, w, PCSTR};
use windows::Win32::Foundation::HMODULE;
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};

use crate::hal::smbus::SmbusTransport;
use crate::hal::HalError;

const NVAPI_INITIALIZE: u32 = 0x0150_E828;
const NVAPI_ENUM_PHYSICAL_GPUS: u32 = 0xE5AC_921F;
const NVAPI_GPU_GET_PCI_IDENTIFIERS: u32 = 0x2DDF_B66E;
const NVAPI_GPU_GET_FULL_NAME: u32 = 0xCEEE_8E9F;
const NVAPI_GPU_GET_THERMAL_SETTINGS: u32 = 0xE364_0A56;
const NVAPI_I2C_WRITE_EX: u32 = 0x283A_C65A;
const NVAPI_I2C_READ_EX: u32 = 0x4D7B_0709;

const NVAPI_OK: i32 = 0;

type FnQueryInterface = unsafe extern "system" fn(u32) -> *mut c_void;
type FnInitialize = unsafe extern "system" fn() -> i32;
type FnEnumPhysicalGpus = unsafe extern "system" fn(*mut *mut c_void, *mut i32) -> i32;
type FnGetPciIdentifiers =
    unsafe extern "system" fn(*mut c_void, *mut u32, *mut u32, *mut u32, *mut u32) -> i32;
type FnGetFullName = unsafe extern "system" fn(*mut c_void, *mut i8) -> i32;
type FnI2cWrite = unsafe extern "system" fn(*mut c_void, *mut NvI2cInfoV3, *mut u32) -> i32;
type FnI2cRead = unsafe extern "system" fn(*mut c_void, *mut NvI2cInfoV3, *mut u32) -> i32;
type FnGetThermalSettings =
    unsafe extern "system" fn(*mut c_void, u32, *mut NvGpuThermalSettings) -> i32;

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct NvThermalSensor {
    controller: u32,
    default_min_temp: u32,
    default_max_temp: u32,
    current_temp: u32,
    target: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct NvGpuThermalSettings {
    version: u32,
    count: u32,
    sensors: [NvThermalSensor; 3],
}

impl NvGpuThermalSettings {
    fn new() -> Self {
        Self {
            version: (2 << 16) | std::mem::size_of::<Self>() as u32,
            count: 0,
            sensors: [NvThermalSensor::default(); 3],
        }
    }
}

#[repr(C)]
struct NvI2cInfoV3 {
    version: u32,
    display_mask: u32,
    is_ddc_port: u8,
    i2c_dev_address: u8,
    i2c_reg_address: *const u8,
    reg_addr_size: u32,
    data: *mut u8,
    size: u32,
    i2c_speed: u32,
    i2c_speed_khz: u32,
    port_id: u8,
    is_port_id_set: u32,
}

impl NvI2cInfoV3 {
    fn new() -> Self {
        // `zeroed` también limpia el relleno de alineación. NvAPI es sensible
        // a esos bytes reservados; construirlo campo a campo deja basura.
        let mut value: Self = unsafe { std::mem::zeroed() };
        // VERSION 3 empaquetada como (version << 16) | sizeof(struct).
        value.version = (3 << 16) | std::mem::size_of::<Self>() as u32;
        value.i2c_speed = 0xFFFF;
        value.port_id = 1;
        value.is_port_id_set = 1;
        value
    }
}

/// Una GPU física con su handle de NvAPI.
#[derive(Clone)]
pub struct NvGpu {
    pub handle: usize,
    pub index: u32,
    pub name: String,
    pub device_id: u32,
    pub subsystem_id: u32,
}

pub struct NvApi {
    _module: usize,
    enum_physical_gpus: FnEnumPhysicalGpus,
    get_pci_identifiers: FnGetPciIdentifiers,
    get_full_name: FnGetFullName,
    get_thermal_settings: FnGetThermalSettings,
    i2c_write: FnI2cWrite,
    i2c_read: FnI2cRead,
}

unsafe impl Send for NvApi {}
unsafe impl Sync for NvApi {}

impl NvApi {
    /// Carga `nvapi64.dll` y resuelve solo las funciones necesarias.
    pub fn load() -> Result<Arc<Self>, String> {
        let module = unsafe { LoadLibraryW(w!("nvapi64.dll")) }
            .map_err(|error| format!("no se pudo cargar nvapi64.dll: {error}"))?;

        let query: FnQueryInterface = resolve(module, s!("nvapi_QueryInterface"))?;
        let pointer = |id: u32, name: &str| -> Result<*mut c_void, String> {
            let address = unsafe { query(id) };
            if address.is_null() {
                Err(format!("NvAPI no expone {name}"))
            } else {
                Ok(address)
            }
        };

        let initialize: FnInitialize =
            unsafe { std::mem::transmute(pointer(NVAPI_INITIALIZE, "NvAPI_Initialize")?) };
        let status = unsafe { initialize() };
        if status != NVAPI_OK {
            tracing::debug!(status, "NvAPI_Initialize devolvió un error");
        }

        let api = Self {
            _module: module.0 as usize,
            enum_physical_gpus: unsafe {
                std::mem::transmute(pointer(NVAPI_ENUM_PHYSICAL_GPUS, "NvAPI_EnumPhysicalGPUs")?)
            },
            get_pci_identifiers: unsafe {
                std::mem::transmute(pointer(
                    NVAPI_GPU_GET_PCI_IDENTIFIERS,
                    "NvAPI_GPU_GetPCIIdentifiers",
                )?)
            },
            get_full_name: unsafe {
                std::mem::transmute(pointer(NVAPI_GPU_GET_FULL_NAME, "NvAPI_GPU_GetFullName")?)
            },
            get_thermal_settings: unsafe {
                std::mem::transmute(pointer(
                    NVAPI_GPU_GET_THERMAL_SETTINGS,
                    "NvAPI_GPU_GetThermalSettings",
                )?)
            },
            i2c_write: unsafe {
                std::mem::transmute(pointer(NVAPI_I2C_WRITE_EX, "NvAPI_I2CWriteEx")?)
            },
            i2c_read: unsafe {
                std::mem::transmute(pointer(NVAPI_I2C_READ_EX, "NvAPI_I2CReadEx")?)
            },
        };

        Ok(Arc::new(api))
    }

    pub fn physical_gpus(&self) -> Vec<NvGpu> {
        let mut handles = [std::ptr::null_mut::<c_void>(); 64];
        let mut count = 0i32;

        let status = unsafe { (self.enum_physical_gpus)(handles.as_mut_ptr(), &mut count) };
        if status != NVAPI_OK || count <= 0 {
            return Vec::new();
        }

        let mut gpus = Vec::new();
        for (index, handle) in handles.into_iter().take(count as usize).enumerate() {
            if handle.is_null() {
                continue;
            }

            let mut device_id = 0u32;
            let mut subsystem_id = 0u32;
            let mut revision_id = 0u32;
            let mut extended_id = 0u32;
            let status = unsafe {
                (self.get_pci_identifiers)(
                    handle,
                    &mut device_id,
                    &mut subsystem_id,
                    &mut revision_id,
                    &mut extended_id,
                )
            };
            if status != NVAPI_OK {
                continue;
            }

            let mut name = [0i8; 64];
            let naming = unsafe { (self.get_full_name)(handle, name.as_mut_ptr()) };
            let name = if naming == NVAPI_OK {
                let bytes: Vec<u8> = name
                    .iter()
                    .take_while(|byte| **byte != 0)
                    .map(|byte| *byte as u8)
                    .collect();
                String::from_utf8_lossy(&bytes).into_owned()
            } else {
                format!("GPU NVIDIA {}", index)
            };

            gpus.push(NvGpu {
                handle: handle as usize,
                index: index as u32,
                name,
                device_id,
                subsystem_id,
            });
        }

        gpus
    }

    /// Temperatura del núcleo de la primera GPU NVIDIA.
    pub fn gpu_temperature(&self) -> Option<f32> {
        let gpu = self.physical_gpus().into_iter().next()?;
        let mut settings = NvGpuThermalSettings::new();
        let status =
            unsafe { (self.get_thermal_settings)(gpu.handle as *mut c_void, 0, &mut settings) };
        if status != NVAPI_OK {
            return None;
        }
        let count = settings.count.min(settings.sensors.len() as u32) as usize;
        settings.sensors[..count]
            .iter()
            .find(|sensor| sensor.target == 1 && sensor.current_temp > 0)
            .map(|sensor| sensor.current_temp as f32)
    }

    fn transfer(
        &self,
        gpu: &NvGpu,
        address: u8,
        write: bool,
        command: Option<u8>,
        payload: &[u8],
        read_len: usize,
    ) -> Result<Vec<u8>, HalError> {
        let mut register = command.unwrap_or(0);
        // El driver de NVIDIA espera un búfer alineado. Un `[u8; 32]` en la
        // pila no garantiza la alineación y puede devolver ceros sin error.
        let mut storage = [0u64; 4];
        let buffer = unsafe {
            std::slice::from_raw_parts_mut(
                storage.as_mut_ptr() as *mut u8,
                storage.len() * std::mem::size_of::<u64>(),
            )
        };
        let length = if write {
            let count = payload.len().min(buffer.len());
            buffer[..count].copy_from_slice(&payload[..count]);
            count
        } else {
            read_len.min(buffer.len())
        };

        let mut info = NvI2cInfoV3::new();
        info.i2c_dev_address = address << 1;
        info.i2c_reg_address = if command.is_some() {
            &mut register
        } else {
            std::ptr::null()
        };
        info.reg_addr_size = if command.is_some() { 1 } else { 0 };
        info.data = buffer.as_mut_ptr();
        info.size = length as u32;

        let mut unknown = 0u32;
        let status = unsafe {
            if write {
                (self.i2c_write)(gpu.handle as *mut c_void, &mut info, &mut unknown)
            } else {
                (self.i2c_read)(gpu.handle as *mut c_void, &mut info, &mut unknown)
            }
        };

        if status != NVAPI_OK {
            return Err(HalError::Transport(format!(
                "NvAPI I2C devolvió el estado {}",
                status
            )));
        }

        let mut result = vec![0u8; length];
        result.copy_from_slice(&buffer[..length]);
        Ok(result)
    }
}

fn resolve<T: Copy>(module: HMODULE, name: PCSTR) -> Result<T, String> {
    let procedure = unsafe { GetProcAddress(module, name) }
        .ok_or_else(|| "no se pudo resolver una función de nvapi64.dll".to_owned())?;
    debug_assert_eq!(std::mem::size_of::<T>(), std::mem::size_of::<usize>());
    Ok(unsafe { std::mem::transmute_copy(&procedure) })
}

/// Bus I2C de una GPU. Usa siempre el puerto 1, donde van los controladores RGB.
pub struct NvApiI2c {
    api: Arc<NvApi>,
    gpu: NvGpu,
}

impl NvApiI2c {
    pub fn new(api: Arc<NvApi>, gpu: NvGpu) -> Self {
        Self { api, gpu }
    }
}

impl SmbusTransport for NvApiI2c {
    fn read_byte(&mut self, address: u8) -> Result<u8, HalError> {
        let data = self.api.transfer(&self.gpu, address, false, None, &[], 1)?;
        data.first()
            .copied()
            .ok_or_else(|| HalError::Transport("NvAPI devolvió una respuesta vacía".to_owned()))
    }

    fn read_byte_data(&mut self, address: u8, command: u8) -> Result<u8, HalError> {
        let data = self
            .api
            .transfer(&self.gpu, address, false, Some(command), &[], 1)?;
        data.first()
            .copied()
            .ok_or_else(|| HalError::Transport("NvAPI devolvió una respuesta vacía".to_owned()))
    }

    fn write_byte(&mut self, address: u8, value: u8) -> Result<(), HalError> {
        self.api
            .transfer(&self.gpu, address, true, None, &[value], 0)?;
        Ok(())
    }

    fn write_byte_data(&mut self, address: u8, command: u8, value: u8) -> Result<(), HalError> {
        self.api
            .transfer(&self.gpu, address, true, Some(command), &[value], 0)?;
        Ok(())
    }

    fn write_word_data(&mut self, address: u8, command: u8, value: u16) -> Result<(), HalError> {
        self.api.transfer(
            &self.gpu,
            address,
            true,
            Some(command),
            &value.to_le_bytes(),
            0,
        )?;
        Ok(())
    }

    fn write_block_data(&mut self, address: u8, command: u8, data: &[u8]) -> Result<(), HalError> {
        let length = data.len().min(32) as u8;
        let mut buffer = Vec::with_capacity(length as usize + 1);
        buffer.push(length);
        buffer.extend_from_slice(&data[..length as usize]);
        self.api
            .transfer(&self.gpu, address, true, Some(command), &buffer, 0)?;
        Ok(())
    }
}
