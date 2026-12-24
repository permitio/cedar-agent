//! What a schema checks when policies, templates, links or the schema itself change.
use cedar_agent::schemas::links::Link;
use cedar_agent::schemas::policies::Policy;
use cedar_agent::schemas::schema::Schema;
use cedar_agent::store::policy_set;
use cedar_agent::Snapshot;

use crate::store::utils::{self, Log};
use crate::store::TestResult;

const VIEW: &str =
    r#"permit(principal == ?principal, action == Action::"document:get", resource);"#;
/// A resource is never a role in the schema of these tests.
const NEVER: &str = r#"forbid(principal, action, resource == Role::"Editor");"#;

fn policy(id: &str, content: &str) -> Policy {
    Policy {
        id: id.to_owned(),
        content: content.to_owned(),
    }
}

fn link(id: &str, principal: &str) -> Link {
    Link {
        id: id.to_owned(),
        template_id: "view".to_owned(),
        principal: Some(principal.to_owned()),
        resource: None,
    }
}

fn put(snapshot: &Snapshot, id: &str, content: &str) -> TestResult<Snapshot> {
    let next = policy_set::put_policy(snapshot.policies(), &policy(id, content))?;
    Ok(snapshot.with_policies(next)?)
}

fn add_link(snapshot: &Snapshot, id: &str, principal: &str) -> TestResult<Snapshot> {
    let (next, _) = policy_set::create_link(snapshot.policies(), &link(id, principal))?;
    Ok(snapshot.with_policies(next)?)
}

fn with_schema() -> TestResult<Snapshot> {
    Ok(Snapshot::default().with_schema(utils::schema()?)?)
}

/// Check that the log holds one warning for each of these policies, in this order.
fn assert_warned(log: &Log, ids: &[&str]) -> TestResult {
    let text = log.take()?;
    assert_eq!(text.lines().count(), ids.len(), "{text}");
    for (line, id) in text.lines().zip(ids) {
        for part in ["WARN", "has no effect", &format!("{id:?}")] {
            assert!(line.contains(part), "{line} lacks {part}");
        }
    }
    Ok(())
}

#[test]
fn a_policy_that_never_applies_is_logged_when_it_changes() -> TestResult {
    let (log, _recording) = Log::record();
    let snapshot = with_schema()?;
    let snapshot = put(&snapshot, "all", "permit(principal, action, resource);")?;
    assert_warned(&log, &[])?;
    let snapshot = put(&snapshot, "never\n", NEVER)?;
    assert_warned(&log, &["never\n"])?;
    let snapshot = put(&snapshot, "never\n", NEVER)?;
    let snapshot = put(&snapshot, "other", "permit(principal, action, resource);")?;
    assert_warned(&log, &[])?;
    let content = "forbid(principal, action, resource) when { false };";
    put(&snapshot, "never\n", content)?;
    assert_warned(&log, &["never\n"])
}

#[test]
fn a_link_that_never_applies_is_logged_when_it_or_its_template_changes() -> TestResult {
    let (log, _recording) = Log::record();
    let snapshot = put(&with_schema()?, "view", VIEW)?;
    let snapshot = add_link(&snapshot, "alice", r#"User::"alice""#)?;
    assert_warned(&log, &[])?;
    let snapshot = add_link(&snapshot, "document", r#"ResourceType::"document""#)?;
    assert_warned(&log, &["document"])?;
    let snapshot = add_link(&snapshot, "bob", r#"User::"bob""#)?;
    assert_warned(&log, &[])?;
    let content = VIEW.replace("document:get", "document:list");
    put(&snapshot, "view", &content)?;
    assert_warned(&log, &["document"])
}

#[test]
fn a_new_schema_logs_every_policy_that_never_applies() -> TestResult {
    let (log, _recording) = Log::record();
    let mut snapshot = put(&Snapshot::default(), "view", VIEW)?;
    snapshot = put(&snapshot, "never", NEVER)?;
    snapshot = add_link(&snapshot, "document", r#"ResourceType::"document""#)?;
    assert_warned(&log, &[])?;
    let snapshot = snapshot.with_schema(utils::schema()?)?;
    assert_warned(&log, &["document", "never"])?;
    snapshot.with_schema(Schema::empty())?;
    assert_warned(&log, &[])
}

#[test]
fn a_refused_change_logs_no_policy() -> TestResult {
    let (log, _recording) = Log::record();
    let snapshot = put(&with_schema()?, "never", NEVER)?;
    log.take()?;
    let policies = [
        policy("new", NEVER),
        policy(
            "wrong",
            r#"permit(principal == Robot::"r2", action, resource);"#,
        ),
    ];
    let (next, _) = policy_set::replace_policies(snapshot.policies(), &policies)?;
    let error = snapshot
        .with_policies(next)
        .err()
        .ok_or("Expected an error")?;
    assert!(error.to_string().contains("Robot"), "{error}");
    let data = rocket::serde::json::from_str(
        r#"[{"uid": {"type": "Robot", "id": "r2"}, "attrs": {}, "parents": []}]"#,
    )?;
    let snapshot = put(&Snapshot::default().with_data(data)?, "never", NEVER)?;
    assert!(snapshot.with_schema(utils::schema()?).is_err());
    assert_warned(&log, &[])
}

/// A write checks only what it changes, so each kind of change needs its own check.
#[test]
fn each_kind_of_change_is_checked() -> TestResult {
    let mut snapshot = put(&with_schema()?, "view", VIEW)?;
    snapshot = put(&snapshot, "no-links", VIEW)?;
    snapshot = put(&snapshot, "all", "permit(principal, action, resource);")?;
    snapshot = add_link(&snapshot, "alice", r#"User::"alice""#)?;
    let unknown = |text: &str| text.replace("document:get", "fly");
    let static_policy = r#"permit(principal, action == Action::"document:get", resource);"#;
    for (id, content) in [
        ("view", unknown(VIEW)),
        ("no-links", unknown(VIEW)),
        ("all", unknown(static_policy)),
        ("new-template", unknown(VIEW)),
        ("new-policy", unknown(static_policy)),
    ] {
        let error = put(&snapshot, id, &content)
            .err()
            .ok_or("Expected an error")?;
        for part in [id, "fly"] {
            assert!(error.to_string().contains(part), "{error} lacks {part}");
        }
    }
    let error = add_link(&snapshot, "robot", r#"Robot::"r2""#);
    let error = error.err().ok_or("Expected an error")?.to_string();
    assert!(
        error.contains("robot") && error.contains("Robot"),
        "{error}"
    );
    Ok(())
}

#[test]
fn an_error_names_every_policy_that_does_not_fit() -> TestResult {
    let robot = |effect| format!(r#"{effect}(principal == Robot::"r2", action, resource);"#);
    let policies = [
        policy("first", &robot("permit")),
        policy("good", "permit(principal, action, resource);"),
        policy("second", &robot("forbid")),
    ];
    let snapshot = with_schema()?;
    let (next, _) = policy_set::replace_policies(snapshot.policies(), &policies)?;
    let error = snapshot
        .with_policies(next)
        .err()
        .ok_or("Expected an error")?
        .to_string();
    assert!(
        error.contains("first") && error.contains("second"),
        "{error}"
    );
    assert!(!error.contains("good"), "{error}");
    Ok(())
}
