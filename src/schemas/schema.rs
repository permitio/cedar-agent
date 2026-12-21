use revolt_rocket_okapi::revolt_okapi::schemars::{self, JsonSchema};
use rocket::serde::json::{serde_json::json, Value};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct Schema(Value);

impl Schema {
    #[must_use]
    pub fn empty() -> Self {
        Self(json!({}))
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0
            .as_object()
            .is_some_and(rocket::serde::json::serde_json::Map::is_empty)
    }
}

impl TryFrom<Schema> for cedar_policy::Schema {
    type Error = cedar_policy::SchemaError;

    fn try_from(schema: Schema) -> Result<Self, Self::Error> {
        Self::from_json_value(schema.0)
    }
}
