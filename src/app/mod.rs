//! The native Surveyor window and its map panels.

mod activity;
mod map;

use anyhow::{Result, bail};
use eframe::egui::{
    self, Align2, Color32, Context as UiContext, Frame, Key, Modifiers, RichText, Ui,
};

use self::map::{Camera, World};
use crate::core::layout::HexCell;

const TITLE: &str = "Menda • Surveyor";
const MUTED: Color32 = Color32::from_rgb(155, 174, 165);

pub(super) fn run(args: impl IntoIterator<Item = String>) -> Result<()> {
    const USAGE: &str = "Usage: menda-desktop --demo | --demo-large";
    let args: Vec<_> = args.into_iter().collect();
    let world = match args.as_slice() {
        [arg] if arg == "-h" || arg == "--help" => {
            println!("{USAGE}");
            return Ok(());
        }
        [arg] if arg == "--demo-large" => {
            let seed = u128::from_be_bytes(*uuid::Uuid::new_v4().as_bytes()) as u64;
            World::demo_large(std::env::current_dir()?, seed)
        }
        [arg] if arg == "--demo" => World::demo(std::env::current_dir()?),
        _ => bail!("{USAGE}"),
    };
    eframe::run_native(
        TITLE,
        eframe::NativeOptions {
            viewport: egui::ViewportBuilder::default()
                .with_inner_size([1280.0, 825.0])
                .with_min_inner_size([700.0, 520.0]),
            renderer: eframe::Renderer::Wgpu,
            ..Default::default()
        },
        Box::new(move |cc| {
            cc.egui_ctx.set_visuals(egui::Visuals::dark());
            Ok(Box::new(App::new(world)))
        }),
    )
    .map_err(|error| anyhow::anyhow!("opening the native map: {error}"))
}

struct App {
    world: World,
    camera: Camera,
    selected: Option<HexCell>,
}

impl App {
    fn new(world: World) -> Self {
        Self {
            camera: Camera::new(&world),
            world,
            selected: None,
        }
    }

    fn selection_card(&self, ui: &mut Ui, cell: HexCell) {
        let tile = self.world.tiles.get(&cell);
        let owner = tile
            .map(|tile| tile.project)
            .or_else(|| self.world.reserves.get(&cell).copied());
        let Some(owner) = owner else {
            ui.heading("Empty hex");
            ui.label(format!("{}, {}", cell.0, cell.1));
            return;
        };
        let project = &self.world.projects[owner];
        let Some(index) = tile.and_then(|tile| tile.task) else {
            ui.heading(&project.name);
            ui.label(if tile.is_some() {
                "Project hex"
            } else {
                "Reserved hex"
            });
            return;
        };
        let task = &self.world.tasks[index];
        ui.label(
            RichText::new(project.name.to_uppercase())
                .color(Color32::WHITE)
                .strong(),
        );
        ui.heading(&task.title);
        ui.label(
            RichText::new(task.activity.kind.label()).color(map::status_color(task.activity.kind)),
        );
        if let Some(detail) = &task.activity.detail {
            ui.label(detail);
        }
        if !task.objective.is_empty() {
            ui.label(&task.objective);
        }
        if let Some(name) = task.workspace.file_name() {
            ui.label(
                RichText::new(name.to_string_lossy())
                    .small()
                    .monospace()
                    .color(MUTED),
            )
            .on_hover_text(task.workspace.display().to_string());
        }
    }

    fn draw(&mut self, ctx: &UiContext) {
        if ctx.input_mut(|input| input.consume_key(Modifiers::NONE, Key::Escape)) {
            self.selected = None;
        }
        let animation_time = Some(ctx.input(|input| input.time));
        egui::CentralPanel::default()
            .frame(Frame::NONE)
            .show(ctx, |ui| {
                let clicked = self
                    .camera
                    .show(ui, &self.world, self.selected, animation_time);
                if let Some(cell) = clicked
                    && self.selected != Some(cell)
                {
                    self.selected = Some(cell);
                    ui.ctx().request_repaint();
                }
            });
        let Some(cell) = self.selected else { return };
        egui::Area::new(egui::Id::new("task-command"))
            .anchor(Align2::RIGHT_BOTTOM, [-18.0, -18.0])
            .order(egui::Order::Foreground)
            .movable(false)
            .show(ctx, |ui| {
                Frame::new()
                    .fill(Color32::BLACK)
                    .corner_radius(4)
                    .inner_margin(14)
                    .stroke((1.0, Color32::from_gray(52)))
                    .shadow(egui::Shadow {
                        offset: [0, 5],
                        blur: 20,
                        spread: 2,
                        color: Color32::from_black_alpha(130),
                    })
                    .show(ui, |ui| {
                        ui.set_width(322.0);
                        self.selection_card(ui, cell);
                    });
            });
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &UiContext, _: &mut eframe::Frame) {
        self.draw(ctx);
    }
}

#[cfg(test)]
mod tests;
