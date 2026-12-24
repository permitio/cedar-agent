use revolt_rocket_okapi::openapi;
use rocket::response::status;
use rocket::serde::json::Json;
use rocket::{delete, get, put, State};

use crate::authn::ApiKey;
use crate::body::TextBody;
use crate::errors::response::AgentError;
use crate::routes::schema_body::SchemaBody;
use crate::schemas::schema::{Schema, SchemaSyntaxError};
use crate::store::StoreError;
use crate::Store;

/// Read the schema in its JSON form. Without a schema this is an empty object.
#[openapi]
#[get("/schema")]
pub fn get_schema(_auth: ApiKey, store: &State<Store>) -> Json<Schema> {
    Json(store.snapshot().submitted_schema())
}

/// Replace the schema.
///
/// The stored policies and entities must fit it. The answer is its JSON form.
#[openapi]
#[put("/schema", format = "json", data = "<schema>")]
pub async fn update_schema(
    _auth: ApiKey,
    store: &State<Store>,
    schema: SchemaBody,
) -> Result<Json<Schema>, AgentError> {
    let schema =
        match schema {
            SchemaBody::Schema(schema) => schema,
            SchemaBody::NoObject => return Err(AgentError::bad_request(
                "The body is not a JSON object. Send the Cedar schema syntax with Content-Type: text/plain.",
            )),
        };
    Ok(Json(store.replace_schema(schema).await?))
}

/// Documented with [`update_schema`], since `OpenAPI` has one operation for both content types.
#[openapi(skip)]
#[put("/schema", format = "text/plain", data = "<text>")]
pub async fn update_schema_from_text(
    _auth: ApiKey,
    store: &State<Store>,
    text: TextBody,
) -> Result<Json<Schema>, AgentError> {
    let schema = Schema::from_cedar_syntax(text.into_inner())
        .await
        .map_err(|error| {
            let advice = match error {
                SchemaSyntaxError::Empty => ". To remove the schema, send DELETE /v1/schema",
                SchemaSyntaxError::Json => ". Send it with Content-Type: application/json",
                SchemaSyntaxError::TooDeep(_)
                | SchemaSyntaxError::DeclarationTooDeep(_)
                | SchemaSyntaxError::Invalid(_) => "",
                SchemaSyntaxError::Interrupted(error) => {
                    return StoreError::Interrupted(error).into();
                }
            };
            AgentError::bad_request(format_args!("Invalid schema: {error}{advice}"))
        })?;
    Ok(Json(store.replace_schema(schema).await?))
}

/// Delete the schema. The submitted entities stay.
#[openapi]
#[delete("/schema")]
pub async fn delete_schema(
    _auth: ApiKey,
    store: &State<Store>,
) -> Result<status::NoContent, AgentError> {
    store.delete_schema().await?;
    Ok(status::NoContent)
}
