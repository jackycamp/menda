//! Versioned, bounded newline-delimited JSON transport.

pub(super) mod client;
pub(super) mod framing;
pub(super) mod protocol;
mod v13;

pub(super) use client::command;
pub(super) use framing::{read_frame, write_response};
pub use protocol::VERSION;
pub(super) use protocol::{Change, Cursor, Event, Project, Task, TaskDraft};
pub(super) use protocol::{Fault, Operation, Request, Response, ResponseBody};
