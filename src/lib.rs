//! In-memory policy, schema and entity stores for Cedar Agent.
pub mod schemas;
mod services;

pub use services::{data, policies, schema, DataStore, PolicyStore, SchemaStore};
