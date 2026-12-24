//! The endpoints agree with `is_authorized` over many random policies and entities.
use std::collections::BTreeSet;
use std::error::Error;

use cedar_policy::{Policy, PolicyId};
use rocket::local::asynchronous::Client;
use rocket::serde::json::{serde_json::json, Value};

use super::cases::{contexts, schema, Random};
use super::{client, post, put, LIST, PARTIAL};

const DECIDE: &str = "/v1/is_authorized";
const LIST_CASES: u64 = 60;
const PARTIAL_CASES: u64 = 80;
const PRINCIPALS: [&str; 4] = ["0", "1", "2", "missing"];
const RESOURCES: [&str; 4] = ["0", "1", "2", "missing"];

fn uid(kind: &str, id: &str) -> String {
    format!("{kind}::\"{id}\"")
}

fn texts(value: &Value) -> Result<Vec<String>, Box<dyn Error>> {
    let mut texts = Vec::new();
    for text in value.as_array().ok_or("Expected a list")? {
        texts.push(text.as_str().ok_or("Expected a string")?.to_owned());
    }
    Ok(texts)
}

/// The documents that one `is_authorized` call each allows, and all evaluation errors.
async fn one_by_one(
    client: &Client,
    call: &Value,
    docs: &[&str],
) -> Result<(Vec<String>, Vec<String>), Box<dyn Error>> {
    let mut allowed = BTreeSet::new();
    let mut errors = BTreeSet::new();
    for id in docs {
        let mut single = call.clone();
        let fields = single.as_object_mut().ok_or("Expected an object")?;
        fields.remove("resource_type");
        single["resource"] = json!(uid("Doc", id));
        let answer = post(client, DECIDE, &single).await?;
        if answer["decision"] == "Allow" {
            allowed.insert(uid("Doc", id));
        }
        errors.extend(texts(&answer["diagnostics"]["errors"])?);
    }
    Ok((allowed.into_iter().collect(), errors.into_iter().collect()))
}

#[tokio::test]
async fn allowed_resources_equal_one_decision_per_resource() -> Result<(), Box<dyn Error>> {
    let open = client().await?;
    let typed = client().await?;
    put(&typed, "/v1/schema", &schema()?).await?;
    let (mut some, mut none, mut failed) = (0, 0, 0);
    for case in 0..LIST_CASES {
        let mut random = Random::new(case);
        let policies = random.policies();
        let stored = random.entities(&["0", "1", "2", "3"]);
        let replacement = random.entities(&["5", "6"]);
        let addition = random.docs(&["8", "9"]);
        for client in [&open, &typed] {
            put(client, "/v1/policies", &policies).await?;
            put(client, "/v1/data", &stored).await?;
            for (entities, additional, docs) in [
                (None, None, vec!["0", "1", "2", "3"]),
                (Some(&replacement), None, vec!["5", "6"]),
                (None, Some(&addition), vec!["0", "1", "2", "3", "8", "9"]),
                (
                    Some(&replacement),
                    Some(&addition),
                    vec!["5", "6", "8", "9"],
                ),
            ] {
                for context in contexts() {
                    let mut call = json!({
                        "principal": uid("User", PRINCIPALS[usize::try_from(case % 4)?]),
                        "action": r#"Action::"view""#,
                        "resource_type": "Doc",
                        "context": context,
                    });
                    if let Some(entities) = entities {
                        call["entities"] = entities.clone();
                    }
                    if let Some(additional) = additional {
                        call["additional_entities"] = additional.clone();
                    }
                    let answer = post(client, LIST, &call).await?;
                    let (allowed, errors) = one_by_one(client, &call, &docs).await?;
                    let hint = format!("case {case}: {policies}\n{call}");
                    assert_eq!(texts(&answer["resources"])?, allowed, "{hint}");
                    assert_eq!(texts(&answer["errors"])?, errors, "{hint}");
                    some += usize::from(!allowed.is_empty());
                    none += usize::from(allowed.is_empty());
                    failed += usize::from(!errors.is_empty());
                }
            }
        }
    }
    assert!(
        some > 100 && none > 100 && failed > 100,
        "{some} {none} {failed}"
    );
    Ok(())
}

/// A request in which `None` is unknown.
#[derive(Clone, Copy)]
struct Parts {
    principal: Option<&'static str>,
    resource: Option<&'static str>,
    context: Option<usize>,
}

impl Parts {
    fn call(self) -> Value {
        let mut call = json!({"action": r#"Action::"view""#});
        match self.principal {
            Some(id) => call["principal"] = json!(uid("User", id)),
            None => call["principal_type"] = json!("User"),
        }
        match self.resource {
            Some(id) => call["resource"] = json!(uid("Doc", id)),
            None => call["resource_type"] = json!("Doc"),
        }
        if let Some(context) = self.context {
            call["context"] = contexts()[context].clone();
        }
        call
    }

    /// Whether `other` only fills in what is unknown here.
    fn allows(self, other: Self) -> bool {
        self.principal.is_none_or(|id| other.principal == Some(id))
            && self.resource.is_none_or(|id| other.resource == Some(id))
            && self
                .context
                .is_none_or(|index| other.context == Some(index))
    }
}

fn complete_requests() -> Vec<Parts> {
    let mut requests = Vec::new();
    for principal in PRINCIPALS {
        for resource in RESOURCES {
            for context in 0..contexts().len() {
                requests.push(Parts {
                    principal: Some(principal),
                    resource: Some(resource),
                    context: Some(context),
                });
            }
        }
    }
    requests
}

async fn decide(client: &Client, request: Parts) -> Result<Value, Box<dyn Error>> {
    Ok(post(client, DECIDE, &request.call()).await?["decision"].clone())
}

#[derive(Default)]
struct Seen {
    decided: BTreeSet<String>,
    later: BTreeSet<String>,
    open_forbids: usize,
    failures: usize,
}

#[tokio::test]
async fn residuals_reach_the_decision_of_the_whole_request() -> Result<(), Box<dyn Error>> {
    let agent = client().await?;
    put(&agent, "/v1/schema", &schema()?).await?;
    // These only hold the residuals: once their Cedar text, once their JSON.
    let judges = [client().await?, client().await?];
    let requests = complete_requests();
    let mut seen = Seen::default();
    for case in 0..PARTIAL_CASES {
        let mut random = Random::new(1_000 + case);
        let policies = random.policies();
        let stored = random.entities(&["0", "1", "2"]);
        put(&agent, "/v1/policies", &policies).await?;
        for client in [&agent, &judges[0], &judges[1]] {
            put(client, "/v1/data", &stored).await?;
        }
        let mut decisions = Vec::new();
        for request in &requests {
            decisions.push(decide(&agent, *request).await?);
        }
        let base = requests[usize::try_from(case)? * 7 % requests.len()];
        for mask in 0..8 {
            let partial = Parts {
                principal: base.principal.filter(|_| mask & 1 == 0),
                resource: base.resource.filter(|_| mask & 2 == 0),
                context: base.context.filter(|_| mask & 4 == 0),
            };
            let answer = post(&agent, PARTIAL, &partial.call()).await?;
            let hint = format!("case {case}: {policies}\n{}\n{answer}", partial.call());
            let open = answer["decision"].is_null();
            assert!(!open || mask != 0, "{hint}");
            if open {
                hold_residuals(&judges, &answer, &mut seen).await?;
            } else {
                assert_eq!(answer["residuals"], json!([]), "{hint}");
                seen.decided.insert(answer["decision"].to_string());
            }
            for (request, decision) in requests.iter().zip(&decisions) {
                if !partial.allows(*request) {
                    continue;
                }
                if !open {
                    assert_eq!(&answer["decision"], decision, "{hint}\n{}", request.call());
                    continue;
                }
                for judge in &judges {
                    let judged = decide(judge, *request).await?;
                    assert_eq!(&judged, decision, "{hint}\n{}", request.call());
                }
                seen.later.insert(decision.to_string());
            }
        }
    }
    let both = BTreeSet::from([r#""Allow""#.to_owned(), r#""Deny""#.to_owned()]);
    assert_eq!(seen.decided, both);
    assert_eq!(seen.later, both);
    assert!(seen.open_forbids > 20, "{}", seen.open_forbids);
    assert!(seen.failures > 5, "{}", seen.failures);
    Ok(())
}

async fn hold_residuals(
    judges: &[Client; 2],
    answer: &Value,
    seen: &mut Seen,
) -> Result<(), Box<dyn Error>> {
    let mut from_text = Vec::new();
    let mut from_json = Vec::new();
    let mut ids = Vec::new();
    for residual in answer["residuals"].as_array().ok_or("No residuals")? {
        let id = residual["id"].as_str().ok_or("No ID")?;
        ids.push(id.to_owned());
        let policy = Policy::from_json(Some(PolicyId::new(id)), residual["json"].clone())?;
        assert_eq!(residual["effect"], residual["json"]["effect"]);
        seen.open_forbids += usize::from(residual["effect"] == "forbid");
        seen.failures += residual["content"]
            .as_str()
            .map_or(0, |text| text.matches("{}.error").count());
        from_json.push(json!({"id": id, "content": policy.to_string()}));
        from_text.push(json!({"id": id, "content": residual["content"]}));
    }
    assert!(ids.is_sorted());
    assert_ne!(ids, Vec::<String>::new());
    put(&judges[0], "/v1/policies", &json!(from_text)).await?;
    put(&judges[1], "/v1/policies", &json!(from_json)).await
}
