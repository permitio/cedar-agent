//! The in-memory state of Cedar Agent: a schema, policies and entities.
//!
//! The binary of this package serves the state over HTTP. As a library, a [`Store`] holds the
//! state, and a [`Snapshot`] of it answers requests:
//!
//! ```
//! use cedar_agent::schemas::authorization::AuthorizationCall;
//! use cedar_agent::schemas::policies::Policy;
//! use cedar_agent::Store;
//! use rocket::serde::json::{serde_json::json, serde_json::to_value};
//!
//! # #[tokio::main(flavor = "current_thread")]
//! # async fn main() -> Result<(), Box<dyn std::error::Error>> {
//! let store = Store::new();
//! store
//!     .put_policy(Policy {
//!         id: "readers".to_owned(),
//!         content: r#"permit(principal, action == Action::"read", resource);"#.to_owned(),
//!     })
//!     .await?;
//! let call = AuthorizationCall {
//!     principal: Some(r#"User::"alice""#.to_owned()),
//!     action: Some(r#"Action::"read""#.to_owned()),
//!     resource: Some(r#"Document::"plan""#.to_owned()),
//!     context: None,
//!     entities: None,
//!     additional_entities: None,
//! };
//! let answer = to_value(call.decide(&store.snapshot())?)?;
//! assert_eq!(answer["decision"], json!("Allow"));
//! # Ok(())
//! # }
//! ```
//!
//! Give the threads that work on policies from outside a stack of [`parsing::THREAD_STACK_SIZE`],
//! as the binary does.
pub mod files;
pub mod parsing;
pub mod schemas;
pub mod store;

pub use store::{Snapshot, Store};
