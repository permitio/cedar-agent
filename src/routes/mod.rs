use revolt_rocket_okapi::openapi;
use rocket::get;
use tracing::error;

use crate::errors::response::{AgentError, UNEXPECTED};
use crate::store::{InvalidInput, StoreError};

pub mod authorization;
pub mod data;
pub mod links;
pub mod partial;
pub mod policies;
pub mod schema;
mod schema_body;

/// Answer `ok` while the agent runs. Needs no token.
#[openapi]
#[get("/")]
pub fn health() -> &'static str {
    "ok"
}

impl From<InvalidInput> for AgentError {
    fn from(error: InvalidInput) -> Self {
        Self::bad_request(error)
    }
}

impl From<StoreError> for AgentError {
    fn from(error: StoreError) -> Self {
        let policy = "policy";
        let link = "link";
        match error {
            StoreError::PolicyNotFound(id) => Self::NotFound { object: policy, id },
            StoreError::PolicyExists(id) => Self::Duplicate { object: policy, id },
            StoreError::LinkNotFound(id) => Self::NotFound { object: link, id },
            StoreError::LinkExists(id) => Self::Duplicate { object: link, id },
            StoreError::EntityNotFound(uid) => Self::NotFound {
                object: "entity",
                id: uid.to_string(),
            },
            StoreError::Invalid(error) => error.into(),
            StoreError::Interrupted(error) => {
                error!("A request did not finish: {error}");
                Self::Internal {
                    reason: UNEXPECTED.to_owned(),
                }
            }
            error @ StoreError::OutOfStack(_) => {
                error!("{error}");
                Self::Internal {
                    reason: error.to_string(),
                }
            }
        }
    }
}
