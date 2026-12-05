//! Versioned, bounded newline-delimited JSON transport.

pub(crate) mod client;
pub(crate) mod framing;
pub(crate) mod protocol;
mod v13;

pub(crate) use client::command;
pub(crate) use framing::{read_frame, write_response};
pub use protocol::VERSION;
pub(crate) use protocol::{Change, Cursor, Event, Project, Task, TaskDraft};
pub(crate) use protocol::{Fault, Operation, Request, Response, ResponseBody};
