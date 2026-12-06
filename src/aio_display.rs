//! Pantalla LCD de la AIO CPS/PCCOOLER DS360 (plataforma CP3).
//!
//! El bloque expone un puerto serie CDC ACM (`1D6B:0112`, “CP3 USB Device”).
//! La pantalla es de 240×320 y usa el protocolo CP3: paquetes `0x5A` con
//! cabecera HTTP-like y cuerpo JSON, transferencia META → datos → COMMIT.
//!
//! El protocolo se ha medido sobre la unidad real; no se toca el canal de
//! actualización de firmware.

use std::fs;
use std::io::{Cursor, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use image::{imageops, DynamicImage, Rgba, RgbaImage};
use serde_json::{json, Value};
use serialport::{ClearBuffer, SerialPort, SerialPortInfo, SerialPortType};

use crate::config::schema::AioFit;

pub const WIDTH: u32 = 240;
pub const HEIGHT: u32 = 320;
const PACKET_START: u8 = 0x5A;
const PACKET_END: u8 = 0x5A;
const VENDOR_ID: u16 = 0x1D6B;
const PRODUCT_ID: u16 = 0x0112;
const PRODUCT_ID_GT: u16 = 0x011E;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AioDisplayInfo {
    pub port: String,
    pub product: String,
    pub serial: Option<String>,
    pub vid: u16,
    pub pid: u16,
    pub instance_id: Option<String>,
}

impl AioDisplayInfo {
    pub fn label(&self) -> String {
        format!("PCCOOLER CPS DS360 · {}×{} · {}", WIDTH, HEIGHT, self.port)
    }
}

#[derive(Clone, Debug)]
pub struct PreviewFrame {
    pub rgba: Vec<u8>,
    pub delay_ms: u32,
}

#[derive(Clone, Debug)]
pub struct PreparedAioImage {
    pub data: Vec<u8>,
    pub extension: &'static str,
    pub rgba: Vec<u8>,
    pub width: u32,
    pub height: u32,
    /// Fotograma de referencia para reencuadrar vídeos/GIF en la vista previa.
    pub preview: Option<DynamicImage>,
    /// Secuencia corta para animar la vista previa antes de enviar.
    pub preview_frames: Vec<PreviewFrame>,
}

/// Busca la pantalla CP3 entre los puertos serie del sistema.
pub fn discover() -> Option<AioDisplayInfo> {
    let ports = serialport::available_ports().ok()?;
    ports.into_iter().find_map(info_from_port)
}

fn info_from_port(info: SerialPortInfo) -> Option<AioDisplayInfo> {
    let SerialPortType::UsbPort(usb) = &info.port_type else {
        return None;
    };
    if usb.vid != VENDOR_ID || (usb.pid != PRODUCT_ID && usb.pid != PRODUCT_ID_GT) {
        return None;
    }
    Some(AioDisplayInfo {
        port: info.port_name,
        product: usb
            .product
            .clone()
            .filter(|value| !value.trim().is_empty())
            .unwrap_or_else(|| "CP3 USB Device".to_owned()),
        serial: usb.serial_number.clone(),
        vid: usb.vid,
        pid: usb.pid,
        instance_id: usb
            .serial_number
            .as_ref()
            .map(|serial| format!("USB\\VID_{:04X}&PID_{:04X}\\{}", usb.vid, usb.pid, serial)),
    })
}

/// Extensiones de imagen que `image` puede decodificar por contenido.
pub const IMAGE_EXTENSIONS: &[&str] = &[
    "png", "jpg", "jpeg", "jfif", "bmp", "gif", "webp", "tif", "tiff", "ico", "hdr", "exr", "tga",
    "dds", "qoi", "pnm", "ppm", "pgm", "pbm", "pfm", "ff",
];

/// Contenedores de vídeo que se intentan convertir con Media Foundation.
pub const VIDEO_EXTENSIONS: &[&str] = &[
    "mp4", "m4v", "mov", "avi", "wmv", "asf", "mpg", "mpeg", "m2ts", "mts", "ts", "3gp", "3g2",
    "webm", "mkv", "flv", "ogv",
];

fn has_extension(path: &Path, extensions: &[&str]) -> bool {
    path.extension()
        .and_then(|value| value.to_str())
        .map(|value| {
            extensions
                .iter()
                .any(|extension| value.eq_ignore_ascii_case(extension))
        })
        .unwrap_or(false)
}

pub fn is_image_path(path: &Path) -> bool {
    has_extension(path, IMAGE_EXTENSIONS)
}

pub fn is_video_path(path: &Path) -> bool {
    has_extension(path, VIDEO_EXTENSIONS)
}

pub fn is_mp4_path(path: &Path) -> bool {
    path.extension()
        .and_then(|value| value.to_str())
        .map(|value| value.eq_ignore_ascii_case("mp4"))
        .unwrap_or(false)
}

/// Comprueba el contenido, no solo la extensión, para aceptar imágenes con
/// nombres poco habituales.
pub fn looks_like_image(path: &Path) -> bool {
    image::ImageReader::open(path)
        .ok()
        .and_then(|reader| reader.with_guessed_format().ok())
        .and_then(|reader| reader.format())
        .is_some()
}

/// Ruta del MP4 optimizado que se genera a partir de un vídeo elegido.
pub fn optimized_video_path(source: &Path) -> PathBuf {
    let stem = source
        .file_stem()
        .map(|value| value.to_string_lossy().to_string())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "source".to_owned());
    source.with_file_name(format!("{stem}-opt.mp4"))
}

/// Indica si el archivo ya pasó por el optimizador de vídeo.
pub fn is_optimized_video(path: &Path) -> bool {
    path.file_stem()
        .map(|value| value.to_string_lossy().ends_with("-opt"))
        .unwrap_or(false)
}

/// Convierte un vídeo a 240×320, 30 fps y H.264 para que el CP3 pueda
/// decodificarlo sin la reproducción lenta de los MP4 grandes.
#[cfg(windows)]
pub fn optimize_video(
    input: &Path,
    output: &Path,
    fit: AioFit,
    offset_x: i16,
    offset_y: i16,
) -> Result<(), String> {
    if is_gif_path(input) {
        return encode_gif_mp4(input, output, fit, offset_x, offset_y);
    }
    use windows::core::HSTRING;
    use windows::Media::Effects::VideoTransformEffectDefinition;
    use windows::Media::MediaProperties::{MediaEncodingProfile, VideoEncodingQuality};
    use windows::Media::Transcoding::MediaTranscoder;
    use windows::Storage::StorageFile;
    use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};
    use windows::UI::Color;

    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }

    let input = std::path::absolute(input).map_err(|error| {
        format!(
            "no se pudo resolver la ruta del vídeo {}: {error}",
            input.display()
        )
    })?;
    let output = std::path::absolute(output).map_err(|error| {
        format!(
            "no se pudo resolver la ruta de salida {}: {error}",
            output.display()
        )
    })?;
    if let Some(parent) = output.parent() {
        fs::create_dir_all(parent)
            .map_err(|error| format!("no se pudo crear {}: {error}", parent.display()))?;
    }
    let _ = fs::remove_file(&output);
    fs::write(&output, [])
        .map_err(|error| format!("no se pudo preparar {}: {error}", output.display()))?;

    let result = (|| -> Result<(), String> {
        let source = StorageFile::GetFileFromPathAsync(&HSTRING::from(input.as_os_str()))
            .and_then(|operation| operation.join())
            .map_err(|error| format!("no se pudo abrir el vídeo: {error}"))?;
        let destination = StorageFile::GetFileFromPathAsync(&HSTRING::from(output.as_os_str()))
            .and_then(|operation| operation.join())
            .map_err(|error| format!("no se pudo abrir la salida: {error}"))?;

        let video_props = source
            .Properties()
            .and_then(|properties| properties.GetVideoPropertiesAsync())
            .and_then(|operation| operation.join())
            .map_err(|error| format!("no se pudieron leer las propiedades del vídeo: {error}"))?;
        let source_width = video_props.Width().unwrap_or(0) as f32;
        let source_height = video_props.Height().unwrap_or(0) as f32;
        let (out_width, out_height) = if fit == AioFit::Fit {
            fit_video_size(source_width, source_height)
        } else {
            (WIDTH, HEIGHT)
        };

        let profile = MediaEncodingProfile::CreateMp4(VideoEncodingQuality::HD720p)
            .map_err(|error| format!("no se pudo crear el perfil MP4: {error}"))?;
        let video = profile
            .Video()
            .map_err(|error| format!("no se pudo leer el perfil de vídeo: {error}"))?;
        video
            .SetWidth(out_width)
            .and_then(|_| video.SetHeight(out_height))
            .and_then(|_| video.SetBitrate(450_000))
            .map_err(|error| format!("no se pudo configurar el vídeo: {error}"))?;
        let rate = video
            .FrameRate()
            .map_err(|error| format!("no se pudo leer la tasa de fotogramas: {error}"))?;
        rate.SetNumerator(30)
            .and_then(|_| rate.SetDenominator(1))
            .map_err(|error| format!("no se pudo fijar la tasa de fotogramas: {error}"))?;
        if let Ok(audio) = profile.Audio() {
            let _ = audio.SetBitrate(64_000);
        }

        let transcoder = MediaTranscoder::new()
            .map_err(|error| format!("no se pudo iniciar el transcodificador: {error}"))?;
        if fit == AioFit::Fill && source_width > 0.0 && source_height > 0.0 {
            let target_aspect = WIDTH as f32 / HEIGHT as f32;
            let (crop_width, crop_height) = if source_width / source_height > target_aspect {
                (source_height * target_aspect, source_height)
            } else {
                (source_width, source_width / target_aspect)
            };
            let scale_x = crop_width / WIDTH as f32;
            let scale_y = crop_height / HEIGHT as f32;
            let room_x = (source_width - crop_width).max(0.0);
            let room_y = (source_height - crop_height).max(0.0);
            let crop_x = (room_x / 2.0 - f32::from(offset_x) * scale_x).clamp(0.0, room_x);
            let crop_y = (room_y / 2.0 - f32::from(offset_y) * scale_y).clamp(0.0, room_y);
            let transform = VideoTransformEffectDefinition::new()
                .map_err(|error| format!("no se pudo crear el recorte: {error}"))?;
            transcoder
                .AddVideoEffectWithSettings(
                    &transform
                        .ActivatableClassId()
                        .map_err(|error| format!("no se pudo configurar el recorte: {error}"))?,
                    true,
                    &transform
                        .Properties()
                        .map_err(|error| format!("no se pudo configurar el recorte: {error}"))?,
                )
                .map_err(|error| format!("no se pudo añadir el recorte: {error}"))?;
            transform
                .SetOutputSize(windows::Foundation::Size {
                    Width: WIDTH as f32,
                    Height: HEIGHT as f32,
                })
                .and_then(|_| {
                    transform.SetCropRectangle(windows::Foundation::Rect {
                        X: crop_x,
                        Y: crop_y,
                        Width: crop_width,
                        Height: crop_height,
                    })
                })
                .and_then(|_| {
                    transform.SetPaddingColor(Color {
                        A: 255,
                        R: 0,
                        G: 0,
                        B: 0,
                    })
                })
                .map_err(|error| format!("no se pudo aplicar el recorte: {error}"))?;
        }

        let prepared = transcoder
            .PrepareFileTranscodeAsync(&source, &destination, &profile)
            .and_then(|operation| operation.join())
            .map_err(|error| format!("no se pudo preparar la conversión: {error}"))?;
        if !prepared
            .CanTranscode()
            .map_err(|error| format!("no se pudo comprobar la conversión: {error}"))?
        {
            let reason = prepared
                .FailureReason()
                .map(|reason| format!("{reason:?}"))
                .unwrap_or_else(|_| "motivo desconocido".to_owned());
            return Err(format!("Windows no puede convertir este vídeo ({reason})"));
        }
        prepared
            .TranscodeAsync()
            .and_then(|operation| operation.join())
            .map_err(|error| format!("falló la conversión del vídeo: {error}"))?;
        Ok(())
    })();

    match result {
        Ok(()) => {
            let size = fs::metadata(&output).map(|meta| meta.len()).unwrap_or(0);
            if size < 1024 {
                let _ = fs::remove_file(&output);
                Err("el vídeo optimizado salió vacío".to_owned())
            } else {
                tracing::info!(bytes = size, "AIO: vídeo optimizado para el LCD");
                Ok(())
            }
        }
        Err(error) => {
            let _ = fs::remove_file(&output);
            Err(error)
        }
    }
}

/// En plataformas sin Media Foundation no se puede optimizar el vídeo.
#[cfg(not(windows))]
pub fn optimize_video(
    _input: &Path,
    _output: &Path,
    _fit: AioFit,
    _offset_x: i16,
    _offset_y: i16,
) -> Result<(), String> {
    Err("la optimización de vídeo solo está disponible en Windows".to_owned())
}

pub fn is_gif_path(path: &Path) -> bool {
    path.extension()
        .and_then(|value| value.to_str())
        .map(|value| value.eq_ignore_ascii_case("gif"))
        .unwrap_or(false)
}

/// Indica si un GIF tiene más de un fotograma.
pub fn is_animated_gif(path: &Path) -> bool {
    if !is_gif_path(path) {
        return false;
    }
    let Ok(file) = fs::File::open(path) else {
        return false;
    };
    let Ok(decoder) = image::codecs::gif::GifDecoder::new(std::io::BufReader::new(file)) else {
        return false;
    };
    use image::AnimationDecoder;
    decoder.into_frames().take(2).count() > 1
}

fn fit_video_size(source_width: f32, source_height: f32) -> (u32, u32) {
    if source_width <= 0.0 || source_height <= 0.0 {
        return (WIDTH, HEIGHT);
    }
    let scale = (WIDTH as f32 / source_width).min(HEIGHT as f32 / source_height);
    let mut width = (source_width * scale).round().clamp(2.0, WIDTH as f32) as u32;
    let mut height = (source_height * scale).round().clamp(2.0, HEIGHT as f32) as u32;
    width &= !1;
    height &= !1;
    (width.max(2), height.max(2))
}

/// Convierte un GIF animado en un MP4 H.264 de 240×320 a 30 fps. Se usa un
/// `IMFSinkWriter` porque `MediaTranscoder` no acepta GIF como origen.
#[cfg(windows)]
pub fn encode_gif_mp4(
    input: &Path,
    output: &Path,
    fit: AioFit,
    offset_x: i16,
    offset_y: i16,
) -> Result<(), String> {
    use image::codecs::gif::GifDecoder;
    use image::{AnimationDecoder, DynamicImage};
    use std::os::windows::ffi::OsStrExt;
    use windows::core::PCWSTR;
    use windows::Win32::Media::MediaFoundation::{
        MFCreateMediaType, MFCreateMemoryBuffer, MFCreateSample, MFCreateSinkWriterFromURL,
        MFShutdown, MFStartup, MFVideoFormat_H264, MFVideoFormat_RGB32, MFSTARTUP_LITE,
        MF_MT_ALL_SAMPLES_INDEPENDENT, MF_MT_DEFAULT_STRIDE, MF_MT_SAMPLE_SIZE, MF_VERSION,
    };
    use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};

    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }

    let input = std::path::absolute(input)
        .map_err(|error| format!("no se pudo resolver {}: {error}", input.display()))?;
    let output = std::path::absolute(output)
        .map_err(|error| format!("no se pudo resolver {}: {error}", output.display()))?;
    if let Some(parent) = output.parent() {
        fs::create_dir_all(parent)
            .map_err(|error| format!("no se pudo crear {}: {error}", parent.display()))?;
    }
    let _ = fs::remove_file(&output);
    fs::write(&output, [])
        .map_err(|error| format!("no se pudo preparar {}: {error}", output.display()))?;

    let run = (|| -> Result<(), String> {
        let file = fs::File::open(&input)
            .map_err(|error| format!("no se pudo abrir {}: {error}", input.display()))?;
        let decoder = GifDecoder::new(std::io::BufReader::new(file))
            .map_err(|error| format!("no se pudo leer el GIF: {error}"))?;
        let mut frames = decoder.into_frames();
        let first = frames
            .next()
            .ok_or_else(|| "el GIF no tiene fotogramas".to_owned())?
            .map_err(|error| format!("no se pudo decodificar el GIF: {error}"))?;

        let mut path_wide: Vec<u16> = output.as_os_str().encode_wide().collect();
        path_wide.push(0);

        unsafe {
            MFStartup(MF_VERSION, MFSTARTUP_LITE)
                .map_err(|error| format!("no se pudo iniciar Media Foundation: {error}"))?;
        }

        let result = (|| -> Result<(), String> {
            let writer =
                unsafe { MFCreateSinkWriterFromURL(PCWSTR(path_wide.as_ptr()), None, None) }
                    .map_err(|error| format!("no se pudo crear el MP4: {error}"))?;

            let output_type = unsafe { MFCreateMediaType() }
                .map_err(|error| format!("no se pudo crear el tipo de salida: {error}"))?;
            set_media_type_video(&output_type, &MFVideoFormat_H264, 450_000, 240, 320, 30)?;
            let stream = unsafe { writer.AddStream(&output_type) }
                .map_err(|error| format!("no se pudo añadir el vídeo: {error}"))?;

            let input_type = unsafe { MFCreateMediaType() }
                .map_err(|error| format!("no se pudo crear el tipo de entrada: {error}"))?;
            set_media_type_video(&input_type, &MFVideoFormat_RGB32, 0, 240, 320, 30)?;
            unsafe {
                input_type
                    .SetUINT32(&MF_MT_DEFAULT_STRIDE, WIDTH * 4)
                    .and_then(|_| input_type.SetUINT32(&MF_MT_SAMPLE_SIZE, WIDTH * HEIGHT * 4))
                    .and_then(|_| input_type.SetUINT32(&MF_MT_ALL_SAMPLES_INDEPENDENT, 1))
                    .and_then(|_| writer.SetInputMediaType(stream, &input_type, None))
                    .and_then(|_| writer.BeginWriting())
            }
            .map_err(|error| format!("no se pudo iniciar la escritura: {error}"))?;

            let mut timestamp = 0i64;
            let mut encode_frame = |frame: image::Frame| -> Result<(), String> {
                let delay = frame.delay().numer_denom_ms();
                let delay_ms = if delay.1 == 0 {
                    100.0
                } else {
                    delay.0 as f64 / delay.1 as f64
                };
                let hold_ms = delay_ms.max(20.0);
                let repeats = ((hold_ms / (1000.0 / 30.0)).round() as usize).max(1);
                let fitted = fit_image(
                    &DynamicImage::ImageRgba8(frame.into_buffer()),
                    fit,
                    offset_x,
                    offset_y,
                );
                let rgba = fitted.to_rgba8();
                let mut bgra = Vec::with_capacity((WIDTH * HEIGHT * 4) as usize);
                for pixel in rgba.pixels() {
                    let [r, g, b, alpha] = pixel.0;
                    let alpha = u16::from(alpha);
                    let blend = |channel: u8| ((u16::from(channel) * alpha) / 255) as u8;
                    bgra.extend_from_slice(&[blend(b), blend(g), blend(r), 255]);
                }
                for _ in 0..repeats {
                    let sample = unsafe { MFCreateSample() }
                        .map_err(|error| format!("no se pudo crear el fotograma: {error}"))?;
                    let buffer = unsafe { MFCreateMemoryBuffer(bgra.len() as u32) }
                        .map_err(|error| format!("no se pudo crear el búfer: {error}"))?;
                    unsafe {
                        let mut pointer = std::ptr::null_mut();
                        buffer
                            .Lock(&mut pointer, None, None)
                            .map_err(|error| format!("no se pudo bloquear el búfer: {error}"))?;
                        std::ptr::copy_nonoverlapping(bgra.as_ptr(), pointer, bgra.len());
                        buffer
                            .Unlock()
                            .map_err(|error| format!("no se pudo desbloquear el búfer: {error}"))?;
                        buffer
                            .SetCurrentLength(bgra.len() as u32)
                            .map_err(|error| format!("no se pudo fijar el búfer: {error}"))?;
                        sample
                            .AddBuffer(&buffer)
                            .map_err(|error| format!("no se pudo añadir el búfer: {error}"))?;
                        sample
                            .SetSampleTime(timestamp)
                            .and_then(|_| sample.SetSampleDuration(333_333))
                            .and_then(|_| writer.WriteSample(stream, &sample))
                            .map_err(|error| format!("no se pudo escribir el vídeo: {error}"))?;
                    }
                    timestamp += 333_333;
                }
                Ok(())
            };

            encode_frame(first)?;
            for frame in frames {
                encode_frame(frame.map_err(|error| format!("GIF dañado: {error}"))?)?;
            }
            unsafe {
                writer
                    .Finalize()
                    .map_err(|error| format!("no se pudo cerrar el MP4: {error}"))
            }
        })();

        unsafe {
            let _ = MFShutdown();
        }
        result
    })();

    match run {
        Ok(()) => {
            let size = fs::metadata(&output).map(|meta| meta.len()).unwrap_or(0);
            if size < 1024 {
                let _ = fs::remove_file(&output);
                Err("el GIF convertido salió vacío".to_owned())
            } else {
                tracing::info!(bytes = size, "AIO: GIF animado convertido a MP4");
                Ok(())
            }
        }
        Err(error) => {
            let _ = fs::remove_file(&output);
            Err(error)
        }
    }
}

#[cfg(windows)]
fn set_media_type_video(
    media_type: &windows::Win32::Media::MediaFoundation::IMFMediaType,
    subtype: &windows::core::GUID,
    bitrate: u32,
    width: u32,
    height: u32,
    fps: u32,
) -> Result<(), String> {
    use windows::Win32::Media::MediaFoundation::{
        MFMediaType_Video, MFVideoInterlace_Progressive, MF_MT_AVG_BITRATE, MF_MT_FRAME_RATE,
        MF_MT_FRAME_SIZE, MF_MT_INTERLACE_MODE, MF_MT_MAJOR_TYPE, MF_MT_PIXEL_ASPECT_RATIO,
        MF_MT_SUBTYPE,
    };
    unsafe {
        media_type
            .SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)
            .and_then(|_| media_type.SetGUID(&MF_MT_SUBTYPE, subtype))
            .and_then(|_| {
                media_type.SetUINT64(
                    &MF_MT_FRAME_SIZE,
                    (u64::from(width) << 32) | u64::from(height),
                )
            })
            .and_then(|_| media_type.SetUINT64(&MF_MT_FRAME_RATE, (u64::from(fps) << 32) | 1))
            .and_then(|_| media_type.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, (1 << 32) | 1))
            .and_then(|_| {
                media_type.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)
            })
            .and_then(|_| {
                if bitrate > 0 {
                    media_type.SetUINT32(&MF_MT_AVG_BITRATE, bitrate)
                } else {
                    Ok(())
                }
            })
            .map_err(|error| format!("no se pudo configurar el tipo de vídeo: {error}"))
    }
}

/// Prepara una imagen o un vídeo MP4. Los MP4 se envían tal cual; el
/// controlador CP3 se encarga de reproducirlos en el LCD.
#[cfg(windows)]
struct Mp4Encoder {
    writer: windows::Win32::Media::MediaFoundation::IMFSinkWriter,
    stream: u32,
    timestamp: i64,
}

#[cfg(windows)]
impl Mp4Encoder {
    fn new(output: &Path, width: u32, height: u32) -> Result<Self, String> {
        use std::os::windows::ffi::OsStrExt;
        use windows::core::PCWSTR;
        use windows::Win32::Media::MediaFoundation::{
            MFCreateMediaType, MFCreateSinkWriterFromURL, MFVideoFormat_H264, MFVideoFormat_RGB32,
            MF_MT_ALL_SAMPLES_INDEPENDENT, MF_MT_DEFAULT_STRIDE, MF_MT_SAMPLE_SIZE,
        };

        let mut path_wide: Vec<u16> = output.as_os_str().encode_wide().collect();
        path_wide.push(0);
        let writer = unsafe { MFCreateSinkWriterFromURL(PCWSTR(path_wide.as_ptr()), None, None) }
            .map_err(|error| format!("no se pudo crear el MP4 temporal: {error}"))?;
        let output_type = unsafe { MFCreateMediaType() }
            .map_err(|error| format!("no se pudo crear el tipo de salida: {error}"))?;
        set_media_type_video(
            &output_type,
            &MFVideoFormat_H264,
            450_000,
            width,
            height,
            30,
        )?;
        let stream = unsafe { writer.AddStream(&output_type) }
            .map_err(|error| format!("no se pudo añadir el vídeo: {error}"))?;
        let input_type = unsafe { MFCreateMediaType() }
            .map_err(|error| format!("no se pudo crear el tipo de entrada: {error}"))?;
        set_media_type_video(&input_type, &MFVideoFormat_RGB32, 0, width, height, 30)?;
        unsafe {
            input_type
                .SetUINT32(&MF_MT_DEFAULT_STRIDE, width * 4)
                .and_then(|_| input_type.SetUINT32(&MF_MT_SAMPLE_SIZE, width * height * 4))
                .and_then(|_| input_type.SetUINT32(&MF_MT_ALL_SAMPLES_INDEPENDENT, 1))
                .and_then(|_| writer.SetInputMediaType(stream, &input_type, None))
                .and_then(|_| writer.BeginWriting())
        }
        .map_err(|error| format!("no se pudo iniciar la escritura: {error}"))?;
        Ok(Self {
            writer,
            stream,
            timestamp: 0,
        })
    }

    fn write(&mut self, rgba: &RgbaImage) -> Result<(), String> {
        use windows::Win32::Media::MediaFoundation::{MFCreateMemoryBuffer, MFCreateSample};

        let mut bgra = Vec::with_capacity((WIDTH * HEIGHT * 4) as usize);
        for pixel in rgba.pixels() {
            let [r, g, b, _] = pixel.0;
            bgra.extend_from_slice(&[b, g, r, 255]);
        }
        let sample = unsafe { MFCreateSample() }
            .map_err(|error| format!("no se pudo crear el fotograma: {error}"))?;
        let buffer = unsafe { MFCreateMemoryBuffer(bgra.len() as u32) }
            .map_err(|error| format!("no se pudo crear el búfer: {error}"))?;
        unsafe {
            let mut pointer = std::ptr::null_mut();
            buffer
                .Lock(&mut pointer, None, None)
                .map_err(|error| format!("no se pudo bloquear el búfer: {error}"))?;
            std::ptr::copy_nonoverlapping(bgra.as_ptr(), pointer, bgra.len());
            buffer
                .Unlock()
                .map_err(|error| format!("no se pudo desbloquear el búfer: {error}"))?;
            buffer
                .SetCurrentLength(bgra.len() as u32)
                .map_err(|error| format!("no se pudo fijar el búfer: {error}"))?;
            sample
                .AddBuffer(&buffer)
                .map_err(|error| format!("no se pudo añadir el búfer: {error}"))?;
            sample
                .SetSampleTime(self.timestamp)
                .and_then(|_| sample.SetSampleDuration(333_333))
                .and_then(|_| self.writer.WriteSample(self.stream, &sample))
                .map_err(|error| format!("no se pudo escribir el vídeo: {error}"))?;
        }
        self.timestamp += 333_333;
        Ok(())
    }

    fn finish(self) -> Result<(), String> {
        unsafe {
            self.writer
                .Finalize()
                .map_err(|error| format!("no se pudo cerrar el MP4: {error}"))
        }
    }
}

/// Hornea las temperaturas en un MP4 ya optimizado. El resultado siempre es
/// 240×320 y conserva la composición del vídeo original con bandas si hace falta.
#[cfg(windows)]
pub fn bake_temperature_overlay_video(
    input: &Path,
    output: &Path,
    snapshot: &crate::sensors::TemperatureSnapshot,
    overlay: &crate::config::schema::TemperatureOverlayConfig,
) -> Result<(), String> {
    use std::os::windows::ffi::OsStrExt;
    use windows::core::PCWSTR;
    use windows::Win32::Media::MediaFoundation::{
        IMFAttributes, MFCreateAttributes, MFCreateMediaType, MFCreateSourceReaderFromURL,
        MFMediaType_Video, MFShutdown, MFStartup, MFVideoFormat_RGB32,
        MFVideoInterlace_Progressive, MFSTARTUP_LITE, MF_MT_DEFAULT_STRIDE, MF_MT_FRAME_SIZE,
        MF_MT_INTERLACE_MODE, MF_MT_MAJOR_TYPE, MF_MT_SUBTYPE, MF_SOURCE_READERF_ENDOFSTREAM,
        MF_SOURCE_READER_ALL_STREAMS, MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING,
        MF_SOURCE_READER_FIRST_VIDEO_STREAM, MF_VERSION,
    };
    use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};

    if !overlay.enabled {
        return Err("la superposición de temperaturas está desactivada".to_owned());
    }
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    let input = std::path::absolute(input)
        .map_err(|error| format!("no se pudo resolver {}: {error}", input.display()))?;
    let output = std::path::absolute(output)
        .map_err(|error| format!("no se pudo resolver {}: {error}", output.display()))?;
    if let Some(parent) = output.parent() {
        fs::create_dir_all(parent)
            .map_err(|error| format!("no se pudo crear {}: {error}", parent.display()))?;
    }
    let _ = fs::remove_file(&output);
    let mut path_wide: Vec<u16> = output.as_os_str().encode_wide().collect();
    path_wide.push(0);
    let mut input_wide: Vec<u16> = input.as_os_str().encode_wide().collect();
    input_wide.push(0);

    unsafe {
        MFStartup(MF_VERSION, MFSTARTUP_LITE)
            .map_err(|error| format!("no se pudo iniciar Media Foundation: {error}"))?;
    }
    let result = (|| -> Result<(), String> {
        let mut attributes: Option<IMFAttributes> = None;
        unsafe { MFCreateAttributes(&mut attributes, 1) }
            .map_err(|error| format!("no se pudieron crear los atributos: {error}"))?;
        let attributes =
            attributes.ok_or_else(|| "no se pudieron crear los atributos de vídeo".to_owned())?;
        unsafe { attributes.SetUINT32(&MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, 1) }
            .map_err(|error| format!("no se pudo activar el procesado de vídeo: {error}"))?;
        let reader =
            unsafe { MFCreateSourceReaderFromURL(PCWSTR(input_wide.as_ptr()), &attributes) }
                .map_err(|error| format!("no se pudo abrir el vídeo: {error}"))?;
        let stream = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
        unsafe {
            reader
                .SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false)
                .and_then(|_| reader.SetStreamSelection(stream, true))
        }
        .map_err(|error| format!("no se pudo seleccionar el vídeo: {error}"))?;
        let media_type = unsafe { MFCreateMediaType() }
            .map_err(|error| format!("no se pudo crear el tipo de vídeo: {error}"))?;
        unsafe {
            media_type
                .SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)
                .and_then(|_| media_type.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32))
                .and_then(|_| {
                    media_type
                        .SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)
                })
                .and_then(|_| reader.SetCurrentMediaType(stream, None, &media_type))
        }
        .map_err(|error| format!("no se pudo preparar el vídeo: {error}"))?;
        let current = unsafe { reader.GetCurrentMediaType(stream) }
            .map_err(|error| format!("no se pudo leer el formato final: {error}"))?;
        let size = unsafe { current.GetUINT64(&MF_MT_FRAME_SIZE) }
            .map_err(|error| format!("no se pudo leer el tamaño: {error}"))?;
        let source_width = (size >> 32) as u32;
        let source_height = size as u32;
        let reported_stride = unsafe {
            current
                .GetUINT32(&MF_MT_DEFAULT_STRIDE)
                .unwrap_or(source_width * 4) as i32
        };

        let mut encoder = Mp4Encoder::new(&output, WIDTH, HEIGHT)?;
        loop {
            let mut flags = 0u32;
            let mut sample = None;
            unsafe {
                reader.ReadSample(stream, 0, None, Some(&mut flags), None, Some(&mut sample))
            }
            .map_err(|error| format!("no se pudo leer el vídeo: {error}"))?;
            if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                break;
            }
            let Some(sample) = sample else {
                continue;
            };
            let buffer = unsafe { sample.ConvertToContiguousBuffer() }
                .map_err(|error| format!("no se pudo convertir el fotograma: {error}"))?;
            let length = unsafe { buffer.GetCurrentLength() }
                .map_err(|error| format!("no se pudo medir el fotograma: {error}"))?
                as usize;
            let mut pointer = std::ptr::null_mut();
            unsafe {
                buffer
                    .Lock(&mut pointer, None, None)
                    .map_err(|error| format!("no se pudo leer el fotograma: {error}"))?;
            }
            let raw = unsafe { std::slice::from_raw_parts(pointer, length) };
            let row_bytes = if source_height > 0 && length % source_height as usize == 0 {
                length / source_height as usize
            } else {
                (source_width * 4) as usize
            };
            let stride = if reported_stride < 0 {
                -(row_bytes as i32)
            } else {
                row_bytes as i32
            };
            let stride_abs = stride.unsigned_abs() as usize;
            let mut source = RgbaImage::new(source_width, source_height);
            for y in 0..source_height as usize {
                let source_y = if stride < 0 {
                    source_height as usize - 1 - y
                } else {
                    y
                };
                let row_start = source_y.saturating_mul(stride_abs);
                if row_start + source_width as usize * 4 > raw.len() {
                    break;
                }
                for x in 0..source_width as usize {
                    let offset = row_start + x * 4;
                    source.put_pixel(
                        x as u32,
                        y as u32,
                        Rgba([raw[offset + 2], raw[offset + 1], raw[offset], 255]),
                    );
                }
            }
            unsafe {
                let _ = buffer.Unlock();
            }
            let mut frame =
                fit_image(&DynamicImage::ImageRgba8(source), AioFit::Fit, 0, 0).to_rgba8();
            crate::aio_overlay::draw_temperature_overlay(&mut frame, snapshot, overlay);
            encoder.write(&frame)?;
        }
        encoder.finish()
    })();
    unsafe {
        let _ = MFShutdown();
    }
    match result {
        Ok(()) => Ok(()),
        Err(error) => {
            let _ = fs::remove_file(&output);
            Err(error)
        }
    }
}

#[cfg(not(windows))]
pub fn bake_temperature_overlay_video(
    _input: &Path,
    _output: &Path,
    _snapshot: &crate::sensors::TemperatureSnapshot,
    _overlay: &crate::config::schema::TemperatureOverlayConfig,
) -> Result<(), String> {
    Err("la superposición de vídeo solo está disponible en Windows".to_owned())
}

/// Extrae una secuencia corta del MP4 optimizado para animar la vista previa.
#[cfg(windows)]
pub fn video_preview_frames(
    path: &Path,
    fit: AioFit,
    offset_x: i16,
    offset_y: i16,
) -> Result<Vec<PreviewFrame>, String> {
    use std::os::windows::ffi::OsStrExt;
    use windows::core::PCWSTR;
    use windows::Win32::Media::MediaFoundation::{
        MFCreateMediaType, MFCreateSourceReaderFromURL, MFMediaType_Video, MFShutdown, MFStartup,
        MFVideoFormat_RGB32, MFVideoInterlace_Progressive, MFSTARTUP_LITE, MF_MT_DEFAULT_STRIDE,
        MF_MT_FRAME_SIZE, MF_MT_INTERLACE_MODE, MF_MT_MAJOR_TYPE, MF_MT_SUBTYPE,
        MF_SOURCE_READERF_ENDOFSTREAM, MF_SOURCE_READER_ALL_STREAMS,
        MF_SOURCE_READER_FIRST_VIDEO_STREAM, MF_VERSION,
    };
    use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};

    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    let path = std::path::absolute(path)
        .map_err(|error| format!("no se pudo resolver {}: {error}", path.display()))?;
    let mut path_wide: Vec<u16> = path.as_os_str().encode_wide().collect();
    path_wide.push(0);
    unsafe {
        MFStartup(MF_VERSION, MFSTARTUP_LITE)
            .map_err(|error| format!("no se pudo iniciar Media Foundation: {error}"))?;
    }
    let result = (|| -> Result<Vec<PreviewFrame>, String> {
        let reader = unsafe { MFCreateSourceReaderFromURL(PCWSTR(path_wide.as_ptr()), None) }
            .map_err(|error| format!("no se pudo abrir el vídeo: {error}"))?;
        let stream = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
        unsafe {
            reader
                .SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false)
                .and_then(|_| reader.SetStreamSelection(stream, true))
        }
        .map_err(|error| format!("no se pudo seleccionar el vídeo: {error}"))?;
        let native = unsafe { reader.GetNativeMediaType(stream, 0) }
            .map_err(|error| format!("no se pudo leer el formato: {error}"))?;
        let size = unsafe { native.GetUINT64(&MF_MT_FRAME_SIZE) }
            .map_err(|error| format!("no se pudo leer el tamaño: {error}"))?;
        let width = (size >> 32) as u32;
        let height = size as u32;
        if width == 0 || height == 0 {
            return Err("el vídeo no declara tamaño".to_owned());
        }
        let media_type = unsafe { MFCreateMediaType() }
            .map_err(|error| format!("no se pudo crear el tipo de vídeo: {error}"))?;
        unsafe {
            media_type
                .SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)
                .and_then(|_| media_type.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32))
                .and_then(|_| {
                    media_type.SetUINT64(
                        &MF_MT_FRAME_SIZE,
                        (u64::from(width) << 32) | u64::from(height),
                    )
                })
                .and_then(|_| media_type.SetUINT32(&MF_MT_DEFAULT_STRIDE, width * 4))
                .and_then(|_| {
                    media_type
                        .SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)
                })
                .and_then(|_| reader.SetCurrentMediaType(stream, None, &media_type))
        }
        .map_err(|error| format!("no se pudo preparar la vista previa: {error}"))?;

        let step = 10_000_000 / 20;
        let max_time = 6 * 10_000_000i64;
        let mut next_capture = 0i64;
        let mut frames = Vec::new();
        loop {
            let mut flags = 0u32;
            let mut timestamp = 0i64;
            let mut sample = None;
            unsafe {
                reader.ReadSample(
                    stream,
                    0,
                    None,
                    Some(&mut flags),
                    Some(&mut timestamp),
                    Some(&mut sample),
                )
            }
            .map_err(|error| format!("no se pudo leer el vídeo: {error}"))?;
            if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                break;
            }
            if timestamp > max_time {
                break;
            }
            if timestamp < next_capture {
                continue;
            }
            let Some(sample) = sample else {
                continue;
            };
            let buffer = unsafe { sample.ConvertToContiguousBuffer() }
                .map_err(|error| format!("no se pudo convertir el fotograma: {error}"))?;
            let length = unsafe { buffer.GetCurrentLength() }
                .map_err(|error| format!("no se pudo medir el fotograma: {error}"))?
                as usize;
            let mut pointer = std::ptr::null_mut();
            unsafe {
                buffer
                    .Lock(&mut pointer, None, None)
                    .map_err(|error| format!("no se pudo leer el fotograma: {error}"))?;
            }
            let raw = unsafe { std::slice::from_raw_parts(pointer, length) };
            let reported_stride = unsafe {
                reader
                    .GetCurrentMediaType(stream)
                    .ok()
                    .and_then(|media_type| media_type.GetUINT32(&MF_MT_DEFAULT_STRIDE).ok())
                    .map(|stride| stride as i32)
                    .unwrap_or((width * 4) as i32)
            };
            let row_bytes = if height > 0 && length % height as usize == 0 {
                length / height as usize
            } else {
                (width * 4) as usize
            };
            let stride = if reported_stride < 0 {
                -(row_bytes as i32)
            } else {
                row_bytes as i32
            };
            let stride_abs = stride.unsigned_abs() as usize;
            let mut rgba = vec![0u8; (WIDTH * HEIGHT * 4) as usize];
            let mut source = RgbaImage::new(width, height);
            for y in 0..height as usize {
                let source_y = if stride < 0 {
                    height as usize - 1 - y
                } else {
                    y
                };
                let row_start = source_y.saturating_mul(stride_abs);
                if row_start + width as usize * 4 > raw.len() {
                    break;
                }
                for x in 0..width as usize {
                    let offset = row_start + x * 4;
                    source.put_pixel(
                        x as u32,
                        y as u32,
                        Rgba([raw[offset + 2], raw[offset + 1], raw[offset], 255]),
                    );
                }
            }
            unsafe {
                let _ = buffer.Unlock();
            }
            let fitted =
                fit_image(&DynamicImage::ImageRgba8(source), fit, offset_x, offset_y).to_rgba8();
            rgba.copy_from_slice(fitted.as_raw());
            frames.push(PreviewFrame {
                rgba,
                delay_ms: 1000 / 20,
            });
            next_capture += step;
            if frames.len() >= 120 {
                break;
            }
        }
        Ok(frames)
    })();
    unsafe {
        let _ = MFShutdown();
    }
    result
}

#[cfg(not(windows))]
pub fn video_preview_frames(
    _path: &Path,
    _fit: AioFit,
    _offset_x: i16,
    _offset_y: i16,
) -> Result<Vec<PreviewFrame>, String> {
    Err("la vista previa de vídeo solo está disponible en Windows".to_owned())
}

/// Extrae un fotograma del vídeo mediante el proveedor de miniaturas de
/// Windows. Se usa solo para la vista previa; el envío sigue siendo el MP4.
#[cfg(windows)]
pub fn video_thumbnail(path: &Path) -> Result<DynamicImage, String> {
    use windows::core::HSTRING;
    use windows::Storage::FileProperties::{ThumbnailMode, ThumbnailOptions};
    use windows::Storage::StorageFile;
    use windows::Storage::Streams::DataReader;

    let path = std::path::absolute(path)
        .map_err(|error| format!("no se pudo resolver {}: {error}", path.display()))?;
    let file = StorageFile::GetFileFromPathAsync(&HSTRING::from(path.as_os_str()))
        .and_then(|operation| operation.join())
        .map_err(|error| format!("no se pudo abrir el vídeo: {error}"))?;
    let thumbnail = file
        .GetThumbnailAsync(
            ThumbnailMode::VideosView,
            320,
            ThumbnailOptions::ResizeThumbnail,
        )
        .and_then(|operation| operation.join())
        .map_err(|error| format!("no se pudo obtener la miniatura: {error}"))?;
    let size = thumbnail
        .Size()
        .map_err(|error| format!("no se pudo leer la miniatura: {error}"))? as u32;
    if size == 0 {
        return Err("Windows no generó miniatura para este vídeo".to_owned());
    }
    let stream = thumbnail
        .GetInputStreamAt(0)
        .map_err(|error| format!("no se pudo abrir la miniatura: {error}"))?;
    let reader = DataReader::CreateDataReader(&stream)
        .map_err(|error| format!("no se pudo leer la miniatura: {error}"))?;
    reader
        .LoadAsync(size)
        .and_then(|operation| operation.join())
        .map_err(|error| format!("no se pudo cargar la miniatura: {error}"))?;
    let mut bytes = vec![0u8; size as usize];
    reader
        .ReadBytes(&mut bytes)
        .map_err(|error| format!("no se pudo copiar la miniatura: {error}"))?;
    image::load_from_memory(&bytes)
        .map_err(|error| format!("no se pudo decodificar la miniatura: {error}"))
}

#[cfg(not(windows))]
pub fn video_thumbnail(_path: &Path) -> Result<DynamicImage, String> {
    Err("la miniatura de vídeo solo está disponible en Windows".to_owned())
}

/// Reencuadra un fotograma ya decodificado para la vista previa.
pub fn render_preview(
    source: &DynamicImage,
    fit: AioFit,
    offset_x: i16,
    offset_y: i16,
) -> RgbaImage {
    fit_image(source, fit, offset_x, offset_y).to_rgba8()
}

pub fn prepare_media(
    path: &Path,
    fit: AioFit,
    offset_x: i16,
    offset_y: i16,
) -> Result<PreparedAioImage, String> {
    if is_video_path(path) {
        let data = fs::read(path)
            .map_err(|error| format!("no se pudo leer {}: {error}", path.display()))?;
        let preview = video_thumbnail(path).ok();
        let preview_frames =
            video_preview_frames(path, fit, offset_x, offset_y).unwrap_or_default();
        let rgba = preview_frames
            .first()
            .map(|frame| frame.rgba.clone())
            .or_else(|| {
                preview.as_ref().map(|thumbnail| {
                    fit_image(thumbnail, fit, offset_x, offset_y)
                        .to_rgba8()
                        .into_raw()
                })
            })
            .unwrap_or_else(video_placeholder_rgba);
        return Ok(PreparedAioImage {
            data,
            extension: "mp4",
            rgba,
            width: WIDTH,
            height: HEIGHT,
            preview,
            preview_frames,
        });
    }
    prepare_image(path, fit, offset_x, offset_y)
}

fn video_placeholder_rgba() -> Vec<u8> {
    let mut canvas = RgbaImage::from_pixel(WIDTH, HEIGHT, Rgba([13, 14, 17, 255]));
    let center = (120.0f32, 150.0f32);
    let radius = 48.0f32;
    for y in 0..HEIGHT {
        for x in 0..WIDTH {
            let dx = x as f32 + 0.5 - center.0;
            let dy = y as f32 + 0.5 - center.1;
            if dx * dx + dy * dy <= radius * radius {
                canvas.put_pixel(x, y, Rgba([28, 31, 38, 255]));
            }
        }
    }
    // Triángulo de reproducción.
    let p = [(103.0f32, 122.0f32), (103.0, 178.0), (154.0, 150.0)];
    for y in 120..181 {
        for x in 100..157 {
            let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
            if point_in_triangle((px, py), p) {
                canvas.put_pixel(x, y, Rgba([0, 229, 255, 255]));
            }
        }
    }
    canvas.into_raw()
}

fn point_in_triangle(point: (f32, f32), triangle: [(f32, f32); 3]) -> bool {
    let (px, py) = point;
    let (ax, ay) = triangle[0];
    let (bx, by) = triangle[1];
    let (cx, cy) = triangle[2];
    let d1 = (px - bx) * (ay - by) - (ax - bx) * (py - by);
    let d2 = (px - cx) * (by - cy) - (bx - cx) * (py - cy);
    let d3 = (px - ax) * (cy - ay) - (cx - ax) * (py - ay);
    let has_neg = d1 < 0.0 || d2 < 0.0 || d3 < 0.0;
    let has_pos = d1 > 0.0 || d2 > 0.0 || d3 > 0.0;
    !(has_neg && has_pos)
}

/// Carga una imagen, la adapta a 240×320 y la deja lista para enviar.
pub fn prepare_image(
    path: &Path,
    fit: AioFit,
    offset_x: i16,
    offset_y: i16,
) -> Result<PreparedAioImage, String> {
    let source = image::ImageReader::open(path)
        .map_err(|error| format!("no se pudo abrir {}: {error}", path.display()))?
        .with_guessed_format()
        .map_err(|error| format!("no se pudo identificar {}: {error}", path.display()))?
        .decode()
        .map_err(|error| format!("no se pudo decodificar {}: {error}", path.display()))?;
    let fitted = fit_image(&source, fit, offset_x, offset_y);
    let rgba = fitted.to_rgba8();
    let (width, height) = rgba.dimensions();
    let (data, extension) = encode_best(&fitted)?;

    Ok(PreparedAioImage {
        data,
        extension,
        rgba: rgba.into_raw(),
        width,
        height,
        preview: None,
        preview_frames: Vec::new(),
    })
}

/// Genera la imagen de bienvenida con el logo real de RGB-Lite.
pub fn default_image() -> Result<PreparedAioImage, String> {
    let logo = image::load_from_memory_with_format(
        include_bytes!("../assets/icon-256.png"),
        image::ImageFormat::Png,
    )
    .map_err(|error| format!("no se pudo cargar el logo: {error}"))?
    .resize_exact(220, 220, imageops::FilterType::Lanczos3);

    let mut canvas = RgbaImage::from_pixel(WIDTH, HEIGHT, Rgba([13, 14, 17, 255]));
    let x = (WIDTH.saturating_sub(220)) / 2;
    let y = (HEIGHT.saturating_sub(220)) / 2;
    imageops::overlay(&mut canvas, &logo.to_rgba8(), i64::from(x), i64::from(y));

    let image = DynamicImage::ImageRgba8(canvas);
    let rgba = image.to_rgba8();
    let png = encode_png(&image)?;
    Ok(PreparedAioImage {
        data: png,
        extension: "png",
        rgba: rgba.into_raw(),
        width: WIDTH,
        height: HEIGHT,
        preview: None,
        preview_frames: Vec::new(),
    })
}

/// Codifica un lienzo RGBA ya compuesto (por ejemplo, con temperaturas).
pub fn encode_canvas(canvas: &RgbaImage) -> Result<(Vec<u8>, &'static str), String> {
    encode_best(&DynamicImage::ImageRgba8(canvas.clone()))
}

/// El dispositivo acepta PNG y JPEG. Para fotos, JPEG ocupa mucho menos y
/// evita transferencias de decenas de segundos por el puerto serie.
fn encode_best(image: &DynamicImage) -> Result<(Vec<u8>, &'static str), String> {
    let png = encode_png(image)?;
    let jpeg = encode_jpeg(image, 85)?;
    if jpeg.len() < png.len() {
        Ok((jpeg, "jpg"))
    } else {
        Ok((png, "png"))
    }
}

fn encode_png(image: &DynamicImage) -> Result<Vec<u8>, String> {
    let mut data = Vec::new();
    image
        .write_to(&mut Cursor::new(&mut data), image::ImageFormat::Png)
        .map_err(|error| format!("no se pudo codificar el PNG: {error}"))?;
    Ok(data)
}

fn encode_jpeg(image: &DynamicImage, quality: u8) -> Result<Vec<u8>, String> {
    let mut data = Vec::new();
    let mut encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut data, quality);
    encoder
        .encode_image(image)
        .map_err(|error| format!("no se pudo codificar el JPEG: {error}"))?;
    Ok(data)
}

fn fit_image(source: &DynamicImage, fit: AioFit, offset_x: i16, offset_y: i16) -> DynamicImage {
    let offset_x = i32::from(offset_x);
    let offset_y = i32::from(offset_y);
    match fit {
        AioFit::Fit => {
            let scaled = source.resize(WIDTH, HEIGHT, image::imageops::FilterType::Lanczos3);
            let mut canvas = RgbaImage::from_pixel(WIDTH, HEIGHT, Rgba([8, 9, 13, 255]));
            let room_x = WIDTH.saturating_sub(scaled.width()) as i32;
            let room_y = HEIGHT.saturating_sub(scaled.height()) as i32;
            let x = (room_x / 2 + offset_x).clamp(0, room_x);
            let y = (room_y / 2 + offset_y).clamp(0, room_y);
            imageops::overlay(&mut canvas, &scaled.to_rgba8(), i64::from(x), i64::from(y));
            DynamicImage::ImageRgba8(canvas)
        }
        AioFit::Fill => {
            let scale =
                (WIDTH as f32 / source.width() as f32).max(HEIGHT as f32 / source.height() as f32);
            let width = ((source.width() as f32 * scale).round() as u32).max(WIDTH);
            let height = ((source.height() as f32 * scale).round() as u32).max(HEIGHT);
            let scaled = source.resize_exact(width, height, image::imageops::FilterType::Lanczos3);
            let room_x = (width - WIDTH) as i32;
            let room_y = (height - HEIGHT) as i32;
            let x = (room_x / 2 - offset_x).clamp(0, room_x);
            let y = (room_y / 2 - offset_y).clamp(0, room_y);
            scaled.crop_imm(x as u32, y as u32, WIDTH, HEIGHT)
        }
        AioFit::Stretch => {
            source.resize_exact(WIDTH, HEIGHT, image::imageops::FilterType::Lanczos3)
        }
    }
}

/// Envía una imagen y aplica brillo/orientación en la misma conexión.
pub fn send_image(
    port_name: &str,
    brightness: u8,
    rotation: u16,
    data: &[u8],
    filename: &str,
    cancel: &AtomicBool,
) -> Result<(), String> {
    send_image_impl(
        port_name, brightness, rotation, data, filename, cancel, true,
    )
}

/// Igual que `send_image`, pero sin escribir cuatro líneas de log por envío.
/// Se usa para la actualización automática de temperaturas.
pub fn send_image_quiet(
    port_name: &str,
    brightness: u8,
    rotation: u16,
    data: &[u8],
    filename: &str,
    cancel: &AtomicBool,
) -> Result<(), String> {
    send_image_impl(
        port_name, brightness, rotation, data, filename, cancel, false,
    )
}

fn send_image_impl(
    port_name: &str,
    brightness: u8,
    rotation: u16,
    data: &[u8],
    filename: &str,
    cancel: &AtomicBool,
    verbose: bool,
) -> Result<(), String> {
    let deadline = Instant::now()
        + if filename.to_ascii_lowercase().ends_with(".mp4") {
            Duration::from_secs(180)
        } else {
            Duration::from_secs(20)
        };
    if verbose {
        tracing::info!(port = %port_name, "AIO: abriendo puerto");
    }
    let mut session = Session::open(port_name)?;
    if cancel.load(Ordering::Relaxed) {
        return Err("envío cancelado".to_owned());
    }
    if verbose {
        tracing::info!("AIO: conectando");
    }
    session.connect()?;
    session.command(
        "POST brightness",
        &json!({ "value": brightness.min(100) }),
        "brillo",
    )?;
    if matches!(rotation, 0 | 90 | 180 | 270) {
        session.command("POST rotate", &json!({ "degree": rotation }), "orientación")?;
    }
    if cancel.load(Ordering::Relaxed) {
        return Err("envío cancelado".to_owned());
    }
    if verbose {
        tracing::info!(bytes = data.len(), filename = %filename, "AIO: enviando imagen");
    }
    session.send_media(data, filename, cancel, deadline)?;
    session.command(
        "POST transported",
        &json!({ "md5": "todo", "fileName": filename }),
        "confirmación",
    )?;
    if verbose {
        tracing::info!("AIO: imagen confirmada");
    }
    Ok(())
}

pub fn set_power(port_name: &str, on: bool) -> Result<(), String> {
    let mut session = Session::open(port_name)?;
    session.connect()?;
    session.command(
        "POST power",
        &json!({ "event": if on { "resume" } else { "suspend" } }),
        if on { "encender" } else { "apagar" },
    )?;
    Ok(())
}

/// Reinicia el dispositivo USB CP3 por software. Sirve para recuperar el
/// puerto cuando Windows se queda bloqueado abriéndolo, sin desenchufar el AIO.
pub fn reset_device(info: &AioDisplayInfo) -> Result<(), String> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;

        let instance = info
            .instance_id
            .as_ref()
            .ok_or_else(|| "no se pudo identificar el dispositivo CP3".to_owned())?;
        tracing::info!(instance = %instance, "AIO: reiniciando dispositivo USB");
        let output = std::process::Command::new("pnputil.exe")
            .args(["/restart-device", instance])
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .map_err(|error| format!("no se pudo ejecutar pnputil: {error}"))?;
        if !output.status.success() {
            let detail = String::from_utf8_lossy(&output.stdout).trim().to_owned();
            return Err(format!(
                "no se pudo reiniciar la pantalla: {}",
                if detail.is_empty() {
                    "pnputil falló (¿permisos de administrador?)".to_owned()
                } else {
                    detail
                }
            ));
        }
        std::thread::sleep(Duration::from_secs(2));
        tracing::info!("AIO: dispositivo USB reiniciado");
        return Ok(());
    }

    #[cfg(not(windows))]
    {
        let _ = info;
        Err("reiniciar la pantalla solo está disponible en Windows".to_owned())
    }
}

struct Session {
    port: Box<dyn SerialPort>,
    seq: u32,
}

impl Session {
    fn open(port_name: &str) -> Result<Self, String> {
        let mut port = serialport::new(port_name, 115_200)
            .timeout(Duration::from_millis(120))
            .open()
            .map_err(|error| format!("no se pudo abrir {port_name}: {error}"))?;
        let _ = port.write_data_terminal_ready(false);
        let _ = port.write_request_to_send(false);
        let _ = port.clear(ClearBuffer::All);
        std::thread::sleep(Duration::from_millis(120));
        Ok(Self { port, seq: 0 })
    }

    fn connect(&mut self) -> Result<(), String> {
        self.command("POST conn", &json!({}), "conexión")?;
        Ok(())
    }

    fn command(&mut self, verb: &str, body: &Value, label: &str) -> Result<String, String> {
        self.seq += 1;
        let body = serde_json::to_string(body).map_err(|error| error.to_string())?;
        let packet = build_packet(verb, self.seq, body.as_bytes())?;
        self.port
            .write_all(&packet)
            .and_then(|_| self.port.flush())
            .map_err(|error| format!("{label}: no se pudo escribir: {error}"))?;
        let response = read_response(self.port.as_mut())?;
        if !response.contains("200") && !response.contains("\"success\"") {
            return Err(format!(
                "{label}: respuesta inesperada ({})",
                response.chars().take(120).collect::<String>()
            ));
        }
        Ok(response)
    }

    fn send_media(
        &mut self,
        data: &[u8],
        filename: &str,
        cancel: &AtomicBool,
        deadline: Instant,
    ) -> Result<(), String> {
        if cancel.load(Ordering::Relaxed) {
            return Err("envío cancelado".to_owned());
        }
        if Instant::now() > deadline {
            return Err("tiempo de envío agotado".to_owned());
        }
        self.command(
            "POST transport",
            &json!({
                "type": "media",
                "fileSize": data.len(),
                "fileName": filename,
            }),
            "cabecera de imagen",
        )?;
        // El dispositivo acepta bloques de 1024 B.
        const BLOCK: usize = 1024;
        for chunk in data.chunks(BLOCK) {
            if cancel.load(Ordering::Relaxed) {
                return Err("envío cancelado".to_owned());
            }
            if Instant::now() > deadline {
                return Err("tiempo de envío agotado".to_owned());
            }
            self.port
                .write_all(chunk)
                .map_err(|error| format!("imagen: no se pudo enviar: {error}"))?;
            std::thread::sleep(Duration::from_millis(1));
        }
        self.port
            .flush()
            .map_err(|error| format!("imagen: no se pudo vaciar el buffer: {error}"))?;
        std::thread::sleep(Duration::from_millis(120));
        Ok(())
    }
}

fn build_packet(verb: &str, seq: u32, body: &[u8]) -> Result<Vec<u8>, String> {
    let date = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|error| error.to_string())?
        .as_millis();
    let header = format!(
        "{verb} 1\r\nSeqNumber={seq}\r\nDate={date}\r\nContentType=json\r\nContentLength={}\r\n\r\n",
        body.len()
    );
    let mut payload = header.into_bytes();
    payload.extend_from_slice(body);

    let total = 3 + payload.len() + 2;
    if total > u16::MAX as usize {
        return Err("paquete demasiado grande".to_owned());
    }
    let length = (total as u16).to_be_bytes();
    let checksum = length
        .iter()
        .chain(payload.iter())
        .fold(0u8, |sum, byte| sum.wrapping_add(*byte));

    let mut packet = Vec::with_capacity(total);
    packet.push(PACKET_START);
    packet.extend_from_slice(&length);
    packet.extend_from_slice(&payload);
    packet.push(checksum);
    packet.push(PACKET_END);
    Ok(packet)
}

fn read_response(port: &mut dyn SerialPort) -> Result<String, String> {
    let mut response = Vec::new();
    let mut buffer = [0u8; 4096];
    let deadline = Instant::now() + Duration::from_millis(900);
    while Instant::now() < deadline {
        match port.read(&mut buffer) {
            Ok(0) => {}
            Ok(count) => {
                response.extend_from_slice(&buffer[..count]);
                if response.len() > 2 && response.last() == Some(&PACKET_END) {
                    break;
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::TimedOut => {
                if !response.is_empty() {
                    break;
                }
            }
            Err(error) => return Err(format!("no se pudo leer la respuesta: {error}")),
        }
    }
    Ok(String::from_utf8_lossy(&response).into_owned())
}

/// Copia una imagen junto al ejecutable para que siga disponible al reiniciar.
pub fn store_image(base_dir: &Path, source: &Path) -> Result<PathBuf, String> {
    let dir = base_dir.join("aio");
    fs::create_dir_all(&dir)
        .map_err(|error| format!("no se pudo crear {}: {error}", dir.display()))?;
    let extension = source
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or("png")
        .to_ascii_lowercase();
    let target = dir.join(format!("source.{extension}"));
    if source != target {
        fs::copy(source, &target).map_err(|error| {
            format!(
                "no se pudo copiar {} a {}: {error}",
                source.display(),
                target.display()
            )
        })?;
    }
    Ok(target)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn el_paquete_tiene_longitud_y_checksum_correctos() {
        let packet = build_packet("POST conn", 1, b"{}").unwrap();
        assert_eq!(packet[0], PACKET_START);
        assert_eq!(*packet.last().unwrap(), PACKET_END);
        let total = u16::from_be_bytes([packet[1], packet[2]]) as usize;
        assert_eq!(total, packet.len());
        let checksum = packet[packet.len() - 2];
        let expected = packet[1..packet.len() - 2]
            .iter()
            .fold(0u8, |sum, byte| sum.wrapping_add(*byte));
        assert_eq!(checksum, expected);
    }

    #[test]
    fn una_imagen_se_adapta_a_240x320() {
        let source =
            DynamicImage::ImageRgba8(RgbaImage::from_pixel(640, 480, Rgba([200, 30, 60, 255])));
        let fitted = fit_image(&source, AioFit::Fill, 0, 0);
        assert_eq!((fitted.width(), fitted.height()), (WIDTH, HEIGHT));
    }

    #[test]
    fn el_encuadre_desplaza_la_imagen() {
        let mut source = RgbaImage::from_pixel(400, 400, Rgba([0, 0, 0, 255]));
        for y in 150..250 {
            for x in 150..250 {
                source.put_pixel(x, y, Rgba([255, 255, 255, 255]));
            }
        }
        let source = DynamicImage::ImageRgba8(source);
        let centroid = |image: &RgbaImage| {
            let mut sum = 0.0;
            let mut count = 0.0;
            for (x, _, pixel) in image.enumerate_pixels() {
                if pixel[0] > 200 {
                    sum += x as f32;
                    count += 1.0;
                }
            }
            sum / count
        };
        let base = fit_image(&source, AioFit::Fill, 0, 0).to_rgba8();
        let shifted = fit_image(&source, AioFit::Fill, 40, 0).to_rgba8();
        assert!((centroid(&shifted) - centroid(&base) - 40.0).abs() < 2.0);
    }

    #[test]
    fn el_tipo_de_imagen_se_reconoce_por_extension() {
        assert!(is_image_path(Path::new("foto.PNG")));
        assert!(is_image_path(Path::new("foto.jpeg")));
        assert!(is_image_path(Path::new("foto.webp")));
        assert!(is_image_path(Path::new("foto.tiff")));
        assert!(!is_image_path(Path::new("notas.txt")));
        assert!(is_video_path(Path::new("clip.mp4")));
        assert!(is_video_path(Path::new("clip.MOV")));
        assert!(is_video_path(Path::new("clip.mkv")));
        assert!(!is_video_path(Path::new("foto.png")));
        assert!(!is_image_path(Path::new("clip.mp4")));
        assert!(!is_image_path(Path::new("notas.txt")));
    }

    #[test]
    fn el_video_optimizado_usa_el_sufijo_opt() {
        let source = Path::new("aio").join("source.mp4");
        let output = optimized_video_path(&source);
        assert_eq!(output, Path::new("aio").join("source-opt.mp4"));
        assert!(is_optimized_video(&output));
        assert!(!is_optimized_video(&source));
    }

    #[test]
    fn la_imagen_de_ejemplo_es_240x320_y_lleva_el_logo() {
        let image = default_image().expect("imagen de ejemplo");
        assert_eq!((image.width, image.height), (WIDTH, HEIGHT));
        assert!(!image.data.is_empty());
        assert_eq!(image.rgba.len(), (WIDTH * HEIGHT * 4) as usize);
    }
}
