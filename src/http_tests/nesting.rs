//! Policies and requests with long and deep content, tested over HTTP.
use std::future::Future;

use cedar_agent::parsing::THREAD_STACK_SIZE;
use rocket::http::{Method, Status};
use rocket::local::asynchronous::Client;
use rocket::serde::json::{serde_json, serde_json::json, Value};
use tokio::runtime::Handle;

use crate::http_tests::{
    client, delete, get, post, put, refusal, start_error, TempFile, TestResult, DECIDE,
};
use crate::{runtime, Config};

/// Run a test on a thread like those of the agent. The local client answers on its own thread.
pub fn on_agent_thread<F: Future<Output = TestResult>>(
    test: impl FnOnce() -> F + Send + 'static,
) -> TestResult {
    let runtime = runtime(&rocket::Config::figment())?;
    let handle: Handle = runtime.handle().clone();
    std::thread::Builder::new()
        .stack_size(THREAD_STACK_SIZE)
        .spawn(move || handle.block_on(test()).map_err(|error| error.to_string()))?
        .join()
        .map_err(|_| "The test failed")??;
    Ok(())
}

fn decision() -> Value {
    json!({
        "principal": r#"User::"alice""#,
        "action": r#"Action::"read""#,
        "resource": r#"Doc::"notes""#,
        "context": {"yes": true, "no": false, "one": 1},
    })
}

pub fn schema() -> Value {
    let flag = json!({"type": "Boolean"});
    json!({"": {
        "entityTypes": {"User": {}, "Doc": {}},
        "actions": {"read": {"appliesTo": {
            "principalTypes": ["User"],
            "resourceTypes": ["Doc"],
            "context": {
                "type": "Record",
                "attributes": {"yes": flag, "no": flag, "one": {"type": "Long"}},
            },
        }}},
    }})
}

/// Conditions that hold in every decision, fit a schema and nest `levels` levels.
pub fn conditions(levels: usize) -> Vec<(&'static str, String)> {
    let around = |open: &str, middle: &str, close: &str| {
        format!("{}{middle}{}", open.repeat(levels), close.repeat(levels))
    };
    let half = |open: &str, middle: &str, close: &str| {
        let count = levels / 2;
        format!("{}{middle}{}", open.repeat(count), close.repeat(count))
    };
    vec![
        (
            "or",
            format!(
                "context.no{} || context.yes",
                " || context.no".repeat(levels - 1)
            ),
        ),
        (
            "and",
            format!("context.yes{}", " && context.yes".repeat(levels)),
        ),
        (
            "plus",
            format!("context.one{} > 0", " + 1".repeat(levels - 2)),
        ),
        ("parentheses", around("(", "context.yes", ")")),
        (
            "set",
            format!(
                "{} != {}",
                around("[", "context.yes", "]"),
                around("[", "context.no", "]")
            ),
        ),
        (
            "record",
            format!(
                "{} != {}",
                around("{a: ", "context.yes", "}"),
                around("{a: ", "context.no", "}")
            ),
        ),
        (
            "then",
            around("if context.yes then ", "context.yes", " else context.no"),
        ),
        (
            "else",
            around("if context.no then context.no else ", "context.yes", ""),
        ),
        (
            "not",
            half("!(", "context.yes", ")").replacen("!(", "(", levels / 2 % 2),
        ),
        (
            "call",
            around("[context.yes].contains(", "context.yes", ")"),
        ),
    ]
}

pub fn policies(condition: &str) -> Value {
    json!([
        {"id": "all", "content": "permit(principal, action, resource);"},
        {
            "id": "long",
            "content": format!("forbid(principal, action, resource) when {{ {condition} }};"),
        },
    ])
}

/// Like [`policies`], with a link of a template in place of the policy `long`.
fn linked_policies(condition: &str) -> (Value, Value) {
    let mut list = policies(condition);
    list[1] = json!({
        "id": "deep",
        "content": format!(
            "forbid(principal, action, resource == ?resource) when {{ {condition} }};"
        ),
    });
    let resource = &decision()["resource"];
    let link = json!({"id": "long", "template_id": "deep", "resource": resource});
    (list, json!([link]))
}

async fn client_with_schema() -> TestResult<Client> {
    let client = client(Config::default()).await?;
    put(&client, "/v1/schema", &schema()).await?;
    let data = json!([{"uid": {"type": "Doc", "id": "notes"}, "attrs": {}, "parents": []}]);
    put(&client, "/v1/data", &data).await?;
    Ok(client)
}

async fn answer(client: &Client, path: &'static str, call: &Value) -> (Status, String) {
    let response = client.post(path).json(call).dispatch().await;
    let status = response.status();
    (status, response.into_string().await.unwrap_or_default())
}

/// The decision with other fields, where null takes a field out.
fn decision_with(fields: Value) -> Value {
    let mut call = decision();
    if let (Some(call), Value::Object(fields)) = (call.as_object_mut(), fields) {
        for (name, value) in fields {
            if value.is_null() {
                call.remove(&name);
            } else {
                call.insert(name, value);
            }
        }
    }
    call
}

#[test]
fn policies_and_links_within_the_limit_decide() -> TestResult {
    on_agent_thread(|| async {
        let client = client_with_schema().await?;
        let unknown_principal = json!({"principal": null, "principal_type": "User"});
        let any_doc = json!({"resource": null, "resource_type": "Doc"});
        let cases = [
            (DECIDE, json!({}), r#""reason":["long"]"#),
            (
                "/v1/is_authorized_partial",
                json!({}),
                r#""decision":"Deny""#,
            ),
            (
                "/v1/is_authorized_partial",
                unknown_principal,
                r#""decision":"Deny""#,
            ),
            (
                "/v1/is_authorized_partial",
                json!({"context": null}),
                r#""id":"long""#,
            ),
            (
                "/v1/allowed_resources",
                any_doc,
                r#"{"resources":[],"errors":[]}"#,
            ),
        ];
        for (shape, condition) in conditions(980) {
            for (list, links) in [
                (policies(&condition), json!([])),
                linked_policies(&condition),
            ] {
                let kind = &list[1]["id"];
                // The schema comes last too, to validate what is stored.
                for (path, body) in [
                    ("/v1/policies", &list),
                    ("/v1/links", &links),
                    ("/v1/schema", &schema()),
                ] {
                    let response = client.put(path).json(body).dispatch().await;
                    let status = response.status();
                    let text = response.into_string().await.unwrap_or_default();
                    let start = &text[..300.min(text.len())];
                    assert_eq!(status, Status::Ok, "{shape} {kind} {path}: {start}");
                }
                for (path, fields, expected) in &cases {
                    let call = decision_with(fields.clone());
                    let (status, text) = answer(&client, path, &call).await;
                    let case = format!("{shape} {kind} {path} {fields}");
                    let start = &text[..300.min(text.len())];
                    assert_eq!(status, Status::Ok, "{case}: {start}");
                    assert!(text.contains(expected), "{case}: {start}");
                }
            }
        }
        Ok(())
    })
}

#[test]
fn a_policy_over_the_limit_is_refused() -> TestResult {
    on_agent_thread(|| async {
        let client = client(Config::default()).await?;
        for levels in [1100, 40_000] {
            for (shape, condition) in conditions(levels) {
                let list = policies(&condition);
                let policy = json!({"content": list[1]["content"]});
                let requests = [
                    client.put("/v1/policies").json(&list),
                    client.post("/v1/policies").json(&list[1]),
                    client.put("/v1/policies/long").json(&policy),
                ];
                for request in requests {
                    let response = request.dispatch().await;
                    let status = response.status();
                    let answer: Option<Value> = response.into_json().await;
                    let text = answer.ok_or("Missing error")?["description"].to_string();
                    assert_eq!(status, Status::BadRequest, "{shape} {levels}: {text}");
                    assert!(text.contains("long") && text.contains("1000"), "{text}");
                }
            }
        }
        assert_eq!(get(&client, "/v1/policies").await?, json!([]));
        Ok(())
    })
}

#[test]
fn a_long_chain_is_refused_where_it_passes_the_limit() -> TestResult {
    on_agent_thread(|| async {
        let client = client(Config::default()).await?;
        for (operand, operator) in [
            ("context.no", " || "),
            ("context.yes", " && "),
            (r#"principal == User::"a""#, " ||\n"),
            ("1", " + "),
            ("(1)", "-"),
            ("1", " - -"),
            ("1", " * "),
            ("a", "."),
            (r#"context.x["y"]"#, " // ||\n || "),
        ] {
            let chain =
                |operators| operand.to_owned() + &(operator.to_owned() + operand).repeat(operators);
            for list in [policies(&chain(1001)), json!([template(&chain(1001))])] {
                let text = refusal(&client, Method::Put, "/v1/policies", &list).await?;
                assert!(
                    text.contains("1000 levels deep at byte"),
                    "{operator}: {text}"
                );
            }
        }
        Ok(())
    })
}

#[test]
fn many_mistakes_count_as_levels() -> TestResult {
    on_agent_thread(|| async {
        let client = client(Config::default()).await?;
        for mistake in [
            "a( && )a, ",
            "(a a), ",
            "[1 \"x\"], ",
            "({} {}), ",
            "(a if a then a else a), ",
            "(|| a), ",
            "(a then then a), ",
            "(== a), ",
            "a, , ",
            "(a]), ",
            "(a + ), ",
            "(; a), ",
        ] {
            for (count, expected) in [(1, "unexpected"), (1001, "1000 levels deep at byte")] {
                let condition = format!("[{}a]", mistake.repeat(count));
                let list = policies(&condition);
                let text = refusal(&client, Method::Put, "/v1/policies", &list).await?;
                assert!(text.contains(expected), "{mistake} {count}: {text}");
            }
        }
        Ok(())
    })
}

#[test]
fn valid_syntax_is_no_mistake() -> TestResult {
    on_agent_thread(|| async {
        let client = client(Config::default()).await?;
        let one = r#"(principal is User in User::"a" && resource in [Doc::"b", A::Doc::"c",] &&
            context has a.b && context["a b"].containsAll([1, {}, [],]) && context.c like "x*\"" // a comment " (
            || !(!!context.yes) && -7 - -1 * 2 + 3 >= 5 && 1 < 2 && 2 > 1 && 1 <= 2 && 1 != 2
            && (if principal == resource then true else {a: 1, "b": [[2]]}.a == 1)), "#;
        let content = format!(
            r#"@id("a") @b forbid(principal in ?principal, action in [Action::"read",], resource)
            when {{ [{}true].contains(true) }} unless {{ false }};"#,
            one.repeat(1100)
        );
        let list = json!([{"id": "all", "content": content}]);
        put(&client, "/v1/policies", &list).await?;
        Ok(())
    })
}

#[test]
fn wide_policies_have_no_limit() -> TestResult {
    on_agent_thread(|| async {
        let client = client_with_schema().await?;
        let chain = "context.no || ".repeat(900) + "context.yes";
        let sum = "1 - -".repeat(450) + "context.one > 0 && ";
        for (shape, condition) in [
            (
                "numbers",
                format!("[{}].contains(context.one)", "1, ".repeat(20_000)),
            ),
            (
                "users",
                format!("principal in [{}]", r#"User::"alice", "#.repeat(20_000)),
            ),
            (
                "calls",
                format!("[{}].contains(true)", "[1].contains(1), ".repeat(3000)),
            ),
            (
                "chains in a list",
                format!("[{chain}, {chain}, {chain}].contains(true)"),
            ),
            (
                "chains in brackets",
                format!("({chain}) && ({chain}) && ({chain})"),
            ),
            (
                "and in or",
                "context.no && context.no || ".repeat(900) + "context.yes",
            ),
            ("sums in and", sum.repeat(3) + "context.yes"),
            (
                "chains in if",
                format!("if {chain} then {chain} else {chain}"),
            ),
            (
                "text",
                format!(r#""{0}" == "{0}" // {0}"#, r#"\"(["#.repeat(2000)) + "\n",
            ),
        ] {
            let list = policies(&condition);
            put(&client, "/v1/policies", &list).await?;
            let (_, text) = answer(&client, DECIDE, &decision()).await;
            assert!(text.contains(r#""reason":["long"]"#), "{shape}: {text}");
        }
        Ok(())
    })
}

#[test]
fn a_startup_file_over_the_limit_stops_the_start() -> TestResult {
    let condition = "(".repeat(40_000) + "true" + &")".repeat(40_000);
    for list in [policies(&condition), json!([template(&condition)])] {
        let file = TempFile::new("policies.json", &list.to_string())?;
        let config = Config {
            policies: Some(file.path().to_owned()),
            ..Config::default()
        };
        on_agent_thread(|| async {
            let error = start_error(config).await?;
            assert!(error.contains("1000 levels"), "{error}");
            Ok(())
        })?;
    }
    Ok(())
}

// This test's own thread has the default stack, too small for the policy.
#[tokio::test]
async fn a_policy_that_does_not_fit_the_stack_gives_no_decision() -> TestResult {
    let client = client_with_schema().await?;
    let condition = format!("context.no{} || context.yes", " || context.no".repeat(900));
    put(&client, "/v1/policies", &policies(&condition)).await?;
    let calls = [
        (DECIDE, decision()),
        (DECIDE, decision_with(json!({"entities": []}))),
        ("/v1/is_authorized_partial", decision()),
        (
            "/v1/allowed_resources",
            decision_with(json!({"resource": null, "resource_type": "Doc"})),
        ),
    ];
    for (path, call) in calls {
        let (status, text) = answer(&client, path, &call).await;
        assert_eq!(status, Status::InternalServerError, "{path}: {text}");
        let answer: Value = serde_json::from_str(&text)?;
        let text = answer["description"].as_str().ok_or("Missing text")?;
        assert!(
            text.contains("stack") && text.ends_with(": `long`."),
            "{text}"
        );
    }
    Ok(())
}

#[tokio::test]
async fn other_evaluation_errors_stay_in_the_diagnostics() -> TestResult {
    let client = client(Config::default()).await?;
    put(&client, "/v1/policies", &policies("context.missing")).await?;
    let answer = post(&client, DECIDE, &decision()).await?;
    assert_eq!(answer["decision"], "Allow");
    let errors = answer["diagnostics"]["errors"].to_string();
    assert!(
        errors.contains("long") && errors.contains("missing"),
        "{errors}"
    );
    Ok(())
}

#[test]
fn json_that_nests_too_deep_is_refused_everywhere() -> TestResult {
    on_agent_thread(|| async {
        let client = client(Config::default()).await?;
        for (levels, fits) in [(100, true), (100_000, false)] {
            let value = "[".repeat(levels) + &"]".repeat(levels);
            let element = r#"{"type": "Set", "element": "#.repeat(levels);
            let element = format!(r#"{element}{{"type": "Long"}}{}"#, "}".repeat(levels));
            let uid = r#""uid": {"type": "User", "id": "alice"}, "parents": []"#;
            let entity = format!(r#"[{{{uid}, "attrs": {{"deep": {value}}}}}]"#);
            let mut request = decision().to_string();
            request.pop();
            let shape = format!(r#"{{"type": "Record", "attributes": {{"deep": {element}}}}}"#);
            let schema = format!(
                r#"{{"": {{"entityTypes": {{"User": {{"shape": {shape}}}}}, "actions": {{}}}}}}"#
            );
            let context = request.replace(r#""yes":true"#, &format!(r#""yes":{value}"#)) + "}";
            let decide = "/v1/is_authorized";
            let cases = [
                (client.put("/v1/data"), entity.clone()),
                (client.post(decide), context),
                (
                    client.post(decide),
                    format!(r#"{request}, "entities": {entity}}}"#),
                ),
                (
                    client.post(decide),
                    format!(r#"{request}, "additional_entities": {entity}}}"#),
                ),
                (client.put("/v1/schema"), schema),
            ];
            for (index, (request, body)) in cases.into_iter().enumerate() {
                let request = request.header(rocket::http::ContentType::JSON).body(body);
                let status = request.dispatch().await.status();
                assert_eq!(status == Status::Ok, fits, "case {index}: {status}");
                assert!(status.code < 500, "case {index}: {status}");
            }
            for path in ["/v1/schema", "/v1/data"] {
                delete(&client, path).await?;
            }
        }
        Ok(())
    })
}

const LINKED: &str = "/v1/policies/deep";

fn template(condition: &str) -> Value {
    json!({
        "id": "deep",
        "content": format!(
            "forbid(principal == ?principal, action, resource == ?resource) when {{ {condition} }};"
        ),
    })
}

#[test]
fn a_template_follows_the_limit_of_policies() -> TestResult {
    on_agent_thread(|| async {
        let client = client(Config::default()).await?;
        let all = policies("true")[0].clone();
        let link = json!({
            "id": "link",
            "template_id": "deep",
            "principal": decision()["principal"],
            "resource": decision()["resource"],
        });
        let list = json!([all, template("true")]);
        put(&client, "/v1/policies", &list).await?;
        post(&client, "/v1/links", &link).await?;
        for (levels, expected) in [
            (980, Status::Ok),
            (1100, Status::BadRequest),
            (40_000, Status::BadRequest),
        ] {
            for (shape, condition) in conditions(levels) {
                let deep = template(&condition);
                let mut other = deep.clone();
                other["id"] = json!(format!("other-{levels}"));
                let writes = [
                    client
                        .put(LINKED)
                        .json(&json!({"content": deep["content"]})),
                    client.put("/v1/policies").json(&json!([all, deep])),
                    client.post("/v1/policies").json(&other),
                ];
                for request in writes {
                    let response = request.dispatch().await;
                    let status = response.status();
                    let answer: Value = response.into_json().await.ok_or("Missing answer")?;
                    assert_eq!(status, expected, "{shape} {levels}");
                    if expected != Status::Ok {
                        let text = answer["description"].to_string();
                        assert!(text.contains("1000"), "{shape} {levels}: {text}");
                    }
                }
                for request in [
                    client.put("/v1/links").json(&json!([link])),
                    client.post(DECIDE).json(&decision()),
                ] {
                    let response = request.dispatch().await;
                    assert_eq!(response.status(), Status::Ok, "{shape} {levels}");
                    let answer: Value = response.into_json().await.ok_or("Missing answer")?;
                    if answer.is_object() {
                        assert_eq!(answer["decision"], "Deny", "{shape} {levels}: {answer}");
                        let reason = &answer["diagnostics"]["reason"];
                        assert_eq!(reason, &json!(["link"]), "{shape} {levels}");
                    }
                }
            }
        }
        Ok(())
    })
}

#[tokio::test]
async fn the_entities_of_a_link_cannot_nest() -> TestResult {
    let client = client(Config::default()).await?;
    post(&client, "/v1/policies", &template("true")).await?;
    let count = 100_000;
    let entities = [
        ("(".repeat(count), Status::BadRequest),
        ("[".repeat(count), Status::BadRequest),
        ("User::{a: ".repeat(count), Status::BadRequest),
        ("if ".repeat(count), Status::BadRequest),
        ("!".repeat(count), Status::BadRequest),
        (format!(r#"{}User::"a""#, "A::".repeat(count)), Status::Ok),
        (format!(r#"User::"{}""#, "(".repeat(count)), Status::Ok),
    ];
    for (index, (uid, expected)) in entities.into_iter().enumerate() {
        let link = json!({
            "id": format!("link-{index}"),
            "template_id": "deep",
            "principal": uid,
            "resource": decision()["resource"],
        });
        let request = client.post("/v1/links").json(&link);
        assert_eq!(request.dispatch().await.status(), expected, "case {index}");
    }
    Ok(())
}
