use std::error::Error;
use std::path::Path;

use serde::de::DeserializeOwned;

pub mod data;
pub mod policies;
pub mod schema;

pub use data::DataStore;
pub use policies::PolicyStore;
pub use schema::SchemaStore;

async fn read_json<T: DeserializeOwned>(path: &Path) -> Result<T, Box<dyn Error>> {
    if path.extension().is_none_or(|ext| ext != "json") {
        return Err(format!("Expected a JSON file at {}", path.display()).into());
    }
    let data = tokio::fs::read(path)
        .await
        .map_err(|error| format!("Cannot read {}: {error}", path.display()))?;
    rocket::serde::json::from_slice(&data)
        .map_err(|error| format!("Invalid JSON in {}: {error}", path.display()).into())
}
