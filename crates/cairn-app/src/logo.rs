//! The Cairn mark: four stones with a prompt. It is drawn from the shapes of
//! `assets/logo/original.png`, so that it is sharp at every size.

use cairn_core::theme::{Color, Theme};
use eframe::egui::{IconData, Painter, Pos2, Rect, Shape, Stroke, vec2};
use eframe::icon_data::from_png_bytes;

use crate::style;

/// The top left corner and the side of the square around it in the original.
const ORIGIN: (f32, f32) = (43.0, 35.0);
const SIDE: f32 = 412.0;

const STONES: [[(f32, f32); 6]; 4] = [
    [
        (156.0, 98.0),
        (246.0, 47.0),
        (335.0, 98.0),
        (331.0, 151.0),
        (245.0, 203.0),
        (160.0, 151.0),
    ],
    [
        (252.0, 213.0),
        (340.0, 161.0),
        (433.0, 210.0),
        (427.0, 264.0),
        (344.0, 317.0),
        (258.0, 267.0),
    ],
    [
        (68.0, 213.0),
        (154.0, 162.0),
        (240.0, 213.0),
        (245.0, 267.0),
        (155.0, 318.0),
        (64.0, 267.0),
    ],
    [
        (160.0, 328.0),
        (250.0, 278.0),
        (341.0, 328.0),
        (336.0, 382.0),
        (250.0, 433.0),
        (165.0, 382.0),
    ],
];
/// The prompt is cut out of the lowest stone.
const PROMPT: [&[(f32, f32)]; 2] = [
    &[(207.0, 319.0), (246.0, 352.0), (207.0, 385.0)],
    &[(261.0, 386.0), (296.0, 386.0)],
];
const PROMPT_WIDTH: f32 = 11.0;
/// The least width of the prompt in pixels. Below it, it cannot be read.
const LEAST_WIDTH: f32 = 1.6;

/// Draws the mark in `rect`, which should be square. `behind` is the color of
/// what lies below it.
pub fn paint(painter: &Painter, theme: &Theme, rect: Rect, behind: Color) {
    let scale = rect.width() / SIDE;
    let at = |&(x, y): &(f32, f32)| -> Pos2 { rect.min + vec2(x - ORIGIN.0, y - ORIGIN.1) * scale };
    let fill = style::color(theme.color.accent.base);
    for stone in &STONES {
        let points = stone.iter().map(at).collect();
        painter.add(Shape::convex_polygon(points, fill, Stroke::NONE));
    }
    let width = (PROMPT_WIDTH * scale).max(LEAST_WIDTH);
    let stroke = Stroke::new(width, style::color(behind));
    for line in PROMPT {
        painter.line(line.iter().map(at).collect(), stroke);
    }
}

/// The picture for the window and the taskbar.
pub fn icon() -> Result<IconData, String> {
    const PICTURE: &[u8] = include_bytes!("../../../assets/logo/icon.png");
    from_png_bytes(PICTURE).map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_icon_can_be_read() {
        let icon = icon().unwrap();
        assert_eq!((icon.width, icon.height), (500, 500));
        // The corners are round, and the middle of a stone is blue.
        let pixel = |x: usize, y: usize| &icon.rgba[(y * 500 + x) * 4..][..4];
        assert_eq!(pixel(0, 0)[3], 0);
        assert_eq!(pixel(246, 120), [144, 180, 212, 255]);
    }
}
