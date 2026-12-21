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

#[derive(Debug, Serialize, JsonSchema)]
pub struct ErrorResponse {
    pub reason: String,
    pub description: String,
    pub code: u16,
}

impl<'r> Responder<'r, 'static> for ErrorResponse {
    fn respond_to(self, request: &'r Request<'_>) -> response::Result<'static> {
        (Status::new(self.code), Json(self)).respond_to(request)
    }
}

#[derive(Debug, Error)]
pub enum AgentError {
    #[error("{object} with the given id({id}) not found")]
    NotFound { object: &'static str, id: String },
    #[error("{object} with the given id({id}) already exists")]
    Duplicate { object: &'static str, id: String },
    #[error("The content in the request does not match the specifications: {reason}")]
    BadRequest { reason: String },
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
        };
        ErrorResponse {
            code: status.code,
            reason: title.to_owned(),
            description: self.to_string(),
        }
        .respond_to(request)
    }
}

impl OpenApiResponderInner for AgentError {
    fn responses(gen: &mut OpenApiGenerator) -> Result<Responses, OpenApiError> {
        Ok(crate::errors::schemas::responses(gen))
    }
}
