use cedar_policy::PolicySetError;

use revolt_rocket_okapi::openapi;
use rocket::response::status;
use rocket::serde::json::Json;
use rocket::{delete, get, post, put, State};

use crate::authn::ApiKey;
use crate::errors::response::AgentError;
use crate::schemas::policies as schemas;

use crate::services::policies::PolicyStore;
use crate::services::schema::SchemaStore;

#[openapi]
#[get("/policies")]
pub async fn get_policies(
    _auth: ApiKey,
    policy_store: &State<Box<dyn PolicyStore>>,
) -> Result<Json<Vec<schemas::Policy>>, AgentError> {
    Ok(Json::from(policy_store.get_policies().await))
}

#[openapi]
#[get("/policies/<id>")]
pub async fn get_policy(
    _auth: ApiKey,
    id: String,
    policy_store: &State<Box<dyn PolicyStore>>,
) -> Result<Json<schemas::Policy>, AgentError> {
    match policy_store.get_policy(&id).await {
        Ok(policy) => Ok(Json::from(policy)),
        Err(_) => Err(AgentError::NotFound {
            id,
            object: "policy",
        }),
    }
}

#[openapi]
#[post("/policies", format = "json", data = "<policy>")]
pub async fn create_policy(
    _auth: ApiKey,
    policy: Json<schemas::Policy>,
    policy_store: &State<Box<dyn PolicyStore>>,
    schema_store: &State<Box<dyn SchemaStore>>,
) -> Result<Json<schemas::Policy>, AgentError> {
    let policy = policy.into_inner();
    let schema = schema_store.get_cedar_schema().await;

    policy_store
        .create_policy(&policy, schema)
        .await
        .map(Json)
        .map_err(|error| {
            if let Some(PolicySetError::AlreadyDefined(_)) = error.downcast_ref::<PolicySetError>()
            {
                AgentError::Duplicate {
                    id: policy.id,
                    object: "policy",
                }
            } else {
                AgentError::bad_request(error)
            }
        })
}

#[openapi]
#[put("/policies", format = "json", data = "<policy>")]
pub async fn update_policies(
    _auth: ApiKey,
    policy: Json<Vec<schemas::Policy>>,
    policy_store: &State<Box<dyn PolicyStore>>,
    schema_store: &State<Box<dyn SchemaStore>>,
) -> Result<Json<Vec<schemas::Policy>>, AgentError> {
    let schema = schema_store.get_cedar_schema().await;

    policy_store
        .update_policies(policy.into_inner(), schema)
        .await
        .map(Json)
        .map_err(AgentError::bad_request)
}

#[openapi]
#[put("/policies/<id>", format = "json", data = "<policy>")]
pub async fn update_policy(
    _auth: ApiKey,
    id: String,
    policy: Json<schemas::PolicyUpdate>,
    policy_store: &State<Box<dyn PolicyStore>>,
    schema_store: &State<Box<dyn SchemaStore>>,
) -> Result<Json<schemas::Policy>, AgentError> {
    let schema = schema_store.get_cedar_schema().await;

    policy_store
        .update_policy(id, policy.into_inner(), schema)
        .await
        .map(Json)
        .map_err(AgentError::bad_request)
}

#[openapi]
#[delete("/policies/<id>")]
pub async fn delete_policy(
    _auth: ApiKey,
    id: String,
    policy_store: &State<Box<dyn PolicyStore>>,
) -> Result<status::NoContent, AgentError> {
    match policy_store.delete_policy(&id).await {
        Ok(_p) => Ok(status::NoContent),
        Err(_err) => Err(AgentError::NotFound {
            id,
            object: "Policy",
        }),
    }
}
