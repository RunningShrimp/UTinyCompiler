//! r18-c81: sound three-valued evaluation of predicate summaries on a path.
//!
//! Known path facts (value facts, simple condition tags and predicate tags)
//! are turned into base bit-range constraints and known formulas.  The target
//! formula and known formulas are then checked over all atom assignments
//! whose 64-bit pointer-bit constraints are feasible.  Feasibility checks are
//! deliberately bounded to a single interval with equality/disequality so
//! the solver can only fail to prove entailment, never invent one.

use super::*;
use crate::c11::predicate_summary::{CmpOp, PredAtom, PredFormula, PredicateSummary};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Tri {
    True,
    False,
    Unknown,
}

#[derive(Clone, Copy)]
pub(super) struct EvalEntry {
    pub(super) null_fact: bool,
    pub(super) nonzero_fact: bool,
}

impl EvalEntry {
    pub(super) fn from_snap(entry: &InitSnapEntry) -> Self {
        let (init, dnull, fact) = *entry;
        let null_fact = init == InitState::Initialized && (dnull || fact.is_zero());
        let nonzero_fact = init == InitState::Initialized && !null_fact && fact.is_nonzero();
        Self {
            null_fact,
            nonzero_fact,
        }
    }
}

pub(super) fn eval_predicate_on_path(
    formula: &PredFormula,
    cand: &str,
    entry: Option<&InitSnapEntry>,
    facts: &[String],
    extra: &[String],
    summaries: &BTreeMap<String, PredicateSummary>,
) -> Tri {
    let Some(entry) = entry else {
        return Tri::Unknown;
    };
    if entry.0 != InitState::Initialized {
        return Tri::Unknown;
    }
    let mut base = Domain::new();
    let eval_entry = EvalEntry::from_snap(entry);
    if eval_entry.null_fact {
        base.add_eq(0);
    }
    if eval_entry.nonzero_fact {
        base.add_ne(0);
    }
    let mut known: Vec<PredFormula> = Vec::new();
    for fact in facts.iter().chain(extra.iter()) {
        consume_fact(fact, cand, &mut base, &mut known, summaries);
    }
    if !base.feasible() {
        return Tri::Unknown;
    }
    let mut atoms: Vec<PredAtom> = Vec::new();
    collect_atoms(formula, &mut atoms);
    for kf in &known {
        collect_atoms(kf, &mut atoms);
    }
    if atoms.len() > 10 {
        return Tri::Unknown;
    }
    let mut any_model = false;
    let mut seen_true = false;
    let mut seen_false = false;
    let total = 1u32 << atoms.len();
    for mask in 0..total {
        if !known.iter().all(|f| eval_formula(f, &atoms, mask)) {
            continue;
        }
        let mut dom = base.clone();
        for (idx, atom) in atoms.iter().enumerate() {
            let truth = (mask >> idx) & 1 == 1;
            match atom {
                PredAtom::Null => {
                    if truth {
                        dom.add_eq(0);
                    } else {
                        dom.add_ne(0);
                    }
                }
                PredAtom::BitsCmp { op, value } => {
                    dom.add_cmp(if truth { *op } else { op.negate() }, *value);
                }
            }
        }
        if !dom.feasible() {
            continue;
        }
        any_model = true;
        if eval_formula(formula, &atoms, mask) {
            seen_true = true;
        } else {
            seen_false = true;
        }
    }
    if !any_model {
        return Tri::Unknown;
    }
    match (seen_true, seen_false) {
        (true, false) => Tri::True,
        (false, true) => Tri::False,
        _ => Tri::Unknown,
    }
}

fn consume_fact(
    fact: &str,
    cand: &str,
    base: &mut Domain,
    known: &mut Vec<PredFormula>,
    summaries: &BTreeMap<String, PredicateSummary>,
) {
    if fact == cand {
        base.add_ne(0);
        return;
    }
    if let Some(rest) = fact.strip_prefix("$cond:v:") {
        if let Some((name, pol)) = rest.rsplit_once(':')
            && name == cand
            && (pol == "T" || pol == "F")
        {
            if pol == "T" {
                base.add_ne(0);
            } else {
                base.add_eq(0);
            }
        }
        return;
    }
    if let Some(rest) = fact.strip_prefix("$cond:c:") {
        let parts: Vec<&str> = rest.split(':').collect();
        if parts.len() == 5
            && parts[0] == "v"
            && parts[1] == cand
            && parts[3].parse::<i128>().ok() == Some(0)
        {
            let op = match parts[2] {
                "eq" => Some(CmpOp::Eq),
                "ne" => Some(CmpOp::Ne),
                _ => None,
            };
            let is_zero = match (op, parts[4]) {
                (Some(CmpOp::Eq), "T") | (Some(CmpOp::Ne), "F") => Some(true),
                (Some(CmpOp::Eq), "F") | (Some(CmpOp::Ne), "T") => Some(false),
                _ => None,
            };
            if let Some(is_zero) = is_zero {
                if is_zero {
                    base.add_eq(0);
                } else {
                    base.add_ne(0);
                }
            }
        }
        return;
    }
    if let Some(rest) = fact.strip_prefix("$cond:p:") {
        let (body, positive) = if let Some(body) = rest.strip_suffix(":T") {
            (body, true)
        } else if let Some(body) = rest.strip_suffix(":F") {
            (body, false)
        } else {
            return;
        };
        let Some((fname, arg)) = body.split_once(':') else {
            return;
        };
        if arg.strip_prefix("v:") != Some(cand) {
            return;
        }
        if let Some(summary) = summaries.get(fname) {
            let formula = summary.formula.clone();
            known.push(if positive {
                formula
            } else {
                PredFormula::not(formula)
            });
        }
    }
}

fn collect_atoms(formula: &PredFormula, out: &mut Vec<PredAtom>) {
    match formula {
        PredFormula::Const(_) => {}
        PredFormula::Atom(atom) => {
            if !out.contains(atom) {
                out.push(*atom);
            }
        }
        PredFormula::Not(inner) => collect_atoms(inner, out),
        PredFormula::And(a, b) | PredFormula::Or(a, b) => {
            collect_atoms(a, out);
            collect_atoms(b, out);
        }
    }
}

fn eval_formula(formula: &PredFormula, atoms: &[PredAtom], mask: u32) -> bool {
    match formula {
        PredFormula::Const(v) => *v,
        PredFormula::Atom(atom) => atoms
            .iter()
            .position(|a| a == atom)
            .is_some_and(|idx| (mask >> idx) & 1 == 1),
        PredFormula::Not(inner) => !eval_formula(inner, atoms, mask),
        PredFormula::And(a, b) => eval_formula(a, atoms, mask) && eval_formula(b, atoms, mask),
        PredFormula::Or(a, b) => eval_formula(a, atoms, mask) || eval_formula(b, atoms, mask),
    }
}

#[derive(Clone)]
struct Domain {
    lo: u64,
    hi: u64,
    eq: Option<u64>,
    ne: BTreeSet<u64>,
    bad: bool,
}

impl Domain {
    fn new() -> Self {
        Self {
            lo: 0,
            hi: u64::MAX,
            eq: None,
            ne: BTreeSet::new(),
            bad: false,
        }
    }

    fn add_eq(&mut self, value: u64) {
        if self.eq.is_some_and(|prev| prev != value) {
            self.bad = true;
        }
        self.eq = Some(value);
    }

    fn add_ne(&mut self, value: u64) {
        if self.eq == Some(value) {
            self.bad = true;
        }
        self.ne.insert(value);
    }

    fn add_cmp(&mut self, op: CmpOp, value: u64) {
        match op {
            CmpOp::Eq => self.add_eq(value),
            CmpOp::Ne => self.add_ne(value),
            CmpOp::Lt => {
                if value == 0 {
                    self.bad = true;
                } else {
                    self.hi = self.hi.min(value - 1);
                }
            }
            CmpOp::Le => self.hi = self.hi.min(value),
            CmpOp::Gt => {
                if value == u64::MAX {
                    self.bad = true;
                } else {
                    self.lo = self.lo.max(value + 1);
                }
            }
            CmpOp::Ge => self.lo = self.lo.max(value),
        }
    }

    fn feasible(&self) -> bool {
        if self.bad || self.lo > self.hi {
            return false;
        }
        if let Some(value) = self.eq {
            return value >= self.lo && value <= self.hi && !self.ne.contains(&value);
        }
        if self.lo == self.hi {
            return !self.ne.contains(&self.lo);
        }
        true
    }
}
