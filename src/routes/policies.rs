use revolt_rocket_okapi::openapi;
use rocket::response::status;
use rocket::serde::json::Json;
use rocket::{delete, get, post, put, State};

use crate::authn::ApiKey;
use crate::body::JsonBody;
use crate::errors::response::AgentError;
use crate::schemas::policies as schemas;
use crate::store::{policy_set, StoreError};
use crate::Store;

/// List the policies and templates, without the template links.
#[openapi]
#[get("/policies")]
pub fn get_policies(_auth: ApiKey, store: &State<Store>) -> Json<Vec<schemas::Policy>> {
    Json(policy_set::list_policies(store.snapshot().policies()))
}

/// Read one policy or template.
#[openapi]
#[get("/policies/<id>")]
pub fn get_policy(
    _auth: ApiKey,
    id: String,
    store: &State<Store>,
) -> Result<Json<schemas::Policy>, AgentError> {
    policy_set::find_policy(store.snapshot().policies(), &id)
        .map(Json)
        .ok_or_else(|| StoreError::PolicyNotFound(id).into())
}

/// Add a policy or template. The ID must not belong to a policy, template or link.
#[openapi]
#[post("/policies", format = "json", data = "<policy>")]
pub async fn create_policy(
    _auth: ApiKey,
    policy: JsonBody<schemas::Policy>,
    store: &State<Store>,
) -> Result<Json<schemas::Policy>, AgentError> {
    Ok(Json(store.create_policy(policy.into_inner()).await?))
}

/// Replace all policies and templates.
///
/// The links of a template stay if it does. The links of a removed template are deleted.
#[openapi]
#[put("/policies", format = "json", data = "<policy>")]
pub async fn update_policies(
    _auth: ApiKey,
    policy: JsonBody<Vec<schemas::Policy>>,
    store: &State<Store>,
) -> Result<Json<Vec<schemas::Policy>>, AgentError> {
    Ok(Json(store.replace_policies(policy.into_inner()).await?))
}

/// Add a policy or template, or replace the one with this ID.
///
/// The links of a template stay and get its new text.
#[openapi]
#[put("/policies/<id>", format = "json", data = "<policy>")]
pub async fn update_policy(
    _auth: ApiKey,
    id: String,
    policy: JsonBody<schemas::PolicyUpdate>,
    store: &State<Store>,
) -> Result<Json<schemas::Policy>, AgentError> {
    let policy = schemas::Policy::from_policy_update(id, policy.into_inner());
    Ok(Json(store.put_policy(policy).await?))
}

/// Delete one policy, or a template and its links.
#[openapi]
#[delete("/policies/<id>")]
pub async fn delete_policy(
    _auth: ApiKey,
    id: String,
    store: &State<Store>,
) -> Result<status::NoContent, AgentError> {
    store.delete_policy(id).await?;
    Ok(status::NoContent)
}
