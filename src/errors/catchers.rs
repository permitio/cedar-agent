use crate::errors::response::ErrorResponse;
use rocket::catch;

#[catch(500)]
pub fn handle_500() -> ErrorResponse {
    ErrorResponse {
        reason: "Internal Server Error".to_owned(),
        description: "An unexpected error has occurred".to_owned(),
        code: 500,
    }
}

#[catch(400)]
pub fn handle_400() -> ErrorResponse {
    ErrorResponse {
        description: "The server could not understand the request.".to_owned(),
        reason: "The request content is not valid".to_owned(),
        code: 400,
    }
}

#[catch(401)]
pub fn handle_401() -> ErrorResponse {
    ErrorResponse {
        description: "Provide a valid Authorization header.".to_owned(),
        reason: "Unauthorized".to_owned(),
        code: 401,
    }
}

#[catch(404)]
pub fn handle_404() -> ErrorResponse {
    ErrorResponse {
        description: "Check the request path and method.".to_owned(),
        reason: "The requested resource was not found".to_owned(),
        code: 404,
    }
}
