//! The Florm logo: an F made of three lines of code, the middle one marked as waiting for a look.

use eframe::egui::{self, Color32, Painter, Pos2, Rect};

/// The mark: a highlighter's yellow.
const MARK: Color32 = Color32::from_rgb(0xff, 0xe1, 0x4d);
const INK: Color32 = Color32::from_rgb(0xe9, 0xe7, 0xe0);
const PAPER: Color32 = Color32::from_rgb(0x17, 0x17, 0x16);

/// The lines (left, top, right, bottom) on a grid of 18, whether each is the marked one.
const LINES: [([f32; 4], bool); 3] = [([2.0, 1.0, 16.0, 5.0], false), ([2.0, 7.0, 12.0, 11.0], true), ([2.0, 13.0, 6.0, 17.0], false)];

/// Paints the logo in `rect` (square) on whole pixels: the text in `ink`, the marked line in `mark`.
pub fn paint(painter: &Painter, rect: Rect, ink: Color32, mark: Color32) {
    let s = rect.width().min(rect.height());
    let o = rect.center() - egui::Vec2::splat(s / 2.0);
    let ppp = painter.ctx().pixels_per_point();
    let at = |x: f32, y: f32| Pos2::new(((o.x + x / 18.0 * s) * ppp).round() / ppp, ((o.y + y / 18.0 * s) * ppp).round() / ppp);
    for ([x0, y0, x1, y1], marked) in LINES {
        painter.rect_filled(Rect::from_min_max(at(x0, y0), at(x1, y1)), 0.0, if marked { mark } else { ink });
    }
}

/// Empty margin around the icon, as a fraction of its side: macOS draws icons as given (Apple's
/// grid: an 824 px square in a 1024 px canvas), the other systems expect a full-bleed image.
#[cfg_attr(not(any(test, target_os = "macos")), allow(dead_code))]
pub const MACOS_INSET: f32 = 100.0 / 1024.0;
#[cfg(target_os = "macos")]
pub const ICON_INSET: f32 = MACOS_INSET;
#[cfg(not(target_os = "macos"))]
pub const ICON_INSET: f32 = 0.0;
/// Radius of the corners of the icon, and margin of the F in it (fractions of its side).
const RADIUS: f32 = 0.22;
const PAD: f32 = 0.2;

/// Color of the icon at (`u`, `v`), None outside its rounded square.
fn shade(u: f32, v: f32) -> Option<Color32> {
    let (dx, dy) = (((u - 0.5).abs() - 0.5 + RADIUS).max(0.0), ((v - 0.5).abs() - 0.5 + RADIUS).max(0.0));
    if dx.hypot(dy) > RADIUS {
        return None;
    }
    let g = |t: f32| (t - PAD) / (1.0 - 2.0 * PAD) * 18.0;
    let (x, y) = (g(u), g(v));
    let line = LINES.iter().find(|([x0, y0, x1, y1], _)| x >= *x0 && x < *x1 && y >= *y0 && y < *y1);
    Some(line.map_or(PAPER, |(_, marked)| if *marked { MARK } else { INK }))
}

/// Window icon: the F on its dark rounded square (readable on any desktop), `inset` of empty margin around it.
pub fn icon(size: usize, inset: f32) -> egui::IconData {
    let side = 1.0 - 2.0 * inset;
    let ss = 4;
    let mut rgba = Vec::with_capacity(size * size * 4);
    for y in 0..size {
        for x in 0..size {
            let (mut sum, mut n) = ([0u32; 3], 0u32);
            for k in 0..ss * ss {
                let at = |p: usize, k: usize| ((p as f32 + (k as f32 + 0.5) / ss as f32) / size as f32 - inset) / side;
                if let Some(c) = shade(at(x, k % ss), at(y, k / ss)) {
                    for (s, v) in sum.iter_mut().zip([c.r(), c.g(), c.b()]) {
                        *s += v as u32;
                    }
                    n += 1;
                }
            }
            rgba.extend(sum.map(|s| s.checked_div(n).unwrap_or(0) as u8));
            rgba.push((n * 255 / (ss * ss) as u32) as u8);
        }
    }
    egui::IconData { rgba, width: size as u32, height: size as u32 }
}

/// Regenerates the packaging icons: `cargo test --release write_icons -- --ignored`.
#[cfg(test)]
mod tests {
    #[test]
    #[ignore]
    fn write_icons() {
        for (path, inset) in [("packaging/florm.png", 0.0), ("packaging/macos/florm.png", super::MACOS_INSET)] {
            let icon = super::icon(512, inset);
            image::RgbaImage::from_raw(icon.width, icon.height, icon.rgba).unwrap().save(path).unwrap();
        }
        // Windows: every size drawn on its own (sharper than a scaled 256 px one)
        let frames: Vec<_> = [256u32, 64, 48, 32, 24, 16]
            .iter()
            .map(|&n| {
                let icon = super::icon(n as usize, 0.0);
                image::codecs::ico::IcoFrame::as_png(&icon.rgba, n, n, image::ExtendedColorType::Rgba8).unwrap()
            })
            .collect();
        let file = std::fs::File::create("packaging/windows/florm.ico").unwrap();
        image::codecs::ico::IcoEncoder::new(file).encode_images(&frames).unwrap();
    }

    #[test]
    fn icon_is_a_rounded_square_with_a_marked_line() {
        let icon = super::icon(64, 0.0);
        let alpha = |x: usize, y: usize| icon.rgba[(y * 64 + x) * 4 + 3];
        assert_eq!((alpha(0, 0), alpha(63, 63), alpha(63, 0)), (0, 0, 0));
        assert_eq!(alpha(32, 32), 255);
        let i = (32 * 64 + 24) * 4;
        assert_eq!(icon.rgba[i..i + 3], [super::MARK.r(), super::MARK.g(), super::MARK.b()]);
    }
}
