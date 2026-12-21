use std::collections::BTreeSet;
use std::error::Error;

use cedar_policy::{
    entities_errors::EntitiesError, Context, Decision, Entities, EntityUid, Request, Response,
};
use revolt_rocket_okapi::revolt_okapi::schemars::{self, JsonSchema};
use rocket::serde::json::Value;
use serde::{Deserialize, Serialize};

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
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
    pub context: Option<Value>,
    /// Replaces the stored entities for this request only. An empty array selects no entities.
    pub entities: Option<Value>,
    /// Extends the request's entities, or the stored entities if omitted, without persisting them.
    /// Conflicting definitions of the same entity UID are rejected.
    pub additional_entities: Option<Value>,
}

pub struct AuthorizationRequest {
    request: Request,
    entities: Option<Entities>,
    additional_entities: Option<Entities>,
}

impl AuthorizationRequest {
    #[must_use]
    pub fn new(
        request: Request,
        entities: Option<Entities>,
        additional_entities: Option<Entities>,
    ) -> Self {
        Self {
            request,
            entities,
            additional_entities,
        }
    }

    #[must_use]
    pub fn get_entities(self) -> Option<Entities> {
        self.entities
    }

    /// Resolve the entity set for a single authorization decision.
    ///
    /// # Errors
    /// Returns an error for conflicting entities or invalid parent relationships.
    pub fn get_request_entities(
        self,
        stored_entities: Entities,
    ) -> Result<(Request, Entities), Box<EntitiesError>> {
        let base = self.entities.unwrap_or(stored_entities);
        let entities = if let Some(extra) = self.additional_entities {
            base.add_entities(extra.iter().cloned(), None)?
        } else {
            base
        };
        Ok((self.request, entities))
    }
}

fn uid(value: Option<&str>, field: &str) -> Result<EntityUid, Box<dyn Error>> {
    let raw = value.ok_or_else(|| format!("Missing {field}"))?;
    raw.parse()
        .map_err(|error| format!("Invalid {field}: {error}").into())
}

impl TryFrom<AuthorizationCall> for AuthorizationRequest {
    type Error = Box<dyn Error>;

    fn try_from(call: AuthorizationCall) -> Result<Self, Self::Error> {
        let context = call
            .context
            .map(|json| Context::from_json_value(json, None).map_err(Box::new))
            .transpose()?
            .unwrap_or_else(Context::empty);
        let request = Request::new(
            uid(call.principal.as_deref(), "principal")?,
            uid(call.action.as_deref(), "action")?,
            uid(call.resource.as_deref(), "resource")?,
            context,
            None,
        )?;
        let parse = |json| Entities::from_json_value(json, None).map_err(Box::new);
        Ok(Self {
            request,
            entities: call.entities.map(parse).transpose()?,
            additional_entities: call.additional_entities.map(parse).transpose()?,
        })
    }
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub enum DecisionRef {
    Allow,
    Deny,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct DiagnosticsRef {
    /// IDs of the policies that contributed to the decision.
    reason: BTreeSet<String>,
    /// Evaluation errors encountered while computing the decision.
    errors: BTreeSet<String>,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct AuthorizationAnswer {
    decision: DecisionRef,
    diagnostics: DiagnosticsRef,
}

impl From<Response> for AuthorizationAnswer {
    fn from(value: Response) -> Self {
        Self {
            decision: match value.decision() {
                Decision::Allow => DecisionRef::Allow,
                Decision::Deny => DecisionRef::Deny,
            },
            diagnostics: DiagnosticsRef {
                reason: value
                    .diagnostics()
                    .reason()
                    .map(ToString::to_string)
                    .collect(),
                errors: value
                    .diagnostics()
                    .errors()
                    .map(ToString::to_string)
                    .collect(),
            },
        }
    }
}
