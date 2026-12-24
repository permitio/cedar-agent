use revolt_rocket_okapi::gen::OpenApiGenerator;
use revolt_rocket_okapi::response::OpenApiResponderInner;
use revolt_rocket_okapi::revolt_okapi::openapi3::Responses;
use revolt_rocket_okapi::revolt_okapi::schemars::{self, JsonSchema};
use revolt_rocket_okapi::OpenApiError;
use rocket::http::Status;
use rocket::response::{self, Responder};
use rocket::serde::json::Json;
use rocket::Request;
use serde::Serialize;
use thiserror::Error;

#[derive(Clone, Debug, Serialize, JsonSchema)]
pub struct ErrorResponse {
    /// The kind of error, in the same words for each error of the kind.
    pub reason: String,
    /// What is wrong with this request.
    pub description: String,
    /// The HTTP status of the answer.
    pub code: u16,
}

impl<'r> Responder<'r, 'static> for ErrorResponse {
    fn respond_to(self, request: &'r Request<'_>) -> response::Result<'static> {
        (Status::new(self.code), Json(self)).respond_to(request)
    }
}

/// The description of an error whose cause is only in the log.
pub const UNEXPECTED: &str = "An unexpected error has occurred. See the log of the agent.";

#[derive(Debug, Error)]
pub enum AgentError {
    #[error("There is no {object} with the ID `{id}`")]
    NotFound { object: &'static str, id: String },
    #[error("The ID `{id}` belongs to a {object}. Delete it or use another ID")]
    Duplicate { object: &'static str, id: String },
    #[error("{reason}")]
    BadRequest { reason: String },
    #[error("{reason}")]
    Internal { reason: String },
}

impl AgentError {
    pub fn bad_request(error: impl std::fmt::Display) -> Self {
        Self::BadRequest {
            reason: error.to_string(),
        }
    }
}

impl<'r> Responder<'r, 'static> for AgentError {
    fn respond_to(self, request: &'r Request<'_>) -> response::Result<'static> {
        let (status, title) = match self {
            Self::NotFound { .. } => (Status::NotFound, "The requested resource was not found"),
            Self::Duplicate { .. } => (Status::Conflict, "The requested resource already exists"),
            Self::BadRequest { .. } => (Status::BadRequest, "The request content is not valid"),
            Self::Internal { .. } => (Status::InternalServerError, "Internal Server Error"),
        };
        let mut description = self.to_string();
        if !description.ends_with('.') {
            description.push('.');
        }
        ErrorResponse {
            code: status.code,
            reason: title.to_owned(),
            description,
        }
        .respond_to(request)
    }
}

impl OpenApiResponderInner for AgentError {
    fn responses(gen: &mut OpenApiGenerator) -> Result<Responses, OpenApiError> {
        Ok(crate::errors::schemas::responses(gen))
    }
}
