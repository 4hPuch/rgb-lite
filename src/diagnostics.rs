//! Diagnóstico del entorno (`--doctor`).
//!
//! Comprueba configuración, permisos, PawnIO, NvAPI, HID, software del
//! fabricante y perfiles. No abre dispositivos de iluminación ni escribe en
//! ellos: es seguro ejecutarlo con la app abierta.

use std::path::PathBuf;

use serde::Serialize;

use crate::config;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    Ok,
    Warn,
    Fail,
}

#[derive(Clone, Debug, Serialize)]
pub struct Check {
    pub name: &'static str,
    pub level: Level,
    pub detail: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fix: Option<&'static str>,
}

#[derive(Clone, Debug, Serialize)]
pub struct Report {
    pub version: &'static str,
    pub mode: &'static str,
    pub ok: bool,
    pub checks: Vec<Check>,
}

impl Report {
    pub fn errors(&self) -> usize {
        self.checks
            .iter()
            .filter(|check| check.level == Level::Fail)
            .count()
    }

    pub fn warnings(&self) -> usize {
        self.checks
            .iter()
            .filter(|check| check.level == Level::Warn)
            .count()
    }

    pub fn print(&self, json: bool) {
        if json {
            match serde_json::to_string_pretty(self) {
                Ok(text) => println!("{text}"),
                Err(error) => eprintln!("no se pudo serializar el diagnóstico: {error}"),
            }
            return;
        }

        println!("rgb-lite doctor {} · {}", self.version, self.mode);
        println!();
        for check in &self.checks {
            let tag = match check.level {
                Level::Ok => "OK  ",
                Level::Warn => "AVISO",
                Level::Fail => "ERROR",
            };
            println!("[{tag}] {:<18} {}", check.name, check.detail);
            if let Some(fix) = check.fix {
                println!("       {:<18} -> {fix}", "");
            }
        }
        println!();
        println!(
            "Resumen: {} correctos · {} avisos · {} errores",
            self.checks.len() - self.errors() - self.warnings(),
            self.warnings(),
            self.errors()
        );
    }
}

pub fn run(mock: bool) -> Report {
    let mut checks = Vec::new();
    let config_path = config::config_path();

    let mut config_ok = false;
    let mut interval = 30;
    match config::load(&config_path) {
        Ok(Some(config)) => {
            config_ok = true;
            let device_count = config
                .devices
                .iter()
                .filter(|device| device.enabled)
                .count();
            let zone_count: usize = config.devices.iter().map(|device| device.zones.len()).sum();
            interval = config.min_write_interval_ms;
            checks.push(Check {
                name: "Configuración",
                level: Level::Ok,
                detail: format!(
                    "{} · {} dispositivos · {} zonas · bus {} ms",
                    config_path.display(),
                    device_count,
                    zone_count,
                    interval
                ),
                fix: None,
            });
        }
        Ok(None) => {
            checks.push(Check {
                name: "Configuración",
                level: Level::Warn,
                detail: format!("{} no existe todavía", config_path.display()),
                fix: Some("abre la app una vez o usa --apply --save"),
            });
        }
        Err(error) => {
            checks.push(Check {
                name: "Configuración",
                level: Level::Fail,
                detail: format!("{}: {error}", config_path.display()),
                fix: Some("corrige o borra config.json; se guardará una copia .broken"),
            });
        }
    }

    if config_ok {
        let probe = config_path.with_extension("json.doctor");
        let writable = std::fs::write(&probe, b"{}").is_ok();
        if writable {
            let _ = std::fs::remove_file(&probe);
        }
        checks.push(Check {
            name: "Escritura",
            level: if writable { Level::Ok } else { Level::Warn },
            detail: if writable {
                "config.json es escribible".to_owned()
            } else {
                "no se puede escribir junto al .exe".to_owned()
            },
            fix: if writable {
                None
            } else {
                Some("mueve el .exe fuera de Program Files")
            },
        });
    }

    #[cfg(windows)]
    {
        let elevated = crate::elevate::is_elevated();
        checks.push(Check {
            name: "Elevación",
            level: if elevated { Level::Ok } else { Level::Warn },
            detail: if elevated {
                "proceso elevado; SMBus/PawnIO disponible".to_owned()
            } else {
                "sin administrador; la RAM por SMBus no estará disponible".to_owned()
            },
            fix: if elevated {
                None
            } else {
                Some("abre la app aceptando el UAC")
            },
        });

        if mock {
            checks.push(Check {
                name: "PawnIO",
                level: Level::Ok,
                detail: "no se usa en modo mock".to_owned(),
                fix: None,
            });
        } else {
            let (level, detail, fix) = match crate::hal::pawnio::runtime_status() {
                Ok(detail) => (Level::Ok, detail, None),
                Err(error) => (
                    Level::Warn,
                    error,
                    Some("instala PawnIO y ejecuta como administrador"),
                ),
            };
            checks.push(Check {
                name: "PawnIO / SMBus",
                level,
                detail,
                fix,
            });
        }

        if mock {
            checks.push(Check {
                name: "NvAPI",
                level: Level::Ok,
                detail: "no se usa en modo mock".to_owned(),
                fix: None,
            });
        } else {
            match crate::hal::nvapi::NvApi::load() {
                Ok(api) => {
                    let gpus = api.physical_gpus().len();
                    checks.push(Check {
                        name: "NvAPI",
                        level: Level::Ok,
                        detail: format!("nvapi64.dll cargada · {gpus} GPU(s)"),
                        fix: None,
                    });
                }
                Err(error) => checks.push(Check {
                    name: "NvAPI",
                    level: Level::Warn,
                    detail: error,
                    fix: Some("instala el driver NVIDIA estándar"),
                }),
            }
        }
    }

    match hidapi::HidApi::new() {
        Ok(api) => {
            let count = api.device_list().count();
            checks.push(Check {
                name: "HID",
                level: Level::Ok,
                detail: format!("{count} interfaces HID visibles"),
                fix: None,
            });
        }
        Err(error) => checks.push(Check {
            name: "HID",
            level: Level::Warn,
            detail: format!("no se pudo inicializar hidapi: {error}"),
            fix: Some("comprueba los permisos USB/HID"),
        }),
    }

    #[cfg(windows)]
    {
        let conflicts = crate::hal::vendor::running_conflicts();
        checks.push(Check {
            name: "Conflictos",
            level: if conflicts.is_empty() {
                Level::Ok
            } else {
                Level::Warn
            },
            detail: if conflicts.is_empty() {
                "ningún software del fabricante conocido está abierto".to_owned()
            } else {
                format!("abierto: {}", conflicts.join(", "))
            },
            fix: if conflicts.is_empty() {
                None
            } else {
                Some("cierra ese software para que no compita por el bus")
            },
        });
    }

    let profiles_dir = config_path
        .parent()
        .map(|parent| parent.join("profiles"))
        .unwrap_or_else(|| PathBuf::from("profiles"));
    let profiles = std::fs::read_dir(&profiles_dir)
        .map(|entries| {
            entries
                .filter_map(|entry| entry.ok())
                .filter(|entry| {
                    entry
                        .path()
                        .extension()
                        .map(|extension| extension == "json")
                        .unwrap_or(false)
                })
                .count()
        })
        .unwrap_or(0);
    checks.push(Check {
        name: "Perfiles",
        level: Level::Ok,
        detail: format!("{profiles} perfil(es) en {}", profiles_dir.display()),
        fix: None,
    });

    checks.push(Check {
        name: "Motor",
        level: Level::Ok,
        detail: format!("efectos a 60 Hz · escritura por bus cada {interval} ms"),
        fix: None,
    });

    #[cfg(windows)]
    {
        let temperatures = crate::sensors::SensorReader::new().read();
        checks.push(Check {
            name: "Temperaturas",
            level: if temperatures.cpu.is_some() || temperatures.gpu.is_some() {
                Level::Ok
            } else {
                Level::Warn
            },
            detail: format!(
                "{} · {}",
                temperatures.label_cpu(),
                temperatures.label_gpu()
            ),
            fix: if temperatures.cpu.is_none() {
                Some("la CPU AMD necesita PawnIO y ejecutar elevado")
            } else {
                None
            },
        });
    }

    let ok = !checks.iter().any(|check| check.level == Level::Fail);
    Report {
        version: env!("CARGO_PKG_VERSION"),
        mode: if mock { "mock" } else { "hardware" },
        ok,
        checks,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn el_reporte_cuenta_niveles() {
        let report = Report {
            version: "0.0.0",
            mode: "mock",
            ok: false,
            checks: vec![
                Check {
                    name: "a",
                    level: Level::Ok,
                    detail: String::new(),
                    fix: None,
                },
                Check {
                    name: "b",
                    level: Level::Warn,
                    detail: String::new(),
                    fix: None,
                },
                Check {
                    name: "c",
                    level: Level::Fail,
                    detail: String::new(),
                    fix: Some("arreglar"),
                },
            ],
        };
        assert_eq!(report.errors(), 1);
        assert_eq!(report.warnings(), 1);
        assert!(!report.ok);
    }
}
