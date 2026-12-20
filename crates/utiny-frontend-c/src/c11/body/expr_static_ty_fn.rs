//! Static type inference for `sizeof(...)` operands, `typeof(expr)` paths and lvalue classification,
//! split out of `eval_sizeof_expr.rs` to keep that dispatcher within budget.

use super::*;

mod builtin_call_ty;
mod generic_ty_fn;

/// Flexible array members live in `flex_member` instead of the field list;
/// their declared shape is the zero-length array type (C11 6.7.2.1p18), which
/// `sizeof(*(p)->member)` / `typeof(p->member)` must still see (W5-C: the
/// kernel struct_size/__must_be_array chains).
fn flex_field_array_ty(env: &C11TypeEnv, sid: usize, name: &str) -> Option<C11Type> {
    let (flex_name, fty, _) = env.structs[sid].flex_member.as_ref()?;
    if flex_name != name {
        return None;
    }
    Some(match fty {
        C11Type::Array(..) => fty.clone(),
        other => C11Type::Array(Box::new(other.clone()), 0),
    })
}

/// Type of member `fname` in a `struct`/`union`: a direct member (for a
/// `struct`, also its flexible array member), else a name injected by
/// anonymous struct/union members (C11 6.7.2.1p15; `sizeof(m.q)` with the
/// kernel's `struct msr`). A name promoted through more than one path
/// (the 6.7.2.1p17 violation, reported where the member is accessed) has
/// no single type.
fn member_static_ty(
    env: &C11TypeEnv,
    is_union: bool,
    agg_id: usize,
    fname: &str,
) -> Option<C11Type> {
    let direct = if is_union {
        env.unions[agg_id]
            .fields
            .iter()
            .find(|(n, _)| n.as_str() == fname)
            .map(|(_, t)| t.clone())
    } else {
        env.structs[agg_id]
            .fields
            .iter()
            .find(|f| f.name == fname)
            .map(|f| f.ty.clone())
            .or_else(|| flex_field_array_ty(env, agg_id, fname))
    };
    direct.or_else(|| {
        let mut paths = Vec::new();
        env.collect_member_paths(is_union, agg_id, fname, &mut paths);
        match paths.as_slice() {
            [path] => path.last().map(|(_, _, _, t)| t.clone()),
            _ => None,
        }
    })
}

/// The type of an expression value after the lvalue conversion (C11 6.3.2.1p2-p3):
/// an array decays to a pointer to its element; every other type is unchanged.
fn decayed(ty: C11Type) -> C11Type {
    match ty {
        C11Type::Array(elem, _) | C11Type::IncompleteArray(elem) => C11Type::Pointer {
            target: elem,
            quals: Qualifiers::default(),
        },
        other => other,
    }
}

fn is_pointer(ty: &C11Type) -> bool {
    matches!(ty, C11Type::Pointer { .. } | C11Type::FuncPtr { .. })
}

/// C11 6.5.15p6: `void *` wins over an object pointer; the result is an "appropriately qualified
/// version of void" — the union of both pointees' qualifiers (clang: `1 ? (const int *)p : (void *)4`
/// is `const void *`; the kernel to_cpumask shape). Any other mix is no result.
pub(super) fn ternary_pointer_result_ty(yes: &C11Type, no: &C11Type) -> Option<C11Type> {
    let parts = |ty: &C11Type| match ty {
        C11Type::Pointer { target, quals } => Some((**target == C11Type::Void, *quals)),
        _ => None,
    };
    let ((yv, yq), (nv, nq)) = (parts(yes)?, parts(no)?);
    if !yv && !nv {
        return None;
    }
    Some(C11Type::Pointer {
        target: Box::new(C11Type::Void),
        quals: crate::c11::c11_type::union_qualifiers(yq, nq),
    })
}

impl<'a> BodyLowerer<'a, '_, '_> {
    /// Compile-time type of an expression without lowering it.
    /// Locals (including file-scope names surfaced as function locals) are
    /// resolved through `find_local`; compound forms recurse structurally,
    /// with the result-type rules the lowering applies (integer promotions,
    /// usual arithmetic conversions, pointer arithmetic, C11 6.5.15). `None`
    /// for shapes whose type is not in the AST (statement expressions) or
    /// that name something unknown; W9-H3: `sizeof` reports those instead of
    /// guessing `int`.
    pub(super) fn expr_static_ty(&mut self, e: &Expr) -> Option<C11Type> {
        match e {
            Expr::Var(name, _) => self.name_static_ty(name),
            Expr::Field(obj, fname, _) => match self.expr_static_ty(obj)?.strip_aligned() {
                C11Type::Struct(sid) => member_static_ty(self.env, false, *sid, fname),
                C11Type::Union(uid) => member_static_ty(self.env, true, *uid, fname),
                _ => None,
            },
            Expr::Arrow(ptr, fname, _) => match self.expr_static_ty(ptr)? {
                C11Type::Pointer { target, .. } => match target.strip_aligned() {
                    C11Type::Struct(sid) => member_static_ty(self.env, false, *sid, fname),
                    C11Type::Union(uid) => member_static_ty(self.env, true, *uid, fname),
                    _ => None,
                },
                _ => None,
            },
            Expr::Deref(ptr, _) => match self.expr_static_ty(ptr)? {
                C11Type::Pointer { target, .. } => Some(*target),
                // `*arr`: the array decays first (W9-H3; `sizeof(*(items))`).
                C11Type::Array(elem, _) | C11Type::IncompleteArray(elem) => Some(*elem),
                _ => None,
            },
            Expr::Index(base, _, _) => match self.expr_static_ty(base)? {
                C11Type::Array(elem, _)
                | C11Type::IncompleteArray(elem)
                | C11Type::Pointer { target: elem, .. } => Some(*elem),
                _ => None,
            },
            // An explicit cast has a known result type without lowering the
            // operand (`((struct C *)p)->cap`, kernel typeof chains).
            Expr::Cast(ty, _, _) => Some(ty.clone()),
            // `&lvalue` yields a pointer to the statically known object type
            // (`(&boot_cpu_data)->x86_capability`, the boot_cpu_has macro
            // expansion), so `sizeof`/lvalue classification see the same
            // member-array type the value path decays from.
            Expr::AddrOf(inner, _) => {
                let ty = self.expr_static_ty(inner)?;
                Some(C11Type::Pointer {
                    target: Box::new(ty),
                    quals: Qualifiers::default(),
                })
            }
            // A call's result type is the callee's return type; an undeclared
            // callee has none instead of the historic `int` (W9-J7).
            Expr::Call(callee, args, _) => self.call_static_ty(callee, args),
            Expr::VaArg(_, ty, _) => Some(ty.clone()),
            // Literals carry their type; `nullptr` has pointer size.
            Expr::IntLit(ty, _, _) | Expr::FloatLit(ty, _, _, _) => Some(ty.clone()),
            Expr::BoolLit(..) => Some(C11Type::Bool),
            Expr::StringLit(bytes, _) => Some(C11Type::Array(
                Box::new(C11Type::Char),
                bytes.len() as u64 + 1,
            )),
            Expr::WideStringLit(units, _) => Some(C11Type::Array(
                Box::new(
                    self.env
                        .typedefs
                        .get("wchar_t")
                        .map(|b| b.ty.clone())
                        .unwrap_or(C11Type::UShort),
                ),
                units.len() as u64 + 1,
            )),
            Expr::Null(..) | Expr::Nullptr(..) => Some(C11Type::Pointer {
                target: Box::new(C11Type::Void),
                quals: Qualifiers::default(),
            }),
            Expr::SizeofType(..)
            | Expr::AlignofType(..)
            | Expr::SizeofValue(..)
            | Expr::AlignofValue(..) => Some(C11Type::ULong),
            Expr::CompoundLiteral(ty, _, _) => Some(ty.clone()),
            Expr::Unary(op, inner, _) => self.static_unary_ty(*op, inner),
            Expr::Binary(op, l, r, _) => self.static_binary_ty(*op, l, r),
            Expr::Ternary(_, then_e, else_e, _) => self.static_ternary_ty(then_e, else_e),
            Expr::CondOmitted(a, b, _) => self.static_cond_omitted_ty(a, b),
            Expr::Comma(_, r, _) => self.expr_static_ty(r),
            Expr::PostIncDec(inner, _, _) | Expr::Assign(inner, _, _, _) => {
                self.expr_static_ty(inner)
            }
            Expr::Generic { ctrl, assocs, .. } => self.static_generic_ty(ctrl, assocs),
            Expr::StatementExpression { body, .. } => self.stmt_expr_static_ty(body),
        }
    }

    /// Declared type of a name. A declarator inside its own initializer
    /// (C11 6.2.1p7) and a block-scope `extern` are mirrored in the current
    /// type scope before any local of that name is registered there, so for
    /// them the mirror shadows enclosing declarations; then the registered
    /// local; then a name only an enclosing type scope mirrors; then the
    /// constants.
    fn name_static_ty(&self, name: &str) -> Option<C11Type> {
        let mirrored = match (self.scopes.last(), self.env.local_type_scopes.last()) {
            (Some(locals), Some(types)) if !locals.contains_key(name) => types.get(name).cloned(),
            _ => None,
        };
        mirrored
            .or_else(|| self.find_local(name).map(|l| l.ty))
            .or_else(|| self.env.local_type(name))
            .or_else(|| {
                self.env
                    .enum_consts
                    .get(name)
                    .or_else(|| self.env.constexpr_vals.get(name))
                    .map(|(ty, _)| ty.clone())
            })
    }

    /// Unary operators: `!` yields `int`; `+`/`-`/`~` yield the promoted
    /// operand (C11 6.5.3.3); `__real__`/`__imag__` the complex component.
    fn static_unary_ty(&mut self, op: UnaryOp, inner: &Expr) -> Option<C11Type> {
        let ty = self.expr_static_ty(inner)?;
        match op {
            UnaryOp::Not => Some(C11Type::Int),
            UnaryOp::Real | UnaryOp::Imag => ty.complex_real_type(),
            UnaryOp::Plus | UnaryOp::Neg | UnaryOp::BitNot => {
                Some(decayed(ty).integer_promotion(self.env))
            }
        }
    }

    /// Binary operators, with the result types `lower_binary` produces:
    /// pointer ± integer is the pointer, pointer − pointer is `ptrdiff_t`,
    /// comparisons and the logical operators are `int`, shifts take the
    /// promoted left operand, the rest the usual arithmetic conversions.
    fn static_binary_ty(&mut self, op: BinOp, l: &Expr, r: &Expr) -> Option<C11Type> {
        let lt = decayed(self.expr_static_ty(l)?);
        let rt = decayed(self.expr_static_ty(r)?);
        match op {
            BinOp::Add if is_pointer(&lt) && rt.is_integer() => Some(lt),
            BinOp::Add if is_pointer(&rt) && lt.is_integer() => Some(rt),
            BinOp::Sub if is_pointer(&lt) && rt.is_integer() => Some(lt),
            BinOp::Sub if is_pointer(&lt) && is_pointer(&rt) => Some(C11Type::Long),
            BinOp::Eq
            | BinOp::Ne
            | BinOp::Lt
            | BinOp::Le
            | BinOp::Gt
            | BinOp::Ge
            | BinOp::And
            | BinOp::Or => Some(C11Type::Int),
            BinOp::Shl | BinOp::Shr => Some(lt.integer_promotion(self.env)),
            _ => Some(C11Type::usual_arith_conv(&lt, &rt, self.env)),
        }
    }

    /// C11 6.5.15p5-p8 in the order `lower_ternary_branches` applies it, the
    /// cases that decide a size: arithmetic operands take the usual
    /// arithmetic conversions; equal types are kept; a null pointer constant
    /// takes the other operand's pointer type; of two other pointers `void *`
    /// wins over an object pointer type; any other mix is not typed.
    fn static_ternary_ty(&mut self, then_e: &Expr, else_e: &Expr) -> Option<C11Type> {
        let t = decayed(self.expr_static_ty(then_e)?);
        let f = decayed(self.expr_static_ty(else_e)?);
        if t.is_arithmetic() && f.is_arithmetic() {
            return Some(C11Type::usual_arith_conv(&t, &f, self.env));
        }
        if t == f {
            return Some(t);
        }
        if is_pointer(&t) && self.is_null_ptr_const(else_e) {
            return Some(t);
        }
        if is_pointer(&f) && self.is_null_ptr_const(then_e) {
            return Some(f);
        }
        ternary_pointer_result_ty(&t, &f)
    }

    /// `a ?: b` has the type of the equivalent `a ? a : b` (clang probe p2
    /// 2026-12-18: `typeof(long ?: int)` is long); a pointer operand keeps
    /// its own type.
    fn static_cond_omitted_ty(&mut self, a: &Expr, b: &Expr) -> Option<C11Type> {
        match (self.expr_static_ty(a), self.expr_static_ty(b)) {
            (Some(x), Some(y)) if x.is_arithmetic() && y.is_arithmetic() => {
                Some(C11Type::usual_arith_conv(&x, &y, self.env))
            }
            (Some(x), _) => Some(x),
            (None, Some(y)) => Some(y),
            (None, None) => None,
        }
    }

    /// C11 6.3.2.3p3: the integer constant 0, `(void *)0`-style casts of it,
    /// and `nullptr`. `(void *)(c * 0)` with a non-constant `c` is none of
    /// them: `const_int_value` needs every operand constant.
    pub(in crate::c11::body) fn is_null_ptr_const(&self, e: &Expr) -> bool {
        match e {
            Expr::Null(..) | Expr::Nullptr(..) => true,
            Expr::Cast(ty, inner, _) => {
                (matches!(ty, C11Type::Pointer { .. })
                    || matches!(ty.strip_aligned(), C11Type::Bool))
                    && inner.const_int_value(self.env) == Some(0)
            }
            other => other.const_int_value(self.env) == Some(0),
        }
    }
}
