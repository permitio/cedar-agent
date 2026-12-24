use revolt_rocket_okapi::openapi;
use rocket::response::status;
use rocket::serde::json::Json;
use rocket::{delete, get, post, put, State};

use crate::authn::ApiKey;
use crate::body::JsonBody;
use crate::errors::response::AgentError;
use crate::schemas::links::Link;
use crate::store::{policy_set, StoreError};
use crate::Store;

/// List the template links in the order of their IDs.
#[openapi]
#[get("/links")]
pub fn get_links(_auth: ApiKey, store: &State<Store>) -> Json<Vec<Link>> {
    Json(policy_set::list_links(store.snapshot().policies()))
}

/// Read one template link.
#[openapi]
#[get("/links/<id>")]
pub fn get_link(_auth: ApiKey, id: String, store: &State<Store>) -> Result<Json<Link>, AgentError> {
    policy_set::find_link(store.snapshot().policies(), &id)
        .map(Json)
        .ok_or_else(|| StoreError::LinkNotFound(id).into())
}

/// Link a template to entities. The ID must not belong to a link, template or policy.
#[openapi]
#[post("/links", format = "json", data = "<link>")]
pub async fn create_link(
    _auth: ApiKey,
    link: JsonBody<Link>,
    store: &State<Store>,
) -> Result<Json<Link>, AgentError> {
    Ok(Json(store.create_link(link.into_inner()).await?))
}

/// Replace all template links.
#[openapi]
#[put("/links", format = "json", data = "<links>")]
pub async fn replace_links(
    _auth: ApiKey,
    links: JsonBody<Vec<Link>>,
    store: &State<Store>,
) -> Result<Json<Vec<Link>>, AgentError> {
    Ok(Json(store.replace_links(links.into_inner()).await?))
}

/// Delete one template link.
#[openapi]
#[delete("/links/<id>")]
pub async fn delete_link(
    _auth: ApiKey,
    id: String,
    store: &State<Store>,
) -> Result<status::NoContent, AgentError> {
    store.delete_link(id).await?;
    Ok(status::NoContent)
}
