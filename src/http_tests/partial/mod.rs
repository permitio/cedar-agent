//! The allowed resources and decisions with unknown parts, tested over HTTP.
use rocket::http::{Method, Status};
use rocket::local::asynchronous::Client;
use rocket::serde::json::{serde_json, serde_json::json, Value};

use crate::http_tests::{self, delete, policy, post, put, refusal, TestResult};
use crate::Config;

pub mod cases;
mod nesting;
mod properties;

const LIST: &str = "/v1/allowed_resources";
const PARTIAL: &str = "/v1/is_authorized_partial";

async fn client() -> TestResult<Client> {
    http_tests::client(Config::default()).await
}

fn doc(id: &str, attrs: &Value) -> Value {
    json!({"uid": {"type": "Doc", "id": id}, "attrs": attrs, "parents": []})
}

fn list_call() -> Value {
    json!({
        "principal": r#"User::"0""#,
        "action": r#"Action::"view""#,
        "resource_type": "Doc",
        "context": {"level": 1},
    })
}

fn partial_call() -> Value {
    json!({
        "principal": r#"User::"0""#,
        "action": r#"Action::"view""#,
        "resource_type": "Doc",
        "context": {"level": 1},
    })
}

/// An agent with the schema of the cases, one document of `User::"0"` and the given policies.
async fn agent(policies: &Value) -> TestResult<Client> {
    let client = client().await?;
    put(&client, "/v1/schema", &cases::schema()?).await?;
    let owner = json!({"__entity": {"type": "User", "id": "0"}});
    let data = json!([
        {"uid": {"type": "User", "id": "0"}, "attrs": {"level": 3}, "parents": []},
        doc("0", &json!({"owner": owner, "level": 2, "public": true})),
    ]);
    put(&client, "/v1/data", &data).await?;
    put(&client, "/v1/policies", policies).await?;
    Ok(client)
}

#[tokio::test]
async fn allowed_resources_are_sorted_and_exclude_forbidden_ones() -> TestResult {
    let client = client().await?;
    let mut data = Vec::new();
    for id in ["b", "c", "a\"1", "B", "secret"] {
        data.push(doc(id, &json!({"secret": id == "secret"})));
    }
    data.push(json!({"uid": {"type": "Folder", "id": "f"}, "attrs": {}, "parents": []}));
    put(&client, "/v1/data", &json!(data)).await?;
    let policies = json!([
        policy("all", "permit(principal, action, resource);"),
        policy(
            "no",
            "forbid(principal, action, resource) when { resource.secret };"
        ),
    ]);
    put(&client, "/v1/policies", &policies).await?;
    let expected = json!({
        "resources": [r#"Doc::"B""#, r#"Doc::"a\"1""#, r#"Doc::"b""#, r#"Doc::"c""#],
        "errors": [],
    });
    for _ in 0..3 {
        assert_eq!(post(&client, LIST, &list_call()).await?, expected);
    }
    Ok(())
}

#[tokio::test]
async fn allowed_resources_report_each_evaluation_error_once() -> TestResult {
    let client = client().await?;
    let data = json!([doc("0", &json!({})), doc("1", &json!({"secret": true}))]);
    put(&client, "/v1/data", &data).await?;
    let policies = json!([
        policy("all", "permit(principal, action, resource);"),
        policy(
            "context",
            "permit(principal, action, resource) when { context.missing };"
        ),
        policy(
            "secret",
            "forbid(principal, action, resource) when { resource.secret };"
        ),
    ]);
    put(&client, "/v1/policies", &policies).await?;
    let answer = post(&client, LIST, &list_call()).await?;
    assert_eq!(answer["resources"], json!([r#"Doc::"0""#]));
    let errors = answer["errors"].as_array().ok_or("No errors")?;
    assert_eq!(errors.len(), 2, "{errors:?}");
    for (error, parts) in errors
        .iter()
        .zip([["`context`", "missing"], ["`secret`", "Doc"]])
    {
        for part in parts {
            assert!(
                error.as_str().is_some_and(|text| text.contains(part)),
                "{error}"
            );
        }
    }
    Ok(())
}

#[tokio::test]
async fn allowed_resources_without_entities_or_of_an_unknown_type() -> TestResult {
    let nothing = json!({"resources": [], "errors": []});
    let mut other = list_call();
    other["resource_type"] = json!("Other");

    let open = client().await?;
    let policies = json!([policy("all", "permit(principal, action, resource);")]);
    put(&open, "/v1/policies", &policies).await?;
    assert_eq!(post(&open, LIST, &list_call()).await?, nothing);
    put(&open, "/v1/data", &json!([doc("0", &json!({}))])).await?;
    assert_eq!(post(&open, LIST, &other).await?, nothing);

    let typed = agent(&policies).await?;
    assert!(refusal(&typed, Method::Post, LIST, &other)
        .await?
        .contains("Other"));
    let mut none = list_call();
    none["entities"] = json!([]);
    assert_eq!(post(&typed, LIST, &none).await?, nothing);
    none["context"] = json!({"level": "high"});
    assert!(refusal(&typed, Method::Post, LIST, &none)
        .await?
        .contains("context"));
    Ok(())
}

#[tokio::test]
async fn allowed_resources_name_the_field_that_is_wrong() -> TestResult {
    let client = client().await?;
    for field in ["principal", "action", "resource_type"] {
        for value in [json!(null), json!("not a Cedar name!")] {
            let mut call = list_call();
            call[field] = value;
            assert!(refusal(&client, Method::Post, LIST, &call)
                .await?
                .contains(field));
        }
    }
    let mut call = list_call();
    call["entities"] = json!([{"uid": 1}]);
    assert!(refusal(&client, Method::Post, LIST, &call)
        .await?
        .contains("entities"));
    Ok(())
}

#[tokio::test]
async fn misspelled_fields_are_refused() -> TestResult {
    let client = agent(&json!([])).await?;
    for path in [LIST, PARTIAL] {
        let mut call = list_call();
        call["contxt"] = json!({"level": 1});
        let response = client.post(path).json(&call).dispatch().await;
        assert_eq!(response.status(), Status::UnprocessableEntity);
        let error = response.into_json::<Value>().await.ok_or("No error body")?;
        let text = error["description"].as_str().ok_or("No description")?;
        assert!(text.contains("contxt"), "{text}");
    }
    Ok(())
}

#[tokio::test]
async fn partial_decisions_are_made_when_the_unknowns_do_not_matter() -> TestResult {
    let decided = |decision: &str| json!({"decision": decision, "residuals": []});
    let all = policy("all", "permit(principal, action, resource);");
    let owner = policy(
        "owner",
        "permit(principal, action, resource is Doc) when { resource.owner == principal };",
    );
    let low = policy(
        "low",
        "forbid(principal, action, resource) when { context.level < 5 };",
    );
    for (policies, expected) in [
        (json!([]), decided("Deny")),
        (json!([all]), decided("Allow")),
        (json!([all, owner]), decided("Allow")),
        (json!([all, owner, low]), decided("Deny")),
    ] {
        let client = agent(&policies).await?;
        assert_eq!(post(&client, PARTIAL, &partial_call()).await?, expected);
    }
    Ok(())
}

#[tokio::test]
async fn open_decisions_carry_every_policy_that_still_counts() -> TestResult {
    let client = agent(&json!([
        policy(
            "never",
            "permit(principal, action, resource) when { context.level > 5 };"
        ),
        policy("all", "permit(principal, action, resource);"),
        policy(
            "closed",
            "@why(\"private\") forbid(principal, action, resource is Doc) \
             unless { resource has public && resource.public && principal.level == 3 };",
        ),
    ]))
    .await?;
    let answer = post(&client, PARTIAL, &partial_call()).await?;
    assert_eq!(answer["decision"], json!(null));
    let any = json!({"op": "All"});
    assert_eq!(
        answer["residuals"][0],
        json!({
            "id": "all",
            "effect": "permit",
            "content": "permit(principal, action, resource) when { true };",
            "json": {
                "effect": "permit", "principal": any, "action": any, "resource": any,
                "conditions": [{"kind": "when", "body": {"Value": true}}],
            },
        })
    );
    let closed = &answer["residuals"][1];
    assert_eq!(closed["id"], "closed");
    assert_eq!(closed["effect"], "forbid");
    assert_eq!(closed["json"]["annotations"], json!({"why": "private"}));
    let content = closed["content"].as_str().ok_or("No content")?;
    assert!(content.contains("resource.public"), "{content}");
    assert!(!content.contains("principal.level"), "{content}");
    assert_eq!(answer["residuals"].as_array().map(Vec::len), Some(2));
    Ok(())
}

/// An agent with a permit for everyone and a forbid template that is linked to `Doc::"0"`.
async fn agent_with_a_link(id: &str) -> TestResult<Client> {
    let client = agent(&json!([
        policy("all", "permit(principal, action, resource);"),
        policy(
            "lock",
            "forbid(principal, action, resource == ?resource) when { context.level == 1 };"
        ),
    ]))
    .await?;
    let link = json!({"id": id, "template_id": "lock", "resource": r#"Doc::"0""#});
    post(&client, "/v1/links", &link).await?;
    Ok(client)
}

#[tokio::test]
async fn allowed_resources_follow_the_links_of_templates() -> TestResult {
    let client = agent_with_a_link("lock-0").await?;
    let owner = json!({"__entity": {"type": "User", "id": "0"}});
    let docs = json!([doc("1", &json!({"owner": owner, "level": 1}))]);
    let response = client.patch("/v1/data").json(&docs).dispatch().await;
    assert_eq!(response.status(), Status::Ok);
    let mut expected = json!({"resources": [r#"Doc::"1""#], "errors": []});
    assert_eq!(post(&client, LIST, &list_call()).await?, expected);
    delete(&client, "/v1/links/lock-0").await?;
    expected["resources"] = json!([r#"Doc::"0""#, r#"Doc::"1""#]);
    assert_eq!(post(&client, LIST, &list_call()).await?, expected);
    Ok(())
}

#[tokio::test]
async fn partial_decisions_follow_the_links_of_templates() -> TestResult {
    let id = r#"lock "0""#;
    let client = agent_with_a_link(id).await?;
    let answer = post(&client, PARTIAL, &partial_call()).await?;
    assert_eq!(answer["decision"], json!(null));
    assert_eq!(answer["residuals"][0]["id"], "all");
    let lock = &answer["residuals"][1];
    assert_eq!(
        (&lock["id"], &lock["effect"]),
        (&json!(id), &json!("forbid"))
    );
    let expected = r#"forbid(principal, action, resource) when { resource == Doc::"0" };"#;
    assert_eq!(lock["content"], expected);
    let mut known = partial_call();
    known["resource_type"] = json!(null);
    known["resource"] = json!(r#"Doc::"0""#);
    let denied = json!({"decision": "Deny", "residuals": []});
    assert_eq!(post(&client, PARTIAL, &known).await?, denied);
    known["context"] = json!(null);
    let answer = post(&client, PARTIAL, &known).await?;
    let content = answer["residuals"][1]["content"].as_str().ok_or("None")?;
    assert!(content.contains("context.level"), "{content}");
    Ok(())
}

#[tokio::test]
async fn each_link_is_evaluated_with_its_own_values() -> TestResult {
    let rule = "permit(principal == ?principal, action, resource) when { context.level == 1 };";
    let client = agent(&json!([policy("own", rule)])).await?;
    for (id, user) in [("own-0", "0"), ("own-1", "1")] {
        let user = format!("User::\"{user}\"");
        let link = json!({"id": id, "template_id": "own", "principal": user});
        post(&client, "/v1/links", &link).await?;
    }
    let mut call = partial_call();
    call["context"] = json!(null);
    let answer = post(&client, PARTIAL, &call).await?;
    assert_eq!(answer["decision"], json!(null));
    let residuals = answer["residuals"].as_array().ok_or("No residuals")?;
    assert_eq!(residuals.len(), 1, "{answer}");
    assert_eq!(residuals[0]["id"], "own-0");
    Ok(())
}

#[tokio::test]
async fn each_part_of_a_request_can_be_unknown() -> TestResult {
    let client = agent(&json!([policy(
        "level",
        "permit(principal, action, resource is Doc) \
         when { principal.level > resource.level && context.level == 1 };",
    )]))
    .await?;
    let known = json!({
        "principal": r#"User::"0""#,
        "action": r#"Action::"view""#,
        "resource": r#"Doc::"0""#,
        "context": {"level": 1},
    });
    let decided = json!({"decision": "Allow", "residuals": []});
    assert_eq!(post(&client, PARTIAL, &known).await?, decided);
    for (field, kind, open) in [
        ("principal", Some("User"), "principal.level"),
        ("resource", Some("Doc"), "resource.level"),
        ("context", None, "context.level"),
    ] {
        let mut call = known.clone();
        call[field] = json!(null);
        if let Some(kind) = kind {
            call[format!("{field}_type")] = json!(kind);
        }
        let answer = post(&client, PARTIAL, &call).await?;
        assert_eq!(answer["decision"], json!(null));
        let content = answer["residuals"][0]["content"].as_str().ok_or("None")?;
        assert!(content.contains(open), "{content}");
        assert_eq!(content.matches(".level").count(), 1, "{content}");
    }
    Ok(())
}

#[tokio::test]
async fn partial_requests_need_a_schema_and_types_that_it_declares() -> TestResult {
    let open = client().await?;
    let reason = refusal(&open, Method::Post, PARTIAL, &partial_call()).await?;
    assert!(reason.contains("schema"), "{reason}");

    let client = agent(&json!([])).await?;
    for (changes, part) in [
        (json!({"resource_type": "Other"}), "Other"),
        (json!({"resource_type": "User"}), "User"),
        (json!({"principal": r#"Other::"0""#}), "Other"),
        (
            json!({"principal": null, "principal_type": "Other"}),
            "Other",
        ),
        (json!({"action": r#"Action::"other""#}), "other"),
        (json!({"context": {"level": "high"}}), "context"),
        (json!({"context": {}}), "context"),
        (json!({"resource_type": "not a type!"}), "resource_type"),
        (json!({"principal": "not a UID"}), "principal"),
        (json!({"principal": null}), "principal_type"),
        (json!({"resource_type": null}), "resource_type"),
        (json!({"action": null}), "action"),
        (json!({"principal_type": "User"}), "principal_type"),
        (json!({"resource": r#"Doc::"0""#}), "resource_type"),
    ] {
        let mut call = partial_call();
        for (field, value) in changes.as_object().ok_or("Not an object")? {
            call[field] = value.clone();
        }
        let reason = refusal(&client, Method::Post, PARTIAL, &call).await?;
        assert!(reason.contains(part), "{call}: {reason}");
    }
    Ok(())
}

#[tokio::test]
async fn partial_decisions_follow_changes_of_data_and_schema() -> TestResult {
    let client = agent(&json!([policy(
        "level",
        "permit(principal, action, resource) when { principal.level == 3 };",
    )]))
    .await?;
    let decision = async |client: &Client| -> TestResult<Value> {
        Ok(post(client, PARTIAL, &partial_call()).await?["decision"].clone())
    };
    assert_eq!(decision(&client).await?, "Allow");
    let user = json!([{"uid": {"type": "User", "id": "0"}, "attrs": {"level": 1}, "parents": []}]);
    put(&client, "/v1/data", &user).await?;
    assert_eq!(decision(&client).await?, "Deny");
    delete(&client, "/v1/data").await?;
    assert_eq!(decision(&client).await?, json!(null));
    put(
        &client,
        "/v1/policies",
        &json!([policy(
            "group",
            r#"permit(principal, action in Action::"any", resource);"#
        )]),
    )
    .await?;
    assert_eq!(decision(&client).await?, "Allow");
    let mut schema = cases::schema()?;
    schema[""]["actions"]["view"]["memberOf"] = json!([]);
    put(&client, "/v1/schema", &schema).await?;
    assert_eq!(decision(&client).await?, "Deny");
    Ok(())
}

#[tokio::test]
async fn examples_match_the_documentation() -> TestResult {
    let config = Config {
        schema: Some("examples/schema.json".into()),
        data: Some("examples/data.json".into()),
        policies: Some("examples/policies.json".into()),
        ..Config::default()
    };
    let client = http_tests::client(config).await?;
    let example = |name: &str| -> TestResult<Value> {
        let path = format!("examples/{name}.json");
        Ok(serde_json::from_slice(&std::fs::read(path)?)?)
    };
    let list = post(&client, LIST, &example("allowed_resources_query")?).await?;
    let expected = json!({"resources": [r#"Document::"cedar-agent.pdf""#], "errors": []});
    assert_eq!(list, expected);
    let partial = post(&client, PARTIAL, &example("partial_authorization_query")?).await?;
    assert_eq!(partial["decision"], json!(null));
    assert_eq!(partial["residuals"].as_array().map(Vec::len), Some(1));
    let content =
        r#"permit(principal, action, resource) when { resource == Document::"cedar-agent.pdf" };"#;
    assert_eq!(partial["residuals"][0]["content"], content);
    Ok(())
}
