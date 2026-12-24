//! Single entities, tested over HTTP.
use std::collections::HashSet;

use cedar_policy::{EntityId, EntityTypeName, EntityUid};
use rocket::futures::future::join_all;
use rocket::http::{ContentType, Method, Status};
use rocket::local::asynchronous::Client;
use rocket::serde::json::serde_json::{from_slice, json};
use rocket::serde::json::Value;

use crate::http_tests::{client, get, policy, post, put, refusal, send, TestResult, DECIDE};
use crate::Config;

fn entity(kind: &str, id: &str, parents: &[(&str, &str)]) -> Value {
    let mut list = Vec::new();
    for (kind, id) in parents {
        list.push(json!({"type": kind, "id": id}));
    }
    json!({"uid": {"type": kind, "id": id}, "attrs": {}, "parents": list})
}

fn uid(kind: &str, id: &str) -> TestResult<String> {
    let kind: EntityTypeName = kind.parse()?;
    Ok(EntityUid::from_type_name_and_id(kind, EntityId::new(id)).to_string())
}

fn entity_path(uid: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut path = "/v1/data/".to_owned();
    for byte in uid.bytes() {
        if byte.is_ascii_alphanumeric() {
            path.push(char::from(byte));
        } else {
            path.push('%');
            path.push(char::from(HEX[usize::from(byte >> 4)]));
            path.push(char::from(HEX[usize::from(byte & 15)]));
        }
    }
    path
}

async fn patch(client: &Client, body: &Value) -> Status {
    client
        .patch("/v1/data")
        .json(body)
        .dispatch()
        .await
        .status()
}

async fn delete(client: &Client, uid: &str) -> Status {
    client.delete(entity_path(uid)).dispatch().await.status()
}

async fn stored(client: &Client) -> TestResult<Value> {
    get(client, "/v1/data").await
}

/// The error of a patch, which must be refused.
async fn patch_refusal(client: &Client, body: &Value) -> TestResult<String> {
    refusal(client, Method::Patch, "/v1/data", body).await
}

async fn add_policy(client: &Client, content: &str) -> TestResult {
    post(client, "/v1/policies", &policy("policy", content)).await?;
    Ok(())
}

async fn decide(
    client: &Client,
    principal: &str,
    action: &str,
    resource: &str,
) -> TestResult<Value> {
    let request = json!({"principal": principal, "action": action, "resource": resource});
    post(client, DECIDE, &request).await
}

#[tokio::test]
async fn patch_adds_and_replaces_in_one_request() -> TestResult {
    let client = client(Config::default()).await?;
    let alice = entity("User", "alice", &[]);
    let group = entity("Group", "staff", &[]);
    let bob = entity("User", "bob", &[]);
    let list = json!([alice, group, bob]);
    put(&client, "/v1/data", &list).await?;

    let moved = entity("Group", "staff", &[("Group", "everyone")]);
    let carol = entity("User", "carol", &[("Group", "staff")]);
    let everyone = entity("Group", "everyone", &[]);
    let changes = json!([carol, moved, everyone]);
    let response = client.patch("/v1/data").json(&changes).dispatch().await;
    assert_eq!(response.status(), Status::Ok);
    assert_eq!(response.into_json::<Value>().await, Some(changes));

    let expected = json!([alice, moved, bob, carol, everyone]);
    assert_eq!(stored(&client).await?, expected);
    add_policy(
        &client,
        "permit(principal, action, resource) when { principal in resource };",
    )
    .await?;
    let decision = decide(
        &client,
        r#"User::"carol""#,
        r#"Action::"read""#,
        r#"Group::"everyone""#,
    )
    .await?;
    assert_eq!(decision["decision"], "Allow");
    Ok(())
}

#[tokio::test]
async fn replacing_an_entity_drops_its_old_attributes_and_parents() -> TestResult {
    let client = client(Config::default()).await?;
    let mut alice = entity("User", "alice", &[("Group", "staff")]);
    alice["attrs"] = json!({"active": true, "level": 3});
    let staff = entity("Group", "staff", &[("Group", "everyone")]);
    assert_eq!(patch(&client, &json!([alice, staff])).await, Status::Ok);
    add_policy(
        &client,
        "permit(principal, action, resource) when { principal in resource };",
    )
    .await?;
    let action = r#"Action::"read""#;
    let groups = [r#"Group::"staff""#, r#"Group::"everyone""#];
    for group in groups {
        let decision = decide(&client, r#"User::"alice""#, action, group).await?;
        assert_eq!(decision["decision"], "Allow");
    }
    let bare = entity("User", "alice", &[]);
    assert_eq!(patch(&client, &json!([bare])).await, Status::Ok);
    assert_eq!(stored(&client).await?, json!([bare, staff]));
    for group in groups {
        let decision = decide(&client, r#"User::"alice""#, action, group).await?;
        assert_eq!(decision["decision"], "Deny");
    }
    Ok(())
}

#[tokio::test]
async fn an_empty_patch_changes_nothing() -> TestResult {
    let client = client(Config::default()).await?;
    let list = json!([entity("User", "alice", &[])]);
    put(&client, "/v1/data", &list).await?;
    let response = client.patch("/v1/data").json(&json!([])).dispatch().await;
    assert_eq!(response.status(), Status::Ok);
    assert_eq!(response.into_json::<Value>().await, Some(json!([])));
    assert_eq!(stored(&client).await?, list);
    Ok(())
}

#[tokio::test]
async fn a_failed_patch_changes_nothing() -> TestResult {
    let client = client(Config::default()).await?;
    let list = json!([
        entity("Group", "a", &[("Group", "b")]),
        entity("Group", "b", &[])
    ]);
    put(&client, "/v1/data", &list).await?;
    let good = entity("User", "new", &[]);

    let cycle = json!([good, entity("Group", "b", &[("Group", "a")])]);
    assert!(patch_refusal(&client, &cycle).await?.contains("cycle"));
    let own_parent = json!([good, entity("Group", "c", &[("Group", "c")])]);
    assert!(patch_refusal(&client, &own_parent).await?.contains("cycle"));

    let twice = json!([good, good]);
    let text = patch_refusal(&client, &twice).await?;
    assert!(text.contains(r#"User::"new""#), "{text}");
    let two_forms = json!([
        good,
        {"uid": {"__entity": {"type": "User", "id": "new"}}, "attrs": {}, "parents": []}
    ]);
    let text = patch_refusal(&client, &two_forms).await?;
    assert!(text.contains(r#"User::"new""#), "{text}");

    let mut bad_attribute = entity("User", "alice", &[]);
    bad_attribute["attrs"] = json!({"address": {"__extn": {"fn": "ip", "arg": "nowhere"}}});
    let mut no_parents = entity("User", "alice", &[]);
    no_parents
        .as_object_mut()
        .ok_or("Expected an object")?
        .remove("parents");
    for bad in [
        bad_attribute,
        no_parents,
        json!({"attrs": {}, "parents": []}),
        json!({"uid": null, "attrs": {}, "parents": []}),
        json!({"uid": r#"User::"alice""#, "attrs": {}, "parents": []}),
        json!({"uid": {"type": "not a type", "id": "a"}, "attrs": {}, "parents": []}),
        json!({"uid": {"type": "User", "id": 7}, "attrs": {}, "parents": []}),
        json!("User"),
        json!(null),
    ] {
        patch_refusal(&client, &json!([good, bad])).await?;
    }
    assert_eq!(stored(&client).await?, list);
    Ok(())
}

#[tokio::test]
async fn a_patch_needs_a_json_array() -> TestResult {
    let client = client(Config::default()).await?;
    for body in [r#"{"uid": 1}"#, "7", "[", ""] {
        let request = client.patch("/v1/data").header(ContentType::JSON);
        let status = request.body(body).dispatch().await.status();
        assert!(status.class().is_client_error(), "{body}: {status}");
    }
    assert_eq!(stored(&client).await?, json!([]));
    Ok(())
}

#[tokio::test]
async fn an_error_names_the_entity_that_cedar_cannot_read() -> TestResult {
    let client = client(Config::default()).await?;
    let good = entity("User", "good", &[]);
    let bad_uid = json!({"type": "User", "id": "bad"});
    for (bad, name) in [
        (json!({"uid": bad_uid, "attrs": {}}), r#"User::"bad""#),
        (
            json!({"uid": bad_uid, "attrs": null, "parents": []}),
            r#"User::"bad""#,
        ),
        (
            json!({"uid": bad_uid, "attrs": {"score": 1.5}, "parents": []}),
            r#"User::"bad""#,
        ),
        (
            json!({"uid": bad_uid, "attrs": {"score": 1_u64 << 63}, "parents": []}),
            r#"User::"bad""#,
        ),
        (json!({"attrs": {}, "parents": []}), "index 1"),
    ] {
        let list = json!([good, bad]);
        let response = client.put("/v1/data").json(&list).dispatch().await;
        assert_eq!(response.status(), Status::BadRequest);
        let error: Value = response.into_json().await.ok_or("Missing error")?;
        let text = error["description"].as_str().ok_or("Missing description")?;
        assert!(text.contains(name), "{text}");
        let text = patch_refusal(&client, &list).await?;
        assert!(text.contains(name), "{text}");
    }
    assert_eq!(stored(&client).await?, json!([]));
    Ok(())
}

#[tokio::test]
async fn a_uid_matches_in_every_json_form() -> TestResult {
    let client = client(Config::default()).await?;
    let plain = json!({"type": "App::User", "id": "alice"});
    let escaped = json!({"__entity": plain});
    // Cedar's parser also reads the type and the ID from an array.
    let array = json!(["App::User", "alice"]);
    for (first, second) in [
        (&plain, &escaped),
        (&escaped, &plain),
        (&escaped, &escaped),
        (&array, &plain),
        (&plain, &array),
    ] {
        let before = json!([{"uid": first, "attrs": {"level": 1}, "parents": []}]);
        put(&client, "/v1/data", &before).await?;
        let after = json!([{"uid": second, "attrs": {"level": 2}, "parents": []}]);
        assert_eq!(patch(&client, &after).await, Status::Ok);
        assert_eq!(stored(&client).await?, after);
        let path = entity_path(r#"App::User::"alice""#);
        let found = client.get(path).dispatch().await;
        assert_eq!(found.status(), Status::Ok);
        assert_eq!(found.into_json::<Value>().await, Some(after[0].clone()));
        let status = delete(&client, r#"App::User::"alice""#).await;
        assert_eq!(status, Status::NoContent);
        assert_eq!(stored(&client).await?, json!([]));
    }
    Ok(())
}

#[tokio::test]
async fn an_entity_in_array_form_can_be_edited() -> TestResult {
    let client = client(Config::default()).await?;
    // Cedar's parser also reads the UID, the attributes and the parents from an array.
    let array = json!([{"type": "User", "id": "alice"}, {"level": 1}, []]);
    let bob = entity("User", "bob", &[]);
    put(&client, "/v1/data", &json!([array])).await?;
    assert_eq!(patch(&client, &json!([bob])).await, Status::Ok);
    assert_eq!(stored(&client).await?, json!([array, bob]));
    let path = entity_path(r#"User::"alice""#);
    let found = client.get(path).dispatch().await;
    assert_eq!(found.into_json::<Value>().await, Some(array.clone()));

    let object = entity("User", "alice", &[]);
    assert_eq!(patch(&client, &json!([object])).await, Status::Ok);
    assert_eq!(stored(&client).await?, json!([object, bob]));
    assert_eq!(patch(&client, &json!([array])).await, Status::Ok);
    assert_eq!(delete(&client, r#"User::"alice""#).await, Status::NoContent);
    assert_eq!(stored(&client).await?, json!([bob]));
    Ok(())
}

#[tokio::test]
async fn a_uid_in_the_path_can_hold_any_character() -> TestResult {
    let client = client(Config::default()).await?;
    let ids = [
        "alice",
        "",
        r#"say "hi""#,
        "a/b//c",
        "/",
        ".",
        "..",
        "../../policies",
        r"C:\dir\",
        "שלום",
        "naïve 🦀",
        "100%",
        "%41",
        "%2F",
        "a b+c?d#e&f",
        "line\nbreak\ttab",
        "<path..>",
        "*",
        "\u{fffd}",
    ];
    for kind in ["User", "App::Admin::User"] {
        let mut list = Vec::new();
        for id in ids {
            list.push(entity(kind, id, &[]));
        }
        put(&client, "/v1/data", &json!(list)).await?;
        for id in ids {
            let path = entity_path(&uid(kind, id)?);
            let response = client.get(&path).dispatch().await;
            assert_eq!(response.status(), Status::Ok, "{path}");
            let expected = list.remove(0);
            assert_eq!(response.into_json::<Value>().await, Some(expected));
            let response = client.delete(&path).dispatch().await;
            assert_eq!(response.status(), Status::NoContent, "{path}");
            assert_eq!(stored(&client).await?, json!(list), "{path}");
            for request in [client.get(&path), client.delete(&path)] {
                assert_eq!(request.dispatch().await.status(), Status::NotFound);
            }
        }
    }
    Ok(())
}

#[tokio::test]
async fn a_malformed_uid_in_the_path_is_a_bad_request() -> TestResult {
    let client = client(Config::default()).await?;
    let list = json!([
        entity("User", "alice", &[]),
        entity("User", "\u{fffd}", &[])
    ]);
    put(&client, "/v1/data", &list).await?;
    let mut paths = vec!["/v1/data/User::%22%FF%22".to_owned()];
    for uid in [
        "alice",
        "User",
        "User::alice",
        r#"User::"alice"#,
        r#"User::"alice" "#,
        r#"User :: "alice""#,
        r#"::"alice""#,
        r#""alice""#,
        r#"User::"alice", User::"bob""#,
        r#"{"type":"User","id":"alice"}"#,
        " ",
    ] {
        paths.push(entity_path(uid));
    }
    for path in paths {
        for request in [client.get(&path), client.delete(&path)] {
            let response = request.dispatch().await;
            assert_eq!(response.status(), Status::BadRequest, "{path}");
            let error: Value = response.into_json().await.ok_or("Missing error")?;
            assert_eq!(error["code"], 400);
            assert!(error["description"]
                .as_str()
                .is_some_and(|text| text.contains("UID")));
        }
    }
    assert_eq!(stored(&client).await?, list);
    Ok(())
}

#[tokio::test]
async fn an_error_says_how_to_escape_the_id_in_the_path() -> TestResult {
    let client = client(Config::default()).await?;
    let list = json!([
        entity("User", "O'Brien", &[]),
        entity("User", "a\u{200d}b", &[])
    ]);
    put(&client, "/v1/data", &list).await?;
    for (plain, escaped) in [
        (r#"User::"O'Brien""#, r#"User::"O\'Brien""#),
        ("User::\"a\u{200d}b\"", r#"User::"a\u{200d}b""#),
    ] {
        let response = client.get(entity_path(plain)).dispatch().await;
        assert_eq!(response.status(), Status::BadRequest);
        let error: Value = response.into_json().await.ok_or("Missing error")?;
        let text = error["description"].as_str().ok_or("Missing description")?;
        assert!(text.contains(r"\'"), "{text}");
        let response = client.get(entity_path(escaped)).dispatch().await;
        assert_eq!(response.status(), Status::Ok, "{escaped}");
    }
    Ok(())
}

#[tokio::test]
async fn a_missing_entity_is_not_found() -> TestResult {
    let client = client(Config::default()).await?;
    let list = json!([entity("User", "alice", &[("Group", "staff")])]);
    put(&client, "/v1/data", &list).await?;
    for missing in [
        r#"User::"Alice""#,
        r#"Group::"staff""#,
        r#"A::User::"alice""#,
    ] {
        let path = entity_path(missing);
        for request in [client.get(&path), client.delete(&path)] {
            let response = request.dispatch().await;
            assert_eq!(response.status(), Status::NotFound);
            let error: Value = response.into_json().await.ok_or("Missing error")?;
            assert_eq!(error["code"], 404);
            assert!(error["description"]
                .as_str()
                .is_some_and(|text| text.contains(missing)));
        }
    }
    assert_eq!(stored(&client).await?, list);
    Ok(())
}

#[tokio::test]
async fn an_empty_uid_does_not_reach_the_whole_list() -> TestResult {
    let client = client(Config::default()).await?;
    let list = json!([entity("User", "alice", &[])]);
    put(&client, "/v1/data", &list).await?;
    let status = client.delete("/v1/data/").dispatch().await.status();
    assert!(status.class().is_client_error(), "{status}");
    assert_eq!(stored(&client).await?, list);
    Ok(())
}

#[tokio::test]
async fn deleting_a_parent_keeps_the_edges_of_its_children() -> TestResult {
    let client = client(Config::default()).await?;
    let list = json!([
        entity("User", "alice", &[("Group", "staff")]),
        entity("Group", "staff", &[("Group", "everyone")]),
        entity("Group", "everyone", &[]),
    ]);
    put(&client, "/v1/data", &list).await?;
    add_policy(
        &client,
        "permit(principal, action, resource) when { principal in resource };",
    )
    .await?;
    assert_eq!(
        delete(&client, r#"Group::"staff""#).await,
        Status::NoContent
    );
    assert_eq!(stored(&client).await?, json!([list[0], list[2]]));
    for (group, expected) in [("staff", "Allow"), ("everyone", "Deny")] {
        let group = uid("Group", group)?;
        let decision = decide(&client, r#"User::"alice""#, r#"Action::"read""#, &group).await?;
        assert_eq!(decision["decision"], expected, "{group}");
    }
    assert_eq!(patch(&client, &json!([list[1]])).await, Status::Ok);
    let decision = decide(
        &client,
        r#"User::"alice""#,
        r#"Action::"read""#,
        r#"Group::"everyone""#,
    )
    .await?;
    assert_eq!(decision["decision"], "Allow");
    Ok(())
}

#[tokio::test]
async fn identical_copies_in_the_stored_list_change_together() -> TestResult {
    let client = client(Config::default()).await?;
    let alice = entity("User", "alice", &[]);
    let bob = entity("User", "bob", &[]);
    let list = json!([alice, bob, alice]);
    put(&client, "/v1/data", &list).await?;
    let moved = entity("User", "alice", &[("Group", "staff")]);
    assert_eq!(patch(&client, &json!([moved])).await, Status::Ok);
    assert_eq!(stored(&client).await?, json!([moved, bob]));

    put(&client, "/v1/data", &list).await?;
    assert_eq!(delete(&client, r#"User::"alice""#).await, Status::NoContent);
    assert_eq!(stored(&client).await?, json!([bob]));
    Ok(())
}

fn schema() -> Value {
    json!({"": {
        "entityTypes": {
            "Group": {},
            "User": {
                "memberOfTypes": ["Group"],
                "shape": {"type": "Record", "attributes": {
                    "address": {"type": "Extension", "name": "ipaddr", "required": false}
                }}
            }
        },
        "actions": {
            "all": {},
            "writes": {"memberOf": [{"id": "all"}]},
            "edit": {
                "memberOf": [{"id": "writes"}],
                "appliesTo": {"principalTypes": ["User"], "resourceTypes": ["Group"]}
            }
        }
    }})
}

#[tokio::test]
async fn a_patch_is_read_and_validated_with_the_schema() -> TestResult {
    let client = client(Config::default()).await?;
    put(&client, "/v1/schema", &schema()).await?;
    let mut alice = entity("User", "alice", &[("Group", "staff")]);
    alice["attrs"] = json!({"address": "10.0.0.7"});
    assert_eq!(patch(&client, &json!([alice])).await, Status::Ok);
    add_policy(
        &client,
        concat!(
            "permit(principal is User, action, resource) when ",
            r#"{ principal has address && principal.address.isInRange(ip("10.0.0.0/8")) };"#
        ),
    )
    .await?;
    let decision = decide(
        &client,
        r#"User::"alice""#,
        r#"Action::"edit""#,
        r#"Group::"staff""#,
    )
    .await?;
    assert_eq!(decision["decision"], "Allow", "{decision}");

    let mut wrong_attribute = alice.clone();
    wrong_attribute["attrs"] = json!({"address": 7});
    let mut unknown_attribute = alice.clone();
    unknown_attribute["attrs"] = json!({"age": 7});
    for bad in [
        wrong_attribute,
        unknown_attribute,
        entity("User", "alice", &[("User", "bob")]),
        entity("Robot", "r2", &[]),
    ] {
        patch_refusal(&client, &json!([entity("Group", "new", &[]), bad])).await?;
    }
    assert_eq!(stored(&client).await?, json!([alice]));
    Ok(())
}

#[tokio::test]
async fn actions_of_the_schema_cannot_be_changed_or_deleted() -> TestResult {
    let client = client(Config::default()).await?;
    put(&client, "/v1/schema", &schema()).await?;
    let alice = entity("User", "alice", &[]);
    assert_eq!(patch(&client, &json!([alice])).await, Status::Ok);
    add_policy(
        &client,
        r#"permit(principal, action in Action::"all", resource);"#,
    )
    .await?;
    let edit = r#"Action::"edit""#;
    for request in [
        client.get(entity_path(edit)),
        client.delete(entity_path(edit)),
    ] {
        assert_eq!(request.dispatch().await.status(), Status::NotFound);
    }
    let mut with_attribute = entity("Action", "edit", &[("Action", "writes")]);
    with_attribute["attrs"] = json!({"level": 1});
    for changed in [
        entity("Action", "edit", &[]),
        entity("Action", "other", &[]),
        with_attribute,
    ] {
        patch_refusal(&client, &json!([changed])).await?;
    }
    assert_eq!(stored(&client).await?, json!([alice]));

    let same = json!([
        entity("Action", "edit", &[("Action", "writes")]),
        entity("Action", "writes", &[("Action", "all")]),
        entity("Action", "all", &[]),
    ]);
    assert_eq!(patch(&client, &same).await, Status::Ok);
    assert_eq!(
        stored(&client).await?,
        json!([alice, same[0], same[1], same[2]])
    );
    for action in ["edit", "writes", "all"] {
        let status = delete(&client, &uid("Action", action)?).await;
        assert_eq!(status, Status::NoContent, "{action}");
        let decision = decide(&client, r#"User::"alice""#, edit, r#"Group::"staff""#).await?;
        assert_eq!(decision["decision"], "Allow", "{action}");
    }
    assert_eq!(stored(&client).await?, json!([alice]));
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn concurrent_writers_lose_nothing() -> TestResult {
    let client = client(Config::default()).await?;
    let mut old = Vec::new();
    let mut additions = Vec::new();
    for index in 0..40 {
        old.push(entity("Old", &index.to_string(), &[]));
        additions.push(json!([entity("New", &index.to_string(), &[])]));
    }
    put(&client, "/v1/data", &json!(old)).await?;
    let mut writes = Vec::new();
    let mut deletions = Vec::new();
    for (index, addition) in additions.iter().enumerate() {
        writes.push(patch(&client, addition));
        let path = entity_path(&uid("Old", &index.to_string())?);
        deletions.push(client.delete(path).dispatch());
    }
    let (written, deleted) = rocket::tokio::join!(join_all(writes), join_all(deletions));
    for status in written {
        assert_eq!(status, Status::Ok);
    }
    for response in deleted {
        assert_eq!(response.status(), Status::NoContent);
    }
    let list = stored(&client).await?;
    let mut ids = HashSet::new();
    for entity in list.as_array().ok_or("Expected a list")? {
        assert_eq!(entity["uid"]["type"], "New");
        ids.insert(entity["uid"]["id"].to_string());
    }
    assert_eq!(ids.len(), 40);
    Ok(())
}

#[tokio::test]
async fn the_patch_example_adds_an_administrator_to_the_example_data() -> TestResult {
    let client = client(Config {
        schema: Some("examples/schema.json".into()),
        data: Some("examples/data.json".into()),
        policies: Some("examples/policies.json".into()),
        ..Config::default()
    })
    .await?;
    let example: Value = from_slice(&std::fs::read("examples/patch_entities.json")?)?;
    let admin = r#"User::"admin.2@domain.com""#;
    let create = r#"Action::"create""#;
    let document = r#"Document::"cedar-agent.pdf""#;
    let before = decide(&client, admin, create, document).await?;
    assert_eq!(before["decision"], "Deny");
    assert_eq!(patch(&client, &example).await, Status::Ok);
    let after = decide(&client, admin, create, document).await?;
    assert_eq!(after["decision"], "Allow");
    let path = "/v1/data/User%3A%3A%22admin.2%40domain.com%22";
    let found = client.get(path).dispatch().await;
    assert_eq!(found.into_json::<Value>().await, Some(example[0].clone()));
    let response = client.delete(path).dispatch().await;
    assert_eq!(response.status(), Status::NoContent);
    let deleted = decide(&client, admin, create, document).await?;
    assert_eq!(deleted["decision"], "Deny");
    Ok(())
}

/// A small generator (xorshift), so a failing seed can be run again.
struct Random(u64);

impl Random {
    fn below(&mut self, limit: usize) -> TestResult<usize> {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        Ok(usize::try_from(self.0 % u64::try_from(limit)?)?)
    }

    fn node(&mut self) -> TestResult<Value> {
        let kind = ["User", "Group"][self.below(2)?];
        Ok(json!({"type": kind, "id": self.below(4)?.to_string()}))
    }

    fn entity(&mut self) -> TestResult<Value> {
        let mut uid = self.node()?;
        if self.below(3)? == 0 {
            uid = json!({"__entity": uid});
        }
        let mut parents = Vec::new();
        for _ in 0..self.below(3)? {
            parents.push(self.node()?);
        }
        let attrs = if self.below(2)? == 0 {
            json!({})
        } else {
            json!({"level": self.below(3)?})
        };
        Ok(json!({"uid": uid, "attrs": attrs, "parents": parents}))
    }
}

fn plain_uid(entity: &Value) -> &Value {
    entity["uid"].get("__entity").unwrap_or(&entity["uid"])
}

fn edited(list: &[Value], changes: &[Value]) -> Vec<Value> {
    let mut result = list.to_vec();
    for change in changes {
        let place = result
            .iter()
            .position(|entity| plain_uid(entity) == plain_uid(change));
        if let Some(place) = place {
            result[place] = change.clone();
        } else {
            result.push(change.clone());
        }
    }
    result
}

async fn all_decisions(client: &Client) -> TestResult<Vec<Value>> {
    let mut nodes = Vec::new();
    for id in 0..4 {
        nodes.push(uid("User", &id.to_string())?);
        nodes.push(uid("Group", &id.to_string())?);
    }
    let mut decisions = Vec::new();
    for principal in &nodes {
        for resource in &nodes {
            decisions.push(decide(client, principal, r#"Action::"edit""#, resource).await?);
        }
    }
    Ok(decisions)
}

#[tokio::test]
async fn any_edit_equals_a_put_of_the_edited_list() -> TestResult {
    let open_schema = json!({"": {
        "entityTypes": {
            "Group": {"memberOfTypes": ["Group"], "shape": {"type": "Record", "attributes": {
                "level": {"type": "Long", "required": false}
            }}},
            "User": {"memberOfTypes": ["Group", "User"]}
        },
        "actions": {"edit": {"appliesTo": {
            "principalTypes": ["User", "Group"], "resourceTypes": ["User", "Group"]
        }}}
    }});
    let policy = concat!(
        "permit(principal, action, resource) when ",
        "{ principal in resource && !(principal has level && principal.level == 2) };"
    );
    let mut accepted = 0;
    let mut refused = 0;
    for seed in 1..=12_u64 {
        let mut random = Random(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15));
        let edited_agent = client(Config::default()).await?;
        let replaced_agent = client(Config::default()).await?;
        for agent in [&edited_agent, &replaced_agent] {
            if seed % 2 == 0 {
                put(agent, "/v1/schema", &open_schema).await?;
            }
            add_policy(agent, policy).await?;
        }
        let mut list: Vec<Value> = Vec::new();
        for step in 0..25 {
            let (expected, status) = if random.below(4)? == 0 {
                let node = random.node()?;
                let mut kept = list.clone();
                kept.retain(|entity| plain_uid(entity) != &node);
                let kind = node["type"].as_str().ok_or("Missing type")?;
                let id = node["id"].as_str().ok_or("Missing id")?;
                let status = delete(&edited_agent, &uid(kind, id)?).await;
                if kept.len() == list.len() {
                    assert_eq!(status, Status::NotFound);
                    continue;
                }
                assert_eq!(status, Status::NoContent);
                (kept, Status::Ok)
            } else {
                let mut changes: Vec<Value> = Vec::new();
                for _ in 0..=random.below(3)? {
                    let change = random.entity()?;
                    if changes
                        .iter()
                        .all(|other| plain_uid(other) != plain_uid(&change))
                    {
                        changes.push(change);
                    }
                }
                let status = patch(&edited_agent, &json!(changes)).await;
                (edited(&list, &changes), status)
            };
            let all = json!(expected);
            let (replaced, _) = send(&replaced_agent, Method::Put, "/v1/data", Some(&all)).await?;
            assert_eq!(status, replaced, "seed {seed}, step {step}");
            if status == Status::Ok {
                list = expected;
                accepted += 1;
            } else {
                refused += 1;
            }
            assert_eq!(stored(&edited_agent).await?, json!(list));
            assert_eq!(
                all_decisions(&edited_agent).await?,
                all_decisions(&replaced_agent).await?,
                "seed {seed}, step {step}"
            );
        }
    }
    assert!(accepted > 50, "Only {accepted} edits were accepted");
    assert!(refused > 20, "Only {refused} edits were refused");
    Ok(())
}
