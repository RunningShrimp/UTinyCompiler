//! r18-K1: integer interval sets for condition-complement detection.

#[derive(Clone)]
pub(super) struct Interval {
    pub(super) lo: Option<i128>,
    pub(super) hi: Option<i128>,
}

impl Interval {
    fn intersects(&self, other: &Self) -> bool {
        let lo = max_low(self.lo, other.lo);
        let hi = min_high(self.hi, other.hi);
        match (lo, hi) {
            (Some(l), Some(h)) => l <= h,
            _ => true,
        }
    }
}

fn max_low(a: Option<i128>, b: Option<i128>) -> Option<i128> {
    match (a, b) {
        (None, x) | (x, None) => x,
        (Some(x), Some(y)) => Some(x.max(y)),
    }
}

fn min_high(a: Option<i128>, b: Option<i128>) -> Option<i128> {
    match (a, b) {
        (None, x) | (x, None) => x,
        (Some(x), Some(y)) => Some(x.min(y)),
    }
}

pub(super) fn zero_set() -> Vec<Interval> {
    vec![Interval {
        lo: Some(0),
        hi: Some(0),
    }]
}

pub(super) fn nonzero_set() -> Vec<Interval> {
    vec![
        Interval {
            lo: None,
            hi: Some(-1),
        },
        Interval {
            lo: Some(1),
            hi: None,
        },
    ]
}

pub(super) fn flip_op(op: &'static str) -> &'static str {
    match op {
        "eq" => "ne",
        "ne" => "eq",
        "lt" => "ge",
        "le" => "gt",
        "gt" => "le",
        "ge" => "lt",
        other => other,
    }
}

pub(super) fn op_intervals(op: &str, value: i128) -> Vec<Interval> {
    match op {
        "eq" => vec![Interval {
            lo: Some(value),
            hi: Some(value),
        }],
        "ne" => op_intervals("lt", value)
            .into_iter()
            .chain(op_intervals("gt", value))
            .collect(),
        "lt" => match value.checked_sub(1) {
            Some(hi) => vec![Interval {
                lo: None,
                hi: Some(hi),
            }],
            None => Vec::new(),
        },
        "le" => vec![Interval {
            lo: None,
            hi: Some(value),
        }],
        "gt" => match value.checked_add(1) {
            Some(lo) => vec![Interval {
                lo: Some(lo),
                hi: None,
            }],
            None => Vec::new(),
        },
        "ge" => vec![Interval {
            lo: Some(value),
            hi: None,
        }],
        _ => Vec::new(),
    }
}

/// True only when the two integer interval sets are exact complements: no
/// integer satisfies both, and every integer satisfies at least one. A mere
/// disjoint-but-gapped pair (`lt 4` / `ge 5`) is deliberately not treated as
/// a contradiction (r18-K1 card boundary rule), which is conservative.
pub(super) fn intervals_complement(a: &[Interval], b: &[Interval]) -> bool {
    if a.iter().any(|ia| b.iter().any(|ib| ia.intersects(ib))) {
        return false;
    }
    let mut all: Vec<Interval> = a.iter().chain(b.iter()).cloned().collect();
    all.sort_by(|x, y| match (x.lo, y.lo) {
        (None, None) => std::cmp::Ordering::Equal,
        (None, Some(_)) => std::cmp::Ordering::Less,
        (Some(_), None) => std::cmp::Ordering::Greater,
        (Some(p), Some(q)) => p.cmp(&q),
    });
    let mut merged: Vec<Interval> = Vec::new();
    for iv in all {
        if let Some(last) = merged.last_mut() {
            if last.hi.is_none() {
                continue;
            }
            let last_hi = last.hi.expect("checked above");
            let adjacent = match iv.lo {
                None => true,
                Some(lo) => {
                    last_hi == i128::MAX || last_hi.checked_add(1).is_some_and(|next| lo <= next)
                }
            };
            if adjacent {
                last.hi = match (last.hi, iv.hi) {
                    (_, None) => None,
                    (Some(h), Some(other)) => Some(h.max(other)),
                    (None, _) => None,
                };
                continue;
            }
        }
        merged.push(iv);
    }
    merged.len() == 1 && merged[0].lo.is_none() && merged[0].hi.is_none_or(|hi| hi == i128::MAX)
}
