//! Palette indices preserve the empty-grid alpha ramp in both map textures.
use super::scene::TaskState;

pub(super) const TEAL: [u8; 3] = [89, 175, 172];
pub(super) const AMBER: [u8; 3] = [210, 154, 83];
const GRID_ALPHA: u8 = 51;
const FILL: u8 = 52;
const PAUSED_FILL: u8 = FILL + TaskState::Paused as u8;
const RUNNING_FILL: u8 = FILL + TaskState::Running as u8;
const BLOCKED_FILL: u8 = FILL + TaskState::Blocked as u8;
const PAUSE_MARK: u8 = BLOCKED_FILL + 1;
const SEAM: u8 = 57;
const NEUTRAL: u8 = 81;
const RUNNING: u8 = 121;
const BLOCKED: u8 = 161;
const GRAPH_RAMP: u8 = 120;

// Keep raster layer priority separate from each role's actual opacity.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Line {
    Grid,
    Seam,
    Reserved,
    Outline(TaskState),
}

impl Line {
    pub fn sample(self, coverage: f64) -> u8 {
        if self == Self::Grid {
            return (f64::from(GRID_ALPHA) * coverage).round() as u8;
        }
        let (start, len) = match self {
            Self::Grid => unreachable!("grid uses the exact alpha ramp"),
            Self::Seam => (SEAM, NEUTRAL - SEAM),
            Self::Outline(TaskState::Running) => (RUNNING, BLOCKED - RUNNING),
            Self::Outline(TaskState::Blocked) => (BLOCKED, 40),
            Self::Reserved | Self::Outline(_) => (NEUTRAL, RUNNING - NEUTRAL),
        };
        let level = (f64::from(len) * coverage).round() as u8;
        if level == 0 { 0 } else { start + level - 1 }
    }
}

pub(super) fn fill(state: TaskState) -> u8 {
    FILL + state as u8
}

pub(super) fn pause_mark() -> u8 {
    PAUSE_MARK
}

pub(super) fn plot(index: &mut u8, new: u8) {
    if new == 0 {
        return;
    }
    if new <= GRID_ALPHA && *index <= GRID_ALPHA {
        *index = (*index).max(new);
        return;
    }
    // Compare decoded alpha first. Use role priority only for equal coverage.
    if (alpha(new), new) > (alpha(*index), *index) {
        *index = new;
    }
}

pub(super) fn alpha(index: u8) -> u8 {
    match index {
        0..FILL => index,
        FILL => 12,
        PAUSED_FILL => 23,
        RUNNING_FILL => 36,
        BLOCKED_FILL => 44,
        PAUSE_MARK => 91,
        SEAM..NEUTRAL => ramp(index - SEAM + 1, NEUTRAL - SEAM, 57),
        NEUTRAL..RUNNING => ramp(index - NEUTRAL + 1, RUNNING - NEUTRAL, 171),
        RUNNING..BLOCKED => ramp(index - RUNNING + 1, BLOCKED - RUNNING, 177),
        BLOCKED..=200 => ramp(index - BLOCKED + 1, 40, 182),
        _ => 0,
    }
}

const fn ramp(level: u8, levels: u8, max: u8) -> u8 {
    ((level as u16 * max as u16 + levels as u16 / 2) / levels as u16) as u8
}

pub(super) fn dim_alpha(alpha: u8) -> u8 {
    ((u16::from(alpha) * 45 + 50) / 100) as u8
}

// Graphs use only the three outline ramps. Pack them into two banks so the
// context variant can lower opacity without altering the status RGB.
pub(super) fn graph_index(index: u8, dim: bool) -> u8 {
    if index == 0 {
        0
    } else {
        index - NEUTRAL + 1 + if dim { GRAPH_RAMP } else { 0 }
    }
}

pub(super) enum Palette {
    Mono([u8; 3]),
    Tasks([u8; 3]),
    Graphs([u8; 3]),
}

impl Palette {
    pub fn rgba(&self, index: u8) -> ([u8; 3], u8) {
        match self {
            Self::Mono(color) => (*color, index),
            Self::Graphs(foreground) => {
                if index == 0 || index > 2 * GRAPH_RAMP {
                    return (*foreground, 0);
                }
                let dim = index > GRAPH_RAMP;
                let original = (index - 1) % GRAPH_RAMP + NEUTRAL;
                let (color, alpha) = Self::Tasks(*foreground).rgba(original);
                (color, if dim { dim_alpha(alpha) } else { alpha })
            }
            Self::Tasks(foreground) => {
                let color = match index {
                    RUNNING_FILL | RUNNING..BLOCKED => TEAL,
                    BLOCKED_FILL | BLOCKED..=200 => AMBER,
                    _ => *foreground,
                };
                (color, alpha(index))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn context_graph_palette_preserves_hue_and_normal_rgba() {
        let fg = [221, 222, 223];
        for index in 81..=200 {
            let (rgb, alpha) = Palette::Tasks(fg).rgba(index);
            assert_eq!(
                Palette::Graphs(fg).rgba(graph_index(index, false)),
                (rgb, alpha)
            );
            assert_eq!(
                Palette::Graphs(fg).rgba(graph_index(index, true)),
                (rgb, dim_alpha(alpha))
            );
        }
    }

    #[test]
    fn empty_grid_keeps_its_exact_foreground_alpha_in_both_palettes() {
        let color = [221, 222, 223];
        for index in 0..=51 {
            assert_eq!(Palette::Mono(color).rgba(index), (color, index));
            assert_eq!(Palette::Tasks(color).rgba(index), (color, index));
        }
    }

    #[test]
    fn a_faint_outline_fringe_does_not_erase_a_stronger_stroke() {
        let mut pixel = Line::Grid.sample(1.0);
        plot(&mut pixel, Line::Outline(TaskState::Blocked).sample(0.05));
        assert_eq!(pixel, 51);
        plot(&mut pixel, Line::Outline(TaskState::Blocked).sample(1.0));
        assert_eq!(Palette::Tasks([221; 3]).rgba(pixel), (AMBER, 182));
    }
}
