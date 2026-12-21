use cedar_policy::{ParseErrors, PolicyId};
use revolt_rocket_okapi::revolt_okapi::schemars::{self, JsonSchema};
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug)]
pub struct Policy {
    pub id: String,
    pub content: String,
}

impl From<&cedar_policy::Policy> for Policy {
    fn from(policy: &cedar_policy::Policy) -> Self {
        Self {
            id: policy.id().to_string(),
            content: policy.to_string(),
        }
    }
}

impl TryFrom<&Policy> for cedar_policy::Policy {
    type Error = ParseErrors;

    fn try_from(policy: &Policy) -> Result<Self, Self::Error> {
        Self::parse(Some(PolicyId::new(&policy.id)), &policy.content)
    }
}

impl Policy {
    #[must_use]
    pub fn from_policy_update(id: String, policy_update: PolicyUpdate) -> Self {
        Self {
            id,
            content: policy_update.content,
        }
    }
}

#[derive(Serialize, Deserialize, JsonSchema)]
pub struct PolicyUpdate {
    pub content: String,
}
