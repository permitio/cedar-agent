use std::error::Error;
use std::path::PathBuf;

use cedar_agent::data::load_from_file::load_entities_from_file;
use cedar_agent::data::memory::MemoryDataStore;
use cedar_agent::schemas::authorization::{AuthorizationCall, AuthorizationRequest};
use cedar_agent::DataStore;
use cedar_policy::Entities;
use rocket::serde::json::{serde_json::json, Value};

use crate::services::utils;

#[tokio::test]
async fn failed_entity_update_keeps_previous_data() -> Result<(), Box<dyn Error>> {
    let store = MemoryDataStore::new();
    assert!(store.get_entities().await.is_empty());
    let updated = store.update_entities(utils::entities()?, None).await?;
    assert_eq!(updated.len(), 8);
    let failed = store
        .update_entities(utils::parse_error_entities()?, None)
        .await;
    assert!(failed.is_err());
    assert_eq!(store.get_entities().await.len(), 8);
    store.delete_entities().await;
    assert!(store.get_entities().await.is_empty());
    assert_eq!(store.entities().await, Entities::empty());
    Ok(())
}

#[tokio::test]
async fn load_entities_from_json() -> Result<(), Box<dyn Error>> {
    let entities = load_entities_from_file(PathBuf::from("examples/data.json")).await?;
    assert_eq!(entities.len(), 12);
    for path in [
        "examples/missing.json",
        "README.md",
        "missing",
        "examples/schema.json",
    ] {
        let result = load_entities_from_file(path.into()).await;
        let error = result.err().ok_or("Expected invalid file to be rejected")?;
        assert!(error.to_string().contains(path));
    }
    Ok(())
}

fn query(
    entities: Option<Value>,
    additional_entities: Option<Value>,
) -> Result<AuthorizationRequest, Box<dyn Error>> {
    AuthorizationCall {
        principal: Some(r#"User::"Test""#.into()),
        action: Some(r#"Action::"Delete""#.into()),
        resource: Some(r#"Document::"cedar-agent.pdf""#.into()),
        context: None,
        entities,
        additional_entities,
    }
    .try_into()
}

#[test]
fn omitted_and_empty_entities_are_distinct() -> Result<(), Box<dyn Error>> {
    assert_eq!(query(None, None)?.get_entities(), None);
    assert_eq!(
        query(Some(json!([])), None)?.get_entities(),
        Some(Entities::empty())
    );
    assert!(query(Some(json!({})), None).is_err());
    assert!(query(None, Some(json!({}))).is_err());
    Ok(())
}

#[test]
fn request_entities_can_extend_or_replace_stored_entities() -> Result<(), Box<dyn Error>> {
    let role = json!({"id": "Admin", "type": "Role"});
    let user = json!({
        "uid": {"id": "Test", "type": "User"},
        "attrs": {},
        "parents": [role],
    });
    let admin = json!({"uid":role, "attrs":{}, "parents":[]});
    let stored = Entities::from_json_value(json!([user]), None)?;
    let (_, extended) = query(None, Some(json!([admin])))?.get_request_entities(stored.clone())?;
    assert_eq!(
        extended,
        Entities::from_json_value(json!([user, admin]), None)?
    );
    let (_, replaced) = query(Some(json!([admin])), None)?.get_request_entities(stored)?;
    assert_eq!(replaced, Entities::from_json_value(json!([admin]), None)?);
    Ok(())
}
