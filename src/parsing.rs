//! Limits for text that Cedar parses.
//!
//! Cedar follows the nesting of an expression or a type recursively, and aborts the process if
//! the stack ends. Text from outside goes through this module before Cedar reads it. The limits
//! and [`THREAD_STACK_SIZE`] belong together.
use cedar_policy::{Policy, PolicyId, Template};
use thiserror::Error;

use crate::store::InvalidInput;

/// How deep a policy can nest. Each operator of a chain such as `a || b || c` counts as a level.
pub const MAX_POLICY_DEPTH: usize = 1000;

/// How deep the types of a schema in the Cedar schema syntax can nest.
///
/// A level takes up to two in the JSON form, and `serde_json` reads 128. So the JSON form of each
/// accepted text can be sent back.
pub const MAX_SCHEMA_DEPTH: usize = 50;

/// The stack of the threads that parse, validate and evaluate policies.
///
/// A level of a policy takes up to 15 KiB in a release build and 55 KiB in a debug build, measured
/// with Cedar 4.16. This leaves four times what [`MAX_POLICY_DEPTH`] levels need. The system only
/// reserves the addresses, and uses memory for the part of a stack that a thread has touched.
pub const THREAD_STACK_SIZE: usize = if cfg!(debug_assertions) {
    256 * 1024 * 1024
} else {
    64 * 1024 * 1024
};

/// A text that nests deeper than its limit.
#[derive(Debug, PartialEq, Eq, Error)]
#[error("nested more than {limit} levels deep at byte {offset}")]
pub struct TooDeep {
    /// Where the first level over the limit starts, in bytes.
    pub offset: usize,
    /// How many levels the text may nest.
    pub limit: usize,
}

/// Parse a static policy that nests at most [`MAX_POLICY_DEPTH`] levels.
///
/// # Errors
/// Returns an error if the text nests deeper or is not a static policy.
pub fn parse_policy(id: &str, text: &str) -> Result<Policy, InvalidInput> {
    check_policy(id, text)?;
    Policy::parse_with_depth_limit(Some(PolicyId::new(id)), text, MAX_POLICY_DEPTH)
        .map_err(|error| InvalidInput::new(format_args!("Invalid policy `{id}`"), &error))
}

/// Parse a template that nests at most [`MAX_POLICY_DEPTH`] levels.
///
/// # Errors
/// Returns an error if the text nests deeper or is not a template.
pub fn parse_template(id: &str, text: &str) -> Result<Template, InvalidInput> {
    check_policy(id, text)?;
    Template::parse_with_depth_limit(Some(PolicyId::new(id)), text, MAX_POLICY_DEPTH)
        .map_err(|error| InvalidInput::new(format_args!("Invalid policy `{id}`"), &error))
}

/// Check the nesting of a schema in the Cedar schema syntax. Call it before Cedar parses the text.
///
/// # Errors
/// Returns the place where the text nests deeper than [`MAX_SCHEMA_DEPTH`] levels.
pub fn check_schema(text: &str) -> Result<(), TooDeep> {
    check(text, Syntax::Schema, MAX_SCHEMA_DEPTH)
}

/// Cedar checks the depth of a policy only after it has built the tree of the whole text, which
/// takes far more memory than the text.
fn check_policy(id: &str, text: &str) -> Result<(), InvalidInput> {
    check(text, Syntax::Policy, MAX_POLICY_DEPTH)
        .map_err(|error| InvalidInput::new(format_args!("Invalid policy `{id}`"), &error))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Syntax {
    Policy,
    /// Also nests in angle brackets, as in `Set<Set<Long>>`.
    Schema,
}

/// An operator that can form a chain, by how tightly it binds.
#[derive(Clone, Copy)]
enum Operator {
    Or,
    And,
    Sum,
    Product,
    Access,
}

/// The operators so far of the chains that are open at one place, by [`Operator`].
///
/// Cedar nests each chain at least this deep, so a text over the limit is refused before Cedar
/// builds a tree many times its size.
#[derive(Default)]
struct Chains([usize; 5]);

impl Chains {
    /// Count an operator, and return how long its chain is now.
    fn extend(&mut self, operator: Operator) -> usize {
        let chain = operator as usize;
        self.0[chain] += 1;
        self.0[chain + 1..].fill(0);
        self.0[chain]
    }

    /// End the operands of a relation such as `a + b == c + d`.
    fn relate(&mut self) {
        self.0[Operator::Sum as usize..].fill(0);
    }
}

/// An open bracket, with the state around it.
struct Bracket {
    close: u8,
    depth: usize,
    chains: Chains,
}

/// What a token means for the nesting. White space and comments are no tokens.
enum Token {
    /// An opening bracket, with the bracket that closes it.
    Open(u8),
    Close(u8),
    /// A name, a number or a string.
    Operand,
    If,
    /// `then` or `else`.
    Branch,
    Chain(Operator),
    /// A sign, or a difference if it follows an operand.
    Minus,
    /// Compares two operands, with a symbol or a word.
    Relation,
    Comma,
    /// `!` or `?`, which stand before an operand.
    Prefix,
    Other,
}

/// What stands before a token.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Before {
    /// An opening bracket or a comma, so an operand or a closing bracket can follow.
    Start,
    Operand,
    /// A token that needs an operand after it.
    Operator,
}

/// Follow the nesting of a text, and refuse it at the first level over the limit.
///
/// Each open bracket is a level. So is each `if` within it, since an `if` is part of the one before
/// it, unless a comma separates them. This does not trust the comma, because Cedar's parser reads
/// on after a mistake and can skip it.
///
/// A mistake in a policy, such as two names without an operator, counts as a level too: the parser
/// can take back the closing bracket before it, and then stays within the bracket.
///
/// The operators of a chain count on their own, and only those that Cedar counts for sure.
fn check(text: &str, syntax: Syntax, limit: usize) -> Result<(), TooDeep> {
    let bytes = text.as_bytes();
    let mut open: Vec<Bracket> = Vec::new();
    let mut depth = 0;
    let mut mistakes = 0;
    let mut chains = Chains::default();
    let mut before = Before::Start;
    let mut end = 0;
    while end < bytes.len() {
        let start = end;
        let token;
        (token, end) = read(bytes, start, syntax);
        let Some(token) = token else {
            continue;
        };
        let within_bracket = !open.is_empty();
        let follows_operand = before == Before::Operand;
        let mut after = Before::Operator;
        let mut chain = 0;
        let mistake = match token {
            Token::Open(close) => {
                let chains = std::mem::take(&mut chains);
                open.push(Bracket {
                    close,
                    depth,
                    chains,
                });
                depth += 1;
                after = Before::Start;
                follows_operand && close == b'}'
            }
            Token::Close(close) => {
                after = Before::Operand;
                let bracket = open.pop_if(|bracket| bracket.close == close);
                let unexpected = bracket.is_none();
                if let Some(bracket) = bracket {
                    depth = bracket.depth;
                    chains = bracket.chains;
                }
                unexpected || before == Before::Operator
            }
            Token::Operand => {
                after = Before::Operand;
                follows_operand
            }
            Token::If => {
                depth += 1;
                chains = Chains::default();
                follows_operand
            }
            Token::Chain(operator) => {
                chain = chains.extend(operator);
                !follows_operand
            }
            Token::Minus => {
                if follows_operand {
                    chain = chains.extend(Operator::Sum);
                }
                false
            }
            Token::Branch => {
                chains = Chains::default();
                !follows_operand
            }
            Token::Comma => {
                chains = Chains::default();
                after = Before::Start;
                !follows_operand
            }
            Token::Relation => {
                chains.relate();
                !follows_operand
            }
            Token::Prefix => false,
            Token::Other => !follows_operand,
        };
        before = after;
        if mistake && within_bracket && syntax == Syntax::Policy {
            mistakes += 1;
        }
        if chain.max(depth + mistakes) > limit {
            return Err(TooDeep {
                offset: start,
                limit,
            });
        }
    }
    Ok(())
}

/// Read a token as Cedar's lexers do, and return it with the offset of its end.
fn read(bytes: &[u8], start: usize, syntax: Syntax) -> (Option<Token>, usize) {
    let next = start + 1;
    let token = match &bytes[start..] {
        [b'/', b'/', ..] => {
            let end = end_of_run(bytes, next, |byte| !b"\r\n".contains(&byte));
            return (None, end);
        }
        [b'"', ..] => return (Some(Token::Operand), end_of_string(bytes, next)),
        [byte, ..] if byte.is_ascii_digit() => {
            let end = end_of_run(bytes, next, |byte| byte.is_ascii_digit());
            return (Some(Token::Operand), end);
        }
        [byte, ..] if is_word(*byte) => {
            let end = end_of_run(bytes, next, is_word);
            return (Some(word(&bytes[start..end], syntax)), end);
        }
        [b'|', b'|', ..] => return (Some(Token::Chain(Operator::Or)), next + 1),
        [b'&', b'&', ..] => return (Some(Token::Chain(Operator::And)), next + 1),
        [b':', b':', ..] => return (Some(Token::Other), next + 1),
        [b'=' | b'!' | b'<' | b'>', b'=', ..] if syntax == Syntax::Policy => {
            return (Some(Token::Relation), next + 1)
        }
        [b'(', ..] => Token::Open(b')'),
        [b'[', ..] => Token::Open(b']'),
        [b'{', ..] => Token::Open(b'}'),
        [b'<', ..] if syntax == Syntax::Schema => Token::Open(b'>'),
        [b'>', ..] if syntax == Syntax::Schema => Token::Close(b'>'),
        [close @ (b')' | b']' | b'}'), ..] => Token::Close(*close),
        [b'+', ..] => Token::Chain(Operator::Sum),
        [b'*', ..] => Token::Chain(Operator::Product),
        [b'.', ..] => Token::Chain(Operator::Access),
        [b'-', ..] => Token::Minus,
        [b'=' | b'<' | b'>', ..] => Token::Relation,
        [b',', ..] => Token::Comma,
        [b'!' | b'?', ..] => Token::Prefix,
        [byte, ..] if byte.is_ascii_punctuation() => Token::Other,
        _ => return (None, next),
    };
    (Some(token), next)
}

fn word(word: &[u8], syntax: Syntax) -> Token {
    if syntax == Syntax::Schema {
        return Token::Operand;
    }
    match word {
        b"if" => Token::If,
        b"then" | b"else" => Token::Branch,
        b"in" | b"has" | b"like" | b"is" => Token::Relation,
        _ => Token::Operand,
    }
}

fn is_word(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

fn end_of_run(bytes: &[u8], mut offset: usize, belongs: impl Fn(u8) -> bool) -> usize {
    while bytes.get(offset).is_some_and(|byte| belongs(*byte)) {
        offset += 1;
    }
    offset
}

fn end_of_string(bytes: &[u8], mut offset: usize) -> usize {
    while let Some(byte) = bytes.get(offset) {
        offset += match byte {
            b'\\' => 2,
            b'"' => return offset + 1,
            _ => 1,
        };
    }
    offset
}
