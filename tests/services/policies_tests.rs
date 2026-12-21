use std::path::PathBuf;

use cedar_policy::PolicyId;

use crate::services::utils;

use cedar_agent::policies::load_from_file::load_policies_from_file;
use cedar_agent::policies::memory::MemoryPolicyStore;
use cedar_agent::schemas::policies::PolicyUpdate;
use cedar_agent::PolicyStore;

#[tokio::test]
async fn memory_tests() -> Result<(), Box<dyn std::error::Error>> {
    let store = MemoryPolicyStore::new();

    let policies = store
        .update_policies(vec![utils::approve_all_policy(None)], None)
        .await?;
    assert_eq!(policies.len(), 1);
    let duplicate_policies = store
        .update_policies(
            vec![
                utils::approve_all_policy(None),
                utils::approve_all_policy(None),
            ],
            None,
        )
        .await;
    assert!(duplicate_policies.is_err());
    let error_policies = store
        .update_policies(vec![utils::parse_error_policy()], None)
        .await;
    assert!(error_policies.is_err());

    let created_policy = store
        .create_policy(
            &utils::approve_admin_policy(Some("admin".to_string())),
            None,
        )
        .await?;
    assert_eq!(created_policy.id, "admin".to_string());
    let policy = store.get_policy("admin").await?;
    assert_eq!(policy.id, "admin".to_string());
    assert_eq!(policy.content, created_policy.content);

    let error_policy = store
        .create_policy(
            &utils::approve_admin_policy(Some("admin".to_string())),
            None,
        )
        .await;
    assert!(error_policy.is_err());
    let error_policy = store
        .create_policy(&utils::parse_error_policy(), None)
        .await;
    assert!(error_policy.is_err());

    let policies = store.get_policies().await;
    assert_eq!(policies.len(), 2);

    let updated_policy = store
        .update_policy(
            "test".to_string(),
            PolicyUpdate {
                content: utils::approve_admin_policy(None).content,
            },
            None,
        )
        .await?;
    assert_eq!(updated_policy.id, "test".to_string());
    assert_eq!(updated_policy.content, created_policy.content);

    let error_policy = store
        .update_policy(
            "test".to_string(),
            PolicyUpdate {
                content: utils::parse_error_policy().content,
            },
            None,
        )
        .await;
    assert!(error_policy.is_err());

    let deleted_policy = store.delete_policy("test").await?;
    assert_eq!(deleted_policy.id, "test".to_string());
    let missing_policy = store.get_policy("test").await;
    assert!(missing_policy.is_err());

    assert!(store.delete_policy("test").await.is_err());

    let policy_set = store.policy_set().await;
    assert!(policy_set.policy(&PolicyId::new("admin")).is_some());
    assert!(policy_set.policy(&PolicyId::new("test")).is_none());
    Ok(())
}

#[tokio::test]
async fn test_load_policies_from_file() -> Result<(), Box<dyn std::error::Error>> {
    let policies = load_policies_from_file(PathBuf::from("./examples/policies.json")).await?;
    assert_eq!(policies.len(), 3);
    assert_eq!(policies[0].id, "admins-policy".to_string());
    Ok(())
}
