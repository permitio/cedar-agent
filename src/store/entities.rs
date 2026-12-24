use std::collections::HashMap;

use cedar_policy::EntityUid;

use crate::schemas::data::{Entities, Entity};
use crate::store::ancestors::Join;
use crate::store::{InvalidInput, Snapshot, Store, StoreError};

impl Snapshot {
    /// The submitted entity with this UID. Actions that only the schema defines are not found.
    ///
    /// # Errors
    /// Returns [`StoreError::EntityNotFound`] if no submitted entity has the UID.
    pub fn submitted_entity(&self, uid: &EntityUid) -> Result<&Entity, StoreError> {
        if self.entities().get(uid).is_none() {
            return Err(StoreError::EntityNotFound(uid.clone()));
        }
        self.submitted_data()
            .get(uid)
            .ok_or_else(|| StoreError::EntityNotFound(uid.clone()))
    }
}

impl Store {
    /// Add entities, or replace the stored ones that have the same UIDs.
    ///
    /// The edited list is read again as a whole, so the result is the same as replacing all
    /// entities with it.
    ///
    /// # Errors
    /// Returns an error if a UID is given twice, or if the edited list is invalid or does not
    /// fit the schema.
    pub async fn patch_data(&self, changes: Entities) -> Result<Entities, StoreError> {
        self.write(move |current| {
            let data = current
                .submitted_data()
                .patched(&changes)
                .map_err(|error| InvalidInput::new("Invalid entities", &error))?;
            Ok((current.with_data(data)?, changes))
        })
        .await
    }

    /// Remove one entity. Others keep it as a parent if they name it, as in a list without it.
    ///
    /// # Errors
    /// Returns [`StoreError::EntityNotFound`] if no submitted entity has the UID.
    pub async fn delete_entity(&self, uid: EntityUid) -> Result<(), StoreError> {
        self.write(move |current| {
            current.submitted_entity(&uid)?;
            let data = current.submitted_data().without(&uid);
            Ok((current.with_data(data)?, ()))
        })
        .await
    }
}

/// Add entities to those that a request already has. The same definition may be given again.
///
/// Cedar compares two definitions with all their ancestors, but `added` alone may not hold the
/// parents of its parents. So their ancestors are completed from the merged entities first.
///
/// # Errors
/// Returns an error for a cycle, or an entity that has another definition in `known`.
pub(super) fn merge(
    known: cedar_policy::Entities,
    added: &cedar_policy::Entities,
    join: Join,
) -> Result<cedar_policy::Entities, InvalidInput> {
    let rejected = |error| InvalidInput::new("Invalid additional_entities", &error);
    let mut new = Vec::new();
    let mut repeated = Vec::new();
    for entity in added.iter() {
        if known.get(&entity.uid()).is_some() {
            repeated.push(entity);
        } else {
            new.push(entity.clone());
        }
    }
    let merged = match join {
        Join::Extend => known.add_entities(new, None),
        Join::Rebuild => cedar_policy::Entities::from_entities(known.into_iter().chain(new), None),
    }
    .map_err(rejected)?;
    let mut family = HashMap::new();
    for entity in repeated {
        let uid = entity.uid();
        if merged.get(&uid).is_some_and(|known| known.deep_eq(entity)) {
            continue;
        }
        family.insert(uid, entity);
    }
    let unclear: Vec<EntityUid> = family.keys().cloned().collect();
    for uid in &unclear {
        for ancestor in added.ancestors(uid).into_iter().flatten() {
            if let (false, Some(entity)) = (family.contains_key(ancestor), merged.get(ancestor)) {
                family.insert(ancestor.clone(), entity);
            }
        }
    }
    let family = cedar_policy::Entities::from_entities(family.into_values().cloned(), None)
        .map_err(rejected)?;
    for uid in &unclear {
        let same = merged
            .get(uid)
            .zip(family.get(uid))
            .is_some_and(|(known, entity)| known.deep_eq(entity));
        if !same {
            let reason = format!("Invalid additional_entities: duplicate entity entry `{uid}`");
            return Err(InvalidInput::because(reason));
        }
    }
    Ok(merged)
}

#[cfg(test)]
#[expect(
    clippy::panic_in_result_fn,
    reason = "Tests assert outcomes after fallible setup"
)]
mod tests {
    use std::error::Error;

    use cedar_policy::Entities;
    use rocket::serde::json::{serde_json::json, Value};

    use super::{merge, Join};

    /// A hierarchy with a row, a shared ancestor and a parent that is not in the list.
    fn hierarchy() -> Vec<Value> {
        let mut entities = Vec::new();
        for (id, parents) in [
            ("a", vec!["b", "c"]),
            ("b", vec!["d"]),
            ("c", vec!["d", "outside"]),
            ("d", vec!["e"]),
            ("e", vec!["f"]),
            ("f", vec![]),
        ] {
            let mut uids = Vec::new();
            for parent in parents {
                uids.push(json!({"type": "Group", "id": parent}));
            }
            entities.push(json!({
                "uid": {"type": "Group", "id": id},
                "attrs": {"name": id},
                "tags": {"team": id},
                "parents": uids,
            }));
        }
        entities
    }

    #[test]
    fn a_split_list_joins_to_the_whole() -> Result<(), Box<dyn Error>> {
        let list = hierarchy();
        let whole = Entities::from_json_value(json!(list), None)?;
        for split in 0..1 << list.len() {
            let (mut known, mut added) = (Vec::new(), Vec::new());
            for (index, entity) in list.iter().enumerate() {
                if split >> index & 1 == 0 {
                    known.push(entity);
                } else {
                    added.push(entity);
                }
            }
            let known = Entities::from_json_value(json!(known), None)?;
            let added = Entities::from_json_value(json!(added), None)?;
            for join in [Join::Extend, Join::Rebuild] {
                let merged = merge(known.clone(), &added, join)?;
                assert!(merged.deep_eq(&whole), "{join:?} {split:b}");
            }
        }
        Ok(())
    }

    #[test]
    fn a_circle_over_both_lists_is_refused() -> Result<(), Box<dyn Error>> {
        let entity = |id: &str, parent: &str| {
            json!([{
                "uid": {"type": "Group", "id": id},
                "attrs": {},
                "parents": [{"type": "Group", "id": parent}],
            }])
        };
        let known = Entities::from_json_value(entity("a", "b"), None)?;
        let added = Entities::from_json_value(entity("b", "a"), None)?;
        for join in [Join::Extend, Join::Rebuild] {
            assert!(merge(known.clone(), &added, join).is_err(), "{join:?}");
        }
        Ok(())
    }
}
