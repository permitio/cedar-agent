use revolt_rocket_okapi::gen::OpenApiGenerator;
use revolt_rocket_okapi::request::{OpenApiFromRequest, RequestHeaderInput};
use revolt_rocket_okapi::revolt_okapi::openapi3::{
    Object, Responses, SecurityRequirement, SecurityScheme, SecuritySchemeData,
};
use rocket::http::Status;
use rocket::request::{FromRequest, Outcome};

use crate::config::Config;

pub struct ApiKey;

#[rocket::async_trait]
impl<'r> FromRequest<'r> for ApiKey {
    type Error = ();

    async fn from_request(request: &'r rocket::Request<'_>) -> Outcome<Self, Self::Error> {
        let Some(config) = request.rocket().state::<Config>() else {
            return Outcome::Error((Status::InternalServerError, ()));
        };
        if let Some(expected) = config.authentication.as_deref() {
            let mut values = request.headers().get("Authorization");
            if values.next() != Some(expected) || values.next().is_some() {
                return Outcome::Error((Status::Unauthorized, ()));
            }
        }
        Outcome::Success(Self)
    }
}

impl OpenApiFromRequest<'_> for ApiKey {
    fn from_request_input(
        _gen: &mut OpenApiGenerator,
        _name: String,
        _required: bool,
    ) -> revolt_rocket_okapi::Result<RequestHeaderInput> {
        let scheme = SecurityScheme {
            description: Some("Required when the agent has authentication configured.".to_owned()),
            data: SecuritySchemeData::ApiKey {
                name: "Authorization".to_owned(),
                location: "header".to_owned(),
            },
            extensions: Object::default(),
        };
        let mut requirement = SecurityRequirement::new();
        requirement.insert("ApiKeyAuth".to_owned(), Vec::new());
        Ok(RequestHeaderInput::Security(
            "ApiKeyAuth".to_owned(),
            scheme,
            requirement,
        ))
    }

    fn get_responses(gen: &mut OpenApiGenerator) -> revolt_rocket_okapi::Result<Responses> {
        Ok(crate::errors::schemas::responses(gen))
    }
}
