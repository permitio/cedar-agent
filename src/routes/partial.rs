use cedar_agent::schemas::allowed_resources::{AllowedResources, AllowedResourcesCall};
use cedar_agent::schemas::partial::{PartialAuthorizationAnswer, PartialAuthorizationCall};
use revolt_rocket_okapi::openapi;
use rocket::serde::json::Json;
use rocket::{post, State};

use crate::authn::DecisionKey;
use crate::body::JsonBody;
use crate::errors::response::AgentError;
use crate::Store;

/// # List the resources that a principal may use
///
/// Answers with the entities of `resource_type` for which `is_authorized` allows the request.
/// Only entities that the agent has, or that the request brings, are listed. The time grows with
/// their number. A list with `errors` may hold a resource that a failing forbid policy did not
/// remove. The list is out of date as soon as policies or entities change.
#[openapi]
#[post("/allowed_resources", format = "json", data = "<call>")]
pub async fn allowed_resources(
    _auth: DecisionKey,
    store: &State<Store>,
    call: JsonBody<AllowedResourcesCall>,
) -> Result<Json<AllowedResources>, AgentError> {
    let answer = store
        .decide(move |state| call.into_inner().list(state))
        .await??;
    Ok(Json(answer))
}

/// # Decide a request with unknown parts (experimental)
///
/// Uses Cedar's type-aware partial evaluation, which Cedar calls experimental: a new version of
/// the agent may write residuals in another form, change this endpoint or remove it.
///
/// Needs a schema. The principal, the resource and the context can each be unknown. An `Allow` or
/// `Deny` holds for every value of the unknown parts that fits the schema. Never treat a null
/// decision as Allow: it means that the answer depends on the unknown parts, and the `residuals`
/// say how.
///
/// A filter must apply all residuals: allow if a permit is satisfied and no forbid is. A residual
/// has lost the principal, action and resource of its policy, so it holds only for this action,
/// these types, this context and the entities stored now. Do not store it as a policy.
///
/// Answers 400 if a policy nests too many `if` expressions whose test the schema may decide.
#[openapi(tag = "Experimental")]
#[post("/is_authorized_partial", format = "json", data = "<call>")]
pub async fn is_authorized_partial(
    _auth: DecisionKey,
    store: &State<Store>,
    call: JsonBody<PartialAuthorizationCall>,
) -> Result<Json<PartialAuthorizationAnswer>, AgentError> {
    let answer = store
        .decide(move |state| call.into_inner().decide(state))
        .await??;
    Ok(Json(answer))
}
