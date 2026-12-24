//! Residuals of policies that nest deeply.
use rocket::http::{Method, Status};
use rocket::local::asynchronous::Client;
use rocket::serde::json::{serde_json, serde_json::json, Value};
use serde::Deserialize;

use super::{client, PARTIAL};
use crate::http_tests::nesting::{conditions, on_agent_thread, policies, schema};
use crate::http_tests::{policy, post, put, refusal, TestResult};

fn context() -> Value {
    json!({"yes": true, "no": false, "one": 1})
}

fn known_call() -> Value {
    json!({
        "principal": r#"User::"alice""#,
        "action": r#"Action::"read""#,
        "resource": r#"Doc::"notes""#,
        "context": context(),
    })
}

fn unknown_principal() -> Value {
    json!({
        "principal_type": "User",
        "action": r#"Action::"read""#,
        "resource": r#"Doc::"notes""#,
        "context": context(),
    })
}

fn unknown_context() -> Value {
    json!({
        "principal": r#"User::"alice""#,
        "action": r#"Action::"read""#,
        "resource": r#"Doc::"notes""#,
    })
}

/// An answer without the JSON form of the residuals, which nests too deep for a JSON reader with
/// the usual limit.
#[derive(Deserialize)]
struct Answer {
    decision: Option<String>,
    residuals: Vec<Residual>,
}

#[derive(Deserialize)]
struct Residual {
    id: String,
    content: String,
}

async fn agent() -> TestResult<Client> {
    let client = client().await?;
    put(&client, "/v1/schema", &schema()).await?;
    let data = json!([{"uid": {"type": "Doc", "id": "notes"}, "attrs": {}, "parents": []}]);
    put(&client, "/v1/data", &data).await?;
    Ok(client)
}

#[test]
fn a_residual_within_the_limit_is_written() -> TestResult {
    on_agent_thread(|| async {
        let client = agent().await?;
        for (shape, condition) in conditions(980) {
            put(&client, "/v1/policies", &policies(&condition)).await?;
            let request = client.post(PARTIAL).json(&unknown_context());
            let text = request.dispatch().await.into_string().await;
            let text = text.ok_or("No answer")?;
            let answer: Answer = serde_json::from_str(&text)?;
            assert_eq!(answer.decision, None, "{shape}");
            let ids: Vec<&str> = answer.residuals.iter().map(|it| it.id.as_str()).collect();
            assert_eq!(ids, ["all", "long"], "{shape}");
            // What is left of the policy is a policy again, and decides like the stored one.
            let long = &answer.residuals[1].content;
            let policies = json!([
                policy("all", "permit(principal, action, resource);"),
                policy("long", long)
            ]);
            put(&client, "/v1/policies", &policies).await?;
            let answer = post(&client, "/v1/is_authorized", &known_call()).await?;
            assert_eq!(answer["decision"], "Deny", "{shape}");
        }
        Ok(())
    })
}

// This test's own threads have the default stack, too small for the policy.
#[tokio::test]
async fn partial_evaluation_without_the_stack_gives_no_answer() -> TestResult {
    let client = agent().await?;
    let condition = format!("context.no{} || context.yes", " || context.no".repeat(990));
    put(&client, "/v1/policies", &policies(&condition)).await?;
    for call in [unknown_principal(), unknown_context()] {
        let response = client.post(PARTIAL).json(&call).dispatch().await;
        let status = response.status();
        let text = response.into_string().await.unwrap_or_default();
        assert_eq!(status, Status::InternalServerError, "{call}: {text}");
        assert!(text.contains("stack"), "{text}");
    }
    Ok(())
}

fn chain(test: &str, levels: usize) -> Value {
    let open = format!("if {test} then ").repeat(levels);
    let close = " else context.no".repeat(levels);
    policies(&format!("{open}context.yes{close}"))
}

// Cedar copies both branches of an `if` whose test the schema decides, so each level doubles them.
#[test]
fn an_if_chain_that_cedar_would_double_too_often_is_refused() -> TestResult {
    on_agent_thread(|| async {
        let client = agent().await?;
        for test in [
            "true",
            "(!(context.yes && action != Action::\"read\"))",
            "principal is User",
            "context has yes",
            "{yes: true}.yes",
        ] {
            put(&client, "/v1/policies", &chain(test, 8)).await?;
            let answer = post(&client, PARTIAL, &unknown_principal()).await?;
            assert_eq!(answer["decision"], "Deny", "{test}");
            put(&client, "/v1/policies", &chain(test, 18)).await?;
            let reason = refusal(&client, Method::Post, PARTIAL, &unknown_principal()).await?;
            assert!(reason.contains("policy long"), "{test}: {reason}");
            let answer = post(&client, "/v1/is_authorized", &known_call()).await?;
            assert_eq!(answer["decision"], "Deny", "{test}");
        }
        Ok(())
    })
}

#[test]
fn an_if_chain_in_a_linked_template_is_refused_with_its_id() -> TestResult {
    on_agent_thread(|| async {
        let client = agent().await?;
        let mut list = chain("resource is Doc", 18);
        let content = list[1]["content"].as_str().ok_or("No content")?;
        list[1]["content"] = json!(content.replacen("resource", "resource == ?resource", 1));
        put(&client, "/v1/policies", &list).await?;
        let link = json!({"id": "link", "template_id": "long", "resource": r#"Doc::"notes""#});
        post(&client, "/v1/links", &link).await?;
        let reason = refusal(&client, Method::Post, PARTIAL, &unknown_principal()).await?;
        assert!(reason.contains("policy long"), "{reason}");
        Ok(())
    })
}

#[test]
fn an_if_chain_that_compares_values_is_answered() -> TestResult {
    on_agent_thread(|| async {
        let client = agent().await?;
        for test in ["context.one == 1", "context.one < 2", "!([1].contains(2))"] {
            put(&client, "/v1/policies", &chain(test, 200)).await?;
            let answer = post(&client, PARTIAL, &unknown_principal()).await?;
            assert_eq!(answer["decision"], "Deny", "{test}");
        }
        Ok(())
    })
}
