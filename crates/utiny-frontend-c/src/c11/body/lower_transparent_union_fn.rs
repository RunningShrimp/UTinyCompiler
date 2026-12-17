//! GNU `transparent_union` call-argument handling (W4-A).
//!
//! A parameter whose type is a union marked `transparent_union` (GCC
//! "attribute transparent_union", include/linux/mm.h:2265
//! release_pages_arg) accepts the union itself or an argument of any
//! member type, ignoring top-level qualifiers. A member-typed argument is
//! passed by value through `MakeUnion` (the IR-typed channel for building
//! a union from one member value); a member whose size differs from the
//! union gets a structured lowering diagnostic; anything else falls back
//! to the plain incompatible-type error shape (`E-TYPE-ASSIGN`).
//! Both hooks run inside `lower_expr_converted` so the const-0 and array
//! decay special cases keep working unchanged for every caller.

use super::*;

impl<'a> BodyLowerer<'a, '_, '_> {
    /// Entry hook: called before `lower_expr_converted` lowers the operand.
    /// Returns `Ok(true)` when the argument was handled in full (member
    /// value on the operand stack wrapped via `MakeUnion`).
    pub(super) fn lower_transparent_union_arg(
        &mut self,
        expr: &Expr,
        expected: &C11Type,
    ) -> C11Result<bool> {
        let Some(id) = transparent_union_id(expected) else {
            return Ok(false);
        };
        let Some(key) = self.expr_static_ty(expr).map(|aty| tu_match_key(&aty)) else {
            // Address-of and other forms have no static type; the exit hook
            // matches on the lowered type instead.
            return Ok(false);
        };
        if key == tu_match_key(expected) {
            // The union itself: the plain converted path is exact.
            return Ok(false);
        }
        let Some(fidx) = self.member_index(id, &key) else {
            // Known non-member: keep the plain converted path, whose
            // incompatible-type error the caller anchors.
            return Ok(false);
        };
        self.check_transparent_member_size(&expr.span(), id, fidx)?;
        self.lower_expr(expr)?;
        self.emit_transparent_wrap(id, fidx);
        Ok(true)
    }

    /// Exit hook: called after `lower_expr_converted` lowered the operand
    /// (for statically opaque expressions such as `&x`). Returns `Ok(true)`
    /// when the member value on the operand stack was wrapped via
    /// `MakeUnion`.
    pub(super) fn lower_transparent_union_wrap(
        &mut self,
        expr: &Expr,
        expected: &C11Type,
        aty: &C11Type,
    ) -> C11Result<bool> {
        let Some(id) = transparent_union_id(expected) else {
            return Ok(false);
        };
        if aty.is_poisoned() {
            return Ok(false);
        }
        let key = tu_match_key(aty);
        if key == tu_match_key(expected) {
            return Ok(false);
        }
        let Some(fidx) = self.member_index(id, &key) else {
            // Not a member: fall through to the plain conversion, which
            // reports the incompatible-type error shape.
            return Ok(false);
        };
        self.check_transparent_member_size(&expr.span(), id, fidx)?;
        self.emit_transparent_wrap(id, fidx);
        Ok(true)
    }

    /// Index of the union member whose type matches a transparent-union
    /// argument key, if any.
    fn member_index(&self, id: usize, key: &C11Type) -> Option<usize> {
        self.env.unions[id]
            .fields
            .iter()
            .position(|(_, fty)| tu_match_key(fty) == *key)
    }

    /// Structured lowering diagnostic for a member whose size differs from
    /// the union (GCC rejects such transparent union definitions outright;
    /// utiny keeps the definition and refuses the by-value argument).
    fn check_transparent_member_size(
        &self,
        span: &Range<usize>,
        id: usize,
        fidx: usize,
    ) -> C11Result<()> {
        let union_size = self.env.unions[id].size;
        let (field_name, field_ty) = self.env.unions[id].fields[fidx].clone();
        let member_size = self
            .env
            .size_and_align(&field_ty)
            .map(|(s, _)| s)
            .unwrap_or(union_size);
        if member_size != union_size {
            let mut err = c11_error(
                self.file,
                span.clone(),
                "E-C11-CALL-TYPE",
                "type_check",
                format!(
                    "transparent union parameter cannot take a by-value `{field_name}` argument: member size {member_size} differs from union size {union_size}"
                ),
            );
            err.expected = Some(Box::new(union_size.to_string().into()));
            err.actual = Some(Box::new(member_size.to_string().into()));
            return Err(err);
        }
        Ok(())
    }

    /// Wraps the member value on the operand stack into the union value the
    /// callee expects.
    fn emit_transparent_wrap(&mut self, id: usize, fidx: usize) {
        let union_ir = self.env.unions[id].ir_id;
        self.emit(InstructionV2::MakeUnion {
            ty: union_ir,
            field_idx: fidx,
        });
    }
}

/// `Some(id)` when `ty` strips to a union type (the caller checks the
/// `transparent` flag).
fn transparent_union_id(ty: &C11Type) -> Option<usize> {
    match ty.strip_aligned() {
        C11Type::Union(id) => Some(*id),
        _ => None,
    }
}

/// Type identity for transparent-union argument matching: strips `aligned`
/// wrappers and top-level pointer qualifiers (GCC: the argument's qualifiers
/// are ignored when matching a member type; pointee qualifiers stay part of
/// the identity).
fn tu_match_key(ty: &C11Type) -> C11Type {
    match ty.strip_aligned() {
        C11Type::Pointer { target, .. } => C11Type::Pointer {
            target: target.clone(),
            quals: Qualifiers::default(),
        },
        other => other.clone(),
    }
}
