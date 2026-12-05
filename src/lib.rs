//! Entry points for the Menda desktop and its command-line clients.

mod app;
pub use app::map;
mod commands;
pub use commands::run;
mod config;
mod core;
mod ipc;
mod service;
pub use ipc::VERSION as PROTOCOL_VERSION;
mod db;
mod paths;
