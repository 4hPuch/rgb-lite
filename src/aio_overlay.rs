use std::path::PathBuf;
use std::sync::OnceLock;

use fontdue::Font;
use image::{imageops, Rgba, RgbaImage};

use crate::config::schema::{TemperatureLayout, TemperatureOverlayConfig};
use crate::sensors::TemperatureSnapshot;

pub fn temperature_text(snapshot: &TemperatureSnapshot, layout: TemperatureLayout) -> String {
    match layout {
        TemperatureLayout::Stacked => {
            format!("{}\n{}", snapshot.label_cpu(), snapshot.label_gpu())
        }
        TemperatureLayout::SideBySide => {
            format!("{}   {}", snapshot.label_cpu(), snapshot.label_gpu())
        }
    }
}

/// Tamaño efectivo en píxeles del LCD. Si el texto no cabe a lo ancho, se
/// reduce lo justo para que no se corte.
pub fn temperature_font_size(
    snapshot: &TemperatureSnapshot,
    config: &TemperatureOverlayConfig,
) -> f32 {
    let mut size = f32::from(config.size.clamp(8, 48));
    let Some(font) = font() else {
        return size;
    };
    let text = temperature_text(snapshot, config.layout);
    for _ in 0..2 {
        let padding = (size * 0.35).round().max(3.0) * 2.0;
        let widest = text
            .lines()
            .map(|line| {
                line.chars()
                    .map(|character| font.metrics(character, size).advance_width)
                    .sum::<f32>()
            })
            .fold(0.0f32, f32::max);
        if widest + padding <= 240.0 || widest <= 0.0 {
            break;
        }
        size = (size * ((240.0 - padding) / widest)).max(8.0);
    }
    size
}

fn font() -> Option<&'static Font> {
    static FONT: OnceLock<Option<Font>> = OnceLock::new();
    FONT.get_or_init(|| {
        let windows = std::env::var_os("WINDIR").map(PathBuf::from)?;
        for name in ["segoeuib.ttf", "segoeui.ttf", "arialbd.ttf"] {
            let path = windows.join("Fonts").join(name);
            let Ok(bytes) = std::fs::read(path) else {
                continue;
            };
            if let Ok(font) = Font::from_bytes(bytes, fontdue::FontSettings::default()) {
                return Some(font);
            }
        }
        None
    })
    .as_ref()
}

fn blend(dst: &mut Rgba<u8>, src: [u8; 3], alpha: u8) {
    let alpha = u16::from(alpha);
    let inverse = 255 - alpha;
    for channel in 0..3 {
        dst.0[channel] =
            ((u16::from(src[channel]) * alpha + u16::from(dst.0[channel]) * inverse) / 255) as u8;
    }
}

fn draw_text_block(
    canvas: &mut RgbaImage,
    font: &Font,
    text: &str,
    px: f32,
    left: i32,
    baseline: i32,
    color: [u8; 3],
) {
    let mut x = left as f32;
    for character in text.chars() {
        let (metrics, bitmap) = font.rasterize(character, px);
        let gx = x.round() as i32 + metrics.xmin;
        let gy = baseline - metrics.ymin - metrics.height as i32;
        for row in 0..metrics.height {
            for column in 0..metrics.width {
                let coverage = bitmap[row * metrics.width + column];
                if coverage == 0 {
                    continue;
                }
                let px_x = gx + column as i32;
                let px_y = gy + row as i32;
                if px_x < 0
                    || px_y < 0
                    || px_x >= canvas.width() as i32
                    || px_y >= canvas.height() as i32
                {
                    continue;
                }
                let destination = canvas.get_pixel_mut(px_x as u32, px_y as u32);
                blend(destination, color, coverage);
                destination.0[3] = 255;
            }
        }
        x += metrics.advance_width;
    }
}

/// Dibuja la superposición de temperaturas sobre una imagen de 240×320.
pub fn draw_temperature_overlay(
    canvas: &mut RgbaImage,
    snapshot: &TemperatureSnapshot,
    config: &TemperatureOverlayConfig,
) {
    if !config.enabled {
        return;
    }
    let Some(font) = font() else {
        return;
    };
    let lines: Vec<String> = match config.layout {
        TemperatureLayout::Stacked => vec![snapshot.label_cpu(), snapshot.label_gpu()],
        TemperatureLayout::SideBySide => {
            vec![format!(
                "{}   {}",
                snapshot.label_cpu(),
                snapshot.label_gpu()
            )]
        }
    };
    let size = temperature_font_size(snapshot, config);
    let padding = (size * 0.35).round().max(3.0) as u32;
    let line_height = (size * 1.2).ceil() as u32;
    let mut text_width = 0.0f32;
    for line in &lines {
        let width: f32 = line
            .chars()
            .map(|character| font.metrics(character, size).advance_width)
            .sum();
        text_width = text_width.max(width);
    }
    let block_width = (text_width.ceil() as u32 + padding * 2)
        .min(canvas.width())
        .max(1);
    let block_height = (line_height * lines.len() as u32 + padding * 2)
        .min(canvas.height())
        .max(1);
    let mut block = RgbaImage::from_pixel(block_width, block_height, Rgba([0, 0, 0, 150]));
    for (index, line) in lines.iter().enumerate() {
        let baseline =
            padding as i32 + (size * 0.95).round() as i32 + index as i32 * line_height as i32;
        draw_text_block(
            &mut block,
            font,
            line,
            size,
            padding as i32,
            baseline,
            [255, 255, 255],
        );
    }
    let rotated = match config.rotation {
        90 => imageops::rotate90(&block),
        180 => imageops::rotate180(&block),
        270 => imageops::rotate270(&block),
        _ => block,
    };
    let x = i32::from(config.x)
        .min((canvas.width().saturating_sub(rotated.width())) as i32)
        .max(0);
    let y = i32::from(config.y)
        .min((canvas.height().saturating_sub(rotated.height())) as i32)
        .max(0);
    imageops::overlay(canvas, &rotated, i64::from(x), i64::from(y));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn la_superposicion_dibuja_texto_blanco() {
        let mut canvas = RgbaImage::from_pixel(240, 320, Rgba([0, 0, 0, 255]));
        let snapshot = TemperatureSnapshot {
            cpu: Some(55.0),
            gpu: Some(38.0),
        };
        let config = TemperatureOverlayConfig {
            enabled: true,
            x: 10,
            y: 10,
            size: 16,
            rotation: 0,
            layout: TemperatureLayout::Stacked,
            auto_refresh_secs: 0,
        };
        draw_temperature_overlay(&mut canvas, &snapshot, &config);
        let bright = canvas
            .pixels()
            .filter(|pixel| pixel[0] > 200 && pixel[1] > 200 && pixel[2] > 200)
            .count();
        assert!(bright > 0, "píxeles blancos={bright}");
    }
}
