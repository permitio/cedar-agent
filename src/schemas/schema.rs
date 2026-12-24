use std::fmt;

use cedar_policy::{schema_str_to_json_with_resolved_types, CedarSchemaError};
use miette::Diagnostic;
use revolt_rocket_okapi::revolt_okapi::schemars::{self, JsonSchema};
use rocket::serde::json::{
    serde_json::{json, Map},
    Value,
};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use tokio::task::JoinError;
use tracing::warn;

use crate::parsing::{check_schema, MAX_SCHEMA_DEPTH};
use crate::schemas::nesting::{self, Declaration, MAX_DECLARATION_NESTING};

/// A schema in Cedar's JSON format: an object with a field for each namespace.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[schemars(example = "example")]
pub struct Schema(#[schemars(with = "Map<String, Value>")] Value);

fn example() -> Value {
    json!({
        "": {
            "entityTypes": {"User": {}, "Document": {}},
            "actions": {
                "get": {
                    "appliesTo": {"principalTypes": ["User"], "resourceTypes": ["Document"]},
                },
            },
        },
    })
}

impl Schema {
    /// A schema that declares nothing. The store takes it as no schema.
    #[must_use]
    pub fn empty() -> Self {
        Self(json!({}))
    }

    /// Whether the schema is a JSON object, as Cedar needs it.
    #[must_use]
    pub fn is_object(&self) -> bool {
        self.0.is_object()
    }

    /// Whether the schema declares nothing.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.as_object().is_some_and(Map::is_empty)
    }

    /// Read a schema in the Cedar schema syntax and convert it to its JSON form.
    ///
    /// Logs the parser's warnings.
    ///
    /// # Errors
    /// Returns an error that names the place of the mistake if the text is not a valid schema.
    pub async fn from_cedar_syntax(text: String) -> Result<Self, SchemaSyntaxError> {
        let (schema, warnings) = tokio::task::spawn_blocking(move || convert(&text)).await??;
        for warning in warnings {
            warn!("Schema: {warning}");
        }
        Ok(schema)
    }
}

/// Convert a schema in the Cedar schema syntax to JSON, and describe the parser's warnings.
fn convert(text: &str) -> Result<(Schema, Vec<String>), SchemaSyntaxError> {
    check_schema(text)
        .map_err(|error| SchemaSyntaxError::TooDeep(Place::of(error.offset, text)))?;
    // The conversion follows neither common types nor groups, but Cedar does, so check them first.
    let (json, _) = schema_str_to_json_with_resolved_types(text)
        .map_err(|error| SchemaSyntaxError::new(&error, text))?;
    check_declarations(&json)?;
    // The conversion alone accepts some invalid schemas.
    let (_, parser_warnings) = cedar_policy::Schema::from_cedarschema_str(text)
        .map_err(|error| SchemaSyntaxError::new(&error, text))?;
    let mut warnings = Vec::new();
    for warning in parser_warnings {
        warnings.push(describe(&warning, text));
    }
    let schema = Schema(json);
    if schema.is_empty() {
        return Err(SchemaSyntaxError::Empty);
    }
    Ok((schema, warnings))
}

impl TryFrom<Schema> for cedar_policy::Schema {
    type Error = SchemaError;

    fn try_from(schema: Schema) -> Result<Self, Self::Error> {
        check_declarations(&schema.0)?;
        Ok(Self::from_json_value(schema.0)?)
    }
}

/// Why a schema in its JSON form is refused.
#[derive(Debug, Error)]
pub enum SchemaError {
    /// A declaration nests deeper than Cedar can follow safely.
    #[error(transparent)]
    TooDeep(#[from] DeclarationTooDeep),
    /// Cedar refuses the schema.
    #[error(transparent)]
    Cedar(#[from] cedar_policy::SchemaError),
}

/// A common type or an action that nests too deep together with those it refers to.
#[derive(Debug, Error)]
#[error("the {0} nests more than {MAX_DECLARATION_NESTING} levels")]
pub struct DeclarationTooDeep(Declaration);

fn check_declarations(schema: &Value) -> Result<(), DeclarationTooDeep> {
    match nesting::too_deep(schema) {
        Some(declaration) => Err(DeclarationTooDeep(declaration)),
        None => Ok(()),
    }
}

/// Why a text is not a schema in the Cedar schema syntax.
#[derive(Debug, Error)]
pub enum SchemaSyntaxError {
    /// The text holds no declaration.
    #[error("the schema declares nothing")]
    Empty,
    /// The text is the JSON form of a schema.
    #[error("the schema looks like JSON, not like the Cedar schema syntax")]
    Json,
    /// The text nests deeper than [`MAX_SCHEMA_DEPTH`] levels.
    #[error("the schema nests more than {MAX_SCHEMA_DEPTH} levels at {0}")]
    TooDeep(Place),
    /// A declaration nests deeper than Cedar can follow safely.
    #[error(transparent)]
    DeclarationTooDeep(#[from] DeclarationTooDeep),
    /// Cedar refuses the text. Holds the reason and the place.
    #[error("{0}")]
    Invalid(String),
    /// The work panicked or the runtime stopped.
    #[error("the schema was not read to the end: {0}")]
    Interrupted(#[from] JoinError),
}

impl SchemaSyntaxError {
    fn new(error: &CedarSchemaError, text: &str) -> Self {
        if let CedarSchemaError::Parse(error) = error {
            if error.suspect_json_format() {
                return Self::Json;
            }
        }
        Self::Invalid(describe(error, text))
    }
}

/// A line and a column of a text, both counted from 1. The column counts characters.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Place {
    line: usize,
    column: usize,
}

impl Place {
    fn of(offset: usize, text: &str) -> Self {
        let before = text.get(..offset).unwrap_or(text);
        let line_start = before.rfind('\n').map_or(0, |newline| newline + 1);
        Self {
            line: before.matches('\n').count() + 1,
            column: before[line_start..].chars().count() + 1,
        }
    }
}

impl fmt::Display for Place {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "line {}, column {}", self.line, self.column)
    }
}

/// The message of a Cedar diagnostic with its places in the text and its advice.
fn describe(diagnostic: &dyn Diagnostic, text: &str) -> String {
    let mut description = diagnostic.to_string();
    let mut separator = " at";
    for label in diagnostic.labels().into_iter().flatten() {
        let place = Place::of(label.offset(), text);
        description = format!("{description}{separator} {place}");
        if let Some(expected) = label.label() {
            description = format!("{description}, {expected}");
        }
        separator = " and";
    }
    if let Some(help) = diagnostic.help() {
        description = format!("{description}. {help}");
    }
    description
}
