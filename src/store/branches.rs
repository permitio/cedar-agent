//! A limit on the copies of `if` branches in partial evaluation.
//!
//! Cedar gives the test of an `if` a type. If the schema decides the test, as for `principal is
//! User`, Cedar puts the branch that counts in the place of both, and then reads each on its own.
//! So every such `if` around an expression doubles it.
use cedar_policy::pst::{
    BinaryOp, Clause, Expr, Literal, Policy, PstConstructionError, Template, UnaryOp,
};
use cedar_policy::{PolicyId, PolicySet};

use crate::schemas::policies::id_text;
use crate::store::InvalidInput;

/// How many nodes of expressions Cedar may add to one policy. Near this limit a request took 100 MB
/// and 0.4 seconds in a debug build.
const MAX_COPIED_NODES: u64 = 100_000;

/// Check that partial evaluation does not copy too much of any policy.
///
/// # Errors
/// Returns an error that names the first policy or template over the limit.
pub fn check_copies(policies: &PolicySet) -> Result<(), InvalidInput> {
    // Without an `if` nothing is copied, and the text shows that without a walk over the policy.
    for policy in policies.policies() {
        if policy.is_static() && policy.to_cedar().is_none_or(|text| text.contains("if")) {
            let read = policy.to_pst();
            check(policy.id(), read.as_ref().map(Policy::body))?;
        }
    }
    for template in policies.templates() {
        if template.to_cedar().contains("if") {
            check(template.id(), template.to_pst().as_ref())?;
        }
    }
    Ok(())
}

fn check(
    id: &PolicyId,
    body: Result<&Template, &PstConstructionError>,
) -> Result<(), InvalidInput> {
    let id = id_text(id);
    let body = body.map_err(|error| {
        InvalidInput::new(format_args!("Cannot evaluate policy {id} partially"), error)
    })?;
    let mut copied: u64 = 0;
    for clause in body.clauses() {
        let (Clause::When(condition) | Clause::Unless(condition)) = clause;
        copied = copied.saturating_add(Size::of(condition).copied);
    }
    if copied > MAX_COPIED_NODES {
        return Err(InvalidInput::because(format!(
            "Cannot evaluate policy {id} partially: it nests too many `if` expressions whose test \
             the schema may decide. Use several policies instead"
        )));
    }
    Ok(())
}

/// What an expression takes in partial evaluation.
#[derive(Clone, Copy)]
struct Size {
    nodes: u64,
    /// Nodes that Cedar adds, at most.
    copied: u64,
    /// Whether the schema may decide the expression, or an attribute of it, to be always true or
    /// always false.
    decided: bool,
}

impl Size {
    const LEAF: Self = Self {
        nodes: 1,
        copied: 0,
        decided: false,
    };

    fn of(expr: &Expr) -> Self {
        match expr {
            Expr::Literal(literal) => Self::LEAF.decided_if(is_bool(literal)),
            Expr::Var(_) | Expr::Slot(_) => Self::LEAF,
            Expr::UnaryOp { op, expr } => {
                let inner = Self::of(expr);
                Self::LEAF
                    .with(inner)
                    .decided_if(*op == UnaryOp::Not && inner.decided)
            }
            Expr::BinaryOp { op, left, right } => {
                let sides = (Self::of(left), Self::of(right));
                let decided = match op {
                    BinaryOp::And | BinaryOp::Or => sides.0.decided || sides.1.decided,
                    // Compared with a value that is no entity, only another literal is decided.
                    BinaryOp::Eq | BinaryOp::NotEq => is_value(left) == is_value(right),
                    BinaryOp::In | BinaryOp::HasTag => true,
                    _ => false,
                };
                Self::LEAF.with(sides.0).with(sides.1).decided_if(decided)
            }
            Expr::GetAttr { expr, .. } => {
                let inner = Self::of(expr);
                Self::LEAF.with(inner).decided_if(inner.decided)
            }
            Expr::Like { expr, .. } => Self::LEAF.with(Self::of(expr)),
            Expr::HasAttr { expr, .. } => Self::LEAF.with(Self::of(expr)).decided_if(true),
            Expr::Is { expr, in_expr, .. } => {
                let mut size = Self::LEAF.with(Self::of(expr));
                if let Some(parent) = in_expr {
                    size = size.with(Self::of(parent));
                }
                size.decided_if(true)
            }
            Expr::IfThenElse {
                cond,
                then_expr,
                else_expr,
            } => Self::of_if(Self::of(cond), Self::of(then_expr), Self::of(else_expr)),
            Expr::Set(items) => {
                let mut size = Self::LEAF;
                for item in items {
                    size = size.with(Self::of(item));
                }
                size
            }
            Expr::Record(fields) => {
                let mut size = Self::LEAF;
                let mut decided = false;
                for field in fields.values() {
                    let field = Self::of(field);
                    size = size.with(field);
                    decided |= field.decided;
                }
                size.decided_if(decided)
            }
            Expr::VariadicOp { left, rights, .. } => {
                let mut size = Self::LEAF.with(Self::of(left));
                for right in rights {
                    size = size.with(Self::of(right));
                }
                size
            }
            // Cedar may add kinds. The ones it has now are not in the text of a policy.
            _ => Self::LEAF.decided_if(true),
        }
    }

    fn of_if(test: Self, then: Self, other: Self) -> Self {
        let plain = Self::LEAF.with(test).with(then).with(other);
        let mut size = plain.decided_if(then.decided || other.decided);
        if test.decided {
            let branch = then.total().max(other.total()).saturating_mul(2);
            let total = 1_u64
                .saturating_add(test.total())
                .saturating_add(branch)
                .max(plain.total());
            size.copied = total.saturating_sub(plain.nodes);
        }
        size
    }

    fn total(self) -> u64 {
        self.nodes.saturating_add(self.copied)
    }

    /// The size with that of a part added.
    fn with(self, part: Self) -> Self {
        Self {
            nodes: self.nodes.saturating_add(part.nodes),
            copied: self.copied.saturating_add(part.copied),
            decided: self.decided,
        }
    }

    fn decided_if(self, decided: bool) -> Self {
        Self { decided, ..self }
    }
}

fn is_bool(literal: &Literal) -> bool {
    if let Literal::Bool(_) = literal {
        return true;
    }
    false
}

/// Whether the expression is a literal other than an entity.
fn is_value(expr: &Expr) -> bool {
    let Expr::Literal(literal) = expr else {
        return false;
    };
    if let Literal::EntityUID(_) = literal {
        return false;
    }
    true
}
