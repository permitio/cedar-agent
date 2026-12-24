//! Reads and changes of a set of static policies, templates and links.
//!
//! A change takes the current set and returns a new one. It does not check the schema, which is
//! up to [`Snapshot::with_policies`](crate::Snapshot::with_policies).
use std::collections::{BTreeMap, HashMap, HashSet};

use cedar_policy::{EntityUid, PolicyId, PolicySet, PolicySetError, SlotId};

use crate::parsing::{parse_policy, parse_template};
use crate::schemas::links::Link;
use crate::schemas::policies::{id_text as text, Policy};
use crate::store::{InvalidInput, StoreError};

/// A link that left the set because its template did.
#[derive(Debug, PartialEq, Eq)]
pub struct RemovedLink {
    /// ID of the link.
    pub id: String,
    /// ID of the template it was made from.
    pub template_id: String,
}

/// A path cannot name an empty ID, so nobody could read or delete what has one.
fn check_id(owner: &str, id: &str) -> Result<(), InvalidInput> {
    if id.is_empty() {
        let reason = format!("The ID of a {owner} must not be empty");
        return Err(InvalidInput::because(reason));
    }
    Ok(())
}

type SlotValues = HashMap<SlotId, EntityUid>;

struct Binding {
    id: PolicyId,
    template: PolicyId,
    values: SlotValues,
}

impl TryFrom<&Link> for Binding {
    type Error = InvalidInput;

    fn try_from(link: &Link) -> Result<Self, Self::Error> {
        check_id("link", &link.id)?;
        let mut values = SlotValues::new();
        for (field, slot, uid) in [
            ("principal", SlotId::principal(), &link.principal),
            ("resource", SlotId::resource(), &link.resource),
        ] {
            let Some(uid) = uid else {
                continue;
            };
            let uid = uid.parse().map_err(|error| {
                let input = format_args!(
                    "Invalid {field} of the link `{}`: expected a Cedar UID of the form Type::\"id\"",
                    link.id
                );
                InvalidInput::new(input, &error)
            })?;
            values.insert(slot, uid);
        }
        Ok(Self {
            id: PolicyId::new(&link.id),
            template: PolicyId::new(&link.template_id),
            values,
        })
    }
}

impl From<&Binding> for Link {
    fn from(binding: &Binding) -> Self {
        let value = |slot| binding.values.get(&slot).map(ToString::to_string);
        Self {
            id: text(&binding.id),
            template_id: text(&binding.template),
            principal: value(SlotId::principal()),
            resource: value(SlotId::resource()),
        }
    }
}

impl From<&Binding> for RemovedLink {
    fn from(binding: &Binding) -> Self {
        Self {
            id: text(&binding.id),
            template_id: text(&binding.template),
        }
    }
}

fn binding(policy: &cedar_policy::Policy) -> Option<Binding> {
    Some(Binding {
        id: policy.id().clone(),
        template: policy.template_id()?.clone(),
        values: policy.template_links()?,
    })
}

fn bindings(policies: &PolicySet) -> Vec<Binding> {
    let mut bindings = Vec::new();
    for policy in policies.policies() {
        bindings.extend(binding(policy));
    }
    bindings.sort_by(|left, right| left.id.cmp(&right.id));
    bindings
}

fn is_link(policies: &PolicySet, id: &PolicyId) -> bool {
    policies
        .policy(id)
        .is_some_and(|policy| !policy.is_static())
}

fn is_policy(policies: &PolicySet, id: &PolicyId) -> bool {
    policies.template(id).is_some()
        || policies
            .policy(id)
            .is_some_and(cedar_policy::Policy::is_static)
}

fn check_free(policies: &PolicySet, id: &PolicyId) -> Result<(), StoreError> {
    if is_link(policies, id) {
        return Err(StoreError::LinkExists(text(id)));
    }
    if is_policy(policies, id) {
        return Err(StoreError::PolicyExists(text(id)));
    }
    Ok(())
}

impl From<PolicySetError> for InvalidInput {
    fn from(error: PolicySetError) -> Self {
        Self::new("Cannot change the policies", &error)
    }
}

/// Add a policy or template whose ID is free.
fn add(policies: &mut PolicySet, policy: &Policy) -> Result<(), InvalidInput> {
    check_id("policy or template", &policy.id)?;
    if let Ok(parsed) = parse_policy(&policy.id, &policy.content) {
        policies.add(parsed)?;
    } else {
        policies.add_template(parse_template(&policy.id, &policy.content)?)?;
    }
    Ok(())
}

/// The slots that links have to fill. A static policy has none.
fn slots(policies: &PolicySet, template: &PolicyId) -> HashSet<SlotId> {
    let mut slots = HashSet::new();
    if let Some(template) = policies.template(template) {
        slots.extend(template.slots().cloned());
    }
    slots
}

fn describe(slots: &HashSet<SlotId>) -> String {
    let mut names: Vec<String> = slots.iter().map(ToString::to_string).collect();
    names.sort_unstable();
    if names.is_empty() {
        return "no slot".to_owned();
    }
    names.join(" and ")
}

/// Add a link whose ID is free.
fn add_link(policies: &mut PolicySet, binding: Binding) -> Result<(), InvalidInput> {
    let id = text(&binding.id);
    let template = text(&binding.template);
    if policies.template(&binding.template).is_none() {
        let reason = if is_policy(policies, &binding.template) {
            "is not a template"
        } else {
            "does not exist"
        };
        let text = format!("The link `{id}` names the template `{template}`, which {reason}");
        return Err(InvalidInput::because(text));
    }
    let expected = slots(policies, &binding.template);
    let filled: HashSet<SlotId> = binding.values.keys().cloned().collect();
    if expected != filled {
        return Err(InvalidInput::because(format!(
            "The link `{id}` fills {}, but the template `{template}` has {}",
            describe(&filled),
            describe(&expected)
        )));
    }
    policies.link(binding.template, binding.id, binding.values)?;
    Ok(())
}

/// Link a policy again to the bindings it had before its text changed.
fn restore_links(
    policies: &mut PolicySet,
    id: &PolicyId,
    bindings: Vec<Binding>,
) -> Result<(), InvalidInput> {
    let expected = slots(policies, id);
    let mut misfits = Vec::new();
    for binding in bindings {
        let filled: HashSet<SlotId> = binding.values.keys().cloned().collect();
        if expected == filled {
            policies.link(binding.template, binding.id, binding.values)?;
        } else {
            misfits.push(format!(
                "`{}` fills {}",
                text(&binding.id),
                describe(&filled)
            ));
        }
    }
    if misfits.is_empty() {
        return Ok(());
    }
    Err(InvalidInput::because(format!(
        "The new text of `{}` has {}, which does not fit its links: {}",
        text(id),
        describe(&expected),
        misfits.join(", ")
    )))
}

/// Remove a static policy or a template, and return the links that went with it.
fn take(policies: &mut PolicySet, id: &PolicyId) -> Result<Vec<Binding>, InvalidInput> {
    if policies.template(id).is_none() {
        policies.remove_static(id.clone())?;
        return Ok(Vec::new());
    }
    let mut links = Vec::new();
    for binding in bindings(policies) {
        if binding.template == *id {
            policies.unlink(binding.id.clone())?;
            links.push(binding);
        }
    }
    policies.remove_template(id.clone())?;
    Ok(links)
}

fn id_of_link(id: &PolicyId) -> InvalidInput {
    InvalidInput::because(format!(
        "The ID `{}` belongs to a link. Delete the link to use its ID for a policy",
        text(id)
    ))
}

/// The policies, templates and links of `next` that `current` does not hold in the same form, with
/// the templates of those links.
///
/// # Errors
/// Returns an error if a link in `next` does not fit its template, which Cedar rules out.
pub fn changes(current: &PolicySet, next: &PolicySet) -> Result<PolicySet, InvalidInput> {
    let mut changes = PolicySet::new();
    for template in next.templates() {
        if current.template(template.id()) != Some(template) {
            changes.add_template(template.clone())?;
        }
    }
    for policy in next.policies() {
        if current.policy(policy.id()) == Some(policy) {
            continue;
        }
        let Some(link) = binding(policy) else {
            changes.add(policy.clone())?;
            continue;
        };
        if changes.template(&link.template).is_none() {
            if let Some(template) = next.template(&link.template) {
                changes.add_template(template.clone())?;
            }
        }
        changes.link(link.template, link.id, link.values)?;
    }
    Ok(changes)
}

/// The static policies and the templates, without the links.
#[must_use]
pub fn list_policies(policies: &PolicySet) -> Vec<Policy> {
    let mut list = Vec::new();
    for policy in policies.policies() {
        if policy.is_static() {
            list.push(policy.into());
        }
    }
    for template in policies.templates() {
        list.push(template.into());
    }
    list
}

/// The static policy or template with this ID.
#[must_use]
pub fn find_policy(policies: &PolicySet, id: &str) -> Option<Policy> {
    let id = PolicyId::new(id);
    if let Some(template) = policies.template(&id) {
        return Some(template.into());
    }
    let policy = policies.policy(&id)?;
    policy.is_static().then(|| policy.into())
}

/// Add a policy or template under a new ID.
///
/// # Errors
/// Returns an error for an ID in use or invalid Cedar text.
pub fn create_policy(policies: &PolicySet, policy: &Policy) -> Result<PolicySet, StoreError> {
    let mut next = policies.clone();
    check_free(&next, &PolicyId::new(&policy.id))?;
    add(&mut next, policy)?;
    Ok(next)
}

/// Add a policy or template, or replace the one with its ID and link its links to the new text.
///
/// # Errors
/// Returns an error for invalid Cedar text, the ID of a link, or slots that do not fit the links.
pub fn put_policy(policies: &PolicySet, policy: &Policy) -> Result<PolicySet, InvalidInput> {
    let id = PolicyId::new(&policy.id);
    if is_link(policies, &id) {
        return Err(id_of_link(&id));
    }
    let mut next = policies.clone();
    let mut links = Vec::new();
    if is_policy(&next, &id) {
        links = take(&mut next, &id)?;
    }
    add(&mut next, policy)?;
    restore_links(&mut next, &id, links)?;
    Ok(next)
}

/// Replace all policies and templates. A link stays if its template does, and is returned if not.
///
/// # Errors
/// Returns an error for invalid Cedar text, an ID that occurs twice or belongs to a link that
/// stays, or slots that do not fit the links.
pub fn replace_policies(
    policies: &PolicySet,
    replacement: &[Policy],
) -> Result<(PolicySet, Vec<RemovedLink>), InvalidInput> {
    let mut next = PolicySet::new();
    for policy in replacement {
        if is_policy(&next, &PolicyId::new(&policy.id)) {
            let reason = format!("The policy ID `{}` occurs twice", policy.id);
            return Err(InvalidInput::because(reason));
        }
        add(&mut next, policy)?;
    }
    let mut removed = Vec::new();
    let mut kept: BTreeMap<PolicyId, Vec<Binding>> = BTreeMap::new();
    for binding in bindings(policies) {
        if !is_policy(&next, &binding.template) {
            removed.push(RemovedLink::from(&binding));
        } else if is_policy(&next, &binding.id) {
            return Err(id_of_link(&binding.id));
        } else {
            let links = kept.entry(binding.template.clone()).or_default();
            links.push(binding);
        }
    }
    for (template, links) in kept {
        restore_links(&mut next, &template, links)?;
    }
    Ok((next, removed))
}

/// Delete a static policy, or a template with its links, and return those links.
///
/// # Errors
/// Returns [`StoreError::PolicyNotFound`] if no policy or template has this ID.
pub fn delete_policy(
    policies: &PolicySet,
    id: &str,
) -> Result<(PolicySet, Vec<RemovedLink>), StoreError> {
    let policy = PolicyId::new(id);
    if !is_policy(policies, &policy) {
        return Err(StoreError::PolicyNotFound(id.to_owned()));
    }
    let mut next = policies.clone();
    let links = take(&mut next, &policy)?;
    Ok((next, links.iter().map(RemovedLink::from).collect()))
}

/// The links in the order of their IDs.
#[must_use]
pub fn list_links(policies: &PolicySet) -> Vec<Link> {
    bindings(policies).iter().map(Link::from).collect()
}

/// The link with this ID.
#[must_use]
pub fn find_link(policies: &PolicySet, id: &str) -> Option<Link> {
    let binding = binding(policies.policy(&PolicyId::new(id))?)?;
    Some(Link::from(&binding))
}

/// Add a link under a new ID, and return it with its entities in Cedar's own notation.
///
/// # Errors
/// Returns an error for an ID in use, a missing template, or entities that do not fit its slots.
pub fn create_link(policies: &PolicySet, link: &Link) -> Result<(PolicySet, Link), StoreError> {
    let binding = Binding::try_from(link)?;
    let mut next = policies.clone();
    check_free(&next, &binding.id)?;
    let link = Link::from(&binding);
    add_link(&mut next, binding)?;
    Ok((next, link))
}

/// Replace all links.
///
/// # Errors
/// Returns an error if a link does not fit its template, or its ID occurs twice or belongs to a
/// policy.
pub fn replace_links(policies: &PolicySet, links: &[Link]) -> Result<PolicySet, InvalidInput> {
    let mut next = policies.clone();
    for binding in bindings(policies) {
        next.unlink(binding.id)?;
    }
    for link in links {
        let binding = Binding::try_from(link)?;
        if is_link(&next, &binding.id) {
            let reason = format!("The link ID `{}` occurs twice", link.id);
            return Err(InvalidInput::because(reason));
        }
        if is_policy(&next, &binding.id) {
            let reason = format!("The link ID `{}` belongs to a policy", link.id);
            return Err(InvalidInput::because(reason));
        }
        add_link(&mut next, binding)?;
    }
    Ok(next)
}

/// Delete one link.
///
/// # Errors
/// Returns [`StoreError::LinkNotFound`] if no link has this ID.
pub fn delete_link(policies: &PolicySet, id: &str) -> Result<PolicySet, StoreError> {
    let link = PolicyId::new(id);
    if !is_link(policies, &link) {
        return Err(StoreError::LinkNotFound(id.to_owned()));
    }
    let mut next = policies.clone();
    next.unlink(link).map_err(InvalidInput::from)?;
    Ok(next)
}
