//! Thin clipped screen paths with one accumulated junction mask per terminal cell.
use super::geometry::{BoxArea, Camera};
use ratatui::layout::Rect;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Weight {
    Guide,
    Boundary,
}
#[derive(Clone, Copy, Debug)]
pub(super) struct Stroke {
    pub from: (f64, f64),
    pub to: (f64, f64),
    pub weight: Weight,
}
#[derive(Clone, Copy, Debug)]
pub(super) enum Mode {
    Edges,
    Region,
}
pub(super) struct Pixel {
    pub x: i32,
    pub y: i32,
    pub symbol: &'static str,
    pub boundary: bool,
}
fn clipped(a: (i32, i32), b: (i32, i32), clip: BoxArea) -> Option<((i32, i32), (i32, i32))> {
    if clip.w <= 0 || clip.h <= 0 {
        return None;
    }
    let (x, y) = (f64::from(a.0), f64::from(a.1));
    let (dx, dy) = (f64::from(b.0 - a.0), f64::from(b.1 - a.1));
    let (mut low, mut high) = (0.0_f64, 1.0_f64);
    for (p, q) in [
        (-dx, x - f64::from(clip.x)),
        (dx, f64::from(clip.x + clip.w - 1) - x),
        (-dy, y - f64::from(clip.y)),
        (dy, f64::from(clip.y + clip.h - 1) - y),
    ] {
        if p == 0.0 {
            if q < 0.0 {
                return None;
            }
        } else {
            let t = q / p;
            if p < 0.0 {
                low = low.max(t);
            } else {
                high = high.min(t);
            }
            if low > high {
                return None;
            }
        }
    }
    let point = |t: f64| ((x + t * dx).round() as i32, (y + t * dy).round() as i32);
    Some((point(low), point(high)))
}
pub(super) fn pixels(
    strokes: &[Stroke],
    camera: &Camera,
    map: Rect,
    clip: BoxArea,
    mode: Mode,
) -> Vec<Pixel> {
    if clip.w <= 0 || clip.h <= 0 {
        return vec![];
    }
    let length = (clip.w * clip.h) as usize;
    let mut masks = vec![0_u8; length];
    let mut connectors = vec![false; length];
    let mut emphasis = vec![false; length];
    let region = matches!(mode, Mode::Region);
    let radius = if region {
        (super::hex::BASE_RADIUS * camera.scale()).ceil().max(1.0) as i32
    } else {
        0
    };
    let index = |x: i32, y: i32| {
        clip.contains(x, y)
            .then(|| ((y - clip.y) * clip.w + x - clip.x) as usize)
    };
    for stroke in strokes {
        let a = camera.point(map, stroke.from.0, stroke.from.1);
        let b = camera.point(map, stroke.to.0, stroke.to.1);
        let expanded = BoxArea {
            x: clip.x - radius,
            y: clip.y - radius,
            w: clip.w + 2 * radius,
            h: clip.h + 2 * radius,
        };
        let Some((mut a, b)) = clipped(a, b, expanded) else {
            continue;
        };
        let orientation = if stroke.from.1 == stroke.to.1 {
            1
        } else if (stroke.to.0 - stroke.from.0) * (stroke.to.1 - stroke.from.1) > 0.0 {
            2
        } else {
            4
        };
        let dx = (b.0 - a.0).abs();
        let dy = -(b.1 - a.1).abs();
        let sx = (b.0 - a.0).signum();
        let sy = (b.1 - a.1).signum();
        let mut error = dx + dy;
        let mut previous = None;
        loop {
            if region {
                for y in a.1 - radius / 2..=a.1 + radius / 2 {
                    for x in a.0 - radius..=a.0 + radius {
                        if let Some(i) = index(x, y) {
                            masks[i] = 1;
                            emphasis[i] = true;
                        }
                    }
                }
            } else if let Some(i) = index(a.0, a.1) {
                masks[i] |= orientation;
                emphasis[i] |= matches!(stroke.weight, Weight::Boundary);
                if let Some((px, py)) = previous
                    && py == a.1
                    && px != a.0
                {
                    connectors[i] = true;
                    if let Some(p) = index(px, py) {
                        connectors[p] = true;
                    }
                }
            }
            if a == b {
                break;
            }
            previous = Some(a);
            let twice = 2 * error;
            if twice >= dy {
                error += dy;
                a.0 += sx;
            }
            if twice <= dx {
                error += dx;
                a.1 += sy;
            }
        }
    }
    masks
        .into_iter()
        .enumerate()
        .filter_map(|(i, mask)| {
            if mask == 0 {
                return None;
            }
            let symbol = if region {
                "#"
            } else if mask.count_ones() > 1 {
                "+"
            } else if connectors[i] || mask == 1 {
                "─"
            } else if mask == 2 {
                "╲"
            } else {
                "╱"
            };
            Some(Pixel {
                x: clip.x + i as i32 % clip.w,
                y: clip.y + i as i32 / clip.w,
                symbol,
                boundary: emphasis[i],
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::super::hex::{self, Cell, Edge};
    use super::*;
    use std::collections::{BTreeSet, HashMap};
    #[test]
    fn diagonal_path_is_thin_connected_and_uses_short_horizontal_connectors() {
        let camera = Camera {
            x: 0.0,
            y: 0.0,
            zoom: -13,
        };
        let map = Rect::new(0, 0, 140, 60);
        let clip = BoxArea {
            x: 0,
            y: 0,
            w: 140,
            h: 60,
        };
        let vertices = Cell { q: 0, r: 0 }.vertices();
        let points = pixels(
            &[Stroke {
                from: vertices[0],
                to: vertices[1],
                weight: Weight::Boundary,
            }],
            &camera,
            map,
            clip,
            Mode::Edges,
        );
        let positions: BTreeSet<_> = points.iter().map(|p| (p.x, p.y)).collect();
        assert_eq!(positions.len(), points.len());
        for p in &points {
            assert!(
                positions.len() == 1
                    || [-1, 0, 1]
                        .into_iter()
                        .any(|dx| [-1, 0, 1]
                            .into_iter()
                            .any(|dy| (dx != 0 || dy != 0)
                                && positions.contains(&(p.x + dx, p.y + dy))))
            );
        }
        for y in 0..60 {
            assert!(
                points
                    .iter()
                    .filter(|p| p.y == y && matches!(p.symbol, "╱" | "╲"))
                    .count()
                    <= 1,
                "no parallel slash band in row{y}"
            );
        }
        assert!(
            points.iter().any(|p| p.symbol == "─"),
            "rounding is joined with a short connector"
        );
    }
    #[test]
    fn readable_native_scale_has_one_junction_at_each_shared_vertex() {
        let camera = Camera {
            x: 12.25,
            y: -8.5,
            zoom: -29,
        };
        let map = Rect::new(0, 0, 234, 66);
        let clip = BoxArea {
            x: 0,
            y: 0,
            w: 234,
            h: 66,
        };
        assert!(hex::readable(&camera), "fixed grid is readable near0.01x");
        let cells = hex::visible(&camera, map);
        let edges: BTreeSet<_> = cells
            .iter()
            .flat_map(|&c| (0..6).map(move |s| Edge::new(c, c.neighbor(s))))
            .collect();
        let strokes: Vec<_> = edges
            .iter()
            .map(|&edge| {
                let (from, to) = edge.points();
                Stroke {
                    from,
                    to,
                    weight: Weight::Guide,
                }
            })
            .collect();
        let output = pixels(&strokes, &camera, map, clip, Mode::Edges);
        let positions: HashMap<_, _> = output.iter().map(|p| ((p.x, p.y), p.symbol)).collect();
        assert_eq!(positions.len(), output.len());
        let mut checked = 0;
        for cell in cells {
            for point in cell.vertices() {
                let p = camera.point(map, point.0, point.1);
                if p.0 > 1 && p.0 < 232 && p.1 > 1 && p.1 < 64 {
                    assert_eq!(positions.get(&p), Some(&"+"), "shared vertex{p:?}");
                    checked += 1;
                }
            }
        }
        assert!(checked > 20);
    }
    #[test]
    fn extreme_segments_are_clipped_before_iteration() {
        let map = Rect::new(0, 0, 80, 24);
        let camera = Camera {
            x: 0.0,
            y: 0.0,
            zoom: 40,
        };
        let output = pixels(
            &[Stroke {
                from: (-8_000_000.0, 0.0),
                to: (8_000_000.0, 0.0),
                weight: Weight::Boundary,
            }],
            &camera,
            map,
            BoxArea {
                x: 0,
                y: 0,
                w: 80,
                h: 24,
            },
            Mode::Edges,
        );
        assert_eq!(output.len(), 80);
        assert!(output.iter().all(|p| p.symbol == "─" && p.y == 12));
    }
}
