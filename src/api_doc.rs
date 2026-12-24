//! The parts of the `OpenAPI` document that the route macros cannot tell.
use revolt_rocket_okapi::revolt_okapi::openapi3::{OpenApi, SecurityRequirement};
use rocket::http::Method;

use crate::authn::{API_KEY, DECISION_KEY};

/// Completes the document that the macros made from the routes.
///
/// The macros give each operation every error that the agent knows, and one token.
pub fn complete(spec: &mut OpenApi) {
    for (path, item) in &mut spec.paths {
        for (method, operation) in [
            (Method::Get, &mut item.get),
            (Method::Put, &mut item.put),
            (Method::Post, &mut item.post),
            (Method::Patch, &mut item.patch),
            (Method::Delete, &mut item.delete),
        ] {
            let Some(operation) = operation else {
                continue;
            };
            let takes_body = operation.request_body.is_some();
            let responses = &mut operation.responses.responses;
            responses.retain(|code, _| can_return(path, method, takes_body, code));
            if let Some(security) = &mut operation.security {
                accept_main_token(security);
            }
        }
    }
}

fn can_return(path: &str, method: Method, takes_body: bool, code: &str) -> bool {
    match code {
        "400" => {
            let deletes_all = method == Method::Delete && ["/data", "/schema"].contains(&path);
            takes_body || path == "/data/{uid}" || deletes_all
        }
        "404" => takes_body || path.ends_with('}'),
        "409" => method == Method::Post && ["/policies", "/links"].contains(&path),
        "413" => takes_body,
        // Every JSON value has the shape of a schema. Cedar refuses the wrong ones with 400.
        "422" => takes_body && path != "/schema",
        _ => true,
    }
}

/// Where the token for decisions opens an endpoint, the main token does too.
fn accept_main_token(alternatives: &mut Vec<SecurityRequirement>) {
    if alternatives
        .iter()
        .any(|one| one.contains_key(DECISION_KEY))
    {
        let mut main = SecurityRequirement::new();
        main.insert(API_KEY.to_owned(), Vec::new());
        alternatives.push(main);
    }
}
