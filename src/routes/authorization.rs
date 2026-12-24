use revolt_rocket_okapi::openapi;
use rocket::serde::json::Json;
use rocket::{post, State};

use crate::authn::DecisionKey;
use crate::body::JsonBody;
use crate::errors::response::AgentError;
use crate::schemas::authorization::{AuthorizationAnswer, AuthorizationCall};
use crate::Store;

/// Decide whether a principal may perform an action on a resource.
///
/// `Allow` and `Deny` both have the status 200, so check `decision`. Cedar skips a policy that
/// fails, a forbid policy too, and names it in `diagnostics.errors`.
#[openapi]
#[post("/is_authorized", format = "json", data = "<authorization_call>")]
pub async fn is_authorized(
    _auth: DecisionKey,
    store: &State<Store>,
    authorization_call: JsonBody<AuthorizationCall>,
) -> Result<Json<AuthorizationAnswer>, AgentError> {
    let large = authorization_call.is_large();
    let call = authorization_call.into_inner();
    let answer = if large || call.has_entities() {
        store.decide(move |state| call.decide(state)).await??
    } else {
        call.decide(&store.snapshot())?
    };
    Ok(Json(answer))
}
