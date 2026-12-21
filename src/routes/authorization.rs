use cedar_policy::Authorizer;
use revolt_rocket_okapi::openapi;
use rocket::serde::json::Json;
use rocket::{post, State};

use crate::authn::ApiKey;
use crate::errors::response::AgentError;
use crate::schemas::authorization::{AuthorizationAnswer, AuthorizationCall, AuthorizationRequest};
use crate::{DataStore, PolicyStore};

#[openapi]
#[post("/is_authorized", format = "json", data = "<authorization_call>")]
pub async fn is_authorized(
    _auth: ApiKey,
    policy_store: &State<Box<dyn PolicyStore>>,
    data_store: &State<Box<dyn DataStore>>,
    authorizer: &State<Authorizer>,
    authorization_call: Json<AuthorizationCall>,
) -> Result<Json<AuthorizationAnswer>, AgentError> {
    let query =
        AuthorizationRequest::try_from(authorization_call.into_inner()).map_err(|error| {
            AgentError::BadRequest {
                reason: error.to_string(),
            }
        })?;
    let (request, entities) = query
        .get_request_entities(data_store.entities().await)
        .map_err(|error| AgentError::BadRequest {
            reason: error.to_string(),
        })?;
    let policies = policy_store.policy_set().await;
    let answer = authorizer.is_authorized(&request, &policies, &entities);
    Ok(Json(answer.into()))
}
