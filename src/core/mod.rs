//! Domain records without UI or storage dependencies.
pub(crate) mod checkout;
pub(crate) mod execution;
pub(crate) mod layout;
pub(crate) mod models;
pub(crate) mod settings;
pub(crate) mod status;
pub(crate) mod task_output;
pub(crate) mod task_plan;
pub(crate) mod task_report;
#[cfg(any(feature = "desktop", test))]
pub(crate) mod task_title;
pub(crate) mod workspace;
