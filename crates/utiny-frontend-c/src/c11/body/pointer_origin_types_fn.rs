//! r18-K1: pointer assignment provenance (`ValueOrigin`) and the canonical
//! `$cond:` tag parser shared by origin capture and condition-complement
//! elimination.

use super::*;

/// One condition tag that held when a pointer value was assigned, with the
/// local bindings it referenced snapshotted at that point.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct OriginFact {
    pub(super) tag: String,
    pub(super) refs: Vec<(String, Range<usize>, usize)>,
}

/// Provenance of one pointer value: branch guards under which the assignment
/// happened, and locals initialized on every path reaching it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ValueOrigin {
    pub(super) guard_facts: Vec<OriginFact>,
    pub(super) implied_init: Vec<(String, Range<usize>)>,
}

impl ValueOrigin {
    /// An unknown non-null source: it has no guard facts (so no active
    /// condition can eliminate it) and no implied-initialized locals (so it
    /// blocks every promotion until the pointer is reassigned).
    pub(super) fn unknown() -> Self {
        Self {
            guard_facts: Vec::new(),
            implied_init: Vec::new(),
        }
    }
}

/// Per-local provenance state snapshotted across branch parsing.
#[derive(Clone, Default)]
pub(super) struct OriginState {
    pub(super) origins: Vec<ValueOrigin>,
    pub(super) conditional_init: bool,
}

pub(super) type OriginSnap = Vec<BTreeMap<String, OriginState>>;

#[derive(Clone)]
pub(super) struct ParsedCondTag {
    pub(super) name: String,
    pub(super) truth: bool,
    pub(super) cmp: Option<(&'static str, i128)>,
}

fn cond_ident(name: &str) -> bool {
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Parses the simple tags provenance understands: truthiness
/// `$cond:v:<name>:T/F` and integer comparisons `$cond:c:v:<name>:op:val:T/F`.
/// Field, deref, mask and predicate tags return `None` (conservative reject).
pub(super) fn parse_cond_tag(tag: &str) -> Option<ParsedCondTag> {
    let rest = tag.strip_prefix("$cond:")?;
    let (key, polarity) = rest.rsplit_once(':')?;
    let truth = match polarity {
        "T" => true,
        "F" => false,
        _ => return None,
    };
    if let Some(name) = key.strip_prefix("v:") {
        return cond_ident(name).then(|| ParsedCondTag {
            name: name.to_owned(),
            truth,
            cmp: None,
        });
    }
    let parts: Vec<&str> = key.split(':').collect();
    if parts.len() != 5 || parts[0] != "c" || parts[1] != "v" || !cond_ident(parts[2]) {
        return None;
    }
    let op = match parts[3] {
        "eq" => "eq",
        "ne" => "ne",
        "lt" => "lt",
        "le" => "le",
        "gt" => "gt",
        "ge" => "ge",
        _ => return None,
    };
    let value = parts[4].parse::<i128>().ok()?;
    Some(ParsedCondTag {
        name: parts[2].to_owned(),
        truth,
        cmp: Some((op, value)),
    })
}
