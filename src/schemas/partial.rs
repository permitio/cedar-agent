use cedar_policy::tpe_err::TpeError;
use cedar_policy::{
    Authorizer, Decision, Effect, EntityTypeName, EntityUid, PartialEntityUid, PartialRequest,
    Policy,
};
use revolt_rocket_okapi::revolt_okapi::schemars::{self, JsonSchema};
use rocket::serde::json::{
    serde_json::{json, Map},
    Value,
};
use serde::{Deserialize, Serialize};

use crate::schemas::authorization::{check_evaluated, parse_type, parse_uid, DecisionRef};
use crate::schemas::policies::id_text;
use crate::store::{InvalidInput, Snapshot, StoreError};

/// How Cedar writes an expression that always fails when it evaluates a policy partially. It is
/// not valid in a policy, so a reader would have to drop the policy.
const FAILURE: &str = "error()";
/// A valid expression that always fails in the same way.
const VALID_FAILURE: &str = "{}.error";

/// An authorization request with a principal, a resource or a context that may be unknown.
#[derive(Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(example = "call_example")]
#[serde(expecting = "a JSON object")]
pub struct PartialAuthorizationCall {
    /// Cedar principal UID. Give this or `principal_type`.
    pub principal: Option<String>,
    /// Cedar entity type of an unknown principal.
    pub principal_type: Option<String>,
    /// Cedar action UID for this request.
    #[schemars(required)]
    pub action: Option<String>,
    /// Cedar resource UID. Give this or `resource_type`.
    pub resource: Option<String>,
    /// Cedar entity type of an unknown resource.
    pub resource_type: Option<String>,
    /// The whole context. If omitted, the context is unknown. `{}` is a known, empty context.
    #[schemars(with = "Option<Map<String, Value>>")]
    pub context: Option<Value>,
}

/// The decision as far as the known parts of the request allow it.
#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct PartialAuthorizationAnswer {
    /// The decision for every value of the unknown parts, or null if it depends on them. Null is
    /// not a permission.
    decision: Option<DecisionRef>,
    /// The policies that still count while the decision is null, sorted by ID. Empty otherwise.
    residuals: Vec<Residual>,
}

/// What is left of a policy after everything known is filled in.
#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct Residual {
    /// ID of the stored policy.
    id: String,
    effect: EffectRef,
    /// The residual as Cedar text. It holds only for the action, types, context and entities of
    /// this answer.
    content: String,
    /// The same residual in Cedar's JSON policy format.
    #[schemars(with = "Map<String, Value>")]
    json: Value,
}

/// What a policy does with a request that it applies to.
#[derive(Debug, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
#[expect(
    missing_docs,
    reason = "A comment on a variant splits the enum in the OpenAPI document"
)]
pub enum EffectRef {
    Permit,
    Forbid,
}

fn call_example() -> Value {
    json!({
        "principal": r#"User::"viewer.1@domain.com""#,
        "action": r#"Action::"get""#,
        "resource_type": "Document",
        "context": {},
    })
}

impl PartialAuthorizationCall {
    /// Decide the request as far as its known parts and one state of the store allow.
    ///
    /// Call it on a thread with a stack of [`THREAD_STACK_SIZE`]. On a much smaller one Cedar can
    /// take a deep policy for one that fails, without an error.
    ///
    /// # Errors
    /// Returns an error without a schema, for a missing or invalid field, for a request that does
    /// not fit the schema, or if Cedar reports that the stack is too small for a policy.
    ///
    /// [`THREAD_STACK_SIZE`]: crate::parsing::THREAD_STACK_SIZE
    pub fn decide(self, snapshot: &Snapshot) -> Result<PartialAuthorizationAnswer, StoreError> {
        let (schema, entities) = snapshot.partial_view()?;
        let principal = Participant::read(self.principal, self.principal_type, "principal")?;
        let action = parse_uid(self.action.as_deref(), "action")?;
        let resource = Participant::read(self.resource, self.resource_type, "resource")?;
        let context = self
            .context
            .map(|context| snapshot.context(Some(context), &action))
            .transpose()?;
        let (principal, resource, context) = match (principal, resource, context) {
            (Participant::Known(principal), Participant::Known(resource), Some(context)) => {
                let request = snapshot.request(principal, action, resource, context)?;
                let authorizer = Authorizer::new();
                let answer =
                    authorizer.is_authorized(&request, snapshot.policies(), snapshot.entities());
                check_evaluated(&answer)?;
                return Ok(answer.decision().into());
            }
            unknown => unknown,
        };
        let request =
            PartialRequest::new(principal.into(), action, resource.into(), context, schema)
                .map_err(|error| {
                    InvalidInput::new("The request does not fit the schema", &error)
                })?;
        let response = snapshot
            .policies()
            .tpe(&request, entities, schema)
            .map_err(not_evaluated)?;
        if let Some(decision) = response.decision() {
            return Ok(decision.into());
        }
        // A permit that is already satisfied counts too: without it, a forbid that turns out not
        // to apply would leave nothing that allows the request.
        let mut residuals = Vec::new();
        for id in response
            .true_permits()
            .chain(response.residual_permits())
            .chain(response.residual_forbids())
        {
            if let Some(policy) = response.get_policy(id) {
                residuals.push(Residual::try_from(&policy)?);
            }
        }
        residuals.sort_unstable_by(|left, right| left.id.cmp(&right.id));
        Ok(PartialAuthorizationAnswer {
            decision: None,
            residuals,
        })
    }
}

/// Cedar says that a policy does not fit the schema, and not why, if the stack is too small.
fn not_evaluated(error: TpeError) -> StoreError {
    match error {
        TpeError::Validation(invalid) if invalid.errors().next().is_none() => {
            StoreError::OutOfStack("Cedar does not name them".to_owned())
        }
        error => InvalidInput::new("Cannot evaluate the policies partially", &error).into(),
    }
}

enum Participant {
    Known(EntityUid),
    Unknown(EntityTypeName),
}

impl Participant {
    fn read(
        uid: Option<String>,
        type_name: Option<String>,
        field: &str,
    ) -> Result<Self, InvalidInput> {
        match (uid, type_name) {
            (Some(uid), None) => parse_uid(Some(&uid), field).map(Self::Known),
            (None, Some(type_name)) => {
                parse_type(Some(&type_name), &format!("{field}_type")).map(Self::Unknown)
            }
            (Some(_), Some(_)) => Err(InvalidInput::because(format!(
                "Give {field} or {field}_type, not both"
            ))),
            (None, None) => Err(InvalidInput::because(format!(
                "Missing {field} or {field}_type"
            ))),
        }
    }
}

impl From<Participant> for PartialEntityUid {
    fn from(participant: Participant) -> Self {
        match participant {
            Participant::Known(uid) => Self::from_concrete(uid),
            Participant::Unknown(type_name) => Self::new(type_name, None),
        }
    }
}

impl From<Decision> for PartialAuthorizationAnswer {
    fn from(decision: Decision) -> Self {
        Self {
            decision: Some(decision.into()),
            residuals: Vec::new(),
        }
    }
}

impl TryFrom<&Policy> for Residual {
    type Error = InvalidInput;

    fn try_from(policy: &Policy) -> Result<Self, Self::Error> {
        let id = id_text(policy.id());
        let mut json = policy.to_json().map_err(|error| {
            InvalidInput::new(
                format_args!("Cannot write what is left of policy `{id}`"),
                &error,
            )
        })?;
        if let Some(conditions) = json.get_mut("conditions") {
            replace_failures_in_json(conditions);
        }
        Ok(Self {
            id,
            effect: match policy.effect() {
                Effect::Permit => EffectRef::Permit,
                Effect::Forbid => EffectRef::Forbid,
            },
            content: replace_failures_in_text(&policy.to_string()),
            json,
        })
    }
}

// Neither function calls itself: a policy can be nested deeply.
fn replace_failures_in_json(conditions: &mut Value) {
    let failure = json!({"error": []});
    let mut pending = vec![conditions];
    while let Some(value) = pending.pop() {
        if *value == failure {
            *value = json!({".": {"left": {"Record": {}}, "attr": "error"}});
            continue;
        }
        if let Value::Object(fields) = value {
            pending.extend(fields.values_mut());
        } else if let Value::Array(values) = value {
            pending.extend(values);
        }
    }
}

fn replace_failures_in_text(policy: &str) -> String {
    let mut replaced = String::with_capacity(policy.len());
    let mut rest = policy;
    while let Some(start) = rest.find(['"', 'e']) {
        let (before, found) = rest.split_at(start);
        replaced.push_str(before);
        let length = if let Some(after) = found.strip_prefix(FAILURE) {
            replaced.push_str(VALID_FAILURE);
            rest = after;
            continue;
        } else if found.starts_with('"') {
            string_length(found)
        } else {
            1
        };
        let (kept, after) = found.split_at(length);
        replaced.push_str(kept);
        rest = after;
    }
    replaced.push_str(rest);
    replaced
}

/// The length of the string literal at the start of `text`, with its quotes.
fn string_length(text: &str) -> usize {
    let mut escaped = false;
    for (index, character) in text.char_indices().skip(1) {
        if escaped {
            escaped = false;
        } else if character == '\\' {
            escaped = true;
        } else if character == '"' {
            return index + 1;
        }
    }
    text.len()
}
