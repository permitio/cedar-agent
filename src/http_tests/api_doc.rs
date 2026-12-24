//! Compares `/v1/openapi.json` with what the agent answers.
use std::collections::{BTreeMap, BTreeSet};

use rocket::http::{ContentType, Header, Method, Status};
use rocket::local::asynchronous::Client;
use rocket::serde::json::{serde_json::json, Value};

use crate::http_tests::{client, TestResult};
use crate::Config;

const TOKEN: &str = "test-only";
const LIMIT: u64 = 4096;

/// An operation as `POST /policies`.
type Name = String;

async fn agent(config: Config) -> TestResult<Client> {
    client(Config {
        authentication: Some(TOKEN.parse()?),
        ..config
    })
    .await
}

async fn spec(client: &Client) -> TestResult<Value> {
    let response = client.get("/v1/openapi.json").dispatch().await;
    Ok(response.into_json().await.ok_or("Missing OpenAPI spec")?)
}

fn operations(spec: &Value) -> TestResult<BTreeMap<Name, Value>> {
    let mut operations = BTreeMap::new();
    for (path, item) in spec["paths"].as_object().ok_or("Missing paths")? {
        for (method, operation) in item.as_object().ok_or("Missing operations")? {
            let name = format!("{} {path}", method.to_uppercase());
            operations.insert(name, operation.clone());
        }
    }
    Ok(operations)
}

/// Sends a request to an operation, with `id` in the place of its path parameter.
async fn send(
    client: &Client,
    name: &str,
    id: &str,
    content_type: Option<ContentType>,
    body: &str,
) -> TestResult<(Status, Value)> {
    let (method, path) = name.split_once(' ').ok_or("Expected a method and a path")?;
    let method: Method = method.parse().map_err(|()| "Unknown method")?;
    let path = path.replace("{id}", id).replace("{uid}", id);
    let mut request = client
        .req(method, format!("/v1{path}"))
        .header(Header::new("Authorization", TOKEN))
        .body(body);
    if let Some(content_type) = content_type {
        request.add_header(content_type);
    }
    let response = request.dispatch().await;
    let status = response.status();
    Ok((status, response.into_json().await.unwrap_or_default()))
}

/// Requests that fail, beside those that every operation with a body or a token refuses.
const FAILURES: [(&str, &str, &str); 21] = [
    ("GET /policies/{id}", "none", ""),
    ("DELETE /policies/{id}", "none", ""),
    ("GET /links/{id}", "none", ""),
    ("DELETE /links/{id}", "none", ""),
    ("GET /data/{uid}", "User::%22none%22", ""),
    ("GET /data/{uid}", "none", ""),
    ("DELETE /data/{uid}", "User::%22none%22", ""),
    ("DELETE /data/{uid}", "none", ""),
    ("DELETE /schema", "", ""),
    (
        "POST /policies",
        "",
        r#"{"id": "view", "content": "permit(principal, action, resource);"}"#,
    ),
    (
        "POST /links",
        "",
        r#"{"id": "link", "template_id": "view", "principal": "User::\"a\""}"#,
    ),
    ("POST /policies", "", "1"),
    ("PUT /policies", "", "1"),
    ("PUT /policies/{id}", "view", "1"),
    ("POST /links", "", "1"),
    ("PUT /links", "", "1"),
    ("PUT /data", "", "1"),
    ("PATCH /data", "", "1"),
    ("POST /is_authorized", "", "[true]"),
    ("POST /allowed_resources", "", "1"),
    ("POST /is_authorized_partial", "", "1"),
];

/// Stores a template with a link, and entities that need the schema: the two forms of the same
/// reference are the same entity only while the schema types the attribute.
async fn fill(client: &Client) -> TestResult {
    let user = |boss: Value| {
        let uid = json!({"type": "User", "id": "a"});
        json!({"uid": uid, "attrs": {"boss": boss}, "parents": []})
    };
    let boss = json!({"type": "User", "id": "b"});
    let boss_type = json!({"type": "Entity", "name": "User"});
    let shape = json!({"type": "Record", "attributes": {"boss": boss_type}});
    let applies = json!({"principalTypes": ["User"], "resourceTypes": ["User"]});
    let template = "permit(principal == ?principal, action, resource);";
    for (name, body) in [
        (
            "PUT /schema",
            json!({"": {
                "entityTypes": {"User": {"shape": shape}},
                "actions": {"view": {"appliesTo": applies}},
            }}),
        ),
        (
            "PUT /data",
            json!([user(boss.clone()), user(json!({"__entity": boss}))]),
        ),
        (
            "PUT /policies",
            json!([{"id": "view", "content": template}]),
        ),
        (
            "PUT /links",
            json!([{"id": "link", "template_id": "view", "principal": r#"User::"a""#}]),
        ),
    ] {
        let json = Some(ContentType::JSON);
        let (status, answer) = send(client, name, "", json, &body.to_string()).await?;
        assert_eq!(status, Status::Ok, "{name}: {answer}");
    }
    Ok(())
}

#[tokio::test]
async fn each_operation_documents_the_errors_that_it_returns() -> TestResult {
    let agent = agent(Config {
        max_body_size: Some(LIMIT.into()),
        ..Config::default()
    })
    .await?;
    fill(&agent).await?;
    let operations = operations(&spec(&agent).await?)?;
    let mut returned: BTreeMap<Name, BTreeSet<u16>> = BTreeMap::new();
    let mut add = |name: &str, status: Status| {
        assert!(!status.class().is_success(), "{name} succeeded");
        returned
            .entry(name.to_owned())
            .or_default()
            .insert(status.code);
    };
    let json = Some(ContentType::JSON);
    for (name, operation) in &operations {
        if operation["security"].is_null() {
            continue;
        }
        // The token is missing.
        let (method, path) = name.split_once(' ').ok_or("Expected a method and a path")?;
        let method: Method = method.parse().map_err(|()| "Unknown method")?;
        let path = path.replace(['{', '}'], "");
        let request = agent.req(method, format!("/v1{path}"));
        let request = request.header(ContentType::JSON);
        add(name, request.dispatch().await.status());
        if operation["requestBody"].is_null() {
            continue;
        }
        let long = " ".repeat(usize::try_from(LIMIT)? + 1);
        add(name, send(&agent, name, "one", None, "{}").await?.0);
        add(name, send(&agent, name, "one", json.clone(), "[").await?.0);
        add(
            name,
            send(&agent, name, "one", json.clone(), &long).await?.0,
        );
    }
    for (name, id, body) in FAILURES {
        add(name, send(&agent, name, id, json.clone(), body).await?.0);
    }
    // The path of an entity that has lost its UID.
    let request = agent.delete("/v1/data/");
    let request = request.header(Header::new("Authorization", TOKEN));
    add("DELETE /data", request.dispatch().await.status());

    for (name, operation) in &operations {
        let mut documented = BTreeSet::new();
        for code in operation["responses"].as_object().ok_or("Missing")?.keys() {
            let code: u16 = code.parse()?;
            // An internal error is possible everywhere, but no request causes one.
            if code >= 400 && code != 500 {
                documented.insert(code);
            }
        }
        let returned = returned.remove(name).unwrap_or_default();
        assert_eq!(documented, returned, "{name}");
    }
    Ok(())
}

/// The schema that `schema` refers to, or itself.
fn resolve<'a>(spec: &'a Value, schema: &'a Value) -> TestResult<&'a Value> {
    let Some(name) = schema["$ref"].as_str() else {
        return Ok(schema);
    };
    let pointer = name.strip_prefix('#').ok_or("Expected a local reference")?;
    Ok(spec.pointer(pointer).ok_or("Broken reference")?)
}

/// The example that Swagger UI and `RapiDoc` fill in for a body.
fn example(spec: &Value, media: &Value) -> TestResult<Value> {
    if !media["example"].is_null() {
        return Ok(media["example"].clone());
    }
    let schema = resolve(spec, &media["schema"])?;
    if schema["type"] == "array" {
        let item = resolve(spec, &schema["items"])?;
        return Ok(json!([item["example"]]));
    }
    Ok(schema["example"].clone())
}

#[tokio::test]
async fn the_agent_accepts_each_example_of_the_document() -> TestResult {
    let document = spec(&agent(Config::default()).await?).await?;
    let mut sent = 0;
    for (name, operation) in operations(&document)? {
        let Some(content) = operation["requestBody"]["content"].as_object() else {
            continue;
        };
        for (content_type, media) in content {
            let example = example(&document, media)?;
            let body = example
                .as_str()
                .map_or_else(|| example.to_string(), str::to_owned);
            let content_type = content_type.parse().map_err(|_| "Bad content type")?;
            // The examples fit the example files. A new schema has to fit what is stored.
            let agent = agent(if name == "PUT /schema" {
                Config::default()
            } else {
                Config {
                    schema: Some("examples/schema.json".into()),
                    data: Some("examples/data.json".into()),
                    policies: Some("examples/templates.json".into()),
                    ..Config::default()
                }
            })
            .await?;
            let (status, answer) = send(&agent, &name, "one", Some(content_type), &body).await?;
            assert_eq!(status, Status::Ok, "{name} {body}: {answer}");
            sent += 1;
        }
    }
    assert_eq!(sent, 12);
    Ok(())
}

#[tokio::test]
async fn the_document_describes_each_operation() -> TestResult {
    let document = spec(&agent(Config::default()).await?).await?;
    for (name, operation) in operations(&document)? {
        let text = operation["description"].as_str().unwrap_or_default();
        assert!(!text.is_empty(), "{name} has no description");
        let security = match name.as_str() {
            "POST /is_authorized" | "POST /allowed_resources" | "POST /is_authorized_partial" => {
                json!([{"DecisionKeyAuth": []}, {"ApiKeyAuth": []}])
            }
            // The page with links to the documents is public.
            "GET /" => continue,
            _ => json!([{"ApiKeyAuth": []}]),
        };
        assert_eq!(operation["security"], security, "{name}");
        assert!(operation["responses"]["500"].is_object(), "{name}");
    }
    for scheme in ["DecisionKeyAuth", "ApiKeyAuth"] {
        let scheme = &document["components"]["securitySchemes"][scheme];
        assert_eq!(scheme["name"], "Authorization");
    }
    let partial = &document["paths"]["/is_authorized_partial"]["post"];
    assert_eq!(partial["tags"], json!(["Experimental"]));
    let text = partial["description"].as_str().ok_or("No description")?;
    for part in ["experimental", "Never treat", "forbid", "schema"] {
        assert!(text.contains(part), "{part}: {text}");
    }
    Ok(())
}

#[tokio::test]
async fn the_document_describes_each_field() -> TestResult {
    let document = spec(&agent(Config::default()).await?).await?;
    let schemas = &document["components"]["schemas"];
    for name in ["Entity", "Schema"] {
        assert_eq!(schemas[name]["type"], "object", "{name}");
    }
    for (name, expected) in [
        ("AuthorizationCall", vec!["action", "principal", "resource"]),
        (
            "AllowedResourcesCall",
            vec!["action", "principal", "resource_type"],
        ),
        ("PartialAuthorizationCall", vec!["action"]),
        ("Link", vec!["id", "template_id"]),
        ("ErrorResponse", vec!["code", "description", "reason"]),
    ] {
        let mut required: Vec<&str> = Vec::new();
        for field in schemas[name]["required"].as_array().ok_or("No list")? {
            required.push(field.as_str().ok_or("No name")?);
        }
        required.sort_unstable();
        assert_eq!(required, expected, "{name}");
        let fields = schemas[name]["properties"].as_object().ok_or("No fields")?;
        for (field, schema) in fields {
            assert!(schema["description"].is_string(), "{name}.{field}");
            let expected = match field.as_str() {
                "context" => "object",
                "entities" | "additional_entities" => "array",
                _ => continue,
            };
            assert_eq!(schema["type"], expected, "{name}.{field}");
            if expected == "array" {
                let item = &schema["items"]["$ref"];
                assert_eq!(item, "#/components/schemas/Entity", "{name}.{field}");
            }
        }
    }
    Ok(())
}

#[tokio::test]
async fn the_pages_show_the_document_and_load_only_from_the_agent() -> TestResult {
    let client = client(Config::default()).await?;
    for (folder, configuration) in [
        ("/swagger-ui/", "swagger-ui-config.json"),
        ("/rapidoc/", "index.html"),
    ] {
        let redirect = client.get(folder).dispatch().await;
        assert_eq!(redirect.status(), Status::SeeOther);
        let response = client.get(format!("{folder}index.html")).dispatch().await;
        assert_eq!(response.status(), Status::Ok);
        let headers = response.headers();
        assert_eq!(headers.get_one("X-Frame-Options"), Some("SAMEORIGIN"));
        let policy = headers.get_one("Content-Security-Policy");
        let policy = policy.ok_or("Missing policy")?.to_owned();
        for rule in ["default-src 'none'", "connect-src 'self'"] {
            assert!(policy.contains(rule), "{policy}");
        }
        assert!(!policy.contains("http"), "{policy}");
        let page = response.into_string().await.ok_or("Missing page")?;
        assert!(page.contains("<html"), "{page}");
        assert!(!page.contains(r#"load-fonts="true""#), "{page}");
        let request = client.get(format!("{folder}{configuration}"));
        let text = request.dispatch().await.into_string().await;
        let text = text.ok_or("Missing configuration")?;
        assert!(text.contains("openapi.json"), "{text}");
    }
    Ok(())
}

#[tokio::test]
async fn a_schema_that_the_entities_need_is_not_deleted() -> TestResult {
    let agent = agent(Config::default()).await?;
    fill(&agent).await?;
    let (status, answer) = send(&agent, "DELETE /schema", "", None, "").await?;
    assert_eq!(status, Status::BadRequest);
    let description = answer["description"].as_str().ok_or("Missing text")?;
    assert!(
        description.starts_with("Existing entities invalid without the schema: "),
        "{description}"
    );
    let (_, schema) = send(&agent, "GET /schema", "", None, "").await?;
    assert!(schema[""]["entityTypes"]["User"].is_object(), "{schema}");
    Ok(())
}
