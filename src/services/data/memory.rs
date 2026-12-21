use std::error::Error;

use async_trait::async_trait;
use cedar_policy::Schema;
use tokio::sync::RwLock;

use crate::schemas::data::Entities;
use crate::services::data::DataStore;

// Keep the submitted JSON separate because Cedar can add action entities from a schema.
#[derive(Default)]
pub struct MemoryDataStore {
    entities: RwLock<(Entities, cedar_policy::Entities)>,
}

impl MemoryDataStore {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }
}

#[async_trait]
impl DataStore for MemoryDataStore {
    async fn entities(&self) -> cedar_policy::Entities {
        self.entities.read().await.1.clone()
    }

    async fn get_entities(&self) -> Entities {
        self.entities.read().await.0.clone()
    }

    async fn delete_entities(&self) {
        *self.entities.write().await = (Entities::default(), cedar_policy::Entities::empty());
    }

    async fn update_entities(
        &self,
        entities: Entities,
        schema: Option<Schema>,
    ) -> Result<Entities, Box<dyn Error>> {
        let parsed = entities.convert_to_cedar_entities(schema.as_ref())?;
        *self.entities.write().await = (entities.clone(), parsed);
        Ok(entities)
    }
}
