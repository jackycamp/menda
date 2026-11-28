//! Fixed-size terminal cards and routes for the four recorded workflow roles.

use ratatui::{
    Frame,
    layout::{Position, Rect},
    style::{Modifier, Style},
    text::Line,
    widgets::{Block, Padding, Paragraph, Wrap},
};

use super::{Graph, KeyCode, Step};

// Two text rows and a border keep both labels readable at the usual terminal sizes.
const CARD_WIDTH: u16 = 22;
const CARD_HEIGHT: u16 = 4;
const ROW_GAP: u16 = 2;
const SIDE_LANE: u16 = 3;

#[derive(Debug)]
struct Cards {
    boxes: Vec<(usize, Rect)>,
}

impl Cards {
    fn new(area: Rect, count: usize, selected: usize) -> Self {
        if count == 0 || area.is_empty() {
            return Self { boxes: vec![] };
        }
        let columns = if area.width >= CARD_WIDTH * 3 + 12 + SIDE_LANE * 2 {
            3
        } else if area.width >= CARD_WIDTH * 2 + 8 + SIDE_LANE * 2 {
            2
        } else {
            1
        };
        let columns = columns.min(count as u16);
        let rows = (count as u16).div_ceil(columns);
        let height = rows * CARD_HEIGHT + (rows - 1) * ROW_GAP + 2;
        if columns == 1 || area.height < height {
            let width = area.width.min(CARD_WIDTH);
            let height = area
                .height
                .min(if width < CARD_WIDTH { 5 } else { CARD_HEIGHT });
            return Self {
                boxes: vec![(
                    selected,
                    Rect::new(
                        area.x + (area.width - width) / 2,
                        area.y + (area.height - height) / 2,
                        width,
                        height,
                    ),
                )],
            };
        }
        let gap = if columns == 3 { 6 } else { 8 };
        let width = columns * CARD_WIDTH + (columns - 1) * gap + SIDE_LANE * 2;
        let origin = Position::new(
            area.x + (area.width - width) / 2 + SIDE_LANE,
            area.y + (area.height - height) / 2 + 1,
        );
        let boxes = (0..count)
            .map(|index| {
                let row = index as u16 / columns;
                let column = if columns == 2 && row == 1 {
                    columns - 1 - index as u16 % columns
                } else {
                    index as u16 % columns
                };
                // On a wide graph the assessment follows the review directly below it.
                let column = if columns == 3 && row == 1 { 2 } else { column };
                (
                    index,
                    Rect::new(
                        origin.x + column * (CARD_WIDTH + gap),
                        origin.y + row * (CARD_HEIGHT + ROW_GAP),
                        CARD_WIDTH,
                        CARD_HEIGHT,
                    ),
                )
            })
            .collect();
        Self { boxes }
    }
}

pub(super) fn move_selection(area: Rect, graph: &Graph, current: usize, key: KeyCode) -> usize {
    let cards = Cards::new(area, graph.nodes.len(), current);
    if cards.boxes.len() <= 1 {
        return match key {
            KeyCode::Up | KeyCode::Left => current.saturating_sub(1),
            KeyCode::Down | KeyCode::Right => {
                (current + 1).min(graph.nodes.len().saturating_sub(1))
            }
            _ => current,
        };
    }
    let Some((_, source)) = cards.boxes.iter().find(|(index, _)| *index == current) else {
        return current;
    };
    cards
        .boxes
        .iter()
        .filter(|(index, target)| {
            *index != current
                && match key {
                    KeyCode::Left => target.x < source.x,
                    KeyCode::Right => target.x > source.x,
                    KeyCode::Up => target.y < source.y,
                    KeyCode::Down => target.y > source.y,
                    _ => false,
                }
        })
        .min_by_key(|(_, target)| {
            let horizontal = source.x.abs_diff(target.x);
            let vertical = source.y.abs_diff(target.y);
            if matches!(key, KeyCode::Left | KeyCode::Right) {
                horizontal + vertical * 2
            } else {
                vertical + horizontal * 2
            }
        })
        .map(|(index, _)| *index)
        .unwrap_or(current)
}

#[derive(Debug)]
struct Route {
    points: Vec<(u16, u16)>,
    arrow: &'static str,
}

fn routes(graph: &Graph, cards: &Cards) -> Vec<Route> {
    let mut routes = vec![];
    for &(from, to) in &graph.edges {
        let Some((_, source)) = cards.boxes.iter().find(|(index, _)| *index == from) else {
            continue;
        };
        let Some((_, target)) = cards.boxes.iter().find(|(index, _)| *index == to) else {
            continue;
        };
        let cx = |rect: &Rect| rect.x + rect.width / 2;
        let (points, arrow) = if from == to {
            (
                vec![
                    (source.right(), source.y + 2),
                    (source.right() + 2, source.y + 2),
                    (source.right() + 2, source.y + 1),
                    (source.right(), source.y + 1),
                ],
                "←",
            )
        } else if source.y == target.y {
            let port = if to == from + 1 { 2 } else { 1 };
            if source.x < target.x {
                (
                    vec![
                        (source.right(), source.y + port),
                        (target.x - 1, target.y + port),
                    ],
                    "→",
                )
            } else {
                (
                    vec![
                        (source.x - 1, source.y + port),
                        (target.right(), target.y + port),
                    ],
                    "←",
                )
            }
        } else if source.x == target.x && source.y < target.y {
            (
                vec![(cx(source), source.bottom()), (cx(target), target.y - 1)],
                "↓",
            )
        } else if source.x == target.x {
            let lane = source.right() + 2;
            (
                vec![
                    (source.right(), source.y + 2),
                    (lane, source.y + 2),
                    (lane, target.y + 1),
                    (target.right(), target.y + 1),
                ],
                "←",
            )
        } else if source.y > target.y && source.x > target.x {
            (
                vec![
                    (source.x - 1, source.y + 2),
                    (cx(target), source.y + 2),
                    (cx(target), target.bottom()),
                ],
                "↑",
            )
        } else if source.y > target.y {
            let bottom = cards
                .boxes
                .iter()
                .map(|(_, rect)| rect.bottom())
                .max()
                .unwrap_or(source.bottom());
            let right = cards
                .boxes
                .iter()
                .map(|(_, rect)| rect.right())
                .max()
                .unwrap_or(source.right())
                + 2;
            let left = source.x - 2;
            (
                vec![
                    (source.x - 1, source.y + 2),
                    (left, source.y + 2),
                    (left, bottom),
                    (right, bottom),
                    (right, target.y + 1),
                    (target.right(), target.y + 1),
                ],
                "←",
            )
        } else {
            (
                vec![
                    (cx(source), source.bottom()),
                    (cx(target), source.bottom()),
                    (cx(target), target.y - 1),
                ],
                "↓",
            )
        };
        routes.push(Route { points, arrow });
    }
    routes
}

pub(super) fn render(frame: &mut Frame, area: Rect, graph: &Graph, selected: usize) {
    let cards = Cards::new(area, graph.nodes.len(), selected);
    draw_routes(frame, area, &routes(graph, &cards));
    for (index, rect) in cards.boxes {
        let node = &graph.nodes[index];
        let selected = index == selected;
        let style = if selected {
            super::super::view::ACCENT
        } else {
            super::super::style::MUTED
        };
        let padding = u16::from(rect.width >= CARD_WIDTH);
        let label = if rect.width < CARD_WIDTH && node.step == Some(Step::Assess) {
            "Assess"
        } else {
            node.label.as_str()
        };
        frame.render_widget(
            Paragraph::new(vec![
                Line::styled(label, Style::new().add_modifier(Modifier::BOLD)),
                Line::styled(node.status, super::super::style::MUTED),
            ])
            .wrap(Wrap { trim: false })
            .block(
                Block::bordered()
                    .border_style(style)
                    .padding(Padding::horizontal(padding)),
            ),
            rect,
        );
    }
}

fn draw_routes(frame: &mut Frame, area: Rect, routes: &[Route]) {
    // Track true north/east/south/west strokes; terminal glyphs lose endpoint direction.
    let mut strokes = std::collections::BTreeMap::<(u16, u16), u8>::new();
    for route in routes {
        for pair in route.points.windows(2) {
            let (start, end) = (pair[0], pair[1]);
            let mut at = start;
            while at != end {
                let next = (
                    if at.0 < end.0 {
                        at.0 + 1
                    } else if at.0 > end.0 {
                        at.0 - 1
                    } else {
                        at.0
                    },
                    if at.1 < end.1 {
                        at.1 + 1
                    } else if at.1 > end.1 {
                        at.1 - 1
                    } else {
                        at.1
                    },
                );
                let (out, incoming) = if next.0 > at.0 {
                    (2, 8)
                } else if next.0 < at.0 {
                    (8, 2)
                } else if next.1 > at.1 {
                    (4, 1)
                } else {
                    (1, 4)
                };
                *strokes.entry(at).or_default() |= out;
                *strokes.entry(next).or_default() |= incoming;
                at = next;
            }
        }
    }
    for ((x, y), mask) in strokes {
        if !area.contains(Position::new(x, y)) {
            continue;
        }
        let symbol = match mask {
            1 | 4 | 5 => "│",
            2 | 8 | 10 => "─",
            6 => "┌",
            12 => "┐",
            3 => "└",
            9 => "┘",
            7 => "├",
            13 => "┤",
            14 => "┬",
            11 => "┴",
            15 => "┼",
            _ => " ",
        };
        frame.buffer_mut()[(x, y)]
            .set_symbol(symbol)
            .set_style(super::super::style::MUTED);
    }
    for route in routes {
        if let Some(&(x, y)) = route.points.last()
            && area.contains(Position::new(x, y))
        {
            frame.buffer_mut()[(x, y)]
                .set_symbol(route.arrow)
                .set_style(super::super::style::MUTED);
        }
    }
}

#[cfg(test)]
mod tests;
