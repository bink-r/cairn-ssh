//! The color token type.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Deserializer, Serialize, Serializer, de};

use super::error::ColorParseError;

/// An sRGB color with straight (not premultiplied) alpha.
///
/// The text form is `#RRGGBB` or `#RRGGBBAA`. Input is case-insensitive; output
/// is uppercase and omits the alpha channel when the color is opaque.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Color {
    /// Red channel.
    pub r: u8,
    /// Green channel.
    pub g: u8,
    /// Blue channel.
    pub b: u8,
    /// Alpha channel: 0 is transparent, 255 is opaque.
    pub a: u8,
}

impl Color {
    /// Relative luminance as defined by WCAG 2.1, from 0.0 (black) to 1.0
    /// (white).
    ///
    /// Alpha is ignored. Composite a translucent color with [`Color::over`]
    /// first.
    pub fn relative_luminance(self) -> f32 {
        fn linear(channel: u8) -> f32 {
            let value = f32::from(channel) / 255.0;
            if value <= 0.039_28 {
                value / 12.92
            } else {
                ((value + 0.055) / 1.055).powf(2.4)
            }
        }

        0.2126 * linear(self.r) + 0.7152 * linear(self.g) + 0.0722 * linear(self.b)
    }

    /// WCAG 2.1 contrast ratio between two colors, from 1.0 to 21.0. The order
    /// of the colors does not matter.
    ///
    /// Alpha is ignored for both colors. Composite translucent colors with
    /// [`Color::over`] first.
    pub fn contrast_ratio(self, other: Color) -> f32 {
        let a = self.relative_luminance();
        let b = other.relative_luminance();
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    /// Composites this color over `background` (source-over), returning a
    /// straight-alpha color.
    pub fn over(self, background: Color) -> Color {
        let source_alpha = f32::from(self.a) / 255.0;
        let background_alpha = f32::from(background.a) / 255.0 * (1.0 - source_alpha);
        let alpha = source_alpha + background_alpha;
        if alpha <= 0.0 {
            return Color {
                r: 0,
                g: 0,
                b: 0,
                a: 0,
            };
        }

        // Float-to-integer `as` saturates, so the result stays within 0..=255.
        let blend = |source: u8, below: u8| {
            ((f32::from(source) * source_alpha + f32::from(below) * background_alpha) / alpha)
                .round() as u8
        };
        Color {
            r: blend(self.r, background.r),
            g: blend(self.g, background.g),
            b: blend(self.b, background.b),
            a: (alpha * 255.0).round() as u8,
        }
    }
}

impl FromStr for Color {
    type Err = ColorParseError;

    fn from_str(input: &str) -> Result<Self, Self::Err> {
        let error = || ColorParseError {
            input: input.to_owned(),
        };

        let digits = input.strip_prefix('#').ok_or_else(error)?;
        // Checked before slicing: ASCII guarantees every byte offset is a
        // character boundary, and `from_str_radix` alone would accept a sign.
        if !matches!(digits.len(), 6 | 8) || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(error());
        }
        let channel = |start: usize| {
            digits
                .get(start..start + 2)
                .and_then(|pair| u8::from_str_radix(pair, 16).ok())
                .ok_or_else(error)
        };

        Ok(Color {
            r: channel(0)?,
            g: channel(2)?,
            b: channel(4)?,
            a: if digits.len() == 8 { channel(6)? } else { 255 },
        })
    }
}

impl fmt::Display for Color {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Color { r, g, b, a } = *self;
        write!(f, "#{r:02X}{g:02X}{b:02X}")?;
        if a != 255 {
            write!(f, "{a:02X}")?;
        }
        Ok(())
    }
}

impl Serialize for Color {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for Color {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        String::deserialize(deserializer)?
            .parse()
            .map_err(de::Error::custom)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BLACK: Color = Color {
        r: 0,
        g: 0,
        b: 0,
        a: 255,
    };
    const WHITE: Color = Color {
        r: 255,
        g: 255,
        b: 255,
        a: 255,
    };

    #[test]
    fn parses_both_forms_case_insensitively() {
        let opaque: Color = "#c3d35a".parse().unwrap();
        assert_eq!(
            opaque,
            Color {
                r: 0xC3,
                g: 0xD3,
                b: 0x5A,
                a: 255
            }
        );
        let translucent: Color = "#C3d35A24".parse().unwrap();
        assert_eq!(translucent.a, 0x24);
    }

    #[test]
    fn displays_uppercase_and_omits_opaque_alpha() {
        for (input, output) in [
            ("#c3d35a", "#C3D35A"),
            ("#c3d35aff", "#C3D35A"),
            ("#c3d35a00", "#C3D35A00"),
        ] {
            assert_eq!(input.parse::<Color>().unwrap().to_string(), output);
        }
    }

    #[test]
    fn rejects_malformed_and_non_ascii_input() {
        for input in [
            "",
            "#",
            "C3D35A",
            "#C3D35",
            "#C3D35A2",
            "#C3D35A244",
            "#GGGGGG",
            "#+1+1+1",
            " #C3D35A",
            "#C3D35é",
            "#ééé",
            "#€€",
            "é123456",
        ] {
            assert_eq!(
                input.parse::<Color>(),
                Err(ColorParseError {
                    input: input.to_owned()
                }),
                "{input:?} was accepted"
            );
        }
    }

    #[test]
    fn serde_uses_the_text_form() {
        #[derive(Serialize, Deserialize)]
        struct Wrapper {
            color: Color,
        }

        let wrapper: Wrapper = toml::from_str("color = \"#abcdef80\"").unwrap();
        assert_eq!(
            toml::to_string(&wrapper).unwrap(),
            "color = \"#ABCDEF80\"\n"
        );
    }

    #[test]
    fn contrast_follows_wcag() {
        assert!((WHITE.relative_luminance() - 1.0).abs() < 1e-5);
        assert!(BLACK.relative_luminance().abs() < 1e-5);
        assert!((BLACK.contrast_ratio(WHITE) - 21.0).abs() < 1e-3);
        assert!((WHITE.contrast_ratio(BLACK) - 21.0).abs() < 1e-3);
        assert!((WHITE.contrast_ratio(WHITE) - 1.0).abs() < 1e-5);
    }

    #[test]
    fn composites_over_a_background() {
        let half_white = Color { a: 128, ..WHITE };
        assert_eq!(
            half_white.over(BLACK),
            Color {
                r: 128,
                g: 128,
                b: 128,
                a: 255
            }
        );
        assert_eq!(WHITE.over(BLACK), WHITE);
        assert_eq!(Color { a: 0, ..WHITE }.over(BLACK), BLACK);
        let clear = Color { a: 0, ..BLACK };
        assert_eq!(half_white.over(clear), half_white);
        assert_eq!(clear.over(clear), clear);
    }
}
