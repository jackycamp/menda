//! Open the small map with `cargo run --example map_demo`.
//! Open the large map with `cargo run --example map_demo -- --large`.

mod scenes;

use std::ffi::OsString;

use anyhow::{Result, bail};
use eframe::egui::{Context, Key, Modifiers};
use menda::map::{Map, run_window};

fn main() -> Result<()> {
    let size = parse_size(std::env::args_os().skip(1))?;
    let workspace = std::env::current_dir()?;
    let territories = match size {
        Size::Small => scenes::small(&workspace),
        Size::Large => {
            let seed = u128::from_be_bytes(*uuid::Uuid::new_v4().as_bytes()) as u64;
            scenes::large(&workspace, seed)
        }
    };
    let map = Map::new(territories)?;
    run_window(Box::new(|_| Ok(Box::new(Demonstration { map }))))
}

#[derive(Debug, PartialEq, Eq)]
enum Size {
    Small,
    Large,
}

fn parse_size(mut args: impl Iterator<Item = OsString>) -> Result<Size> {
    match (args.next(), args.next()) {
        (None, None) => Ok(Size::Small),
        (Some(flag), None) if flag == "--large" => Ok(Size::Large),
        _ => bail!("usage: cargo run --example map_demo [-- --large]"),
    }
}

struct Demonstration {
    map: Map,
}

impl eframe::App for Demonstration {
    fn update(&mut self, ctx: &Context, _: &mut eframe::Frame) {
        if ctx.input_mut(|input| input.consume_key(Modifiers::NONE, Key::Escape)) {
            self.map.select(ctx, None);
        }
        if let Some(cell) = self.map.draw(ctx, Some(ctx.input(|input| input.time))) {
            self.map.select(ctx, Some(cell));
        }
        self.map.show_details(ctx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_only_the_optional_large_flag() {
        let parse = |values: &[&str]| parse_size(values.iter().copied().map(OsString::from));
        assert_eq!(parse(&[]).expect("empty args"), Size::Small);
        assert_eq!(parse(&["--large"]).expect("large flag"), Size::Large);
        assert!(parse(&["--large", "extra"]).is_err());
        assert!(parse(&["--unknown"]).is_err());
    }
}
