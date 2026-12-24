use revolt_rocket_okapi::revolt_okapi::schemars::{self, JsonSchema};
use rocket::serde::json::{serde_json::json, Value};
use serde::{Deserialize, Serialize};

/// A policy made from a template by giving each of its slots an entity.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq, Eq)]
#[schemars(example = "example")]
#[serde(expecting = "a JSON object")]
pub struct Link {
    /// ID of the link. Links, templates and policies share one ID space.
    pub id: String,
    /// ID of the template to link.
    pub template_id: String,
    /// Cedar UID for `?principal`. Required if the template has this slot, refused otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub principal: Option<String>,
    /// Cedar UID for `?resource`. Required if the template has this slot, refused otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resource: Option<String>,
}

fn example() -> Value {
    json!({
        "id": "editors-read-cedar-agent",
        "template_id": "read-document",
        "principal": r#"Role::"Editor""#,
        "resource": r#"Document::"cedar-agent.pdf""#,
    })
}
