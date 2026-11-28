//! Domain data and the fixed implement-review workflow; no UI or storage dependencies.
pub(crate) mod checkout;
pub(crate) mod exec;
pub(crate) mod execution;
pub(crate) mod layout;
pub(crate) mod models;
pub(crate) mod outcomes;
pub(crate) mod preview;
pub(crate) mod provider;
pub(crate) mod settings;
pub(crate) mod snapshot;
pub(crate) mod status;
#[cfg(test)]
mod tests;
pub(crate) mod workflow;
pub(crate) mod workspace;
