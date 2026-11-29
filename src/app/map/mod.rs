//! Shared scene data, drawing, and interaction for the desktop map.

mod canvas;
mod scene;
mod view;

pub use crate::core::layout::{HexCell, neighbors};

pub(super) use scene::World;
pub use scene::{SceneTask, SceneTerritory, Status};
pub use view::{Map, run_window};
pub(super) use view::{Selection, selection_panel};
