//! Entry points for the Menda desktop and its command-line clients.

mod app;
mod app_data;
mod commands;
mod config;
mod core;
mod db;
mod ipc;
mod service;

pub use app::map;
pub use commands::run;
pub use ipc::VERSION as PROTOCOL_VERSION;
