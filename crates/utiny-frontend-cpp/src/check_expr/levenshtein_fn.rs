use super::*;

pub(super) fn levenshtein(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    let mut cur = vec![0usize; b.len() + 1];
    for (i, ca) in a.iter().enumerate() {
        cur[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            cur[j + 1] = (prev[j] + usize::from(ca != cb))
                .min(prev[j + 1] + 1)
                .min(cur[j] + 1);
        }
        std::mem::swap(&mut prev, &mut cur);
    }
    prev[b.len()]
}

pub(super) fn common_type(a: &CppType, b: &CppType) -> CppType {
    if a == b {
        return a.clone();
    }
    if a.is_arithmetic() && b.is_arithmetic() {
        let fa = a.is_float();
        let fb = b.is_float();
        if fa || fb {
            return if *a == CppType::Double || *b == CppType::Double {
                CppType::Double
            } else {
                CppType::Float
            };
        }
        let (ra, rb) = (a.int_rank(), b.int_rank());
        if ra >= rb {
            return a.clone();
        }
        return b.clone();
    }
    a.clone()
}

// ============================================================================
// std:: free function recognition (move, swap, make_*, algorithms, string utils)
// ============================================================================

impl<'s, 'a> Ck<'s, 'a> {
    pub(crate) fn std_free_function(&mut self, name: &str, _span: &Span) -> Option<CheckedExpr> {
        // These are recognized in `call` by FuncRef name; here we only mark existence.
        let short = name.strip_prefix("std::").unwrap_or(name);
        let known = matches!(
            short,
            "move"
                | "forward"
                | "swap"
                | "make_pair"
                | "make_unique"
                | "make_shared"
                | "to_string"
                | "stoi"
                | "stod"
                | "sort"
                | "stable_sort"
                | "min"
                | "max"
                | "clamp"
                | "find"
                | "find_if"
                | "count"
                | "count_if"
                | "reverse"
                | "copy"
                | "fill"
                | "transform"
                | "accumulate"
                | "lower_bound"
                | "upper_bound"
                | "binary_search"
                | "sqrt"
                | "floor"
                | "ceil"
                | "fabs"
                | "abs"
                | "pow"
                | "fmod"
                | "sin"
                | "cos"
                | "tan"
                | "atan2"
                | "log"
                | "exp"
                | "round"
                | "trunc"
                | "isnan"
                | "isinf"
                | "back_inserter"
        );
        if known {
            Some(CheckedExpr {
                kind: CheckedExprKind::FuncRef(name.to_owned()),
                ty: CppType::Error,
                cat: ValueCat::PRValue,
                span: 0..0,
            })
        } else {
            None
        }
    }
}
