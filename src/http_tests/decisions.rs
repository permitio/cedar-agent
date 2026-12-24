//! `is_authorized` gives the decisions of Cedar's own authorizer.
use std::collections::BTreeSet;

use cedar_policy::{Authorizer, Context, Entities, Policy, PolicyId, PolicySet, Request, Schema};
use rocket::http::{Method, Status};
use rocket::local::asynchronous::Client;
use rocket::serde::json::{serde_json::json, Value};

use crate::http_tests::partial::cases::{contexts, schema, Random};
use crate::http_tests::{client, get, policy, post, put, query, refusal, send, TestResult, DECIDE};
use crate::schemas::authorization::parse_uid;
use crate::Config;

const CASES: u64 = 60;
const REQUESTS: usize = 12;

async fn ask(client: &Client, call: &Value) -> TestResult<(Status, Value)> {
    send(client, Method::Post, DECIDE, Some(call)).await
}

fn entity(kind: &str, id: &str, level: u8, parents: &[(&str, &str)]) -> Value {
    let mut uids = Vec::new();
    for (kind, id) in parents {
        uids.push(json!({"type": kind, "id": id}));
    }
    json!({"uid": {"type": kind, "id": id}, "attrs": {"level": level}, "parents": uids})
}

#[tokio::test]
async fn a_request_names_the_field_that_is_missing_or_wrong() -> TestResult {
    let client = client(Config::default()).await?;
    for field in ["principal", "action", "resource"] {
        let mut missing = query();
        missing
            .as_object_mut()
            .ok_or("Expected an object")?
            .remove(field);
        let mut empty = query();
        empty[field] = json!(null);
        let mut wrong = query();
        wrong[field] = json!("bad UID");
        for call in [missing, empty, wrong] {
            let text = refusal(&client, Method::Post, DECIDE, &call).await?;
            assert!(text.contains(field), "{call}: {text}");
        }
    }
    Ok(())
}

#[tokio::test]
async fn entities_of_a_request_are_not_stored() -> TestResult {
    let client = client(Config::default()).await?;
    let rule = "permit(principal, action, resource) when { principal.level == 1 };";
    put(&client, "/v1/policies", &json!([policy("level", rule)])).await?;
    let stored = json!([entity("User", "alice", 1, &[])]);
    put(&client, "/v1/data", &stored).await?;
    for (fields, expected) in [
        (json!({"entities": []}), "Deny"),
        (
            json!({"entities": [], "additional_entities": stored}),
            "Allow",
        ),
        (
            json!({"entities": [entity("User", "alice", 2, &[])]}),
            "Deny",
        ),
        (json!({}), "Allow"),
    ] {
        let mut call = query();
        for (name, value) in fields.as_object().ok_or("Expected an object")? {
            call[name] = value.clone();
        }
        let answer = post(&client, DECIDE, &call).await?;
        assert_eq!(answer["decision"], expected, "{fields}");
        assert_eq!(get(&client, "/v1/data").await?, stored);
    }
    Ok(())
}

#[tokio::test]
async fn an_entity_may_be_given_again_with_its_ancestors_elsewhere() -> TestResult {
    let client = client(Config::default()).await?;
    let rule = r#"permit(principal in Team::"all", action, resource);"#;
    put(
        &client,
        "/v1/policies",
        &json!([{"id": "all", "content": rule}]),
    )
    .await?;
    let alice = entity("User", "alice", 1, &[("Team", "staff")]);
    let staff = entity("Team", "staff", 1, &[("Team", "all")]);
    let bob = entity("User", "bob", 1, &[("User", "alice")]);
    let all = entity("Team", "all", 1, &[]);
    let cases = [
        (json!([alice, staff, all]), json!([alice])),
        (json!([alice, staff, all]), json!([alice, bob])),
        (json!([bob, alice, staff, all]), json!([bob, alice])),
        (json!([bob, alice, staff]), json!([all, bob])),
        (json!([bob, alice]), json!([staff, bob])),
    ];
    for (known, again) in cases {
        put(&client, "/v1/data", &known).await?;
        let mut stored = query();
        stored["additional_entities"] = again.clone();
        let mut given = stored.clone();
        given["entities"] = known;
        for call in [stored, given] {
            let (status, answer) = ask(&client, &call).await?;
            assert_eq!(status, Status::Ok, "{call}: {answer}");
            assert_eq!(answer["decision"], "Allow", "{call}");
        }
    }
    Ok(())
}

#[tokio::test]
async fn an_entity_given_again_with_other_facts_is_refused() -> TestResult {
    let client = client(Config::default()).await?;
    let known = json!([
        entity("User", "alice", 1, &[("Team", "staff")]),
        entity("Team", "staff", 1, &[("Team", "all")]),
        entity("Team", "all", 1, &[]),
    ]);
    put(&client, "/v1/data", &known).await?;
    let cases = [
        entity("User", "alice", 2, &[("Team", "staff")]),
        entity("User", "alice", 1, &[]),
        entity("User", "alice", 1, &[("Team", "all")]),
        entity("User", "alice", 1, &[("Team", "staff"), ("Team", "admins")]),
    ];
    for changed in cases {
        let mut call = query();
        call["additional_entities"] = json!([changed]);
        let (status, answer) = ask(&client, &call).await?;
        assert_eq!(status, Status::BadRequest, "{changed}: {answer}");
        let text = answer["description"].as_str().ok_or("No description")?;
        assert!(text.contains("additional_entities"), "{text}");
        assert!(text.contains(r#"User::"alice""#), "{text}");
    }
    Ok(())
}

#[tokio::test]
async fn a_number_that_cedar_cannot_read_is_located() -> TestResult {
    let client = client(Config::default()).await?;
    let user = |level: Value| {
        let mut user = entity("User", "alice", 1, &[]);
        user["attrs"]["level"] = level;
        user
    };
    let entities = json!([entity("User", "bob", 1, &[]), user(json!([1, 2.5]))]);
    let at = "at `[1].attrs.level[1]`";
    let cases = [
        (json!({"context": {"score": 1.5}}), "at `score`"),
        (json!({"context": {"score": 1.0}}), "at `score`"),
        (
            json!({"context": {"a": {"b": [1, u64::MAX]}}}),
            "at `a.b[1]`",
        ),
        (json!({"entities": entities}), at),
        (json!({"additional_entities": entities}), at),
    ];
    for (fields, expected) in cases {
        let mut call = query();
        for (name, value) in fields.as_object().into_iter().flatten() {
            call[name] = value.clone();
        }
        let (status, answer) = ask(&client, &call).await?;
        assert_eq!(status, Status::BadRequest, "{fields}: {answer}");
        let text = answer["description"].as_str().ok_or("No description")?;
        assert!(text.contains(expected), "{fields}: {text}");
        assert!(text.contains("whole number"), "{fields}: {text}");
    }
    let refused = client.put("/v1/data").json(&entities).dispatch().await;
    assert_eq!(refused.status(), Status::BadRequest);
    let text = refused.into_string().await.unwrap_or_default();
    assert!(text.contains(at) && text.contains("alice"), "{text}");
    // Cedar ignores fields that it does not know, and names other mistakes itself.
    let mut ignored = user(json!(1));
    ignored["weight"] = json!(1.5);
    let mut call = query();
    call["entities"] = json!([ignored]);
    assert_eq!(ask(&client, &call).await?.0, Status::Ok);
    ignored["attrs"]["level"] = json!(null);
    call["entities"] = json!([ignored]);
    let (_, answer) = ask(&client, &call).await?;
    assert!(answer["description"]
        .as_str()
        .is_some_and(|text| text.contains("`null`")));
    Ok(())
}

/// What a decision consists of: the decision, the policies behind it and the errors.
type Answer = (String, BTreeSet<String>, BTreeSet<String>);

/// The state that both sides decide on. The links are policies with their slots filled.
struct State {
    schema: Option<Schema>,
    policies: PolicySet,
    data: Value,
}

impl State {
    /// The answer of Cedar alone, which reads all entities as one list.
    fn decide(&self, call: &Value) -> TestResult<Answer> {
        let schema = self.schema.as_ref();
        let uid = |field: &str| parse_uid(call[field].as_str(), field);
        let action = uid("action")?;
        let context = call.get("context").unwrap_or(&json!({})).to_string();
        let context = Context::from_json_str(&context, schema.map(|schema| (schema, &action)))?;
        let request = Request::new(uid("principal")?, action, uid("resource")?, context, schema)?;
        let mut list = Vec::new();
        for entities in [
            call.get("entities").or(Some(&self.data)),
            call.get("additional_entities"),
        ] {
            list.extend(entities.and_then(Value::as_array).into_iter().flatten());
        }
        let entities = Entities::from_json_str(&json!(list).to_string(), schema)?;
        let response = Authorizer::new().is_authorized(&request, &self.policies, &entities);
        let diagnostics = response.diagnostics();
        Ok((
            format!("{:?}", response.decision()),
            diagnostics.reason().map(ToString::to_string).collect(),
            diagnostics.errors().map(ToString::to_string).collect(),
        ))
    }
}

fn texts(value: &Value) -> BTreeSet<String> {
    let texts = value.as_array().into_iter().flatten();
    texts.filter_map(Value::as_str).map(Into::into).collect()
}

/// A template, a link to it and the static policy that says the same.
fn linked(random: &mut Random) -> (Value, Value, String) {
    let effect = random.pick(&["permit", "forbid"]);
    let condition = random.pick(&["resource.level > 1", "principal.level < 2", "true"]);
    let text = |principal: &str, resource: &str| {
        format!(
            "{effect}(principal in {principal}, action, resource is Doc in {resource}) \
             when {{ {condition} }};"
        )
    };
    let principal = random.pick(&[r#"Team::"0""#, r#"User::"1""#]);
    let resource = random.pick(&[r#"Folder::"0""#, r#"Folder::"1""#]);
    let content = text("?principal", "?resource");
    (
        json!({"id": "template", "content": content}),
        json!([{
            "id": "link",
            "template_id": "template",
            "principal": principal,
            "resource": resource,
        }]),
        text(&principal, &resource),
    )
}

/// Entities of `known`, some of them changed in a way that no other copy can agree with.
fn copies(random: &mut Random, known: &Value) -> Vec<Value> {
    let mut copies = Vec::new();
    for entity in known.as_array().into_iter().flatten() {
        if !random.one_in(4) {
            continue;
        }
        let mut entity = entity.clone();
        if random.one_in(8) {
            let folder = json!({"type": "Folder", "id": "elsewhere"});
            entity["parents"] = json!([folder]);
        }
        copies.push(entity);
    }
    copies
}

fn request(random: &mut Random, stored: &Value) -> Value {
    let kind = random.pick(&["User", "User", "User", "User", "User", "Team"]);
    let id = random.pick(&["0", "1", "2", "missing"]);
    let action = random.pick(&["view", "view", "view", "edit", "edit", "any", "unknown"]);
    let resource = random.pick(&["0", "1", "2", "5", "8", "missing"]);
    let mut call = json!({
        "principal": format!("{kind}::\"{id}\""),
        "action": format!("Action::\"{action}\""),
        "resource": format!("Doc::\"{resource}\""),
    });
    match random.below(8) {
        0 => {}
        1 => call["context"] = json!({"level": 1, "ip": "10.0.0.1"}),
        2 => call["context"] = json!({"level": "high"}),
        _ => call["context"] = contexts()[random.below(3)].clone(),
    }
    let mut known = stored.clone();
    if random.one_in(2) {
        known = random.entities(&["0", "5"]);
        call["entities"] = known.clone();
    }
    if random.one_in(2) {
        let mut additional = copies(random, &known);
        if random.one_in(2) {
            let mut doc = random.docs(&["8"])[0].clone();
            if random.one_in(4) {
                doc["attrs"]["level"] = json!("high");
            }
            additional.push(doc);
        }
        call["additional_entities"] = json!(additional);
    }
    call
}

#[tokio::test]
async fn decisions_equal_those_of_cedar_alone() -> TestResult {
    let client = client(Config::default()).await?;
    let (mut allowed, mut denied, mut failed, mut refused) = (0, 0, 0, 0);
    for case in 0..CASES {
        let mut random = Random::new(case);
        let policies = random.policies();
        let data = random.entities(&["0", "1", "2"]);
        let (template, links, link) = linked(&mut random);
        let mut set = PolicySet::new();
        for policy in policies.as_array().into_iter().flatten() {
            let id = PolicyId::new(policy["id"].as_str().unwrap_or_default());
            let content = policy["content"].as_str().unwrap_or_default();
            set.add(Policy::parse(Some(id), content)?)?;
        }
        set.add(Policy::parse(Some(PolicyId::new("link")), link)?)?;
        let typed = random.one_in(2);
        // The state before a change always fits the state after it, so any order works.
        let mut steps = vec!["schema", "data", "policies"];
        while !steps.is_empty() {
            match steps.swap_remove(random.below(steps.len())) {
                "schema" if typed => put(&client, "/v1/schema", &schema()?).await?,
                "schema" => {
                    client.delete("/v1/schema").dispatch().await;
                }
                "data" => put(&client, "/v1/data", &data).await?,
                _ => {
                    let mut list = policies.as_array().cloned().unwrap_or_default();
                    list.push(template.clone());
                    put(&client, "/v1/policies", &json!(list)).await?;
                    put(&client, "/v1/links", &links).await?;
                }
            }
        }
        let state = State {
            schema: typed
                .then(|| schema().map(Schema::from_json_value))
                .transpose()?
                .transpose()?,
            policies: set,
            data,
        };
        for _ in 0..REQUESTS {
            let call = request(&mut random, &state.data);
            let (status, answer) = ask(&client, &call).await?;
            let hint = format!("case {case}, schema {typed}: {policies}\n{call}\n{answer}");
            match state.decide(&call) {
                Ok(expected) => {
                    assert_eq!(status, Status::Ok, "{hint}\n{expected:?}");
                    let diagnostics = &answer["diagnostics"];
                    let (reason, errors) =
                        (texts(&diagnostics["reason"]), texts(&diagnostics["errors"]));
                    let decision = answer["decision"].as_str().unwrap_or_default().to_owned();
                    allowed += usize::from(decision == "Allow");
                    denied += usize::from(decision == "Deny");
                    failed += usize::from(!errors.is_empty());
                    assert_eq!((decision, reason, errors), expected, "{hint}");
                }
                Err(error) => {
                    refused += 1;
                    assert_eq!(status, Status::BadRequest, "{hint}\n{error}");
                }
            }
        }
    }
    assert!(
        allowed > 50 && denied > 50 && failed > 50 && refused > 50,
        "{allowed} {denied} {failed} {refused}"
    );
    Ok(())
}
