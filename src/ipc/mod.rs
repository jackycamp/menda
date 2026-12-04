//! Versioned, bounded newline-delimited JSON transport.

pub(crate) mod client;
pub(crate) mod framing;
pub(crate) mod mailbox;
pub(crate) mod protocol;

pub(crate) use client::{command, data_directory};
#[cfg(any(feature = "desktop", test))]
pub(crate) use framing::{read_frame, write_response};
pub use protocol::VERSION;
#[cfg(any(feature = "desktop", test))]
pub(crate) use protocol::{Change, Cursor, Event, Project, Todo, TodoDraft};
pub(crate) use protocol::{Fault, Operation, Request, Response, ResponseBody};
