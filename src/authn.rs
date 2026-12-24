use std::str::FromStr;

use revolt_rocket_okapi::gen::OpenApiGenerator;
use revolt_rocket_okapi::request::{OpenApiFromRequest, RequestHeaderInput};
use revolt_rocket_okapi::revolt_okapi::openapi3::{
    Object, Responses, SecurityRequirement, SecurityScheme, SecuritySchemeData,
};
use rocket::http::Status;
use rocket::request::{FromRequest, Outcome, Request};
use subtle::{Choice, ConstantTimeEq};

use crate::config::Config;

/// The name of [`ApiKey`] in the `OpenAPI` document.
pub const API_KEY: &str = "ApiKeyAuth";
/// The name of [`DecisionKey`] in the `OpenAPI` document.
pub const DECISION_KEY: &str = "DecisionKeyAuth";

/// The exact value of an `Authorization` header that gives access.
#[derive(Clone, PartialEq, Eq)]
pub struct Token(String);

impl FromStr for Token {
    type Err = &'static str;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        if value.trim().is_empty() {
            return Err("the token is empty");
        }
        if value.trim() != value {
            return Err("the token starts or ends with white space, which no header can carry");
        }
        Ok(Self(value.to_owned()))
    }
}

impl Token {
    /// Compares every byte, so that the time tells nothing about the content of the token.
    /// Only a different length ends the comparison early.
    fn matches(&self, given: &str) -> Choice {
        self.0.as_bytes().ct_eq(given.as_bytes())
    }
}

#[derive(Clone, Copy)]
enum Access {
    Everything,
    Decisions,
}

fn check(request: &Request<'_>, access: Access) -> Outcome<(), ()> {
    let Some(config) = request.rocket().state::<Config>() else {
        return Outcome::Error((Status::InternalServerError, ()));
    };
    let Some(expected) = &config.authentication else {
        return Outcome::Success(());
    };
    let mut values = request.headers().get("Authorization");
    let (Some(given), None) = (values.next(), values.next()) else {
        return Outcome::Error((Status::Unauthorized, ()));
    };
    let mut accepted = expected.matches(given);
    if let (Access::Decisions, Some(decision)) = (access, &config.decision_authentication) {
        accepted |= decision.matches(given);
    }
    if accepted.into() {
        Outcome::Success(())
    } else {
        Outcome::Error((Status::Unauthorized, ()))
    }
}

/// Guards an endpoint that only the main token opens.
pub struct ApiKey;

#[rocket::async_trait]
impl<'r> FromRequest<'r> for ApiKey {
    type Error = ();

    async fn from_request(request: &'r Request<'_>) -> Outcome<Self, Self::Error> {
        check(request, Access::Everything).map(|()| Self)
    }
}

/// Guards an endpoint that answers authorization questions and changes nothing.
/// The main token and the decision token both open it.
pub struct DecisionKey;

#[rocket::async_trait]
impl<'r> FromRequest<'r> for DecisionKey {
    type Error = ();

    async fn from_request(request: &'r Request<'_>) -> Outcome<Self, Self::Error> {
        check(request, Access::Decisions).map(|()| Self)
    }
}

fn security(name: &str, description: &str) -> RequestHeaderInput {
    let scheme = SecurityScheme {
        description: Some(description.to_owned()),
        data: SecuritySchemeData::ApiKey {
            name: "Authorization".to_owned(),
            location: "header".to_owned(),
        },
        extensions: Object::default(),
    };
    let mut requirement = SecurityRequirement::new();
    requirement.insert(name.to_owned(), Vec::new());
    RequestHeaderInput::Security(name.to_owned(), scheme, requirement)
}

impl OpenApiFromRequest<'_> for ApiKey {
    fn from_request_input(
        _gen: &mut OpenApiGenerator,
        _name: String,
        _required: bool,
    ) -> revolt_rocket_okapi::Result<RequestHeaderInput> {
        Ok(security(
            API_KEY,
            "Required when the agent has authentication configured.",
        ))
    }

    fn get_responses(gen: &mut OpenApiGenerator) -> revolt_rocket_okapi::Result<Responses> {
        Ok(crate::errors::schemas::responses(gen))
    }
}

impl OpenApiFromRequest<'_> for DecisionKey {
    fn from_request_input(
        _gen: &mut OpenApiGenerator,
        _name: String,
        _required: bool,
    ) -> revolt_rocket_okapi::Result<RequestHeaderInput> {
        Ok(security(
            DECISION_KEY,
            "Required when the agent has authentication configured. \
             Takes the main token or the token for decisions only.",
        ))
    }

    fn get_responses(gen: &mut OpenApiGenerator) -> revolt_rocket_okapi::Result<Responses> {
        Ok(crate::errors::schemas::responses(gen))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_token_matches_only_itself() {
        let token = Token("test-only".to_owned());
        assert!(bool::from(token.matches("test-only")));
        for given in [
            "",
            "test",
            "test-onlx",
            "Test-only",
            "test-only ",
            "best-only",
        ] {
            assert!(!bool::from(token.matches(given)), "{given:?} was accepted");
        }
    }
}
