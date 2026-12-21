use std::error::Error;

use rocket::http::{Header, Status};
use rocket::local::asynchronous::Client;
use rocket::serde::json::{serde_json, serde_json::json, Value};

use crate::{server, Config};

async fn client(config: Config) -> Result<Client, Box<dyn Error>> {
    let application = server(config).await?;
    Ok(Client::tracked(application).await?)
}

fn query() -> Value {
    json!({
        "principal": r#"User::"alice""#,
        "action": r#"Action::"read""#,
        "resource": r#"Document::"notes""#
    })
}

#[tokio::test]
async fn create_policy_distinguishes_duplicates_from_invalid_input() -> Result<(), Box<dyn Error>> {
    let client = client(Config::default()).await?;
    let policy = json!({
        "id": "no-name",
        "content": concat!(
            r#"permit(principal is User, action == Action::"access", resource is Photo) "#,
            r#"when { resource.type == "Public" };"#
        ),
    });
    let path = "/v1/policies";
    for expected in [Status::Ok, Status::Conflict] {
        let response = client.post(path).json(&policy).dispatch().await;
        assert_eq!(response.status(), expected);
        let value = response
            .into_json::<Value>()
            .await
            .ok_or("Missing policy response")?;
        if expected == Status::Ok {
            assert_eq!(value, policy);
        } else {
            assert_eq!(value["code"], 409);
        }
    }
    let invalid = json!({"id":"malformed","content":"permit("});
    let response = client.post(path).json(&invalid).dispatch().await;
    assert_eq!(response.status(), Status::BadRequest);
    let value = response
        .into_json::<Value>()
        .await
        .ok_or("Missing parser error")?;
    assert_eq!(value["code"], 400);
    let list = client.get(path).dispatch().await.into_json::<Value>().await;
    assert_eq!(list, Some(json!([policy])));
    Ok(())
}

#[tokio::test]
async fn rejects_invalid_or_missing_request_fields() -> Result<(), Box<dyn Error>> {
    let client = client(Config::default()).await?;
    for field in ["principal", "action", "resource"] {
        for invalid in [None, Some(json!(null)), Some(json!("bad UID"))] {
            let mut request = query();
            if let Some(value) = invalid {
                request[field] = value;
            } else {
                request
                    .as_object_mut()
                    .ok_or("Expected request object")?
                    .remove(field);
            }
            let response = client
                .post("/v1/is_authorized")
                .json(&request)
                .dispatch()
                .await;
            assert_eq!(response.status(), Status::BadRequest);
            let error = response
                .into_json::<Value>()
                .await
                .ok_or("Missing input error")?;
            assert!(error["description"]
                .as_str()
                .is_some_and(|text| text.contains(field)));
        }
    }
    Ok(())
}

#[tokio::test]
async fn per_request_changes_do_not_mutate_stored_entities() -> Result<(), Box<dyn Error>> {
    let client = client(Config::default()).await?;
    let alice = json!({
        "uid":{"type":"User","id":"alice"},
        "attrs":{"active":true},
        "parents":[]
    });
    let policy = json!({
        "id":"active",
        "content":"permit(principal, action, resource) when { principal.active };"
    });
    let response = client.post("/v1/policies").json(&policy).dispatch().await;
    assert_eq!(response.status(), Status::Ok);
    let stored = json!([alice]);
    let response = client.put("/v1/data").json(&stored).dispatch().await;
    assert_eq!(response.status(), Status::Ok);

    let path = "/v1/is_authorized";
    let mut request = query();
    request["entities"] = json!([]);
    for expected in ["Deny", "Allow"] {
        let response = client.post(path).json(&request).dispatch().await;
        assert_eq!(response.status(), Status::Ok);
        let body = response
            .into_json::<Value>()
            .await
            .ok_or("Missing decision")?;
        assert_eq!(body["decision"], expected);
        request["additional_entities"] = stored.clone();
    }
    let mut conflicting = query();
    let mut inactive = alice;
    inactive["attrs"]["active"] = json!(false);
    conflicting["additional_entities"] = json!([inactive]);
    let response = client.post(path).json(&conflicting).dispatch().await;
    assert_eq!(response.status(), Status::BadRequest);
    let data = client
        .get("/v1/data")
        .dispatch()
        .await
        .into_json::<Value>()
        .await;
    assert_eq!(data, Some(stored));
    let response = client.post(path).json(&query()).dispatch().await;
    let body = response
        .into_json::<Value>()
        .await
        .ok_or("Missing stored decision")?;
    assert_eq!(body["decision"], "Allow");
    Ok(())
}

#[tokio::test]
async fn protected_routes_require_one_matching_header() -> Result<(), Box<dyn Error>> {
    let client = client(Config {
        authentication: Some("test-only".into()),
        ..Config::default()
    })
    .await?;
    for headers in [vec![], vec!["wrong"], vec!["test-only", "wrong"]] {
        let mut request = client.get("/v1/policies");
        for value in headers {
            request = request.header(Header::new("Authorization", value));
        }
        assert_eq!(request.dispatch().await.status(), Status::Unauthorized);
    }
    let request = client
        .get("/v1/policies")
        .header(Header::new("Authorization", "test-only"));
    assert_eq!(request.dispatch().await.status(), Status::Ok);
    assert_eq!(client.get("/health").dispatch().await.status(), Status::Ok);
    Ok(())
}

#[tokio::test]
async fn api_spec_documents_authorization_and_policy_creation() -> Result<(), Box<dyn Error>> {
    let client = client(Config::default()).await?;
    let response = client.get("/v1/openapi.json").dispatch().await;
    assert_eq!(response.status(), Status::Ok);
    let spec = response
        .into_json::<Value>()
        .await
        .ok_or("Missing OpenAPI spec")?;
    let paths = &spec["paths"];
    assert!(paths["/is_authorized"]["post"].is_object());
    assert!(paths["/policies"]["post"]["responses"]["409"].is_object());
    let call = &spec["components"]["schemas"]["AuthorizationCall"];
    let required = call["required"]
        .as_array()
        .ok_or("Expected required request fields")?;
    for field in ["principal", "action", "resource"] {
        assert!(required.contains(&json!(field)));
    }
    for field in ["entities", "additional_entities"] {
        assert!(call["properties"][field]["description"].is_string());
        assert!(!required.contains(&json!(field)));
    }
    for path in ["/swagger-ui/", "/rapidoc/"] {
        let redirect = client.get(path).dispatch().await;
        assert_eq!(redirect.status(), Status::SeeOther);
        let response = client.get(format!("{path}index.html")).dispatch().await;
        assert_eq!(response.status(), Status::Ok);
        assert!(response
            .into_string()
            .await
            .is_some_and(|page| page.contains("<html")));
    }
    for path in ["/swagger-ui/swagger-ui-config.json", "/rapidoc/index.html"] {
        let page = client.get(path).dispatch().await.into_string().await;
        assert!(page.is_some_and(|text| text.contains("openapi.json")));
    }
    Ok(())
}

#[tokio::test]
async fn startup_validates_inputs_and_applies_examples() -> Result<(), Box<dyn Error>> {
    let missing = Config {
        schema: Some("missing.json".into()),
        ..Config::default()
    };
    assert!(server(missing).await.is_err());
    let client = client(Config {
        schema: Some("examples/schema.json".into()),
        data: Some("examples/data.json".into()),
        policies: Some("examples/policies.json".into()),
        ..Config::default()
    })
    .await?;
    for (file, expected) in [("allowed", "Allow"), ("denied", "Deny")] {
        let path = format!("examples/{file}_authorization_query.json");
        let request: Value = serde_json::from_slice(&std::fs::read(path)?)?;
        let response = client
            .post("/v1/is_authorized")
            .json(&request)
            .dispatch()
            .await;
        assert_eq!(response.status(), Status::Ok);
        let body = response
            .into_json::<Value>()
            .await
            .ok_or("Missing decision")?;
        assert_eq!(body["decision"], expected);
    }
    Ok(())
}
