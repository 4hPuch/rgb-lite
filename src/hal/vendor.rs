//! Detección de software del fabricante que puede competir por los buses.
//!
//! No intentamos cerrarlo ni bloquearlo: solo avisamos en la UI/log para que
//! el usuario sepa por qué un teclado, placa o módulo puede no responder.

#![cfg(windows)]

use windows::Win32::Foundation::CloseHandle;
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};

/// Nombres de proceso (minúsculas) y etiqueta amigable.
const KNOWN: [(&str, &str); 22] = [
    ("steelseriesgg.exe", "SteelSeries GG"),
    ("steelseriesengine.exe", "SteelSeries Engine"),
    ("steelseriesggclient.exe", "SteelSeries GG Client"),
    ("msicenter.exe", "MSI Center"),
    ("msicentral.exe", "MSI Center"),
    ("ledkeeper2.exe", "MSI LED Keeper"),
    ("armourycrate.exe", "ASUS Armoury Crate"),
    ("lightingservice.exe", "ASUS Aura"),
    ("asusairc.server.exe", "ASUS Aura"),
    ("icue.exe", "Corsair iCUE"),
    ("rgb fusion.exe", "Gigabyte RGB Fusion"),
    ("gigabytergb.exe", "Gigabyte RGB Fusion"),
    ("synapse.exe", "Razer Synapse"),
    ("razer synapse 3.exe", "Razer Synapse"),
    ("nzxt cam.exe", "NZXT CAM"),
    ("openrgb.exe", "OpenRGB"),
    ("signalrgb.exe", "SignalRGB"),
    ("aura.exe", "ASUS Aura"),
    ("cps_display.exe", "CPS Display / CP3"),
    ("cps-display.exe", "CPS Display / CP3"),
    ("cp3.exe", "CPS Display / CP3"),
    ("devicemonitorpcc.exe", "CPS DeviceMonitor"),
];

/// Devuelve las etiquetas del software del fabricante que esté corriendo.
pub fn running_conflicts() -> Vec<&'static str> {
    let mut found = Vec::new();

    unsafe {
        let Ok(snapshot) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
            return found;
        };

        let mut entry = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };

        if Process32FirstW(snapshot, &mut entry).is_ok() {
            loop {
                let name = entry
                    .szExeFile
                    .iter()
                    .take_while(|character| **character != 0)
                    .map(|character| *character as u8 as char)
                    .collect::<String>()
                    .to_ascii_lowercase();

                if let Some((_, label)) = KNOWN.iter().find(|(process, _)| *process == name) {
                    if !found.contains(label) {
                        found.push(*label);
                    }
                }

                if Process32NextW(snapshot, &mut entry).is_err() {
                    break;
                }
            }
        }

        let _ = CloseHandle(snapshot);
    }

    found
}
