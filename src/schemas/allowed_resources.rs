use std::collections::BTreeSet;

use cedar_policy::{Authorizer, Decision, PartialEntityUid, PartialRequest, Request};
use revolt_rocket_okapi::revolt_okapi::schemars::{self, JsonSchema};
use rocket::serde::json::{
    serde_json::{json, Map},
    Value,
};
use serde::{Deserialize, Serialize};

use crate::schemas::authorization::{check_evaluated, parse_type, parse_uid};
use crate::schemas::data::Entity;
use crate::store::{InvalidInput, Snapshot, StoreError};

/// A question for the resources of one type that a principal may use.
#[derive(Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(example = "call_example")]
#[serde(expecting = "a JSON object")]
pub struct AllowedResourcesCall {
    /// Cedar principal UID for this request.
    #[schemars(required)]
    pub principal: Option<String>,
    /// Cedar action UID for this request.
    #[schemars(required)]
    pub action: Option<String>,
    /// Cedar entity type of the resources to list, such as `Document`.
    #[schemars(required)]
    pub resource_type: Option<String>,
    /// Facts about the request, the same for every resource.
    #[schemars(with = "Option<Map<String, Value>>")]
    pub context: Option<Value>,
    /// Replaces the stored entities for this request only. An empty array selects no entities.
    #[schemars(with = "Option<Vec<Entity>>")]
    pub entities: Option<Value>,
    /// Extends the request's entities, or the stored entities if omitted, without persisting them.
    /// Conflicting definitions of the same entity UID are rejected.
    /// In a request, all entities together can have at most 1,000,000 ancestors, counting for each
    /// its parents, their parents and so on. The ancestors among stored entities do not count.
    #[schemars(with = "Option<Vec<Entity>>")]
    pub additional_entities: Option<Value>,
}

/// The resources that `is_authorized` allows.
#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct AllowedResources {
    /// UIDs of the allowed resources, sorted by ID.
    resources: Vec<String>,
    /// Evaluation errors of all resources, each one once. A policy that fails for a resource does
    /// not apply to it, a forbid policy too.
    errors: BTreeSet<String>,
}

fn call_example() -> Value {
    json!({
        "principal": r#"User::"viewer.1@domain.com""#,
        "action": r#"Action::"get""#,
        "resource_type": "Document",
    })
}

impl AllowedResourcesCall {
    /// List the entities of the type that `is_authorized` allows in one state of the store.
    ///
    /// # Errors
    /// Returns an error for a missing or invalid field, for a request that does not fit the schema,
    /// or if the thread's stack is too small for a policy.
    pub fn list(self, snapshot: &Snapshot) -> Result<AllowedResources, StoreError> {
        let principal = parse_uid(self.principal.as_deref(), "principal")?;
        let action = parse_uid(self.action.as_deref(), "action")?;
        let resource_type = parse_type(self.resource_type.as_deref(), "resource_type")?;
        let context = snapshot.context(self.context, &action)?;
        let unfit = "The request does not fit the schema";
        if let Some(schema) = snapshot.schema() {
            // One check for all resources, which also refuses a wrong type that has no entities.
            PartialRequest::new(
                PartialEntityUid::from_concrete(principal.clone()),
                action.clone(),
                PartialEntityUid::new(resource_type.clone(), None),
                Some(context.clone()),
                schema,
            )
            .map_err(|error| InvalidInput::new(unfit, &error))?;
        }
        let entities = snapshot.request_entities(self.entities, self.additional_entities)?;
        let authorizer = Authorizer::new();
        let mut allowed = Vec::new();
        let mut errors = BTreeSet::new();
        for entity in entities.iter() {
            let resource = entity.uid();
            if resource.type_name() != &resource_type {
                continue;
            }
            let request = Request::new(
                principal.clone(),
                action.clone(),
                resource.clone(),
                context.clone(),
                None,
            )
            .map_err(|error| InvalidInput::new(unfit, &error))?;
            let response = authorizer.is_authorized(&request, snapshot.policies(), &entities);
            check_evaluated(&response)?;
            for error in response.diagnostics().errors() {
                errors.insert(error.to_string());
            }
            if response.decision() == Decision::Allow {
                allowed.push(resource);
            }
        }
        allowed.sort_unstable();
        Ok(AllowedResources {
            resources: allowed.iter().map(ToString::to_string).collect(),
            errors,
        })
    }
}
