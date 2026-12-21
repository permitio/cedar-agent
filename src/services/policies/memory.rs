use std::error::Error;

use async_trait::async_trait;
use cedar_policy::{PolicyId, PolicySet, Schema, ValidationMode, Validator};
use tokio::sync::RwLock;

use crate::schemas::policies::{Policy, PolicyUpdate};
use crate::services::policies::errors::PolicyStoreError;
use crate::services::policies::PolicyStore;

fn validate(policies: &PolicySet, schema: Option<Schema>) -> Result<(), PolicyStoreError> {
    let Some(schema) = schema else {
        return Ok(());
    };
    let result = Validator::new(schema).validate(policies, ValidationMode::default());
    if !result.validation_passed() {
        let errors = result
            .validation_errors()
            .map(ToString::to_string)
            .collect::<Vec<_>>();
        return Err(PolicyStoreError::PolicyInvalid(errors.join("; ")));
    }
    Ok(())
}

#[derive(Default)]
pub struct MemoryPolicyStore {
    policies: RwLock<PolicySet>,
}

impl MemoryPolicyStore {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }
}

#[async_trait]
impl PolicyStore for MemoryPolicyStore {
    async fn policy_set(&self) -> PolicySet {
        self.policies.read().await.clone()
    }

    async fn get_policies(&self) -> Vec<Policy> {
        self.policies
            .read()
            .await
            .policies()
            .map(Policy::from)
            .collect()
    }

    async fn get_policy(&self, id: &str) -> Result<Policy, Box<dyn Error>> {
        self.policies
            .read()
            .await
            .policy(&PolicyId::new(id))
            .map(Policy::from)
            .ok_or_else(|| PolicyStoreError::PolicyNotFoundError(id.to_owned()).into())
    }

    async fn create_policy(
        &self,
        policy: &Policy,
        schema: Option<Schema>,
    ) -> Result<Policy, Box<dyn Error>> {
        let parsed = cedar_policy::Policy::try_from(policy)?;
        if schema.is_some() {
            validate(&PolicySet::from_policies([parsed.clone()])?, schema)?;
        }
        self.policies.write().await.add(parsed)?;
        Ok(policy.clone())
    }

    async fn update_policies(
        &self,
        policies: Vec<Policy>,
        schema: Option<Schema>,
    ) -> Result<Vec<Policy>, Box<dyn Error>> {
        let mut replacement = PolicySet::new();
        for policy in &policies {
            replacement.add(policy.try_into()?)?;
        }
        validate(&replacement, schema)?;
        *self.policies.write().await = replacement;
        Ok(policies)
    }

    async fn update_policy(
        &self,
        id: String,
        policy_update: PolicyUpdate,
        schema: Option<Schema>,
    ) -> Result<Policy, Box<dyn Error>> {
        let policy = Policy::from_policy_update(id, policy_update);
        let parsed = cedar_policy::Policy::try_from(&policy)?;
        let mut current = self.policies.write().await;
        let mut replacement = current.clone();
        if replacement.policy(parsed.id()).is_some() {
            replacement.remove_static(parsed.id().clone())?;
        }
        replacement.add(parsed)?;
        validate(&replacement, schema)?;
        *current = replacement;
        Ok(policy)
    }

    async fn delete_policy(&self, id: &str) -> Result<Policy, Box<dyn Error>> {
        let removed = self
            .policies
            .write()
            .await
            .remove_static(PolicyId::new(id))?;
        Ok(Policy::from(&removed))
    }
}
