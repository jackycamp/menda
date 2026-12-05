//! The shared tilted hex projection, independent of any camera.

use eframe::egui::{Vec2, vec2};

use crate::core::layout::HexCell;

pub(crate) const TILT: f32 = 0.64;
pub(super) const ROOT_3: f32 = 1.732_050_8;
pub(crate) const CORNERS: [(f32, f32); 6] = [
    (1.0, 0.0),
    (0.5, ROOT_3 / 2.0),
    (-0.5, ROOT_3 / 2.0),
    (-1.0, 0.0),
    (-0.5, -ROOT_3 / 2.0),
    (0.5, -ROOT_3 / 2.0),
];
pub(crate) fn basis((q, r): HexCell) -> Vec2 {
    vec2(1.5 * q as f32, ROOT_3 * TILT * (r as f32 + q as f32 * 0.5))
}
