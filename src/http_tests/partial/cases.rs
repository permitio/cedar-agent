//! Random sets of policies and entities that fit one schema, the same ones on every run.
use std::error::Error;

use cedar_policy::SchemaFragment;
use rocket::serde::json::{serde_json::json, Value};

const SCHEMA: &str = "
    entity Team;
    entity User in [Team] { level: Long, boss?: User };
    entity Folder in [Folder];
    entity Doc in [Folder] { owner: User, level: Long, public?: Bool } tags String;
    action any;
    action view, edit in [any] appliesTo {
        principal: [User],
        resource: [Doc, Folder],
        context: { level: Long, ip?: ipaddr, error?: Set<Long> },
    };
";

/// Conditions that fit the schema. Some fail: on a sum that is too large, or on the attribute of
/// an entity that is not stored.
const CONDITIONS: [&str; 20] = [
    r#"principal in Team::"0""#,
    r#"principal in [Team::"0", Team::"1"]"#,
    "principal.level > 1",
    "principal.level + 9223372036854775806 > 0",
    "principal has boss && principal.boss == resource.owner",
    "principal has boss.boss",
    r#"resource in Folder::"0""#,
    r#"resource == Doc::"1""#,
    "resource.owner == principal",
    "resource.owner.level > 1",
    "resource.level < context.level",
    "resource.level * -4611686018427387904 < 0",
    "resource has public && resource.public",
    r#"resource.hasTag("state") && resource.getTag("state") like "op*n""#,
    r#"resource.hasTag("error()") && resource.getTag("error()") == "error() \"error()\"""#,
    r#"context has ip && context.ip.isInRange(ip("10.0.0.0/8"))"#,
    "context has error && context.error.contains(resource.level)",
    "{level: context.level, error: [principal.level]} == {level: 1, error: [resource.level]}",
    "[principal.level, context.level].contains(resource.level)",
    r#"action in Action::"any""#,
];

/// Splitmix64: a dependency would add nothing, since a failure names its case.
pub struct Random(u64);

impl Random {
    pub fn new(seed: u64) -> Self {
        Self(seed)
    }

    pub fn below(&mut self, limit: usize) -> usize {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut mixed = self.0;
        mixed = (mixed ^ (mixed >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        mixed = (mixed ^ (mixed >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        mixed ^= mixed >> 31;
        usize::try_from(mixed % limit as u64).unwrap_or_default()
    }

    pub fn one_in(&mut self, limit: usize) -> bool {
        self.below(limit) == 0
    }

    pub fn pick(&mut self, choices: &[&str]) -> String {
        choices[self.below(choices.len())].to_owned()
    }

    fn condition(&mut self, depth: usize) -> String {
        if depth == 0 || self.one_in(3) {
            return format!("({})", self.pick(&CONDITIONS));
        }
        let left = self.condition(depth - 1);
        let right = self.condition(depth - 1);
        match self.below(5) {
            0 => format!("(!{left})"),
            1 => format!("(if {left} then {right} else {})", self.condition(0)),
            2 => format!("({left} || {right})"),
            _ => format!("({left} && {right})"),
        }
    }

    /// Up to five policies.
    pub fn policies(&mut self) -> Value {
        let mut policies = Vec::new();
        for id in 0..=self.below(5) {
            let effect = self.pick(&["permit", "permit", "forbid"]);
            let principal = self.pick(&[
                "principal",
                "principal",
                "principal is User",
                r#"principal == User::"0""#,
                r#"principal in Team::"0""#,
            ]);
            let action = self.pick(&[
                "action",
                r#"action == Action::"view""#,
                r#"action in Action::"any""#,
                r#"action == Action::"edit""#,
            ]);
            let resource = self.pick(&[
                "resource is Doc",
                "resource is Doc",
                r#"resource is Doc in Folder::"1""#,
                r#"resource == Doc::"0""#,
            ]);
            let scope = format!("{effect}({principal}, {action}, {resource})");
            let content = if self.one_in(4) {
                format!("{scope};")
            } else {
                format!("{scope} when {{ {} }};", self.condition(2))
            };
            policies.push(json!({"id": format!("policy-{id}"), "content": content}));
        }
        json!(policies)
    }

    fn doc(&mut self, id: &str) -> Value {
        let mut attrs = json!({
            "owner": {"__entity": {"type": "User", "id": self.pick(&["0", "1", "missing"])}},
            "level": self.below(5),
        });
        if self.one_in(2) {
            attrs["public"] = json!(self.one_in(2));
        }
        let mut tags = json!({});
        if self.one_in(2) {
            tags["state"] = json!(self.pick(&["open", "closed"]));
            tags["error()"] = json!(self.pick(&[r#"error() "error()""#, "other"]));
        }
        let folder = json!({"type": "Folder", "id": self.pick(&["0", "1", "2"])});
        json!({
            "uid": {"type": "Doc", "id": id},
            "attrs": attrs,
            "tags": tags,
            "parents": if self.one_in(3) { json!([]) } else { json!([folder]) },
        })
    }

    /// Three users, nested folders and the documents with the given IDs.
    pub fn entities(&mut self, docs: &[&str]) -> Value {
        let folder = |id: &str| json!({"type": "Folder", "id": id});
        let mut entities = vec![
            json!({"uid": folder("0"), "attrs": {}, "parents": []}),
            json!({"uid": folder("1"), "attrs": {}, "parents": [folder("0")]}),
        ];
        for id in ["0", "1", "2"] {
            let mut attrs = json!({"level": self.below(4)});
            if self.one_in(2) {
                let boss = self.pick(&["0", "1", "2", "missing"]);
                attrs["boss"] = json!({"__entity": {"type": "User", "id": boss}});
            }
            let team = json!({"type": "Team", "id": self.pick(&["0", "1"])});
            entities.push(json!({
                "uid": {"type": "User", "id": id},
                "attrs": attrs,
                "parents": if self.one_in(3) { json!([]) } else { json!([team]) },
            }));
        }
        for id in docs {
            entities.push(self.doc(id));
        }
        json!(entities)
    }

    /// Documents alone, to add to other entities.
    pub fn docs(&mut self, docs: &[&str]) -> Value {
        let mut entities = Vec::new();
        for id in docs {
            entities.push(self.doc(id));
        }
        json!(entities)
    }
}

pub fn schema() -> Result<Value, Box<dyn Error>> {
    let (schema, _) = SchemaFragment::from_cedarschema_str(SCHEMA)?;
    Ok(schema.to_json_value()?)
}

pub fn contexts() -> [Value; 3] {
    let ip = |address: &str| json!({"__extn": {"fn": "ip", "arg": address}});
    [
        json!({"level": 1}),
        json!({"level": 4, "ip": ip("10.0.0.1"), "error": []}),
        json!({"level": 2, "ip": ip("192.168.0.1"), "error": [0, 1, 2]}),
    ]
}
