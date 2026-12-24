//! The files that fill the store at startup.
use std::error::Error;
use std::ffi::OsStr;
use std::path::Path;

use serde::de::DeserializeOwned;

use crate::schemas::schema::Schema;

/// Read a JSON file, such as an array of entities or an array of policies.
///
/// # Errors
/// Returns an error for an unreadable file or invalid JSON.
pub async fn read_json<T: DeserializeOwned>(path: &Path) -> Result<T, Box<dyn Error>> {
    if path.extension().is_none_or(|ext| ext != "json") {
        return Err(format!("Expected a JSON file at {}", path.display()).into());
    }
    let data = tokio::fs::read(path)
        .await
        .map_err(|error| format!("Cannot read {}: {error}", path.display()))?;
    rocket::serde::json::from_slice(&data)
        .map_err(|error| format!("Invalid JSON in {}: {error}", path.display()).into())
}

/// Read a schema: its JSON form from a `.json` file, the Cedar schema syntax from a `.cedarschema`
/// file.
///
/// # Errors
/// Returns an error for another extension, an unreadable file or a text that is not a schema.
pub async fn read_schema(path: &Path) -> Result<Schema, Box<dyn Error>> {
    let file = path.display();
    match path.extension().and_then(OsStr::to_str) {
        Some("json") => read_json(path).await,
        Some("cedarschema") => {
            let text = tokio::fs::read_to_string(path)
                .await
                .map_err(|error| format!("Cannot read {file}: {error}"))?;
            Schema::from_cedar_syntax(text)
                .await
                .map_err(|error| format!("Invalid schema in {file}: {error}").into())
        }
        Some(_) | None => Err(format!("Expected a .json or .cedarschema file at {file}").into()),
    }
}
