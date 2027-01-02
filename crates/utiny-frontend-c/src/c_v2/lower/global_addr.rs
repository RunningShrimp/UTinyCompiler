//! Global constant address, pointer-offset, pointer-diff, and compound-literal lowering helpers.

use utiny_ir::ssa::{GlobalData, GlobalId, GlobalInit, Linkage, SsaTypeTable, SymbolRef};

use crate::c_v2::lower::{ModuleLowerer, concat_string_lits, unwrap_paren};
use crate::c_v2::span::CSpan;
use crate::c_v2::types::{CTypeKind, TypeId as CTypeId};
use crate::c_v2::{BinaryOp, Expr, ExprKind, Initializer, UnaryOp};

impl<'a> ModuleLowerer<'a> {
    pub(super) fn intern_compound_literal_global(&mut self, e: &Expr) -> Option<GlobalId> {
        let ExprKind::CompoundLiteral(_tn, init) = &e.kind else {
            return None;
        };
        let c_ty = self.checked.expr_type(e.expr_id);
        let ssa_ty = self.lower_value_type(c_ty);
        let align = self.c_alignof(c_ty);
        let is_const = self.checked.types.get(c_ty).is_const;
        let (eff_ty, ginit) = self.lower_global_init(c_ty, ssa_ty, init);
        let name = format!(".compound.{}", self.next_static_id);
        self.next_static_id += 1;
        let gid = self.mb.add_global(GlobalData {
            name,
            ty: eff_ty,
            linkage: Linkage::Internal,
            is_const,
            align,
            section: None,
            init: ginit,
            span: Some(self.unit.files.to_source_span(e.span)),
        });
        self.global_types.insert(gid, eff_ty);
        Some(gid)
    }

    pub(super) fn ptr_or_array_elem_ty(&self, ty: CTypeId) -> Option<(CTypeId, bool)> {
        match self.checked.types.get(ty).kind {
            CTypeKind::Ptr(elem) => Some((elem, false)),
            CTypeKind::Array { elem, .. } => Some((elem, true)),
            _ => None,
        }
    }

    pub(super) fn global_elem_stride(&self, elem_ty: CTypeId) -> u64 {
        if matches!(
            self.checked.types.get(elem_ty).kind,
            CTypeKind::Void | CTypeKind::Func { .. }
        ) {
            1
        } else {
            self.c_sizeof(elem_ty)
        }
    }

    pub(super) fn checked_offset_add(
        &mut self,
        base: i64,
        delta: i128,
        span: &CSpan,
    ) -> Result<i64, ()> {
        let total = i128::from(base).checked_add(delta);
        if let Some(off) = total.and_then(|v| i64::try_from(v).ok()) {
            Ok(off)
        } else {
            self.emit_global_init_error("global initializer byte offset overflows i64", span);
            Err(())
        }
    }

    pub(super) fn resolve_global_field_offset(
        &mut self,
        sym: SymbolRef,
        base_off: i64,
        rec_ty: CTypeId,
        field: &str,
        span: &CSpan,
    ) -> Result<(SymbolRef, i64), ()> {
        let Some(rid) = self.c_is_record(rec_ty) else {
            self.emit_global_init_error(
                format!(
                    "cannot resolve member `.{field}` on non-record type in global initializer"
                ),
                span,
            );
            return Err(());
        };
        let Some(found) = self.checked.types.lookup_field(rid, field) else {
            self.emit_global_init_error(
                format!("unknown field `.{field}` in global initializer"),
                span,
            );
            return Err(());
        };
        let off = self.checked_offset_add(base_off, i128::from(found.byte_offset), span)?;
        Ok((sym, off))
    }

    pub(super) fn resolve_global_addr(&mut self, e: &Expr) -> Result<(SymbolRef, i64), ()> {
        match &e.kind {
            ExprKind::Paren(inner) => self.resolve_global_addr(inner),
            ExprKind::CompoundLiteral(..) => {
                let Some(gid) = self.intern_compound_literal_global(e) else {
                    self.emit_global_init_error(
                        "failed to materialize compound literal in global initializer",
                        &e.span,
                    );
                    return Err(());
                };
                Ok((SymbolRef::Global(gid), 0))
            }
            ExprKind::Ident(_) => {
                if let Some(sym_ref) = self.resolve_expr_sym_ref(e) {
                    Ok((sym_ref, 0))
                } else {
                    self.emit_global_init_error(
                        "unresolved symbol in global address initializer",
                        &e.span,
                    );
                    Err(())
                }
            }
            ExprKind::Member(obj, field) => {
                let (sym, base_off) = self.resolve_global_addr(obj)?;
                let obj_ty = self.checked.expr_type(obj.expr_id);
                self.resolve_global_field_offset(sym, base_off, obj_ty, field, &e.span)
            }
            ExprKind::PtrMember(obj, field) => {
                let (sym, base_off) = self.resolve_global_ptr_offset(obj)?;
                let ptr_ty = self.checked.expr_type(obj.expr_id);
                let Some((elem_ty, _)) = self.ptr_or_array_elem_ty(ptr_ty) else {
                    self.emit_global_init_error(
                        format!("cannot resolve `->{field}` on non-pointer in global initializer"),
                        &e.span,
                    );
                    return Err(());
                };
                self.resolve_global_field_offset(sym, base_off, elem_ty, field, &e.span)
            }
            ExprKind::Index(obj, idx) => {
                let obj_ty = self.checked.expr_type(obj.expr_id);
                let idx_ty = self.checked.expr_type(idx.expr_id);
                let (base_expr, idx_expr, elem_ty, is_array) =
                    if let Some((elem, is_arr)) = self.ptr_or_array_elem_ty(obj_ty) {
                        (obj.as_ref(), idx.as_ref(), elem, is_arr)
                    } else if let Some((elem, is_arr)) = self.ptr_or_array_elem_ty(idx_ty) {
                        (idx.as_ref(), obj.as_ref(), elem, is_arr)
                    } else {
                        self.emit_global_init_error(
                            "subscript base is neither array nor pointer in global initializer",
                            &e.span,
                        );
                        return Err(());
                    };
                let (sym, base_off) = if is_array {
                    self.resolve_global_addr(base_expr)?
                } else {
                    self.resolve_global_ptr_offset(base_expr)?
                };
                let Some(idx_val) = self.eval_const_expr(idx_expr).and_then(|v| v.as_i128()) else {
                    self.emit_global_init_error(
                        "non-constant subscript index in global initializer",
                        &idx_expr.span,
                    );
                    return Err(());
                };
                let stride = self.global_elem_stride(elem_ty);
                if stride == 0 {
                    self.emit_global_init_error(
                        "cannot compute element stride for subscript in global initializer",
                        &e.span,
                    );
                    return Err(());
                }
                let Some(delta) = idx_val.checked_mul(i128::from(stride)) else {
                    self.emit_global_init_error(
                        "subscript byte offset overflows in global initializer",
                        &e.span,
                    );
                    return Err(());
                };
                let off = self.checked_offset_add(base_off, delta, &e.span)?;
                Ok((sym, off))
            }
            ExprKind::Unary(UnaryOp::Deref, ptr) => self.resolve_global_ptr_offset(ptr),
            _ => {
                self.emit_global_init_error(
                    "cannot statically compute address offset in global initializer",
                    &e.span,
                );
                Err(())
            }
        }
    }

    pub(super) fn try_resolve_global_addr(&mut self, e: &Expr) -> Option<(SymbolRef, i64)> {
        match &e.kind {
            ExprKind::Paren(inner) => self.try_resolve_global_addr(inner),
            ExprKind::Ident(_) => self.resolve_expr_sym_ref(e).map(|sym| (sym, 0)),
            ExprKind::Member(obj, field) => {
                let (sym, base_off) = self.try_resolve_global_addr(obj)?;
                let rid = self.c_is_record(self.checked.expr_type(obj.expr_id))?;
                let found = self.checked.types.lookup_field(rid, field)?;
                let off = i128::from(base_off)
                    .checked_add(i128::from(found.byte_offset))
                    .and_then(|v| i64::try_from(v).ok())?;
                Some((sym, off))
            }
            ExprKind::PtrMember(obj, field) => {
                let (sym, base_off) = self.try_resolve_global_sym_offset(obj)?;
                let (elem_ty, _) =
                    self.ptr_or_array_elem_ty(self.checked.expr_type(obj.expr_id))?;
                let rid = self.c_is_record(elem_ty)?;
                let found = self.checked.types.lookup_field(rid, field)?;
                let off = i128::from(base_off)
                    .checked_add(i128::from(found.byte_offset))
                    .and_then(|v| i64::try_from(v).ok())?;
                Some((sym, off))
            }
            ExprKind::Index(obj, idx) => {
                let obj_ty = self.checked.expr_type(obj.expr_id);
                let idx_ty = self.checked.expr_type(idx.expr_id);
                let (base_expr, idx_expr, elem_ty, is_array) =
                    if let Some((elem, is_arr)) = self.ptr_or_array_elem_ty(obj_ty) {
                        (obj.as_ref(), idx.as_ref(), elem, is_arr)
                    } else if let Some((elem, is_arr)) = self.ptr_or_array_elem_ty(idx_ty) {
                        (idx.as_ref(), obj.as_ref(), elem, is_arr)
                    } else {
                        return None;
                    };
                let (sym, base_off) = if is_array {
                    self.try_resolve_global_addr(base_expr)?
                } else {
                    self.try_resolve_global_sym_offset(base_expr)?
                };
                let idx_val = self.eval_const_expr(idx_expr).and_then(|v| v.as_i128())?;
                let stride = self.global_elem_stride(elem_ty);
                if stride == 0 {
                    return None;
                }
                let delta = idx_val.checked_mul(i128::from(stride))?;
                let off = i128::from(base_off)
                    .checked_add(delta)
                    .and_then(|v| i64::try_from(v).ok())?;
                Some((sym, off))
            }
            ExprKind::Unary(UnaryOp::Deref, ptr) => self.try_resolve_global_sym_offset(ptr),
            _ => None,
        }
    }

    pub(super) fn apply_const_addr_cast(&self, raw: u128, dst_c_ty: CTypeId) -> Option<u128> {
        match self.checked.types.get(dst_c_ty).kind {
            CTypeKind::Bool => Some(u128::from(raw != 0)),
            CTypeKind::Ptr(_) => {
                let ptr_bits = (u32::from(self.config.target.pointer_width) * 8).clamp(1, 128);
                let mask = if ptr_bits >= 128 {
                    u128::MAX
                } else {
                    (1u128 << ptr_bits) - 1
                };
                Some(raw & mask)
            }
            _ if self.checked.types.is_int(dst_c_ty) => {
                let bits = self.checked.types.int_bit_width(dst_c_ty);
                if bits == 0 {
                    return None;
                }
                if bits >= 128 {
                    return Some(raw);
                }
                let mask = (1u128 << bits) - 1;
                let masked = raw & mask;
                if self.checked.types.is_signed_int(dst_c_ty) {
                    let shift = 128 - bits;
                    Some(((masked << shift) as i128 >> shift) as u128)
                } else {
                    Some(masked)
                }
            }
            _ => None,
        }
    }

    pub(super) fn is_ptr_preserving_cast(&self, dst_c_ty: CTypeId) -> bool {
        matches!(self.checked.types.get(dst_c_ty).kind, CTypeKind::Ptr(_))
            || (self.checked.types.is_int(dst_c_ty)
                && !matches!(self.checked.types.get(dst_c_ty).kind, CTypeKind::Bool)
                && self.c_sizeof(dst_c_ty) == u64::from(self.config.target.pointer_width)
                && self.checked.types.int_bit_width(dst_c_ty)
                    == u32::from(self.config.target.pointer_width) * 8)
    }

    pub(super) fn unwrap_scalar_ptr_compound_literal<'x>(
        &self,
        e: &'x Expr,
    ) -> Option<Result<Option<&'x Expr>, ()>> {
        let ExprKind::CompoundLiteral(_, init) = &e.kind else {
            return None;
        };
        if !matches!(
            self.checked
                .types
                .get(self.checked.expr_type(e.expr_id))
                .kind,
            CTypeKind::Ptr(_)
        ) {
            return None;
        }
        let mut cur = init.as_ref();
        while let Initializer::List(items, _) = cur {
            match items.as_slice() {
                [] => return Some(Ok(None)),
                [only] if only.designators.is_empty() => cur = &only.init,
                _ => return Some(Err(())),
            }
        }
        match cur {
            Initializer::Expr(inner) => Some(Ok(Some(inner))),
            _ => Some(Err(())),
        }
    }

    pub(super) fn try_resolve_global_sym_offset(&mut self, e: &Expr) -> Option<(SymbolRef, i64)> {
        match &e.kind {
            ExprKind::Paren(inner) => self.try_resolve_global_sym_offset(inner),
            ExprKind::CompoundLiteral(..) => {
                if let Some(Ok(Some(inner))) = self.unwrap_scalar_ptr_compound_literal(e) {
                    return self.try_resolve_global_sym_offset(inner);
                }
                None
            }
            ExprKind::Cast(tn, inner) => {
                let dst_c_ty = self.checked.type_name_type(tn.type_name_id);
                if !self.is_ptr_preserving_cast(dst_c_ty) {
                    return None;
                }
                self.try_resolve_global_sym_offset(inner)
            }
            ExprKind::Str(parts) => {
                let (bytes, prefix) = concat_string_lits(parts);
                let gid = self.intern_string_literal(&bytes, prefix);
                Some((SymbolRef::Global(gid), 0))
            }
            ExprKind::Unary(UnaryOp::AddrOf, inner) => self.try_resolve_global_addr(inner),
            ExprKind::Ident(_) => {
                let ty = self.checked.expr_type(e.expr_id);
                if matches!(
                    self.checked.types.get(ty).kind,
                    CTypeKind::Array { .. } | CTypeKind::Func { .. }
                ) {
                    self.resolve_expr_sym_ref(e).map(|sym| (sym, 0))
                } else {
                    None
                }
            }
            ExprKind::Member(..) | ExprKind::PtrMember(..) | ExprKind::Index(..) => {
                let ty = self.checked.expr_type(e.expr_id);
                if matches!(self.checked.types.get(ty).kind, CTypeKind::Array { .. }) {
                    self.try_resolve_global_addr(e)
                } else {
                    None
                }
            }
            ExprKind::Binary(op @ (BinaryOp::Add | BinaryOp::Sub), lhs, rhs) => {
                let lhs_ty = self.checked.expr_type(lhs.expr_id);
                let rhs_ty = self.checked.expr_type(rhs.expr_id);
                // Case 1 & 2: pointer/array arithmetic scaled by element stride.
                let ptr_case = if let Some((elem, _)) = self.ptr_or_array_elem_ty(lhs_ty) {
                    Some((lhs.as_ref(), rhs.as_ref(), elem, *op == BinaryOp::Sub))
                } else if *op == BinaryOp::Add
                    && let Some((elem, _)) = self.ptr_or_array_elem_ty(rhs_ty)
                {
                    Some((rhs.as_ref(), lhs.as_ref(), elem, false))
                } else {
                    None
                };
                if let Some((ptr_expr, int_expr, elem_ty, is_sub)) = ptr_case {
                    let raw_idx = self.eval_const_expr(int_expr).and_then(|v| v.as_i128())?;
                    let (sym, base_off) = self.try_resolve_global_sym_offset(ptr_expr)?;
                    let signed_idx = if is_sub {
                        raw_idx.checked_neg()?
                    } else {
                        raw_idx
                    };
                    let stride = self.global_elem_stride(elem_ty);
                    if stride == 0 {
                        return None;
                    }
                    let delta = signed_idx.checked_mul(i128::from(stride))?;
                    let off = i128::from(base_off)
                        .checked_add(delta)
                        .and_then(|v| i64::try_from(v).ok())?;
                    return Some((sym, off));
                }
                // Case 3: byte-level integer arithmetic on a cast symbol address (stride = 1).
                if let Some(raw_rhs) = self.eval_const_expr(rhs).and_then(|v| v.as_i128())
                    && let Some((sym, base_off)) = self.try_resolve_global_sym_offset(lhs)
                {
                    let delta = if *op == BinaryOp::Sub {
                        raw_rhs.checked_neg()?
                    } else {
                        raw_rhs
                    };
                    let off = i128::from(base_off)
                        .checked_add(delta)
                        .and_then(|v| i64::try_from(v).ok())?;
                    return Some((sym, off));
                }
                if *op == BinaryOp::Add
                    && let Some(raw_lhs) = self.eval_const_expr(lhs).and_then(|v| v.as_i128())
                    && let Some((sym, base_off)) = self.try_resolve_global_sym_offset(rhs)
                {
                    let off = i128::from(base_off)
                        .checked_add(raw_lhs)
                        .and_then(|v| i64::try_from(v).ok())?;
                    return Some((sym, off));
                }
                None
            }
            _ => None,
        }
    }

    pub(super) fn resolve_global_ptr_offset(&mut self, e: &Expr) -> Result<(SymbolRef, i64), ()> {
        match &e.kind {
            ExprKind::Paren(inner) => self.resolve_global_ptr_offset(inner),
            ExprKind::Cast(tn, inner) => {
                let dst_c_ty = self.checked.type_name_type(tn.type_name_id);
                if !self.is_ptr_preserving_cast(dst_c_ty) {
                    self.emit_global_init_error(
                        "narrowing or non-pointer cast of address constant in global initializer",
                        &e.span,
                    );
                    return Err(());
                }
                self.resolve_global_ptr_offset(inner)
            }
            ExprKind::Str(parts) => {
                let (bytes, prefix) = concat_string_lits(parts);
                let gid = self.intern_string_literal(&bytes, prefix);
                Ok((SymbolRef::Global(gid), 0))
            }
            ExprKind::CompoundLiteral(..) => {
                if let Some(res) = self.unwrap_scalar_ptr_compound_literal(e) {
                    return match res {
                        Ok(Some(inner)) => self.resolve_global_ptr_offset(inner),
                        _ => {
                            self.emit_global_init_error(
                                "invalid scalar pointer compound literal in global initializer",
                                &e.span,
                            );
                            Err(())
                        }
                    };
                }
                let Some(gid) = self.intern_compound_literal_global(e) else {
                    self.emit_global_init_error(
                        "failed to materialize compound literal in global initializer",
                        &e.span,
                    );
                    return Err(());
                };
                Ok((SymbolRef::Global(gid), 0))
            }
            ExprKind::Unary(UnaryOp::AddrOf, inner) => self.resolve_global_addr(inner),
            ExprKind::Ident(_) => {
                let ty = self.checked.expr_type(e.expr_id);
                if !matches!(
                    self.checked.types.get(ty).kind,
                    CTypeKind::Array { .. } | CTypeKind::Func { .. }
                ) {
                    self.emit_global_init_error(
                        "non-constant pointer identifier in global initializer",
                        &e.span,
                    );
                    return Err(());
                }
                if let Some(sym_ref) = self.resolve_expr_sym_ref(e) {
                    Ok((sym_ref, 0))
                } else {
                    self.emit_global_init_error(
                        "unresolved symbol in global pointer initializer",
                        &e.span,
                    );
                    Err(())
                }
            }
            ExprKind::Member(..) | ExprKind::PtrMember(..) | ExprKind::Index(..) => {
                let ty = self.checked.expr_type(e.expr_id);
                if !matches!(self.checked.types.get(ty).kind, CTypeKind::Array { .. }) {
                    self.emit_global_init_error(
                        "non-constant member or subscript pointer in global initializer",
                        &e.span,
                    );
                    return Err(());
                }
                self.resolve_global_addr(e)
            }
            ExprKind::Binary(op @ (BinaryOp::Add | BinaryOp::Sub), lhs, rhs) => {
                let lhs_ty = self.checked.expr_type(lhs.expr_id);
                let rhs_ty = self.checked.expr_type(rhs.expr_id);
                let (ptr_expr, int_expr, elem_ty, is_sub) =
                    if let Some((elem, _)) = self.ptr_or_array_elem_ty(lhs_ty) {
                        (lhs.as_ref(), rhs.as_ref(), elem, *op == BinaryOp::Sub)
                    } else if *op == BinaryOp::Add
                        && let Some((elem, _)) = self.ptr_or_array_elem_ty(rhs_ty)
                    {
                        (rhs.as_ref(), lhs.as_ref(), elem, false)
                    } else {
                        if let Some((sym, off)) = self.try_resolve_global_sym_offset(e) {
                            return Ok((sym, off));
                        }
                        self.emit_global_init_error(
                            "unsupported pointer arithmetic in global initializer",
                            &e.span,
                        );
                        return Err(());
                    };
                let (sym, base_off) = self.resolve_global_ptr_offset(ptr_expr)?;
                let Some(raw_idx) = self.eval_const_expr(int_expr).and_then(|v| v.as_i128()) else {
                    self.emit_global_init_error(
                        "non-constant offset in global pointer initializer",
                        &int_expr.span,
                    );
                    return Err(());
                };
                let signed_idx = if is_sub {
                    raw_idx.checked_neg().ok_or_else(|| {
                        self.emit_global_init_error(
                            "pointer offset negation overflows in global initializer",
                            &e.span,
                        );
                    })?
                } else {
                    raw_idx
                };
                let stride = self.global_elem_stride(elem_ty);
                if stride == 0 {
                    self.emit_global_init_error(
                        "cannot compute element stride in global pointer arithmetic",
                        &e.span,
                    );
                    return Err(());
                }
                let Some(delta) = signed_idx.checked_mul(i128::from(stride)) else {
                    self.emit_global_init_error(
                        "pointer arithmetic byte offset overflows in global initializer",
                        &e.span,
                    );
                    return Err(());
                };
                let off = self.checked_offset_add(base_off, delta, &e.span)?;
                Ok((sym, off))
            }
            _ => {
                self.emit_global_init_error(
                    "cannot statically compute pointer offset in global initializer",
                    &e.span,
                );
                Err(())
            }
        }
    }

    pub(super) fn const_ptr_global_init(&self, raw: u128) -> GlobalInit {
        let ptr_bits = u32::from(self.config.target.pointer_width) * 8;
        let mask = if ptr_bits >= 128 {
            u128::MAX
        } else {
            (1u128 << ptr_bits) - 1
        };
        let masked = raw & mask;
        if masked == 0 {
            GlobalInit::ZeroInit
        } else {
            GlobalInit::Int {
                ty: SsaTypeTable::PTR,
                value: masked,
            }
        }
    }

    pub(super) fn try_eval_const_ptr_diff(&mut self, e: &Expr) -> Option<i128> {
        match &e.kind {
            ExprKind::Paren(inner) => self.try_eval_const_ptr_diff(inner),
            ExprKind::Cast(tn, inner) => {
                let dst = self.checked.type_name_type(tn.type_name_id);
                let v = self.try_eval_const_ptr_diff(inner)?;
                self.apply_const_addr_cast(v as u128, dst)
                    .map(|u| u as i128)
            }
            ExprKind::Binary(BinaryOp::Sub, lhs, rhs) => {
                let lhs_ty = self.checked.expr_type(lhs.expr_id);
                let rhs_ty = self.checked.expr_type(rhs.expr_id);
                let ptr_elem = self
                    .ptr_or_array_elem_ty(lhs_ty)
                    .filter(|_| self.ptr_or_array_elem_ty(rhs_ty).is_some());
                let stride = if let Some((elem, _)) = ptr_elem {
                    self.global_elem_stride(elem)
                } else {
                    1
                };
                if stride == 0 {
                    return None;
                }
                if let (Some((sl, ol)), Some((sr, or))) = (
                    self.try_resolve_global_sym_offset(lhs),
                    self.try_resolve_global_sym_offset(rhs),
                ) {
                    if sl == sr {
                        return (i128::from(ol) - i128::from(or)).checked_div(i128::from(stride));
                    }
                    return None;
                }
                if ptr_elem.is_some()
                    && let (Some(al), Some(ar)) = (
                        self.try_eval_const_addr_int(lhs),
                        self.try_eval_const_addr_int(rhs),
                    )
                {
                    let diff = i128::try_from(al)
                        .ok()?
                        .checked_sub(i128::try_from(ar).ok()?)?;
                    return diff.checked_div(i128::from(stride));
                }
                None
            }
            _ => None,
        }
    }

    pub(super) fn try_eval_const_lvalue_addr_int(&mut self, e: &Expr) -> Option<u128> {
        match &e.kind {
            ExprKind::Paren(inner) => self.try_eval_const_lvalue_addr_int(inner),
            ExprKind::Member(obj, field) => {
                let base = i128::try_from(self.try_eval_const_lvalue_addr_int(obj)?).ok()?;
                let obj_ty = self.checked.expr_type(obj.expr_id);
                let rid = self.c_is_record(obj_ty)?;
                let found = self.checked.types.lookup_field(rid, field)?;
                base.checked_add(i128::from(found.byte_offset))
                    .map(|v| v as u128)
            }
            ExprKind::PtrMember(obj, field) => {
                let base = i128::try_from(self.try_eval_const_addr_int(obj)?).ok()?;
                let ptr_ty = self.checked.expr_type(obj.expr_id);
                let (elem_ty, _) = self.ptr_or_array_elem_ty(ptr_ty)?;
                let rid = self.c_is_record(elem_ty)?;
                let found = self.checked.types.lookup_field(rid, field)?;
                base.checked_add(i128::from(found.byte_offset))
                    .map(|v| v as u128)
            }
            ExprKind::Index(obj, idx) => {
                let obj_ty = self.checked.expr_type(obj.expr_id);
                let idx_ty = self.checked.expr_type(idx.expr_id);
                let (base_expr, idx_expr, elem_ty, is_array) =
                    if let Some((elem, is_arr)) = self.ptr_or_array_elem_ty(obj_ty) {
                        (obj.as_ref(), idx.as_ref(), elem, is_arr)
                    } else if let Some((elem, is_arr)) = self.ptr_or_array_elem_ty(idx_ty) {
                        (idx.as_ref(), obj.as_ref(), elem, is_arr)
                    } else {
                        return None;
                    };
                let base_u = if is_array {
                    self.try_eval_const_lvalue_addr_int(base_expr)?
                } else {
                    self.try_eval_const_addr_int(base_expr)?
                };
                let base = i128::try_from(base_u).ok()?;
                let idx_val = self.eval_const_expr(idx_expr)?.as_i128()?;
                let stride = self.global_elem_stride(elem_ty);
                if stride == 0 {
                    return None;
                }
                let delta = idx_val.checked_mul(i128::from(stride))?;
                base.checked_add(delta).map(|v| v as u128)
            }
            ExprKind::Unary(UnaryOp::Deref, ptr) => self.try_eval_const_addr_int(ptr),
            _ => None,
        }
    }

    pub(super) fn try_eval_const_addr_int(&mut self, e: &Expr) -> Option<u128> {
        match &e.kind {
            ExprKind::Paren(inner) => self.try_eval_const_addr_int(inner),
            ExprKind::Cast(tn, inner) => {
                let dst = self.checked.type_name_type(tn.type_name_id);
                let raw = self.try_eval_const_addr_int(inner)?;
                self.apply_const_addr_cast(raw, dst)
            }
            ExprKind::Nullptr => Some(0),
            ExprKind::Int(lit) => Some(lit.value),
            ExprKind::Unary(UnaryOp::AddrOf, inner) => self.try_eval_const_lvalue_addr_int(inner),
            ExprKind::Member(..) | ExprKind::PtrMember(..) | ExprKind::Index(..) => {
                let ty = self.checked.expr_type(e.expr_id);
                if matches!(self.checked.types.get(ty).kind, CTypeKind::Array { .. }) {
                    self.try_eval_const_lvalue_addr_int(e)
                } else {
                    None
                }
            }
            ExprKind::Binary(op @ (BinaryOp::Add | BinaryOp::Sub), lhs, rhs) => {
                if let Some(cv) = self.eval_const_expr(e) {
                    return cv.as_u128();
                }
                let lhs_ty = self.checked.expr_type(lhs.expr_id);
                let rhs_ty = self.checked.expr_type(rhs.expr_id);
                let (ptr_e, int_e, elem_ty, is_sub) =
                    if let Some((elem, _)) = self.ptr_or_array_elem_ty(lhs_ty) {
                        (lhs.as_ref(), rhs.as_ref(), elem, *op == BinaryOp::Sub)
                    } else if *op == BinaryOp::Add
                        && let Some((elem, _)) = self.ptr_or_array_elem_ty(rhs_ty)
                    {
                        (rhs.as_ref(), lhs.as_ref(), elem, false)
                    } else {
                        return None;
                    };
                let base = i128::try_from(self.try_eval_const_addr_int(ptr_e)?).ok()?;
                let raw_idx = self.eval_const_expr(int_e)?.as_i128()?;
                let signed_idx = if is_sub {
                    raw_idx.checked_neg()?
                } else {
                    raw_idx
                };
                let stride = self.global_elem_stride(elem_ty);
                if stride == 0 {
                    return None;
                }
                let delta = signed_idx.checked_mul(i128::from(stride))?;
                base.checked_add(delta).map(|v| v as u128)
            }
            _ => self.eval_const_expr(e).and_then(|v| v.as_u128()),
        }
    }

    pub(super) fn lower_global_ptr_init(&mut self, e: &Expr) -> GlobalInit {
        match &e.kind {
            ExprKind::Paren(inner) => self.lower_global_ptr_init(inner),
            ExprKind::Cast(tn, inner) => {
                if let Some(raw) = self.try_eval_const_addr_int(e) {
                    return self.const_ptr_global_init(raw);
                }
                let dst_c_ty = self.checked.type_name_type(tn.type_name_id);
                if !self.is_ptr_preserving_cast(dst_c_ty) {
                    self.emit_global_init_error(
                        "narrowing or non-pointer cast of address constant in global initializer",
                        &e.span,
                    );
                    return GlobalInit::ZeroInit;
                }
                self.lower_global_ptr_init(inner)
            }
            ExprKind::Nullptr => GlobalInit::ZeroInit,
            ExprKind::Int(lit) => self.const_ptr_global_init(lit.value),
            ExprKind::Str(parts) => {
                let (bytes, prefix) = concat_string_lits(parts);
                let gid = self.intern_string_literal(&bytes, prefix);
                GlobalInit::SymbolAddr(SymbolRef::Global(gid))
            }
            ExprKind::CompoundLiteral(..) => {
                if let Some(res) = self.unwrap_scalar_ptr_compound_literal(e) {
                    return match res {
                        Ok(None) => GlobalInit::ZeroInit,
                        Ok(Some(inner)) => self.lower_global_ptr_init(inner),
                        Err(()) => {
                            self.emit_global_init_error(
                                "invalid scalar pointer compound literal in global initializer",
                                &e.span,
                            );
                            GlobalInit::ZeroInit
                        }
                    };
                }
                match self.intern_compound_literal_global(e) {
                    Some(gid) => GlobalInit::SymbolAddr(SymbolRef::Global(gid)),
                    None => {
                        self.emit_global_init_error(
                            "failed to materialize compound literal in global pointer initializer",
                            &e.span,
                        );
                        GlobalInit::ZeroInit
                    }
                }
            }
            ExprKind::Unary(UnaryOp::AddrOf, inner) => {
                if let Some(addr) = self.try_eval_const_lvalue_addr_int(inner) {
                    return self.const_ptr_global_init(addr);
                }
                match self.resolve_global_addr(inner) {
                    Ok((sym, offset)) => Self::symbol_addr_or_offset(sym, offset),
                    Err(()) => GlobalInit::ZeroInit,
                }
            }
            ExprKind::Ident(_) => {
                let ty = self.checked.expr_type(e.expr_id);
                if matches!(
                    self.checked.types.get(ty).kind,
                    CTypeKind::Array { .. } | CTypeKind::Func { .. }
                ) {
                    if let Some(sym_ref) = self.resolve_expr_sym_ref(e) {
                        return GlobalInit::SymbolAddr(sym_ref);
                    }
                } else if let Some(cv) = self.eval_const_expr(e)
                    && let Some(raw) = cv.as_u128()
                {
                    return self.const_ptr_global_init(raw);
                }
                self.emit_global_init_error(
                    "non-constant identifier in global pointer initializer",
                    &e.span,
                );
                GlobalInit::ZeroInit
            }
            ExprKind::Member(..) | ExprKind::PtrMember(..) | ExprKind::Index(..) => {
                let ty = self.checked.expr_type(e.expr_id);
                if !matches!(self.checked.types.get(ty).kind, CTypeKind::Array { .. }) {
                    self.emit_global_init_error(
                        "non-constant member or subscript pointer in global initializer",
                        &e.span,
                    );
                    return GlobalInit::ZeroInit;
                }
                if let Some(addr) = self.try_eval_const_lvalue_addr_int(e) {
                    return self.const_ptr_global_init(addr);
                }
                match self.resolve_global_addr(e) {
                    Ok((sym, offset)) => Self::symbol_addr_or_offset(sym, offset),
                    Err(()) => GlobalInit::ZeroInit,
                }
            }
            ExprKind::LabelAddr(name) => {
                if let Some(tag) = self
                    .active_label_tags
                    .as_ref()
                    .and_then(|tags| tags.get(name))
                    .copied()
                {
                    return self.const_ptr_global_init(u128::from(tag));
                }
                self.emit_global_init_error("non-constant global pointer initializer", &e.span);
                GlobalInit::ZeroInit
            }
            ExprKind::Binary(BinaryOp::Add | BinaryOp::Sub, _, _) => {
                if let Some(raw) = self.try_eval_const_addr_int(e) {
                    return self.const_ptr_global_init(raw);
                }
                match self.resolve_global_ptr_offset(e) {
                    Ok((sym, offset)) => Self::symbol_addr_or_offset(sym, offset),
                    Err(()) => GlobalInit::ZeroInit,
                }
            }
            _ => {
                if let Some(cv) = self.eval_const_expr(e)
                    && let Some(raw) = cv.as_u128()
                {
                    return self.const_ptr_global_init(raw);
                }
                self.emit_global_init_error("non-constant global pointer initializer", &e.span);
                GlobalInit::ZeroInit
            }
        }
    }

    pub(super) fn resolve_expr_sym_ref(&mut self, e: &Expr) -> Option<SymbolRef> {
        let inner = unwrap_paren(e);
        if let Some(sid) = self.checked.expr_symbol(inner.expr_id) {
            if let Some(&gid) = self.sym_globals.get(&sid) {
                return Some(SymbolRef::Global(gid));
            }
            if let Some(fid) = self.ensure_func_id_by_sym(sid) {
                return Some(SymbolRef::Func(fid));
            }
        }
        if let ExprKind::Ident(name) = &inner.kind {
            if let Some(&gid) = self.file_globals.get(name) {
                return Some(SymbolRef::Global(gid));
            }
            if let Some(fid) = self.ensure_func_id_by_name(name) {
                return Some(SymbolRef::Func(fid));
            }
        }
        None
    }
}
