use cedar_policy::EntityUid;
use revolt_rocket_okapi::openapi;
use rocket::http::uri::Origin;
use rocket::response::status;
use rocket::serde::json::Json;
use rocket::{delete, get, patch, put, State};

use crate::authn::ApiKey;
use crate::body::{JsonAnswer, JsonBody};
use crate::errors::response::AgentError;
use crate::schemas::data as schemas;
use crate::Store;

/// List the entities as they were submitted, without the actions that only the schema defines.
#[openapi]
#[get("/data")]
pub async fn get_entities(
    _auth: ApiKey,
    store: &State<Store>,
) -> Result<JsonAnswer<schemas::Entities>, AgentError> {
    JsonAnswer::write(store.snapshot(), |snapshot| snapshot.submitted_data()).await
}

/// Replace all entities.
#[openapi]
#[put("/data", format = "json", data = "<entities>")]
pub async fn update_entities(
    _auth: ApiKey,
    store: &State<Store>,
    entities: JsonBody<schemas::Entities>,
) -> Result<JsonAnswer<schemas::Entities>, AgentError> {
    let entities = store.replace_data(entities.into_inner()).await?;
    JsonAnswer::write(entities, |entities| entities).await
}

/// Delete all entities. The actions of the schema stay in force.
#[openapi]
#[delete("/data")]
pub async fn delete_entities(
    _auth: ApiKey,
    store: &State<Store>,
    origin: &Origin<'_>,
) -> Result<status::NoContent, AgentError> {
    // An entity's path that has lost its UID also matches this route.
    if origin.path().ends_with('/') {
        return Err(AgentError::bad_request(
            "The entity UID in the path is empty. To delete all entities, use /v1/data",
        ));
    }
    store.replace_data(schemas::Entities::default()).await?;
    Ok(status::NoContent)
}

/// Add entities, or replace the stored ones that have the same UIDs.
///
/// A replaced entity loses the attributes, tags and parents that the new version does not have.
/// Either all entities are stored or none.
#[openapi]
#[patch("/data", format = "json", data = "<entities>")]
pub async fn patch_entities(
    _auth: ApiKey,
    store: &State<Store>,
    entities: JsonBody<schemas::Entities>,
) -> Result<JsonAnswer<schemas::Entities>, AgentError> {
    let entities = store.patch_data(entities.into_inner()).await?;
    JsonAnswer::write(entities, |entities| entities).await
}

/// Read one entity by its percent-encoded Cedar UID.
///
/// For `User::"alice"`, `uid` is `User%3A%3A%22alice%22`. Actions that only the schema defines
/// are not found.
#[openapi]
#[get("/data/<uid>")]
pub fn get_entity(
    _auth: ApiKey,
    store: &State<Store>,
    origin: &Origin<'_>,
    uid: &str,
) -> Result<Json<schemas::Entity>, AgentError> {
    let uid = parse_uid(origin, uid)?;
    Ok(Json(store.snapshot().submitted_entity(&uid)?.clone()))
}

/// Delete one entity by its percent-encoded Cedar UID.
///
/// For `User::"alice"`, `uid` is `User%3A%3A%22alice%22`. Entities that name it as a parent
/// still do.
#[openapi]
#[delete("/data/<uid>")]
pub async fn delete_entity(
    _auth: ApiKey,
    store: &State<Store>,
    origin: &Origin<'_>,
    uid: &str,
) -> Result<status::NoContent, AgentError> {
    store.delete_entity(parse_uid(origin, uid)?).await?;
    Ok(status::NoContent)
}

fn parse_uid(origin: &Origin<'_>, uid: &str) -> Result<EntityUid, AgentError> {
    // Rocket replaces bytes that are not UTF-8, which could name another entity.
    if origin.path().percent_decode().is_err() {
        return Err(AgentError::bad_request(
            "The entity UID in the path is not valid UTF-8",
        ));
    }
    uid.parse().map_err(|error| {
        AgentError::bad_request(format!(
            "The entity UID in the path is not of the form Type::\"id\", percent-encoded, with \
             \\\", \\' and \\\\ for a quote, an apostrophe and a backslash in the ID: {error}"
        ))
    })
}
