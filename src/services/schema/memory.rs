use async_trait::async_trait;
use cedar_policy::{Schema as CedarSchema, SchemaError};
use tokio::sync::RwLock;

use crate::schemas::schema::Schema;
use crate::services::schema::SchemaStore;

#[derive(Default)]
pub struct MemorySchemaStore {
    schema: RwLock<Option<(Schema, CedarSchema)>>,
}

impl MemorySchemaStore {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }
}

#[async_trait]
impl SchemaStore for MemorySchemaStore {
    async fn get_cedar_schema(&self) -> Option<CedarSchema> {
        self.schema
            .read()
            .await
            .as_ref()
            .map(|(_, parsed)| parsed.clone())
    }

    async fn get_internal_schema(&self) -> Schema {
        self.schema
            .read()
            .await
            .as_ref()
            .map_or_else(Schema::empty, |(schema, _)| schema.clone())
    }

    async fn update_schema(&self, schema: Schema) -> Result<Schema, SchemaError> {
        let parsed = schema.clone().try_into()?;
        *self.schema.write().await = (!schema.is_empty()).then(|| (schema.clone(), parsed));
        Ok(schema)
    }

    async fn delete_schema(&self) {
        *self.schema.write().await = None;
    }
}
