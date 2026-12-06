//! Motor de efectos. Los drivers solo escriben colores; aquí se calcula el
//! color efectivo para estático, apagado, respiración y arcoíris. El resultado
//! se agrupa en un frame por dispositivo para escribir en lote.

pub mod animator;

use crate::drivers::DeviceManager;
use crate::effects::EffectContext;
use crate::hal::{ColorRgb, LedMode, ZoneState};

/// Un dispositivo activo: estados por zona y overrides por LED.
#[derive(Clone, Debug)]
pub struct Target {
    pub device_id: String,
    pub zones: Vec<ZoneState>,
    pub leds: Vec<Option<ColorRgb>>,
}

/// Calcula el color que debe mostrarse en el instante `t` (segundos) para una
/// zona completa. Se mantiene para compatibilidad y tests.
#[allow(dead_code)]
pub fn effective_color(state: &ZoneState, zone: usize, t: f32) -> ColorRgb {
    effective_color_for_led(state, zone, 0, 1, t)
}

/// Color de un LED concreto dentro de una zona. Los efectos espaciales usan
/// `led`/`count`; los que no, ignoran esos valores.
pub fn effective_color_for_led(
    state: &ZoneState,
    zone: usize,
    led: usize,
    count: usize,
    t: f32,
) -> ColorRgb {
    effective_color_for_led_ctx(state, zone, led, count, t, &EffectContext::default())
}

/// Igual que [`effective_color_for_led`] pero con audio y ambilight del frame.
pub fn effective_color_for_led_ctx(
    state: &ZoneState,
    zone: usize,
    led: usize,
    count: usize,
    t: f32,
    ctx: &EffectContext,
) -> ColorRgb {
    let base = base_color_for_led(state, zone, led, count, t, ctx);
    let Some(overlay) = state.overlay else {
        return base;
    };
    let layer_state = ZoneState {
        color: overlay.color,
        brightness: overlay.opacity.min(100),
        mode: overlay.mode,
        overlay: None,
    };
    let layer = base_color_for_led(&layer_state, zone, led, count, t, ctx);
    screen_blend(base, layer)
}

fn base_color_for_led(
    state: &ZoneState,
    zone: usize,
    led: usize,
    count: usize,
    t: f32,
    ctx: &EffectContext,
) -> ColorRgb {
    let count = count.max(1);
    let position = (led.min(count - 1) as f32) / (count as f32);
    let brightness = state.brightness.min(100) as f32 / 100.0;

    match state.mode {
        LedMode::Static => state.color.scaled(state.brightness),
        LedMode::Off => ColorRgb::BLACK,
        LedMode::Breathing => {
            // 3,2 s por ciclo, nunca baja del 15 % para que se siga viendo.
            let phase = (t * std::f32::consts::TAU / 3.2).sin();
            let wave = 0.5 + 0.5 * phase;
            let factor = (0.15 + 0.85 * wave) * brightness;
            scale_color(state.color, factor)
        }
        LedMode::Rainbow => {
            let hue = (t * 36.0 + position * 360.0 + zone as f32 * 24.0).rem_euclid(360.0);
            hsv_to_rgb(hue, 1.0, brightness)
        }
        LedMode::Wave => {
            let hue = (t * 55.0 + position * 360.0 + zone as f32 * 30.0).rem_euclid(360.0);
            hsv_to_rgb(hue, 1.0, brightness)
        }
        LedMode::Gradient => {
            let (hue, saturation, value) = rgb_to_hsv(state.color);
            let hue = (hue + position * 120.0).rem_euclid(360.0);
            hsv_to_rgb(hue, saturation, value * brightness)
        }
        LedMode::Comet => {
            // Cabeza que recorre la zona y cola que se apaga.
            let head = (t * 0.55).rem_euclid(1.0);
            let distance = circular_distance(position, head);
            let intensity = (1.0 - distance * 4.0).clamp(0.0, 1.0);
            scale_color(state.color, intensity * brightness)
        }
        LedMode::Chase => {
            // Un LED encendido y un eco tenue detrás.
            let steps = count.max(2) as f32;
            let head = ((t * 1.4).rem_euclid(1.0)) * steps;
            let distance = (led as f32 - head).rem_euclid(steps);
            let intensity = if distance < 1.0 {
                1.0
            } else if distance < 2.0 {
                0.25
            } else {
                0.02
            };
            scale_color(state.color, intensity * brightness)
        }
        LedMode::AudioPulse => {
            // Pulso del color base con la mezcla del sistema.
            let factor = 0.06 + 0.94 * ctx.audio.clamp(0.0, 1.0);
            scale_color(state.color, factor * brightness)
        }
        LedMode::AudioBars => {
            // Ecualizador espacial: las barras graves (izquierda) se mueven más.
            let band = (position * 14.0).floor() / 14.0;
            let envelope = 1.0 - band * 0.45;
            let flicker = 0.55 + 0.45 * (t * 6.0 + band * 9.0).sin().abs();
            let intensity = (ctx.audio * envelope * flicker * 1.8).clamp(0.02, 1.0);
            let hue = (position * 300.0 + t * 35.0).rem_euclid(360.0);
            hsv_to_rgb(hue, 1.0, intensity * brightness)
        }
        LedMode::Ambilight => scale_color(ctx.ambilight.average, brightness),
        LedMode::AmbilightEdge => scale_color(ctx.ambilight.horizontal(position), brightness),
    }
}

fn circular_distance(a: f32, b: f32) -> f32 {
    let distance = (a - b).abs();
    distance.min(1.0 - distance)
}

/// Mezcla aditiva tipo «screen»: la capa aclara la base sin lavarla.
fn screen_blend(base: ColorRgb, layer: ColorRgb) -> ColorRgb {
    let mix = |a: u8, b: u8| {
        let a = a as u16;
        let b = b as u16;
        (a + b - (a * b) / 255).min(255) as u8
    };
    ColorRgb::new(
        mix(base.r, layer.r),
        mix(base.g, layer.g),
        mix(base.b, layer.b),
    )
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

/// Construye un frame de colores por dispositivo: primero expande los estados
/// de zona y después aplica los overrides por LED.
pub fn build_frames(
    devices: &DeviceManager,
    targets: &[Target],
    t: f32,
) -> Vec<(String, Vec<ColorRgb>)> {
    build_frames_with_context(devices, targets, t, &EffectContext::default())
}

/// Igual que [`build_frames`] pero con audio y ambilight del frame actual.
pub fn build_frames_with_context(
    devices: &DeviceManager,
    targets: &[Target],
    t: f32,
    ctx: &EffectContext,
) -> Vec<(String, Vec<ColorRgb>)> {
    let mut frames = Vec::new();

    for target in targets {
        let Some(entry) = devices
            .entries()
            .iter()
            .find(|entry| entry.meta.id == target.device_id)
        else {
            continue;
        };

        let mut frame = entry.meta.frame_from_zones(&[]);

        for (zone_index, state) in target.zones.iter().enumerate() {
            let Some(zone) = entry.meta.zones.get(zone_index) else {
                continue;
            };
            let end = (zone.start + zone.count).min(frame.len());
            for led in zone.start..end {
                frame[led] = effective_color_for_led_ctx(
                    state,
                    zone_index,
                    led - zone.start,
                    zone.count,
                    t,
                    ctx,
                );
            }
        }

        for (led, color) in target.leds.iter().enumerate().take(frame.len()) {
            if let Some(color) = color {
                let brightness = entry
                    .meta
                    .zone_for_led(led)
                    .and_then(|zone| target.zones.get(zone))
                    .map(|state| state.brightness.min(100))
                    .unwrap_or(100);
                frame[led] = color.scaled(brightness);
            }
        }

        frames.push((target.device_id.clone(), frame));
    }

    frames
}

fn scale_color(color: ColorRgb, factor: f32) -> ColorRgb {
    let factor = factor.clamp(0.0, 1.0);
    let scale = |channel: u8| (channel as f32 * factor).round().clamp(0.0, 255.0) as u8;
    ColorRgb {
        r: scale(color.r),
        g: scale(color.g),
        b: scale(color.b),
    }
}

fn hsv_to_rgb(hue: f32, saturation: f32, value: f32) -> ColorRgb {
    let hue = hue.rem_euclid(360.0);
    let saturation = saturation.clamp(0.0, 1.0);
    let value = value.clamp(0.0, 1.0);

    let chroma = value * saturation;
    let section = hue / 60.0;
    let x = chroma * (1.0 - (section.rem_euclid(2.0) - 1.0).abs());
    let (r1, g1, b1) = match section as u32 {
        0 => (chroma, x, 0.0),
        1 => (x, chroma, 0.0),
        2 => (0.0, chroma, x),
        3 => (0.0, x, chroma),
        4 => (x, 0.0, chroma),
        _ => (chroma, 0.0, x),
    };
    let match_value = value - chroma;
    ColorRgb {
        r: ((r1 + match_value) * 255.0).round() as u8,
        g: ((g1 + match_value) * 255.0).round() as u8,
        b: ((b1 + match_value) * 255.0).round() as u8,
    }
}

/// Aplica una sola vez, sin hilo. Se usa en `--apply --apply-exit`, al
/// arrancar en modo bandeja y en la CLI.
pub fn apply_once(devices: &DeviceManager, targets: &[Target], t: f32) -> Vec<String> {
    let mut errors = Vec::new();
    for (device_id, frame) in build_frames(devices, targets, t) {
        if let Err(error) = devices.set_frame(&device_id, &frame) {
            errors.push(format!("{device_id}: {error}"));
        }
    }
    errors
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn estatico_escala_brillo() {
        let state = ZoneState::new(ColorRgb::new(200, 100, 50), 50, LedMode::Static);
        assert_eq!(effective_color(&state, 0, 0.0), ColorRgb::new(100, 50, 25));
    }

    #[test]
    fn apagado_ignora_el_color() {
        let state = ZoneState::new(ColorRgb::WHITE, 100, LedMode::Off);
        assert_eq!(effective_color(&state, 0, 1.7), ColorRgb::BLACK);
    }

    #[test]
    fn arcoiris_recorre_colores() {
        let state = ZoneState::new(ColorRgb::WHITE, 100, LedMode::Rainbow);
        let red = effective_color(&state, 0, 0.0);
        let later = effective_color(&state, 0, 3.0);
        assert_ne!(red, later);
        assert_eq!(red, ColorRgb::new(255, 0, 0));
    }

    #[test]
    fn respiracion_no_sale_del_rango() {
        let state = ZoneState::new(ColorRgb::WHITE, 100, LedMode::Breathing);
        let bright = effective_color(&state, 0, 0.8);
        let dim = effective_color(&state, 0, 2.4);
        assert!(bright.r > dim.r);
        assert_eq!(dim.r, 38);
    }

    #[test]
    fn agrupa_targets_en_un_frame_por_dispositivo() {
        use crate::config::schema::AppConfig;

        let (devices, _) = DeviceManager::discover(&AppConfig::default(), true, false);
        let targets = vec![Target {
            device_id: "mock-gpu".to_owned(),
            zones: vec![ZoneState::new(ColorRgb::new(1, 2, 3), 100, LedMode::Static)],
            leds: Vec::new(),
        }];

        let frames = build_frames(&devices, &targets, 0.0);
        assert_eq!(frames.len(), 1);
        let (device, frame) = &frames[0];
        assert_eq!(device, "mock-gpu");
        assert_eq!(frame.len(), 16);
        assert_eq!(frame[0], ColorRgb::new(1, 2, 3));
        assert_eq!(frame[15], ColorRgb::new(1, 2, 3));
    }

    #[test]
    fn los_overrides_por_led_ganan_al_color_de_zona() {
        use crate::config::schema::AppConfig;

        let (devices, _) = DeviceManager::discover(&AppConfig::default(), true, false);
        let targets = vec![Target {
            device_id: "mock-gpu".to_owned(),
            zones: vec![ZoneState::new(ColorRgb::new(1, 2, 3), 100, LedMode::Static)],
            leds: vec![None, Some(ColorRgb::new(9, 9, 9))],
        }];

        let frames = build_frames(&devices, &targets, 0.0);
        let (_, frame) = &frames[0];
        assert_eq!(frame[0], ColorRgb::new(1, 2, 3));
        assert_eq!(frame[1], ColorRgb::new(9, 9, 9));
    }

    #[test]
    fn onda_y_arcoiris_varian_por_led() {
        for mode in [LedMode::Wave, LedMode::Rainbow] {
            let state = ZoneState::new(ColorRgb::WHITE, 100, mode);
            let first = effective_color_for_led(&state, 0, 0, 8, 0.0);
            let last = effective_color_for_led(&state, 0, 7, 8, 0.0);
            assert_ne!(first, last, "{mode:?} debería variar por LED");
        }
    }

    #[test]
    fn gradiente_varia_y_respeta_el_brillo() {
        let state = ZoneState::new(ColorRgb::new(255, 0, 0), 50, LedMode::Gradient);
        let first = effective_color_for_led(&state, 0, 0, 8, 0.0);
        let last = effective_color_for_led(&state, 0, 7, 8, 0.0);
        assert_ne!(first, last);
        assert!(last.g > first.g);
    }

    #[test]
    fn cometa_tiene_cabeza_mas_brillante_que_la_cola() {
        let state = ZoneState::new(ColorRgb::WHITE, 100, LedMode::Comet);
        let head = effective_color_for_led(&state, 0, 0, 16, 0.0);
        let tail = effective_color_for_led(&state, 0, 8, 16, 0.0);
        assert!(head.r > tail.r);
    }

    #[test]
    fn persecucion_enciende_pocos_leds() {
        let state = ZoneState::new(ColorRgb::WHITE, 100, LedMode::Chase);
        let bright = (0..16)
            .filter(|led| effective_color_for_led(&state, 0, *led, 16, 0.0).r > 200)
            .count();
        assert_eq!(bright, 1);
    }

    #[test]
    fn audio_reactivo_responde_al_nivel() {
        use crate::effects::EffectContext;

        let state = ZoneState::new(ColorRgb::WHITE, 100, LedMode::AudioPulse);
        let silent = effective_color_for_led_ctx(&state, 0, 0, 1, 0.0, &EffectContext::default());
        let loud = effective_color_for_led_ctx(
            &state,
            0,
            0,
            1,
            0.0,
            &EffectContext {
                audio: 1.0,
                ..EffectContext::default()
            },
        );
        assert!(loud.r > silent.r + 200);
    }

    #[test]
    fn ambilight_usa_el_color_medio() {
        use crate::effects::{AmbilightFrame, EffectContext};

        let state = ZoneState::new(ColorRgb::WHITE, 100, LedMode::Ambilight);
        let context = EffectContext {
            ambilight: AmbilightFrame {
                average: ColorRgb::new(0, 40, 80),
                ..AmbilightFrame::default()
            },
            ..EffectContext::default()
        };
        let color = effective_color_for_led_ctx(&state, 0, 0, 1, 0.0, &context);
        assert_eq!(color, ColorRgb::new(0, 40, 80));
    }

    #[test]
    fn ambilight_bordes_cambia_segun_la_posicion() {
        use crate::effects::{AmbilightFrame, EffectContext};

        let state = ZoneState::new(ColorRgb::WHITE, 100, LedMode::AmbilightEdge);
        let context = EffectContext {
            ambilight: AmbilightFrame {
                left: ColorRgb::new(255, 0, 0),
                right: ColorRgb::new(0, 0, 255),
                ..AmbilightFrame::default()
            },
            ..EffectContext::default()
        };
        let first = effective_color_for_led_ctx(&state, 0, 0, 8, 0.0, &context);
        let last = effective_color_for_led_ctx(&state, 0, 7, 8, 0.0, &context);
        assert!(first.r > first.b);
        assert!(last.b > last.r);
    }

    #[test]
    fn la_capa_extra_se_suma_al_efecto_base() {
        use crate::hal::OverlayState;

        let mut state = ZoneState::new(ColorRgb::new(255, 0, 0), 100, LedMode::Static);
        state.overlay = Some(OverlayState::new(
            ColorRgb::new(0, 0, 255),
            60,
            LedMode::Static,
        ));
        let color = effective_color_for_led(&state, 0, 0, 1, 0.0);
        assert!(color.r > 100);
        assert!(color.b > 100);
    }
}
