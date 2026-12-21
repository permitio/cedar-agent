use revolt_rocket_okapi::openapi;
use rocket::response::status;
use rocket::serde::json::Json;
use rocket::{delete, get, put, State};

use crate::authn::ApiKey;
use crate::errors::response::AgentError;
use cedar_policy::Schema as CedarSchema;

use crate::schemas::schema::Schema as InternalSchema;
use crate::services::{data::DataStore, policies::PolicyStore, schema::SchemaStore};

#[openapi]
#[get("/schema")]
pub async fn get_schema(
    _auth: ApiKey,
    schema_store: &State<Box<dyn SchemaStore>>,
) -> Result<Json<InternalSchema>, AgentError> {
    Ok(Json::from(schema_store.get_internal_schema().await))
}

#[openapi]
#[put("/schema", format = "json", data = "<schema>")]
pub async fn update_schema(
    _auth: ApiKey,
    schema_store: &State<Box<dyn SchemaStore>>,
    policy_store: &State<Box<dyn PolicyStore>>,
    data_store: &State<Box<dyn DataStore>>,
    schema: Json<InternalSchema>,
) -> Result<Json<InternalSchema>, AgentError> {
    let schema = schema.into_inner();
    let cedar_schema = CedarSchema::try_from(schema.clone()).map_err(AgentError::bad_request)?;
    let current_policies = policy_store.get_policies().await;
    policy_store
        .update_policies(current_policies, Some(cedar_schema.clone()))
        .await
        .map_err(|error| AgentError::BadRequest {
            reason: format!("Existing policies invalid with the new schema: {error}"),
        })?;
    let current_entities = data_store.get_entities().await;
    data_store
        .update_entities(current_entities, Some(cedar_schema))
        .await
        .map_err(|error| AgentError::BadRequest {
            reason: format!("Existing entities invalid with the new schema: {error}"),
        })?;
    schema_store
        .update_schema(schema)
        .await
        .map(Json)
        .map_err(AgentError::bad_request)
}

#[openapi]
#[delete("/schema")]
pub async fn delete_schema(
    _auth: ApiKey,
    schema_store: &State<Box<dyn SchemaStore>>,
) -> Result<status::NoContent, AgentError> {
    schema_store.delete_schema().await;
    Ok(status::NoContent)
}
