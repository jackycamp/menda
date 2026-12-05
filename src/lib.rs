//! Entry points for the Menda desktop and its command-line clients.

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
