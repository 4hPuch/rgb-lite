//! Puente SDK compatible con OpenRGB (TCP 6742, protocolo 4).
//!
//! Permite que cualquier cliente que hable el SDK de OpenRGB (juegos,
//! Stream Deck, scripts) vea y controle los dispositivos de rgb-lite como si
//! fuera un servidor OpenRGB. No usa OpenRGB: implementa el protocolo.
//!
//! Alcance: listar dispositivos/zonas/LEDs, leer colores, escribir LEDs,
//! zonas y LEDs individuales, listar/cargar perfiles. Los modos nativos y los
//! efectos de rgb-lite se siguen gestionando desde la app.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Weak};
use std::thread::JoinHandle;
use std::time::Duration;

use crate::controller::Core;
use crate::hal::{ColorRgb, DeviceType};

const MAGIC: &[u8; 4] = b"ORGB";
const PROTOCOL_VERSION: u32 = 4;

const REQ_CONTROLLER_COUNT: u32 = 0;
const REQ_CONTROLLER_DATA: u32 = 1;
const REQ_PROTOCOL_VERSION: u32 = 40;
const SET_CLIENT_NAME: u32 = 50;
const REQ_PROFILE_LIST: u32 = 150;
const REQ_LOAD_PROFILE: u32 = 152;
const REQ_PLUGIN_LIST: u32 = 200;
const UPDATE_LEDS: u32 = 1050;
const UPDATE_ZONE_LEDS: u32 = 1051;
const UPDATE_SINGLE_LED: u32 = 1052;
const SET_CUSTOM_MODE: u32 = 1100;

/// Abre el puente en `port` y devuelve el puerto real y el hilo que lo atiende.
///
/// `port = 0` deja que el sistema elija uno libre. Si el puerto está ocupado
/// devuelve el error para que la UI pueda avisar en vez de fallar en silencio.
pub fn start(
    core: Weak<Core>,
    stop: Arc<AtomicBool>,
    port: u16,
) -> Result<(u16, JoinHandle<()>), String> {
    let listener = TcpListener::bind(("127.0.0.1", port)).map_err(|error| {
        format!("no se pudo abrir el puente OpenRGB en 127.0.0.1:{port}: {error}")
    })?;
    let actual_port = listener
        .local_addr()
        .map(|address| address.port())
        .unwrap_or(port);
    let _ = listener.set_nonblocking(true);
    std::thread::Builder::new()
        .name("rgb-openrgb".to_owned())
        .spawn(move || {
            tracing::info!(actual_port, "puente OpenRGB escuchando en 127.0.0.1");
            while !stop.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let core = core.clone();
                        let _ = std::thread::Builder::new()
                            .name("rgb-openrgb-client".to_owned())
                            .spawn(move || serve(stream, core));
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(60));
                    }
                    Err(error) => {
                        tracing::warn!(%error, "error aceptando cliente OpenRGB");
                        std::thread::sleep(Duration::from_millis(200));
                    }
                }
            }
        })
        .map(|handle| (actual_port, handle))
        .map_err(|error| format!("no se pudo iniciar el hilo del puente OpenRGB: {error}"))
}

fn serve(mut stream: TcpStream, weak: Weak<Core>) {
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
    let mut header = [0u8; 16];
    loop {
        if stream.read_exact(&mut header).is_err() {
            return;
        }
        if &header[0..4] != MAGIC {
            return;
        }
        let device = u32::from_le_bytes(header[4..8].try_into().unwrap_or_default());
        let packet = u32::from_le_bytes(header[8..12].try_into().unwrap_or_default());
        let size = u32::from_le_bytes(header[12..16].try_into().unwrap_or_default()) as usize;
        if size > 8 * 1024 * 1024 {
            return;
        }
        let mut body = vec![0u8; size];
        if size > 0 && stream.read_exact(&mut body).is_err() {
            return;
        }

        let Some(core) = weak.upgrade() else {
            return;
        };
        match packet {
            REQ_CONTROLLER_COUNT => {
                let count = core.active_entries().len() as u32;
                write_packet(&mut stream, 0, packet, &count.to_le_bytes());
            }
            REQ_CONTROLLER_DATA => {
                if let Some(data) = controller_data(&core, device as usize) {
                    write_packet(&mut stream, device, packet, &data);
                }
            }
            REQ_PROTOCOL_VERSION => {
                write_packet(&mut stream, 0, packet, &PROTOCOL_VERSION.to_le_bytes());
            }
            SET_CLIENT_NAME => {
                let name = String::from_utf8_lossy(&body)
                    .trim_end_matches('\0')
                    .to_owned();
                tracing::debug!(client = %name, "cliente OpenRGB conectado");
            }
            REQ_PROFILE_LIST => {
                let names = core.list_profiles().unwrap_or_default();
                let mut writer = Writer::default();
                writer.u16(names.len() as u16);
                for name in &names {
                    writer.string(name);
                }
                let data = writer.prefixed();
                write_packet(&mut stream, 0, packet, &data);
            }
            REQ_LOAD_PROFILE => {
                let name = String::from_utf8_lossy(&body[4..])
                    .trim_end_matches('\0')
                    .to_owned();
                if let Err(error) = core.load_profile(&name, false) {
                    tracing::warn!(%error, "OpenRGB: no se pudo cargar el perfil");
                }
            }
            REQ_PLUGIN_LIST => {
                let mut writer = Writer::default();
                writer.u16(0);
                let data = writer.prefixed();
                write_packet(&mut stream, 0, packet, &data);
            }
            UPDATE_LEDS => {
                let colors = parse_colors(&body);
                if !colors.is_empty() {
                    core.set_led_frame_by_index(device as usize, &colors);
                }
            }
            UPDATE_ZONE_LEDS => {
                if body.len() >= 10 {
                    let zone = i32::from_le_bytes(body[4..8].try_into().unwrap_or_default());
                    let colors = parse_colors(&body[8..]);
                    if !colors.is_empty() {
                        core.set_zone_frame_by_index(
                            device as usize,
                            zone.max(0) as usize,
                            &colors,
                        );
                    }
                }
            }
            UPDATE_SINGLE_LED => {
                if body.len() >= 12 {
                    let led = i32::from_le_bytes(body[4..8].try_into().unwrap_or_default());
                    let color = ColorRgb::new(body[8], body[9], body[10]);
                    core.set_single_led_by_index(device as usize, led.max(0) as usize, color);
                }
            }
            SET_CUSTOM_MODE => {
                // rgb-lite siempre está en modo software/directo.
            }
            _ => {
                tracing::trace!(packet, "paquete OpenRGB no soportado");
            }
        }
    }
}

fn write_packet(stream: &mut TcpStream, device: u32, packet: u32, body: &[u8]) {
    let mut message = Vec::with_capacity(16 + body.len());
    message.extend_from_slice(MAGIC);
    message.extend_from_slice(&device.to_le_bytes());
    message.extend_from_slice(&packet.to_le_bytes());
    message.extend_from_slice(&(body.len() as u32).to_le_bytes());
    message.extend_from_slice(body);
    let _ = stream.write_all(&message);
}

fn controller_data(core: &Core, index: usize) -> Option<Vec<u8>> {
    let entries = core.active_entries();
    let entry = entries.get(index)?;
    let meta = &entry.meta;
    let frame = core.led_frame(&meta.id);

    let mut writer = Writer::default();
    writer.i32(device_type(meta.device_type));
    writer.string(&meta.name);
    writer.string(&meta.vendor);
    writer.string(if meta.model.is_empty() {
        &meta.name
    } else {
        &meta.model
    });
    writer.string(env!("CARGO_PKG_VERSION"));
    writer.string(&meta.serial);
    writer.string(&meta.location);

    // Un único modo Direct por LED.
    writer.u16(1);
    writer.i32(0);
    writer.string("Direct");
    writer.i32(0);
    writer.u32(1 << 5); // HAS_PER_LED_COLOR
    writer.u32(0);
    writer.u32(0);
    writer.u32(0);
    writer.u32(0);
    writer.u32(0);
    writer.u32(0);
    writer.u32(0);
    writer.u32(0);
    writer.u32(0);
    writer.u32(1); // color_mode = PER_LED
    writer.u16(0);

    writer.u16(meta.zones.len() as u16);
    for zone in &meta.zones {
        writer.string(&zone.name);
        writer.i32(1); // LINEAR
        writer.u32(zone.count as u32);
        writer.u32(zone.count as u32);
        writer.u32(zone.count as u32);
        writer.u16(0); // sin matriz
        writer.u16(0); // sin segmentos (v4)
    }

    writer.u16(meta.leds.len() as u16);
    for (led, info) in meta.leds.iter().enumerate() {
        writer.string(if info.name.is_empty() {
            "LED"
        } else {
            &info.name
        });
        writer.u32(led as u32);
    }

    writer.u16(frame.len() as u16);
    for color in &frame {
        writer.color(*color);
    }

    Some(writer.prefixed())
}

fn device_type(kind: DeviceType) -> i32 {
    match kind {
        DeviceType::Motherboard => 0,
        DeviceType::Dram => 1,
        DeviceType::Gpu => 2,
        DeviceType::Cooler => 3,
        DeviceType::LedStrip => 4,
        DeviceType::Keyboard => 5,
        DeviceType::Mouse => 6,
        DeviceType::Mousemat => 7,
        DeviceType::Headset => 8,
        DeviceType::Gamepad => 10,
        DeviceType::Light => 11,
        DeviceType::Speaker => 12,
        DeviceType::Virtual => 13,
        DeviceType::Storage => 14,
        DeviceType::Case => 15,
        DeviceType::Microphone => 16,
        DeviceType::Accessory => 17,
        DeviceType::Keypad => 18,
        _ => 19,
    }
}

fn parse_colors(body: &[u8]) -> Vec<ColorRgb> {
    if body.len() < 6 {
        return Vec::new();
    }
    let count = u16::from_le_bytes([body[4], body[5]]) as usize;
    let mut colors = Vec::with_capacity(count);
    let mut offset = 6;
    for _ in 0..count {
        if offset + 3 > body.len() {
            break;
        }
        colors.push(ColorRgb::new(
            body[offset],
            body[offset + 1],
            body[offset + 2],
        ));
        offset += 4;
    }
    colors
}

#[derive(Default)]
struct Writer(Vec<u8>);

impl Writer {
    fn u16(&mut self, value: u16) {
        self.0.extend_from_slice(&value.to_le_bytes());
    }

    fn u32(&mut self, value: u32) {
        self.0.extend_from_slice(&value.to_le_bytes());
    }

    fn i32(&mut self, value: i32) {
        self.0.extend_from_slice(&value.to_le_bytes());
    }

    fn string(&mut self, value: &str) {
        let bytes: Vec<u8> = value
            .chars()
            .map(|character| {
                if character.is_ascii() {
                    character as u8
                } else {
                    b'?'
                }
            })
            .collect();
        self.u16((bytes.len() + 1) as u16);
        self.0.extend_from_slice(&bytes);
        self.0.push(0);
    }

    fn color(&mut self, color: ColorRgb) {
        self.0.extend_from_slice(&[color.r, color.g, color.b, 0]);
    }

    /// Prefija el tamaño total, como espera el SDK (incluye el propio u32).
    fn prefixed(mut self) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.0.len() + 4);
        out.extend_from_slice(&((self.0.len() + 4) as u32).to_le_bytes());
        out.append(&mut self.0);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn el_color_se_escribe_rgbx() {
        let mut writer = Writer::default();
        writer.color(ColorRgb::new(1, 2, 3));
        assert_eq!(writer.0, vec![1, 2, 3, 0]);
    }

    #[test]
    fn el_string_incluye_longitud_y_nul() {
        let mut writer = Writer::default();
        writer.string("GPU");
        assert_eq!(writer.0, vec![4, 0, b'G', b'P', b'U', 0]);
    }

    #[test]
    fn parse_colors_lee_el_cuerpo_del_sdk() {
        let mut body = Vec::new();
        body.extend_from_slice(&14u32.to_le_bytes());
        body.extend_from_slice(&2u16.to_le_bytes());
        body.extend_from_slice(&[255, 0, 0, 0, 0, 255, 0, 0]);
        let colors = parse_colors(&body);
        assert_eq!(
            colors,
            vec![ColorRgb::new(255, 0, 0), ColorRgb::new(0, 255, 0)]
        );
    }
}
