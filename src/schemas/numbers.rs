//! Finds the numbers that Cedar cannot read, because its own error does not say where they are.
use std::error::Error;

use rocket::serde::json::Value;
use thiserror::Error as ThisError;

/// What Cedar says about a fraction or a number with more than 64 bits, wherever it is.
const UNREADABLE: &str = "did not match any variant of untagged enum";

/// The place of a number that is no Cedar `Long`.
#[derive(Debug, ThisError)]
#[error("the number at `{0}` is not a whole number that fits in 64 bits")]
pub(crate) struct UnreadableNumber(String);

impl UnreadableNumber {
    /// The first such number in a JSON value.
    pub(crate) fn find(value: &Value) -> Option<Self> {
        let place = place(value)?;
        Some(Self(place.trim_start_matches('.').to_owned()))
    }
}

fn place(value: &Value) -> Option<String> {
    match value {
        Value::Number(number) => number.as_i64().is_none().then(String::new),
        Value::Array(items) => {
            for (index, item) in items.iter().enumerate() {
                if let Some(rest) = place(item) {
                    return Some(format!("[{index}]{rest}"));
                }
            }
            None
        }
        Value::Object(fields) => {
            for (name, field) in fields {
                if let Some(rest) = place(field) {
                    return Some(format!(".{name}{rest}"));
                }
            }
            None
        }
        Value::Null | Value::Bool(_) | Value::String(_) => None,
    }
}

/// The unreadable number if `error` is about it, or else `error` itself.
pub(crate) fn explain<'a>(
    number: Option<&'a UnreadableNumber>,
    error: &'a (dyn Error + 'static),
) -> &'a (dyn Error + 'static) {
    let Some(number) = number else {
        return error;
    };
    let mut cause = Some(error);
    while let Some(current) = cause {
        if current.to_string().contains(UNREADABLE) {
            return number;
        }
        cause = current.source();
    }
    error
}
