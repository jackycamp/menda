//! Versioned, bounded newline-delimited JSON transport.

pub(crate) mod client;
pub(crate) mod framing;
pub(crate) mod mailbox;
pub(crate) mod protocol;

pub(crate) use client::{command, data_directory};
pub(crate) use framing::{read_frame, write_response};
pub use protocol::VERSION;
pub(crate) use protocol::{
    Change, Cursor, Event, Fault, Operation, Project, Request, Response, ResponseBody, Todo,
    TodoDraft,
};
