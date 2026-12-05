//! Shared scene data, drawing, and interaction for the desktop map.

mod canvas;
pub(super) mod geometry;
mod scene;
mod view;

pub use crate::core::layout::{HexCell, neighbors};

pub use super::window::run_window;
pub(super) use scene::World;
pub use scene::{SceneTask, SceneTerritory, Status};
pub use view::Map;
pub(super) use view::Selection;
