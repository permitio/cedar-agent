use std::error::Error;
use std::path::PathBuf;

use crate::schemas::schema::Schema;

/// Read a JSON schema.
///
/// # Errors
/// Returns an error for an unreadable file or invalid JSON.
pub async fn load_schema_from_file(path: PathBuf) -> Result<Schema, Box<dyn Error>> {
    crate::services::read_json(&path).await
}
