//! Shared window setup for the two examples.

use std::path::Path;

use anyhow::{Result, ensure};
use eframe::egui::{Context, Key, Modifiers};
use menda::ui::map::{Map, SceneTerritory, run_window};

pub(super) fn run(build_scene: impl FnOnce(&Path) -> Vec<SceneTerritory>) -> Result<()> {
    ensure!(
        std::env::args_os().nth(1).is_none(),
        "this example does not accept arguments"
    );
    let workspace = std::env::current_dir()?;
    let map = Map::new(build_scene(&workspace))?;
    run_window(Box::new(|_| Ok(Box::new(Demonstration { map }))))
}

struct Demonstration {
    map: Map,
}

impl eframe::App for Demonstration {
    fn update(&mut self, ctx: &Context, _: &mut eframe::Frame) {
        if ctx.input_mut(|input| input.consume_key(Modifiers::NONE, Key::Escape)) {
            self.map.select(ctx, None);
        }
        if !ctx.wants_keyboard_input() {
            self.map.handle_keys(ctx);
        }
        if let Some(cell) = self.map.draw(ctx, Some(ctx.input(|input| input.time))) {
            self.map.select(ctx, Some(cell));
        }
        self.map.show_details(ctx);
    }
}
