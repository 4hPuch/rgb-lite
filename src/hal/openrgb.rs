//! Cliente del SDK de OpenRGB y backend de dispositivos.
//!
//! OpenRGB ya sabe hablar con la placa MSI, el teclado SteelSeries, la GPU y
//! las RAM ENE. En vez de duplicar todos esos protocolos, rgb-lite se conecta
//! al servidor SDK local (TCP 6742) y reutiliza esa capa.
//!
//! El protocolo se implementa a mano, síncrono y sin dependencias extra. Se
//! negocia como máximo la versión 5 para conservar un formato estable.
//! Solo se usan dos paquetes de escritura: `SetCustomMode` y `UpdateLEDs`.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::config::schema::OpenRgbPrefs;
use crate::hal::bus_manager::BusKey;
use crate::hal::{ColorRgb, DeviceMeta, HalError, RgbDevice, ZoneMeta};

const MAGIC: &[u8; 4] = b"ORGB";
const CLIENT_PROTOCOL: u32 = 5;

const CMD_REQUEST_CONTROLLER_COUNT: u32 = 0;
const CMD_REQUEST_CONTROLLER_DATA: u32 = 1;
const CMD_REQUEST_PROTOCOL_VERSION: u32 = 40;
const CMD_UPDATE_LEDS: u32 = 1050;
const CMD_SET_CUSTOM_MODE: u32 = 1100;

const MAX_PACKET: u32 = 4 * 1024 * 1024;

struct Packet {
    command: u32,
    data: Vec<u8>,
}

/// Conexión síncrona con el servidor SDK.
pub struct OpenRgbClient {
    stream: TcpStream,
    protocol: u32,
}

impl OpenRgbClient {
    pub fn connect(address: &str) -> Result<Self, String> {
        let socket = address
            .to_socket_addrs()
            .map_err(|error| format!("dirección OpenRGB inválida ({address}): {error}"))?
            .next()
            .ok_or_else(|| format!("no se pudo resolver {address}"))?;

        let stream = TcpStream::connect_timeout(&socket, Duration::from_secs(2))
            .map_err(|error| format!("OpenRGB no responde en {address}: {error}"))?;
        let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
        let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
        let _ = stream.set_nodelay(true);

        let mut client = Self {
            stream,
            protocol: 0,
        };

        client
            .write_packet(
                0,
                CMD_REQUEST_PROTOCOL_VERSION,
                &CLIENT_PROTOCOL.to_le_bytes(),
            )
            .map_err(|error| format!("handshake OpenRGB: {error}"))?;
        let packet = client
            .read_expected(CMD_REQUEST_PROTOCOL_VERSION)
            .map_err(|error| format!("handshake OpenRGB: {error}"))?;
        let server_protocol = read_u32(&packet.data, 0)
            .ok_or_else(|| "respuesta de versión OpenRGB inválida".to_owned())?;
        client.protocol = server_protocol.min(CLIENT_PROTOCOL);

        if server_protocol == 0 {
            return Err("OpenRGB usa un protocolo demasiado antiguo".to_owned());
        }

        tracing::info!(server_protocol, used = client.protocol, "OpenRGB conectado");

        Ok(client)
    }

    fn write_packet(&mut self, device: u32, command: u32, data: &[u8]) -> std::io::Result<()> {
        let mut header = [0u8; 16];
        header[0..4].copy_from_slice(MAGIC);
        header[4..8].copy_from_slice(&device.to_le_bytes());
        header[8..12].copy_from_slice(&command.to_le_bytes());
        header[12..16].copy_from_slice(&(data.len() as u32).to_le_bytes());
        self.stream.write_all(&header)?;
        if !data.is_empty() {
            self.stream.write_all(data)?;
        }
        self.stream.flush()
    }

    fn read_packet(&mut self) -> std::io::Result<Packet> {
        let mut header = [0u8; 16];
        self.stream.read_exact(&mut header)?;
        if &header[0..4] != MAGIC {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "respuesta OpenRGB sin cabecera ORGB",
            ));
        }
        let _device = u32::from_le_bytes(header[4..8].try_into().unwrap_or_default());
        let command = u32::from_le_bytes(header[8..12].try_into().unwrap_or_default());
        let size = u32::from_le_bytes(header[12..16].try_into().unwrap_or_default());
        if size > MAX_PACKET {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("paquete OpenRGB demasiado grande: {size}"),
            ));
        }
        let mut data = vec![0u8; size as usize];
        if size > 0 {
            self.stream.read_exact(&mut data)?;
        }
        Ok(Packet { command, data })
    }

    fn read_expected(&mut self, expected: u32) -> std::io::Result<Packet> {
        for _ in 0..8 {
            let packet = self.read_packet()?;
            // Notificaciones que el servidor puede enviar en cualquier momento.
            if matches!(packet.command, 51 | 53 | 100 | 101 | 102 | 103 | 304) {
                continue;
            }
            if packet.command != expected {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    format!(
                        "respuesta OpenRGB inesperada: {} (esperaba {expected})",
                        packet.command
                    ),
                ));
            }
            return Ok(packet);
        }
        Err(std::io::Error::new(
            std::io::ErrorKind::TimedOut,
            "demasiadas notificaciones OpenRGB",
        ))
    }

    fn request(&mut self, device: u32, command: u32, data: &[u8]) -> Result<Packet, String> {
        self.write_packet(device, command, data)
            .map_err(|error| format!("escritura OpenRGB: {error}"))?;
        self.read_expected(command)
            .map_err(|error| format!("lectura OpenRGB: {error}"))
    }

    pub fn controller_count(&mut self) -> Result<u32, String> {
        let packet = self.request(0, CMD_REQUEST_CONTROLLER_COUNT, &[])?;
        read_u32(&packet.data, 0).ok_or_else(|| "contador OpenRGB inválido".to_owned())
    }

    pub fn controller_data(&mut self, index: u32) -> Result<ControllerData, String> {
        let mut request = Vec::with_capacity(4);
        if self.protocol >= 1 {
            request.extend_from_slice(&self.protocol.to_le_bytes());
        }
        let packet = self.request(index, CMD_REQUEST_CONTROLLER_DATA, &request)?;
        parse_controller(&packet.data, self.protocol)
    }

    pub fn set_custom_mode(&mut self, index: u32) -> Result<(), String> {
        self.write_packet(index, CMD_SET_CUSTOM_MODE, &[])
            .map_err(|error| format!("SetCustomMode OpenRGB: {error}"))
    }

    pub fn update_leds(&mut self, index: u32, colors: &[ColorRgb]) -> Result<(), String> {
        let count = colors.len().min(u16::MAX as usize);
        let data_size = 6 + 4 * count;
        let mut data = Vec::with_capacity(data_size);
        data.extend_from_slice(&(data_size as u32).to_le_bytes());
        data.extend_from_slice(&(count as u16).to_le_bytes());
        for color in &colors[..count] {
            data.extend_from_slice(&[color.r, color.g, color.b, 0xFF]);
        }
        self.write_packet(index, CMD_UPDATE_LEDS, &data)
            .map_err(|error| format!("UpdateLEDs OpenRGB: {error}"))
    }
}

#[derive(Clone, Debug)]
pub struct ControllerData {
    pub name: String,
    pub vendor: String,
    pub description: String,
    pub location: String,
    pub zones: Vec<ZoneInfo>,
    pub num_leds: usize,
    pub colors: Vec<ColorRgb>,
}

#[derive(Clone, Debug)]
pub struct ZoneInfo {
    pub name: String,
    pub leds: usize,
}

struct Reader<'a> {
    data: &'a [u8],
    offset: usize,
}

impl<'a> Reader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, offset: 0 }
    }

    fn take(&mut self, count: usize) -> Result<&'a [u8], String> {
        if count > 65536 || self.offset + count > self.data.len() {
            return Err("datos OpenRGB truncados".to_owned());
        }
        let slice = &self.data[self.offset..self.offset + count];
        self.offset += count;
        Ok(slice)
    }

    fn skip(&mut self, count: usize) -> Result<(), String> {
        self.take(count).map(|_| ())
    }

    fn u8(&mut self) -> Result<u8, String> {
        Ok(self.take(1)?[0])
    }

    fn u16(&mut self) -> Result<u16, String> {
        let bytes: [u8; 2] = self.take(2)?.try_into().unwrap_or_default();
        Ok(u16::from_le_bytes(bytes))
    }

    fn u32(&mut self) -> Result<u32, String> {
        let bytes: [u8; 4] = self.take(4)?.try_into().unwrap_or_default();
        Ok(u32::from_le_bytes(bytes))
    }

    fn i32(&mut self) -> Result<i32, String> {
        Ok(self.u32()? as i32)
    }

    fn string(&mut self) -> Result<String, String> {
        let length = self.u16()? as usize;
        if length == 0 {
            return Ok(String::new());
        }
        let raw = self.take(length)?;
        let trimmed = raw.strip_suffix(&[0]).unwrap_or(raw);
        Ok(String::from_utf8_lossy(trimmed).into_owned())
    }
}

fn read_u32(data: &[u8], offset: usize) -> Option<u32> {
    let bytes: [u8; 4] = data.get(offset..offset + 4)?.try_into().ok()?;
    Some(u32::from_le_bytes(bytes))
}

fn read_color(reader: &mut Reader<'_>) -> Result<ColorRgb, String> {
    let r = reader.u8()?;
    let g = reader.u8()?;
    let b = reader.u8()?;
    let _alpha = reader.u8()?;
    Ok(ColorRgb::new(r, g, b))
}

pub fn parse_controller(data: &[u8], protocol: u32) -> Result<ControllerData, String> {
    let mut reader = Reader::new(data);
    let _data_size = reader.u32()?;
    let _device_type = reader.u32()?;
    let name = reader.string()?;
    let vendor = if protocol >= 1 {
        reader.string()?
    } else {
        String::new()
    };
    let description = reader.string()?;
    let _version = reader.string()?;
    let _serial = reader.string()?;
    let location = reader.string()?;

    let num_modes = reader.u16()?;
    if num_modes > 256 {
        return Err(format!("número de modos OpenRGB absurdo: {num_modes}"));
    }
    let _active_mode = reader.i32()?;
    for _ in 0..num_modes {
        let _name = reader.string()?;
        let _value = reader.u32()?;
        let _flags = reader.u32()?;
        let _speed_min = reader.u32()?;
        let _speed_max = reader.u32()?;
        if protocol >= 3 {
            let _brightness_min = reader.u32()?;
            let _brightness_max = reader.u32()?;
        }
        let _colors_min = reader.u32()?;
        let _colors_max = reader.u32()?;
        let _speed = reader.u32()?;
        if protocol >= 3 {
            let _brightness = reader.u32()?;
        }
        let _direction = reader.u32()?;
        let _color_mode = reader.u32()?;
        let mode_colors = reader.u16()?;
        for _ in 0..mode_colors {
            let _ = read_color(&mut reader)?;
        }
    }

    let num_zones = reader.u16()?;
    if num_zones > 1024 {
        return Err(format!("número de zonas OpenRGB absurdo: {num_zones}"));
    }
    let mut zones = Vec::with_capacity(num_zones as usize);
    for _ in 0..num_zones {
        let zone_name = reader.string()?;
        let _zone_type = reader.u32()?;
        let _leds_min = reader.u32()?;
        let _leds_max = reader.u32()?;
        let leds = reader.u32()? as usize;
        let matrix_length = reader.u16()? as usize;
        reader.skip(matrix_length)?;
        if protocol >= 4 {
            let segments = reader.u16()?;
            for _ in 0..segments {
                let _segment_name = reader.string()?;
                let _segment_type = reader.u32()?;
                let _segment_start = reader.u32()?;
                let _segment_leds = reader.u32()?;
            }
        }
        if protocol >= 5 {
            let _zone_flags = reader.u32()?;
        }
        zones.push(ZoneInfo {
            name: zone_name,
            leds,
        });
    }

    let num_leds = reader.u16()? as usize;

    for _ in 0..num_leds {
        let _led_name = reader.string()?;
        let _led_value = reader.u32()?;
    }

    let num_colors = reader.u16()? as usize;
    let mut colors = Vec::with_capacity(num_colors);
    for _ in 0..num_colors {
        colors.push(read_color(&mut reader)?);
    }

    if protocol >= 5 {
        let display_names = reader.u16()?;
        for _ in 0..display_names {
            let _name = reader.string()?;
        }
        let _flags = reader.u32()?;
    }

    let led_total = zones.iter().map(|zone| zone.leds).sum::<usize>();
    if zones.is_empty() && num_leds > 0 {
        zones.push(ZoneInfo {
            name: "Todos".to_owned(),
            leds: num_leds,
        });
    }

    Ok(ControllerData {
        name,
        vendor,
        description,
        location,
        zones,
        num_leds: num_leds.max(led_total),
        colors,
    })
}

/// Dispositivo controlado a través del servidor OpenRGB.
pub struct OpenRgbDevice {
    address: String,
    index: u32,
    zone_ranges: Vec<(usize, usize)>,
    colors: Vec<ColorRgb>,
    client: OpenRgbClient,
    custom_mode: bool,
}

impl OpenRgbDevice {
    pub fn open(
        address: &str,
        index: u32,
        colors: Vec<ColorRgb>,
        zone_ranges: Vec<(usize, usize)>,
        num_leds: usize,
    ) -> Result<Self, String> {
        let mut client = OpenRgbClient::connect(address)?;
        client.set_custom_mode(index)?;
        let mut colors = colors;
        colors.resize(num_leds, ColorRgb::BLACK);
        Ok(Self {
            address: address.to_owned(),
            index,
            zone_ranges,
            colors,
            client,
            custom_mode: true,
        })
    }

    pub fn bus_key(&self) -> BusKey {
        BusKey::OpenRgb(self.index)
    }

    fn send(&mut self) -> Result<(), HalError> {
        if !self.custom_mode {
            self.client
                .set_custom_mode(self.index)
                .map_err(HalError::Transport)?;
            self.custom_mode = true;
        }
        self.client
            .update_leds(self.index, &self.colors)
            .map_err(HalError::Transport)
    }

    fn reconnect(&mut self) -> Result<(), HalError> {
        self.client = OpenRgbClient::connect(&self.address).map_err(HalError::Transport)?;
        self.custom_mode = false;
        self.send()
    }
}

impl RgbDevice for OpenRgbDevice {
    fn set_zone(&mut self, zone: usize, color: ColorRgb) -> Result<(), HalError> {
        let (start, count) = *self
            .zone_ranges
            .get(zone)
            .ok_or(HalError::InvalidZone(zone))?;
        let end = (start + count).min(self.colors.len());
        if start >= end {
            return Err(HalError::InvalidZone(zone));
        }
        for slot in &mut self.colors[start..end] {
            *slot = color;
        }

        if let Err(first) = self.send() {
            tracing::warn!(
                index = self.index,
                %first,
                "conexión OpenRGB perdida; reintentando"
            );
            self.reconnect()
                .map_err(|second| HalError::Transport(format!("{first}; reconexión: {second}")))?;
        }
        Ok(())
    }
}

/// Busca OpenRGB, arranca su servidor si hace falta y devuelve los dispositivos.
pub fn discover(
    prefs: &OpenRgbPrefs,
    warnings: &mut Vec<String>,
) -> Vec<(DeviceMeta, OpenRgbDevice)> {
    if !prefs.enabled {
        return Vec::new();
    }

    let address = prefs.address();
    let mut client = match OpenRgbClient::connect(&address) {
        Ok(client) => client,
        Err(connect_error) => {
            if !prefs.auto_start {
                warnings.push(format!(
                    "OpenRGB no está escuchando en {address}. Abre OpenRGB con el servidor SDK activo \
                     o activa openrgb.auto_start en config.json."
                ));
                return Vec::new();
            }

            let Some(executable) = find_openrgb(prefs) else {
                warnings.push(
                    "OpenRGB no está instalado o no se encontró OpenRGB.exe. \
                     Sin OpenRGB solo están disponibles HID/SMBus configurados a mano."
                        .to_owned(),
                );
                return Vec::new();
            };

            tracing::info!(
                "Iniciando OpenRGB desde {} (puede tardar unos segundos)...",
                executable.display()
            );
            if let Err(error) = start_openrgb(&executable) {
                warnings.push(format!("No se pudo iniciar OpenRGB: {error}"));
                return Vec::new();
            }

            match wait_for_server(&address, Duration::from_secs(12)) {
                Ok(server) => server,
                Err(error) => {
                    warnings.push(format!(
                        "OpenRGB no abrió el servidor ({connect_error}; {error}). \
                         Ábrelo manualmente y activa el servidor SDK."
                    ));
                    return Vec::new();
                }
            }
        }
    };

    let count = match wait_for_stable_count(&mut client, Duration::from_secs(6)) {
        Ok(count) => count,
        Err(error) => {
            warnings.push(format!(
                "OpenRGB conectado pero no devolvió dispositivos: {error}"
            ));
            return Vec::new();
        }
    };

    if count == 0 {
        warnings.push(
            "OpenRGB está activo pero todavía no ha detectado dispositivos. \
             Espera unos segundos y vuelve a abrir rgb-lite."
                .to_owned(),
        );
        return Vec::new();
    }

    let mut controllers = Vec::new();
    for index in 0..count {
        match client.controller_data(index) {
            Ok(data) => controllers.push((index, data)),
            Err(error) => warnings.push(format!(
                "OpenRGB: no se pudo leer el controlador {index}: {error}"
            )),
        }
    }
    drop(client);

    if controllers.is_empty() {
        warnings.push("OpenRGB está activo pero no expone ningún controlador.".to_owned());
        return Vec::new();
    }

    let mut devices = Vec::new();
    for (index, controller) in controllers {
        if controller.num_leds == 0 || controller.zones.is_empty() {
            continue;
        }

        let mut ranges = Vec::with_capacity(controller.zones.len());
        let mut start = 0usize;
        for zone in &controller.zones {
            let leds = zone.leds.min(controller.num_leds.saturating_sub(start));
            ranges.push((start, leds));
            start += leds;
        }

        let id = stable_device_id(&controller, index);
        let bus = format!("openrgb:{index}");
        let meta = DeviceMeta {
            id: id.clone(),
            name: controller.name.clone(),
            backend: crate::hal::Backend::OpenRgb,
            bus,
            zones: controller
                .zones
                .iter()
                .enumerate()
                .map(|(zone_index, zone)| {
                    let offset = ranges.get(zone_index).map(|(start, _)| *start).unwrap_or(0);
                    let current = controller
                        .colors
                        .get(offset)
                        .copied()
                        .unwrap_or(ColorRgb::BLACK);
                    let name = if zone.name.trim().is_empty() || zone.name == "Unknown" {
                        format!("Zona {}", zone_index + 1)
                    } else {
                        zone.name.clone()
                    };
                    ZoneMeta {
                        name,
                        default_color: if current.is_black() {
                            default_palette(zone_index)
                        } else {
                            current
                        },
                    }
                })
                .collect(),
        };

        match OpenRgbDevice::open(
            &address,
            index,
            controller.colors.clone(),
            ranges,
            controller.num_leds,
        ) {
            Ok(device) => devices.push((meta, device)),
            Err(error) => warnings.push(format!(
                "OpenRGB: no se pudo abrir {}: {error}",
                controller.name
            )),
        }
    }

    if !devices.is_empty() {
        warnings.push(format!(
            "OpenRGB conectado: {} dispositivos. Para RAM/GPU por SMBus, cierra OpenRGB \
             y ejecuta rgb-lite como administrador (o usa la tarea elevada).",
            devices.len()
        ));
    }

    devices
}

fn stable_device_id(controller: &ControllerData, index: u32) -> String {
    let mut hasher = DefaultHasher::new();
    controller.name.hash(&mut hasher);
    controller.vendor.hash(&mut hasher);
    controller.description.hash(&mut hasher);
    controller.location.hash(&mut hasher);
    index.hash(&mut hasher);
    format!("openrgb-{:016x}", hasher.finish())
}

fn default_palette(zone: usize) -> ColorRgb {
    const PALETTE: [ColorRgb; 6] = [
        ColorRgb::new(0, 130, 110),
        ColorRgb::new(110, 70, 255),
        ColorRgb::new(255, 110, 30),
        ColorRgb::new(0, 150, 255),
        ColorRgb::new(255, 60, 120),
        ColorRgb::new(120, 200, 40),
    ];
    PALETTE[zone % PALETTE.len()]
}

fn find_openrgb(prefs: &OpenRgbPrefs) -> Option<PathBuf> {
    if let Some(path) = prefs
        .exe_path
        .as_ref()
        .filter(|path| !path.trim().is_empty())
    {
        let path = PathBuf::from(path);
        if path.is_file() {
            return Some(path);
        }
    }

    let mut candidates = Vec::new();
    for variable in ["ProgramFiles", "ProgramFiles(x86)"] {
        if let Some(root) = std::env::var_os(variable) {
            candidates.push(PathBuf::from(root).join("OpenRGB").join("OpenRGB.exe"));
        }
    }
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        candidates.push(
            PathBuf::from(local)
                .join("Programs")
                .join("OpenRGB")
                .join("OpenRGB.exe"),
        );
    }
    if let Some(path) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path) {
            candidates.push(dir.join("OpenRGB.exe"));
        }
    }

    candidates.into_iter().find(|path| path.is_file())
}

fn start_openrgb(executable: &Path) -> Result<(), String> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;

        std::process::Command::new(executable)
            .args(["--server", "--startminimized", "--noautoconnect"])
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .map_err(|error| error.to_string())?;
    }
    #[cfg(not(windows))]
    {
        std::process::Command::new(executable)
            .args(["--server", "--startminimized", "--noautoconnect"])
            .spawn()
            .map_err(|error| error.to_string())?;
    }
    Ok(())
}

fn wait_for_server(address: &str, timeout: Duration) -> Result<OpenRgbClient, String> {
    let deadline = Instant::now() + timeout;
    let mut last_error = String::new();
    while Instant::now() < deadline {
        match OpenRgbClient::connect(address) {
            Ok(client) => return Ok(client),
            Err(error) => last_error = error,
        }
        std::thread::sleep(Duration::from_millis(300));
    }
    Err(last_error)
}

/// Espera a que el número de controladores deje de cambiar. Al arrancar
/// OpenRGB, el puerto SDK puede abrirse antes de terminar la detección.
fn wait_for_stable_count(client: &mut OpenRgbClient, timeout: Duration) -> Result<u32, String> {
    let deadline = Instant::now() + timeout;
    let mut last = None;
    let mut stable_since = Instant::now();

    loop {
        let count = client.controller_count()?;
        if Some(count) == last {
            if stable_since.elapsed() >= Duration::from_millis(1200) {
                return Ok(count);
            }
        } else {
            last = Some(count);
            stable_since = Instant::now();
        }

        if Instant::now() >= deadline {
            return Ok(count);
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lee_strings_con_longitud() {
        let mut data = Vec::new();
        data.extend_from_slice(&5u16.to_le_bytes());
        data.extend_from_slice(b"hola\0");
        let mut reader = Reader::new(&data);
        assert_eq!(reader.string().unwrap(), "hola");
    }

    #[test]
    fn construye_paleta_de_reserva() {
        assert_ne!(default_palette(0), default_palette(1));
        assert!(!default_palette(0).is_black());
    }
}
