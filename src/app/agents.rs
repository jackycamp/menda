//! Provider setup and session reports for the desktop.

mod hooks;
mod instructions;
mod reporting;
mod session;

pub(super) use reporting::{ReportDrain, ReportTicket};
pub(super) use session::InteractiveSession;
