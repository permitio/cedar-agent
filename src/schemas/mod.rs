//! The bodies of requests and answers, and how they are read and decided.
/// Which resources a principal may act on.
pub mod allowed_resources;
/// Whether a request is allowed.
pub mod authorization;
/// Entities, as they were submitted.
pub mod data;
/// Links of policy templates.
pub mod links;
mod nesting;
pub(crate) mod numbers;
/// Whether a request with unknown parts is allowed.
pub mod partial;
/// Policies and templates, as Cedar text.
pub mod policies;
/// The schema, in its JSON form.
pub mod schema;
