use std::error::Error;
use std::fmt::Display;

use cedar_policy::EntityUid;
use thiserror::Error;
use tokio::task::JoinError;

/// Input that Cedar or the schema rejects. The text says what is wrong with it.
#[derive(Clone, Debug, Error)]
#[error("{0}")]
pub struct InvalidInput(String);

impl InvalidInput {
    /// Name the rejected input and add the whole chain of causes, since the text of a Cedar
    /// error often leaves the entity or attribute to its source.
    pub fn new(input: impl Display, cause: &dyn Error) -> Self {
        let mut text = format!("{input}: {cause}");
        let mut next = cause.source();
        while let Some(source) = next {
            let detail = source.to_string();
            if !text.contains(&detail) {
                text.push_str(": ");
                text.push_str(&detail);
            }
            next = source.source();
        }
        Self(text)
    }

    /// Input that is wrong for a reason of the agent's own.
    pub fn because(reason: impl Into<String>) -> Self {
        Self(reason.into())
    }
}

/// Why the store cannot answer a request or apply a change.
#[derive(Debug, Error)]
pub enum StoreError {
    /// No policy or template has this ID.
    #[error("Unable to find policy with id {0}")]
    PolicyNotFound(String),
    /// A policy or template has this ID already.
    #[error("A policy with id {0} already exists")]
    PolicyExists(String),
    /// No link has this ID.
    #[error("Unable to find link with id {0}")]
    LinkNotFound(String),
    /// A link has this ID already.
    #[error("A link with id {0} already exists")]
    LinkExists(String),
    /// No submitted entity has this UID.
    #[error("Unable to find entity {0}")]
    EntityNotFound(EntityUid),
    /// The input is invalid or does not fit the state.
    #[error(transparent)]
    Invalid(#[from] InvalidInput),
    /// The stack of the thread is too small for these policies.
    #[error("No decision, because the stack is too small to evaluate these policies: {0}")]
    OutOfStack(String),
    /// The work panicked or the runtime stopped.
    #[error("The work did not finish: {0}")]
    Interrupted(#[from] JoinError),
}
