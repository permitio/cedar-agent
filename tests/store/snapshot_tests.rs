use cedar_agent::schemas::schema::Schema;
use cedar_agent::Snapshot;
use cedar_policy::Entities;
use rocket::serde::json::{serde_json::json, Value};

use crate::store::{utils, TestResult};

fn role() -> Value {
    json!({"uid": {"type": "Role", "id": "Admin"}, "attrs": {}, "parents": []})
}

fn user() -> Value {
    json!({
        "uid": {"type": "User", "id": "Test"},
        "attrs": {},
        "parents": [{"type": "Role", "id": "Admin"}],
    })
}

fn stored(data: Value) -> TestResult<Snapshot> {
    let data = rocket::serde::json::serde_json::from_value(data)?;
    Ok(Snapshot::default().with_data(data)?)
}

fn parsed(entities: Value) -> TestResult<Entities> {
    Ok(Entities::from_json_value(entities, None)?)
}

#[test]
fn stored_entities_are_borrowed_unless_a_request_extends_them() -> TestResult {
    let snapshot = stored(json!([user()]))?;
    let entities = snapshot.request_entities(None, None)?;
    assert!(std::ptr::eq(&raw const *entities, snapshot.entities()));
    assert_eq!(*entities, parsed(json!([user()]))?);
    let extended = snapshot.request_entities(None, Some(json!([role()])))?;
    assert_eq!(*extended, parsed(json!([user(), role()]))?);
    assert_eq!(*snapshot.entities(), parsed(json!([user()]))?);
    Ok(())
}

#[test]
fn request_entities_replace_the_stored_ones() -> TestResult {
    let snapshot = stored(json!([user()]))?;
    let none = snapshot.request_entities(Some(json!([])), None)?;
    assert_eq!(*none, Entities::empty());
    let replaced = snapshot.request_entities(Some(json!([role()])), None)?;
    assert_eq!(*replaced, parsed(json!([role()]))?);
    let both = snapshot.request_entities(Some(json!([role()])), Some(json!([user()])))?;
    assert_eq!(*both, parsed(json!([user(), role()]))?);
    Ok(())
}

#[test]
fn malformed_and_conflicting_request_entities_are_rejected() -> TestResult {
    let snapshot = stored(json!([user()]))?;
    let malformed = json!({});
    let mut conflict = user();
    conflict["attrs"]["active"] = json!(true);
    let mut cycle = role();
    cycle["parents"] = json!([{"type": "User", "id": "Test"}]);
    let cases = [
        (Some(malformed.clone()), None, "Invalid entities"),
        (None, Some(malformed), "Invalid additional_entities"),
        (None, Some(json!([conflict])), r#"User::"Test""#),
        (None, Some(json!([cycle])), "cycle"),
    ];
    for (entities, additional, expected) in cases {
        let result = snapshot.request_entities(entities, additional);
        let text = result.err().ok_or("Expected an error")?.to_string();
        assert!(text.contains(expected), "{text}");
    }
    Ok(())
}

#[test]
fn a_change_leaves_the_snapshot_it_started_from() -> TestResult {
    let before = Snapshot::default().with_data(utils::entities()?)?;
    let after = before.with_schema(utils::schema()?)?;
    assert!(before.schema().is_none());
    assert!(before.submitted_schema().is_empty());
    assert!(after.schema().is_some());
    assert_eq!(after.submitted_data().len(), 8);
    let without = after.with_schema(Schema::empty())?;
    assert!(without.schema().is_none());
    Ok(())
}
