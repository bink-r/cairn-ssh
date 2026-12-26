//! The icons: thin lines in the color of the text next to them. They are drawn,
//! because a font may lack such characters or show them in color.

use eframe::egui::{Atom, Color32, Painter, Pos2, Rect, Stroke, Ui, epaint::PathShape, vec2};

/// The side of the square that the coordinates below are in.
const GRID: f32 = 24.0;

/// What an icon stands for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    Back,
    Close,
    Connect,
    Copy,
    Delete,
    Disconnect,
    Download,
    Folder,
    Maximize,
    Minimize,
    NewFolder,
    Plus,
    Reload,
    Rename,
    Restore,
    Server,
    Settings,
    Stop,
    Terminal,
    Up,
    Upload,
}

type Line = &'static [(f32, f32)];

/// The lines and the circles (center and radius) of an icon.
struct Shapes {
    lines: &'static [Line],
    circles: &'static [(f32, f32, f32)],
}

const FOLDER: Line = &[
    (3.0, 19.0),
    (3.0, 5.0),
    (9.0, 5.0),
    (11.5, 8.0),
    (21.0, 8.0),
    (21.0, 19.0),
    (3.0, 19.0),
];
const TRAY: Line = &[(4.0, 15.0), (4.0, 20.0), (20.0, 20.0), (20.0, 15.0)];

impl Icon {
    #[cfg(test)]
    pub const ALL: [Self; 21] = [
        Self::Back,
        Self::Close,
        Self::Connect,
        Self::Copy,
        Self::Delete,
        Self::Disconnect,
        Self::Download,
        Self::Folder,
        Self::Maximize,
        Self::Minimize,
        Self::NewFolder,
        Self::Plus,
        Self::Reload,
        Self::Rename,
        Self::Restore,
        Self::Server,
        Self::Settings,
        Self::Stop,
        Self::Terminal,
        Self::Up,
        Self::Upload,
    ];

    fn shapes(self) -> Shapes {
        let (lines, circles): (&[Line], &[_]) = match self {
            Self::Back => (
                &[
                    &[(20.0, 12.0), (4.0, 12.0)],
                    &[(10.0, 6.0), (4.0, 12.0), (10.0, 18.0)],
                ],
                &[],
            ),
            Self::Close => (
                &[&[(6.0, 6.0), (18.0, 18.0)], &[(18.0, 6.0), (6.0, 18.0)]],
                &[],
            ),
            Self::Connect => (
                &[
                    &[(3.0, 12.0), (15.0, 12.0)],
                    &[(10.5, 7.5), (15.0, 12.0), (10.5, 16.5)],
                    &[(14.0, 4.0), (20.0, 4.0), (20.0, 20.0), (14.0, 20.0)],
                ],
                &[],
            ),
            Self::Copy => (
                &[
                    &[
                        (9.0, 9.0),
                        (20.0, 9.0),
                        (20.0, 20.0),
                        (9.0, 20.0),
                        (9.0, 9.0),
                    ],
                    &[
                        (6.0, 15.0),
                        (4.0, 15.0),
                        (4.0, 4.0),
                        (15.0, 4.0),
                        (15.0, 6.0),
                    ],
                ],
                &[],
            ),
            Self::Delete => (
                &[
                    &[(4.0, 7.0), (20.0, 7.0)],
                    &[(9.0, 7.0), (9.0, 4.0), (15.0, 4.0), (15.0, 7.0)],
                    &[(6.0, 7.0), (7.0, 20.0), (17.0, 20.0), (18.0, 7.0)],
                    &[(10.0, 11.0), (10.0, 16.0)],
                    &[(14.0, 11.0), (14.0, 16.0)],
                ],
                &[],
            ),
            Self::Disconnect => (
                &[
                    &[(10.0, 4.0), (4.0, 4.0), (4.0, 20.0), (10.0, 20.0)],
                    &[(9.0, 12.0), (21.0, 12.0)],
                    &[(16.5, 7.5), (21.0, 12.0), (16.5, 16.5)],
                ],
                &[],
            ),
            Self::Download => (
                &[
                    &[(12.0, 3.0), (12.0, 15.0)],
                    &[(7.0, 10.0), (12.0, 15.0), (17.0, 10.0)],
                    TRAY,
                ],
                &[],
            ),
            Self::Folder => (&[FOLDER], &[]),
            Self::Maximize => (
                &[&[
                    (5.0, 5.0),
                    (19.0, 5.0),
                    (19.0, 19.0),
                    (5.0, 19.0),
                    (5.0, 5.0),
                ]],
                &[],
            ),
            Self::Minimize => (&[&[(5.0, 12.0), (19.0, 12.0)]], &[]),
            Self::Restore => (
                &[
                    &[
                        (4.0, 8.0),
                        (16.0, 8.0),
                        (16.0, 20.0),
                        (4.0, 20.0),
                        (4.0, 8.0),
                    ],
                    &[
                        (8.0, 5.0),
                        (8.0, 4.0),
                        (20.0, 4.0),
                        (20.0, 16.0),
                        (19.0, 16.0),
                    ],
                ],
                &[],
            ),
            Self::NewFolder => (
                &[
                    FOLDER,
                    &[(12.0, 10.5), (12.0, 16.5)],
                    &[(9.0, 13.5), (15.0, 13.5)],
                ],
                &[],
            ),
            Self::Plus => (
                &[&[(12.0, 5.0), (12.0, 19.0)], &[(5.0, 12.0), (19.0, 12.0)]],
                &[],
            ),
            Self::Reload => (
                &[
                    // Three quarters of a circle.
                    &[
                        (19.4, 9.0),
                        (18.0, 6.7),
                        (15.8, 5.0),
                        (13.1, 4.1),
                        (10.3, 4.2),
                        (7.7, 5.3),
                        (5.7, 7.1),
                        (4.4, 9.6),
                        (4.0, 12.3),
                        (4.5, 15.0),
                        (5.9, 17.4),
                        (8.1, 19.0),
                        (10.8, 19.9),
                        (13.5, 19.9),
                        (16.1, 18.9),
                        (18.2, 17.1),
                    ],
                    &[(20.0, 4.0), (20.0, 9.3), (14.7, 9.3)],
                ],
                &[],
            ),
            Self::Rename => (
                &[
                    &[
                        (4.0, 20.0),
                        (5.0, 15.5),
                        (16.0, 4.5),
                        (19.5, 8.0),
                        (8.5, 19.0),
                        (4.0, 20.0),
                    ],
                    &[(13.5, 7.0), (17.0, 10.5)],
                ],
                &[],
            ),
            Self::Server => (
                &[
                    &[
                        (4.0, 4.5),
                        (20.0, 4.5),
                        (20.0, 11.0),
                        (4.0, 11.0),
                        (4.0, 4.5),
                    ],
                    &[
                        (4.0, 13.0),
                        (20.0, 13.0),
                        (20.0, 19.5),
                        (4.0, 19.5),
                        (4.0, 13.0),
                    ],
                    &[(7.5, 7.75), (9.0, 7.75)],
                    &[(7.5, 16.25), (9.0, 16.25)],
                ],
                &[],
            ),
            Self::Settings => (
                &[
                    &[(12.0, 2.5), (12.0, 5.5)],
                    &[(12.0, 18.5), (12.0, 21.5)],
                    &[(2.5, 12.0), (5.5, 12.0)],
                    &[(18.5, 12.0), (21.5, 12.0)],
                    &[(5.3, 5.3), (7.4, 7.4)],
                    &[(16.6, 16.6), (18.7, 18.7)],
                    &[(18.7, 5.3), (16.6, 7.4)],
                    &[(7.4, 16.6), (5.3, 18.7)],
                ],
                &[(12.0, 12.0, 6.5), (12.0, 12.0, 2.5)],
            ),
            Self::Stop => (
                &[&[
                    (6.5, 6.5),
                    (17.5, 6.5),
                    (17.5, 17.5),
                    (6.5, 17.5),
                    (6.5, 6.5),
                ]],
                &[],
            ),
            Self::Terminal => (
                &[
                    &[
                        (3.0, 4.0),
                        (21.0, 4.0),
                        (21.0, 20.0),
                        (3.0, 20.0),
                        (3.0, 4.0),
                    ],
                    &[(7.0, 9.0), (10.0, 12.0), (7.0, 15.0)],
                    &[(12.0, 15.0), (17.0, 15.0)],
                ],
                &[],
            ),
            Self::Up => (
                &[
                    &[(12.0, 20.0), (12.0, 4.0)],
                    &[(6.0, 10.0), (12.0, 4.0), (18.0, 10.0)],
                ],
                &[],
            ),
            Self::Upload => (
                &[
                    &[(12.0, 15.0), (12.0, 3.0)],
                    &[(7.0, 8.0), (12.0, 3.0), (17.0, 8.0)],
                    TRAY,
                ],
                &[],
            ),
        };
        Shapes { lines, circles }
    }

    /// Draws it in the middle of `rect`, which should be square.
    pub fn paint(self, painter: &Painter, rect: Rect, color: Color32) {
        let scale = rect.width().min(rect.height()) / GRID;
        let origin = rect.center() - vec2(GRID, GRID) * scale / 2.0;
        let at = |(x, y): (f32, f32)| -> Pos2 { origin + vec2(x, y) * scale };
        // As thick as the strokes of the text.
        let stroke = Stroke::new((GRID * scale / 12.0).max(1.0), color);
        let shapes = self.shapes();
        for line in shapes.lines {
            let points: Vec<Pos2> = line.iter().copied().map(at).collect();
            let is_closed = line.len() > 2 && line.first() == line.last();
            painter.add(if is_closed {
                let open = points.get(1..).unwrap_or_default().to_vec();
                PathShape::closed_line(open, stroke)
            } else {
                PathShape::line(points, stroke)
            });
        }
        for &(x, y, radius) in shapes.circles {
            painter.circle_stroke(at((x, y)), radius * scale, stroke);
        }
    }

    /// The icon as a part of a button, `side` wide, in the color of its text.
    pub fn atom(self, side: f32) -> Atom<'static> {
        Atom::paint(vec2(side, side), move |ui: &Ui, args| {
            self.paint(ui.painter(), args.rect, args.fallback_text_color);
        })
    }
}

#[cfg(test)]
mod tests {
    use eframe::egui::pos2;

    use super::*;

    #[test]
    fn every_icon_stays_in_its_square() {
        for icon in Icon::ALL {
            let shapes = icon.shapes();
            assert!(!shapes.lines.is_empty(), "{icon:?}");
            let circles = shapes.circles.iter();
            let edges = circles.flat_map(|&(x, y, r)| [(x - r, y - r), (x + r, y + r)]);
            for (x, y) in shapes.lines.iter().copied().flatten().copied().chain(edges) {
                let at = pos2(x, y);
                let square = Rect::from_min_max(pos2(2.0, 2.0), pos2(22.0, 22.0));
                assert!(square.contains(at), "{icon:?} {at:?}");
            }
        }
    }
}
