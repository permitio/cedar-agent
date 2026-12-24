use std::collections::BTreeSet;
use std::str::FromStr;

use cedar_policy::{
    AuthorizationError, Authorizer, Decision, EntityTypeName, EntityUid, EvaluationError,
    ParseErrors, Response,
};
use revolt_rocket_okapi::revolt_okapi::schemars::{self, JsonSchema};
use rocket::serde::json::{
    serde_json::{json, Map},
    Value,
};
use serde::{Deserialize, Serialize};

use crate::schemas::data::Entity;
use crate::schemas::policies::id_text;
use crate::store::{InvalidInput, Snapshot, StoreError};

/// An authorization request, with the entities that count only for it.
#[derive(Debug, Serialize, Deserialize, JsonSchema)]
#[schemars(example = "call_example")]
#[serde(expecting = "a JSON object")]
pub struct AuthorizationCall {
    /// Cedar principal UID for this request.
    #[schemars(required)]
    pub principal: Option<String>,
    /// Cedar action UID for this request.
    #[schemars(required)]
    pub action: Option<String>,
    /// Cedar resource UID for this request.
    #[schemars(required)]
    pub resource: Option<String>,
    /// Facts about this request. A schema, if set, types the values and must allow them.
    #[schemars(with = "Option<Map<String, Value>>")]
    pub context: Option<Value>,
    /// Replaces the stored entities for this request only. An empty array selects no entities.
    /// The actions of the schema, if one is set, always apply.
    #[schemars(with = "Option<Vec<Entity>>")]
    pub entities: Option<Value>,
    /// Extends the request's entities, or the stored entities if omitted, without persisting them.
    /// Conflicting definitions of the same entity UID are rejected.
    /// In a request, all entities together can have at most 1,000,000 ancestors, counting for each
    /// its parents, their parents and so on. The ancestors among stored entities do not count.
    #[schemars(with = "Option<Vec<Entity>>")]
    pub additional_entities: Option<Value>,
}

fn call_example() -> Value {
    json!({
        "principal": r#"User::"admin.1@domain.com""#,
        "action": r#"Action::"create""#,
        "resource": r#"Document::"cedar-agent.pdf""#,
    })
}

impl AuthorizationCall {
    /// Whether the request carries entities, which take time to read.
    #[must_use]
    pub fn has_entities(&self) -> bool {
        self.entities.is_some() || self.additional_entities.is_some()
    }

    /// Decide the request against one state of the store.
    ///
    /// # Errors
    /// Returns an error for a missing or invalid field, a request that does not fit the schema, or
    /// a policy that did not fit the stack.
    pub fn decide(self, snapshot: &Snapshot) -> Result<AuthorizationAnswer, StoreError> {
        let principal = parse_uid(self.principal.as_deref(), "principal")?;
        let action = parse_uid(self.action.as_deref(), "action")?;
        let resource = parse_uid(self.resource.as_deref(), "resource")?;
        let context = snapshot.context(self.context, &action)?;
        let request = snapshot.request(principal, action, resource, context)?;
        let entities = snapshot.request_entities(self.entities, self.additional_entities)?;
        let response = Authorizer::new().is_authorized(&request, snapshot.policies(), &entities);
        check_evaluated(&response)?;
        Ok(response.into())
    }
}

/// Check that Cedar had the stack to evaluate every policy.
///
/// Cedar skips a policy that ends in an error, and says so in the diagnostics. That holds for an
/// error of the policy, but a decision must not depend on the stack of a thread.
///
/// # Errors
/// Returns [`StoreError::OutOfStack`] with the IDs of the policies that did not fit.
pub fn check_evaluated(response: &Response) -> Result<(), StoreError> {
    let mut ids = BTreeSet::new();
    for error in response.diagnostics().errors() {
        let AuthorizationError::PolicyEvaluationError(error) = error;
        if let EvaluationError::RecursionLimit(_) = error.inner() {
            ids.insert(id_text(error.policy_id()));
        }
    }
    if ids.is_empty() {
        return Ok(());
    }
    let ids = Vec::from_iter(ids).join("`, `");
    Err(StoreError::OutOfStack(format!("`{ids}`")))
}

/// Read the Cedar UID in a field of a request.
///
/// # Errors
/// Returns an error that names the field if it is missing or not a UID.
pub fn parse_uid(value: Option<&str>, field: &str) -> Result<EntityUid, InvalidInput> {
    parse_field(value, field, "a Cedar UID of the form Type::\"id\"")
}

/// Read the Cedar entity type in a field of a request.
///
/// # Errors
/// Returns an error that names the field if it is missing or not an entity type.
pub fn parse_type(value: Option<&str>, field: &str) -> Result<EntityTypeName, InvalidInput> {
    parse_field(value, field, "a Cedar entity type such as Document")
}

fn parse_field<T: FromStr<Err = ParseErrors>>(
    value: Option<&str>,
    field: &str,
    expected: &str,
) -> Result<T, InvalidInput> {
    let text = value.ok_or_else(|| InvalidInput::because(format!("Missing {field}")))?;
    text.parse().map_err(|error| {
        InvalidInput::new(format_args!("Invalid {field}: expected {expected}"), &error)
    })
}

/// The decision about a request.
#[derive(Debug, Serialize, Deserialize, JsonSchema)]
#[expect(
    missing_docs,
    reason = "A comment on a variant splits the enum in the OpenAPI document"
)]
pub enum DecisionRef {
    Allow,
    Deny,
}

impl From<Decision> for DecisionRef {
    fn from(decision: Decision) -> Self {
        match decision {
            Decision::Allow => Self::Allow,
            Decision::Deny => Self::Deny,
        }
    }
}

/// How Cedar came to a decision.
#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct DiagnosticsRef {
    /// IDs of the policies that contributed to the decision.
    reason: BTreeSet<String>,
    /// Evaluation errors encountered while computing the decision.
    errors: BTreeSet<String>,
}

/// The decision about a request and how Cedar came to it.
#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct AuthorizationAnswer {
    decision: DecisionRef,
    diagnostics: DiagnosticsRef,
}

impl From<Response> for AuthorizationAnswer {
    fn from(value: Response) -> Self {
        Self {
            decision: value.decision().into(),
            diagnostics: DiagnosticsRef {
                reason: value.diagnostics().reason().map(id_text).collect(),
                errors: value
                    .diagnostics()
                    .errors()
                    .map(ToString::to_string)
                    .collect(),
            },
        }
    }
}
