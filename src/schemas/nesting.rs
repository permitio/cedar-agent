use std::collections::HashMap;
use std::fmt;

use rocket::serde::json::Value;

/// How deep common types and actions can nest.
///
/// In a common type, a record, a set and a reference to another type each count. In an action,
/// each group above it counts. Cedar follows the types recursively, so the limit keeps them within
/// the stack. It stores all groups of each action, so the limit bounds the cost of a long chain.
pub(super) const MAX_DECLARATION_NESTING: usize = 200;

/// A declaration of a schema that can refer to others of its kind.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Declaration {
    CommonType(String),
    Action { type_name: String, id: String },
}

impl Declaration {
    fn action(type_name: String, id: &str) -> Self {
        Self::Action {
            type_name,
            id: id.to_owned(),
        }
    }
}

impl fmt::Display for Declaration {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::CommonType(name) => write!(formatter, "common type {name}"),
            Self::Action { type_name, id } => write!(formatter, "action {type_name}::{id:?}"),
        }
    }
}

/// A reference to a declaration, from a level of the one that contains it.
struct Reference {
    level: usize,
    /// What the name can mean. The first that is declared counts.
    candidates: Vec<Declaration>,
}

struct Node {
    declaration: Declaration,
    depth: usize,
    references: Vec<Reference>,
    /// How many references are not yet part of `depth`.
    open: usize,
    /// The nodes that refer to this one, with the level of the reference.
    used_by: Vec<(usize, usize)>,
}

impl Node {
    fn new(declaration: Declaration, depth: usize, references: Vec<Reference>) -> Self {
        Self {
            declaration,
            depth,
            references,
            open: 0,
            used_by: Vec::new(),
        }
    }
}

/// A declaration of a JSON schema that nests deeper than [`MAX_DECLARATION_NESTING`].
///
/// Skips what is not a schema, and small groups of declarations that contain themselves. Cedar
/// rejects both.
pub(super) fn too_deep(schema: &Value) -> Option<Declaration> {
    let mut nodes = Vec::new();
    for (namespace, content) in schema.as_object().into_iter().flatten() {
        let common_types = content.get("commonTypes").and_then(Value::as_object);
        for (name, definition) in common_types.into_iter().flatten() {
            nodes.push(common_type(namespace, name, definition));
        }
        let actions = content.get("actions").and_then(Value::as_object);
        for (id, definition) in actions.into_iter().flatten() {
            nodes.push(action(namespace, id, definition));
        }
    }
    connect(&mut nodes);

    let mut ready = Vec::new();
    for (index, node) in nodes.iter().enumerate() {
        if node.open == 0 {
            ready.push(index);
        }
    }
    let mut unresolved = nodes.len();
    while let Some(index) = ready.pop() {
        unresolved -= 1;
        let depth = nodes[index].depth;
        if depth > MAX_DECLARATION_NESTING {
            return Some(nodes.swap_remove(index).declaration);
        }
        for (user, level) in std::mem::take(&mut nodes[index].used_by) {
            let user_node = &mut nodes[user];
            user_node.depth = user_node.depth.max(level + depth);
            user_node.open -= 1;
            if user_node.open == 0 {
                ready.push(user);
            }
        }
    }
    // What is left contains itself, so it has no end.
    if unresolved > MAX_DECLARATION_NESTING {
        let endless = nodes.iter().position(|node| node.open > 0)?;
        return Some(nodes.swap_remove(endless).declaration);
    }
    None
}

/// Fill in `open` and `used_by` from the references.
fn connect(nodes: &mut [Node]) {
    let mut indexes = HashMap::new();
    for (index, node) in nodes.iter().enumerate() {
        indexes.insert(node.declaration.clone(), index);
    }
    for index in 0..nodes.len() {
        for reference in std::mem::take(&mut nodes[index].references) {
            let mut declared = reference.candidates.iter();
            if let Some(target) = declared.find_map(|candidate| indexes.get(candidate)) {
                nodes[*target].used_by.push((index, reference.level));
                nodes[index].open += 1;
            }
        }
    }
}

fn common_type(namespace: &str, name: &str, definition: &Value) -> Node {
    let mut names = Vec::new();
    let depth = measure(definition, 1, &mut names);
    let mut references = Vec::new();
    for (level, name) in names {
        let mut candidates = Vec::new();
        for name in meanings(namespace, name) {
            candidates.push(Declaration::CommonType(name));
        }
        references.push(Reference { level, candidates });
    }
    let declaration = Declaration::CommonType(qualified(namespace, name));
    Node::new(declaration, depth, references)
}

fn action(namespace: &str, id: &str, definition: &Value) -> Node {
    let mut references = Vec::new();
    let groups = definition.get("memberOf").and_then(Value::as_array);
    for group in groups.into_iter().flatten() {
        let Some(id) = group["id"].as_str() else {
            continue;
        };
        let types = match group["type"].as_str() {
            Some(name) => meanings(namespace, name),
            None => vec![qualified(namespace, "Action")],
        };
        let mut candidates = Vec::new();
        for type_name in types {
            candidates.push(Declaration::action(type_name, id));
        }
        references.push(Reference {
            level: 1,
            candidates,
        });
    }
    let declaration = Declaration::action(qualified(namespace, "Action"), id);
    Node::new(declaration, 1, references)
}

/// The full names that a name in a namespace can stand for, the closest one first.
fn meanings(namespace: &str, name: &str) -> Vec<String> {
    if namespace.is_empty() || name.contains("::") {
        return vec![name.to_owned()];
    }
    vec![qualified(namespace, name), name.to_owned()]
}

fn qualified(namespace: &str, name: &str) -> String {
    if namespace.is_empty() {
        return name.to_owned();
    }
    format!("{namespace}::{name}")
}

/// The number of levels in a type that starts at `level`. Collects the names it refers to.
fn measure<'a>(
    definition: &'a Value,
    level: usize,
    references: &mut Vec<(usize, &'a str)>,
) -> usize {
    let name = match definition["type"].as_str() {
        Some("EntityOrCommon") => definition["name"].as_str(),
        name => name,
    };
    references.extend(name.map(|name| (level, name)));
    let mut depth = level;
    if let Some(element) = definition.get("element") {
        depth = depth.max(measure(element, level + 1, references));
    }
    let attributes = definition.get("attributes").and_then(Value::as_object);
    for (_, attribute) in attributes.into_iter().flatten() {
        depth = depth.max(measure(attribute, level + 1, references));
    }
    depth
}
