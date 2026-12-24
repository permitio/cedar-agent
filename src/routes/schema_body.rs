use revolt_rocket_okapi::gen::OpenApiGenerator;
use revolt_rocket_okapi::request::OpenApiFromData;
use revolt_rocket_okapi::revolt_okapi::openapi3::{MediaType, RequestBody};
use rocket::data::{Data, FromData, Outcome};
use rocket::http::Status;
use rocket::Request;

use crate::body::JsonBody;
use crate::errors::response::ErrorResponse;
use crate::schemas::schema::Schema;

/// How far to look for the first character of a body that starts with white space.
const LOOK_AHEAD_BYTES: usize = 512;

/// The body of a schema update that is sent as JSON.
pub enum SchemaBody {
    Schema(Schema),
    /// Another JSON value, or text that does not start like a JSON object.
    NoObject,
}

#[rocket::async_trait]
impl<'r> FromData<'r> for SchemaBody {
    type Error = ErrorResponse;

    async fn from_data(request: &'r Request<'_>, mut data: Data<'r>) -> Outcome<'r, Self> {
        let start = data.peek(LOOK_AHEAD_BYTES).await.trim_ascii_start();
        let starts_an_object = start.is_empty() || start.starts_with(b"{");
        match JsonBody::<Schema>::from_data(request, data).await {
            Outcome::Success(schema) => {
                let schema = schema.into_inner();
                if schema.is_object() {
                    Outcome::Success(Self::Schema(schema))
                } else {
                    Outcome::Success(Self::NoObject)
                }
            }
            Outcome::Error((Status::BadRequest, _)) if !starts_an_object => {
                Outcome::Success(Self::NoObject)
            }
            Outcome::Error(error) => Outcome::Error(error),
            Outcome::Forward(data) => Outcome::Forward(data),
        }
    }
}

/// Describes both content types, since `OpenAPI` has one operation for a path and a method.
impl OpenApiFromData<'_> for SchemaBody {
    fn request_body(gen: &mut OpenApiGenerator) -> revolt_rocket_okapi::Result<RequestBody> {
        let mut body = JsonBody::<Schema>::request_body(gen)?;
        body.description =
            Some("A Cedar schema: its JSON form, or the Cedar schema syntax as text.".to_owned());
        body.content.insert(
            "text/plain".to_owned(),
            MediaType {
                schema: Some(gen.json_schema::<String>()),
                example: Some("entity User;\nentity Document;\n".into()),
                ..MediaType::default()
            },
        );
        Ok(body)
    }
}
