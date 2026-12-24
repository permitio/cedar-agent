//! A limit on the ancestors of the entities in one request.
//!
//! Cedar stores with each entity all its ancestors: its parents, their parents and so on. A short
//! list can describe many of them, so they are counted before Cedar builds them.
use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};

use cedar_policy::{Entities, EntityUid};
use rocket::serde::json::Value;
use serde::de::IgnoredAny;
use serde::Deserialize;
use thiserror::Error;

/// How many ancestors the entities of a request can have, added up over the entities.
pub const MAX_REQUEST_ANCESTORS: usize = 1_000_000;

/// The entities of a request have more ancestors than [`MAX_REQUEST_ANCESTORS`].
#[derive(Debug, PartialEq, Eq, Error)]
#[error(
    "the entities in a request can have at most {MAX_REQUEST_ANCESTORS} ancestors in total. \
     Each entity counts its parents, their parents and so on"
)]
pub struct TooManyAncestors;

/// The fields of an entity in the forms that Cedar reads, an array of the fields too.
#[derive(Deserialize)]
struct Listed<'a> {
    #[serde(borrow)]
    uid: Uid<'a>,
    #[serde(rename = "attrs")]
    _attrs: IgnoredAny,
    #[serde(borrow)]
    parents: Vec<Uid<'a>>,
    #[serde(default, rename = "tags")]
    _tags: IgnoredAny,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Uid<'a> {
    Escaped {
        #[serde(borrow, rename = "__entity")]
        uid: TypeAndId<'a>,
    },
    Plain(#[serde(borrow)] TypeAndId<'a>),
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Deserialize)]
struct TypeAndId<'a> {
    #[serde(rename = "type")]
    type_name: &'a str,
    id: &'a str,
}

impl<'a> Uid<'a> {
    fn key(&self) -> TypeAndId<'a> {
        match self {
            Self::Escaped { uid } | Self::Plain(uid) => *uid,
        }
    }
}

/// The parents of each entity, by index.
#[derive(Default)]
struct Hierarchy<'a> {
    indexes: HashMap<TypeAndId<'a>, usize>,
    parents: Vec<Vec<usize>>,
}

impl<'a> Hierarchy<'a> {
    fn index(&mut self, uid: TypeAndId<'a>) -> usize {
        let next = self.parents.len();
        let index = *self.indexes.entry(uid).or_insert(next);
        if index == next {
            self.parents.push(Vec::new());
        }
        index
    }
}

/// Count the ancestors in a JSON list of entities, up to `room`.
///
/// Skips a list that Cedar cannot read, because Cedar refuses it before it looks for ancestors.
///
/// # Errors
/// Returns an error if there are more than `room`.
pub fn count_listed(list: &Value, room: usize) -> Result<usize, TooManyAncestors> {
    let Ok(entities) = Vec::<Listed>::deserialize(list) else {
        return Ok(0);
    };
    let mut hierarchy = Hierarchy::default();
    for entity in &entities {
        let child = hierarchy.index(entity.uid.key());
        for parent in &entity.parents {
            let parent = hierarchy.index(parent.key());
            hierarchy.parents[child].push(parent);
        }
    }
    for parents in &mut hierarchy.parents {
        parents.sort_unstable();
        parents.dedup();
    }
    let mut count = 0;
    let mut pending = Vec::new();
    // The entity that last found each one, so that it counts a shared ancestor once.
    let mut found_by = vec![None; hierarchy.parents.len()];
    for entity in 0..hierarchy.parents.len() {
        pending.push(entity);
        while let Some(next) = pending.pop() {
            for &parent in &hierarchy.parents[next] {
                if found_by[parent].replace(entity) == Some(entity) {
                    continue;
                }
                count += 1;
                if count > room {
                    return Err(TooManyAncestors);
                }
                pending.push(parent);
            }
        }
    }
    Ok(count)
}

/// How Cedar adds entities to others. The result is the same, the time is not.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Join {
    /// Complete only the new entities and those below them. For each of them, Cedar reads the
    /// ancestors of all its ancestors, which takes very long for many entities in a row.
    Extend,
    /// Read all entities again, each pair of an entity and an ancestor once.
    Rebuild,
}

/// The time to rebuild one pair of an entity and an ancestor, in ancestors read by
/// [`Join::Extend`].
const REBUILT_PAIR: usize = 8;

/// Choose how `added` joins `stored`. Count the ancestors that this adds, up to `room`.
///
/// A stored entity gets some if it names an added one as its parent.
///
/// # Errors
/// Returns an error if there are more than `room`.
pub fn plan_join(
    stored: &Entities,
    added: &Entities,
    room: usize,
) -> Result<Join, TooManyAncestors> {
    let mut union = Union::new([stored, added]);
    let mut new = HashSet::new();
    let mut named = HashSet::new();
    let mut changes = Vec::new();
    let mut count = 0;
    for entity in added.iter() {
        let uid = entity.uid();
        if stored.get(&uid).is_some() {
            continue;
        }
        let mut before = 0;
        for ancestor in added.ancestors(&uid).into_iter().flatten() {
            before += 1;
            named.insert(ancestor);
        }
        let after = union.count(&uid, room - count)?;
        count += after;
        changes.push((uid.clone(), before, after));
        new.insert(uid);
    }
    let mut pairs = 0;
    for entity in stored.iter() {
        let uid = entity.uid();
        let mut before = 0;
        let mut gains = false;
        for ancestor in stored.ancestors(&uid).into_iter().flatten() {
            before += 1;
            gains |= new.contains(ancestor);
        }
        pairs += before;
        if gains {
            named.extend(stored.ancestors(&uid).into_iter().flatten());
            let after = union.count(&uid, before + room - count)?;
            count += after - before;
            changes.push((uid, before, after));
        }
    }
    let mut extend = 0;
    for (uid, before, after) in changes {
        // Cedar completes an entity a second time if another new one has it as an ancestor.
        let read = if named.contains(&uid) { after } else { before };
        extend += read * after;
    }
    if extend > (pairs + count) * REBUILT_PAIR {
        return Ok(Join::Rebuild);
    }
    Ok(Join::Extend)
}

/// The ancestors that two sets of entities have together.
struct Union<'a> {
    indexes: HashMap<EntityUid, usize>,
    uids: Vec<EntityUid>,
    /// The entity that last found each one, so that it counts a shared ancestor once.
    found_by: Vec<Option<usize>>,
    sides: [Side<'a>; 2],
}

struct Side<'a> {
    entities: &'a Entities,
    /// The ancestors of each entity in this set, once they are needed.
    ancestors: Vec<Option<Vec<usize>>>,
    /// The entity that last read each one in this set as the ancestor of another. A set knows the
    /// ancestors of an ancestor too, so they need no second look.
    read_by: Vec<Option<usize>>,
    pending: Vec<usize>,
}

impl<'a> Union<'a> {
    fn new(sets: [&'a Entities; 2]) -> Self {
        let sides = sets.map(|entities| Side {
            entities,
            ancestors: Vec::new(),
            read_by: Vec::new(),
            pending: Vec::new(),
        });
        Self {
            indexes: HashMap::new(),
            uids: Vec::new(),
            found_by: Vec::new(),
            sides,
        }
    }

    fn index(&mut self, uid: &EntityUid) -> usize {
        if let Some(&index) = self.indexes.get(uid) {
            return index;
        }
        let index = self.uids.len();
        self.indexes.insert(uid.clone(), index);
        self.uids.push(uid.clone());
        self.found_by.push(None);
        for side in &mut self.sides {
            side.ancestors.push(None);
            side.read_by.push(None);
        }
        index
    }

    fn load(&mut self, side: usize, entity: usize) {
        if self.sides[side].ancestors[entity].is_some() {
            return;
        }
        let entities = self.sides[side].entities;
        let uid = self.uids[entity].clone();
        let mut ancestors = Vec::new();
        for ancestor in entities.ancestors(&uid).into_iter().flatten() {
            ancestors.push(self.index(ancestor));
        }
        self.sides[side].ancestors[entity] = Some(ancestors);
    }

    /// Count the ancestors of one entity, up to `room`. What one set finds can have more ancestors
    /// in the other.
    fn count(&mut self, uid: &EntityUid, room: usize) -> Result<usize, TooManyAncestors> {
        let entity = self.index(uid);
        let mut count = 0;
        for side in &mut self.sides {
            side.pending = vec![entity];
        }
        while self.sides.iter().any(|side| !side.pending.is_empty()) {
            for (here, there) in [(0, 1), (1, 0)] {
                let mut batch = std::mem::take(&mut self.sides[here].pending);
                for &next in &batch {
                    self.load(here, next);
                }
                // The longest list first, since it can hold the others.
                batch.sort_unstable_by_key(|&next| {
                    Reverse(
                        self.sides[here].ancestors[next]
                            .as_ref()
                            .map_or(0, Vec::len),
                    )
                });
                for next in batch {
                    let side = &mut self.sides[here];
                    if side.read_by[next] == Some(entity) {
                        continue;
                    }
                    let mut found = Vec::new();
                    for &ancestor in side.ancestors[next].iter().flatten() {
                        side.read_by[ancestor] = Some(entity);
                        if self.found_by[ancestor].replace(entity) == Some(entity) {
                            continue;
                        }
                        count += 1;
                        if count > room {
                            return Err(TooManyAncestors);
                        }
                        found.push(ancestor);
                    }
                    self.sides[there].pending.extend(found);
                }
            }
        }
        Ok(count)
    }
}

#[cfg(test)]
#[expect(
    clippy::panic_in_result_fn,
    reason = "Tests assert outcomes after fallible setup"
)]
mod tests {
    use std::error::Error;

    use rocket::serde::json::serde_json::json;

    use super::*;

    fn entity(id: &str, parents: &[&str]) -> Value {
        let mut uids = Vec::new();
        for parent in parents {
            uids.push(json!({"type": "Group", "id": parent}));
        }
        json!({"uid": {"type": "Group", "id": id}, "attrs": {}, "parents": uids})
    }

    /// What Cedar stores for the entities.
    fn stored_by_cedar(entities: &Entities) -> usize {
        let mut count = 0;
        for entity in entities.iter() {
            count += entities
                .ancestors(&entity.uid())
                .into_iter()
                .flatten()
                .count();
        }
        count
    }

    fn lists() -> Vec<Value> {
        vec![
            json!([]),
            json!([entity("a", &[])]),
            // A parent that is not in the list, and one that is given twice.
            json!([entity("a", &["b", "b"])]),
            json!([
                entity("a", &["b"]),
                entity("b", &["c"]),
                entity("c", &["d"])
            ]),
            // Two ways to the same ancestor.
            json!([
                entity("a", &["b", "c"]),
                entity("b", &["d"]),
                entity("c", &["d"]),
                entity("d", &["e"]),
            ]),
            // An identical copy, and an ancestor that is named twice.
            json!([
                entity("a", &["b", "c"]),
                entity("a", &["b", "c"]),
                entity("b", &["c"])
            ]),
        ]
    }

    #[test]
    fn a_list_counts_what_cedar_stores() -> Result<(), Box<dyn Error>> {
        for list in lists() {
            let expected = stored_by_cedar(&Entities::from_json_value(list.clone(), None)?);
            assert_eq!(count_listed(&list, expected), Ok(expected), "{list}");
            if let Some(less) = expected.checked_sub(1) {
                assert_eq!(count_listed(&list, less), Err(TooManyAncestors), "{list}");
            }
        }
        Ok(())
    }

    #[test]
    fn every_form_of_an_entity_counts() -> Result<(), Box<dyn Error>> {
        let (user, team) = (json!(["User", "a"]), json!(["Team", "t"]));
        let escaped = json!({"__entity": {"type": "Team", "id": "t"}});
        for list in [
            json!([{"uid": user, "attrs": {}, "parents": [team]}]),
            json!([{"uid": user, "attrs": {}, "parents": [escaped], "tags": {}}]),
            json!([[user, {}, [team]]]),
            json!([[user, {}, [team], {}]]),
            json!([{"uid": user, "attrs": {}, "parents": [team, escaped], "other": 1}]),
        ] {
            let entities = Entities::from_json_value(list.clone(), None)
                .map_err(|error| format!("{list}: {error}"))?;
            assert_eq!(stored_by_cedar(&entities), 1, "{list}");
            assert_eq!(count_listed(&list, 1), Ok(1), "{list}");
            assert_eq!(count_listed(&list, 0), Err(TooManyAncestors), "{list}");
        }
        Ok(())
    }

    #[test]
    fn a_circle_counts_once_for_each_entity() {
        let list = json!([
            entity("a", &["b"]),
            entity("b", &["c"]),
            entity("c", &["a"])
        ]);
        assert_eq!(count_listed(&list, 9), Ok(9));
        assert_eq!(count_listed(&list, 8), Err(TooManyAncestors));
    }

    #[test]
    fn what_cedar_refuses_is_left_to_cedar() {
        for list in [
            json!({}),
            json!([1]),
            json!([{"uid": "User::\"a\"", "attrs": {}, "parents": []}]),
        ] {
            assert_eq!(count_listed(&list, 0), Ok(0), "{list}");
            assert!(Entities::from_json_value(list, None).is_err());
        }
    }

    #[test]
    fn added_entities_count_what_cedar_adds() -> Result<(), Box<dyn Error>> {
        let mut lists = lists();
        lists.push(json!([entity("e", &["f", "g"]), entity("x", &["a", "d"])]));
        lists.push(json!([entity("d", &["e", "f"]), entity("y", &["x"])]));
        let mut checked = 0;
        for stored in &lists {
            for added in &lists {
                let stored = Entities::from_json_value(stored.clone(), None)?;
                let added = Entities::from_json_value(added.clone(), None)?;
                // Two definitions of one entity do not join.
                let Ok(joined) = stored.clone().add_entities(added.clone(), None) else {
                    continue;
                };
                checked += 1;
                let expected = stored_by_cedar(&joined) - stored_by_cedar(&stored);
                assert!(plan_join(&stored, &added, expected).is_ok());
                if let Some(less) = expected.checked_sub(1) {
                    assert_eq!(plan_join(&stored, &added, less), Err(TooManyAncestors));
                }
            }
        }
        assert!(checked > 20, "Only {checked} pairs were checked");
        Ok(())
    }

    fn chain(length: usize) -> Value {
        let mut entities = Vec::new();
        for index in 0..length {
            entities.push(entity(&index.to_string(), &[&(index + 1).to_string()]));
        }
        json!(entities)
    }

    #[test]
    fn only_a_deep_addition_rebuilds_the_entities() -> Result<(), Box<dyn Error>> {
        let none = Entities::empty();
        let deep = Entities::from_json_value(chain(100), None)?;
        let member = json!([entity("new", &["0"])]);
        let member = Entities::from_json_value(member, None)?;
        assert_eq!(plan_join(&none, &deep, 5050), Ok(Join::Rebuild));
        assert_eq!(plan_join(&deep, &member, 101), Ok(Join::Extend));
        assert_eq!(plan_join(&none, &member, 1), Ok(Join::Extend));
        Ok(())
    }
}
