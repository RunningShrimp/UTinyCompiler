//! Type compatibility rules (C11 6.2.7) — moved here from
//! sync_c11_top_level_fn.rs (W5-B, 2026-12-18) to keep that file within
//! the 300-line module layout gate. The composite-type rule for arrays of
//! unknown size (typedef of `T[]` vs a completed definition) lives in
//! `c11_types_compatible` alongside the record/pointer/function rules.
use super::*;

pub(crate) fn c11_types_compatible(a: &C11Type, b: &C11Type, env: &C11TypeEnv) -> bool {
    let a = a.strip_aligned();
    let b = b.strip_aligned();
    if a == b || a.is_poisoned() || b.is_poisoned() {
        return true;
    }
    match (a, b) {
        (C11Type::Struct(id1), C11Type::Struct(id2)) => {
            let s1 = &env.structs[*id1];
            let s2 = &env.structs[*id2];
            s1.name == s2.name && s1.def_digest == s2.def_digest
        }
        (C11Type::Union(id1), C11Type::Union(id2)) => {
            let u1 = &env.unions[*id1];
            let u2 = &env.unions[*id2];
            u1.name == u2.name && u1.def_digest == u2.def_digest
        }
        (C11Type::Enum(id1), C11Type::Enum(id2)) => {
            let e1 = &env.enums[*id1];
            let e2 = &env.enums[*id2];
            e1.name == e2.name && e1.variants == e2.variants
        }
        (C11Type::Array(e1, l1), C11Type::Array(e2, l2)) => {
            l1 == l2 && c11_types_compatible(e1, e2, env)
        }
        // C11 6.2.7 composite type: an array of unknown size is compatible
        // with the completed array of the same element type (W5-B:
        // `extern a2 e;` + `int e[5] = ...`, and pointer targets
        // `a2 *p = &x;` where x is a completed `a2` object).
        (C11Type::IncompleteArray(e1), C11Type::Array(e2, _))
        | (C11Type::Array(e2, _), C11Type::IncompleteArray(e1)) => {
            c11_types_compatible(e1, e2, env)
        }
        (
            C11Type::Pointer {
                target: t1,
                quals: q1,
            },
            C11Type::Pointer {
                target: t2,
                quals: q2,
            },
        ) => {
            q1.is_const == q2.is_const
                && q1.is_volatile == q2.is_volatile
                && q1.is_restrict == q2.is_restrict
                && q1.is_atomic == q2.is_atomic
                && c11_types_compatible(t1, t2, env)
        }
        (
            C11Type::FuncPtr {
                params: p1,
                return_type: r1,
                is_variadic: v1,
            },
            C11Type::FuncPtr {
                params: p2,
                return_type: r2,
                is_variadic: v2,
            },
        ) => {
            v1 == v2
                && c11_types_compatible(r1, r2, env)
                && p1.len() == p2.len()
                && p1
                    .iter()
                    .zip(p2)
                    .all(|(x, y)| c11_types_compatible(x, y, env))
        }
        _ => false,
    }
}
