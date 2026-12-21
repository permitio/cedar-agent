use cedar_policy::{entities_errors::EntitiesError, Schema};
use revolt_rocket_okapi::revolt_okapi::schemars::{self, JsonSchema};
use rocket::serde::json::{serde_json::json, Value};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct Entity(Value);

#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct Entities(Vec<Entity>);

impl Entities {
    #[must_use]
    pub fn len(&self) -> usize {
        self.0.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Validate the supplied entities against Cedar and the optional schema.
    ///
    /// # Errors
    /// Returns Cedar's parse or schema error if the entity set is invalid.
    pub fn convert_to_cedar_entities(
        &self,
        schema: Option<&Schema>,
    ) -> Result<cedar_policy::Entities, Box<EntitiesError>> {
        cedar_policy::Entities::from_json_value(json!(self.0), schema).map_err(Box::new)
    }
}
