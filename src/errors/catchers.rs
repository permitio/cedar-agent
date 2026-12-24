use std::collections::BTreeSet;

use rocket::http::{RawStr, Status};
use rocket::{catch, catchers, Catcher, Request, Route};

use crate::errors::response::{ErrorResponse, UNEXPECTED};

/// The catchers for every error that no route answers itself.
pub fn all() -> Vec<Catcher> {
    catchers![handle_error]
}

#[catch(default)]
fn handle_error(status: Status, request: &Request<'_>) -> ErrorResponse {
    if let Some(error) = request.local_cache(|| None::<ErrorResponse>) {
        if error.code == status.code {
            return error.clone();
        }
    }
    let (reason, description) = match status.code {
        400 => (
            "The request content is not valid",
            "The server could not understand the request.".to_owned(),
        ),
        401 => (
            "Unauthorized",
            "The Authorization header must be exactly the token of the agent. The token for \
             decisions opens only the endpoints that decide."
                .to_owned(),
        ),
        404 => not_found(request),
        500 => ("Internal Server Error", UNEXPECTED.to_owned()),
        _ => (
            status.reason_lossy(),
            "The server could not answer the request.".to_owned(),
        ),
    };
    ErrorResponse {
        reason: reason.to_owned(),
        description,
        code: status.code,
    }
}

/// Rocket answers 404 for a content type that no route takes, as it does for an unknown path.
fn not_found(request: &Request<'_>) -> (&'static str, String) {
    let mut accepted = BTreeSet::new();
    for route in request.rocket().routes() {
        if route.method == request.method()
            && route.method.supports_payload()
            && has_path_of(request, route)
        {
            accepted.extend(route.format.as_ref().map(ToString::to_string));
        }
    }
    if accepted.is_empty() {
        return (
            "The requested resource was not found",
            "Check the request path and method.".to_owned(),
        );
    }
    let accepted = Vec::from_iter(accepted).join(" or Content-Type: ");
    (
        "The content type is not supported",
        format!("Send the body with the header Content-Type: {accepted}."),
    )
}

fn has_path_of(request: &Request<'_>, route: &Route) -> bool {
    let mut given = request.uri().path().raw_segments();
    for expected in route.uri.origin.path().raw_segments() {
        let Some(segment) = given.next() else {
            return false;
        };
        if !expected.starts_with('<') && expected != segment {
            return false;
        }
    }
    // Rocket ignores a slash at the end.
    given.next().is_none_or(RawStr::is_empty) && given.next().is_none()
}
