//! Motor de efectos. Los drivers solo escriben colores; aquí se calcula el
//! color efectivo para estático, apagado, respiración y arcoíris.

pub mod animator;

use crate::drivers::DeviceManager;
use crate::hal::{ColorRgb, LedMode, ZoneState};

/// Una zona activa: dispositivo + índice + estado guardado.
#[derive(Clone, Debug)]
pub struct Target {
    pub device_id: String,
    pub zone: usize,
    pub state: ZoneState,
}

/// Calcula el color que debe mostrarse en el instante `t` (segundos).
pub fn effective_color(state: &ZoneState, zone: usize, t: f32) -> ColorRgb {
    match state.mode {
        LedMode::Static => state.color.scaled(state.brightness),
        LedMode::Off => ColorRgb::BLACK,
        LedMode::Breathing => {
            // 3,2 s por ciclo, nunca baja del 15 % para que se siga viendo.
            let phase = (t * std::f32::consts::TAU / 3.2).sin();
            let wave = 0.5 + 0.5 * phase;
            let factor = (0.15 + 0.85 * wave) * (state.brightness.min(100) as f32 / 100.0);
            scale_color(state.color, factor)
        }
        LedMode::Rainbow => {
            // Ciclo completo en 10 s, con desfase por zona.
            let hue = (t * 36.0 + zone as f32 * 24.0).rem_euclid(360.0);
            hsv_to_rgb(hue, 1.0, state.brightness.min(100) as f32 / 100.0)
        }
    }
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

/// Aplica una sola vez, sin hilo. Se usa en `--apply --apply-exit` y al
/// arrancar en modo bandeja antes de que el animador tome el relevo.
pub fn apply_once(devices: &DeviceManager, targets: &[Target], t: f32) -> Vec<String> {
    let mut errors = Vec::new();
    for target in targets {
        let color = effective_color(&target.state, target.zone, t);
        if let Err(error) = devices.set_zone(&target.device_id, target.zone, color) {
            errors.push(format!(
                "{} zona {}: {error}",
                target.device_id, target.zone
            ));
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
}
