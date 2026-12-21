use std::error::Error;
use std::path::PathBuf;

use crate::schemas::data::Entities;

/// Read a JSON array of entities.
///
/// # Errors
/// Returns an error for an unreadable file or invalid JSON.
pub async fn load_entities_from_file(path: PathBuf) -> Result<Entities, Box<dyn Error>> {
    crate::services::read_json(&path).await
}
