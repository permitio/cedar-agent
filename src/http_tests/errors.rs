//! The form and the text of errors, and the size of bodies.
use rocket::data::Limits;
use rocket::http::{ContentType, Header, Method, Status};
use rocket::local::asynchronous::{Client, LocalResponse};
use rocket::serde::json::{serde_json::json, Value};
use rocket::{get, put, routes};

use crate::body::{JsonBody, TextBody};
use crate::errors::catchers;
use crate::http_tests::{client, query, TestResult};
use crate::Config;

/// Checks the shape of an error and returns its reason and description.
async fn error(response: LocalResponse<'_>) -> TestResult<(String, String)> {
    let status = response.status();
    assert_eq!(response.content_type(), Some(ContentType::JSON));
    let body = response.into_json::<Value>().await.ok_or("Missing error")?;
    let fields = body.as_object().ok_or("Expected an object")?;
    assert_eq!(fields.len(), 3, "{body}");
    assert_eq!(body["code"], status.code);
    let reason = body["reason"].as_str().ok_or("Missing reason")?;
    let description = body["description"].as_str().ok_or("Missing description")?;
    Ok((reason.to_owned(), description.to_owned()))
}

async fn send<'c>(
    client: &'c Client,
    method: Method,
    path: &'c str,
    body: impl AsRef<[u8]>,
) -> LocalResponse<'c> {
    let request = client.req(method, path).header(ContentType::JSON);
    request.body(body).dispatch().await
}

#[tokio::test]
async fn takes_bodies_far_over_one_mebibyte() -> TestResult {
    let client = client(Config::default()).await?;
    let mut entities = Vec::new();
    for number in 0..20_000 {
        entities.push(json!({
            "uid": {"type": "User", "id": format!("user-{number}")},
            "attrs": {"department": "engineering"},
            "parents": []
        }));
    }
    let body = json!(entities).to_string();
    assert!(body.len() > 1_500_000);
    let response = send(&client, Method::Put, "/v1/data", body).await;
    assert_eq!(response.status(), Status::Ok);
    Ok(())
}

#[tokio::test]
async fn a_body_over_the_limit_names_the_limit_and_the_flag() -> TestResult {
    let body = query().to_string();
    let path = "/v1/is_authorized";
    let limit = u64::try_from(body.len())?;
    for (limit, expected) in [
        (limit, Status::Ok),
        (limit - 1, Status::PayloadTooLarge),
        (16, Status::PayloadTooLarge),
    ] {
        let config = Config {
            max_body_size: Some(limit.into()),
            ..Config::default()
        };
        let client = client(config).await?;
        let response = send(&client, Method::Post, path, &body).await;
        assert_eq!(response.status(), expected);
        if expected != Status::Ok {
            let (_, description) = error(response).await?;
            assert!(description.contains(&format!("{limit}B")), "{description}");
            assert!(description.contains("--max-body-size"), "{description}");
            assert!(
                description.contains("CEDAR_AGENT_MAX_BODY_SIZE"),
                "{description}"
            );
        }
    }
    Ok(())
}

#[tokio::test]
async fn a_body_of_another_shape_says_where_and_not_what() -> TestResult {
    let client = client(Config::default()).await?;
    let many = json!({"id": "a", "content": "permit(principal, action, resource);"});
    let mut policies = vec![many; 5000];
    policies.push(json!({"id": "last", "content": ["hidden"]}));
    let many = json!(policies).to_string();
    let last = format!("[5000].content, line 1, column {}", many.len() - 12);
    let cases = [
        (
            Method::Post,
            "/v1/policies",
            r#"{"id": "hidden"}"#,
            vec!["missing field `content`", "line 1, column 16"],
        ),
        (
            Method::Post,
            "/v1/policies",
            "{\n\"id\": 4242, \"content\": \"hidden\"}",
            vec!["integer, expected a string", "id, line 2, column 10"],
        ),
        (
            Method::Post,
            "/v1/policies",
            r#"{"id": "hidden", "id": "hidden"}"#,
            vec!["duplicate field `id`"],
        ),
        (
            Method::Put,
            "/v1/policies/one",
            r#""hidden, expected `hidden` at line 1 column 1""#,
            vec!["string, expected a JSON object", "line 1, column"],
        ),
        (
            Method::Put,
            "/v1/policies",
            r#"[{"id": "a", "content": "b"}, {"id": "a", "content": true}]"#,
            vec!["boolean, expected a string", "[1].content, line 1, column"],
        ),
        (
            Method::Put,
            "/v1/policies",
            many.as_str(),
            vec!["sequence, expected a string", last.as_str()],
        ),
        (
            Method::Put,
            "/v1/data",
            r#"{"hidden": 4242}"#,
            vec!["map, expected a sequence", "line 1, column"],
        ),
        (
            Method::Post,
            "/v1/is_authorized",
            r#"{"principal": {"hidden": 4242}}"#,
            vec!["map, expected a string", "principal, line 1, column"],
        ),
    ];
    for (method, path, body, expected) in cases {
        let response = send(&client, method, path, body).await;
        assert_eq!(response.status(), Status::UnprocessableEntity, "{path}");
        let (_, description) = error(response).await?;
        for text in expected {
            assert!(description.contains(text), "{text} is not in {description}");
        }
        for value in ["hidden", "4242", "true"] {
            assert!(!description.contains(value), "{value} is in {description}");
        }
    }
    Ok(())
}

#[tokio::test]
async fn a_body_that_is_not_json_says_where() -> TestResult {
    let client = client(Config::default()).await?;
    let cases: [(&[u8], &str); 4] = [
        (b"", "line 1, column 0"),
        (b"[{\"uid\": hidden}]", "line 1, column 10"),
        (b"[\n\"hidden\"", "line 2, column 8"),
        (b"[\"hidden\xff\"]", "line 1, column 9"),
    ];
    for (body, expected) in cases {
        let response = send(&client, Method::Put, "/v1/data", body).await;
        assert_eq!(response.status(), Status::BadRequest);
        let (_, description) = error(response).await?;
        assert!(description.contains(expected), "{description}");
        assert!(!description.contains("hidden"), "{description}");
    }
    Ok(())
}

#[tokio::test]
async fn another_content_type_is_told_which_one_to_send() -> TestResult {
    let client = client(Config::default()).await?;
    let body = query().to_string();
    for content_type in [None, Some(ContentType::Form), Some(ContentType::Plain)] {
        for (method, path) in [
            (Method::Post, "/v1/is_authorized"),
            (Method::Put, "/v1/data"),
            (Method::Put, "/v1/policies/one"),
            (Method::Put, "/v1/policies/one%2Ftwo?three=4"),
            (Method::Put, "/v1/data/"),
            (Method::Put, "/v1/policies/"),
        ] {
            let mut request = client.req(method, path).body(&body);
            if let Some(content_type) = &content_type {
                request.add_header(content_type.clone());
            }
            let response = request.dispatch().await;
            assert_eq!(response.status(), Status::NotFound);
            let (_, description) = error(response).await?;
            let header = "Content-Type: application/json";
            assert!(description.contains(header), "{path}: {description}");
        }
    }
    Ok(())
}

#[tokio::test]
async fn an_unknown_path_does_not_blame_the_content_type() -> TestResult {
    let client = client(Config::default()).await?;
    for (method, path) in [
        (Method::Get, "/v1/nothing"),
        (Method::Put, "/v1/nothing"),
        (Method::Post, "/v1/data"),
        (Method::Put, "/v1/policies/one/two"),
        (Method::Get, "/v1/policies/one"),
        (Method::Delete, "/v1/policies/one"),
    ] {
        let response = client.req(method, path).dispatch().await;
        assert_eq!(response.status(), Status::NotFound);
        let (_, description) = error(response).await?;
        assert!(!description.contains("Content-Type"), "{description}");
    }
    Ok(())
}

#[get("/<code>")]
fn fail(code: u16) -> Status {
    Status::new(code)
}

#[tokio::test]
async fn every_status_has_the_same_shape() -> TestResult {
    let application = rocket::build()
        .register("/", catchers::all())
        .mount("/", routes![fail]);
    let client = Client::tracked(application).await?;
    for code in [400, 401, 404, 405, 413, 418, 422, 500, 503, 599] {
        let response = client.get(format!("/{code}")).dispatch().await;
        assert_eq!(response.status().code, code);
        let (reason, description) = error(response).await?;
        assert!(!reason.is_empty() && !description.is_empty());
    }
    Ok(())
}

#[put("/both", format = "text/plain", data = "<text>")]
fn text(text: TextBody) -> String {
    text.into_inner()
}

#[put("/both", format = "json", data = "<json>")]
fn number(json: JsonBody<u8>) -> String {
    json.into_inner().to_string()
}

#[tokio::test]
async fn a_text_body_has_the_same_limit_and_errors() -> TestResult {
    let config = Config {
        max_body_size: Some(16.into()),
        ..Config::default()
    };
    let application = rocket::custom(config.server(rocket::Config::figment()))
        .register("/", catchers::all())
        .mount("/", routes![text, number]);
    let client = Client::tracked(application).await?;
    let put = |content_type: ContentType, body: &[u8]| {
        let request = client.put("/both").header(content_type);
        request.body(body).dispatch()
    };

    let response = put(ContentType::Plain, b"sixteen letters!").await;
    assert_eq!(response.status(), Status::Ok);
    let body = response.into_string().await;
    assert_eq!(body.as_deref(), Some("sixteen letters!"));

    // The limit cuts the last character in half.
    let response = put(ContentType::Plain, "fifteen letters\u{e9}".as_bytes()).await;
    assert_eq!(response.status(), Status::PayloadTooLarge);
    let (_, description) = error(response).await?;
    assert!(description.contains("16B"), "{description}");
    assert!(description.contains("--max-body-size"), "{description}");

    let response = put(ContentType::Plain, b"hidden\xff").await;
    assert_eq!(response.status(), Status::BadRequest);
    let (_, description) = error(response).await?;
    assert!(description.contains("UTF-8"), "{description}");
    assert!(description.contains("byte 6"), "{description}");
    assert!(!description.contains("hidden"), "{description}");
    Ok(())
}

#[tokio::test]
async fn json_and_text_have_their_own_rocket_limits() -> TestResult {
    let limits = Limits::new().limit("json", 8.into());
    let limits = limits.limit("string", 16.into());
    let rocket = rocket::Config::figment().merge(("limits", limits));
    let application = rocket::custom(Config::default().server(rocket))
        .register("/", catchers::all())
        .mount("/", routes![text, number]);
    let client = Client::tracked(application).await?;
    for (content_type, limit) in [(ContentType::JSON, 8), (ContentType::Plain, 16)] {
        for (length, expected) in [(limit, Status::Ok), (limit + 1, Status::PayloadTooLarge)] {
            let body = format!("{:length$}", "7");
            let request = client.put("/both").header(content_type.clone()).body(body);
            let response = request.dispatch().await;
            assert_eq!(response.status(), expected, "{content_type} {length}");
            if expected != Status::Ok {
                let (_, description) = error(response).await?;
                assert!(description.contains(&format!(" {limit}B")), "{description}");
            }
        }
    }
    Ok(())
}

#[tokio::test]
async fn a_schema_that_is_no_object_is_not_repeated() -> TestResult {
    let client = client(Config::default()).await?;
    for body in [
        r#""entity Hidden;""#,
        r#"["Hidden"]"#,
        "4242",
        "true",
        "null",
    ] {
        let response = send(&client, Method::Put, "/v1/schema", body).await;
        assert_eq!(response.status(), Status::BadRequest, "{body}");
        let (_, description) = error(response).await?;
        assert!(description.contains("not a JSON object"), "{description}");
        let header = "Content-Type: text/plain";
        assert!(description.contains(header), "{description}");
        for value in ["Hidden", "4242", "true"] {
            assert!(!description.contains(value), "{description}");
        }
    }
    // An object with a mistake keeps the message that says where the mistake is.
    let response = send(&client, Method::Put, "/v1/schema", r#"{"": Hidden}"#).await;
    assert_eq!(response.status(), Status::BadRequest);
    let (_, description) = error(response).await?;
    assert!(description.contains("line 1, column 6"), "{description}");
    Ok(())
}

#[tokio::test]
async fn errors_are_sentences_that_say_what_to_do() -> TestResult {
    let client = client(Config {
        policies: Some("examples/templates.json".into()),
        links: Some("examples/links.json".into()),
        ..Config::default()
    })
    .await?;
    let policy = r#"{"id": "read-document", "content": "permit(principal, action, resource);"}"#;
    let taken = r#"{"id": "viewers-read-cedar-agent", "template_id": "read-document"}"#;
    let link = r#"{"id": "one", "template_id": "read-document", "principal": "alice"}"#;
    let uid = r#"expected a Cedar UID of the form Type::"id""#;
    let cases = [
        (
            Method::Get,
            "/v1/policies/none",
            "",
            "There is no policy with the ID `none`.",
        ),
        (
            Method::Delete,
            "/v1/links/none",
            "",
            "There is no link with the ID `none`.",
        ),
        (
            Method::Get,
            "/v1/data/User::%22none%22",
            "",
            r#"There is no entity with the ID `User::"none"`."#,
        ),
        (
            Method::Post,
            "/v1/policies",
            policy,
            "The ID `read-document` belongs to a policy. Delete it or use another ID.",
        ),
        (
            Method::Post,
            "/v1/links",
            taken,
            "The ID `viewers-read-cedar-agent` belongs to a link. Delete it or use another ID.",
        ),
        (Method::Post, "/v1/links", link, uid),
        (
            Method::Post,
            "/v1/is_authorized",
            "{}",
            "Missing principal.",
        ),
        (
            Method::Post,
            "/v1/is_authorized",
            r#"{"principal": "alice"}"#,
            uid,
        ),
        (
            Method::Post,
            "/v1/allowed_resources",
            r#"{"principal": "A::\"a\"", "action": "Action::\"a\"", "resource_type": "a b"}"#,
            "expected a Cedar entity type such as Document",
        ),
        (
            Method::Put,
            "/v1/policies/one",
            "7",
            "invalid type: integer, expected a JSON object (line 1, column 1).",
        ),
        (Method::Put, "/v1/data", "[7]", "Invalid entities"),
        (Method::Put, "/v1/schema", r#"{"": 7}"#, "Invalid schema"),
        (Method::Get, "/v1/none", "", "Check the request path"),
    ];
    for (method, path, body, expected) in cases {
        let response = send(&client, method, path, body).await;
        assert!(response.status().class().is_client_error(), "{path} {body}");
        let (_, description) = error(response).await?;
        assert!(description.contains(expected), "{description}");
        assert!(description.starts_with(char::is_uppercase), "{description}");
        assert!(description.ends_with('.'), "{description}");
        assert!(!description.ends_with(".."), "{description}");
        assert!(!description.contains("specifications"), "{description}");
    }
    Ok(())
}

#[tokio::test]
async fn answers_are_json_for_every_accept_header() -> TestResult {
    let client = client(Config::default()).await?;
    for accept in ["", "*/*", "text/html", "application/*", "not a type"] {
        for (path, status) in [("/v1/data", Status::Ok), ("/v1/none", Status::NotFound)] {
            let request = client.get(path).header(Header::new("Accept", accept));
            let response = request.dispatch().await;
            assert_eq!(response.status(), status, "{accept}");
            let content_type = response.content_type();
            assert_eq!(content_type, Some(ContentType::JSON), "{accept}");
        }
    }
    Ok(())
}
