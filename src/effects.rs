//! Fuentes en vivo para los efectos: nivel de audio del sistema y ambilight.
//!
//! El animador muestrea estas fuentes y publica el resultado en un
//! `EffectSnapshot` compartido. La UI lo lee para previsualizar los efectos sin
//! bloquearse con capturas de pantalla ni con COM.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use parking_lot::RwLock;

use crate::hal::ColorRgb;

/// Colores medios de la pantalla por zonas. `left`/`right`/`top`/`bottom`
/// permiten que una tira o un ventilador cambien de color según su posición.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AmbilightFrame {
    pub average: ColorRgb,
    pub left: ColorRgb,
    pub right: ColorRgb,
    pub top: ColorRgb,
    pub bottom: ColorRgb,
}

impl AmbilightFrame {
    /// Mezcla izquierda/derecha para un LED en `position` (0 = izquierda,
    /// 1 = derecha). Es el efecto espacial del ambilight.
    pub fn horizontal(&self, position: f32) -> ColorRgb {
        blend(self.left, self.right, position.clamp(0.0, 1.0))
    }

    /// Ajusta la saturación de los cuatro bordes y del color medio.
    pub fn with_saturation(mut self, factor: f32) -> Self {
        let saturate = |color: ColorRgb| saturate(color, factor);
        self.average = saturate(self.average);
        self.left = saturate(self.left);
        self.right = saturate(self.right);
        self.top = saturate(self.top);
        self.bottom = saturate(self.bottom);
        self
    }
}

#[derive(Clone, Copy, Debug)]
pub struct EffectContext {
    /// Nivel de audio ya escalado por la sensibilidad (0-1).
    pub audio: f32,
    /// Colores de pantalla ya saturados según la configuración.
    pub ambilight: AmbilightFrame,
}

impl Default for EffectContext {
    fn default() -> Self {
        Self {
            audio: 0.0,
            ambilight: AmbilightFrame::default(),
        }
    }
}

#[derive(Default)]
struct SampleState {
    audio: f32,
    ambilight: AmbilightFrame,
}

/// Última muestra publicada por el animador. Es barata de clonar y de leer.
#[derive(Clone)]
pub struct EffectSnapshot {
    state: Arc<RwLock<SampleState>>,
    gain: Arc<AtomicU32>,
    saturation: Arc<AtomicU32>,
}

impl Default for EffectSnapshot {
    fn default() -> Self {
        Self::new()
    }
}

impl EffectSnapshot {
    pub fn new() -> Self {
        Self {
            state: Arc::new(RwLock::new(SampleState::default())),
            gain: Arc::new(AtomicU32::new(1.0f32.to_bits())),
            saturation: Arc::new(AtomicU32::new(1.0f32.to_bits())),
        }
    }

    /// Publica la muestra cruda del frame actual.
    pub fn publish(&self, audio: f32, ambilight: AmbilightFrame) {
        let mut state = self.state.write();
        state.audio = audio.clamp(0.0, 1.0);
        state.ambilight = ambilight;
    }

    pub fn set_gain(&self, gain: f32) {
        self.gain
            .store(gain.clamp(0.05, 4.0).to_bits(), Ordering::Relaxed);
    }

    pub fn set_saturation(&self, saturation: f32) {
        self.saturation
            .store(saturation.clamp(0.0, 3.0).to_bits(), Ordering::Relaxed);
    }

    pub fn context(&self) -> EffectContext {
        let state = self.state.read();
        let gain = f32::from_bits(self.gain.load(Ordering::Relaxed));
        let saturation = f32::from_bits(self.saturation.load(Ordering::Relaxed));
        EffectContext {
            audio: (state.audio * gain).clamp(0.0, 1.0),
            ambilight: state.ambilight.with_saturation(saturation),
        }
    }
}

/// Nivel de la mezcla de reproducción del sistema mediante
/// `IAudioMeterInformation`. No captura audio: solo lee el medidor del endpoint
/// predeterminado, así que no necesita permisos especiales.
pub struct AudioSampler {
    #[cfg(windows)]
    meters: Vec<windows::Win32::Media::Audio::Endpoints::IAudioMeterInformation>,
    smoothed: f32,
    retry_at: Instant,
    started: Instant,
    demo: bool,
    warned: bool,
}

impl AudioSampler {
    pub fn new(demo: bool) -> Self {
        Self {
            #[cfg(windows)]
            meters: Vec::new(),
            smoothed: 0.0,
            retry_at: Instant::now(),
            started: Instant::now(),
            demo,
            warned: false,
        }
    }

    pub fn sample(&mut self) -> f32 {
        #[cfg(windows)]
        {
            if self.meters.is_empty() && Instant::now() >= self.retry_at {
                match create_meters() {
                    Ok(meters) => self.meters = meters,
                    Err(error) => {
                        if !self.warned {
                            tracing::warn!(%error, "no se pudo abrir el medidor de audio");
                            self.warned = true;
                        }
                    }
                }
                self.retry_at = Instant::now() + Duration::from_secs(2);
            }
            // Varios endpoints pueden estar activos (altavoces, Sonar, HDMI):
            // usamos el pico mayor para que el efecto siga a lo que suena.
            let peak = self
                .meters
                .iter()
                .filter_map(|meter| unsafe { meter.GetPeakValue().ok() })
                .fold(0.0f32, f32::max)
                .clamp(0.0, 1.0);
            // Ataque rápido y caída suave, como un vúmetro.
            if peak > self.smoothed {
                self.smoothed += (peak - self.smoothed) * 0.72;
            } else {
                self.smoothed *= 0.86;
            }
            self.smoothed = self.smoothed.clamp(0.0, 1.0);
        }
        // En modo simulación no hay audio real: generamos un nivel suave para
        // que los efectos se puedan ver en la demo y en las capturas.
        if self.demo {
            let t = self.started.elapsed().as_secs_f32();
            let wave = 0.30 + 0.28 * (t * 2.4).sin().abs() + 0.12 * (t * 7.0).sin().abs();
            self.smoothed = self.smoothed.max(wave.clamp(0.0, 1.0));
        }
        self.smoothed
    }
}

/// Captura la pantalla a baja resolución y calcula los colores de los bordes.
/// Se limita a `min_interval` para no castigar la GPU ni el compositor.
pub struct AmbilightSampler {
    frame: AmbilightFrame,
    last: Option<Instant>,
}

impl AmbilightSampler {
    pub fn new() -> Self {
        Self {
            frame: AmbilightFrame::default(),
            last: None,
        }
    }

    pub fn sample(&mut self, min_interval: Duration) -> AmbilightFrame {
        let now = Instant::now();
        if let Some(last) = self.last {
            if now.duration_since(last) < min_interval {
                return self.frame;
            }
        }
        self.last = Some(now);
        if let Some(frame) = capture_ambilight() {
            self.frame = frame;
        }
        self.frame
    }
}

#[cfg(windows)]
fn create_meters(
) -> windows::core::Result<Vec<windows::Win32::Media::Audio::Endpoints::IAudioMeterInformation>> {
    use windows::Win32::Media::Audio::Endpoints::IAudioMeterInformation;
    use windows::Win32::Media::Audio::{
        eConsole, eRender, IMMDeviceEnumerator, MMDeviceEnumerator, DEVICE_STATE_ACTIVE,
    };
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CLSCTX_ALL, COINIT_MULTITHREADED,
    };

    unsafe {
        // S_FALSE (ya inicializado) también es correcto.
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let enumerator: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;

        let mut meters: Vec<IAudioMeterInformation> = Vec::new();
        if let Ok(collection) = enumerator.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE) {
            let count = collection.GetCount().unwrap_or(0);
            for index in 0..count {
                let Ok(device) = collection.Item(index) else {
                    continue;
                };
                if let Ok(meter) = device.Activate::<IAudioMeterInformation>(CLSCTX_ALL, None) {
                    meters.push(meter);
                }
            }
        }
        if meters.is_empty() {
            let device = enumerator.GetDefaultAudioEndpoint(eRender, eConsole)?;
            meters.push(device.Activate(CLSCTX_ALL, None)?);
        }
        Ok(meters)
    }
}

#[cfg(windows)]
fn capture_ambilight() -> Option<AmbilightFrame> {
    use std::mem::size_of;

    use windows::Win32::Graphics::Gdi::{
        CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, GetDC, GetDIBits,
        ReleaseDC, SelectObject, SetStretchBltMode, StretchBlt, BITMAPINFO, BITMAPINFOHEADER,
        BI_RGB, DIB_RGB_COLORS, HALFTONE, HGDIOBJ, SRCCOPY,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        GetSystemMetrics, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN,
        SM_YVIRTUALSCREEN,
    };

    const WIDTH: i32 = 32;
    const HEIGHT: i32 = 18;

    let (origin_x, origin_y, width, height) = unsafe {
        (
            GetSystemMetrics(SM_XVIRTUALSCREEN),
            GetSystemMetrics(SM_YVIRTUALSCREEN),
            GetSystemMetrics(SM_CXVIRTUALSCREEN),
            GetSystemMetrics(SM_CYVIRTUALSCREEN),
        )
    };
    if width <= 0 || height <= 0 {
        return None;
    }

    unsafe {
        let screen = GetDC(None);
        if screen.is_invalid() {
            return None;
        }
        let memory = CreateCompatibleDC(Some(screen));
        if memory.is_invalid() {
            let _ = ReleaseDC(None, screen);
            return None;
        }
        let bitmap = CreateCompatibleBitmap(screen, WIDTH, HEIGHT);
        if bitmap.is_invalid() {
            let _ = DeleteDC(memory);
            let _ = ReleaseDC(None, screen);
            return None;
        }
        let previous = SelectObject(memory, HGDIOBJ(bitmap.0));
        let _ = SetStretchBltMode(memory, HALFTONE);

        let copied = StretchBlt(
            memory,
            0,
            0,
            WIDTH,
            HEIGHT,
            Some(screen),
            origin_x,
            origin_y,
            width,
            height,
            SRCCOPY,
        );

        let mut info = BITMAPINFO::default();
        info.bmiHeader = BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: WIDTH,
            biHeight: -HEIGHT,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        };

        let mut pixels = vec![0u8; (WIDTH * HEIGHT * 4) as usize];
        let lines = if copied.as_bool() {
            GetDIBits(
                screen,
                bitmap,
                0,
                HEIGHT as u32,
                Some(pixels.as_mut_ptr().cast()),
                &mut info,
                DIB_RGB_COLORS,
            )
        } else {
            0
        };

        let _ = SelectObject(memory, previous);
        let _ = DeleteObject(HGDIOBJ(bitmap.0));
        let _ = DeleteDC(memory);
        let _ = ReleaseDC(None, screen);

        if lines <= 0 {
            return None;
        }
        Some(frame_from_bgra(&pixels, WIDTH as usize, HEIGHT as usize))
    }
}

#[cfg(not(windows))]
fn capture_ambilight() -> Option<AmbilightFrame> {
    None
}

#[cfg_attr(not(windows), allow(dead_code))]
fn frame_from_bgra(pixels: &[u8], width: usize, height: usize) -> AmbilightFrame {
    let mut all = Accumulator::default();
    let mut left = Accumulator::default();
    let mut right = Accumulator::default();
    let mut top = Accumulator::default();
    let mut bottom = Accumulator::default();

    for y in 0..height {
        for x in 0..width {
            let index = (y * width + x) * 4;
            let Some(pixel) = pixels.get(index..index + 3) else {
                continue;
            };
            let color = (pixel[2] as u64, pixel[1] as u64, pixel[0] as u64);
            all.add(color);
            if x < width / 3 {
                left.add(color);
            }
            if x >= width * 2 / 3 {
                right.add(color);
            }
            if y < height / 3 {
                top.add(color);
            }
            if y >= height * 2 / 3 {
                bottom.add(color);
            }
        }
    }

    AmbilightFrame {
        average: all.color(),
        left: left.color(),
        right: right.color(),
        top: top.color(),
        bottom: bottom.color(),
    }
}

#[cfg_attr(not(windows), allow(dead_code))]
#[derive(Default)]
struct Accumulator {
    r: u64,
    g: u64,
    b: u64,
    count: u64,
}

impl Accumulator {
    fn add(&mut self, (r, g, b): (u64, u64, u64)) {
        self.r += r;
        self.g += g;
        self.b += b;
        self.count += 1;
    }

    fn color(&self) -> ColorRgb {
        if self.count == 0 {
            return ColorRgb::BLACK;
        }
        ColorRgb::new(
            (self.r / self.count) as u8,
            (self.g / self.count) as u8,
            (self.b / self.count) as u8,
        )
    }
}

fn blend(a: ColorRgb, b: ColorRgb, t: f32) -> ColorRgb {
    let mix = |from: u8, to: u8| {
        (from as f32 + (to as f32 - from as f32) * t)
            .round()
            .clamp(0.0, 255.0) as u8
    };
    ColorRgb::new(mix(a.r, b.r), mix(a.g, b.g), mix(a.b, b.b))
}

fn saturate(color: ColorRgb, factor: f32) -> ColorRgb {
    let (hue, saturation, value) = rgb_to_hsv(color);
    hsv_to_rgb(hue, (saturation * factor).clamp(0.0, 1.0), value)
}

fn rgb_to_hsv(color: ColorRgb) -> (f32, f32, f32) {
    let r = color.r as f32 / 255.0;
    let g = color.g as f32 / 255.0;
    let b = color.b as f32 / 255.0;
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let delta = max - min;
    let hue = if delta == 0.0 {
        0.0
    } else if max == r {
        60.0 * (((g - b) / delta) % 6.0)
    } else if max == g {
        60.0 * (((b - r) / delta) + 2.0)
    } else {
        60.0 * (((r - g) / delta) + 4.0)
    };
    let saturation = if max == 0.0 { 0.0 } else { delta / max };
    (hue.rem_euclid(360.0), saturation, max)
}

fn hsv_to_rgb(hue: f32, saturation: f32, value: f32) -> ColorRgb {
    let hue = hue.rem_euclid(360.0);
    let saturation = saturation.clamp(0.0, 1.0);
    let value = value.clamp(0.0, 1.0);
    let chroma = value * saturation;
    let section = hue / 60.0;
    let x = chroma * (1.0 - (section.rem_euclid(2.0) - 1.0).abs());
    let (r, g, b) = match section as u32 {
        0 => (chroma, x, 0.0),
        1 => (x, chroma, 0.0),
        2 => (0.0, chroma, x),
        3 => (0.0, x, chroma),
        4 => (x, 0.0, chroma),
        _ => (chroma, 0.0, x),
    };
    let base = value - chroma;
    ColorRgb::new(
        ((r + base) * 255.0).round() as u8,
        ((g + base) * 255.0).round() as u8,
        ((b + base) * 255.0).round() as u8,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn el_ambilight_espacial_mezcla_izquierda_y_derecha() {
        let frame = AmbilightFrame {
            left: ColorRgb::new(255, 0, 0),
            right: ColorRgb::new(0, 0, 255),
            ..AmbilightFrame::default()
        };
        assert_eq!(frame.horizontal(0.0), ColorRgb::new(255, 0, 0));
        assert_eq!(frame.horizontal(1.0), ColorRgb::new(0, 0, 255));
        let middle = frame.horizontal(0.5);
        assert!(middle.r > 100 && middle.b > 100);
    }

    #[test]
    fn la_saturacion_realza_colores_apagados() {
        let frame = AmbilightFrame {
            average: ColorRgb::new(120, 110, 100),
            ..AmbilightFrame::default()
        };
        let boosted = frame.with_saturation(1.8).average;
        assert!(boosted.g < 110);
        assert_eq!(boosted.r, 120);
    }

    #[test]
    fn la_muestra_de_audio_se_escala_con_la_ganancia() {
        let snapshot = EffectSnapshot::new();
        snapshot.publish(0.4, AmbilightFrame::default());
        assert!((snapshot.context().audio - 0.4).abs() < 0.001);
        snapshot.set_gain(2.0);
        assert!((snapshot.context().audio - 0.8).abs() < 0.001);
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "requiere reproducir audio en el equipo"]
    fn diagnostico_de_audio() {
        let meters = create_meters().expect("medidores");
        println!("endpoints activos: {}", meters.len());
        let mut sampler = AudioSampler::new(false);
        for _ in 0..30 {
            println!("nivel={:.3}", sampler.sample());
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
    }
}
