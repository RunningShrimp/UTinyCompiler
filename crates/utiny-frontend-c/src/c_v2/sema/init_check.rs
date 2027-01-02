//! Initializer list checking (brace elision / designators) and assignment compatibility checks.

use utiny_frontend_kit::diag::type_error;

use crate::c_v2::sema::Sema;
use crate::c_v2::sema::const_eval::string_code_unit_count;
use crate::c_v2::span::CSpan;
use crate::c_v2::types::{CTypeArena, CTypeKind, TypeId};
use crate::c_v2::{Expr, ExprKind, Initializer};

impl<'a> Sema<'a> {
    pub(super) fn check_initializer(
        &mut self,
        target_ty: TypeId,
        init: &Initializer,
        span: &CSpan,
        name: &str,
    ) -> (TypeId, bool) {
        if !self.enter_depth(span) {
            return (target_ty, false);
        }
        let res = self.check_initializer_inner(target_ty, init, span, name);
        self.leave_depth();
        res
    }

    fn check_initializer_inner(
        &mut self,
        target_ty: TypeId,
        init: &Initializer,
        _span: &CSpan,
        _name: &str,
    ) -> (TypeId, bool) {
        match init {
            Initializer::Expr(expr) => {
                if let (CTypeKind::Array { elem, len: None }, ExprKind::Str(parts)) =
                    (self.types.get(target_ty).kind.clone(), &expr.kind)
                {
                    let total_units = string_code_unit_count(parts);
                    let ty = self.types.array_of(elem, Some(total_units + 1));
                    let _ = self.check_expr_raw(expr);
                    return (ty, true);
                }
                let rhs_ty = self.check_expr_decayed(expr);
                let ok = self.check_assignable(target_ty, rhs_ty, expr, &expr.span);
                if (self.types.is_int(rhs_ty) || self.types.is_float(rhs_ty))
                    && !self.const_values.contains_key(&(expr.expr_id as u32))
                {
                    if let Some((val, _)) = self.eval_const_inner(expr) {
                        self.const_values.insert(expr.expr_id as u32, val);
                    }
                }
                (target_ty, ok)
            }
            Initializer::List(items, _) => {
                // Handle `char s[] = { "hello" };` (braced string literal for incomplete array).
                if let CTypeKind::Array { elem, len: None } = self.types.get(target_ty).kind.clone()
                {
                    if items.len() == 1 && items[0].designators.is_empty() {
                        if let Initializer::Expr(expr) = &items[0].init {
                            if let ExprKind::Str(parts) = &expr.kind {
                                if self.types.is_int(elem) {
                                    let total_units = string_code_unit_count(parts);
                                    let ty = self.types.array_of(elem, Some(total_units + 1));
                                    let _ = self.check_expr_raw(expr);
                                    return (ty, true);
                                }
                            }
                        }
                    }
                }

                let mut max_idx = 0u64;
                let mut cur_idx = 0u64;
                let mut cur_field_idx = 0usize;
                let mut all_ok = true;
                let is_array = matches!(self.types.get(target_ty).kind, CTypeKind::Array { .. });
                let mut i = 0usize;

                while i < items.len() {
                    let item = &items[i];
                    let elem_ty = if !item.designators.is_empty() {
                        let mut active_ty = target_ty;
                        let mut designator_ok = true;
                        for (di, des) in item.designators.iter().enumerate() {
                            match des {
                                crate::c_v2::Designator::Index(idx_e, dspan) => {
                                    match self.eval_const_expr(idx_e) {
                                        Some(cv) => {
                                            if let Some(iv) = cv.as_i128() {
                                                if iv < 0 {
                                                    self.emit_type_error(
                                                        "array designator index must be non-negative",
                                                        *dspan,
                                                        "use a non-negative integer constant index",
                                                    );
                                                    designator_ok = false;
                                                    all_ok = false;
                                                } else {
                                                    let u = iv as u64;
                                                    if di == 0 {
                                                        cur_idx = u;
                                                    }
                                                }
                                            } else {
                                                designator_ok = false;
                                                all_ok = false;
                                            }
                                        }
                                        None => {
                                            designator_ok = false;
                                            all_ok = false;
                                        }
                                    }
                                    active_ty = match self.types.get(active_ty).kind.clone() {
                                        CTypeKind::Array { elem, .. } => elem,
                                        _ => CTypeArena::ERROR,
                                    };
                                }
                                crate::c_v2::Designator::IndexRange(lo_e, hi_e, dspan) => {
                                    let lo_v = self.eval_const_expr(lo_e).and_then(|v| v.as_i128());
                                    let hi_v = self.eval_const_expr(hi_e).and_then(|v| v.as_i128());
                                    match (lo_v, hi_v) {
                                        (Some(lo), Some(hi)) if lo >= 0 && hi >= lo => {
                                            if di == 0 {
                                                cur_idx = hi as u64;
                                            }
                                        }
                                        _ => {
                                            self.emit_type_error(
                                                "invalid array designator range",
                                                *dspan,
                                                "ensure range bounds are non-negative with lo <= hi",
                                            );
                                            designator_ok = false;
                                            all_ok = false;
                                        }
                                    }
                                    active_ty = match self.types.get(active_ty).kind.clone() {
                                        CTypeKind::Array { elem, .. } => elem,
                                        _ => CTypeArena::ERROR,
                                    };
                                }
                                crate::c_v2::Designator::Field(fname, dspan) => {
                                    if let CTypeKind::Record(rid) = self.types.get(active_ty).kind {
                                        if let Some(found) = self.types.lookup_field(rid, fname) {
                                            if di == 0 {
                                                if let Some(&top_idx) = found.path.first() {
                                                    cur_field_idx = top_idx;
                                                }
                                            }
                                            active_ty = found.ty;
                                        } else {
                                            if self.types.record(rid).complete {
                                                self.emit_type_error(
                                                    format!("record has no member named `{fname}`"),
                                                    *dspan,
                                                    "check the field name on the struct/union",
                                                );
                                            }
                                            active_ty = CTypeArena::ERROR;
                                            designator_ok = false;
                                            all_ok = false;
                                        }
                                    } else {
                                        self.emit_type_error(
                                            format!("field designator `.{fname}` used on non-record type"),
                                            *dspan,
                                            "use a field designator only on a struct or union",
                                        );
                                        active_ty = CTypeArena::ERROR;
                                        designator_ok = false;
                                        all_ok = false;
                                    }
                                }
                            }
                        }
                        if designator_ok {
                            active_ty
                        } else {
                            CTypeArena::ERROR
                        }
                    } else {
                        match self.types.get(target_ty).kind.clone() {
                            CTypeKind::Array { elem, .. } => elem,
                            CTypeKind::Record(rid) => {
                                let fields = self.types.record(rid).fields.clone();
                                if cur_field_idx < fields.len() {
                                    fields[cur_field_idx].ty
                                } else {
                                    CTypeArena::ERROR
                                }
                            }
                            _ => target_ty,
                        }
                    };

                    let mut advanced_slice = false;
                    match &item.init {
                        Initializer::Expr(e) => {
                            let elem_u = self.types.unqual(elem_ty);
                            let elem_is_agg = matches!(
                                self.types.get(elem_u).kind,
                                CTypeKind::Array { .. } | CTypeKind::Record(_)
                            );
                            if item.designators.is_empty() && elem_is_agg {
                                let start_i = i;
                                let ok =
                                    self.check_initializer_from_slice(elem_ty, items, &mut i, None);
                                all_ok &= ok;
                                if i == start_i {
                                    i += 1;
                                }
                                advanced_slice = true;
                            } else {
                                let rhs_ty = self.check_expr_decayed(e);
                                let elem_is_record =
                                    matches!(self.types.get(elem_ty).kind, CTypeKind::Record(_));
                                let rhs_is_record =
                                    matches!(self.types.get(rhs_ty).kind, CTypeKind::Record(_));
                                if elem_is_record && !rhs_is_record {
                                    let start_i = i;
                                    let ok = self.check_initializer_from_slice(
                                        elem_ty,
                                        items,
                                        &mut i,
                                        Some(rhs_ty),
                                    );
                                    all_ok &= ok;
                                    if i == start_i {
                                        i += 1;
                                    }
                                    advanced_slice = true;
                                } else if elem_is_record && rhs_is_record {
                                    let elem_rec = match self.types.get(elem_ty).kind {
                                        CTypeKind::Record(r) => Some(r),
                                        _ => None,
                                    };
                                    let rhs_rec = match self.types.get(rhs_ty).kind {
                                        CTypeKind::Record(r) => Some(r),
                                        _ => None,
                                    };
                                    if elem_rec == rhs_rec {
                                        if !self.check_assignable(elem_ty, rhs_ty, e, &e.span) {
                                            all_ok = false;
                                        }
                                    } else {
                                        let start_i = i;
                                        let ok = self.check_initializer_from_slice(
                                            elem_ty,
                                            items,
                                            &mut i,
                                            Some(rhs_ty),
                                        );
                                        all_ok &= ok;
                                        if i == start_i {
                                            i += 1;
                                        }
                                        advanced_slice = true;
                                    }
                                } else if !self.check_assignable(elem_ty, rhs_ty, e, &e.span) {
                                    all_ok = false;
                                }
                            }
                        }
                        Initializer::List(..) => {
                            let (_, ok) =
                                self.check_initializer(elem_ty, &item.init, &item.span, "");
                            all_ok &= ok;
                        }
                    }

                    if is_array {
                        if let CTypeKind::Array {
                            elem,
                            len: Some(arr_len),
                        } = self.types.get(target_ty).kind
                        {
                            let elem_u = self.types.unqual(elem);
                            let is_braced = matches!(item.init, Initializer::List(..));
                            let elem_is_agg = matches!(
                                self.types.get(elem_u).kind,
                                CTypeKind::Array { .. } | CTypeKind::Record(_)
                            );
                            if cur_idx >= arr_len && (is_braced || !elem_is_agg) {
                                self.diags.push_boxed(type_error(
                                    "E-TYPE-ARRAY-INIT",
                                    format!(
                                        "excess elements in array initializer (array length is {arr_len})"
                                    ),
                                    self.to_source_span(item.span),
                                    format!(
                                        "provide at most {arr_len} element(s) or omit the array bound"
                                    ),
                                ));
                                all_ok = false;
                            }
                        }
                        match cur_idx.checked_add(1) {
                            Some(next) => {
                                cur_idx = next;
                                max_idx = max_idx.max(next);
                            }
                            None => {
                                self.emit_type_error(
                                    "array designator index overflows addressable array size",
                                    item.span,
                                    "use a smaller array index constant",
                                );
                                max_idx = u64::MAX;
                                all_ok = false;
                            }
                        }
                    } else if let CTypeKind::Record(rid) = self.types.get(target_ty).kind {
                        if self.types.record(rid).kind == crate::c_v2::RecordKind::Struct {
                            cur_field_idx = cur_field_idx.saturating_add(1);
                        }
                    }
                    if !advanced_slice {
                        i += 1;
                    }
                }
                if let CTypeKind::Array { elem, len: None } = self.types.get(target_ty).kind.clone()
                {
                    (self.types.array_of(elem, Some(max_idx.max(1))), all_ok)
                } else {
                    (target_ty, all_ok)
                }
            }
        }
    }

    fn check_initializer_from_slice(
        &mut self,
        slot_ty: TypeId,
        items: &[crate::c_v2::InitItem],
        idx: &mut usize,
        prechecked_rhs: Option<TypeId>,
    ) -> bool {
        if *idx >= items.len() {
            return true;
        }
        let span = items[*idx].span;
        if !self.enter_depth(&span) {
            return false;
        }
        let ok = self.check_initializer_from_slice_inner(slot_ty, items, idx, prechecked_rhs);
        self.leave_depth();
        ok
    }

    fn check_initializer_from_slice_inner(
        &mut self,
        slot_ty: TypeId,
        items: &[crate::c_v2::InitItem],
        idx: &mut usize,
        prechecked_rhs: Option<TypeId>,
    ) -> bool {
        let slot_u = self.types.unqual(slot_ty);
        let item = &items[*idx];
        match &item.init {
            Initializer::List(..) => {
                let (_, ok) = self.check_initializer(slot_ty, &item.init, &item.span, "");
                *idx += 1;
                ok
            }
            Initializer::Expr(e) => {
                let kind = self.types.get(slot_u).kind.clone();
                match kind {
                    CTypeKind::Array { elem, len } => {
                        if let ExprKind::Str(_) = e.kind {
                            if self.types.is_int(elem) {
                                if prechecked_rhs.is_none() {
                                    let _ = self.check_expr_raw(e);
                                }
                                *idx += 1;
                                return true;
                            }
                        }
                        let n = len.unwrap_or(1) as usize;
                        if n == 0 {
                            if prechecked_rhs.is_none() {
                                let rhs_ty = self.check_expr_decayed(e);
                                if matches!(self.types.get(rhs_ty).kind, CTypeKind::Error) {
                                    return false;
                                }
                            }
                            return true;
                        }
                        let mut ok = true;
                        let mut first_rhs = prechecked_rhs;
                        for _ in 0..n {
                            if *idx >= items.len() || !items[*idx].designators.is_empty() {
                                break;
                            }
                            let before = *idx;
                            ok &= self.check_initializer_from_slice(
                                elem,
                                items,
                                idx,
                                first_rhs.take(),
                            );
                            if *idx == before {
                                break;
                            }
                        }
                        ok
                    }
                    CTypeKind::Record(rid) => {
                        let rhs_ty = prechecked_rhs.unwrap_or_else(|| self.check_expr_decayed(e));
                        let rhs_u = self.types.unqual(rhs_ty);
                        if matches!(self.types.get(rhs_u).kind, CTypeKind::Record(rr) if rr == rid)
                        {
                            let ok = self.check_assignable(slot_ty, rhs_ty, e, &e.span);
                            *idx += 1;
                            return ok;
                        }
                        let rec = self.types.record(rid).clone();
                        if rec.fields.is_empty() {
                            let ok = self.check_assignable(slot_ty, rhs_ty, e, &e.span);
                            *idx += 1;
                            return ok;
                        }
                        let mut ok = true;
                        let mut first_rhs = Some(rhs_ty);
                        for f in &rec.fields {
                            if *idx >= items.len() || !items[*idx].designators.is_empty() {
                                break;
                            }
                            let before = *idx;
                            let field_ok =
                                self.check_initializer_from_slice(f.ty, items, idx, first_rhs);
                            ok &= field_ok;
                            if *idx != before {
                                first_rhs = None;
                            } else if !field_ok {
                                break;
                            }
                            if rec.kind == crate::c_v2::RecordKind::Union {
                                break;
                            }
                        }
                        ok
                    }
                    _ => {
                        let rhs_ty = prechecked_rhs.unwrap_or_else(|| self.check_expr_decayed(e));
                        let ok = self.check_assignable(slot_ty, rhs_ty, e, &e.span);
                        *idx += 1;
                        ok
                    }
                }
            }
        }
    }

    pub(super) fn check_assignable(
        &mut self,
        lhs_ty: TypeId,
        rhs_ty: TypeId,
        rhs_expr: &Expr,
        span: &CSpan,
    ) -> bool {
        if matches!(self.types.get(lhs_ty).kind, CTypeKind::Error)
            || matches!(self.types.get(rhs_ty).kind, CTypeKind::Error)
        {
            return true;
        }
        if self.reject_opaque_builtin(lhs_ty, "assignment or return", span)
            || self.reject_opaque_builtin(rhs_ty, "assignment or return", span)
        {
            return false;
        }
        let lk = self.types.get(lhs_ty).kind.clone();
        let rk = self.types.get(rhs_ty).kind.clone();
        let mut inner_rhs = rhs_expr;
        while let ExprKind::Paren(e) = &inner_rhs.kind {
            inner_rhs = e;
        }
        if matches!(inner_rhs.kind, ExprKind::Nullptr)
            && !matches!(lk, CTypeKind::Ptr(_) | CTypeKind::Bool)
            && self.config.standard.is_c23()
        {
            self.emit_type_error(
                "cannot implicitly convert `nullptr` to non-pointer type",
                *span,
                "assign `nullptr` only to pointer types or `nullptr_t`",
            );
            return false;
        }
        match (&lk, &rk) {
            (CTypeKind::Ptr(lp), CTypeKind::Ptr(rp)) => {
                if !matches!(inner_rhs.kind, ExprKind::Str(_)) {
                    let l_ty = self.types.get(*lp);
                    let r_ty = self.types.get(*rp);
                    let discards_const = r_ty.is_const && !l_ty.is_const;
                    let discards_volatile = r_ty.is_volatile && !l_ty.is_volatile;
                    if discards_const || discards_volatile {
                        let qual = if discards_const && discards_volatile {
                            "const volatile"
                        } else if discards_const {
                            "const"
                        } else {
                            "volatile"
                        };
                        self.diags.push_boxed(type_error(
                            "E-TYPE-QUALIFIER-DISCARD",
                            format!(
                                "implicit pointer conversion discards `{qual}` qualifier from target type"
                            ),
                            self.to_source_span(*span),
                            format!("preserve `{qual}` on the destination pointer type or cast explicitly"),
                        ));
                        return false;
                    }
                }
                true
            }
            (CTypeKind::Record(la), CTypeKind::Record(rb)) => {
                if la == rb {
                    return true;
                }
                if self.types.is_transparent_union(*la) {
                    let fields = self.types.record(*la).fields.clone();
                    let rhs_u = self.types.unqual(rhs_ty);
                    if fields.iter().any(|f| {
                        let f_u = self.types.unqual(f.ty);
                        self.types.types_compatible(f_u, rhs_u)
                    }) {
                        return true;
                    }
                }
                self.emit_type_error(
                    "incompatible record types in assignment or initialization",
                    *span,
                    "assign values of the same struct/union type",
                );
                false
            }
            (CTypeKind::Record(la), _) => {
                if self.types.is_transparent_union(*la) {
                    let fields = self.types.record(*la).fields.clone();
                    if fields.iter().any(|f| {
                        self.types.is_ptr(f.ty) && self.types.is_ptr(rhs_ty)
                            || self.types.is_int(f.ty) && self.types.is_int(rhs_ty)
                            || self.is_null_ptr_const(rhs_expr)
                    }) {
                        return true;
                    }
                }
                self.emit_type_error(
                    "cannot assign scalar value to record type",
                    *span,
                    "use a value or compound initializer of the record type",
                );
                false
            }
            (_, CTypeKind::Record(_)) => {
                self.emit_type_error(
                    "cannot assign record value to scalar type",
                    *span,
                    "extract a scalar field from the struct/union",
                );
                false
            }
            _ => {
                let lhs_unqual = self.types.unqual(lhs_ty);
                if self.types.is_int(lhs_ty)
                    && !matches!(self.types.get(lhs_unqual).kind, CTypeKind::Bool)
                {
                    let lhs_bits = self.types.sizeof(lhs_ty).unwrap_or(0) * 8;
                    if self.types.is_float(rhs_ty) && self.eval_const_expr_quiet(rhs_expr).is_none()
                    {
                        self.emit_warning(
                            "W-C11-IMPLICIT-NARROWING",
                            "implicit conversion from floating-point to integer truncates fractional part",
                            *span,
                            "add an explicit cast if truncation is intended",
                        );
                    } else if self.types.is_int(rhs_ty)
                        && self.eval_const_expr_quiet(rhs_expr).is_none()
                    {
                        let rhs_bits = self.types.sizeof(rhs_ty).unwrap_or(0) * 8;
                        if rhs_bits > lhs_bits && lhs_bits > 0 {
                            self.emit_warning(
                                "W-C11-IMPLICIT-NARROWING",
                                format!(
                                    "implicit narrowing conversion from {rhs_bits}-bit integer to {lhs_bits}-bit integer"
                                ),
                                *span,
                                "add an explicit cast if truncation is intended",
                            );
                        }
                    }
                }
                true
            }
        }
    }

    // ========================================================================
    // Function definitions & statements
    // ========================================================================
}
