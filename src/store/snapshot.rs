use std::borrow::Cow;
use std::collections::BTreeSet;
use std::sync::{Arc, OnceLock};

use cedar_policy::{
    Context, ContextJsonError, Entities, EntityUid, PartialEntities, PolicyId, PolicySet, Request,
    Schema, ValidationMode, ValidationWarning, Validator,
};
use rocket::serde::json::{serde_json::json, Value};
use tracing::warn;

use crate::schemas::numbers::{explain, UnreadableNumber};
use crate::schemas::policies::id_text;
use crate::schemas::{data, schema};
use crate::store::ancestors::{count_listed, plan_join, MAX_REQUEST_ANCESTORS};
use crate::store::branches::check_copies;
use crate::store::entities::merge;
use crate::store::{policy_set, InvalidInput};

/// A schema, policies and entities that fit together. It never changes.
///
/// The `with_` methods build the next state for a writer. They read and validate everything that
/// the change affects, so a snapshot is valid as a whole.
#[derive(Clone, Default)]
pub struct Snapshot {
    schema: Option<Arc<LoadedSchema>>,
    policies: Arc<LoadedPolicies>,
    data: Arc<data::Entities>,
    entities: Arc<LoadedEntities>,
}

/// Policies and, once a request needs it, whether partial evaluation can take them.
#[derive(Default)]
struct LoadedPolicies {
    set: PolicySet,
    partial: OnceLock<Result<(), InvalidInput>>,
}

/// Entities and, once a request needs it, their form for partial evaluation. The two stay in one
/// value, so that new entities never meet the old form.
#[derive(Default)]
struct LoadedEntities {
    concrete: Entities,
    partial: OnceLock<Result<PartialEntities, InvalidInput>>,
}

impl LoadedEntities {
    /// The form for partial evaluation, which the first call makes with `convert`. Calls at the
    /// same time wait for it, so that each does not copy all entities.
    fn partial(
        &self,
        convert: impl FnOnce(&Entities) -> Result<PartialEntities, InvalidInput>,
    ) -> Result<&PartialEntities, InvalidInput> {
        let partial = self.partial.get_or_init(|| convert(&self.concrete));
        partial.as_ref().map_err(Clone::clone)
    }
}

impl From<Entities> for LoadedEntities {
    fn from(concrete: Entities) -> Self {
        Self {
            concrete,
            partial: OnceLock::new(),
        }
    }
}

struct LoadedSchema {
    submitted: schema::Schema,
    validator: Validator,
}

impl Snapshot {
    /// The schema that decisions, policies and entities follow, if one is set.
    #[must_use]
    pub fn schema(&self) -> Option<&Schema> {
        self.schema.as_ref().map(|schema| schema.validator.schema())
    }

    /// The schema as it was submitted, or an empty one.
    #[must_use]
    pub fn submitted_schema(&self) -> schema::Schema {
        self.schema
            .as_ref()
            .map_or_else(schema::Schema::empty, |schema| schema.submitted.clone())
    }

    /// The policies, templates and links of this state.
    #[must_use]
    pub fn policies(&self) -> &PolicySet {
        &self.policies.set
    }

    /// The entities exactly as they were submitted, in order, without the actions of the schema.
    #[must_use]
    pub fn submitted_data(&self) -> &data::Entities {
        &self.data
    }

    /// The entities that a decision uses: the submitted ones and the actions of the schema.
    #[must_use]
    pub fn entities(&self) -> &Entities {
        &self.entities.concrete
    }

    /// The schema, and the entities in the form that Cedar needs for partial evaluation.
    ///
    /// The first call after a change of the entities or the schema converts all entities.
    ///
    /// # Errors
    /// Returns an error if no schema is set, if Cedar cannot convert the entities, or if it would
    /// copy too much of a policy.
    pub fn partial_view(&self) -> Result<(&Schema, &PartialEntities), InvalidInput> {
        let schema = self.schema().ok_or_else(|| {
            InvalidInput::because("Partial evaluation needs a schema, and none is set")
        })?;
        let LoadedPolicies { set, partial } = &*self.policies;
        partial.get_or_init(|| check_copies(set)).clone()?;
        let entities = self.entities.partial(|entities| {
            PartialEntities::from_concrete(entities.clone(), schema).map_err(|error| {
                InvalidInput::new("Cannot evaluate the entities partially", &error)
            })
        })?;
        Ok((schema, entities))
    }

    /// The same policies and entities under another schema. An empty schema is the same as none.
    ///
    /// # Errors
    /// Returns an error if the schema is invalid or the policies or entities do not fit it.
    pub fn with_schema(&self, submitted: schema::Schema) -> Result<Self, InvalidInput> {
        let parsed = Schema::try_from(submitted.clone())
            .map_err(|error| InvalidInput::new("Invalid schema", &error))?;
        let under = if submitted.is_empty() {
            "without the schema"
        } else {
            "with the new schema"
        };
        let schema = (!submitted.is_empty()).then(|| {
            Arc::new(LoadedSchema {
                submitted,
                validator: Validator::new(parsed),
            })
        });
        let next = Self {
            schema,
            ..self.clone()
        };
        let without_effect = next.validate(&self.policies.set).map_err(|error| {
            InvalidInput::new(format_args!("Existing policies invalid {under}"), &error)
        })?;
        let entities = next.read_entities(&self.data).map_err(|error| {
            InvalidInput::new(format_args!("Existing entities invalid {under}"), &error)
        })?;
        log_without_effect(&without_effect);
        Ok(Self {
            entities: Arc::new(entities.into()),
            ..next
        })
    }

    /// The same schema and policies with other entities.
    ///
    /// # Errors
    /// Returns an error if the entities are invalid or do not fit the schema.
    pub fn with_data(&self, data: data::Entities) -> Result<Self, InvalidInput> {
        let entities = self.read_entities(&data)?;
        Ok(Self {
            data: Arc::new(data),
            entities: Arc::new(entities.into()),
            ..self.clone()
        })
    }

    /// The same schema and entities with other policies.
    ///
    /// Only the policies that differ from the current ones are validated, because the schema has
    /// accepted the others.
    ///
    /// # Errors
    /// Returns an error if the policies do not fit the schema.
    pub fn with_policies(&self, policies: PolicySet) -> Result<Self, InvalidInput> {
        if self.schema.is_some() {
            let changed = policy_set::changes(&self.policies.set, &policies)?;
            log_without_effect(&self.validate(&changed)?);
        }
        Ok(Self {
            policies: Arc::new(LoadedPolicies {
                set: policies,
                partial: OnceLock::new(),
            }),
            ..self.clone()
        })
    }

    /// Read the context of a request, typed by the schema if one is set.
    ///
    /// # Errors
    /// Returns an error if the context is invalid or does not fit the action in the schema.
    pub fn context(
        &self,
        context: Option<Value>,
        action: &EntityUid,
    ) -> Result<Context, InvalidInput> {
        let schema = self.schema().map(|schema| (schema, action));
        let context = context.unwrap_or_else(|| json!({}));
        let number = UnreadableNumber::find(&context);
        Context::from_json_value(context, schema).map_err(|error| {
            let subject = match error {
                ContextJsonError::MissingAction(_) => "The request does not fit the schema",
                ContextJsonError::JsonDeserialization(_) | ContextJsonError::ContextCreation(_) => {
                    "Invalid context"
                }
            };
            InvalidInput::new(subject, explain(number.as_ref(), &error))
        })
    }

    /// Build a request and validate it with the schema if one is set.
    ///
    /// # Errors
    /// Returns an error if the action, a type or the context does not fit the schema.
    pub fn request(
        &self,
        principal: EntityUid,
        action: EntityUid,
        resource: EntityUid,
        context: Context,
    ) -> Result<Request, InvalidInput> {
        Request::new(principal, action, resource, context, self.schema())
            .map_err(|error| InvalidInput::new("The request does not fit the schema", &error))
    }

    /// The entities for one request: `entities` in place of the stored ones if given, extended
    /// with `additional`. The actions of the schema are always among them.
    ///
    /// The stored entities are only copied to extend them.
    ///
    /// # Errors
    /// Returns an error for entities that are invalid, conflict or do not fit the schema, or that
    /// have more than [`MAX_REQUEST_ANCESTORS`]. What is stored does not count.
    pub fn request_entities(
        &self,
        entities: Option<Value>,
        additional: Option<Value>,
    ) -> Result<Cow<'_, Entities>, InvalidInput> {
        self.request_entities_within(MAX_REQUEST_ANCESTORS, entities, additional)
    }

    fn request_entities_within(
        &self,
        mut room: usize,
        entities: Option<Value>,
        additional: Option<Value>,
    ) -> Result<Cow<'_, Entities>, InvalidInput> {
        let base = match entities {
            Some(entities) => {
                room -= count_listed(&entities, room)
                    .map_err(|error| InvalidInput::new("Invalid entities", &error))?;
                Cow::Owned(self.given_entities("entities", entities)?)
            }
            None => Cow::Borrowed(self.entities()),
        };
        let Some(additional) = additional else {
            return Ok(base);
        };
        let rejected = |error| InvalidInput::new("Invalid additional_entities", &error);
        count_listed(&additional, room).map_err(rejected)?;
        let additional = self.given_entities("additional_entities", additional)?;
        let join = plan_join(&base, &additional, room).map_err(rejected)?;
        merge(base.into_owned(), &additional, join).map(Cow::Owned)
    }

    /// Read the entities in a field of a request.
    fn given_entities(&self, field: &str, entities: Value) -> Result<Entities, InvalidInput> {
        let number = UnreadableNumber::find(&entities);
        Entities::from_json_value(entities, self.schema()).map_err(|error| {
            let cause = explain(number.as_ref(), &error);
            InvalidInput::new(format_args!("Invalid {field}"), cause)
        })
    }

    fn read_entities(&self, data: &data::Entities) -> Result<Entities, InvalidInput> {
        let entities = json!(data);
        let number = UnreadableNumber::find(&entities);
        Entities::from_json_value(entities, self.schema()).map_err(|error| {
            let cause = explain(number.as_ref(), &error);
            match data.cause_of(&error) {
                Some(entity) => {
                    InvalidInput::new(format_args!("Invalid entities: {entity}"), cause)
                }
                None => InvalidInput::new("Invalid entities", cause),
            }
        })
    }

    /// Validate policies with the schema, and return those that no valid request can satisfy.
    fn validate(&self, policies: &PolicySet) -> Result<BTreeSet<PolicyId>, InvalidInput> {
        let mut without_effect = BTreeSet::new();
        let Some(schema) = &self.schema else {
            return Ok(without_effect);
        };
        let result = schema
            .validator
            .validate(policies, ValidationMode::default());
        if !result.validation_passed() {
            let mut errors = Vec::new();
            for error in result.validation_errors() {
                errors.push(error.to_string());
            }
            return Err(InvalidInput::because(format!(
                "Policy validation failed: {}",
                errors.join("; ")
            )));
        }
        for warning in result.validation_warnings() {
            // The other warnings are about characters in strings and names, and quote them.
            if let ValidationWarning::ImpossiblePolicy(_)
            | ValidationWarning::InvalidActionApplication(_) = warning
            {
                without_effect.insert(warning.policy_id().clone());
            }
        }
        Ok(without_effect)
    }
}

fn log_without_effect(policies: &BTreeSet<PolicyId>) {
    for id in policies {
        let id = id_text(id);
        warn!("The policy {id:?} has no effect: no request that fits the schema satisfies it");
    }
}

#[cfg(test)]
#[expect(
    clippy::panic_in_result_fn,
    reason = "Tests assert outcomes after fallible setup"
)]
mod tests {
    use std::error::Error;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::thread;
    use std::time::Duration;

    use cedar_policy::PartialEntities;
    use rocket::serde::json::{serde_json::json, Value};

    use super::{InvalidInput, LoadedEntities, Snapshot};
    use crate::schemas::data::Entities;

    #[test]
    fn requests_at_the_same_time_convert_the_entities_once() {
        let entities = LoadedEntities::default();
        let conversions = AtomicUsize::new(0);
        let request = || {
            entities
                .partial(|_| {
                    conversions.fetch_add(1, Ordering::Relaxed);
                    thread::sleep(Duration::from_millis(100));
                    Ok(PartialEntities::empty())
                })
                .is_ok()
        };
        let answered = thread::scope(|scope| {
            let threads = [scope.spawn(request), scope.spawn(request)];
            threads.map(|thread| thread.join().is_ok_and(|answered| answered))
        });
        assert_eq!(answered, [true, true]);
        assert_eq!(conversions.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn a_failed_conversion_is_an_error_for_every_request() {
        let entities = LoadedEntities::default();
        for _ in 0..2 {
            let result = entities.partial(|_| Err(InvalidInput::because("unfit")));
            let error = result.err().map(|error| error.to_string());
            assert_eq!(error.as_deref(), Some("unfit"));
        }
    }

    #[test]
    fn both_lists_of_a_request_share_one_limit() -> Result<(), Box<dyn Error>> {
        let entity = |id: &str, parents: &[&str]| {
            let mut uids = Vec::new();
            for parent in parents {
                uids.push(json!({"type": "Group", "id": parent}));
            }
            json!({"uid": {"type": "Group", "id": id}, "attrs": {}, "parents": uids})
        };
        let stored: Entities = serde::Deserialize::deserialize(json!([entity("s", &["t", "u"])]))?;
        let snapshot = Snapshot::default().with_data(stored)?;
        let two = Some(json!([entity("a", &["b", "c"])]));
        let one = Some(json!([entity("d", &["e"])]));
        let below_stored = Some(json!([entity("x", &["s"])]));
        let cases: [(Option<Value>, Option<Value>, usize); 6] = [
            (None, None, 0),
            (two.clone(), None, 2),
            (None, one.clone(), 1),
            (two.clone(), one, 3),
            (None, below_stored.clone(), 3),
            (two, below_stored, 3),
        ];
        for (entities, additional, needed) in cases {
            for room in 0..5 {
                let result =
                    snapshot.request_entities_within(room, entities.clone(), additional.clone());
                assert_eq!(
                    result.is_ok(),
                    room >= needed,
                    "{entities:?} {additional:?} {room}"
                );
            }
        }
        Ok(())
    }

    /// A small generator of repeatable numbers below `limit`.
    fn random(state: &mut u64, limit: usize) -> Result<usize, Box<dyn Error>> {
        *state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        Ok(usize::try_from(*state >> 33)? % limit)
    }

    #[test]
    fn added_entities_equal_the_whole_list() -> Result<(), Box<dyn Error>> {
        let mut state = 1;
        for round in 0..150 {
            let length = 2 + random(&mut state, 60)?;
            let wide = 1 + random(&mut state, 3)?;
            let (mut whole, mut known, mut added) = (Vec::new(), Vec::new(), Vec::new());
            for index in 0..length {
                let mut parents = Vec::new();
                for _ in 0..random(&mut state, wide + 1)? {
                    // Near ones make deep hierarchies. The last are not in the list.
                    let parent = index + 1 + random(&mut state, 4)?;
                    parents.push(json!({"type": "Group", "id": parent.to_string()}));
                }
                let uid = json!({"type": "Group", "id": index.to_string()});
                let entity = json!({"uid": uid, "attrs": {"index": index}, "parents": parents});
                let place = random(&mut state, 5)?;
                if place < 3 {
                    known.push(entity.clone());
                }
                if place > 1 {
                    added.push(entity.clone());
                }
                whole.push(entity);
            }
            let stored: Entities = serde::Deserialize::deserialize(json!(known))?;
            let stored = Snapshot::default().with_data(stored)?;
            let empty = Snapshot::default();
            let expected = empty.request_entities(Some(json!(whole)), None)?;
            let added = Some(json!(added));
            for found in [
                stored.request_entities(None, added.clone())?,
                empty.request_entities(Some(json!(known)), added)?,
            ] {
                assert!(found.deep_eq(&expected), "Round {round}");
            }
        }
        Ok(())
    }
}
