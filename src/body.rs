use std::marker::PhantomData;

use revolt_rocket_okapi::gen::OpenApiGenerator;
use revolt_rocket_okapi::request::OpenApiFromData;
use revolt_rocket_okapi::response::OpenApiResponderInner;
use revolt_rocket_okapi::revolt_okapi::openapi3::{MediaType, RequestBody, Responses};
use revolt_rocket_okapi::revolt_okapi::schemars::JsonSchema;
use rocket::data::{self, Data, FromData, Limits};
use rocket::http::Status;
use rocket::outcome::Outcome;
use rocket::response::content::RawJson;
use rocket::response::{self, Responder};
use rocket::serde::json::{serde_json, Json};
use rocket::Request;
use serde::de::DeserializeOwned;
use serde::Serialize;
use serde_json::error::Category;
use tracing::error;

use crate::errors::response::{AgentError, ErrorResponse, UNEXPECTED};
use crate::store::run_blocking;

/// Bodies above this size are parsed on a thread that may block.
const INLINE_BYTES: usize = 64 * 1024;

/// A JSON request body.
///
/// Unlike Rocket's `Json`, its errors never hold a value from the body, neither in the answer
/// nor in the log, and a large body does not keep an async worker busy.
pub struct JsonBody<T> {
    value: T,
    bytes: usize,
}

impl<T> JsonBody<T> {
    pub fn into_inner(self) -> T {
        self.value
    }

    /// Whether the body is so large that work on it needs a thread that may block.
    pub fn is_large(&self) -> bool {
        self.bytes > INLINE_BYTES
    }
}

#[rocket::async_trait]
impl<'r, T: DeserializeOwned + Send + 'static> FromData<'r> for JsonBody<T> {
    type Error = ErrorResponse;

    async fn from_data(request: &'r Request<'_>, data: Data<'r>) -> data::Outcome<'r, Self> {
        let parsed = match read(request, data, "json").await {
            Ok(body) => {
                let bytes = body.len();
                let value = parse_off_the_workers(body).await;
                value.map(|value| Self { value, bytes })
            }
            Err(error) => Err(error),
        };
        match parsed {
            Ok(body) => Outcome::Success(body),
            Err(error) => refuse(request, error),
        }
    }
}

impl<T: JsonSchema + DeserializeOwned + Send + 'static> OpenApiFromData<'_> for JsonBody<T> {
    fn request_body(gen: &mut OpenApiGenerator) -> revolt_rocket_okapi::Result<RequestBody> {
        Json::<T>::request_body(gen)
    }
}

/// A JSON answer that can be large, such as all entities.
///
/// Unlike with Rocket's `Json`, writing it does not keep an async worker busy.
pub struct JsonAnswer<T> {
    text: String,
    value: PhantomData<fn() -> T>,
}

impl<T: Serialize> JsonAnswer<T> {
    /// Write the `part` of `source` that is the answer, and free `source`.
    ///
    /// # Errors
    /// Returns an internal error if the part cannot be written as JSON.
    pub async fn write<S: Send + 'static>(
        source: S,
        part: impl FnOnce(&S) -> &T + Send + 'static,
    ) -> Result<Self, AgentError> {
        let text = run_blocking(move || serde_json::to_string(part(&source))).await?;
        let text = text.map_err(|error| AgentError::Internal {
            reason: format!("Cannot write the answer: {error}"),
        })?;
        Ok(Self {
            text,
            value: PhantomData,
        })
    }
}

impl<'r, T> Responder<'r, 'static> for JsonAnswer<T> {
    fn respond_to(self, request: &'r Request<'_>) -> response::Result<'static> {
        RawJson(self.text).respond_to(request)
    }
}

impl<T: JsonSchema + Serialize + Send> OpenApiResponderInner for JsonAnswer<T> {
    fn responses(gen: &mut OpenApiGenerator) -> revolt_rocket_okapi::Result<Responses> {
        Json::<T>::responses(gen)
    }
}

/// A text request body in UTF-8, with the same errors as [`JsonBody`].
pub struct TextBody(String);

impl TextBody {
    pub fn into_inner(self) -> String {
        self.0
    }
}

#[rocket::async_trait]
impl<'r> FromData<'r> for TextBody {
    type Error = ErrorResponse;

    async fn from_data(request: &'r Request<'_>, data: Data<'r>) -> data::Outcome<'r, Self> {
        let body = match read(request, data, "string").await {
            Ok(body) => body,
            Err(error) => return refuse(request, error),
        };
        match String::from_utf8(body) {
            Ok(text) => Outcome::Success(Self(text)),
            Err(error) => {
                let position = error.utf8_error().valid_up_to();
                let description =
                    format!("The body is not valid UTF-8 text after byte {position}.");
                refuse(request, invalid(Status::BadRequest, description))
            }
        }
    }
}

impl OpenApiFromData<'_> for TextBody {
    fn request_body(gen: &mut OpenApiGenerator) -> revolt_rocket_okapi::Result<RequestBody> {
        let text = MediaType {
            schema: Some(gen.json_schema::<String>()),
            ..MediaType::default()
        };
        let mut body = RequestBody {
            required: true,
            ..RequestBody::default()
        };
        body.content.insert("text/plain".to_owned(), text);
        Ok(body)
    }
}

/// Fails a guard and keeps `error` for the catcher, which answers with it.
fn refuse<'r, T: FromData<'r, Error = ErrorResponse>>(
    request: &Request<'_>,
    error: ErrorResponse,
) -> data::Outcome<'r, T> {
    request.local_cache(|| Some(error.clone()));
    Outcome::Error((Status::new(error.code), error))
}

/// Reads a whole body, up to the Rocket limit called `limit`.
async fn read(
    request: &Request<'_>,
    data: Data<'_>,
    limit: &str,
) -> Result<Vec<u8>, ErrorResponse> {
    let limit = request.limits().get(limit).unwrap_or(Limits::JSON);
    match data.open(limit).into_bytes().await {
        Ok(body) if body.is_complete() => Ok(body.into_inner()),
        Ok(_) => Err(ErrorResponse {
            reason: "The request body is too large".to_owned(),
            description: format!(
                "The body is larger than the limit of {limit}. Raise the limit with \
                 --max-body-size or CEDAR_AGENT_MAX_BODY_SIZE."
            ),
            code: Status::PayloadTooLarge.code,
        }),
        Err(error) => Err(invalid(
            Status::BadRequest,
            format!("Cannot read the body: {error}"),
        )),
    }
}

async fn parse_off_the_workers<T: DeserializeOwned + Send + 'static>(
    body: Vec<u8>,
) -> Result<T, ErrorResponse> {
    if body.len() <= INLINE_BYTES {
        return parse(&body);
    }
    match tokio::task::spawn_blocking(move || parse(&body)).await {
        Ok(parsed) => parsed,
        Err(error) => {
            error!("The parser of a body did not finish: {error}");
            Err(ErrorResponse {
                reason: "Internal Server Error".to_owned(),
                description: UNEXPECTED.to_owned(),
                code: Status::InternalServerError.code,
            })
        }
    }
}

fn parse<T: DeserializeOwned>(body: &[u8]) -> Result<T, ErrorResponse> {
    let error = match serde_json::from_slice(body) {
        Ok(value) => return Ok(value),
        Err(error) => error,
    };
    let position = format!("line {}, column {}", error.line(), error.column());
    let message = error.to_string();
    let suffix = format!(" at line {} column {}", error.line(), error.column());
    let message = message.strip_suffix(&suffix).unwrap_or(&message);
    match error.classify() {
        Category::Data => {
            let message = without_values(message);
            let place = match field::<T>(body) {
                Some(field) => format!("{field}, {position}"),
                None => position,
            };
            Err(invalid(
                Status::UnprocessableEntity,
                format!("The JSON body does not have the expected shape: {message} ({place})."),
            ))
        }
        Category::Syntax | Category::Eof | Category::Io => Err(invalid(
            Status::BadRequest,
            format!("The body is not valid JSON: {message} ({position})."),
        )),
    }
}

fn invalid(status: Status, description: String) -> ErrorResponse {
    ErrorResponse {
        reason: "The request content is not valid".to_owned(),
        description,
        code: status.code,
    }
}

/// Parses a rejected body again to find the path to the error, such as `[3].content`.
fn field<T: DeserializeOwned>(body: &[u8]) -> Option<String> {
    let mut json = serde_json::Deserializer::from_slice(body);
    let error = serde_path_to_error::deserialize::<_, T>(&mut json).err()?;
    let path = error.path();
    path.iter().next().map(|_| path.to_string())
}

/// Drops the value that serde quotes, as in `invalid type: string "value", expected a map`.
/// The text after the last `, expected ` and the names of our own fields are safe to keep.
fn without_values(message: &str) -> String {
    if message.starts_with("missing field `") || message.starts_with("duplicate field `") {
        return message.to_owned();
    }
    let Some((found, expected)) = message.rsplit_once(", expected ") else {
        return "unexpected value".to_owned();
    };
    let found = found.split(['`', '"']).next().unwrap_or_default();
    format!("{}, expected {expected}", found.trim_end())
}

#[cfg(test)]
mod tests {
    use std::thread;

    use serde::ser::Error;
    use serde::{Serialize, Serializer};

    use super::{without_values, JsonAnswer};

    /// Writes whether it is on another thread than the one that made it.
    struct Elsewhere(thread::ThreadId);

    impl Serialize for Elsewhere {
        fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
            serializer.serialize_bool(thread::current().id() != self.0)
        }
    }

    struct Unwritable;

    impl Serialize for Unwritable {
        fn serialize<S: Serializer>(&self, _: S) -> Result<S::Ok, S::Error> {
            Err(S::Error::custom("unwritable"))
        }
    }

    #[tokio::test]
    async fn an_answer_is_written_off_the_async_workers() {
        let source = Elsewhere(thread::current().id());
        let answer = JsonAnswer::write(source, |source| source).await;
        assert_eq!(
            answer.ok().map(|answer| answer.text).as_deref(),
            Some("true")
        );
        let answer = JsonAnswer::write(Unwritable, |source| source).await;
        let error = answer.err().map(|error| error.to_string());
        assert_eq!(
            error.as_deref(),
            Some("Cannot write the answer: unwritable")
        );
    }

    #[test]
    fn messages_lose_their_values() {
        let cases = [
            (
                r#"invalid type: string "a, expected b", expected a map"#,
                "invalid type: string, expected a map",
            ),
            (
                "invalid value: integer `-7`, expected u16",
                "invalid value: integer, expected u16",
            ),
            (
                "invalid length 1, expected a JSON object",
                "invalid length 1, expected a JSON object",
            ),
            (
                "unknown variant `a`, expected `b` or `c`",
                "unknown variant, expected `b` or `c`",
            ),
            ("missing field `id`", "missing field `id`"),
            ("cannot use a", "unexpected value"),
        ];
        for (message, expected) in cases {
            assert_eq!(without_values(message), expected);
        }
    }
}
