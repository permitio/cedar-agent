//! The stored state and the schema, tested over HTTP.
use std::panic::resume_unwind;

use rocket::http::{Method, Status};
use rocket::local::asynchronous::Client;
use rocket::response::Responder;
use rocket::serde::json::{serde_json, serde_json::json, Value};

use crate::errors::response::AgentError;
use crate::http_tests::{
    accepted, client, delete, get, post, put, refusal, send, TestResult, DECIDE,
};
use crate::store::run_blocking;
use crate::Config;

/// An agent with a schema, and a permit for everything but the actions in `writes`.
async fn guarded(schema: &Value) -> TestResult<Client> {
    let client = client(Config::default()).await?;
    put(&client, "/v1/schema", schema).await?;
    put(&client, "/v1/policies", &guard()).await?;
    Ok(client)
}

/// The decision for alice, who edits the notes, with `fields` added to the request.
async fn decide(client: &Client, fields: &Value) -> TestResult<String> {
    let answer = post(client, DECIDE, &decision(fields)?).await?;
    assert_eq!(answer["diagnostics"]["errors"], json!([]));
    Ok(answer["decision"]
        .as_str()
        .ok_or("Missing decision")?
        .into())
}

fn decision(fields: &Value) -> TestResult<Value> {
    let mut request = json!({
        "principal": r#"User::"alice""#,
        "action": r#"Action::"edit""#,
        "resource": r#"Doc::"notes""#,
    });
    for (name, value) in fields.as_object().ok_or("Expected an object")? {
        request[name] = value.clone();
    }
    Ok(request)
}

/// A schema in which the action `edit` belongs to the action group `group`.
fn schema(group: &str) -> Value {
    let attributes = json!({
        "ip": {"type": "Extension", "name": "ipaddr", "required": false},
        "manager": {"type": "Entity", "name": "User", "required": false},
    });
    let shape = json!({"type": "Record", "attributes": attributes});
    json!({"": {
        "entityTypes": {"User": {"shape": shape}, "Doc": {}, "Robot": {}},
        "actions": {
            group: {},
            "edit": {
                "memberOf": [{"id": group}],
                "appliesTo": {
                    "principalTypes": ["User"],
                    "resourceTypes": ["Doc"],
                    "context": shape,
                },
            },
        },
    }})
}

fn guard() -> Value {
    let forbid = r#"forbid(principal, action in Action::"writes", resource);"#;
    json!([
        {"id": "all", "content": "permit(principal, action, resource);"},
        {"id": "no-writes", "content": forbid},
    ])
}

fn user(id: &str, attrs: &Value) -> Value {
    json!({"uid": {"type": "User", "id": id}, "attrs": attrs, "parents": []})
}

/// Every way a request can choose its entities.
fn entity_sources() -> Vec<Value> {
    let alice = json!([user("alice", &json!({}))]);
    let bob = json!([user("bob", &json!({}))]);
    vec![
        json!({}),
        json!({"entities": alice}),
        json!({"entities": []}),
        json!({"additional_entities": bob}),
        json!({"additional_entities": []}),
        json!({"entities": alice, "additional_entities": bob}),
        json!({"entities": [], "additional_entities": []}),
    ]
}

async fn assert_every_source(client: &Client, expected: &str) -> TestResult {
    for source in entity_sources() {
        assert_eq!(decide(client, &source).await?, expected, "{source}");
    }
    Ok(())
}

#[tokio::test]
async fn action_groups_apply_whatever_data_is_stored() -> TestResult {
    let client = guarded(&schema("writes")).await?;
    assert_every_source(&client, "Deny").await?;
    put(&client, "/v1/data", &json!([user("alice", &json!({}))])).await?;
    assert_every_source(&client, "Deny").await?;
    delete(&client, "/v1/data").await?;
    assert_every_source(&client, "Deny").await
}

#[tokio::test]
async fn action_groups_follow_schema_changes() -> TestResult {
    let client = client(Config::default()).await?;
    put(&client, "/v1/data", &json!([user("alice", &json!({}))])).await?;
    put(&client, "/v1/policies", &guard()).await?;
    assert_every_source(&client, "Allow").await?;

    put(&client, "/v1/schema", &schema("writes")).await?;
    assert_every_source(&client, "Deny").await?;

    let mut both = schema("writes");
    both[""]["actions"]["other"] = json!({});
    both[""]["actions"]["edit"]["memberOf"] = json!([{"id": "other"}]);
    put(&client, "/v1/schema", &both).await?;
    assert_every_source(&client, "Allow").await?;

    put(&client, "/v1/schema", &schema("writes")).await?;
    assert_every_source(&client, "Deny").await
}

#[tokio::test]
async fn deleting_the_schema_leaves_only_the_submitted_action_groups() -> TestResult {
    let alice = user("alice", &json!({}));
    let writes = json!({"type": "Action", "id": "writes"});
    let group = json!({"uid": writes, "attrs": {}, "parents": []});
    let edit = json!({
        "uid": {"type": "Action", "id": "edit"}, "attrs": {}, "parents": [writes],
    });
    let cases = [
        (json!([alice]), "Allow"),
        (json!([alice, group, edit]), "Deny"),
    ];
    for (data, expected) in cases {
        let client = guarded(&schema("writes")).await?;
        put(&client, "/v1/data", &data).await?;
        assert_eq!(decide(&client, &json!({})).await?, "Deny");
        delete(&client, "/v1/schema").await?;
        assert_eq!(decide(&client, &json!({})).await?, expected, "{data}");
        assert_eq!(get(&client, "/v1/data").await?, data);
        assert_eq!(get(&client, "/v1/schema").await?, json!({}));
    }
    Ok(())
}

#[tokio::test]
async fn request_entities_may_repeat_the_actions_of_the_schema() -> TestResult {
    let mut nested = schema("writes");
    nested[""]["actions"]["changes"] = json!({});
    nested[""]["actions"]["writes"] = json!({"memberOf": [{"id": "changes"}]});
    let client = guarded(&nested).await?;
    let action = |id: &str, parents: &Value| {
        let uid = json!({"type": "Action", "id": id});
        json!({"uid": uid, "attrs": {}, "parents": parents})
    };
    let actions = json!([
        action("edit", &json!([{"type": "Action", "id": "writes"}])),
        action("writes", &json!([{"type": "Action", "id": "changes"}])),
        action("changes", &json!([])),
    ]);
    for field in ["entities", "additional_entities"] {
        let mut request = json!({});
        request[field] = actions.clone();
        assert_eq!(decide(&client, &request).await?, "Deny", "{field}");
    }
    Ok(())
}

/// A rule that needs an address and an entity reference, each written without its type.
fn typed_rules(effect: &str, source: &str) -> Value {
    let rule = format!(
        "{effect}(principal, action, resource) when {{ \
         {source}.ip.isInRange(ip(\"10.0.0.0/8\")) && {source}.manager == User::\"bob\" }};"
    );
    let rule = json!({"id": "typed", "content": rule});
    if effect == "forbid" {
        return json!([guard()[0], rule]);
    }
    json!([rule])
}

#[tokio::test]
async fn a_schema_types_the_values_of_a_request() -> TestResult {
    let typed = json!({"ip": "10.1.1.1", "manager": {"type": "User", "id": "bob"}});
    let mut strict = schema("writes");
    let attributes = &mut strict[""]["actions"]["edit"]["appliesTo"]["context"]["attributes"];
    attributes["ip"]["required"] = json!(true);
    attributes["manager"]["required"] = json!(true);
    let mut strict_user = schema("writes");
    let shape = &mut strict_user[""]["entityTypes"]["User"]["shape"]["attributes"];
    shape["ip"]["required"] = json!(true);
    shape["manager"]["required"] = json!(true);

    let alice = json!([user("alice", &typed)]);
    let cases = [
        ("context", &strict, json!({"context": typed})),
        ("principal", &strict_user, json!({"entities": alice})),
        (
            "principal",
            &strict_user,
            json!({"additional_entities": alice}),
        ),
        (
            "principal",
            &strict_user,
            json!({"entities": [], "additional_entities": alice}),
        ),
    ];
    for (source, schema, request) in cases {
        for (effect, expected) in [("permit", "Allow"), ("forbid", "Deny")] {
            let client = client(Config::default()).await?;
            put(&client, "/v1/schema", schema).await?;
            put(&client, "/v1/policies", &typed_rules(effect, source)).await?;
            assert_eq!(
                decide(&client, &request).await?,
                expected,
                "{effect}: {request}"
            );
        }
    }
    Ok(())
}

#[tokio::test]
async fn a_request_that_does_not_fit_the_schema_says_why() -> TestResult {
    let mut strict = schema("writes");
    strict[""]["actions"]["edit"]["appliesTo"]["context"]["attributes"]["ip"]["required"] =
        json!(true);
    let client = guarded(&strict).await?;
    let context = json!({"ip": "10.1.1.1"});
    let wrong_type = json!([user("carol", &json!({"ip": 7}))]);
    let extra = json!([user("carol", &json!({"salary": 7}))]);
    let unknown = json!([{"uid": {"type": "Ghost", "id": "g"}, "attrs": {}, "parents": []}]);
    let cases = [
        (json!({"principal": r#"Ghost::"g""#}), vec!["Ghost"]),
        (
            json!({"principal": r#"Robot::"r""#}),
            vec!["Robot", "principal"],
        ),
        (
            json!({"action": r#"Action::"fly""#}),
            vec!["does not fit", "fly"],
        ),
        (json!({"resource": r#"Ghost::"g""#}), vec!["Ghost"]),
        (
            json!({"resource": r#"Robot::"r""#}),
            vec!["Robot", "resource"],
        ),
        (json!({"context": null}), vec!["context", "ip"]),
        (json!({"context": {}}), vec!["context", "ip"]),
        (json!({"context": {"ip": 7}}), vec!["context", "long"]),
        (
            json!({"context": {"ip": "somewhere"}}),
            vec!["context", "ip"],
        ),
        (
            json!({"context": {"ip": "10.1.1.1", "salary": 7}}),
            vec!["context", "salary"],
        ),
        (json!({"entities": wrong_type}), vec!["entities", "ip"]),
        (json!({"entities": extra}), vec!["entities", "salary"]),
        (json!({"entities": unknown}), vec!["entities", "Ghost"]),
        (
            json!({"additional_entities": extra}),
            vec!["additional_entities", "salary"],
        ),
        (
            json!({"entities": [], "additional_entities": unknown}),
            vec!["additional_entities", "Ghost"],
        ),
    ];
    for (fields, expected) in cases {
        let mut request = json!({"context": context});
        for (name, value) in fields.as_object().ok_or("Expected an object")? {
            request[name] = value.clone();
        }
        let request = decision(&request)?;
        let text = refusal(&client, Method::Post, DECIDE, &request).await?;
        for word in expected {
            assert!(text.contains(word), "{fields} has no {word}: {text}");
        }
    }
    assert_eq!(decide(&client, &json!({"context": context})).await?, "Deny");
    Ok(())
}

#[tokio::test]
async fn a_principal_or_resource_need_not_be_among_the_entities() -> TestResult {
    let client = guarded(&schema("writes")).await?;
    let request = json!({
        "principal": r#"User::"nobody""#,
        "resource": r#"Doc::"nothing""#,
        "entities": [user("alice", &json!({}))],
    });
    assert_eq!(decide(&client, &request).await?, "Deny");
    delete(&client, "/v1/policies/no-writes").await?;
    assert_eq!(decide(&client, &request).await?, "Allow");
    Ok(())
}

#[tokio::test]
async fn without_a_schema_values_and_types_are_free() -> TestResult {
    let client = client(Config::default()).await?;
    let rule = r#"permit(principal, action, resource) when { context.ip == "10.1.1.1" };"#;
    put(
        &client,
        "/v1/policies",
        &json!([{"id": "text", "content": rule}]),
    )
    .await?;
    let request = json!({
        "principal": r#"Ghost::"g""#,
        "context": {"ip": "10.1.1.1", "salary": 7},
        "entities": [user("carol", &json!({"salary": 7}))],
    });
    assert_eq!(decide(&client, &request).await?, "Allow");
    Ok(())
}

#[tokio::test]
async fn data_is_returned_exactly_as_submitted() -> TestResult {
    let client = guarded(&schema("writes")).await?;
    assert_eq!(get(&client, "/v1/data").await?, json!([]));
    let mut data = Vec::new();
    for index in (0..40).rev() {
        data.push(user(
            &format!("user-{index}"),
            &json!({"ip": format!("10.0.0.{index}")}),
        ));
    }
    let data = json!(data);
    let answer = accepted(&client, Method::Put, "/v1/data", Some(&data)).await?;
    assert_eq!(answer, data);
    assert_eq!(get(&client, "/v1/data").await?, data);
    put(&client, "/v1/schema", &schema("writes")).await?;
    assert_eq!(get(&client, "/v1/data").await?, data);
    delete(&client, "/v1/schema").await?;
    assert_eq!(get(&client, "/v1/data").await?, data);
    delete(&client, "/v1/data").await?;
    assert_eq!(get(&client, "/v1/data").await?, json!([]));
    Ok(())
}

#[tokio::test]
async fn a_failed_write_changes_nothing() -> TestResult {
    let client = guarded(&schema("writes")).await?;
    let data = json!([user("alice", &json!({"ip": "10.0.0.1"}))]);
    put(&client, "/v1/data", &data).await?;
    let mut no_ip = schema("writes");
    no_ip[""]["entityTypes"]["User"] = json!({});
    let unknown_type = "permit(principal is Ghost, action, resource);";
    let ghost = json!({"uid": {"type": "Ghost", "id": "g"}, "attrs": {}, "parents": []});
    let cases = [
        ("/v1/schema", json!({"": 7}), ""),
        (
            "/v1/schema",
            schema("other"),
            "Existing policies invalid with the new schema",
        ),
        (
            "/v1/schema",
            no_ip,
            "Existing entities invalid with the new schema",
        ),
        ("/v1/data", json!([data[0], ghost]), "Ghost"),
        ("/v1/data", json!([{"id": "no-uid"}]), "uid"),
        (
            "/v1/policies",
            json!([guard()[0], {"id": "ghost", "content": unknown_type}]),
            "Ghost",
        ),
        ("/v1/policies", json!([guard()[0], guard()[0]]), "all"),
        (
            "/v1/policies/all",
            json!({"content": unknown_type}),
            "Ghost",
        ),
        ("/v1/policies/all", json!({"content": "permit("}), ""),
        (
            "/v1/policies/new",
            json!({"content": unknown_type}),
            "Ghost",
        ),
    ];
    for (path, body, expected) in cases {
        let text = refusal(&client, Method::Put, path, &body).await?;
        assert!(text.contains(expected), "{path} {body}: {text}");
        assert_eq!(get(&client, "/v1/schema").await?, schema("writes"));
        assert_eq!(get(&client, "/v1/data").await?, data);
        assert_eq!(policy_ids(&client).await?, ["all", "no-writes"]);
        assert_eq!(decide(&client, &json!({})).await?, "Deny");
    }
    Ok(())
}

async fn policy_ids(client: &Client) -> TestResult<Vec<String>> {
    let policies = get(client, "/v1/policies").await?;
    let mut ids = Vec::new();
    for policy in policies.as_array().ok_or("Expected a list")? {
        ids.push(policy["id"].as_str().ok_or("Expected an ID")?.to_owned());
    }
    ids.sort();
    Ok(ids)
}

#[tokio::test]
async fn interrupted_work_is_an_internal_error() -> TestResult {
    let client = client(Config::default()).await?;
    let work = run_blocking::<()>(|| resume_unwind(Box::new("interrupted"))).await;
    let error = AgentError::from(work.err().ok_or("Expected an error")?);
    let request = client.get("/");
    let mut response = error
        .respond_to(request.inner())
        .map_err(|status| format!("No response: {status}"))?;
    assert_eq!(response.status(), Status::InternalServerError);
    let text = response.body_mut().to_string().await?;
    let body: Value = serde_json::from_str(&text)?;
    assert_eq!(body["code"], 500);
    assert!(!text.contains("interrupted"));
    Ok(())
}

/// A group that has 1,000 parents.
fn hub() -> Value {
    let mut parents = Vec::new();
    for index in 0..1000 {
        parents.push(json!({"type": "Region", "id": index.to_string()}));
    }
    json!({"uid": {"type": "Group", "id": "hub"}, "attrs": {}, "parents": parents})
}

fn members(count: usize) -> Vec<Value> {
    let mut members = Vec::new();
    for index in 0..count {
        members.push(json!({
            "uid": {"type": "User", "id": index.to_string()},
            "attrs": {},
            "parents": [{"type": "Group", "id": "hub"}],
        }));
    }
    members
}

#[tokio::test]
async fn a_request_has_a_limit_on_ancestors() -> TestResult {
    let client = client(Config::default()).await?;
    put(&client, "/v1/data", &json!([hub()])).await?;
    let mut whole = members(1000);
    whole.push(hub());
    // Cedar would refuse this one, but takes long to get there. So the ancestors are counted first.
    whole.push(user(
        "carol",
        &json!({"ip": {"__extn": {"fn": "ip", "arg": "nowhere"}}}),
    ));
    for (fields, status) in [
        (json!({"entities": whole}), Status::BadRequest),
        (json!({"additional_entities": whole}), Status::BadRequest),
        // Each member gets the hub and its 1,000 parents, wherever the hub comes from.
        (
            json!({"additional_entities": members(1000)}),
            Status::BadRequest,
        ),
        (
            json!({"entities": [hub()], "additional_entities": members(1000)}),
            Status::BadRequest,
        ),
        (json!({"entities": members(1000)}), Status::Ok),
        (json!({"additional_entities": members(5)}), Status::Ok),
    ] {
        for (path, resource) in [
            ("/v1/is_authorized", json!({"resource": "Region::\"1\""})),
            ("/v1/allowed_resources", json!({"resource_type": "Region"})),
        ] {
            let mut call = json!({"principal": "User::\"0\"", "action": "Action::\"read\""});
            for part in [&fields, &resource] {
                for (name, value) in part.as_object().ok_or("Expected fields")? {
                    call[name] = value.clone();
                }
            }
            let (found, answer) = send(&client, Method::Post, path, Some(&call)).await?;
            assert_eq!(found, status, "{path}: {answer}");
            if status == Status::BadRequest {
                let description = answer["description"].as_str().ok_or("Missing text")?;
                assert!(description.contains("at most 1000000"), "{description}");
            }
        }
    }
    Ok(())
}
