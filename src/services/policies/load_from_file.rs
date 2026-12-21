use std::error::Error;
use std::path::PathBuf;

use rocket::serde::json::Json;

use crate::schemas::policies::Policy;

/// Read a JSON array of Cedar policies.
///
/// # Errors
/// Returns an error for an unreadable file or invalid JSON.
pub async fn load_policies_from_file(path: PathBuf) -> Result<Json<Vec<Policy>>, Box<dyn Error>> {
    crate::services::read_json(&path).await.map(Json)
}
