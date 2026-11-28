//! Terminal-native overlays on the live Kitty map.
use super::{
    atlas::Frame,
    display::Viewport,
    focus::{Focus, Task},
    scene::{TaskState, world},
};
use std::io::{self, Write};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

const MAP_WIDTH: usize = 22;
const MAP_HEIGHT: usize = 6;
const MAP_PANEL: [usize; 2] = [MAP_WIDTH + 2, MAP_HEIGHT + 2];
const PANEL_STYLE: &str = "\x1b[48;2;23;30;38m\x1b[38;2;208;219;228m";

#[derive(Default, PartialEq, Eq)]
pub(super) struct Panels {
    minimap: Option<Panel>,
    task: Option<Panel>,
}

impl Panels {
    pub fn new(view: Viewport, frame: &Frame, focus: Focus, minimap_hidden: bool) -> Self {
        if frame.scene.demo {
            return Self::default();
        }
        let size = view.cells().map(usize::from);
        let minimap = (!minimap_hidden && size[0] >= 42 && size[1] >= 18)
            .then(|| minimap(size, frame, focus));
        let task = match focus {
            Focus::Task(task) => task_card(size, frame, task, minimap.as_ref().map(|p| p.rect)),
            _ => None,
        };
        Self { minimap, task }
    }

    pub fn draw(&self, out: &mut impl Write) -> io::Result<()> {
        for panel in [&self.minimap, &self.task].into_iter().flatten() {
            panel.draw(out)?;
        }
        Ok(())
    }

    pub fn erase(&self, out: &mut impl Write, view: Viewport) -> io::Result<()> {
        for panel in [&self.minimap, &self.task].into_iter().flatten() {
            panel.erase(out, view)?;
        }
        Ok(())
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Rect {
    x: usize,
    y: usize,
    width: usize,
    height: usize,
}

impl Rect {
    fn overlaps(self, other: Self) -> bool {
        self.x < other.x + other.width
            && other.x < self.x + self.width
            && self.y < other.y + other.height
            && other.y < self.y + self.height
    }
}

#[derive(PartialEq, Eq)]
struct Panel {
    rect: Rect,
    lines: Vec<String>,
}

impl Panel {
    fn draw(&self, out: &mut impl Write) -> io::Result<()> {
        for (i, line) in self.lines.iter().enumerate() {
            write!(
                out,
                "\x1b[{};{}H{PANEL_STYLE}{line}\x1b[0m",
                self.rect.y + i + 1,
                self.rect.x + 1
            )?;
        }
        Ok(())
    }

    fn erase(&self, out: &mut impl Write, view: Viewport) -> io::Result<()> {
        let [cols, rows] = view.cells().map(usize::from);
        if self.rect.x < cols {
            let width = self.rect.width.min(cols - self.rect.x);
            for y in self.rect.y..(self.rect.y + self.rect.height).min(rows) {
                write!(out, "\x1b[{};{}H\x1b[{width}X", y + 1, self.rect.x + 1)?;
            }
        }
        Ok(())
    }
}

fn minimap([cols, rows]: [usize; 2], frame: &Frame, focus: Focus) -> Panel {
    let current = [
        [frame.world(0, 0.0), frame.world(1, 0.0)],
        [frame.world(0, cols as f64), frame.world(1, rows as f64)],
    ];
    let mut min = [-12.0_f64, -6.0_f64];
    let mut max = [12.0_f64, 6.0_f64];
    for cell in frame.scene.projects.iter().flat_map(|p| &p.cells) {
        let point = world(*cell);
        for axis in 0..2 {
            min[axis] = min[axis].min(point[axis] - 2.0);
            max[axis] = max[axis].max(point[axis] + 2.0);
        }
    }
    let dimensions = [MAP_WIDTH, MAP_HEIGHT];
    // Keep the same world scale on both axes, allowing for taller font cells.
    let scale =
        ((max[0] - min[0]) / MAP_WIDTH as f64).max((max[1] - min[1]) / (2 * MAP_HEIGHT) as f64);
    let project = |point: [f64; 2]| {
        [0, 1].map(|axis| {
            let center = (min[axis] + max[axis]) / 2.0;
            let units = scale * (axis + 1) as f64;
            ((point[axis] - center) / units + dimensions[axis] as f64 / 2.0).floor() as i32
        })
    };
    let [start, end] = current.map(project);
    let mut grid = [[' '; MAP_WIDTH]; MAP_HEIGHT];
    for (y, row) in grid.iter_mut().enumerate() {
        for (x, value) in row.iter_mut().enumerate() {
            let [x, y] = [x as i32, y as i32];
            let horizontal = (start[0]..=end[0]).contains(&x) && [start[1], end[1]].contains(&y);
            let vertical = (start[1]..=end[1]).contains(&y) && [start[0], end[0]].contains(&x);
            *value = match (horizontal, vertical) {
                (true, true) => '+',
                (true, false) => '-',
                (false, true) => '|',
                _ => ' ',
            };
        }
    }
    let mut marks = [[(false, None); MAP_WIDTH]; MAP_HEIGHT];
    for (i, territory) in frame.scene.projects.iter().enumerate() {
        let mark = (focus.project() == Some(i), Some(territory.status()));
        for &cell in &territory.cells {
            let [x, y] = project(world(cell)).map(|p| p as usize);
            if let Some(bin) = marks.get_mut(y).and_then(|row| row.get_mut(x)) {
                *bin = (*bin).max(mark);
            }
        }
    }
    let center = project([0, 1].map(|i| (current[0][i] + current[1][i]) / 2.0));
    let [cx, cy] = [0, 1].map(|i| center[i].clamp(0, dimensions[i] as i32 - 1) as usize);
    let mut lines = vec![format!("+- Minimap {}+", "-".repeat(MAP_WIDTH - 10))];
    for (y, row) in grid.into_iter().enumerate() {
        let mut line = String::from("|");
        for (x, (base, mark)) in row.into_iter().zip(marks[y]).enumerate() {
            let (symbol, color) = match mark {
                (true, _) => ('@', Some("235;240;250")),
                (_, Some(TaskState::Blocked)) => ('!', Some("235;181;108")),
                (_, Some(TaskState::Running)) => ('*', Some("110;203;197")),
                (_, Some(TaskState::Paused)) => (':', Some("180;187;202")),
                (_, Some(TaskState::NotStarted)) => ('o', Some("181;201;218")),
                _ => (base, None),
            };
            if [x, y] == [cx, cy] {
                // Reverse the marker's background so the camera and a territory
                // are both visible when they quantize to the same minimap cell.
                line.push_str("\x1b[48;2;59;79;97m");
            }
            if let Some(color) = color {
                line.push_str(&format!("\x1b[38;2;{color}m"));
            }
            line.push(if [x, y] == [cx, cy] && color.is_none() {
                '+'
            } else {
                symbol
            });
            if [x, y] == [cx, cy] || color.is_some() {
                line.push_str(PANEL_STYLE);
            }
        }
        line.push('|');
        lines.push(line);
    }
    lines.push(format!("+{}+", "-".repeat(MAP_WIDTH)));
    Panel {
        rect: Rect {
            x: cols - MAP_PANEL[0] - 1,
            y: 0,
            width: MAP_PANEL[0],
            height: MAP_PANEL[1],
        },
        lines,
    }
}

fn task_card(
    [cols, rows]: [usize; 2],
    frame: &Frame,
    selected: Task,
    minimap: Option<Rect>,
) -> Option<Panel> {
    if cols < 30 || rows < 11 {
        return None;
    }
    let project = &frame.scene.projects[selected.project];
    let tile = &project.tasks[selected.ordinal];
    let center = world(project.cells[selected.ordinal]);
    let [cx, cy] = [0, 1].map(|i| frame.cell(i, center[i]));
    if !(0.0..cols as f64).contains(&cx) || !(0.0..rows as f64).contains(&cy) {
        return None;
    }
    let top = frame.cell(1, center[1] - 3.0_f64.sqrt() / 2.0).floor() as i32;
    let bottom = frame.cell(1, center[1] + 3.0_f64.sqrt() / 2.0).ceil() as i32;
    let left = frame.cell(0, center[0] - 1.0).floor() as i32;
    let right = frame.cell(0, center[0] + 1.0).ceil() as i32;
    for (width, docked) in [
        (46.min(cols - 2), false),
        (32.min(cols - 2), false),
        (24, false),
        (32.min(cols - 2), true),
    ] {
        let inner = width - 4;
        let title = wrap(&tile.title, inner, 3);
        let summary = wrap(
            &tile.summary,
            inner,
            if docked || rows < 19 { 2 } else { 4 },
        );
        let keys = "o open  Shift-O start";
        let show_keys = rows >= 18 && keys.len() <= inner;
        let height = title.len() + summary.len() + 3 + usize::from(show_keys);
        let w = width as i32;
        let h = height as i32;
        let middle_x = (cx.round() as i32 - w / 2).clamp(0, cols as i32 - w);
        let middle_y = (cy.round() as i32 - h / 2).clamp(0, rows as i32 - h);
        let candidates = if docked {
            // At deep zoom the hex can fill the window. Keep its center and
            // task label clear, even when there is no room outside the outline.
            let x_limit = cols as i32 - w - 1;
            let y_limit = rows as i32 - h - 1;
            [(1, 0), (1, y_limit), (x_limit, y_limit), (x_limit, 0)]
        } else {
            [
                (middle_x, top - h),
                (right + 1, middle_y),
                (left - w - 1, middle_y),
                (middle_x, bottom),
            ]
        };
        let Some(rect) = candidates.into_iter().find_map(|(x, y)| {
            if x < 0 || y < 0 || x + w > cols as i32 || y + h > rows as i32 {
                return None;
            }
            let rect = Rect {
                x: x as usize,
                y: y as usize,
                width,
                height,
            };
            let center_clear = cx < f64::from(x - 2)
                || cx >= f64::from(x + w + 2)
                || cy < f64::from(y - 1)
                || cy >= f64::from(y + h + 1);
            (minimap.is_none_or(|other| !rect.overlaps(other)) && (!docked || center_clear))
                .then_some(rect)
        }) else {
            continue;
        };
        let mut lines = vec![format!("+{}+", "-".repeat(width - 2))];
        let pad = |line: &str| " ".repeat(inner - line.width());
        for line in title {
            lines.push(format!("| \x1b[1m{line}\x1b[22m{} |", pad(&line)));
        }
        let status_color = match tile.status {
            TaskState::Running => "110;203;197",
            TaskState::Blocked => "235;181;108",
            _ => "151;169;185",
        };
        lines.push(format!(
            "| \x1b[38;2;{status_color}m{}{PANEL_STYLE}{} |",
            tile.status_text,
            pad(tile.status_text)
        ));
        for line in summary {
            lines.push(format!("| {line}{} |", pad(&line)));
        }
        if show_keys {
            lines.push(format!(
                "| \x1b[38;2;151;169;185m{keys}{PANEL_STYLE}{} |",
                pad(keys)
            ));
        }
        lines.push(format!("+{}+", "-".repeat(width - 2)));
        return Some(Panel { rect, lines });
    }
    None
}

fn wrap(text: &str, width: usize, max_lines: usize) -> Vec<String> {
    let clean: String = text
        .chars()
        .map(|ch| if ch.is_control() { ' ' } else { ch })
        .collect();
    let mut lines = vec![String::new()];
    let mut used = 0;
    for word in clean.split_whitespace() {
        let size = word.width();
        if used > 0 && used + 1 + size <= width {
            lines.last_mut().expect("first line exists").push(' ');
            used += 1;
        } else if used > 0 {
            lines.push(String::new());
            used = 0;
        }
        for glyph in word.graphemes(true) {
            let size = glyph.width();
            if used + size > width {
                lines.push(String::new());
                used = 0;
            }
            if lines.len() > max_lines {
                let line = &mut lines[max_lines - 1];
                let len = line
                    .grapheme_indices(true)
                    .next_back()
                    .map_or(0, |(i, _)| i);
                if line.width() == width {
                    line.truncate(len);
                }
                line.push('…');
                lines.truncate(max_lines);
                return lines;
            }
            lines.last_mut().expect("first line exists").push_str(glyph);
            used += size;
        }
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wrap_is_cell_width_aware_and_drops_control_bytes() {
        assert_eq!(wrap("Read 概要 🧪", 9, 2), ["Read 概要", "🧪"]);
        assert_eq!(wrap("abcdefghijk", 4, 2), ["abcd", "efg…"]);
        assert_eq!(wrap("plain\x1b[31m", 12, 1), ["plain [31m"]);
    }
}
