//! Schemas in the Cedar schema syntax, tested over HTTP.
use rocket::http::{Header, Method, Status};
use rocket::local::asynchronous::Client;
use rocket::serde::json::{serde_json, serde_json::json, Value};

use super::log::Log;
use crate::http_tests::{
    accepted, answer, client, get, post, put, send, start_error, TempFile, TestResult, DECIDE,
};
use crate::Config;

const PATH: &str = "/v1/schema";

/// Uses a namespace, common types, an entity type with enum values, tags, an action group and
/// an optional attribute.
const PHOTOS: &str = r#"
namespace Photos {
  type Address = { city: String, ip?: ipaddr };
  entity Role enum ["owner", "guest"];
  entity User in [Role] = { home: Address, level: Long, manager?: User } tags Set<String>;
  entity Album;
  action writes;
  action view, edit in [writes] appliesTo {
    principal: User,
    resource: Album,
    context: { from: ipaddr },
  };
}
"#;

/// The JSON form of [`PHOTOS`].
fn photos() -> Value {
    let record = |attributes: Value| json!({ "type": "Record", "attributes": attributes });
    let group = json!([{ "id": "writes", "type": "Photos::Action" }]);
    let target = json!({
        "principalTypes": ["Photos::User"],
        "resourceTypes": ["Photos::Album"],
        "context": record(json!({ "from": { "type": "ipaddr" } })),
    });
    json!({ "Photos": {
        "commonTypes": {
            "Address": record(json!({
                "city": { "type": "String" },
                "ip": { "type": "ipaddr", "required": false },
            })),
        },
        "entityTypes": {
            "Role": { "enum": ["owner", "guest"] },
            "User": {
                "memberOfTypes": ["Photos::Role"],
                "shape": record(json!({
                    "home": { "type": "Photos::Address" },
                    "level": { "type": "Long" },
                    "manager": { "type": "Entity", "name": "Photos::User", "required": false },
                })),
                "tags": { "type": "Set", "element": { "type": "String" } },
            },
            "Album": {},
        },
        "actions": {
            "writes": { "appliesTo": { "principalTypes": [], "resourceTypes": [] } },
            "view": { "memberOf": group, "appliesTo": target },
            "edit": { "memberOf": group, "appliesTo": target },
        },
    }})
}

async fn put_as(
    client: &Client,
    content_type: &str,
    body: impl AsRef<[u8]>,
) -> TestResult<(Status, Value)> {
    let content_type = Header::new("Content-Type", content_type.to_owned());
    answer(client.put(PATH).header(content_type).body(body)).await
}

/// Store a schema in the Cedar schema syntax, and read the answer.
async fn put_text(client: &Client, text: &str) -> TestResult<Value> {
    let (status, answer) = put_as(client, "text/plain", text).await?;
    assert_eq!(status, Status::Ok, "{text:.500}: {answer}");
    Ok(answer)
}

/// Everything the agent stores.
async fn state(client: &Client) -> TestResult<Value> {
    let mut state = Vec::new();
    for path in [PATH, "/v1/policies", "/v1/data"] {
        state.push(get(client, path).await?);
    }
    Ok(json!(state))
}

/// The text of a refusal, which must leave the state as it is.
async fn schema_refusal(
    client: &Client,
    content_type: &str,
    body: impl AsRef<[u8]>,
) -> TestResult<String> {
    let before = state(client).await?;
    let (status, answer) = put_as(client, content_type, body).await?;
    assert_eq!(status, Status::BadRequest, "{answer}");
    assert_eq!(answer["code"], 400);
    assert_eq!(state(client).await?, before);
    let description = answer["description"].as_str();
    Ok(description.ok_or("Missing description")?.to_owned())
}

async fn ask(client: &Client, action: &str, from: &str) -> TestResult<(Status, Value)> {
    let query = json!({
        "principal": r#"Photos::User::"alice""#,
        "action": format!("Photos::Action::\"{action}\""),
        "resource": r#"Photos::Album::"trip""#,
        "context": { "from": from },
    });
    send(client, Method::Post, DECIDE, Some(&query)).await
}

fn alice(role: &str, tag: &Value) -> Value {
    json!([{
        "uid": { "type": "Photos::User", "id": "alice" },
        "attrs": { "home": { "city": "Oslo", "ip": "10.0.0.7" }, "level": 3 },
        "tags": { "team": tag },
        "parents": [{ "type": "Photos::Role", "id": role }],
    }])
}

fn policies() -> Value {
    let owners = r#"permit(principal in Photos::Role::"owner", action, resource)
        when { principal.hasTag("team") && principal.getTag("team").contains("docs") };"#;
    let network = r#"forbid(principal, action in Photos::Action::"writes", resource)
        unless { context.from.isInRange(ip("10.0.0.0/8")) &&
            principal.home has ip && !principal.home.ip.isLoopback() };"#;
    json!([
        { "id": "network", "content": network },
        { "id": "owners", "content": owners },
    ])
}

/// The answers to a list of calls that depend on every part of the schema.
async fn behavior(client: &Client) -> TestResult<Vec<(Status, Value)>> {
    let mut answers = Vec::new();
    answers.push(send(client, Method::Put, "/v1/policies", Some(&policies())).await?);
    for data in [
        alice("owner", &json!(["docs"])),
        alice("stranger", &json!(["docs"])),
        alice("owner", &json!("docs")),
    ] {
        answers.push(send(client, Method::Put, "/v1/data", Some(&data)).await?);
    }
    let mut mistyped = policies();
    mistyped[0]["content"] = json!(
        "permit(principal is Photos::User, action, resource) \
         when { principal.level == \"3\" };"
    );
    answers.push(send(client, Method::Put, "/v1/policies", Some(&mistyped)).await?);
    for (action, from) in [
        ("view", "10.1.2.3"),
        ("edit", "10.1.2.3"),
        ("edit", "192.0.2.1"),
        ("edit", "somewhere"),
        ("remove", "10.1.2.3"),
    ] {
        answers.push(ask(client, action, from).await?);
    }
    Ok(answers)
}

#[tokio::test]
async fn both_forms_of_a_schema_give_the_same_answers() -> TestResult {
    let from_text = client(Config::default()).await?;
    let answer = put_text(&from_text, PHOTOS).await?;
    assert_eq!(answer, photos());
    let from_json = client(Config::default()).await?;
    put(&from_json, PATH, &photos()).await?;
    for agent in [&from_text, &from_json] {
        assert_eq!(get(agent, PATH).await?, photos());
    }

    let answers = behavior(&from_text).await?;
    let mut statuses = Vec::new();
    let mut decisions = Vec::new();
    for (status, answer) in &answers {
        statuses.push(status.code);
        if let Some(decision) = answer["decision"].as_str() {
            assert_eq!(answer["diagnostics"]["errors"], json!([]));
            decisions.push(decision);
        }
    }
    assert_eq!(
        statuses,
        [200, 200, 400, 400, 400, 200, 200, 200, 400, 400],
        "{answers:?}"
    );
    assert_eq!(decisions, ["Allow", "Allow", "Deny"]);
    assert_eq!(answers, behavior(&from_json).await?);
    Ok(())
}

#[tokio::test]
async fn answer_can_be_sent_back_as_json() -> TestResult {
    let client = client(Config::default()).await?;
    // `ipaddr` is an entity type here, and `Name` a common type and an entity type.
    let shadowing = "entity ipaddr; entity Name; type Name = Long; \
         entity User = { ip: ipaddr, name: Name, next: __cedar::ipaddr };";
    let deepest = format!(
        "entity A = {{ a: {}Long{} }};",
        "{ a: ".repeat(49),
        " }".repeat(49)
    );
    let annotated = r#"@doc("People") entity User; action "read it", "-";"#;
    for text in [PHOTOS, shadowing, &deepest, annotated, "namespace A {}"] {
        let answer = put_text(&client, text).await?;
        let again = accepted(&client, Method::Put, PATH, Some(&answer)).await?;
        assert_eq!(again, answer);
    }
    Ok(())
}

#[tokio::test]
async fn content_type_may_have_parameters() -> TestResult {
    let client = client(Config::default()).await?;
    for content_type in [
        "text/plain",
        "text/plain; charset=utf-8",
        "TEXT/PLAIN;charset=\"UTF-8\"",
    ] {
        let (status, answer) = put_as(&client, content_type, "entity User;").await?;
        assert_eq!(status, Status::Ok, "{content_type}: {answer}");
    }
    let (status, answer) = put_as(
        &client,
        "application/json; charset=utf-8",
        photos().to_string(),
    )
    .await?;
    assert_eq!(status, Status::Ok, "{answer}");
    for content_type in ["text/html", "application/xml"] {
        let (status, answer) = put_as(&client, content_type, "entity User;").await?;
        assert_eq!(status, Status::NotFound, "{content_type}");
        assert_eq!(answer["code"], 404);
        let description = answer["description"].as_str().unwrap_or_default();
        for expected in ["application/json", "text/plain"] {
            assert!(description.contains(expected), "{answer}");
        }
    }
    assert_eq!(get(&client, PATH).await?, photos());
    Ok(())
}

#[tokio::test]
async fn wrong_schema_is_refused_with_the_place_of_the_mistake() -> TestResult {
    let client = client(Config::default()).await?;
    put_text(&client, PHOTOS).await?;
    for (text, expected) in [
        (
            "entity A;\nentity User = { name String };",
            vec!["unexpected token `String`", "line 2, column 22", "`:`"],
        ),
        ("entity User = {", vec!["end of input", "line 1, column 16"]),
        ("entity A;\r\n  entity # ;", vec!["line 2, column 10"]),
        // A column counts characters, not bytes.
        (
            "action \"\u{5e2}\u{5e8}\u{5d9}\u{5db}\u{5d4}\" in;",
            vec!["line 1, column 18"],
        ),
        (
            "entity A;\nentity B = { x: Nope };",
            vec!["Nope", "line 2, column 17", "has not been declared"],
        ),
        ("entity A in [Gone];", vec!["Gone", "line 1, column 14"]),
        (
            "entity A;\nentity A;",
            vec!["declared twice", "line 1, column 8 and line 2, column 8"],
        ),
        (
            "entity A;\naction x appliesTo { resource: A };",
            vec!["`principal`", "line 2, column 8"],
        ),
        (
            "action a in [b];\naction b in [a];",
            vec!["cycle in action hierarchy"],
        ),
    ] {
        let description = schema_refusal(&client, "text/plain", text).await?;
        for part in expected {
            assert!(description.contains(part), "{text}: {description}");
        }
    }
    Ok(())
}

#[tokio::test]
async fn text_that_declares_nothing_does_not_remove_the_schema() -> TestResult {
    let client = client(Config::default()).await?;
    put_text(&client, PHOTOS).await?;
    for text in ["", " \n\t", "// entity User;\n"] {
        let description = schema_refusal(&client, "text/plain", text).await?;
        assert!(description.contains("DELETE /v1/schema"), "{description}");
    }
    Ok(())
}

#[tokio::test]
async fn text_that_is_not_utf_8_is_refused() -> TestResult {
    let client = client(Config::default()).await?;
    put_text(&client, PHOTOS).await?;
    schema_refusal(&client, "text/plain", b"entity User; // \xff").await?;
    Ok(())
}

#[tokio::test]
async fn text_has_the_size_limit_of_the_other_bodies() -> TestResult {
    let client = client(Config::default()).await?;
    let mut text = String::new();
    for index in 0..5_000 {
        text = text + "entity Type" + &index.to_string() + ";\n";
    }
    assert!(text.len() > 64 << 10);
    let answer = put_text(&client, &text).await?;
    let before = get(&client, PATH).await?;
    assert_eq!(before, answer);

    let text = format!("entity User; // {}", "a".repeat(32 << 20));
    let (status, answer) = put_as(&client, "text/plain", &text).await?;
    assert_eq!(status, Status::PayloadTooLarge);
    assert_eq!(answer["code"], 413, "{answer}");
    for field in ["reason", "description"] {
        assert!(answer[field].is_string(), "{answer}");
    }
    assert_eq!(get(&client, PATH).await?, before);
    Ok(())
}

#[tokio::test]
async fn json_schema_that_nests_too_deep_is_refused() -> TestResult {
    let client = client(Config::default()).await?;
    let record = r#"{"type": "Record", "attributes": {"a": "#;
    let set = r#"{"type": "Set", "element": "#;
    for (open, close, accepted) in [(record, "}}", 60), (set, "}", 120)] {
        let nested = |levels| {
            format!(
                r#"{{"": {{"actions": {{}}, "entityTypes": {{"A": {{"tags": {}{}{}}}}}}}}}"#,
                open.repeat(levels),
                r#"{"type": "Long"}"#,
                close.repeat(levels)
            )
        };
        let (status, answer) = put_as(&client, "application/json", nested(accepted)).await?;
        assert_eq!(status, Status::Ok, "{answer}");
        for levels in [130, 10_000] {
            schema_refusal(&client, "application/json", nested(levels)).await?;
        }
    }
    Ok(())
}

/// A schema in which each common type is a record or a set of the one before.
fn chain(types: usize) -> String {
    let mut declarations = vec!["type T0 = Long;".to_owned()];
    for index in 1..types {
        let before = index - 1;
        declarations.push(if index % 2 == 0 {
            format!("type T{index} = {{ a: T{before} }};")
        } else {
            format!("type T{index} = Set<N::T{before}>;")
        });
    }
    declarations.push(format!("entity A = {{ x: T{} }};", types - 1));
    format!("namespace N {{ {} }}", declarations.concat())
}

#[tokio::test]
async fn common_types_that_nest_too_deep_are_refused() -> TestResult {
    let client = client(Config::default()).await?;
    put_text(&client, &chain(100)).await?;
    let (long_text, _) = cedar_policy::SchemaFragment::from_cedarschema_str(&chain(101))?;
    let unresolved = long_text.to_json_value()?;
    let (resolved, _) = cedar_policy::schema_str_to_json_with_resolved_types(&chain(101))?;
    let mut refusals = vec![schema_refusal(&client, "text/plain", chain(101)).await?];
    for schema in [unresolved, resolved] {
        let body = schema.to_string();
        refusals.push(schema_refusal(&client, "application/json", body).await?);
    }
    for description in refusals {
        assert!(
            description.contains("common type N::T") && description.contains("nests"),
            "{description}"
        );
    }
    // The order of the types and the parts that do not reach the limit make no difference.
    let mut wide = vec!["entity A;".to_owned()];
    for index in 0..250 {
        wide.push(format!("type T{index}={{a:Last}};"));
    }
    wide.push("type Last = Long;".to_owned());
    put_text(&client, &wide.concat()).await?;
    Ok(())
}

/// A schema in which each action is a member of the one before, in turn by its full and short name.
fn action_chain(actions: usize) -> String {
    let mut declarations = vec!["action g0;".to_owned()];
    for index in 1..actions {
        let before = index - 1;
        declarations.push(if index % 2 == 0 {
            format!("action g{index} in [g{before}];")
        } else {
            format!("action g{index} in [N::Action::\"g{before}\"];")
        });
    }
    format!("namespace N {{ {} }}", declarations.concat())
}

#[tokio::test]
async fn action_groups_that_nest_too_deep_are_refused() -> TestResult {
    let client = client(Config::default()).await?;
    put_text(&client, &action_chain(200)).await?;
    let (long_text, _) = cedar_policy::SchemaFragment::from_cedarschema_str(&action_chain(201))?;
    let unresolved = long_text.to_json_string()?;
    let (resolved, _) = cedar_policy::schema_str_to_json_with_resolved_types(&action_chain(201))?;
    for (content_type, body) in [
        ("text/plain", action_chain(201)),
        ("application/json", unresolved),
        ("application/json", resolved.to_string()),
    ] {
        let description = schema_refusal(&client, content_type, body).await?;
        let expected = r#"the action N::Action::"g200" nests more than 200 levels"#;
        assert!(description.contains(expected), "{description}");
    }

    // Groups of another namespace count, and many members of one group do not.
    let mut declarations = vec![action_chain(200)];
    for index in 0..250 {
        declarations.push(format!("action m{index} in [N::Action::\"g198\"];"));
    }
    put_text(&client, &declarations.concat()).await?;
    let last = r#"action last in [N::Action::"g199"];"#;
    let text = action_chain(200) + last;
    let description = schema_refusal(&client, "text/plain", text).await?;
    assert!(description.contains(r#"Action::"last""#), "{description}");
    Ok(())
}

#[tokio::test]
async fn groups_and_types_that_contain_themselves_are_refused() -> TestResult {
    let client = client(Config::default()).await?;
    let groups = "action a in [b]; action b in [a];";
    let types = "type A = B; type B = A;";
    for text in [groups, types] {
        let description = schema_refusal(&client, "text/plain", text).await?;
        assert!(description.contains("cycle"), "{description}");
    }
    let long_groups = action_chain(300).replace("action g0;", "action g0 in [g1];");
    let long_types = chain(300).replace("type T0 = Long;", "type T0 = Set<T1>;");
    for text in [long_groups, long_types] {
        let description = schema_refusal(&client, "text/plain", text).await?;
        assert!(description.contains("nests"), "{description}");
    }
    Ok(())
}

#[tokio::test]
async fn schema_that_nests_too_deep_is_refused() -> TestResult {
    let client = client(Config::default()).await?;
    for (open, close) in [("{ a: ", " }"), ("Set<", ">")] {
        for levels in [50, 900] {
            let text = format!(
                "entity A = {{ a: {}Long{} }};",
                open.repeat(levels),
                close.repeat(levels)
            );
            let description = schema_refusal(&client, "text/plain", text).await?;
            assert!(description.contains("nests"), "{description}");
        }
    }
    // A comment ends at a carriage return, and only its own closing bracket ends a level.
    for (start, open) in [("// comment\r", "{ a: "), ("", "{ a: > ")] {
        let nested = open.repeat(51) + "Long" + &" }".repeat(51);
        let text = format!("{start}entity A = {nested};");
        let description = schema_refusal(&client, "text/plain", text).await?;
        assert!(description.contains("nests"), "{description}");
    }
    // Brackets in strings and comments do not nest.
    let brackets = "{<".repeat(100);
    let text = format!("// {brackets}\nentity A enum [\"{brackets}\\\"{brackets}\"];");
    put_text(&client, &text).await?;
    // Annotations are the place where the syntax takes the name `if`, and it does not nest.
    let mut text = String::new();
    for index in 0..60 {
        text = text + "@if(\"x\") entity A" + &index.to_string() + ";";
    }
    put_text(&client, &text).await?;
    Ok(())
}

#[tokio::test]
async fn schema_sent_with_the_other_content_type_gets_a_hint() -> TestResult {
    let client = client(Config::default()).await?;
    put_text(&client, "entity User;").await?;
    for body in [photos().to_string(), " \n{}".to_owned(), "{".to_owned()] {
        let description = schema_refusal(&client, "text/plain", &body).await?;
        assert!(
            description.contains("Content-Type: application/json"),
            "{description}"
        );
    }
    for body in [PHOTOS, "entity User;", "type Id = Long;", "@doc entity A;"] {
        let description = schema_refusal(&client, "application/json", body).await?;
        assert!(
            description.contains("Content-Type: text/plain"),
            "{description}"
        );
    }
    Ok(())
}

#[tokio::test]
async fn schema_that_stored_policies_or_entities_do_not_fit_changes_nothing() -> TestResult {
    let client = client(Config::default()).await?;
    put_text(&client, PHOTOS).await?;
    for (path, body) in [
        ("/v1/policies", policies()),
        ("/v1/data", alice("owner", &json!(["docs"]))),
    ] {
        put(&client, path, &body).await?;
    }
    for (part, change, unfit) in [
        ("writes", "changes", "policies"),
        (" tags Set<String>", "", "entities"),
        ("level: Long", "level: String", "entities"),
    ] {
        let schema = PHOTOS.replace(part, change);
        let description = schema_refusal(&client, "text/plain", schema).await?;
        assert!(
            description.contains(&format!("Existing {unfit}")),
            "{description}"
        );
    }
    let (status, answer) = ask(&client, "edit", "10.1.2.3").await?;
    assert_eq!((status, &answer["decision"]), (Status::Ok, &json!("Allow")));
    Ok(())
}

const SHADOWING: &str = "entity User;\nentity ipaddr;\n";

#[tokio::test]
async fn warnings_of_the_parser_are_logged() -> TestResult {
    let client = client(Config::default()).await?;
    let (log, _recording) = Log::record();
    put_text(&client, PHOTOS).await?;
    assert!(!log.text().contains("WARN"), "{}", log.text());
    put_text(&client, SHADOWING).await?;
    let text = log.text();
    let mut warnings = text.lines().filter(|line| line.contains("WARN"));
    let warning = warnings.next().ok_or("Missing warning")?;
    for part in ["`ipaddr` shadows a builtin", "line 2, column 8"] {
        assert!(warning.contains(part), "{warning}");
    }
    assert_eq!(warnings.next(), None);
    Ok(())
}

#[tokio::test]
async fn the_examples_start_with_both_forms_of_the_schema() -> TestResult {
    for schema in ["examples/schema.json", "examples/schema.cedarschema"] {
        let client = client(Config {
            schema: Some(schema.into()),
            data: Some("examples/data.json".into()),
            policies: Some("examples/policies.json".into()),
            ..Config::default()
        })
        .await?;
        for (file, expected) in [("allowed", "Allow"), ("denied", "Deny")] {
            let path = format!("examples/{file}_authorization_query.json");
            let call = serde_json::from_slice(&std::fs::read(path)?)?;
            let answer = post(&client, DECIDE, &call).await?;
            assert_eq!(answer["decision"], expected, "{schema}");
        }
    }
    Ok(())
}

#[test]
fn both_example_schemas_are_equal() -> TestResult {
    let text = std::fs::read_to_string("examples/schema.cedarschema")?;
    let (text, _) = cedar_policy::SchemaFragment::from_cedarschema_str(&text)?;
    let json = std::fs::read_to_string("examples/schema.json")?;
    let json = cedar_policy::SchemaFragment::from_json_str(&json)?;
    assert_eq!(text.to_json_value()?, json.to_json_value()?);
    Ok(())
}

fn with_schema(file: &TempFile) -> Config {
    Config {
        schema: Some(file.path().to_owned()),
        ..Config::default()
    }
}

#[tokio::test]
async fn startup_reads_the_form_that_the_extension_names() -> TestResult {
    let file = TempFile::new("photos.cedarschema", PHOTOS)?;
    let photos_client = client(with_schema(&file)).await?;
    assert_eq!(get(&photos_client, PATH).await?, photos());

    let (log, _recording) = Log::record();
    let file = TempFile::new("warning.cedarschema", SHADOWING)?;
    client(with_schema(&file)).await?;
    let text = log.text();
    assert!(text.contains("WARN"), "{text}");
    assert!(text.contains("`ipaddr` shadows a builtin"), "{text}");

    let json = photos().to_string();
    for (name, content, expected) in [
        ("wrong.cedarschema", "entity\nUser", "line 2, column 5"),
        ("empty.cedarschema", "", "declares nothing"),
        ("json.cedarschema", &json, "looks like JSON"),
        ("text.json", PHOTOS, "Invalid JSON"),
        ("photos.cedar", PHOTOS, ".cedarschema"),
        ("photos", PHOTOS, ".cedarschema"),
    ] {
        let file = TempFile::new(name, content)?;
        let error = start_error(with_schema(&file)).await?;
        assert!(error.contains(expected), "{name}: {error}");
        assert!(error.contains(name), "{name}: {error}");
    }
    Ok(())
}

#[tokio::test]
async fn startup_refuses_a_schema_that_nests_too_deep() -> TestResult {
    let nested = format!(
        "entity A = {{ a: {}Long{} }};",
        "Set<".repeat(900),
        ">".repeat(900)
    );
    let (types, _) = cedar_policy::SchemaFragment::from_cedarschema_str(&chain(101))?;
    let (actions, _) = cedar_policy::SchemaFragment::from_cedarschema_str(&action_chain(201))?;
    for (name, content) in [
        ("nested.cedarschema", nested),
        ("chain.cedarschema", chain(101)),
        ("chain.json", types.to_json_string()?),
        ("actions.cedarschema", action_chain(201)),
        ("actions.json", actions.to_json_string()?),
    ] {
        let file = TempFile::new(name, &content)?;
        let error = start_error(with_schema(&file)).await?;
        assert!(error.contains("nests"), "{name}: {error}");
    }
    Ok(())
}
