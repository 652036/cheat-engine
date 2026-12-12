//! Small scale-independent glyphs for the desktop tool strip.
use crate::theme::{ACCENT, DEEP, INK};
use eframe::egui::{self, Color32, Painter, Pos2, Rect, Shape, Stroke, StrokeKind, Vec2};

#[derive(Clone, Copy)]
pub(super) enum Icon {
    Open,
    Save,
    Monitor,
    Disconnect,
    LoadTable,
    SaveTable,
    Undo,
    Redo,
    Tutorial,
    Settings,
    Dock,
    Brand,
}

impl Icon {
    pub(super) fn draw(self, painter: &Painter, center: Pos2) {
        let point = |x: f32, y: f32| center + Vec2::new(x - 9., y - 9.);
        let rect = |x, y, w, h| Rect::from_min_size(point(x, y), Vec2::new(w, h));
        let ink = Stroke::new(1.35_f32, INK);
        let blue = Stroke::new(1.5_f32, ACCENT);
        let pale = Color32::from_rgb(221, 236, 255);
        let green = Color32::from_rgb(22, 128, 96);
        let line = |points: &[(f32, f32)], stroke| {
            painter.add(Shape::line(
                points.iter().map(|&(x, y)| point(x, y)).collect(),
                stroke,
            ));
        };
        let frame = |r: Rect, fill, stroke| {
            painter.rect(r, 1, fill, stroke, StrokeKind::Middle);
        };
        match self {
            Self::Open => {
                let border = Stroke::new(1.2_f32, Color32::from_rgb(157, 102, 12));
                frame(
                    rect(1.5, 3., 6.5, 5.5),
                    Color32::from_rgb(255, 205, 87),
                    border,
                );
                frame(
                    rect(1.5, 5., 14., 10.),
                    Color32::from_rgb(255, 226, 157),
                    border,
                );
                painter.add(Shape::convex_polygon(
                    vec![
                        point(1.5, 15.),
                        point(3.5, 7.5),
                        point(17., 7.5),
                        point(15., 15.),
                    ],
                    Color32::from_rgb(255, 203, 75),
                    border,
                ));
            }
            Self::Save => {
                frame(rect(2., 2., 14., 14.), ACCENT, Stroke::new(1_f32, DEEP));
                painter.rect_filled(rect(5., 2., 7.5, 5.), 0, Color32::WHITE);
                painter.rect_filled(rect(10., 2., 1.8, 4.), 0, DEEP);
                painter.rect_filled(rect(4.5, 10., 9., 6.), 0, pale);
                line(&[(6., 12.5), (12., 12.5)], blue);
            }
            Self::Monitor | Self::Disconnect => {
                frame(rect(1., 2., 15., 10.5), pale, blue);
                line(&[(8., 13.), (8., 16.)], ink);
                line(&[(4., 16.), (12., 16.)], ink);
                if matches!(self, Self::Monitor) {
                    line(
                        &[
                            (3., 8.),
                            (5., 8.),
                            (7., 5.),
                            (9., 10.),
                            (11., 7.),
                            (14., 7.),
                        ],
                        Stroke::new(1.4_f32, green),
                    );
                } else {
                    let red = Stroke::new(1.8_f32, crate::theme::ERROR);
                    line(&[(6., 5.), (11., 10.)], red);
                    line(&[(11., 5.), (6., 10.)], red);
                }
            }
            Self::LoadTable | Self::SaveTable => {
                let stroke = Stroke::new(1.2_f32, green);
                frame(rect(1.5, 2., 12.5, 13.), Color32::WHITE, stroke);
                painter.rect_filled(rect(2., 2., 12., 3.5), 0, green);
                line(&[(6., 5.), (6., 15.)], stroke);
                line(&[(2., 8.5), (13.5, 8.5)], stroke);
                line(&[(2., 11.75), (10., 11.75)], stroke);
                painter.circle_filled(point(13.5, 12.5), 5., ACCENT);
                let white = Stroke::new(1.2_f32, Color32::WHITE);
                let sign = if matches!(self, Self::LoadTable) {
                    1.
                } else {
                    -1.
                };
                let y = 12.5 + 2.5 * sign;
                line(&[(13.5, 12.5 - 2.5 * sign), (13.5, y)], white);
                line(&[(11., 12.5), (13.5, y), (16., 12.5)], white);
            }
            Self::Undo | Self::Redo => {
                let flip = |x| {
                    if matches!(self, Self::Undo) {
                        x
                    } else {
                        18. - x
                    }
                };
                let stroke = Stroke::new(1.8_f32, ACCENT);
                line(&[(flip(7.), 2.), (flip(2.), 7.), (flip(7.), 12.)], stroke);
                line(
                    &[
                        (flip(2.), 7.),
                        (flip(11.), 7.),
                        (flip(13.), 7.5),
                        (flip(15.), 9.5),
                        (flip(15.5), 11.5),
                        (flip(15.5), 15.),
                    ],
                    stroke,
                );
            }
            Self::Settings => {
                for i in 0..8 {
                    let v = Vec2::angled(i as f32 * std::f32::consts::FRAC_PI_4);
                    painter.line_segment(
                        [center + v * 5., center + v * 8.],
                        Stroke::new(2.4_f32, INK),
                    );
                }
                painter.circle_stroke(center, 5.8, Stroke::new(2.2_f32, INK));
                painter.circle_stroke(center, 2.1, ink);
            }
            Self::Tutorial => {
                frame(rect(1.5, 3., 7.5, 12.), Color32::WHITE, blue);
                frame(rect(9., 3., 7.5, 12.), pale, blue);
                for y in [6., 9., 12.] {
                    line(&[(3.5, y), (7., y)], Stroke::new(1_f32, ACCENT));
                }
                line(
                    &[(12., 2.5), (12., 9.), (14., 7.)],
                    Stroke::new(1.6_f32, green),
                );
            }
            Self::Dock => {
                frame(rect(1.5, 2.5, 15., 13.), Color32::WHITE, blue);
                painter.rect_filled(rect(3., 10., 12., 4.), 0, ACCENT);
                line(&[(11.5, 3.), (11.5, 9.)], blue);
            }
            Self::Brand => {
                painter.rect_filled(rect(0., 0., 18., 18.), 3, ACCENT);
                let white = Stroke::new(1.5_f32, Color32::WHITE);
                for sx in [-1., 1.] {
                    for sy in [-1., 1.] {
                        line(
                            &[
                                (9. + sx * 3., 9. + sy * 6.),
                                (9. + sx * 6., 9. + sy * 6.),
                                (9. + sx * 6., 9. + sy * 3.),
                            ],
                            white,
                        );
                    }
                }
                let turquoise = Color32::from_rgb(133, 235, 242);
                for (x, h) in [(5., 4.), (8., 8.), (11., 4.)] {
                    painter.rect_filled(rect(x, 9. - h / 2., 2., h), 0, turquoise);
                }
            }
        }
    }
}

pub(crate) fn app_icon() -> egui::IconData {
    let side = 48;
    egui::IconData {
        rgba: crate::window_icon::rgba(side),
        width: side,
        height: side,
    }
}
