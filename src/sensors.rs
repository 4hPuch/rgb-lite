//! Lectura de temperaturas para la superposición del LCD.
//!
//! CPU: registro SMN `THM_TCON_CUR_TMP` mediante el módulo PawnIO
//! `AMDFamily17.bin` (AMD Zen). GPU: `NvAPI_GPU_GetThermalSettings` de NVIDIA.

#[derive(Clone, Copy, Debug, Default)]
pub struct TemperatureSnapshot {
    pub cpu: Option<f32>,
    pub gpu: Option<f32>,
}

impl TemperatureSnapshot {
    pub fn label_cpu(&self) -> String {
        self.cpu
            .map(|value| format!("CPU {value:.0}°C"))
            .unwrap_or_else(|| "CPU --°C".to_owned())
    }

    pub fn label_gpu(&self) -> String {
        self.gpu
            .map(|value| format!("GPU {value:.0}°C"))
            .unwrap_or_else(|| "GPU --°C".to_owned())
    }
}

#[cfg(windows)]
pub struct SensorReader {
    cpu: Option<crate::hal::pawnio::CpuTemperature>,
    nvapi: Option<std::sync::Arc<crate::hal::nvapi::NvApi>>,
}

#[cfg(windows)]
impl SensorReader {
    pub fn new() -> Self {
        let cpu = crate::hal::pawnio::CpuTemperature::open()
            .map_err(|error| tracing::warn!("temperatura CPU no disponible: {error}"))
            .ok();
        let nvapi = crate::hal::nvapi::NvApi::load()
            .map_err(|error| tracing::warn!("temperatura GPU no disponible: {error}"))
            .ok();
        Self { cpu, nvapi }
    }

    pub fn read(&self) -> TemperatureSnapshot {
        TemperatureSnapshot {
            cpu: self.cpu.as_ref().and_then(|cpu| cpu.read().ok()),
            gpu: self.nvapi.as_ref().and_then(|api| api.gpu_temperature()),
        }
    }
}

#[cfg(not(windows))]
pub struct SensorReader;

#[cfg(not(windows))]
impl SensorReader {
    pub fn new() -> Self {
        Self
    }

    pub fn read(&self) -> TemperatureSnapshot {
        TemperatureSnapshot::default()
    }
}
