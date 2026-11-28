use super::atlas::{Camera, Frame, Placement, Sheet, Texture};
use super::detail::Workflow;
use super::focus::{self, Focus};
use super::ink::Palette;
use super::overlay::Panels;
use super::pulse::Pulse;
#[cfg(test)]
use super::scene::TERRITORIES;
use super::scene::{Cell, Scene};
use base64::{Engine, engine::general_purpose::STANDARD};
use std::io::{self, Write};
use std::sync::Arc;

pub(super) const GRIDS: [u32; 2] = [370291, 370293];
pub(super) const CROSSHAIR: u32 = 370292;
pub(super) const PATCHES: [u32; 2] = [370294, 370295];
// Kitty draws graphics below non-default terminal cell backgrounds at this depth.
pub(super) const LIVE_MAP_Z: i32 = -1_073_741_830;

#[derive(Clone, Copy, PartialEq)]
pub(super) struct Viewport {
    rows: u16,
    cols: u16,
    width: u32,
    height: u32,
}

impl Viewport {
    pub fn current() -> io::Result<Self> {
        let size = rustix::termios::tcgetwinsize(io::stdout())?;
        let rows = size.ws_row.max(1);
        let cols = size.ws_col.max(1);
        let width = if size.ws_xpixel == 0 {
            u32::from(cols.saturating_mul(8))
        } else {
            size.ws_xpixel.into()
        };
        let full_height = if size.ws_ypixel == 0 {
            u32::from(rows.saturating_mul(16))
        } else {
            size.ws_ypixel.into()
        };
        let map_rows = u32::from(rows.saturating_sub(1).max(1));
        let height = (u64::from(full_height) * u64::from(map_rows) / u64::from(rows)) as u32;
        Ok(Self {
            rows,
            cols,
            width,
            height: height.max(1),
        })
    }

    pub fn pixels(self) -> [u32; 2] {
        [self.width, self.height]
    }

    pub fn cells(self) -> [u16; 2] {
        [self.cols, self.rows.saturating_sub(1).max(1)]
    }

    pub fn anchor(self, left: u32, top: u32) -> [u64; 4] {
        let map_rows = u32::from(self.cells()[1]);
        let locate = |pixel: u32, total: u32, cells: u32| {
            let cell = u64::from(pixel) * u64::from(cells) / u64::from(total);
            let offset = u64::from(pixel) - cell * u64::from(total) / u64::from(cells);
            (cell + 1, offset)
        };
        let (row, y) = locate(top, self.height, map_rows);
        let (col, x) = locate(left, self.width, self.cols.into());
        [col, row, x, y]
    }

    pub fn crosshair_origin(self) -> [u32; 2] {
        self.pixels().map(|extent| (extent / 2).saturating_sub(4))
    }

    fn crosshair(self, out: &mut impl Write) -> io::Result<()> {
        let [left, top] = self.crosshair_origin();
        let [col, row, x, y] = self.anchor(left, top);
        write!(
            out,
            "\x1b[{row};{col}H\x1b_Ga=p,i={CROSSHAIR},p=1,X={x},Y={y},z=1,C=1,q=2\x1b\\"
        )
    }
}

#[derive(Clone, PartialEq)]
struct Label {
    row: u16,
    col: u16,
    text: String,
    dim: bool,
}

impl Label {
    fn project(view: Viewport, frame: &Frame, territory: usize) -> Option<Self> {
        let map_rows = view.rows.saturating_sub(1);
        let project = &frame.scene.projects[territory];
        let anchor_has_task = frame.scene.task_at(project.anchor).is_some();
        if map_rows == 0
            || (frame.detail() && (frame.scene.demo || anchor_has_task))
            || !frame.shows(territory)
        {
            return None;
        }
        let name = &project.name;
        let lengths = if frame.scene.demo {
            name.len()..=name.len()
        } else {
            name.len().min(3)..=name.len()
        };
        let (letters, (row, col)) = lengths.rev().find_map(|length| {
            super::label::position(frame, territory, length)
                .map(|position| (length as i32, position))
        })?;
        if row < 0.0
            || row >= f64::from(map_rows)
            || col >= f64::from(view.cols)
            || col <= -f64::from(letters)
        {
            return None;
        }
        let col = col as i32;
        let start = (-col).max(0) as usize;
        let end = (i32::from(view.cols) - col).min(letters) as usize;
        Some(Self {
            row: row as u16 + 1,
            col: col.max(0) as u16 + 1,
            text: name[start..end].to_owned(),
            dim: false,
        })
    }
}

pub(super) struct Display {
    textures: [Option<(Viewport, [u8; 3], Sheet)>; 2],
    visible: Option<Visible>,
    marker: Option<(Viewport, [u8; 3])>,
    labels: Vec<Option<Label>>,
    pub scene: Arc<Scene>,
    workflow: Workflow,
    pub pulse: Pulse,
    panels: Panels,
    pub minimap_hidden: bool,
}

impl Default for Display {
    fn default() -> Self {
        Self {
            textures: Default::default(),
            visible: None,
            marker: None,
            labels: vec![],
            scene: Scene::demo(),
            workflow: Workflow::default(),
            pulse: Pulse::default(),
            panels: Panels::default(),
            minimap_hidden: false,
        }
    }
}

impl Display {
    pub fn hit(&self, view: Viewport, camera: Camera) -> io::Result<Option<Cell>> {
        let temporary;
        let sheet = if let Some((_, _, sheet)) =
            self.textures.iter().flatten().find(|(cached, _, sheet)| {
                *cached == view && Arc::ptr_eq(sheet.scene(), &self.scene)
            }) {
            sheet
        } else {
            temporary = Sheet::for_scene(view.pixels(), view.cells(), Arc::clone(&self.scene))?;
            &temporary
        };
        Ok(focus::crosshair_cell(view, &sheet.frame(camera)))
    }

    pub fn notice(out: &mut impl Write, view: Viewport, text: &str) -> io::Result<()> {
        let width = usize::from(view.cols.saturating_sub(1));
        let safe: String = text.chars().filter(|c| !c.is_control()).collect();
        let text = truncate(&safe, width);
        write!(
            out,
            "\x1b[?2026h\x1b[{};1H\x1b[2K{text}\x1b[?2026l",
            view.rows
        )?;
        out.flush()
    }

    pub fn frame(
        &mut self,
        out: &mut impl Write,
        view: Viewport,
        camera: Camera,
        color: [u8; 3],
        pulse_phase: usize,
        focus: Focus,
    ) -> io::Result<()> {
        let cached = self.textures.iter().position(|entry| {
            entry.as_ref().is_some_and(|(v, c, sheet)| {
                (*v, *c) == (view, color) && Arc::ptr_eq(sheet.scene(), &self.scene)
            })
        });
        let slot = cached.unwrap_or_else(|| self.visible.as_ref().map_or(0, |old| 1 - old.slot));
        if cached.is_none() {
            let sheet = Sheet::for_scene(view.pixels(), view.cells(), Arc::clone(&self.scene))?;
            let images = [
                (Texture::Grid, GRIDS[slot]),
                (Texture::Patch, PATCHES[slot]),
            ];
            if self.textures[slot].is_some() {
                // Free both inactive map images before allocating either replacement.
                // Otherwise Kitty can evict an unplaced image from the visible slot.
                for image in [GRIDS[slot], PATCHES[slot]] {
                    write!(out, "\x1b_Ga=d,d=I,i={image},q=2\x1b\\")?;
                }
            }
            for (texture, image) in images {
                let [width, height] = sheet.size(texture);
                if width == 0 || height == 0 {
                    continue;
                }
                let palette = match texture {
                    Texture::Grid => Palette::Mono(color),
                    Texture::Patch => Palette::Tasks(color),
                };
                transmit(out, image, width, height, &sheet.pixels(texture), palette)?;
            }
            self.textures[slot] = Some((view, color, sheet));
        }
        let (_, _, sheet) = self.textures[slot]
            .as_ref()
            .expect("cache slot holds this viewport");
        if self.marker.map(|(_, old)| old) != Some(color) {
            let mut mask = [0; 81];
            for i in 0..9 {
                mask[4 * 9 + i] = 255;
                mask[i * 9 + 4] = 255;
            }
            transmit(out, CROSSHAIR, 9, 9, &mask, Palette::Mono(color))?;
        }
        self.pulse.load(out)?;
        let frame = sheet.frame(camera);
        let mut visible = Visible {
            slot,
            active: Vec::new(),
        };
        // All strips and the label must change in the same terminal update.
        out.write_all(b"\x1b[?2026h")?;
        self.workflow.load(out, view, color, &self.scene)?;
        if let Some((previous, _)) = self.marker
            && previous.rows < view.rows
        {
            // Kitty retains alternate-screen text on its old row when it grows.
            write!(out, "\x1b[{};1H\x1b[2K", previous.rows)?;
        }
        for (i, placement) in frame.placements().enumerate() {
            visible.active.push(placement.texture);
            let z = if self.scene.demo { 0 } else { LIVE_MAP_Z };
            put(out, visible.image(placement.texture), i + 1, placement, z)?;
        }
        if let Some(old) = &self.visible {
            old.remove_stale(out, &visible)?;
        }
        self.visible = Some(visible);
        if self.marker != Some((view, color)) {
            view.crosshair(out)?;
            self.marker = Some((view, color));
        }
        let labels: Vec<_> = (0..frame.scene.projects.len())
            .map(|i| {
                Label::project(view, &frame, i).map(|mut label| {
                    label.dim = focus.project_dim(i);
                    label
                })
            })
            .collect();
        let running = self.workflow.update(out, view, &frame, focus)?;
        let panels = Panels::new(view, &frame, focus, self.minimap_hidden);
        let panels_changed = self.panels != panels;
        if panels_changed {
            self.panels.erase(out, view)?;
        }
        if self.labels != labels || panels_changed {
            for old in self.labels.iter().flatten() {
                if old.row < view.rows && old.col <= view.cols {
                    write!(out, "\x1b[{};{}H\x1b[{}X", old.row, old.col, old.text.len())?;
                }
            }
            for text in labels.iter().flatten() {
                if text.dim {
                    write!(
                        out,
                        "\x1b[{};{}H\x1b[2m{}\x1b[22m",
                        text.row, text.col, text.text
                    )?;
                } else {
                    write!(out, "\x1b[{};{}H{}", text.row, text.col, text.text)?;
                }
            }
            self.labels = labels;
            panels.draw(out)?;
            self.panels = panels;
        }
        self.pulse
            .update(out, view, &frame, &running, pulse_phase, focus)?;
        write!(
            out,
            "\x1b[{};1H\x1b[2K{}",
            view.rows,
            footer_for(view.cols, camera.scale(), focus, &self.scene)
        )?;
        out.write_all(b"\x1b[?2026l")?;
        out.flush()
    }
}

#[cfg(test)]
fn footer(cols: u16, zoom: f64, focus: Focus) -> String {
    footer_for(cols, zoom, focus, &Scene::demo())
}
fn footer_for(cols: u16, zoom: f64, focus: Focus, scene: &Scene) -> String {
    let width = usize::from(cols.saturating_sub(1));
    let scale = format!("{zoom:.2}x");
    if width <= scale.len() {
        return scale[scale.len() - width..].to_owned();
    }
    if !scene.demo {
        return saved_footer(width, &scale, focus, scene);
    }
    let breadcrumb = focus.breadcrumb(scene);
    let short = breadcrumb.as_deref().unwrap_or("Enter focus");
    let tail = format!("q quit    {scale}");
    let tail = if short.len() + tail.len() < width {
        &tail
    } else {
        &scale
    };
    let limit = width - tail.len() - 1;
    let mut body = if breadcrumb.is_some() && short.len() + "Focus: ".len() + " Esc".len() <= limit
    {
        format!("Focus: {short}")
    } else {
        truncate(short, limit).to_owned()
    };
    let hint = match focus {
        Focus::None => "",
        Focus::Project(_) if scene.demo => "Enter task  Esc back",
        Focus::Task(_) if scene.demo => "Enter retarget  Esc back",
        _ => "Esc back",
    };
    if !hint.is_empty() {
        if body.len() + hint.len() < limit {
            body.push(' ');
            body.push_str(hint);
        } else if body.len() + 4 <= limit {
            body.push_str(" Esc");
        }
    }
    let open_hint = if focus != Focus::None || cols >= 112 {
        "o session"
    } else {
        ""
    };
    for control in [open_hint, "+/- zoom", "h/j/k/l pan"] {
        if !control.is_empty() && body.len() + control.len() < limit {
            body.push(' ');
            body.push_str(control);
        }
    }
    let footer = if body.is_empty() {
        tail.to_owned()
    } else {
        format!("{body} {tail}")
    };
    let legend = "not started  paused||  teal running  amber blocked";
    if legend.len() + footer.len() < width {
        format!("{legend} {footer}")
    } else {
        footer
    }
}

fn saved_footer(width: usize, scale: &str, focus: Focus, scene: &Scene) -> String {
    let mut controls = String::new();
    let remaining = width - scale.len();
    for key in [
        "p project",
        "n task",
        "d delete",
        "t territory",
        "Tab task",
        "m map",
        "o open",
        "Esc back",
        "q quit",
    ] {
        if controls.len() + key.len() + 2 < remaining {
            controls.push_str(key);
            controls.push_str("  ");
        }
    }
    let title = focus
        .project()
        .and_then(|i| scene.projects.get(i))
        .map(|p| p.title.as_str());
    if let Some(title) = title
        && let limit = remaining.saturating_sub(controls.len() + 3)
        && limit >= 4
    {
        format!("{}  {controls}{scale}", truncate(title, limit))
    } else {
        format!("{controls}{scale}")
    }
}

fn truncate(text: &str, width: usize) -> &str {
    let mut end = width.min(text.len());
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

struct Visible {
    slot: usize,
    active: Vec<Texture>,
}

impl Visible {
    fn image(&self, texture: Texture) -> u32 {
        match texture {
            Texture::Grid => GRIDS[self.slot],
            Texture::Patch => PATCHES[self.slot],
        }
    }

    fn remove_stale(&self, out: &mut impl Write, next: &Self) -> io::Result<()> {
        for (index, &texture) in self.active.iter().enumerate() {
            if self.slot != next.slot || next.active.get(index) != Some(&texture) {
                let image = self.image(texture);
                let id = index + 1;
                // Lowercase i removes the placement but keeps its texture.
                write!(out, "\x1b_Ga=d,d=i,i={image},p={id},q=2\x1b\\")?;
            }
        }
        Ok(())
    }
}

fn put(
    out: &mut impl Write,
    image: u32,
    id: usize,
    placement: Placement,
    z: i32,
) -> io::Result<()> {
    let [x, y, w, h] = placement.source;
    let [col, row, cols, rows] = placement.dest;
    write!(
        out,
        "\x1b[{};{}H\x1b_Ga=p,i={image},p={id},x={x},y={y},w={w},h={h},c={cols},r={rows},z={z},C=1,q=2\x1b\\",
        row + 1,
        col + 1,
    )
}

pub(super) fn transmit(
    out: &mut impl Write,
    id: u32,
    width: usize,
    height: usize,
    pixels: &[u8],
    palette: Palette,
) -> io::Result<()> {
    let mut png = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut png, width as u32, height as u32);
        encoder.set_color(png::ColorType::Indexed);
        encoder.set_depth(png::BitDepth::Eight);
        let (mut colors, mut alpha) = (Vec::with_capacity(768), Vec::with_capacity(256));
        for i in 0..=255 {
            let (rgb, opacity) = palette.rgba(i);
            colors.extend(rgb);
            alpha.push(opacity);
        }
        encoder.set_palette(colors);
        encoder.set_trns(alpha);
        encoder.set_compression(png::Compression::Fast);
        encoder.set_filter(png::Filter::NoFilter);
        let mut writer = encoder.write_header()?;
        writer.write_image_data(pixels)?;
        writer.finish()?;
    }
    // 3072 binary bytes encode to the protocol's 4096-character maximum.
    let mut encoded = [0; 4096];
    let mut chunks = png.chunks(3072).peekable();
    write!(out, "\x1b_Ga=t,t=d,f=100,i={id},q=2,")?;
    while let Some(chunk) = chunks.next() {
        let n = STANDARD
            .encode_slice(chunk, &mut encoded)
            .map_err(io::Error::other)?;
        let more = chunks.peek().is_some();
        write!(out, "m={};", u8::from(more))?;
        out.write_all(&encoded[..n])?;
        out.write_all(b"\x1b\\")?;
        if more {
            out.write_all(b"\x1b_G")?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn render(display: &mut Display, view: Viewport, camera: Camera) -> String {
        render_focused(display, view, camera, Focus::None)
    }

    fn render_focused(
        display: &mut Display,
        view: Viewport,
        camera: Camera,
        focus: Focus,
    ) -> String {
        let mut bytes = Vec::new();
        display
            .frame(&mut bytes, view, camera, [221; 3], 0, focus)
            .unwrap();
        String::from_utf8(bytes).unwrap()
    }

    #[test]
    fn crosshair_hits_the_containing_cell_at_each_sampled_camera() {
        let view = Viewport {
            rows: 32,
            cols: 100,
            width: 800,
            height: 496,
        };
        let display = Display::default();
        let camera = |q: f64, r: f64| Camera {
            x: 1.5 * q,
            y: (r + q / 2.0) * 3.0_f64.sqrt(),
            ..Camera::default()
        };
        let at = |q, r| {
            display
                .hit(view, camera(q, r))
                .unwrap()
                .and_then(|cell| display.scene.task_at(cell))
        };
        let first = Focus::None.enter(at(0.0, 0.0));
        assert_eq!(first, Focus::Project(0));
        let selected = first.enter(at(1.0, 0.0));
        assert_eq!(at(3.0, -1.0), None);
        assert_eq!(
            selected,
            Focus::Task(focus::Task {
                project: 0,
                ordinal: 1
            }),
        );
        let tiny = Viewport {
            rows: 2,
            cols: 2,
            width: 4,
            height: 4,
        };
        let sheet = Sheet::new(view.pixels(), view.cells()).unwrap();
        assert_eq!(
            focus::crosshair_cell(tiny, &sheet.frame(camera(0.0, 0.0))),
            None
        );
    }

    #[test]
    fn hot_task_focus_keeps_tiles_and_dims_other_tasks_without_ticks() {
        fn map_commands(frame: &str) -> Vec<&str> {
            frame
                .split("\x1b_Ga=p,i=")
                .skip(1)
                .filter(|command| command.starts_with("370291,") || command.starts_with("370294,"))
                .map(|command| command.split_once("\x1b\\").unwrap().0)
                .collect()
        }
        let view = Viewport {
            rows: 32,
            cols: 100,
            width: 800,
            height: 496,
        };
        let camera = Camera {
            zoom: 12.0,
            ..Camera::default()
        };
        let mut display = Display::default();
        let plain = render(&mut display, view, camera);
        let project = render_focused(&mut display, view, camera, Focus::Project(0));
        let focus = Focus::Task(focus::Task {
            project: 0,
            ordinal: 0,
        });
        let selected = render_focused(&mut display, view, camera, focus);
        assert_eq!(map_commands(&plain), map_commands(&selected));
        assert!(!plain.contains("i=370301,") && !project.contains("i=370301,"));
        assert!(!selected.contains("i=370301,"));
        assert!(selected.contains("a=p,i=370297,p=2,x=240,y=84,w=120,h=84,"));
        assert!(selected.contains("a=p,i=370299,p=8,x=84,y=264,"));
        assert!(selected.contains("a=d,d=i,i=370296,p=2,"));
        assert!(selected.contains("Focus: Atlas / PLAN ROUTE") && !selected.contains("_Ga=t"));
        let compact = Viewport {
            rows: 25,
            cols: 40,
            width: 320,
            height: 384,
        };
        let resized = render_focused(&mut display, compact, camera, focus);
        assert!(resized.contains("Atlas / PLAN ROUTE") && resized.contains("Esc"));
        assert!(!resized.contains("i=370301,"));
        assert!(!resized.contains("a=t,t=d,f=100,i=370297,"));
        assert!(!resized.contains("a=t,t=d,f=100,i=370299,"));
        let warm = render_focused(&mut display, view, camera, focus);
        assert!(warm.contains("Focus: Atlas / PLAN ROUTE") && !warm.contains("_Ga=t"));
        let cleared = render(&mut display, view, camera);
        assert!(!cleared.contains("i=370301,") && !cleared.contains("_Ga=t"));
        assert!(cleared.contains("a=p,i=370297,p=2,x=240,y=0,w=120,h=84,"));
        assert!(cleared.contains("a=p,i=370296,p=2,"));
    }

    #[test]
    fn changing_text_face_only_reloads_the_shared_text_inside_the_swap() {
        let ordinary = Viewport {
            rows: 32,
            cols: 100,
            width: 800,
            height: 496,
        };
        let tall = Viewport {
            width: 1200,
            height: 744,
            ..ordinary
        };
        let camera = Camera {
            zoom: 12.0,
            ..Camera::default()
        };
        let mut display = Display::default();
        let first = render(&mut display, ordinary, camera);
        assert!(first.contains("a=t,t=d,f=100,i=370297,"));
        assert!(first.contains("a=t,t=d,f=100,i=370299,"));
        for view in [tall, ordinary] {
            let resized = render(&mut display, view, camera);
            assert!(!resized.contains("a=t,t=d,f=100,i=370297,"));
            assert!(!resized.contains("a=d,d=I,i=370297,"));
            let (before, sync) = resized.split_once("\x1b[?2026h").unwrap();
            assert!(!before.contains("i=370299,"));
            let (_, replaced) = sync.split_once("_Ga=d,d=I,i=370299,").unwrap();
            let (_, after_upload) = replaced.split_once("_Ga=t,t=d,f=100,i=370299,").unwrap();
            assert!(after_upload.contains("_Ga=p,i=370299,p=1,"));
            assert!(sync.ends_with("\x1b[?2026l"));
        }
    }

    #[test]
    fn overview_focus_dims_only_other_labels_and_compact_footer_keeps_focus_and_zoom() {
        let view = Viewport {
            rows: 32,
            cols: 100,
            width: 800,
            height: 496,
        };
        let mut display = Display::default();
        let _ = render(&mut display, view, Camera::default());
        let focused = render_focused(&mut display, view, Camera::default(), Focus::Project(0));
        assert!(focused.contains("\x1b[2mCairn\x1b[22m"));
        assert!(!focused.contains("\x1b[2mAtlas"));
        let state = Focus::Task(focus::Task {
            project: 0,
            ordinal: 0,
        });
        let compact = footer(40, 1.0, state);
        assert!(compact.contains("Atlas / PLAN ROUTE") && compact.contains("Esc"));
        assert!(compact.ends_with("1.00x") && compact.len() < 40);
    }

    fn crop(frame: &str) -> [usize; 4] {
        let (_, placement) = frame.split_once("_Ga=p,i=370291,p=1,").unwrap();
        let mut fields = placement.split(',');
        ["x=", "y=", "w=", "h="].map(|name| {
            fields
                .next()
                .unwrap()
                .strip_prefix(name)
                .unwrap()
                .parse()
                .unwrap()
        })
    }

    #[test]
    fn pan_and_zoom_replace_the_grid_placement_and_keep_the_crosshair() {
        let view = Viewport {
            rows: 24,
            cols: 80,
            width: 640,
            height: 368,
        };
        let mut display = Display::default();
        let mut camera = Camera {
            x: 1000.0,
            ..Camera::default()
        };
        let initial = render(&mut display, view, camera);
        assert!(initial.contains("_Ga=t,t=d,f=100,i=370291,"));
        assert!(initial.contains("\x1b[12;40H\x1b_Ga=p,i=370292,p=1,X=4,Y=4,"));
        let [x, y, w, h] = crop(&initial);

        camera.pan(1.0, 0.0);
        let panned = render(&mut display, view, camera);
        let [pan_x, pan_y, pan_w, pan_h] = crop(&panned);
        assert_ne!(pan_x, x);
        assert_eq!([pan_y, pan_w, pan_h], [y, w, h]);

        camera.zoom += 1.0;
        let zoomed = render(&mut display, view, camera);
        let [_, _, zoom_w, zoom_h] = crop(&zoomed);
        assert!(zoom_w < w && zoom_h < h);
        for frame in [&panned, &zoomed] {
            assert!(frame.starts_with("\x1b[?2026h") && frame.ends_with("\x1b[?2026l"));
            assert!(!frame.contains("_Ga=t"));
            assert!(!frame.contains("i=370292"));
        }
        camera.zoom -= 1.0;
        camera.pan(-1.0, 0.0);
        assert_eq!(crop(&render(&mut display, view, camera)), [x, y, w, h]);

        let resized = Viewport {
            rows: 33,
            cols: 101,
            width: 1010,
            height: 640,
        };
        let frame = render(&mut display, resized, camera);
        assert!(frame.contains("\x1b[16;51H\x1b_Ga=p,i=370292,p=1,X=1,Y=16,"));
    }

    #[test]
    fn project_name_moves_with_its_cell_and_clears_when_offscreen() {
        let view = Viewport {
            rows: 32,
            cols: 100,
            width: 800,
            height: 496,
        };
        let mut display = Display::default();
        let mut camera = Camera::default();
        assert!(render(&mut display, view, camera).contains("Atlas"));
        let original = display.labels[0].clone().unwrap();
        camera.pan(1.0, 0.0);
        let next = render(&mut display, view, camera);
        let moved = display.labels[0].clone().unwrap();
        assert!(moved.col < original.col);
        assert!(next.contains(&format!("\x1b[{};{}H\x1b[5X", original.row, original.col)));
        camera.x = 1000.0;
        let outside = render(&mut display, view, camera);
        assert!(display.labels[0].is_none());
        assert!(!outside.contains("Atlas") && !outside.contains("_Ga=t"));
        camera = Camera {
            zoom: -12.0,
            ..Camera::default()
        };
        render(&mut display, view, camera);
        assert!(
            display.labels[0].is_none(),
            "whole name must fit inside the island"
        );
    }

    #[test]
    fn multiple_visible_labels_are_erased_on_pan_and_restored_without_uploads() {
        let view = Viewport {
            rows: 66,
            cols: 234,
            width: 1872,
            height: 1040,
        };
        let mut display = Display::default();
        let start = render(&mut display, view, Camera::default());
        let labels = display.labels.clone();
        for territory in &TERRITORIES[..5] {
            assert!(start.contains(territory.name), "missing {}", territory.name);
        }
        assert!(start.contains("Bay") && !start.contains("Aster"));
        let panned = render(
            &mut display,
            view,
            Camera {
                x: 1000.0,
                ..Camera::default()
            },
        );
        assert!(display.labels.iter().all(Option::is_none));
        assert!(panned.contains("a=d,d=i,i=370294,"));
        for old in labels.iter().flatten() {
            assert!(panned.contains(&format!(
                "\x1b[{};{}H\x1b[{}X",
                old.row,
                old.col,
                old.text.len()
            )));
        }
        let restored = render(&mut display, view, Camera::default());
        assert!(!restored.contains("_Ga=t"));
        assert!(display.labels == labels);
        for label in labels.iter().flatten() {
            assert!(restored.contains(&label.text));
        }
    }

    #[test]
    fn full_island_keeps_its_name_across_pan_positions_and_font_sizes() {
        for (cell_w, cell_h) in [(8, 16), (9, 18)] {
            let view = Viewport {
                rows: 32,
                cols: 100,
                width: 100 * cell_w,
                height: 31 * cell_h,
            };
            let sheet = Sheet::new(view.pixels(), view.cells()).unwrap();
            for j in -8..=8 {
                for i in -12..=12 {
                    let camera = Camera {
                        x: f64::from(i) / 2.0,
                        y: f64::from(j) / 2.0,
                        ..Camera::default()
                    };
                    let label =
                        Label::project(view, &sheet.frame(camera), 0).unwrap_or_else(|| {
                            panic!("lost name after pan ({i}, {j}) at {cell_w}x{cell_h}")
                        });
                    assert_eq!(label.text, TERRITORIES[0].name);
                }
            }
        }
        let large = Viewport {
            rows: 32,
            cols: 100,
            width: 1200,
            height: 744,
        };
        let sheet = Sheet::new(large.pixels(), large.cells()).unwrap();
        // At 2x a 12x24 font has more than enough room throughout a pan.
        for i in 0..=12 {
            let camera = Camera {
                x: f64::from(i) / 4.0,
                zoom: 8.0,
                ..Camera::default()
            };
            assert!(Label::project(large, &sheet.frame(camera), 0).is_some());
        }
    }

    #[test]
    fn one_cell_bay_fits_its_name_at_normal_zoom() {
        let view = Viewport {
            rows: 32,
            cols: 100,
            width: 800,
            height: 496,
        };
        let sheet = Sheet::new(view.pixels(), view.cells()).unwrap();
        let camera = Camera {
            x: -27.0,
            y: -1.5,
            ..Camera::default()
        };
        let index = TERRITORIES.iter().position(|t| t.name == "Bay").unwrap();
        assert_eq!(
            Label::project(view, &sheet.frame(camera), index).map(|label| label.text),
            Some("Bay".to_owned()),
        );
    }

    #[test]
    fn a_stationary_pulse_updates_only_visible_running_marks() {
        let view = Viewport {
            rows: 32,
            cols: 100,
            width: 800,
            height: 496,
        };
        let mut display = Display::default();
        let initial = render(&mut display, view, Camera::default());
        assert!(initial.contains("not started  paused||  teal running  amber blocked"));
        assert!(initial.contains("a=t,t=d,f=100,i=370296,"));
        assert_eq!(initial.matches("a=p,i=370296,").count(), 3);
        let mut tick = Vec::new();
        display.pulse.tick(&mut tick, 3).unwrap();
        let tick = String::from_utf8(tick).unwrap();
        assert_eq!(tick.matches("a=p,i=370296,").count(), 3);
        assert_eq!(tick.matches("x=21,y=0,w=7,h=7").count(), 3);
        for other in ["_Ga=t", "i=370291", "i=370294", "Atlas", "q quit"] {
            assert!(!tick.contains(other), "unexpected idle update {other}");
        }
        let away = render(
            &mut display,
            view,
            Camera {
                x: 1000.0,
                ..Camera::default()
            },
        );
        assert_eq!(away.matches("a=d,d=i,i=370296,").count(), 3);
        let mut hidden = Vec::new();
        display.pulse.tick(&mut hidden, 4).unwrap();
        assert!(hidden.is_empty());
        let returned = render(&mut display, view, Camera::default());
        assert!(!returned.contains("a=t,t=d,f=100,i=370296,"));
        assert_eq!(returned.matches("a=p,i=370296,").count(), 3);
    }

    #[test]
    fn detail_uses_fixed_native_text_and_graphs_with_a_running_node_halo() {
        fn anchor(frame: &str, image: usize, id: usize) -> [i32; 2] {
            let prefix = format!("\x1b_Ga=p,i={image},p={id},");
            let (before, after) = frame.split_once(&prefix).unwrap();
            let cup = before.rsplit_once("\x1b[").unwrap().1.trim_end_matches('H');
            let (row, col) = cup.split_once(';').unwrap();
            let field = |name: &str| -> i32 {
                after
                    .split_once(name)
                    .unwrap()
                    .1
                    .split_once(',')
                    .unwrap()
                    .0
                    .parse()
                    .unwrap()
            };
            [
                (col.parse::<i32>().unwrap() - 1) * 8 + field(",X="),
                (row.parse::<i32>().unwrap() - 1) * 16 + field(",Y="),
            ]
        }
        let view = Viewport {
            rows: 32,
            cols: 100,
            width: 800,
            height: 496,
        };
        let mut display = Display::default();
        let overview = render(&mut display, view, Camera::default());
        assert!(overview.contains("Atlas"));
        assert_eq!(overview.matches("a=p,i=370296,").count(), 3);
        let mut first_offsets = None;
        for zoom in [12.0, 19.99, 20.0, 27.99, 28.0] {
            let detail = render(
                &mut display,
                view,
                Camera {
                    zoom,
                    ..Camera::default()
                },
            );
            assert!(!detail.contains("_Ga=t") && !detail.contains("Atlas"));
            assert!(detail.contains("a=p,i=370297,p=1,x=480,y=0,w=120,h=84,"));
            for id in 1..=6 {
                assert!(
                    detail.contains(&format!("a=p,i=370299,p={id},")),
                    "text {id} at zoom {zoom}"
                );
            }
            let [gx, gy] = anchor(&detail, 370297, 1);
            let offsets = std::array::from_fn::<_, 6, _>(|i| {
                let [x, y] = anchor(&detail, 370299, i + 1);
                [x - gx, y - gy]
            });
            assert_eq!(offsets, *first_offsets.get_or_insert(offsets));
            for image in [370297, 370299] {
                for sprite in detail.split(&format!("_Ga=p,i={image},")).skip(1) {
                    let command = sprite.split_once("\x1b\\").unwrap().0;
                    assert!(!command.contains(",c=") && !command.contains(",r="));
                }
            }
        }
        let mut pulse = Vec::new();
        display.pulse.tick(&mut pulse, 3).unwrap();
        let pulse = String::from_utf8(pulse).unwrap();
        assert_eq!(pulse.matches("a=p,i=370296,").count(), 1);
        assert!(pulse.contains("a=p,i=370296,p=1,x=123,y=7,w=41,h=41,"));
        assert!(pulse.contains("z=-2") && !pulse.contains("_Ga=t") && !pulse.contains("i=370299"));
        let away = render(
            &mut display,
            view,
            Camera {
                x: 1000.0,
                zoom: 28.0,
                ..Camera::default()
            },
        );
        for image in [370296, 370297, 370299] {
            assert!(away.contains(&format!("a=d,d=i,i={image},p=1,")));
            assert!(!away.contains(&format!("a=p,i={image},")));
        }
        let mut quiet = Vec::new();
        display.pulse.tick(&mut quiet, 5).unwrap();
        assert!(quiet.is_empty());
        let returned = render(&mut display, view, Camera::default());
        assert!(!returned.contains("_Ga=t"));
        assert!(returned.contains("Atlas") && returned.contains("w=7,h=7"));
    }

    #[test]
    fn fractional_zoom_uses_placements_across_the_full_range() {
        let view = Viewport {
            rows: 12,
            cols: 32,
            width: 256,
            height: 176,
        };
        let mut display = Display::default();
        let mut draw = |zoom| {
            render(
                &mut display,
                view,
                Camera {
                    zoom,
                    ..Camera::default()
                },
            )
        };
        let start = crop(&draw(0.0));
        let halfway = crop(&draw(0.5));
        let end = crop(&draw(1.0));
        assert!(start[2] > halfway[2] && halfway[2] > end[2]);
        for tick in (-24..=56).chain((-24..=56).rev()) {
            let frame = draw(f64::from(tick) / 2.0);
            assert!(frame.contains("_Ga=p,i=370291,") || frame.contains("_Ga=p,i=370294,"));
            assert!(!frame.contains("_Ga=t"));
        }
    }

    #[test]
    fn view_resize_finishes_upload_before_replacing_visible_sheet() {
        let view = Viewport {
            rows: 12,
            cols: 32,
            width: 256,
            height: 176,
        };
        let mut display = Display::default();
        let mut draw = |view| render(&mut display, view, Camera::default());
        draw(view);
        let resized = Viewport {
            cols: 34,
            width: 272,
            ..view
        };
        let frame = draw(resized);
        let (upload, swap) = frame.split_once("\x1b[?2026h").unwrap();
        assert!(upload.starts_with("\x1b_Ga=t,t=d,f=100,i=370293,"));
        assert!(upload.contains("m=0;") && upload.ends_with("\x1b\\"));
        assert!(!upload.contains("_Ga=d") && !upload.contains("_Ga=p"));
        assert!(swap.contains("\x1b[1;1H\x1b_Ga=p,i=370293,p=1,"));
        assert!(swap.contains("\x1b_Ga=d,d=i,i=370291,p=1,q=2\x1b\\"));
        assert!(swap.ends_with("\x1b[?2026l"));
        assert!(!draw(view).contains("_Ga=t"));
    }

    #[test]
    fn third_cold_view_reclaims_only_the_inactive_images_before_upload() {
        let mut display = Display::default();
        let mut draw = |cols| {
            let view = Viewport {
                rows: 12,
                cols,
                width: u32::from(cols) * 8,
                height: 176,
            };
            render(&mut display, view, Camera::default())
        };
        for (cols, grid, patch) in [(32, 370291, 370294), (34, 370293, 370295)] {
            let fill = draw(cols);
            assert!(fill.contains(&format!("_Ga=t,t=d,f=100,i={grid},")));
            assert!(fill.contains(&format!("_Ga=t,t=d,f=100,i={patch},")));
            assert!(!fill.contains("a=d,d=I"));
        }
        let warm = draw(32);
        assert!(!warm.contains("_Ga=t") && !warm.contains("a=d,d=I"));
        let cold = draw(36);
        assert!(cold.starts_with(concat!(
            "\x1b_Ga=d,d=I,i=370293,q=2\x1b\\",
            "\x1b_Ga=d,d=I,i=370295,q=2\x1b\\",
            "\x1b_Ga=t,t=d,f=100,i=370293,"
        )));
        assert_eq!(cold.matches("a=d,d=I").count(), 2);
        assert!(cold.contains("_Ga=t,t=d,f=100,i=370295,"));
    }

    #[test]
    fn growing_view_erases_old_footer_before_writing_the_map_label() {
        let view = Viewport {
            rows: 20,
            cols: 32,
            width: 256,
            height: 304,
        };
        let mut display = Display::default();
        render(&mut display, view, Camera::default());
        let taller = Viewport {
            rows: 40,
            height: 624,
            ..view
        };
        let frame = render(&mut display, taller, Camera::default());
        let (_, update) = frame.split_once("\x1b[?2026h").unwrap();
        let (_, after_erase) = update.split_once("\x1b[20;1H\x1b[2K").unwrap();
        let (_, after_label) = after_erase.split_once("Atlas").unwrap();
        assert!(after_label.contains("\x1b[40;1H\x1b[2K"));
        assert!(after_label.ends_with("\x1b[?2026l"));
    }
}
