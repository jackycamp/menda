//! Module list + the public API: `pub use commands::run;`, `pub mod ui;` (only `ui::map` is pub
//! inside), `pub use ipc::VERSION as PROTOCOL_VERSION;`.

mod app_data;
mod commands;
mod config;
mod core;
mod daemon;
mod db;
mod ipc;
pub mod ui;

pub use commands::run;
pub use ipc::VERSION as PROTOCOL_VERSION;
