use cedar_policy::PolicyId;
use revolt_rocket_okapi::revolt_okapi::schemars::{self, JsonSchema};
use rocket::serde::json::{serde_json::json, Value};
use serde::{Deserialize, Serialize};

const EXAMPLE: &str = r#"permit(principal in Role::"Admin", action, resource);"#;

/// A policy or a template with its ID.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug)]
#[schemars(example = "policy_example")]
#[serde(expecting = "a JSON object")]
pub struct Policy {
    /// ID of the policy or template. Links, templates and policies share one ID space.
    pub id: String,
    /// Cedar text of one policy, or of one template with `?principal`, `?resource` or both.
    pub content: String,
}

fn policy_example() -> Value {
    json!({ "id": "admins", "content": EXAMPLE })
}

fn update_example() -> Value {
    json!({ "content": EXAMPLE })
}

impl From<&cedar_policy::Policy> for Policy {
    fn from(policy: &cedar_policy::Policy) -> Self {
        Self {
            id: id_text(policy.id()),
            content: policy.to_string(),
        }
    }
}

impl From<&cedar_policy::Template> for Policy {
    fn from(template: &cedar_policy::Template) -> Self {
        Self {
            id: id_text(template.id()),
            content: template.to_string(),
        }
    }
}

/// The ID as it was submitted. Its `Display` form escapes some characters.
pub(crate) fn id_text(id: &PolicyId) -> String {
    let id: &str = id.as_ref();
    id.to_owned()
}

impl Policy {
    /// The policy that an update of this ID describes.
    #[must_use]
    pub fn from_policy_update(id: String, policy_update: PolicyUpdate) -> Self {
        Self {
            id,
            content: policy_update.content,
        }
    }
}

/// A new text for a policy whose ID is known.
#[derive(Serialize, Deserialize, JsonSchema)]
#[schemars(example = "update_example")]
#[serde(expecting = "a JSON object")]
pub struct PolicyUpdate {
    /// Cedar text of one policy, or of one template with `?principal`, `?resource` or both.
    pub content: String,
}
