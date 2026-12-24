//! Policies, templates and links, tested over HTTP.
use std::path::PathBuf;

use rocket::http::{Method, Status};
use rocket::local::asynchronous::Client;
use rocket::serde::json::{serde_json, serde_json::json, Value};

use crate::http_tests::{
    accepted, client, delete, get, policy, post, put, refusal, send, start_error, TempFile,
    TestResult, DECIDE,
};
use crate::Config;

const VIEW: &str = r#"permit(principal == ?principal, action == Action::"get", resource);"#;
const SHARE: &str =
    r#"permit(principal == ?principal, action == Action::"get", resource in ?resource);"#;
const EVERYONE: &str = "permit(principal, action, resource);";

const ALICE: &str = r#"User::"alice""#;
const BOB: &str = r#"User::"bob""#;
const PLAN: &str = r#"Document::"plan""#;
const NOTES: &str = r#"Document::"notes""#;

/// An agent with the template `view`, which has a principal slot, and its link `alice-view`.
async fn client_with_link() -> TestResult<Client> {
    let client = client(Config::default()).await?;
    post(&client, "/v1/policies", &policy("view", VIEW)).await?;
    post(&client, "/v1/links", &alice_view()).await?;
    Ok(client)
}

/// Send a request that must fail, and check that the description contains every part.
async fn refuses(
    client: &Client,
    method: Method,
    path: &str,
    body: &Value,
    parts: &[&str],
) -> TestResult {
    let description = refusal(client, method, path, body).await?;
    for part in parts {
        assert!(description.contains(part), "{description:?} lacks {part:?}");
    }
    Ok(())
}

/// The decision for `Action::"get"`, and the IDs of the policies that made it.
async fn decide(client: &Client, principal: &str, resource: &str) -> TestResult<(String, Value)> {
    let query = json!({
        "principal": principal,
        "action": r#"Action::"get""#,
        "resource": resource,
    });
    let answer = post(client, DECIDE, &query).await?;
    assert_eq!(answer["diagnostics"]["errors"], json!([]));
    let decision = answer["decision"].as_str().ok_or("Expected a decision")?;
    Ok((decision.to_owned(), answer["diagnostics"]["reason"].clone()))
}

async fn assert_allowed_by(
    client: &Client,
    principal: &str,
    resource: &str,
    id: &str,
) -> TestResult {
    let decision = decide(client, principal, resource).await?;
    assert_eq!(decision, ("Allow".to_owned(), json!([id])));
    Ok(())
}

async fn assert_denied(client: &Client, principal: &str, resource: &str) -> TestResult {
    let decision = decide(client, principal, resource).await?;
    assert_eq!(decision, ("Deny".to_owned(), json!([])));
    Ok(())
}

async fn assert_missing(client: &Client, method: Method, path: &str) -> TestResult {
    let (status, answer) = send(client, method, path, None).await?;
    assert_eq!(status, Status::NotFound, "{method} {path}: {answer}");
    assert_eq!(answer["code"], 404);
    Ok(())
}

fn alice_view() -> Value {
    json!({"id": "alice-view", "template_id": "view", "principal": ALICE})
}

fn ids(list: &Value) -> TestResult<Vec<&str>> {
    let mut ids = Vec::new();
    for item in list.as_array().ok_or("Expected a list")? {
        ids.push(item["id"].as_str().ok_or("Expected an ID")?);
    }
    Ok(ids)
}

#[tokio::test]
async fn a_policy_is_created_once() -> TestResult {
    let client = client(Config::default()).await?;
    let path = "/v1/policies";
    let created = policy("all", EVERYONE);
    assert_eq!(post(&client, path, &created).await?, created);
    let (status, answer) = send(&client, Method::Post, path, Some(&created)).await?;
    assert_eq!((status, &answer["code"]), (Status::Conflict, &json!(409)));
    refuses(
        &client,
        Method::Post,
        path,
        &policy("bad", "permit("),
        &["`bad`"],
    )
    .await?;
    assert_eq!(get(&client, path).await?, json!([created]));
    Ok(())
}

#[tokio::test]
async fn every_policy_endpoint_takes_a_template() -> TestResult {
    for (method, path, body) in [
        (Method::Post, "/v1/policies", policy("view", VIEW)),
        (Method::Put, "/v1/policies/view", json!({"content": VIEW})),
        (
            Method::Put,
            "/v1/policies",
            json!([policy("view", VIEW), policy("all", EVERYONE)]),
        ),
    ] {
        let client = client(Config::default()).await?;
        accepted(&client, method, path, Some(&body)).await?;
        let stored = get(&client, "/v1/policies/view").await?;
        assert_eq!(stored, policy("view", VIEW), "{method} {path}");
        let list = get(&client, "/v1/policies").await?;
        let list = list.as_array().ok_or("Expected a list")?;
        assert!(list.contains(&policy("view", VIEW)), "{method} {path}");
        post(&client, "/v1/links", &alice_view()).await?;
    }
    Ok(())
}

#[tokio::test]
async fn a_template_alone_allows_nothing() -> TestResult {
    let client = client(Config::default()).await?;
    post(&client, "/v1/policies", &policy("view", VIEW)).await?;
    assert_denied(&client, ALICE, PLAN).await
}

#[tokio::test]
async fn an_invalid_template_is_refused_and_not_stored() -> TestResult {
    let client = client(Config::default()).await?;
    for content in [
        "permit(principal == ?principal, action, resource",
        "permit(principal == ?resource, action, resource);",
        "permit(principal == ?someone, action, resource);",
        "permit(principal, action, resource) when { principal == ?principal };",
    ] {
        for (method, path, body) in [
            (Method::Post, "/v1/policies", policy("bad", content)),
            (Method::Put, "/v1/policies/bad", json!({"content": content})),
            (Method::Put, "/v1/policies", json!([policy("bad", content)])),
        ] {
            refuses(&client, method, path, &body, &[]).await?;
        }
    }
    assert_eq!(get(&client, "/v1/policies").await?, json!([]));
    Ok(())
}

#[tokio::test]
async fn a_link_with_one_slot_decides_for_its_principal_only() -> TestResult {
    let client = client_with_link().await?;
    assert_allowed_by(&client, ALICE, PLAN, "alice-view").await?;
    assert_allowed_by(&client, ALICE, NOTES, "alice-view").await?;
    assert_denied(&client, BOB, PLAN).await
}

#[tokio::test]
async fn a_link_with_two_slots_needs_both_to_match() -> TestResult {
    let client = client(Config::default()).await?;
    post(&client, "/v1/policies", &policy("share", SHARE)).await?;
    let link = json!({
        "id": "alice-plan",
        "template_id": "share",
        "principal": ALICE,
        "resource": PLAN,
    });
    let created = post(&client, "/v1/links", &link).await?;
    assert_eq!(created, link);
    assert_eq!(get(&client, "/v1/links/alice-plan").await?, link);
    assert_allowed_by(&client, ALICE, PLAN, "alice-plan").await?;
    assert_denied(&client, ALICE, NOTES).await?;
    assert_denied(&client, BOB, PLAN).await
}

#[tokio::test]
async fn a_link_can_forbid() -> TestResult {
    let client = client(Config::default()).await?;
    let forbid = "forbid(principal, action, resource == ?resource);";
    put(
        &client,
        "/v1/policies",
        &json!([policy("all", EVERYONE), policy("lock", forbid)]),
    )
    .await?;
    assert_allowed_by(&client, ALICE, PLAN, "all").await?;
    let link = json!({"id": "lock-plan", "template_id": "lock", "resource": PLAN});
    post(&client, "/v1/links", &link).await?;
    let decision = decide(&client, ALICE, PLAN).await?;
    assert_eq!(decision, ("Deny".to_owned(), json!(["lock-plan"])));
    assert_allowed_by(&client, ALICE, NOTES, "all").await
}

#[tokio::test]
async fn a_link_must_fill_exactly_the_slots_of_its_template() -> TestResult {
    let client = client(Config::default()).await?;
    put(
        &client,
        "/v1/policies",
        &json!([
            policy("view", VIEW),
            policy("share", SHARE),
            policy("all", EVERYONE)
        ]),
    )
    .await?;
    let cases: [(Value, &[&str]); 8] = [
        (
            json!({"id": "x", "template_id": "view"}),
            &["`x`", "`view`", "?principal"],
        ),
        (
            json!({"id": "x", "template_id": "view", "principal": null}),
            &["?principal"],
        ),
        (
            json!({"id": "x", "template_id": "share", "principal": ALICE}),
            &["`share`", "?resource"],
        ),
        (
            json!({"id": "x", "template_id": "view", "principal": ALICE, "resource": PLAN}),
            &["`view`", "?resource"],
        ),
        (
            json!({"id": "x", "template_id": "view", "principal": "alice"}),
            &["`x`", "principal"],
        ),
        (
            json!({"id": "x", "template_id": "share", "principal": ALICE, "resource": "a b"}),
            &["`x`", "resource"],
        ),
        (
            json!({"id": "x", "template_id": "missing", "principal": ALICE}),
            &["`missing`"],
        ),
        (
            json!({"id": "x", "template_id": "all", "principal": ALICE}),
            &["`all`", "not a template"],
        ),
    ];
    for (link, parts) in cases {
        for (method, body) in [(Method::Post, link.clone()), (Method::Put, json!([link]))] {
            refuses(&client, method, "/v1/links", &body, parts).await?;
        }
    }
    assert_eq!(get(&client, "/v1/links").await?, json!([]));
    Ok(())
}

#[tokio::test]
async fn an_id_belongs_to_one_policy_template_or_link() -> TestResult {
    let client = client_with_link().await?;
    post(&client, "/v1/policies", &policy("all", EVERYONE)).await?;
    let policies = get(&client, "/v1/policies").await?;
    let links = get(&client, "/v1/links").await?;

    for id in ["alice-view", "view", "all"] {
        let link = json!({"id": id, "template_id": "view", "principal": BOB});
        let (status, answer) = send(&client, Method::Post, "/v1/links", Some(&link)).await?;
        assert_eq!(status, Status::Conflict, "{answer}");
        assert!(
            answer["description"]
                .as_str()
                .is_some_and(|text| text.contains(id)),
            "{answer}"
        );
        for content in [VIEW, EVERYONE] {
            let (status, answer) = send(
                &client,
                Method::Post,
                "/v1/policies",
                Some(&policy(id, content)),
            )
            .await?;
            assert_eq!(status, Status::Conflict, "{answer}");
            assert!(
                answer["description"]
                    .as_str()
                    .is_some_and(|text| text.contains(id)),
                "{answer}"
            );
        }
        if id != "alice-view" {
            refuses(
                &client,
                Method::Put,
                "/v1/links",
                &json!([link]),
                &[&format!("ID `{id}` belongs to a policy")],
            )
            .await?;
        }
    }
    for content in [VIEW, EVERYONE] {
        refuses(
            &client,
            Method::Put,
            "/v1/policies/alice-view",
            &json!({"content": content}),
            &["`alice-view` belongs to a link"],
        )
        .await?;
        refuses(
            &client,
            Method::Put,
            "/v1/policies",
            &json!([policy("view", VIEW), policy("alice-view", content)]),
            &["`alice-view` belongs to a link"],
        )
        .await?;
    }
    refuses(
        &client,
        Method::Put,
        "/v1/links",
        &json!([alice_view(), alice_view()]),
        &["`alice-view` occurs twice"],
    )
    .await?;
    assert_eq!(get(&client, "/v1/policies").await?, policies);
    assert_eq!(get(&client, "/v1/links").await?, links);
    Ok(())
}

#[tokio::test]
async fn an_empty_id_is_refused() -> TestResult {
    let client = client_with_link().await?;
    let link = json!({"id": "", "template_id": "view", "principal": BOB});
    for (path, stored, new) in [
        ("/v1/policies", policy("view", VIEW), policy("", EVERYONE)),
        ("/v1/policies", policy("view", VIEW), policy("", VIEW)),
        ("/v1/links", alice_view(), link),
    ] {
        let list = json!([stored.clone(), new.clone()]);
        for (method, body) in [(Method::Post, new), (Method::Put, list)] {
            refuses(&client, method, path, &body, &["ID", "empty"]).await?;
        }
        assert_eq!(get(&client, path).await?, json!([stored]));
    }
    Ok(())
}

#[tokio::test]
async fn an_empty_id_in_a_file_stops_the_start() -> TestResult {
    let policies = json!([policy("", EVERYONE)]).to_string();
    let policies = TempFile::new("policies.json", &policies)?;
    let link = json!([{"id": "", "template_id": "read-document", "principal": ALICE}]);
    let links = TempFile::new("links.json", &link.to_string())?;
    for config in [
        Config {
            policies: Some(policies.path().to_owned()),
            ..Config::default()
        },
        Config {
            policies: Some(example("templates.json")),
            links: Some(links.path().to_owned()),
            ..Config::default()
        },
    ] {
        let error = start_error(config).await?;
        assert!(error.contains("must not be empty"), "{error}");
    }
    Ok(())
}

#[tokio::test]
async fn a_policy_may_take_the_id_of_a_link_that_leaves_in_the_same_update() -> TestResult {
    let client = client_with_link().await?;
    put(
        &client,
        "/v1/policies",
        &json!([policy("alice-view", EVERYONE)]),
    )
    .await?;
    assert_eq!(get(&client, "/v1/links").await?, json!([]));
    assert_allowed_by(&client, BOB, PLAN, "alice-view").await
}

#[tokio::test]
async fn links_and_policies_are_listed_apart() -> TestResult {
    let client = client_with_link().await?;
    post(&client, "/v1/policies", &policy("all", EVERYONE)).await?;
    let policies = get(&client, "/v1/policies").await?;
    let mut policy_ids = ids(&policies)?;
    policy_ids.sort_unstable();
    assert_eq!(policy_ids, ["all", "view"]);
    assert_eq!(get(&client, "/v1/links").await?, json!([alice_view()]));

    for (method, path) in [
        (Method::Get, "/v1/policies/alice-view"),
        (Method::Delete, "/v1/policies/alice-view"),
        (Method::Get, "/v1/links/view"),
        (Method::Delete, "/v1/links/view"),
        (Method::Get, "/v1/links/all"),
        (Method::Delete, "/v1/links/all"),
        (Method::Get, "/v1/links/nobody"),
        (Method::Delete, "/v1/links/nobody"),
    ] {
        assert_missing(&client, method, path).await?;
    }
    assert_allowed_by(&client, BOB, PLAN, "all").await
}

#[tokio::test]
async fn links_are_listed_by_id_whatever_the_order_of_writes() -> TestResult {
    let client = client(Config::default()).await?;
    put(
        &client,
        "/v1/policies",
        &json!([policy("view", VIEW), policy("share", SHARE)]),
    )
    .await?;
    let link = |id: &str| json!({"id": id, "template_id": "view", "principal": ALICE});
    let shared = json!({
        "id": "b", "template_id": "share", "principal": ALICE, "resource": PLAN
    });
    let expected = json!([link("a"), shared, link("c"), link("d")]);
    let replaced = accepted(
        &client,
        Method::Put,
        "/v1/links",
        Some(&json!([link("d"), shared, link("a")])),
    )
    .await?;
    assert_eq!(replaced, json!([link("a"), shared, link("d")]));
    post(&client, "/v1/links", &link("c")).await?;
    assert_eq!(get(&client, "/v1/links").await?, expected);
    put(
        &client,
        "/v1/policies/view",
        &json!({"content": "permit(principal in ?principal, action, resource);"}),
    )
    .await?;
    assert_eq!(get(&client, "/v1/links").await?, expected);
    Ok(())
}

#[tokio::test]
async fn replacing_the_links_drops_the_old_ones() -> TestResult {
    let client = client_with_link().await?;
    let bob = json!({"id": "bob-view", "template_id": "view", "principal": BOB});
    put(&client, "/v1/links", &json!([bob])).await?;
    assert_eq!(get(&client, "/v1/links").await?, json!([bob]));
    assert_denied(&client, ALICE, PLAN).await?;
    assert_allowed_by(&client, BOB, PLAN, "bob-view").await?;
    put(&client, "/v1/links", &json!([])).await?;
    assert_denied(&client, BOB, PLAN).await
}

#[tokio::test]
async fn deleting_a_link_ends_its_effect_and_frees_its_id() -> TestResult {
    let client = client_with_link().await?;
    delete(&client, "/v1/links/alice-view").await?;
    assert_denied(&client, ALICE, PLAN).await?;
    assert_missing(&client, Method::Delete, "/v1/links/alice-view").await?;
    post(&client, "/v1/policies", &policy("alice-view", EVERYONE)).await?;
    Ok(())
}

#[tokio::test]
async fn updating_a_template_applies_the_new_text_to_its_links() -> TestResult {
    let only_plan = r#"permit(principal == ?principal, action, resource == Document::"plan");"#;
    for (path, body) in [
        ("/v1/policies/view", json!({"content": only_plan})),
        ("/v1/policies", json!([policy("view", only_plan)])),
    ] {
        let client = client_with_link().await?;
        assert_allowed_by(&client, ALICE, NOTES, "alice-view").await?;
        put(&client, path, &body).await?;
        assert_eq!(get(&client, "/v1/links").await?, json!([alice_view()]));
        assert_allowed_by(&client, ALICE, PLAN, "alice-view").await?;
        assert_denied(&client, ALICE, NOTES).await?;
    }
    Ok(())
}

#[tokio::test]
async fn an_update_that_no_longer_fits_the_links_is_refused() -> TestResult {
    let client = client_with_link().await?;
    let bob = json!({"id": "bob-view", "template_id": "view", "principal": BOB});
    post(&client, "/v1/links", &bob).await?;
    let resource_only = "permit(principal, action, resource == ?resource);";
    for content in [SHARE, resource_only, EVERYONE] {
        for (path, body) in [
            ("/v1/policies/view", json!({"content": content})),
            ("/v1/policies", json!([policy("view", content)])),
        ] {
            refuses(
                &client,
                Method::Put,
                path,
                &body,
                &["`view`", "`alice-view`", "`bob-view`"],
            )
            .await?;
        }
    }
    assert_eq!(
        get(&client, "/v1/policies").await?,
        json!([policy("view", VIEW)])
    );
    assert_allowed_by(&client, ALICE, PLAN, "alice-view").await?;
    assert_allowed_by(&client, BOB, PLAN, "bob-view").await
}

#[tokio::test]
async fn a_policy_and_a_template_without_links_replace_each_other() -> TestResult {
    let client = client(Config::default()).await?;
    for content in [EVERYONE, VIEW, SHARE, EVERYONE] {
        put(&client, "/v1/policies/one", &json!({"content": content})).await?;
        let expected = json!([policy("one", content)]);
        assert_eq!(get(&client, "/v1/policies").await?, expected);
    }
    assert_allowed_by(&client, ALICE, PLAN, "one").await?;
    put(&client, "/v1/policies", &json!([policy("one", VIEW)])).await?;
    assert_denied(&client, ALICE, PLAN).await
}

#[tokio::test]
async fn removing_a_template_removes_its_links() -> TestResult {
    let keep = json!({"id": "bob-keep", "template_id": "keep", "principal": BOB});
    for listed in [false, true] {
        let client = client_with_link().await?;
        post(&client, "/v1/policies", &policy("keep", VIEW)).await?;
        post(&client, "/v1/links", &keep).await?;
        if listed {
            put(&client, "/v1/policies", &json!([policy("keep", VIEW)])).await?;
        } else {
            delete(&client, "/v1/policies/view").await?;
        }
        assert_eq!(get(&client, "/v1/links").await?, json!([keep]));
        assert_denied(&client, ALICE, PLAN).await?;
        assert_allowed_by(&client, BOB, PLAN, "bob-keep").await?;

        post(&client, "/v1/policies", &policy("view", VIEW)).await?;
        assert_denied(&client, ALICE, PLAN).await?;
        post(&client, "/v1/links", &alice_view()).await?;
    }
    Ok(())
}

fn schema() -> TestResult<Value> {
    Ok(serde_json::from_slice(&std::fs::read(
        "examples/schema.json",
    )?)?)
}

#[tokio::test]
async fn a_schema_checks_templates_and_links() -> TestResult {
    let client = client(Config::default()).await?;
    put(&client, "/v1/schema", &schema()?).await?;
    let unknown_action = r#"permit(principal == ?principal, action == Action::"fly", resource);"#;
    for (method, path, body) in [
        (Method::Post, "/v1/policies", policy("view", unknown_action)),
        (
            Method::Put,
            "/v1/policies/view",
            json!({"content": unknown_action}),
        ),
        (
            Method::Put,
            "/v1/policies",
            json!([policy("view", unknown_action)]),
        ),
    ] {
        refuses(&client, method, path, &body, &["fly"]).await?;
    }
    post(&client, "/v1/policies", &policy("view", VIEW)).await?;
    let robot = json!({"id": "robot", "template_id": "view", "principal": "Robot::\"r2\""});
    for (method, body) in [(Method::Post, robot.clone()), (Method::Put, json!([robot]))] {
        refuses(&client, method, "/v1/links", &body, &["`robot`", "Robot"]).await?;
    }
    post(&client, "/v1/links", &alice_view()).await?;
    assert_allowed_by(&client, ALICE, PLAN, "alice-view").await
}

#[tokio::test]
async fn a_schema_change_keeps_the_links_and_checks_them() -> TestResult {
    let client = client_with_link().await?;
    let mut without_user = schema()?;
    let types = without_user[""]["entityTypes"]
        .as_object_mut()
        .ok_or("Expected entity types")?;
    types.remove("User");
    let actions = without_user[""]["actions"]
        .as_object_mut()
        .ok_or("Expected actions")?;
    for action in actions.values_mut() {
        action["appliesTo"]["principalTypes"] = json!(["Role"]);
    }
    refuses(
        &client,
        Method::Put,
        "/v1/schema",
        &without_user,
        &["`alice-view`", "User"],
    )
    .await?;
    put(&client, "/v1/schema", &schema()?).await?;
    assert_eq!(get(&client, "/v1/links").await?, json!([alice_view()]));
    assert_allowed_by(&client, ALICE, PLAN, "alice-view").await?;
    delete(&client, "/v1/schema").await?;
    assert_eq!(get(&client, "/v1/links").await?, json!([alice_view()]));
    assert_allowed_by(&client, ALICE, PLAN, "alice-view").await
}

/// The requests of a client that sends one policy per file and reads the list back.
#[tokio::test]
async fn a_policy_client_can_load_templates_file_by_file() -> TestResult {
    let client = client(Config::default()).await?;
    let files = [
        ("policies/all.cedar", EVERYONE),
        ("policies/view.cedar", VIEW),
        ("policies/share.cedar", SHARE),
    ];
    let path = |id: &str| format!("/v1/policies/{}", id.replace('/', "%2F"));
    let link = json!({
        "id": "alice-view", "template_id": "policies/view.cedar", "principal": ALICE
    });
    for round in 0..2 {
        for (id, content) in files {
            put(&client, &path(id), &json!({"content": content})).await?;
        }
        let list = get(&client, "/v1/policies").await?;
        let list = list.as_array().ok_or("Expected a list")?;
        assert_eq!(list.len(), files.len());
        for (id, content) in files {
            assert!(list.contains(&policy(id, content)));
        }
        if round == 0 {
            post(&client, "/v1/links", &link).await?;
        }
        assert_eq!(get(&client, "/v1/links").await?, json!([link]));
    }
    for (id, _) in files {
        delete(&client, &path(id)).await?;
        assert_missing(&client, Method::Delete, &path(id)).await?;
    }
    assert_eq!(get(&client, "/v1/policies").await?, json!([]));
    assert_eq!(get(&client, "/v1/links").await?, json!([]));
    Ok(())
}

fn example(name: &str) -> PathBuf {
    PathBuf::from("examples").join(name)
}

#[tokio::test]
async fn the_template_example_starts_and_decides() -> TestResult {
    let client = client(Config {
        schema: Some(example("schema.json")),
        data: Some(example("data.json")),
        policies: Some(example("templates.json")),
        links: Some(example("links.json")),
        ..Config::default()
    })
    .await?;
    let links: Value = serde_json::from_slice(&std::fs::read(example("links.json"))?)?;
    assert_eq!(get(&client, "/v1/links").await?, links);
    let document = r#"Document::"cedar-agent.pdf""#;
    assert_allowed_by(
        &client,
        r#"User::"viewer.1@domain.com""#,
        document,
        "viewers-read-cedar-agent",
    )
    .await?;
    assert_denied(&client, r#"User::"editor.1@domain.com""#, document).await
}

#[tokio::test]
async fn a_wrong_links_file_stops_the_start() -> TestResult {
    let templates = Some(example("templates.json"));
    for (policies, links, reason) in [
        (templates.clone(), "examples/absent.json", "Cannot read"),
        (templates.clone(), "Cargo.toml", "Expected a JSON file"),
        (templates, "examples/policies.json", "template_id"),
        (None, "examples/links.json", "`read-document`"),
    ] {
        let config = Config {
            policies,
            links: Some(links.into()),
            ..Config::default()
        };
        let message = start_error(config).await?;
        for part in [links, reason] {
            assert!(message.contains(part), "{message:?} lacks {part:?}");
        }
    }
    Ok(())
}

#[tokio::test]
async fn ids_are_answered_as_submitted() -> TestResult {
    let client = client(Config::default()).await?;
    let (all, view, link) = (r#"a"ll\"#, r#"vi"ew\"#, r#"li"nk\"#);
    let policies = json!([policy(all, EVERYONE), policy(view, VIEW)]);
    put(&client, "/v1/policies", &policies).await?;
    let links = json!([{"id": link, "template_id": view, "principal": ALICE}]);
    put(&client, "/v1/links", &links).await?;
    assert_eq!(get(&client, "/v1/policies").await?, policies);
    assert_eq!(get(&client, "/v1/links").await?, links);
    assert_eq!(get(&client, "/v1/links/li%22nk%5C").await?, links[0]);
    let decision = decide(&client, ALICE, PLAN).await?;
    assert_eq!(decision, ("Allow".to_owned(), json!([all, link])));
    Ok(())
}
