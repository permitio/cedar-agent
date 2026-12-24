//! The tokens, and which method a request has.
use rocket::http::{ContentType, Header, Method, Status};
use rocket::serde::json::{serde_json::json, Value};

use crate::http_tests::{client, query, TestResult, DECIDE};
use crate::Config;

const MAIN: &str = "test-only";
const DECISION: &str = "decide-only";

fn both_tokens() -> TestResult<Config> {
    Ok(Config {
        authentication: Some(MAIN.parse()?),
        decision_authentication: Some(DECISION.parse()?),
        ..Config::default()
    })
}

#[tokio::test]
async fn decisions_accept_the_main_and_the_decision_token() -> TestResult {
    let client = client(both_tokens()?).await?;
    let mut list_call = query();
    let fields = list_call.as_object_mut().ok_or("Expected an object")?;
    fields.remove("resource");
    fields.insert("resource_type".to_owned(), json!("Document"));
    // Without a schema, a partial request that passes the guard is refused.
    for (path, call, accepted) in [
        (DECIDE, query(), Status::Ok),
        ("/v1/allowed_resources", list_call, Status::Ok),
        ("/v1/is_authorized_partial", query(), Status::BadRequest),
    ] {
        for (tokens, expected) in [
            (vec![MAIN], accepted),
            (vec![DECISION], accepted),
            (vec![], Status::Unauthorized),
            (vec!["wrong"], Status::Unauthorized),
            (vec![DECISION, DECISION], Status::Unauthorized),
            (vec![MAIN, DECISION], Status::Unauthorized),
        ] {
            let mut request = client.post(path).json(&call);
            for token in &tokens {
                request.add_header(Header::new("Authorization", *token));
            }
            let status = request.dispatch().await.status();
            assert_eq!(status, expected, "{path} {tokens:?}");
        }
    }
    Ok(())
}

#[tokio::test]
async fn the_other_endpoints_need_the_main_token_once() -> TestResult {
    let client = client(both_tokens()?).await?;
    for (tokens, expected) in [
        (vec![MAIN], Status::Ok),
        (vec![], Status::Unauthorized),
        (vec!["wrong"], Status::Unauthorized),
        (vec![MAIN, "wrong"], Status::Unauthorized),
        (vec![MAIN, MAIN], Status::Unauthorized),
    ] {
        let mut request = client.get("/v1/policies");
        for token in &tokens {
            request.add_header(Header::new("Authorization", *token));
        }
        let status = request.dispatch().await.status();
        assert_eq!(status, expected, "{tokens:?}");
    }
    assert_eq!(client.get("/health").dispatch().await.status(), Status::Ok);
    Ok(())
}

#[tokio::test]
async fn the_decision_token_opens_nothing_else() -> TestResult {
    let client = client(both_tokens()?).await?;
    let mut checked = 0;
    for route in client.rocket().routes() {
        let mut path = String::new();
        for segment in route.uri.path().split('/').skip(1) {
            path.push('/');
            path.push_str(if segment.starts_with('<') {
                "one"
            } else {
                segment
            });
        }
        let public = ["", "/health", "/swagger-ui", "/rapidoc"]
            .into_iter()
            .any(|base| route.uri.base().trim_end_matches('/') == base)
            || ["/v1", "/v1/", "/v1/openapi.json"].contains(&path.as_str());
        let decision = [
            "/v1/is_authorized",
            "/v1/is_authorized_partial",
            "/v1/allowed_resources",
        ]
        .contains(&path.as_str());
        if public || decision {
            continue;
        }
        checked += 1;
        let mut request = client
            .req(route.method, &path)
            .header(Header::new("Authorization", DECISION));
        if route.method != Method::Get {
            request = request.header(ContentType::JSON).body("[]");
        }
        let response = request.dispatch().await;
        assert_eq!(
            response.status(),
            Status::Unauthorized,
            "{} {path}",
            route.method
        );
        let error = response.into_json::<Value>().await;
        let error = error.ok_or("Missing error")?;
        assert_eq!(error["code"], 401);
        assert!(!error.to_string().contains(DECISION));
    }
    assert!(checked >= 12, "Only {checked} routes were checked");
    Ok(())
}

#[tokio::test]
async fn a_main_token_alone_guards_decisions_too() -> TestResult {
    let config = Config {
        authentication: Some(MAIN.parse()?),
        ..Config::default()
    };
    let client = client(config).await?;
    for (token, expected) in [(MAIN, Status::Ok), (DECISION, Status::Unauthorized)] {
        let request = client.post("/v1/is_authorized").json(&query());
        let request = request.header(Header::new("Authorization", token));
        assert_eq!(request.dispatch().await.status(), expected);
    }
    Ok(())
}

#[tokio::test]
async fn a_form_cannot_choose_the_method() -> TestResult {
    let client = client(Config::default()).await?;
    let schema = json!({"": {"entityTypes": {"User": {}}, "actions": {}}});
    let entities = json!([{"uid": {"type": "User", "id": "alice"}, "attrs": {}, "parents": []}]);
    for (path, value) in [("/v1/schema", schema), ("/v1/data", entities)] {
        let stored = client.put(path).json(&value).dispatch().await;
        assert_eq!(stored.status(), Status::Ok);
        for body in ["_method=DELETE", "&_method=delete"] {
            let request = client.post(path).header(ContentType::Form).body(body);
            assert_eq!(request.dispatch().await.status(), Status::NotFound);
        }
        let kept = client.get(path).dispatch().await.into_json::<Value>().await;
        assert_eq!(kept, Some(value));
        // curl sends this content type with every body, so a real DELETE can have it.
        let request = client.delete(path).header(ContentType::Form).body("a=b");
        assert_eq!(request.dispatch().await.status(), Status::NoContent);
    }
    Ok(())
}
