//! API local por TCP (127.0.0.1).
//!
//! Protocolo de una línea JSON por petición:
//!
//! ```json
//! {"cmd":"status"}
//! {"cmd":"scene","name":"Noche"}
//! {"cmd":"color","device":"msi-mystic-7d75","zone":0,"color":"#FF0000","brightness":80,"mode":"static"}
//! {"cmd":"off"}
//! {"cmd":"save"}
//! ```
//!
//! Pensada para scripts, Stream Deck y automatizaciones. Solo escucha en
//! localhost; si `api.token` está definido, hay que enviarlo en `token`.

use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Weak};
use std::thread::JoinHandle;
use std::time::Duration;

use serde_json::{json, Value};

use crate::controller::Core;
use crate::hal::{ColorRgb, LedMode};

/// Abre la API en `port` y devuelve el puerto real y el hilo que la atiende.
///
/// `port = 0` deja que el sistema elija uno libre; el llamador puede leerlo en
/// el primer valor. Si el puerto está ocupado devuelve el error para que la UI
/// pueda avisar en vez de fallar en silencio.
pub fn start(
    core: Weak<Core>,
    stop: Arc<AtomicBool>,
    port: u16,
) -> Result<(u16, JoinHandle<()>), String> {
    let listener = TcpListener::bind(("127.0.0.1", port))
        .map_err(|error| format!("no se pudo abrir la API local en 127.0.0.1:{port}: {error}"))?;
    let actual_port = listener
        .local_addr()
        .map(|address| address.port())
        .unwrap_or(port);
    if let Err(error) = listener.set_nonblocking(true) {
        tracing::warn!(%error, "la API local no pudo activar el modo no bloqueante");
    }

    std::thread::Builder::new()
        .name("rgb-api".to_owned())
        .spawn(move || {
            tracing::info!(actual_port, "API local escuchando en 127.0.0.1");
            while !stop.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let core = core.clone();
                        let _ = std::thread::Builder::new()
                            .name("rgb-api-client".to_owned())
                            .spawn(move || handle(stream, core));
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(60));
                    }
                    Err(error) => {
                        tracing::warn!(%error, "error aceptando conexión de la API");
                        std::thread::sleep(Duration::from_millis(200));
                    }
                }
            }
        })
        .map(|handle| (actual_port, handle))
        .map_err(|error| format!("no se pudo iniciar el hilo de la API local: {error}"))
}

fn handle(stream: TcpStream, core: Weak<Core>) {
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let Ok(writer_stream) = stream.try_clone() else {
        return;
    };
    let mut reader = BufReader::new(stream);
    let mut writer = writer_stream;
    let mut line = String::new();
    while reader.read_line(&mut line).unwrap_or(0) > 0 {
        tracing::debug!(request = %line.trim(), "API local: petición");
        let result =
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| process(&core, &line)));
        let response = match result {
            Ok(response) => response,
            Err(payload) => {
                let detail = payload
                    .downcast_ref::<&str>()
                    .map(|text| (*text).to_owned())
                    .or_else(|| payload.downcast_ref::<String>().cloned())
                    .unwrap_or_default();
                tracing::error!(%detail, "la API local capturó un pánico");
                json!({ "ok": false, "error": "error interno" })
            }
        };
        tracing::debug!(response = %response, "API local: respuesta");
        if writeln!(writer, "{response}").is_err() {
            return;
        }
        line.clear();
    }
}

fn process(core: &Weak<Core>, line: &str) -> Value {
    let Some(core) = core.upgrade() else {
        return json!({ "ok": false, "error": "aplicación cerrada" });
    };
    let request: Value = match serde_json::from_str(line.trim()) {
        Ok(value) => value,
        Err(error) => return json!({ "ok": false, "error": format!("JSON inválido: {error}") }),
    };

    let required = core.config.read().api.token.clone();
    if let Some(required) = required {
        if request.get("token").and_then(Value::as_str) != Some(required.as_str()) {
            return json!({ "ok": false, "error": "token inválido" });
        }
    }

    match request.get("cmd").and_then(Value::as_str).unwrap_or("") {
        "status" => {
            let config = core.config.read();
            let metrics = core.engine_metrics();
            let effects = core.effect_context();
            let devices: Vec<Value> = core
                .devices
                .entries()
                .iter()
                .map(|entry| {
                    json!({
                        "id": entry.meta.id,
                        "name": entry.meta.name,
                        "type": entry.meta.device_type.label(),
                        "zones": entry.meta.zones.len(),
                    })
                })
                .collect();
            json!({
                "ok": true,
                "version": env!("CARGO_PKG_VERSION"),
                "mock": core.mock,
                "devices": core.devices.entries().len(),
                "device_list": devices,
                "profile": config.active_profile,
                "scenes": config.automation.scenes.iter().map(|scene| scene.name.clone()).collect::<Vec<_>>(),
                "metrics": {
                    "ticks": metrics.ticks,
                    "late_ticks": metrics.late_ticks,
                    "writes": metrics.writes,
                    "skipped": metrics.skipped,
                    "avg_tick_us": metrics.avg_tick_us,
                },
                "effects": {
                    "audio": effects.audio,
                    "ambilight": effects.ambilight.average.to_hex(),
                }
            })
        }
        "scene" => {
            let Some(name) = request.get("name").and_then(Value::as_str) else {
                return json!({ "ok": false, "error": "falta name" });
            };
            tracing::debug!(scene = name, "API local: cargando escena");
            match core.load_profile(name, false) {
                Ok(()) => json!({ "ok": true, "scene": name }),
                Err(error) => json!({ "ok": false, "error": error }),
            }
        }
        "color" => match apply_color(&core, &request) {
            Ok(()) => json!({ "ok": true }),
            Err(error) => json!({ "ok": false, "error": error }),
        },
        "off" => {
            core.off_now();
            json!({ "ok": true })
        }
        "save" => match core.save() {
            Ok(()) => json!({ "ok": true }),
            Err(error) => json!({ "ok": false, "error": error }),
        },
        other => json!({ "ok": false, "error": format!("comando desconocido: {other}") }),
    }
}

fn apply_color(core: &Core, request: &Value) -> Result<(), String> {
    let entries = core.devices.entries();
    let device = request
        .get("device")
        .and_then(Value::as_str)
        .ok_or_else(|| "falta device".to_owned())?;
    let entry = entries
        .iter()
        .find(|entry| entry.meta.id == device)
        .or_else(|| {
            device
                .parse::<usize>()
                .ok()
                .and_then(|index| entries.get(index))
        })
        .ok_or_else(|| format!("dispositivo desconocido: {device}"))?;

    let color = request
        .get("color")
        .and_then(Value::as_str)
        .and_then(ColorRgb::from_hex);
    let brightness = request
        .get("brightness")
        .and_then(Value::as_u64)
        .map(|value| value.min(100) as u8);
    let mode = request
        .get("mode")
        .and_then(Value::as_str)
        .map(parse_mode)
        .transpose()?;

    if color.is_none() && brightness.is_none() && mode.is_none() {
        return Err("nada que aplicar (color, brightness o mode)".to_owned());
    }

    let zones: Vec<usize> = match request.get("zone").and_then(Value::as_u64) {
        Some(zone) => vec![zone as usize],
        None => (0..entry.meta.zones.len()).collect(),
    };

    for zone in zones {
        let mut state = core
            .zone_state(&entry.meta.id, zone)
            .ok_or_else(|| format!("zona {zone} no válida"))?;
        if let Some(color) = color {
            state.color = color;
        }
        if let Some(brightness) = brightness {
            state.brightness = brightness;
        }
        if let Some(mode) = mode {
            state.mode = mode;
        }
        core.set_zone(&entry.meta.id, zone, state);
    }
    Ok(())
}

fn parse_mode(value: &str) -> Result<LedMode, String> {
    match value.to_ascii_lowercase().as_str() {
        "static" => Ok(LedMode::Static),
        "off" => Ok(LedMode::Off),
        "breathing" => Ok(LedMode::Breathing),
        "rainbow" | "rainbowcycle" => Ok(LedMode::Rainbow),
        "wave" | "colorwave" => Ok(LedMode::Wave),
        "gradient" => Ok(LedMode::Gradient),
        "comet" => Ok(LedMode::Comet),
        "chase" => Ok(LedMode::Chase),
        "audio" | "audiopulse" | "audio_pulse" => Ok(LedMode::AudioPulse),
        "audiobars" | "audio_bars" | "equalizer" => Ok(LedMode::AudioBars),
        "ambilight" => Ok(LedMode::Ambilight),
        "ambilightedge" | "ambilight_edge" | "ambilight_edges" => Ok(LedMode::AmbilightEdge),
        other => Err(format!("modo desconocido: {other}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modos_aceptan_alias() {
        assert_eq!(parse_mode("RainbowCycle").unwrap(), LedMode::Rainbow);
        assert_eq!(parse_mode("ColorWave").unwrap(), LedMode::Wave);
        assert_eq!(parse_mode("audio").unwrap(), LedMode::AudioPulse);
        assert_eq!(
            parse_mode("ambilight_edge").unwrap(),
            LedMode::AmbilightEdge
        );
        assert!(parse_mode("nope").is_err());
    }
}
