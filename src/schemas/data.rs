use std::collections::{HashMap, HashSet};

use cedar_policy::entities_errors::EntitiesError;
use cedar_policy::entities_json_errors::JsonDeserializationError;
use cedar_policy::EntityUid;
use revolt_rocket_okapi::revolt_okapi::schemars::{self, JsonSchema};
use rocket::serde::json::{
    serde_json::{json, Map},
    Value,
};
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// An entity in Cedar's JSON format, with `uid`, `attrs`, `parents` and, if it has any, `tags`.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[schemars(example = "entity_example")]
pub struct Entity(#[schemars(with = "Map<String, Value>")] Value);

fn entity_example() -> Value {
    json!({
        "uid": {"type": "User", "id": "admin.2@domain.com"},
        "attrs": {},
        "parents": [{"type": "Role", "id": "Admin"}],
    })
}

/// Entities in the order and form they were submitted.
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct Entities(Vec<Entity>);

impl Entities {
    /// The number of entities. Identical copies of one entity all count.
    #[must_use]
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// Whether the list has no entity.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

/// Why a list of entities cannot be edited.
#[derive(Debug, Error)]
pub enum EditError {
    /// An entity without a valid UID.
    #[error("the entity at index {index} has no valid uid")]
    Uid {
        /// Its place in the list, counted from 0.
        index: usize,
        /// What Cedar says about the UID.
        source: Box<JsonDeserializationError>,
    },
    /// Two entities with the same UID.
    #[error("the entity {0} is given more than once")]
    Repeated(EntityUid),
}

impl Entity {
    /// The UID as submitted. Cedar also reads an entity from an array of its fields, UID first.
    fn submitted_uid(&self) -> Option<&Value> {
        match &self.0 {
            Value::Array(fields) => fields.first(),
            entity => entity.get("uid"),
        }
    }

    fn uid(&self) -> Result<EntityUid, Box<JsonDeserializationError>> {
        let uid = self.submitted_uid().cloned().unwrap_or_default();
        EntityUid::from_json(uid).map_err(Box::new)
    }

    fn has_uid(&self, uid: &EntityUid) -> bool {
        // Cedar takes several JSON forms of a UID. All hold the ID as a string, so only the few
        // entities that mention it need the full parser.
        let mentioned = self
            .submitted_uid()
            .is_some_and(|value| mentions(value, uid.id().unescaped()));
        mentioned && self.uid().is_ok_and(|own| own == *uid)
    }
}

fn mentions(value: &Value, text: &str) -> bool {
    match value {
        Value::String(string) => string == text,
        Value::Array(items) => items.iter().any(|item| mentions(item, text)),
        Value::Object(fields) => fields.values().any(|field| mentions(field, text)),
        Value::Null | Value::Bool(_) | Value::Number(_) => false,
    }
}

impl Entities {
    /// The entity with this UID, in any form that Cedar's JSON allows.
    #[must_use]
    pub fn get(&self, uid: &EntityUid) -> Option<&Entity> {
        self.0.iter().find(|entity| entity.has_uid(uid))
    }

    /// Names the first entity that alone gives the same error as the list. Cedar does not say
    /// which entity has a missing field or a value of an unknown kind, such as a fraction.
    #[must_use]
    pub fn cause_of(&self, error: &EntitiesError) -> Option<String> {
        let text = error.to_string();
        for (index, entity) in self.0.iter().enumerate() {
            let parsed = cedar_policy::Entity::from_json_value(entity.0.clone(), None);
            if parsed.is_err_and(|own| own.to_string() == text) {
                return Some(match entity.uid() {
                    Ok(uid) => format!("the entity {uid}"),
                    Err(_) => format!("the entity at index {index}"),
                });
            }
        }
        None
    }

    /// The list without the entity that has this UID.
    #[must_use]
    pub fn without(&self, uid: &EntityUid) -> Self {
        let mut kept = Vec::with_capacity(self.len());
        for entity in &self.0 {
            if !entity.has_uid(uid) {
                kept.push(entity.clone());
            }
        }
        Self(kept)
    }

    /// The list with each change in the place of the entity that has its UID, or at the end.
    ///
    /// # Errors
    /// Returns an error if a change has no valid UID or two changes have the same one.
    pub fn patched(&self, changes: &Self) -> Result<Self, EditError> {
        let mut places = HashMap::with_capacity(changes.len());
        for (index, change) in changes.0.iter().enumerate() {
            let uid = change
                .uid()
                .map_err(|source| EditError::Uid { index, source })?;
            if let Some((uid, _)) = places.remove_entry(&uid) {
                return Err(EditError::Repeated(uid));
            }
            places.insert(uid, index);
        }
        let mut placed = HashSet::with_capacity(changes.len());
        let mut list = Vec::with_capacity(self.len() + changes.len());
        for (index, entity) in self.0.iter().enumerate() {
            let uid = entity
                .uid()
                .map_err(|source| EditError::Uid { index, source })?;
            let Some(&place) = places.get(&uid) else {
                list.push(entity.clone());
                continue;
            };
            // A list can hold identical copies of an entity. The change replaces all of them.
            if placed.insert(place) {
                list.push(changes.0[place].clone());
            }
        }
        for (index, change) in changes.0.iter().enumerate() {
            if !placed.contains(&index) {
                list.push(change.clone());
            }
        }
        Ok(Self(list))
    }
}
