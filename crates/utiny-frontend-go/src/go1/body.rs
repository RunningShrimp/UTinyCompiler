use utiny_frontends_common::DepthGuard;

use super::{
    ConstDef, ConstValue, Cursor, FunctionDecl, GenericTemplates, Go1Result, GoStructDef,
    GoStructField, GoType, GoTypeEnv, MethodSigInfo, Token, align_up, go1_error,
    instantiate_generic_type_struct_with_templates, is_identifier, parse_go_array_len,
};
use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use utiny_base::diagnostic::{Diagnostic, RelatedSpan, SourceSpan, find_similar_name};
use utiny_base::diagnostic_bag::DiagnosticBag;
use utiny_base::numerics::{BigInt, ExactFloat};
use utiny_base::source::digest_bytes;
use utiny_frontend_spi::facts::{AnalysisFacts, EntityKind};
use utiny_frontend_spi::profiles::GO1_PROFILE;
use utiny_ir::v2::inst::{
    BlockIrV2, CastMode, CompareOpV2, ComplexOp, FloatOp, FunctionIrV2, InstructionV2, IntOp,
    OverflowMode, SelectCaseOp, StdlibBuiltinOp, TerminatorV2,
};
use utiny_ir::v2::types::{ChanDir, NominalId, StructFieldDef, TypeId, TypeKind};

// --- capture_select_case_body ---
impl<'a> FnLowerer<'a, '_, '_, '_> {
    fn capture_select_case_body(&mut self) -> &'a [Token<'a>] {
        let start = self.cursor.tokens.as_slice();
        let mut depth = 0_usize;
        let mut consumed = 0_usize;
        while let Some(tok) = self.cursor.peek() {
            if depth == 0 && matches!(tok.text, "case" | "default" | "}") {
                break;
            }
            match tok.text {
                "{" => depth += 1,
                "}" => depth = depth.saturating_sub(1),
                _ => {}
            }
            self.cursor.tokens.next();
            consumed += 1;
        }
        &start[..consumed]
    }

    fn parse_inline_stmt_slice(&mut self, slice: &'a [Token<'a>]) -> Go1Result<()> {
        let file = self.cursor.file;
        let slen = self.cursor.source_len;
        let saved = std::mem::replace(&mut self.cursor, Cursor::new(slice, file, slen));
        let mut res = Ok(());
        while self.cursor.peek().is_some() {
            if self.cursor.consume(";") {
                continue;
            }
            if let Err(e) = self.parse_statement() {
                res = Err(e);
                break;
            }
            let _ = self.cursor.consume(";");
        }
        self.cursor = saved;
        res
    }

    fn parse_value_switch(&mut self, sw_tok: &Token<'a>) -> Go1Result<bool> {
        self.scopes.push(BTreeMap::new());
        self.local_consts.push(BTreeMap::new());
        let scrut_opt: Option<(usize, GoType)> =
            if self.cursor.peek().is_some_and(|t| t.text != "{") {
                let scrut = self.parse_expr(1)?;
                let scrut_ty = scrut.concrete_ty();
                let slot = self.new_local(&scrut_ty, scrut.span.clone())?;
                self.emit_expr(&scrut, &scrut_ty)?;
                self.emit(InstructionV2::StoreLocal(slot));
                Some((slot, scrut_ty))
            } else {
                None
            };
        self.cursor.expect("{")?;
        let mut has_default = false;
        let mut all_term = true;
        let mut join_ends: Vec<usize> = Vec::new();
        let mut pending_fallthrough_from: Option<usize> = None;

        while !self.cursor.consume("}") {
            if self.cursor.consume(";") {
                continue;
            }
            if self.cursor.consume("case") {
                let mut case_exprs = Vec::new();
                loop {
                    case_exprs.push(self.parse_expr(1)?);
                    if !self.cursor.consume(",") {
                        break;
                    }
                }
                self.cursor.expect(":")?;
                let case_span = case_exprs
                    .first()
                    .map(|e| e.span.clone())
                    .unwrap_or(sw_tok.span.clone());
                let body_blk = self.current_block.map(|_| self.new_block());
                if let (Some(ft_from), Some(b)) = (pending_fallthrough_from.take(), body_blk) {
                    self.blocks[ft_from].terminator = TerminatorV2::Jump { target: b };
                }
                let next_blk = self.current_block.map(|_| self.new_block());
                for (ci, ce) in case_exprs.iter().enumerate() {
                    let is_last = ci + 1 == case_exprs.len();
                    let miss_blk = if is_last {
                        next_blk
                    } else {
                        self.current_block.map(|_| self.new_block())
                    };
                    if let Some((scrut_slot, scrut_ty)) = &scrut_opt {
                        let scrut_ir = self.env.intern_ir(scrut_ty);
                        self.emit(InstructionV2::LoadLocal(*scrut_slot));
                        self.emit_expr(ce, scrut_ty)?;
                        self.emit(InstructionV2::CompareAt {
                            ty: scrut_ir,
                            op: CompareOpV2::Eq,
                            source: self.span(&case_span),
                        });
                    } else {
                        self.emit_expr(ce, &GoType::Bool)?;
                    }
                    if let (Some(b), Some(m)) = (body_blk, miss_blk) {
                        self.end_block(TerminatorV2::Branch {
                            if_true: b,
                            if_false: m,
                        });
                    }
                    self.current_block = miss_blk;
                }
                self.current_block = body_blk;
                self.scopes.push(BTreeMap::new());
                self.local_consts.push(BTreeMap::new());
                let mut case_term = false;
                let mut did_fallthrough = false;
                while self
                    .cursor
                    .peek()
                    .is_some_and(|t| !matches!(t.text, "case" | "default" | "}"))
                {
                    if self.cursor.consume(";") {
                        continue;
                    }
                    if self.cursor.consume("fallthrough") {
                        did_fallthrough = true;
                        let _ = self.cursor.consume(";");
                        break;
                    }
                    case_term = self.parse_statement()?;
                    let _ = self.cursor.consume(";");
                }
                self.scopes.pop();
                self.local_consts.pop();
                if did_fallthrough {
                    pending_fallthrough_from = self.current_block.take();
                } else {
                    all_term &= case_term;
                    if let Some(end_blk) = self.current_block.take() {
                        join_ends.push(end_blk);
                    }
                }
                self.current_block = next_blk;
            } else if self.cursor.consume("default") {
                self.cursor.expect(":")?;
                has_default = true;
                if let Some(ft_from) = pending_fallthrough_from.take() {
                    let def_blk = self.new_block();
                    if let Some(cur) = self.current_block.take() {
                        self.blocks[cur].terminator = TerminatorV2::Jump { target: def_blk };
                    }
                    self.blocks[ft_from].terminator = TerminatorV2::Jump { target: def_blk };
                    self.current_block = Some(def_blk);
                }
                self.scopes.push(BTreeMap::new());
                self.local_consts.push(BTreeMap::new());
                let mut def_term = false;
                while self
                    .cursor
                    .peek()
                    .is_some_and(|t| !matches!(t.text, "case" | "default" | "}"))
                {
                    if self.cursor.consume(";") {
                        continue;
                    }
                    def_term = self.parse_statement()?;
                    let _ = self.cursor.consume(";");
                }
                self.scopes.pop();
                self.local_consts.pop();
                all_term &= def_term;
                if let Some(end_blk) = self.current_block.take() {
                    join_ends.push(end_blk);
                }
            } else {
                return Err(self.cursor.error("expected 'case' or 'default' in switch"));
            }
        }
        if let Some(fall) = self.current_block.take() {
            join_ends.push(fall);
        }
        if !join_ends.is_empty() {
            let join = self.new_block();
            for b in join_ends {
                self.blocks[b].terminator = TerminatorV2::Jump { target: join };
            }
            self.current_block = Some(join);
        }
        self.scopes.pop();
        self.local_consts.pop();
        Ok(has_default && all_term)
    }
}

// --- check_assignable ---
impl<'a> FnLowerer<'a, '_, '_, '_> {
    fn check_assignable(
        &mut self,
        expr: &Expr,
        expected: &GoType,
        decl_span: Option<&Range<usize>>,
        code: &str,
    ) -> Go1Result<()> {
        if expected.is_poisoned() || expr.is_poisoned() {
            if expr.is_poisoned() {
                let (root_fp, recorded) = expr.poison_info();
                if !recorded {
                    self.record_suppressed(root_fp.as_deref());
                }
            }
            return Ok(());
        }
        let (constraint_id, explain_id) = match code {
            "E-TYPE-ARGUMENT" => ("type.argument.exact", "type.argument.exact"),
            "E-TYPE-RETURN" => ("type.return.exact", "type.return.exact"),
            _ => ("type.assign.exact", "type.assign.exact"),
        };
        if let Some(ref actual) = expr.ty {
            if actual == expected {
                return Ok(());
            }
            // Go Spec §Assignability: identical underlying types when at least one is an unnamed composite/function type
            let is_unnamed_type = |t: &GoType| {
                matches!(
                    t,
                    GoType::Func { .. }
                        | GoType::Slice(_)
                        | GoType::Array(..)
                        | GoType::Map(..)
                        | GoType::Chan(..)
                        | GoType::Pointer(_)
                )
            };
            if (matches!(expected, GoType::Named(_))
                && is_unnamed_type(actual)
                && self.env.underlying(expected) == actual)
                || (matches!(actual, GoType::Named(_))
                    && is_unnamed_type(expected)
                    && self.env.underlying(actual) == expected)
            {
                return Ok(());
            }
            // Bidirectional channel is assignable to directional channel with same element type
            if let (GoType::Chan(e1, ChanDir::Both), GoType::Chan(e2, _)) =
                (self.env.underlying(actual), self.env.underlying(expected))
            {
                if e1 == e2 {
                    return Ok(());
                }
            }
            // Interface assignability: concrete -> interface or interface -> super-interface
            if let GoType::Interface(dst_iid) = *self.env.underlying(expected) {
                if let GoType::Interface(src_iid) = *self.env.underlying(actual) {
                    let dst_methods = &self.env.interfaces[dst_iid].methods;
                    let src_methods = &self.env.interfaces[src_iid].methods;
                    for dm in dst_methods {
                        if !src_methods.iter().any(|sm| sm == dm) {
                            return Err(go1_error(
                                self.cursor.file,
                                expr.span.clone(),
                                "E-TYPE-INTERFACE-IMPL",
                                "type_check",
                                format!(
                                    "interface {} does not implement {} (missing method {})",
                                    self.env.display_name(actual),
                                    self.env.display_name(expected),
                                    dm.name
                                ),
                            ));
                        }
                    }
                    return Ok(());
                }
                let _ = self.env.check_interface_impl(
                    dst_iid,
                    actual,
                    self.cursor.file,
                    expr.span.clone(),
                )?;
                return Ok(());
            }
            let mut err = type_mismatch(
                self.cursor.file,
                expr.span.clone(),
                code,
                expected,
                actual,
                self.env,
                constraint_id,
                explain_id,
            );
            if let Some(ds) = decl_span {
                err.related.push(
                    RelatedSpan::new(self.cursor.file, ds.start, ds.end, "target declared here")
                        .with_kind("declaration"),
                );
            }
            return Err(err);
        }
        if let ExprKind::Const(ref val) = expr.kind {
            if matches!(val, ConstValue::Nil)
                && matches!(
                    self.env.underlying(expected),
                    GoType::Pointer(_)
                        | GoType::Slice(_)
                        | GoType::Map(_, _)
                        | GoType::Func { .. }
                        | GoType::Interface(_)
                        | GoType::Chan(_, _)
                )
            {
                return Ok(());
            }
            // Untyped constant assigned to empty interface `any` boxes its default concrete type
            if let GoType::Interface(dst_iid) = *self.env.underlying(expected) {
                if self.env.interfaces[dst_iid].methods.is_empty() {
                    let def_ty = val.default_go_type();
                    return validate_const_representable(
                        self.cursor.file,
                        &expr.span,
                        val,
                        &def_ty,
                        self.env,
                        code,
                    );
                }
            }
            return validate_const_representable(
                self.cursor.file,
                &expr.span,
                val,
                expected,
                self.env,
                code,
            );
        }
        Err(go1_error(
            self.cursor.file,
            expr.span.clone(),
            code,
            "type_check",
            "cannot assign multi-value expression to single target",
        ))
    }

    // ---- IR v2 Emission ----

    fn emit_unwrap_to_underlying(&mut self, ty: &GoType) -> GoType {
        let mut cur = ty.clone();
        while let GoType::Named(nid) = cur {
            let from_ir = self.env.named[nid].ir_id;
            let next = self.env.named[nid].underlying.clone();
            let to_ir = self.env.intern_ir(&next);
            self.emit(InstructionV2::UnwrapNamed {
                from: from_ir,
                to: to_ir,
            });
            cur = next;
        }
        cur
    }

    fn emit_wrap_from_underlying(&mut self, target: &GoType) {
        let mut chain = Vec::new();
        let mut cur = target.clone();
        while let GoType::Named(nid) = cur {
            let to_ir = self.env.named[nid].ir_id;
            let next = self.env.named[nid].underlying.clone();
            let from_ir = self.env.intern_ir(&next);
            chain.push((from_ir, to_ir));
            cur = next;
        }
        for (from_ir, to_ir) in chain.into_iter().rev() {
            self.emit(InstructionV2::WrapNamed {
                from: from_ir,
                to: to_ir,
            });
        }
    }
}

// --- check_binary ---
impl<'a> FnLowerer<'a, '_, '_, '_> {
    fn check_binary(
        &mut self,
        op: BinOp,
        op_span: Range<usize>,
        left: Expr,
        right: Expr,
    ) -> Go1Result<Expr> {
        let span = left.span.start..right.span.end;
        if left.is_poisoned() || right.is_poisoned() {
            let (lfp, lrec) = left.poison_info();
            let (rfp, rrec) = right.poison_info();
            let root_fp = lfp.or(rfp);
            if !(lrec || rrec) {
                self.record_suppressed(root_fp.as_deref());
            }
            return Ok(Expr::error_expr(span, root_fp, true));
        }
        if let (ExprKind::Const(lv), ExprKind::Const(rv)) = (&left.kind, &right.kind) {
            if left.ty.is_none() && right.ty.is_none() {
                let folded = fold_binary(op, lv, rv, self.cursor.file, &span)?;
                return Ok(Expr {
                    span,
                    ty: None,
                    multi: Vec::new(),
                    kind: ExprKind::Const(folded),
                });
            }
        }

        if matches!(op, BinOp::Shl | BinOp::Shr) {
            let lty = left.ty.clone().unwrap_or(GoType::Int);
            if !self.env.underlying(&lty).is_integer() {
                return Err(go1_error(
                    self.cursor.file,
                    left.span,
                    "E-TYPE-OPERATOR",
                    "type_check",
                    "shift left operand must be integer",
                ));
            }
            if left.ty.is_none() {
                self.check_assignable(&left, &lty, None, "E-TYPE-OPERATOR")?;
            }
            let rty = right.ty.clone().unwrap_or(GoType::Uint);
            if !self.env.underlying(&rty).is_integer() {
                return Err(go1_error(
                    self.cursor.file,
                    right.span,
                    "E-TYPE-OPERATOR",
                    "type_check",
                    "shift count must be integer",
                ));
            }
            if right.ty.is_none() {
                self.check_assignable(&right, &rty, None, "E-TYPE-OPERATOR")?;
            }
            return Ok(Expr {
                span,
                ty: Some(lty),
                multi: Vec::new(),
                kind: ExprKind::Binary {
                    op,
                    op_span,
                    left: Box::new(left),
                    right: Box::new(right),
                },
            });
        }

        // Reject Go pointer arithmetic explicitly with E-TYPE-PTR-ARITH
        if matches!(
            op,
            BinOp::Add
                | BinOp::Sub
                | BinOp::Mul
                | BinOp::Div
                | BinOp::Rem
                | BinOp::Lt
                | BinOp::Le
                | BinOp::Gt
                | BinOp::Ge
        ) && (left
            .ty
            .as_ref()
            .is_some_and(|t| matches!(self.env.underlying(t), GoType::Pointer(_)))
            || right
                .ty
                .as_ref()
                .is_some_and(|t| matches!(self.env.underlying(t), GoType::Pointer(_))))
        {
            return Err(go1_error(
                self.cursor.file,
                span,
                "E-TYPE-PTR-ARITH",
                "type_check",
                "Go does not allow pointer arithmetic or ordering comparisons",
            ));
        }

        let common = match (&left.ty, &right.ty) {
            (Some(lt), Some(rt)) => {
                if lt != rt {
                    return Err(type_mismatch(
                        self.cursor.file,
                        right.span,
                        "E-TYPE-OPERATOR",
                        lt,
                        rt,
                        self.env,
                        "go1/0.2.operator.exact-type",
                        "type.operator.exact",
                    ));
                }
                lt.clone()
            }
            (Some(lt), None) => {
                self.check_assignable(&right, lt, None, "E-TYPE-OPERATOR")?;
                lt.clone()
            }
            (None, Some(rt)) => {
                self.check_assignable(&left, rt, None, "E-TYPE-OPERATOR")?;
                rt.clone()
            }
            (None, None) => unreachable!(),
        };

        if matches!(op, BinOp::Div | BinOp::Rem)
            && matches!(&right.kind, ExprKind::Const(v) if is_const_zero(v))
        {
            return Err(go1_error(
                self.cursor.file,
                right.span,
                "E-CHECK-DIV-ZERO",
                "type_check",
                "division by constant zero",
            ));
        }

        let under = self.env.underlying(&common);
        let result_ty = match op {
            BinOp::And | BinOp::Or => {
                if *under != GoType::Bool {
                    return Err(type_mismatch(
                        self.cursor.file,
                        span,
                        "E-TYPE-OPERATOR",
                        &GoType::Bool,
                        &common,
                        self.env,
                        "go1/0.2.operator.bool",
                        "type.operator.bool",
                    ));
                }
                common.clone()
            }
            BinOp::Eq | BinOp::Ne => {
                let nil_ref_cmp = matches!(
                    under,
                    GoType::Slice(_) | GoType::Map(_, _) | GoType::Func { .. }
                ) && (matches!(left.kind, ExprKind::Const(ConstValue::Nil))
                    || matches!(right.kind, ExprKind::Const(ConstValue::Nil)));
                if !nil_ref_cmp && !self.env.is_comparable(&common) {
                    return Err(go1_error(
                        self.cursor.file,
                        span,
                        "E-TYPE-NOT-COMPARABLE",
                        "type_check",
                        format!("type {} is not comparable", self.env.display_name(&common)),
                    ));
                }
                GoType::Bool
            }
            BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => {
                if !(under.is_integer() || under.is_float() || *under == GoType::String) {
                    return Err(go1_error(
                        self.cursor.file,
                        span,
                        "E-TYPE-OPERATOR",
                        "type_check",
                        format!(
                            "ordering comparison not defined on {}",
                            self.env.display_name(&common)
                        ),
                    ));
                }
                GoType::Bool
            }
            BinOp::Add if *under == GoType::String => common.clone(),
            BinOp::Rem | BinOp::BitAnd | BinOp::BitOr | BinOp::BitXor | BinOp::BitClear => {
                if !under.is_integer() {
                    return Err(go1_error(
                        self.cursor.file,
                        span,
                        "E-TYPE-OPERATOR",
                        "type_check",
                        format!(
                            "operator requires integer operands, found {}",
                            self.env.display_name(&common)
                        ),
                    ));
                }
                common.clone()
            }
            BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div => {
                if !under.is_numeric() {
                    return Err(go1_error(
                        self.cursor.file,
                        span,
                        "E-TYPE-OPERATOR",
                        "type_check",
                        format!(
                            "arithmetic operator requires numeric operands, found {}",
                            self.env.display_name(&common)
                        ),
                    ));
                }
                common.clone()
            }
            BinOp::Shl | BinOp::Shr => unreachable!(),
        };

        Ok(Expr {
            span,
            ty: Some(result_ty),
            multi: Vec::new(),
            kind: ExprKind::Binary {
                op,
                op_span,
                left: Box::new(left),
                right: Box::new(right),
            },
        })
    }

    fn resolve_expr_type(&mut self, expr: &Expr, expected: Option<&GoType>) -> Go1Result<GoType> {
        let target = expected.cloned().unwrap_or_else(|| expr.concrete_ty());
        self.check_assignable(expr, &target, None, "E-TYPE-ASSIGN")?;
        Ok(target)
    }
}

// --- check_builtin_complex ---
impl<'a> FnLowerer<'a, '_, '_, '_> {
    fn check_builtin_complex(&mut self, r: Expr, i: Expr, span: Range<usize>) -> Go1Result<Expr> {
        if let (ExprKind::Const(rv), ExprKind::Const(iv)) = (&r.kind, &i.kind) {
            if r.ty.is_none() && i.ty.is_none() {
                let rf = rv.as_exact_float().ok_or_else(|| {
                    go1_error(
                        self.cursor.file,
                        r.span.clone(),
                        "E-TYPE-ARGUMENT",
                        "type_check",
                        "complex real part must be numeric",
                    )
                })?;
                let imf = iv.as_exact_float().ok_or_else(|| {
                    go1_error(
                        self.cursor.file,
                        i.span.clone(),
                        "E-TYPE-ARGUMENT",
                        "type_check",
                        "complex imag part must be numeric",
                    )
                })?;
                return Ok(Expr {
                    span,
                    ty: None,
                    multi: Vec::new(),
                    kind: ExprKind::Const(ConstValue::Complex(rf, imf)),
                });
            }
        }
        let comp_ty = match (&r.ty, &i.ty) {
            (Some(t1), Some(t2)) if t1 == t2 && t1.is_float() => t1.clone(),
            (Some(t), None) | (None, Some(t)) if t.is_float() => t.clone(),
            (None, None) => GoType::Float64,
            _ => {
                return Err(go1_error(
                    self.cursor.file,
                    span,
                    "E-TYPE-ARGUMENT",
                    "type_check",
                    "complex() requires matching float32 or float64 arguments",
                ));
            }
        };
        self.check_assignable(&r, &comp_ty, None, "E-TYPE-ARGUMENT")?;
        self.check_assignable(&i, &comp_ty, None, "E-TYPE-ARGUMENT")?;
        let out_ty = if comp_ty == GoType::Float32 {
            GoType::Complex64
        } else {
            GoType::Complex128
        };
        Ok(Expr {
            span,
            ty: Some(out_ty),
            multi: Vec::new(),
            kind: ExprKind::BuiltinComplex(Box::new(r), Box::new(i)),
        })
    }

    fn check_builtin_real_imag(
        &self,
        is_real: bool,
        arg: Expr,
        span: Range<usize>,
    ) -> Go1Result<Expr> {
        if let ExprKind::Const(ref v) = arg.kind {
            if arg.ty.is_none() {
                let (re, im) = v.as_exact_complex().ok_or_else(|| {
                    go1_error(
                        self.cursor.file,
                        arg.span.clone(),
                        "E-TYPE-ARGUMENT",
                        "type_check",
                        "real/imag requires complex argument",
                    )
                })?;
                return Ok(Expr {
                    span,
                    ty: None,
                    multi: Vec::new(),
                    kind: ExprKind::Const(ConstValue::Float(if is_real { re } else { im })),
                });
            }
        }
        let src_ty = arg.concrete_ty();
        let Some(out_ty) = self.env.underlying(&src_ty).complex_component() else {
            return Err(go1_error(
                self.cursor.file,
                arg.span,
                "E-TYPE-ARGUMENT",
                "type_check",
                format!(
                    "real/imag requires complex64 or complex128, found {}",
                    self.env.display_name(&src_ty)
                ),
            ));
        };
        Ok(Expr {
            span,
            ty: Some(out_ty),
            multi: Vec::new(),
            kind: if is_real {
                ExprKind::BuiltinReal(Box::new(arg))
            } else {
                ExprKind::BuiltinImag(Box::new(arg))
            },
        })
    }
}

// --- check_unused_scope ---
impl<'a> FnLowerer<'a, '_, '_, '_> {
    fn check_unused_scope(&mut self, scope: &BTreeMap<String, Local>) -> Go1Result<()> {
        if self.cursor.file.starts_with("__stdlib/") {
            return Ok(());
        }
        for (name, loc) in scope {
            if loc.is_param
                || loc.is_named_result
                || loc.ty.is_poisoned()
                || name == "_"
                || self.captured_in_closure.contains(name)
            {
                continue;
            }
            if loc.read_count == 0 {
                let mut err = go1_error(
                    self.cursor.file,
                    loc.declaration.clone(),
                    "E-GO1-UNUSED-LOCAL",
                    "type_check",
                    format!("declared and not used: `{name}`"),
                );
                err.anchor = Some(format!("fn:{}/unused_local:{name}", self.function));
                *err.help = vec![format!(
                    "remove `{name}` or assign it to `_ = {name}` if intentionally unused"
                )];
                if self.in_recovery_mode() {
                    self.push_diag(err);
                } else {
                    return Err(err);
                }
            }
        }
        Ok(())
    }

    fn pop_scope_checked(&mut self) -> Go1Result<()> {
        if let Some(popped) = self.scopes.pop() {
            self.check_unused_scope(&popped)?;
        }
        Ok(())
    }

    fn check_nil_deref(&mut self, inner: &Expr, deref_span: &Range<usize>) -> Go1Result<()> {
        let mut nil_decl: Option<Range<usize>> = None;
        let is_nil = match &inner.kind {
            ExprKind::Const(ConstValue::Nil) => true,
            ExprKind::Load(slot) | ExprKind::LoadCell { slot, .. } => {
                if let Some((_, loc)) = self.find_local_by_slot(*slot) {
                    if loc.definitely_nil && !loc.ty.is_poisoned() {
                        nil_decl = loc
                            .nil_assign_span
                            .clone()
                            .or(Some(loc.declaration.clone()));
                        true
                    } else {
                        false
                    }
                } else {
                    false
                }
            }
            _ => false,
        };
        if is_nil {
            let mut err = go1_error(
                self.cursor.file,
                deref_span.clone(),
                "E-CHECK-NULL-DEREF",
                "type_check",
                "dereference of nil pointer",
            );
            err.anchor = Some(format!(
                "fn:{}/nil_deref:{}",
                self.function, deref_span.start
            ));
            if let Some(sp) = nil_decl {
                err.related.push(
                    RelatedSpan::new(self.cursor.file, sp.start, sp.end, "pointer is `nil` here")
                        .with_kind("declaration"),
                );
            }
            if self.in_recovery_mode() {
                self.push_diag(err);
                return Ok(());
            }
            return Err(err);
        }
        Ok(())
    }

    fn attach_ident_typo_help(&self, name: &str, err: &mut Diagnostic) {
        let mut local_cands: Vec<(String, Range<usize>)> = Vec::new();
        for sc in self.scopes.iter().rev() {
            for (k, loc) in sc {
                if !loc.ty.is_poisoned() && k != "_" && !local_cands.iter().any(|(n, _)| n == k) {
                    local_cands.push((k.clone(), loc.declaration.clone()));
                }
            }
        }
        if let Some(best) = find_similar_name(name, local_cands.iter().map(|(n, _)| n.as_str())) {
            *err.help = vec![format!(
                "a local variable with a similar name exists: '{best}'"
            )];
            if let Some((_, decl)) = local_cands.iter().find(|(n, _)| n == best) {
                err.related.push(
                    RelatedSpan::new(
                        self.cursor.file,
                        decl.start,
                        decl.end,
                        format!("similarly named variable `{best}` declared here"),
                    )
                    .with_kind("declaration"),
                );
            }
            return;
        }
        let fn_cands: Vec<&str> = self
            .definitions
            .values()
            .filter(|d| d.receiver.is_none() && !d.canonical_name.starts_with("__utiny_"))
            .map(|d| d.name.text)
            .collect();
        if let Some(best) = find_similar_name(name, fn_cands.iter().copied()) {
            *err.help = vec![format!("a function with a similar name exists: '{best}'")];
            if let Some(def) = self.definitions.get(best) {
                err.related.push(
                    RelatedSpan::new(
                        def.file,
                        def.name.span.start,
                        def.name.span.end,
                        format!("similarly named function `{best}` declared here"),
                    )
                    .with_kind("declaration"),
                );
            }
        }
    }

    fn record_suppressed(&mut self, root_fp: Option<&str>) {
        if let Some(bag) = self.bag.as_deref_mut() {
            bag.record_suppressed_cascade(root_fp);
        }
    }

    fn poison_local_symbol(&mut self, name: &str, fp: &str) {
        if let Some(bag) = self.bag.as_deref_mut() {
            bag.poison_symbol(format!("local:{name}"), fp.to_owned());
        }
    }

    fn find_local_by_slot(&self, slot: usize) -> Option<(&str, &Local)> {
        for scope in self.scopes.iter().rev() {
            for (name, loc) in scope {
                if loc.slot == slot {
                    return Some((name.as_str(), loc));
                }
            }
        }
        None
    }

    fn enrich_assign_diagnostic(&self, diag: &mut Diagnostic, expr: &Expr, expected: &GoType) {
        let slot_opt = match &expr.kind {
            ExprKind::Load(s) | ExprKind::LoadCell { slot: s, .. } => Some(*s),
            _ => None,
        };
        if let Some(slot) = slot_opt {
            if let Some((vname, loc)) = self.find_local_by_slot(slot) {
                diag.related.push(
                    RelatedSpan::new(
                        self.cursor.file,
                        loc.declaration.start,
                        loc.declaration.end,
                        format!("variable '{vname}' declared here"),
                    )
                    .with_kind("declaration"),
                );
                if let Some(ref actual_ty) = expr.ty {
                    let src_u = self.env.underlying(actual_ty);
                    let tgt_u = self.env.underlying(expected);
                    let convertible = ((src_u.is_integer() || src_u.is_float())
                        && (tgt_u.is_integer() || tgt_u.is_float()))
                        || (src_u.is_complex() && tgt_u.is_complex());
                    if convertible {
                        let exp_name = self.env.display_name(expected);
                        *diag.help = vec![format!("convert explicitly with {exp_name}({vname})")];
                    }
                }
            }
        }
    }

    fn bind_poisoned_local(&mut self, name: &Token<'a>, root_fp: Option<String>) -> Go1Result<()> {
        let slot = self.next_slot;
        self.next_slot += 1;
        self.scopes.last_mut().expect("scope").insert(
            name.text.to_owned(),
            Local::poisoned(slot, name.span.clone(), root_fp),
        );
        Ok(())
    }

    fn recover_to_stmt_boundary(&mut self, prev_slice: &[Token<'a>]) -> bool {
        if self.recovery_steps == 0 {
            return false;
        }
        self.recovery_steps -= 1;
        let prev_len = prev_slice.len();
        let consumed = prev_len.saturating_sub(self.cursor.tokens.len());
        let mut brace_depth = 0usize;
        for tok in &prev_slice[..consumed] {
            match tok.text {
                "{" => brace_depth += 1,
                "}" => brace_depth = brace_depth.saturating_sub(1),
                _ => {}
            }
        }
        while let Some(tok) = self.cursor.peek() {
            match tok.text {
                "{" => {
                    brace_depth += 1;
                    self.cursor.tokens.next();
                }
                "}" => {
                    if brace_depth == 0 {
                        break;
                    }
                    brace_depth -= 1;
                    self.cursor.tokens.next();
                }
                ";" if brace_depth == 0 => {
                    self.cursor.tokens.next();
                    break;
                }
                _ => {
                    self.cursor.tokens.next();
                }
            }
        }
        // STRICT MONOTONIC PROGRESS REDLINE
        if self.cursor.tokens.len() >= prev_len && self.cursor.tokens.next().is_none() {
            return false;
        }
        self.cursor.peek().is_some()
    }
}

// --- collect_lvalue_steps ---
impl<'a> FnLowerer<'a, '_, '_, '_> {
    fn collect_lvalue_steps(
        &mut self,
        expr: &Expr,
        steps: &mut Vec<GoLvalueStep>,
    ) -> Go1Result<()> {
        match &expr.kind {
            ExprKind::Load(_) | ExprKind::LoadCell { .. } => Ok(()),
            ExprKind::Field { base, path } => {
                self.collect_lvalue_steps(base, steps)?;
                for &(sid, fidx) in path {
                    steps.push(GoLvalueStep::Field(sid, fidx));
                }
                Ok(())
            }
            ExprKind::Index {
                base,
                index,
                array_ty,
            } => {
                self.collect_lvalue_steps(base, steps)?;
                let idx_ty = index.ty.clone().unwrap_or(GoType::Int);
                self.emit_expr(index, &idx_ty)?;
                let idx_slot = self.new_local(&idx_ty, index.span.clone())?;
                self.emit(InstructionV2::StoreLocal(idx_slot));
                steps.push(GoLvalueStep::Index(
                    array_ty.clone(),
                    idx_slot,
                    index.span.clone(),
                ));
                Ok(())
            }
            _ => Err(go1_error(
                self.cursor.file,
                expr.span.clone(),
                "E-TYPE-ASSIGN",
                "type_check",
                "cannot assign to non-addressable expression",
            )),
        }
    }

    fn emit_named_or_zero_return(&mut self, span: &Range<usize>) {
        if self.named_results.len() == self.results.len() {
            let names = self.named_results.clone();
            for n in &names {
                if let Some(loc) = self.find_local(n) {
                    if loc.is_heap_cell {
                        let ptr_ty = GoType::Pointer(Box::new(loc.ty.clone()));
                        let ptr_ir = self.env.intern_ir(&ptr_ty);
                        self.emit(InstructionV2::LoadLocal(loc.slot));
                        self.emit(InstructionV2::LoadPtrAt {
                            ptr_ty: ptr_ir,
                            volatile: false,
                            atomic: false,
                            source: self.span(span),
                        });
                    } else {
                        self.emit(InstructionV2::LoadLocal(loc.slot));
                    }
                }
            }
        } else {
            for rty in self.results {
                let rir = self.env.intern_ir(rty);
                self.emit(InstructionV2::ZeroInit(rir));
            }
        }
        self.end_block(TerminatorV2::Return {
            count: self.results.len(),
        });
    }

    fn ensure_recover_block(&mut self, span: &Range<usize>) -> Option<usize> {
        if !self.emit_ir {
            return None;
        }
        if let Some(rb) = self.recover_block {
            return Some(rb);
        }
        let rb = self.new_block();
        let saved = self.current_block.replace(rb);
        self.emit_named_or_zero_return(span);
        self.current_block = saved;
        self.recover_block = Some(rb);
        Some(rb)
    }
}

// --- const_overflow_fn ---
fn const_overflow(
    file: &str,
    span: Range<usize>,
    target: &GoType,
    env: &GoTypeEnv,
) -> Box<Diagnostic> {
    let name = env.display_name(target);
    let mut diag = go1_error(
        file,
        span,
        "E-CHECK-CONST-OVERFLOW",
        "type_check",
        format!("constant cannot be represented as {name}"),
    );
    diag.expected = Some(Box::new(name.into()));
    diag.constraint_id = Some("go1/0.2.const.representable".to_owned());
    diag
}

// --- consume_type_with_generics ---
impl<'a> FnLowerer<'a, '_, '_, '_> {
    fn consume_type_with_generics(&mut self) -> Go1Result<Option<GoType>> {
        if let Some(tok) = self.cursor.peek() {
            if tok.text == "*" {
                let saved = self.cursor.clone();
                self.cursor.tokens.next();
                if let Some(inner) = self.consume_type_with_generics()? {
                    let ptr = GoType::Pointer(Box::new(inner));
                    self.env.intern_ir(&ptr);
                    return Ok(Some(ptr));
                }
                self.cursor = saved;
            }
            if tok.text == "["
                && self
                    .cursor
                    .tokens
                    .as_slice()
                    .get(1)
                    .is_some_and(|t| t.text == "]")
            {
                let saved = self.cursor.clone();
                self.cursor.tokens.next();
                self.cursor.tokens.next();
                if let Some(inner) = self.consume_type_with_generics()? {
                    let sl = GoType::Slice(Box::new(inner));
                    self.env.intern_ir(&sl);
                    return Ok(Some(sl));
                }
                self.cursor = saved;
            }
            if self.templates.types.contains_key(tok.text) {
                let name = tok.text;
                let sp = tok.span.clone();
                self.cursor.tokens.next();
                return Ok(Some(self.parse_generic_type_instantiation(name, sp)?));
            }
        }
        self.cursor.consume_type(self.env)
    }

    fn resolve_type_slice_with_generics(
        &mut self,
        toks: &'a [Token<'a>],
        file: &'a str,
    ) -> Go1Result<GoType> {
        let (is_variadic, actual_toks) = if toks.first().is_some_and(|t| t.text == "...") {
            (true, &toks[1..])
        } else {
            (false, toks)
        };
        let end = actual_toks.last().map_or(0, |t| t.span.end);
        let saved = std::mem::replace(&mut self.cursor, Cursor::new(actual_toks, file, end));
        let res = self
            .consume_type_with_generics()?
            .ok_or_else(|| self.cursor.error("expected Go type"));
        self.cursor = saved;
        let ty = res?;
        if is_variadic {
            let sl = GoType::Slice(Box::new(ty));
            self.env.intern_ir(&sl);
            Ok(sl)
        } else {
            Ok(ty)
        }
    }

    fn parse_generic_type_instantiation(
        &mut self,
        name: &str,
        span: Range<usize>,
    ) -> Go1Result<GoType> {
        self.cursor.expect("[")?;
        let mut type_args = Vec::new();
        while !self.cursor.consume("]") {
            type_args.push(
                self.consume_type_with_generics()?
                    .ok_or_else(|| self.cursor.error("expected Go type argument"))?,
            );
            if self.cursor.consume("]") {
                break;
            }
            self.cursor.expect(",")?;
        }
        self.instantiate_generic_type(name, &type_args, span)
    }

    fn instantiate_generic_type(
        &mut self,
        name: &str,
        type_args: &[GoType],
        span: Range<usize>,
    ) -> Go1Result<GoType> {
        let tpl = &self.templates.types[name];
        if type_args.len() != tpl.type_params.len() {
            return Err(go1_error(
                self.cursor.file,
                span,
                "E-TYPE-GENERIC-ARITY",
                "type_check",
                format!(
                    "generic type {name} expects {} type arguments, found {}",
                    tpl.type_params.len(),
                    type_args.len()
                ),
            ));
        }
        let mangled = format!(
            "{name}${}",
            type_args
                .iter()
                .map(|t| self.env.display_name(t))
                .collect::<Vec<_>>()
                .join("$")
        );
        if let Some(existing) = self.env.instantiated_types.get(&mangled).cloned() {
            return Ok(existing);
        }
        // Temporarily bind type parameter names into `env.by_name` BEFORE checking self-referential constraints
        let mut saved: Vec<(String, Option<GoType>)> = Vec::new();
        for (param, arg) in tpl.type_params.iter().zip(type_args) {
            let prev = self.env.by_name.insert(param.name.clone(), arg.clone());
            saved.push((param.name.clone(), prev));
        }
        let mut constraint_err = None;
        for (arg, param) in type_args.iter().zip(&tpl.type_params) {
            if let Err(e) = self.env.check_generic_constraint_with_templates(
                arg,
                &param.constraint,
                Some(self.templates),
                self.cursor.file,
                span.clone(),
            ) {
                constraint_err = Some(e);
                break;
            }
        }
        if let Some(err) = constraint_err {
            for (pname, prev) in saved {
                if let Some(p) = prev {
                    self.env.by_name.insert(pname, p);
                } else {
                    self.env.by_name.remove(&pname);
                }
            }
            return Err(err);
        }
        let concrete_res = instantiate_generic_type_struct_with_templates(
            &mangled,
            tpl,
            self.env,
            Some(self.templates),
        );
        for (pname, prev) in saved {
            if let Some(p) = prev {
                self.env.by_name.insert(pname, p);
            } else {
                self.env.by_name.remove(&pname);
            }
        }
        let concrete_ty = concrete_res?;
        self.env
            .instantiated_types
            .insert(mangled.clone(), concrete_ty.clone());

        // Two-pass instantiation of all generic methods attached to this generic type
        if let Some(methods) = self.templates.methods.get(name) {
            let mut prepared = Vec::with_capacity(methods.len());
            for mtpl in methods {
                let mut msaved: Vec<(String, Option<GoType>)> = Vec::new();
                for (pname, arg) in mtpl.recv_type_params.iter().zip(type_args) {
                    let prev = self.env.by_name.insert(pname.clone(), arg.clone());
                    msaved.push((pname.clone(), prev));
                }
                let recv_ty = if mtpl.recv_is_ptr {
                    GoType::Pointer(Box::new(concrete_ty.clone()))
                } else {
                    concrete_ty.clone()
                };
                self.env.intern_ir(&recv_ty);
                let mut explicit_params = Vec::new();
                let recv_tok = mtpl.recv_param_name.unwrap_or(mtpl.method_name);
                let mut full_param_toks = vec![(recv_tok, recv_ty.clone())];
                for (ptok, pty_toks) in &mtpl.param_specs {
                    let pty = self.resolve_type_slice_with_generics(pty_toks, mtpl.file)?;
                    explicit_params.push(pty.clone());
                    full_param_toks.push((*ptok, pty));
                }
                let mut res_tys = Vec::new();
                let mut res_names = Vec::new();
                for (rname, rtoks) in &mtpl.result_specs {
                    res_names.push(*rname);
                    res_tys.push(self.resolve_type_slice_with_generics(rtoks, mtpl.file)?);
                }
                let canon_name = if mtpl.recv_is_ptr {
                    format!("(*{mangled}).{}", mtpl.method_name.text)
                } else {
                    format!("{mangled}.{}", mtpl.method_name.text)
                };
                let fn_idx = if self.emit_ir {
                    self.env.reserve_extra_fn()
                } else {
                    0
                };
                self.env.methods.insert(
                    (mangled.clone(), mtpl.method_name.text.to_owned()),
                    MethodSigInfo {
                        canonical_name: canon_name.clone(),
                        is_ptr_recv: mtpl.recv_is_ptr,
                        recv_ty: recv_ty.clone(),
                        params: explicit_params,
                        results: res_tys.clone(),
                        fn_index: fn_idx,
                        variadic: mtpl.variadic,
                    },
                );
                for (pname, prev) in msaved {
                    if let Some(p) = prev {
                        self.env.by_name.insert(pname, p);
                    } else {
                        self.env.by_name.remove(&pname);
                    }
                }
                prepared.push((
                    mtpl,
                    canon_name,
                    fn_idx,
                    full_param_toks,
                    res_tys,
                    res_names,
                ));
            }
            for (mtpl, canon_name, fn_idx, full_param_toks, res_tys, res_names) in prepared {
                let mut msaved: Vec<(String, Option<GoType>)> = Vec::new();
                for (pname, arg) in mtpl.recv_type_params.iter().zip(type_args) {
                    let prev = self.env.by_name.insert(pname.clone(), arg.clone());
                    msaved.push((pname.clone(), prev));
                }
                let ir_opt = self.lower_instantiated_body(
                    mtpl.file,
                    &canon_name,
                    &full_param_toks,
                    &res_tys,
                    &res_names,
                    mtpl.body,
                )?;
                if let Some(ir) = ir_opt {
                    self.env.set_extra_fn(fn_idx, ir);
                }
                for (pname, prev) in msaved {
                    if let Some(p) = prev {
                        self.env.by_name.insert(pname, p);
                    } else {
                        self.env.by_name.remove(&pname);
                    }
                }
            }
        }
        Ok(concrete_ty)
    }
}

// --- emit_expr ---
impl<'a> FnLowerer<'a, '_, '_, '_> {
    fn emit_expr(&mut self, expr: &Expr, target_ty: &GoType) -> Go1Result<()> {
        if !self.emit_ir
            || self.current_block.is_none()
            || expr.is_poisoned()
            || target_ty.is_poisoned()
        {
            return Ok(());
        }
        // Directional channel narrowing: `chan T` -> `chan<- T` or `<-chan T`
        if let Some(ref actual_ty) = expr.ty {
            if actual_ty != target_ty {
                // Go Spec §Assignability: wrap/unwrap between named type and identical unnamed composite/function type
                let is_unnamed_type = |t: &GoType| {
                    matches!(
                        t,
                        GoType::Func { .. }
                            | GoType::Slice(_)
                            | GoType::Array(..)
                            | GoType::Map(..)
                            | GoType::Chan(..)
                            | GoType::Pointer(_)
                    )
                };
                if matches!(target_ty, GoType::Named(_))
                    && is_unnamed_type(actual_ty)
                    && self.env.underlying(target_ty) == actual_ty
                {
                    self.emit_expr(expr, actual_ty)?;
                    let from_ir = self.env.intern_ir(actual_ty);
                    let to_ir = self.env.intern_ir(target_ty);
                    self.emit(InstructionV2::WrapNamed {
                        from: from_ir,
                        to: to_ir,
                    });
                    return Ok(());
                }
                if matches!(actual_ty, GoType::Named(_))
                    && is_unnamed_type(target_ty)
                    && self.env.underlying(actual_ty) == target_ty
                {
                    self.emit_expr(expr, actual_ty)?;
                    self.emit_unwrap_to_underlying(actual_ty);
                    return Ok(());
                }
                if let (
                    GoType::Chan(e1, ChanDir::Both),
                    GoType::Chan(e2, ChanDir::SendOnly | ChanDir::RecvOnly),
                ) = (
                    self.env.underlying(actual_ty).clone(),
                    self.env.underlying(target_ty).clone(),
                ) {
                    if e1 == e2 {
                        self.emit_expr(expr, actual_ty)?;
                        let from_ir = self.env.intern_ir(actual_ty);
                        let to_ir = self.env.intern_ir(target_ty);
                        self.emit(InstructionV2::CastAt {
                            from: from_ir,
                            to: to_ir,
                            mode: CastMode::ChanToDir,
                            source: self.span(&expr.span),
                        });
                        return Ok(());
                    }
                }
            }
        }
        // Interface boxing / widening when target is an interface and expr is not `nil`
        if let GoType::Interface(dst_iid) = *self.env.underlying(target_ty) {
            if !matches!(expr.kind, ExprKind::Const(ConstValue::Nil)) {
                let actual_ty = expr.concrete_ty();
                if actual_ty != *target_ty {
                    let target_ir = self.env.intern_ir(target_ty);
                    let actual_ir = self.env.intern_ir(&actual_ty);
                    if matches!(self.env.underlying(&actual_ty), GoType::Interface(_)) {
                        self.emit_expr(expr, &actual_ty)?;
                        self.emit(InstructionV2::WidenInterface {
                            src_iface_ty: actual_ir,
                            dst_iface_ty: target_ir,
                        });
                    } else {
                        self.emit_expr(expr, &actual_ty)?;
                        let itable_idx = self.env.check_interface_impl(
                            dst_iid,
                            &actual_ty,
                            self.cursor.file,
                            expr.span.clone(),
                        )?;
                        self.emit(InstructionV2::MakeInterface {
                            iface_ty: target_ir,
                            concrete_ty: actual_ir,
                            itable_idx,
                        });
                    }
                    return Ok(());
                }
            }
        }
        match &expr.kind {
            ExprKind::Error { .. }
            | ExprKind::Const(_)
            | ExprKind::Load(_)
            | ExprKind::LoadCell { .. }
            | ExprKind::AddrOf(_)
            | ExprKind::Deref(_)
            | ExprKind::PtrField { .. }
            | ExprKind::Field { .. } => self.emit_place_expr(expr, target_ty),
            ExprKind::Index { .. }
            | ExprKind::SliceIndex { .. }
            | ExprKind::StringIndex { .. }
            | ExprKind::SliceSub { .. }
            | ExprKind::StringSub { .. }
            | ExprKind::MapIndex { .. } => self.emit_slice_expr(expr, target_ty),
            ExprKind::ArrayLit { .. }
            | ExprKind::SliceLit { .. }
            | ExprKind::StructLit { .. }
            | ExprKind::MapMake { .. }
            | ExprKind::MapLit { .. }
            | ExprKind::FuncValue { .. }
            | ExprKind::ClosureLit { .. } => self.emit_literal_expr(expr, target_ty),
            ExprKind::BuiltinNew(_)
            | ExprKind::BuiltinNewExpr { .. }
            | ExprKind::BuiltinRecover
            | ExprKind::GenericFuncRef(_)
            | ExprKind::BuiltinMakeSlice { .. }
            | ExprKind::BuiltinLen(_)
            | ExprKind::BuiltinCap(_)
            | ExprKind::BuiltinMinMax { .. }
            | ExprKind::StdlibIntrinsic { .. } => self.emit_builtin_expr(expr, target_ty),
            ExprKind::BuiltinAppend { .. } | ExprKind::BuiltinCopy { .. } => {
                self.emit_append_expr(expr, target_ty)
            }
            ExprKind::Call { .. }
            | ExprKind::CallIndirect { .. }
            | ExprKind::CallMethod { .. }
            | ExprKind::CallInterface { .. }
            | ExprKind::TypeAssert { .. }
            | ExprKind::CallDirectTyped { .. } => self.emit_call_expr(expr, target_ty),
            ExprKind::ChanMake { .. } | ExprKind::ChanRecv { .. } => {
                self.emit_chan_expr(expr, target_ty)
            }
            ExprKind::BuiltinComplex(..)
            | ExprKind::BuiltinReal(_)
            | ExprKind::BuiltinImag(_)
            | ExprKind::Convert { .. }
            | ExprKind::Unary { .. } => self.emit_unary_expr(expr, target_ty),
            ExprKind::Binary { .. } => self.emit_binary_expr(expr, target_ty),
        }
    }
}

// --- append ---
impl<'a> FnLowerer<'a, '_, '_, '_> {
    fn emit_append_expr(&mut self, expr: &Expr, _target_ty: &GoType) -> Go1Result<()> {
        match &expr.kind {
            ExprKind::BuiltinAppend {
                slice,
                elems,
                slice_ty,
                spread,
            } => {
                let GoType::Slice(elem_ty) = self.env.underlying(slice_ty).clone() else {
                    unreachable!()
                };
                self.emit_expr(slice, slice_ty)?;
                let sir = self.env.intern_ir(slice_ty);
                if *spread {
                    if let Some(src_expr) = elems.first() {
                        let sp = self.span(&src_expr.span);
                        let i64_id = self.env.table.i64_id();
                        let dst_slot = self.new_local(slice_ty, slice.span.clone())?;
                        self.emit(InstructionV2::StoreLocal(dst_slot));
                        let src_ty = src_expr.concrete_ty();
                        let is_str = *self.env.underlying(&src_ty) == GoType::String;
                        let src_slot = self.new_local(&src_ty, src_expr.span.clone())?;
                        self.emit_expr(src_expr, &src_ty)?;
                        self.emit(InstructionV2::StoreLocal(src_slot));
                        let len_slot = self.new_local(&GoType::Int, src_expr.span.clone())?;
                        self.emit(InstructionV2::LoadLocal(src_slot));
                        if is_str {
                            self.emit(InstructionV2::StringLen);
                        } else {
                            self.emit(InstructionV2::SliceLen(sir));
                        }
                        self.emit(InstructionV2::StoreLocal(len_slot));
                        let idx_slot = self.new_local(&GoType::Int, src_expr.span.clone())?;
                        self.emit(InstructionV2::ConstInt {
                            ty: i64_id,
                            bits: 0,
                        });
                        self.emit(InstructionV2::StoreLocal(idx_slot));
                        let head = self.current_block.map(|_| self.new_block());
                        let body_b = self.current_block.map(|_| self.new_block());
                        let done_b = self.current_block.map(|_| self.new_block());
                        self.jump_to(head);
                        self.current_block = head;
                        self.emit(InstructionV2::LoadLocal(idx_slot));
                        self.emit(InstructionV2::LoadLocal(len_slot));
                        self.emit(InstructionV2::CompareAt {
                            ty: i64_id,
                            op: CompareOpV2::Lt,
                            source: sp.clone(),
                        });
                        if let (Some(b), Some(d)) = (body_b, done_b) {
                            self.end_block(TerminatorV2::Branch {
                                if_true: b,
                                if_false: d,
                            });
                        }
                        self.current_block = body_b;
                        self.emit(InstructionV2::LoadLocal(dst_slot));
                        self.emit(InstructionV2::LoadLocal(src_slot));
                        self.emit(InstructionV2::LoadLocal(idx_slot));
                        if is_str {
                            self.emit(InstructionV2::StringIndexAt { source: sp.clone() });
                        } else {
                            self.emit(InstructionV2::SliceGetAt {
                                slice_ty: sir,
                                source: sp.clone(),
                            });
                        }
                        self.emit(InstructionV2::SliceAppendAt {
                            slice_ty: sir,
                            source: sp.clone(),
                        });
                        self.emit(InstructionV2::StoreLocal(dst_slot));
                        self.emit(InstructionV2::LoadLocal(idx_slot));
                        self.emit(InstructionV2::ConstInt {
                            ty: i64_id,
                            bits: 1,
                        });
                        self.emit(InstructionV2::IntOpAt {
                            ty: i64_id,
                            op: IntOp::Add,
                            overflow: OverflowMode::Wrapping,
                            source: sp,
                        });
                        self.emit(InstructionV2::StoreLocal(idx_slot));
                        self.jump_to(head);
                        self.current_block = done_b;
                        self.emit(InstructionV2::LoadLocal(dst_slot));
                    }
                    return Ok(());
                }
                for e in elems {
                    self.emit_expr(e, &elem_ty)?;
                    self.emit(InstructionV2::SliceAppendAt {
                        slice_ty: sir,
                        source: self.span(&e.span),
                    });
                }
                Ok(())
            }
            ExprKind::BuiltinCopy { dst, src, slice_ty } => {
                self.emit_expr(dst, slice_ty)?;
                self.emit_expr(src, slice_ty)?;
                let sir = self.env.intern_ir(slice_ty);
                self.emit(InstructionV2::SliceCopyAt {
                    slice_ty: sir,
                    source: self.span(&expr.span),
                });
                Ok(())
            }
            _ => unreachable!("this expression family is dispatched elsewhere"),
        }
    }
}

// --- binary ---
impl<'a> FnLowerer<'a, '_, '_, '_> {
    fn emit_binary_expr(&mut self, expr: &Expr, _target_ty: &GoType) -> Go1Result<()> {
        match &expr.kind {
            ExprKind::Binary {
                op: BinOp::And,
                left,
                right,
                ..
            } => self.emit_logical(left, right, false),
            ExprKind::Binary {
                op: BinOp::Or,
                left,
                right,
                ..
            } => self.emit_logical(left, right, true),
            ExprKind::Binary {
                op,
                op_span,
                left,
                right,
            } => {
                let (lty, rty) = if matches!(op, BinOp::Shl | BinOp::Shr) {
                    (
                        left.ty.clone().unwrap_or(GoType::Int),
                        right.ty.clone().unwrap_or(GoType::Uint),
                    )
                } else {
                    let common = left
                        .ty
                        .clone()
                        .or_else(|| right.ty.clone())
                        .unwrap_or_else(|| left.concrete_ty());
                    (common.clone(), common)
                };
                let src = self.span(op_span);
                let is_cmp = matches!(
                    op,
                    BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge
                );

                self.emit_expr(left, &lty)?;
                if right.can_branch() {
                    let lslot = self.new_local(&lty, left.span.clone())?;
                    self.emit(InstructionV2::StoreLocal(lslot));
                    self.emit_expr(right, &rty)?;
                    let rslot = self.new_local(&rty, right.span.clone())?;
                    self.emit(InstructionV2::StoreLocal(rslot));
                    self.emit(InstructionV2::LoadLocal(lslot));
                    if !is_cmp {
                        self.emit_unwrap_to_underlying(&lty);
                    }
                    self.emit(InstructionV2::LoadLocal(rslot));
                    if !is_cmp {
                        self.emit_unwrap_to_underlying(&rty);
                    }
                } else {
                    if !is_cmp {
                        self.emit_unwrap_to_underlying(&lty);
                    }
                    self.emit_expr(right, &rty)?;
                    if !is_cmp {
                        self.emit_unwrap_to_underlying(&rty);
                    }
                }

                if is_cmp {
                    let cmp = match op {
                        BinOp::Eq => CompareOpV2::Eq,
                        BinOp::Ne => CompareOpV2::Ne,
                        BinOp::Lt => CompareOpV2::Lt,
                        BinOp::Le => CompareOpV2::Le,
                        BinOp::Gt => CompareOpV2::Gt,
                        BinOp::Ge => CompareOpV2::Ge,
                        _ => unreachable!(),
                    };
                    let ir_ty = self.env.intern_ir(&lty);
                    self.emit(InstructionV2::CompareAt {
                        ty: ir_ty,
                        op: cmp,
                        source: src,
                    });
                    return Ok(());
                }

                let under_l = self.env.underlying(&lty).clone();
                let ir_ty = self.env.intern_ir(&under_l);
                if under_l == GoType::String && *op == BinOp::Add {
                    self.emit(InstructionV2::StringConcatAt { source: src });
                    self.emit_wrap_from_underlying(&lty);
                    return Ok(());
                }
                match op {
                    BinOp::BitClear => {
                        self.emit(InstructionV2::IntOpAt {
                            ty: ir_ty,
                            op: IntOp::BitNot,
                            overflow: OverflowMode::Wrapping,
                            source: src.clone(),
                        });
                        self.emit(InstructionV2::IntOpAt {
                            ty: ir_ty,
                            op: IntOp::BitAnd,
                            overflow: OverflowMode::Wrapping,
                            source: src,
                        });
                    }
                    _ if under_l.is_complex() => {
                        let cop = match op {
                            BinOp::Add => ComplexOp::Add,
                            BinOp::Sub => ComplexOp::Sub,
                            BinOp::Mul => ComplexOp::Mul,
                            BinOp::Div => ComplexOp::Div,
                            _ => unreachable!(),
                        };
                        self.emit(InstructionV2::ComplexOpAt {
                            ty: ir_ty,
                            op: cop,
                            source: src,
                        });
                    }
                    _ if under_l.is_float() => {
                        let fop = match op {
                            BinOp::Add => FloatOp::Add,
                            BinOp::Sub => FloatOp::Sub,
                            BinOp::Mul => FloatOp::Mul,
                            BinOp::Div => FloatOp::Div,
                            _ => unreachable!(),
                        };
                        self.emit(InstructionV2::FloatOpAt {
                            ty: ir_ty,
                            op: fop,
                            source: src,
                        });
                    }
                    _ => {
                        let iop = match op {
                            BinOp::Add => IntOp::Add,
                            BinOp::Sub => IntOp::Sub,
                            BinOp::Mul => IntOp::Mul,
                            BinOp::Div => IntOp::Div,
                            BinOp::Rem => IntOp::Rem,
                            BinOp::BitAnd => IntOp::BitAnd,
                            BinOp::BitOr => IntOp::BitOr,
                            BinOp::BitXor => IntOp::BitXor,
                            BinOp::Shl => IntOp::Shl,
                            BinOp::Shr => IntOp::Shr,
                            _ => unreachable!(),
                        };
                        self.emit(InstructionV2::IntOpAt {
                            ty: ir_ty,
                            op: iop,
                            overflow: OverflowMode::Wrapping,
                            source: src,
                        });
                    }
                }
                self.emit_wrap_from_underlying(&lty);
                Ok(())
            }
            _ => unreachable!("this expression family is dispatched elsewhere"),
        }
    }
}

// --- builtin ---
impl<'a> FnLowerer<'a, '_, '_, '_> {
    fn emit_builtin_expr(&mut self, expr: &Expr, target_ty: &GoType) -> Go1Result<()> {
        match &expr.kind {
            ExprKind::BuiltinNew(ty) => {
                let ptr_ty = GoType::Pointer(Box::new(ty.clone()));
                let ptr_ir = self.env.intern_ir(&ptr_ty);
                self.emit(InstructionV2::HeapAllocAt {
                    ptr_ty: ptr_ir,
                    count_on_stack: false,
                    source: self.span(&expr.span),
                });
                Ok(())
            }
            ExprKind::BuiltinNewExpr { elem_ty, init } => {
                let ptr_ty = GoType::Pointer(Box::new(elem_ty.clone()));
                let ptr_ir = self.env.intern_ir(&ptr_ty);
                let pslot = self.new_local(&ptr_ty, expr.span.clone())?;
                let sp = self.span(&expr.span);
                self.emit(InstructionV2::HeapAllocAt {
                    ptr_ty: ptr_ir,
                    count_on_stack: false,
                    source: sp.clone(),
                });
                self.emit(InstructionV2::StoreLocal(pslot));
                self.emit(InstructionV2::LoadLocal(pslot));
                self.emit_expr(init, elem_ty)?;
                self.emit(InstructionV2::StorePtrAt {
                    ptr_ty: ptr_ir,
                    volatile: false,
                    atomic: false,
                    source: sp,
                });
                self.emit(InstructionV2::LoadLocal(pslot));
                Ok(())
            }
            ExprKind::BuiltinRecover => {
                let any_ir = self.env.intern_ir(&GoType::Interface(0));
                self.emit(InstructionV2::Recover { any_ty: any_ir });
                Ok(())
            }
            ExprKind::GenericFuncRef(name) => Err(go1_error(
                self.cursor.file,
                expr.span.clone(),
                "E-TYPE-GENERIC-INFER",
                "type_check",
                format!("cannot use generic function {name:?} without instantiation"),
            )),
            ExprKind::BuiltinMakeSlice { slice_ty, len, cap } => {
                let lty = len.ty.clone().unwrap_or(GoType::Int);
                self.emit_expr(len, &lty)?;
                if let Some(c) = cap {
                    let cty = c.ty.clone().unwrap_or(GoType::Int);
                    self.emit_expr(c, &cty)?;
                }
                let sir = self.env.intern_ir(slice_ty);
                self.emit(InstructionV2::SliceMakeAt {
                    slice_ty: sir,
                    has_cap: cap.is_some(),
                    source: self.span(&expr.span),
                });
                Ok(())
            }
            ExprKind::BuiltinLen(arg) => {
                let aty = arg.concrete_ty();
                self.emit_expr(arg, &aty)?;
                let u = self.emit_unwrap_to_underlying(&aty);
                match u {
                    GoType::String => self.emit(InstructionV2::StringLen),
                    GoType::Slice(_) => {
                        let sir = self.env.intern_ir(&u);
                        self.emit(InstructionV2::SliceLen(sir));
                    }
                    GoType::Map(_, _) => {
                        let mir = self.env.intern_ir(&u);
                        self.emit(InstructionV2::MapLen(mir));
                    }
                    GoType::Chan(_, _) => {
                        let cir = self.env.intern_ir(&u);
                        self.emit(InstructionV2::ChanLen(cir));
                    }
                    _ => unreachable!(),
                }
                Ok(())
            }
            ExprKind::BuiltinCap(arg) => {
                let aty = arg.concrete_ty();
                self.emit_expr(arg, &aty)?;
                let u = self.emit_unwrap_to_underlying(&aty);
                match u {
                    GoType::Slice(_) => {
                        let sir = self.env.intern_ir(&u);
                        self.emit(InstructionV2::SliceCap(sir));
                    }
                    GoType::Chan(_, _) => {
                        let cir = self.env.intern_ir(&u);
                        self.emit(InstructionV2::ChanCap(cir));
                    }
                    _ => unreachable!(),
                }
                Ok(())
            }
            ExprKind::BuiltinMinMax { is_min, args } => {
                let best_slot = self.new_local(target_ty, expr.span.clone())?;
                let cand_slot = self.new_local(target_ty, expr.span.clone())?;
                self.emit_expr(&args[0], target_ty)?;
                self.emit(InstructionV2::StoreLocal(best_slot));
                let ir_ty = self.env.intern_ir(target_ty);
                let cmp_op = if *is_min {
                    CompareOpV2::Lt
                } else {
                    CompareOpV2::Gt
                };
                for arg in &args[1..] {
                    self.emit_expr(arg, target_ty)?;
                    self.emit(InstructionV2::StoreLocal(cand_slot));
                    self.emit(InstructionV2::LoadLocal(cand_slot));
                    self.emit(InstructionV2::LoadLocal(best_slot));
                    self.emit(InstructionV2::CompareAt {
                        ty: ir_ty,
                        op: cmp_op,
                        source: self.span(&expr.span),
                    });
                    let take_blk = self.new_block();
                    let next_blk = self.new_block();
                    self.end_block(TerminatorV2::Branch {
                        if_true: take_blk,
                        if_false: next_blk,
                    });
                    self.current_block = Some(take_blk);
                    self.emit(InstructionV2::LoadLocal(cand_slot));
                    self.emit(InstructionV2::StoreLocal(best_slot));
                    self.end_block(TerminatorV2::Jump { target: next_blk });
                    self.current_block = Some(next_blk);
                }
                self.emit(InstructionV2::LoadLocal(best_slot));
                Ok(())
            }
            ExprKind::StdlibIntrinsic {
                op,
                param_tys,
                args,
            } => {
                for (arg, pty) in args.iter().zip(param_tys) {
                    self.emit_expr(arg, pty)?;
                }
                self.emit(InstructionV2::BuiltinAt {
                    op: *op,
                    aux_ty: None,
                    source: self.span(&expr.span),
                });
                Ok(())
            }
            _ => unreachable!("this expression family is dispatched elsewhere"),
        }
    }
}

// --- call ---
impl<'a> FnLowerer<'a, '_, '_, '_> {
    fn emit_call_expr(&mut self, expr: &Expr, _target_ty: &GoType) -> Go1Result<()> {
        match &expr.kind {
            ExprKind::CallIndirect {
                callee,
                func_ty,
                args,
            } => {
                let under = self.env.underlying(func_ty).clone();
                let GoType::Func { ref params, .. } = under else {
                    unreachable!()
                };
                self.emit_expr(callee, func_ty)?;
                self.emit_unwrap_to_underlying(func_ty);
                let fn_slot = self.new_local(&under, callee.span.clone())?;
                self.emit(InstructionV2::StoreLocal(fn_slot));
                let mut arg_slots = Vec::with_capacity(args.len());
                for (arg, pty) in args.iter().zip(params) {
                    self.emit_expr(arg, pty)?;
                    let s = self.new_local(pty, arg.span.clone())?;
                    self.emit(InstructionV2::StoreLocal(s));
                    arg_slots.push(s);
                }
                self.emit(InstructionV2::LoadLocal(fn_slot));
                for s in arg_slots {
                    self.emit(InstructionV2::LoadLocal(s));
                }
                let fir = self.env.intern_ir(&under);
                self.emit(InstructionV2::CallIndirectAt {
                    func_ty: fir,
                    source: self.span(&expr.span),
                });
                Ok(())
            }
            ExprKind::CallMethod {
                receiver,
                auto_addr,
                auto_deref,
                embed_path,
                function,
                param_tys,
                args,
            } => {
                let rty = receiver.concrete_ty();
                if *auto_addr {
                    match &receiver.kind {
                        ExprKind::LoadCell { slot, .. } => {
                            self.emit(InstructionV2::LoadLocal(*slot));
                        }
                        _ => {
                            let ptr_ty = GoType::Pointer(Box::new(rty.clone()));
                            let ptr_ir = self.env.intern_ir(&ptr_ty);
                            let pslot = self.new_local(&ptr_ty, receiver.span.clone())?;
                            self.emit(InstructionV2::HeapAllocAt {
                                ptr_ty: ptr_ir,
                                count_on_stack: false,
                                source: self.span(&receiver.span),
                            });
                            self.emit(InstructionV2::StoreLocal(pslot));
                            self.emit(InstructionV2::LoadLocal(pslot));
                            self.emit_expr(receiver, &rty)?;
                            self.emit(InstructionV2::StorePtrAt {
                                ptr_ty: ptr_ir,
                                volatile: false,
                                atomic: false,
                                source: self.span(&receiver.span),
                            });
                            self.emit(InstructionV2::LoadLocal(pslot));
                        }
                    }
                    let mut cur_ptr_ty = GoType::Pointer(Box::new(rty));
                    for &(sid, fidx) in embed_path {
                        let cur_ir = self.env.intern_ir(&cur_ptr_ty);
                        let fty = self.env.structs[sid].fields[fidx].ty.clone();
                        let next_ptr_ty = GoType::Pointer(Box::new(fty));
                        let next_ir = self.env.intern_ir(&next_ptr_ty);
                        self.emit(InstructionV2::FieldPtr {
                            ptr_ty: cur_ir,
                            field_idx: fidx,
                            out_ptr_ty: next_ir,
                        });
                        cur_ptr_ty = next_ptr_ty;
                    }
                } else {
                    self.emit_expr(receiver, &rty)?;
                    if *auto_deref {
                        let ptr_ir = self.env.intern_ir(&rty);
                        self.emit(InstructionV2::LoadPtrAt {
                            ptr_ty: ptr_ir,
                            volatile: false,
                            atomic: false,
                            source: self.span(&receiver.span),
                        });
                    }
                    for &(sid, fidx) in embed_path {
                        let sir = self.env.structs[sid].ir_id;
                        self.emit(InstructionV2::ProjectField {
                            ty: sir,
                            field_idx: fidx,
                        });
                    }
                }
                for (arg, pty) in args.iter().zip(param_tys) {
                    self.emit_expr(arg, pty)?;
                }
                self.emit(InstructionV2::CallDirect {
                    function: *function,
                });
                Ok(())
            }
            ExprKind::CallInterface {
                receiver,
                iface_ty,
                method_idx,
                param_tys,
                args,
            } => {
                self.emit_expr(receiver, iface_ty)?;
                let rslot = self.new_local(iface_ty, receiver.span.clone())?;
                self.emit(InstructionV2::StoreLocal(rslot));
                let mut arg_slots = Vec::with_capacity(args.len());
                for (arg, pty) in args.iter().zip(param_tys) {
                    self.emit_expr(arg, pty)?;
                    let s = self.new_local(pty, arg.span.clone())?;
                    self.emit(InstructionV2::StoreLocal(s));
                    arg_slots.push(s);
                }
                self.emit(InstructionV2::LoadLocal(rslot));
                for s in arg_slots {
                    self.emit(InstructionV2::LoadLocal(s));
                }
                let iface_ir = self.env.intern_ir(iface_ty);
                self.emit(InstructionV2::CallInterfaceAt {
                    iface_ty: iface_ir,
                    method_idx: *method_idx,
                    source: self.span(&expr.span),
                });
                Ok(())
            }
            ExprKind::TypeAssert {
                base,
                src_iface_ty,
                target_ty,
                checked,
            } => {
                self.emit_expr(base, src_iface_ty)?;
                let src_ir = self.env.intern_ir(src_iface_ty);
                let tgt_ir = self.env.intern_ir(target_ty);
                self.emit(InstructionV2::TypeAssertAt {
                    src_iface_ty: src_ir,
                    target_ty: tgt_ir,
                    checked: *checked,
                    source: self.span(&expr.span),
                });
                Ok(())
            }
            ExprKind::CallDirectTyped {
                function,
                param_tys,
                args,
            } => {
                for (arg, pty) in args.iter().zip(param_tys) {
                    self.emit_expr(arg, pty)?;
                }
                self.emit(InstructionV2::CallDirect {
                    function: *function,
                });
                Ok(())
            }
            ExprKind::Call { function, args } => self.emit_call(*function, args),
            _ => unreachable!("this expression family is dispatched elsewhere"),
        }
    }
}

// --- chan ---
impl<'a> FnLowerer<'a, '_, '_, '_> {
    fn emit_chan_expr(&mut self, expr: &Expr, _target_ty: &GoType) -> Go1Result<()> {
        match &expr.kind {
            ExprKind::ChanMake { chan_ty, cap } => {
                let i64_id = self.env.table.i64_id();
                if let Some(c) = cap {
                    let cty = c.ty.clone().unwrap_or(GoType::Int);
                    self.emit_expr(c, &cty)?;
                } else {
                    self.emit(InstructionV2::ConstInt {
                        ty: i64_id,
                        bits: 0,
                    });
                }
                let cir = self.env.intern_ir(chan_ty);
                self.emit(InstructionV2::ChanMakeAt {
                    chan_ty: cir,
                    source: self.span(&expr.span),
                });
                Ok(())
            }
            ExprKind::ChanRecv {
                chan,
                chan_ty,
                checked,
            } => {
                self.emit_expr(chan, chan_ty)?;
                let u = self.emit_unwrap_to_underlying(chan_ty);
                let cir = self.env.intern_ir(&u);
                self.emit(InstructionV2::ChanRecvAt {
                    chan_ty: cir,
                    checked: *checked,
                    source: self.span(&expr.span),
                });
                Ok(())
            }
            _ => unreachable!("this expression family is dispatched elsewhere"),
        }
    }
}

// --- literal ---
impl<'a> FnLowerer<'a, '_, '_, '_> {
    fn emit_literal_expr(&mut self, expr: &Expr, _target_ty: &GoType) -> Go1Result<()> {
        match &expr.kind {
            ExprKind::SliceLit { slice_ty, elems } => {
                let GoType::Slice(elem_ty) = slice_ty else {
                    unreachable!()
                };
                let sir = self.env.intern_ir(slice_ty);
                let i64_id = self.env.table.i64_id();
                self.emit(InstructionV2::ConstInt {
                    ty: i64_id,
                    bits: elems.len() as u64,
                });
                self.emit(InstructionV2::SliceMakeAt {
                    slice_ty: sir,
                    has_cap: false,
                    source: self.span(&expr.span),
                });
                let s_slot = self.new_local(slice_ty, expr.span.clone())?;
                self.emit(InstructionV2::StoreLocal(s_slot));
                for (i, e) in elems.iter().enumerate() {
                    self.emit(InstructionV2::LoadLocal(s_slot));
                    self.emit(InstructionV2::ConstInt {
                        ty: i64_id,
                        bits: i as u64,
                    });
                    self.emit_expr(e, elem_ty)?;
                    self.emit(InstructionV2::SliceSetAt {
                        slice_ty: sir,
                        source: self.span(&e.span),
                    });
                }
                self.emit(InstructionV2::LoadLocal(s_slot));
                Ok(())
            }
            ExprKind::MapMake { map_ty } => {
                let mir = self.env.intern_ir(map_ty);
                self.emit(InstructionV2::MapMake { map_ty: mir });
                Ok(())
            }
            ExprKind::MapLit { map_ty, entries } => {
                let GoType::Map(kty, vty) = self.env.underlying(map_ty).clone() else {
                    unreachable!()
                };
                let mir = self.env.intern_ir(map_ty);
                self.emit(InstructionV2::MapMake { map_ty: mir });
                let mslot = self.new_local(map_ty, expr.span.clone())?;
                self.emit(InstructionV2::StoreLocal(mslot));
                for (k, v) in entries {
                    self.emit(InstructionV2::LoadLocal(mslot));
                    self.emit_expr(k, &kty)?;
                    self.emit_expr(v, &vty)?;
                    self.emit(InstructionV2::MapSetAt {
                        map_ty: mir,
                        source: self.span(&k.span),
                    });
                }
                self.emit(InstructionV2::LoadLocal(mslot));
                Ok(())
            }
            ExprKind::FuncValue { func_ty, function } => {
                let fir = self.env.intern_ir(func_ty);
                self.emit(InstructionV2::MakeClosure {
                    func_ty: fir,
                    function: *function,
                    env_ptr_ty: None,
                });
                Ok(())
            }
            ExprKind::ClosureLit {
                func_ty,
                function,
                env_struct,
            } => {
                let fir = self.env.intern_ir(func_ty);
                if let Some((sid, ptr_ty, cap_slots)) = env_struct {
                    let struct_ir = self.env.structs[*sid].ir_id;
                    let ptr_ir = self.env.intern_ir(ptr_ty);
                    let env_slot = self.new_local(ptr_ty, expr.span.clone())?;
                    self.emit(InstructionV2::HeapAllocAt {
                        ptr_ty: ptr_ir,
                        count_on_stack: false,
                        source: self.span(&expr.span),
                    });
                    self.emit(InstructionV2::StoreLocal(env_slot));
                    self.emit(InstructionV2::LoadLocal(env_slot));
                    for &(outer_slot, _) in cap_slots {
                        self.emit(InstructionV2::LoadLocal(outer_slot));
                    }
                    self.emit(InstructionV2::MakeStruct { ty: struct_ir });
                    self.emit(InstructionV2::StorePtrAt {
                        ptr_ty: ptr_ir,
                        volatile: false,
                        atomic: false,
                        source: self.span(&expr.span),
                    });
                    self.emit(InstructionV2::LoadLocal(env_slot));
                    self.emit(InstructionV2::MakeClosure {
                        func_ty: fir,
                        function: *function,
                        env_ptr_ty: Some(ptr_ir),
                    });
                } else {
                    self.emit(InstructionV2::MakeClosure {
                        func_ty: fir,
                        function: *function,
                        env_ptr_ty: None,
                    });
                }
                Ok(())
            }
            ExprKind::ArrayLit { array_ty, elems } => {
                let GoType::Array(elem_ty, len) = array_ty else {
                    unreachable!()
                };
                let arr_ir = self.env.intern_ir(array_ty);
                let elem_ir = self.env.intern_ir(elem_ty);
                for e in elems {
                    self.emit_expr(e, elem_ty)?;
                }
                for _ in (elems.len() as u64)..*len {
                    self.emit(InstructionV2::ZeroInit(elem_ir));
                }
                self.emit(InstructionV2::MakeArray {
                    ty: arr_ir,
                    len: *len,
                });
                Ok(())
            }
            ExprKind::StructLit { struct_ty, fields } => {
                let GoType::Struct(sid) = *self.env.underlying(struct_ty) else {
                    unreachable!()
                };
                let sdef = self.env.structs[sid].clone();
                for (fdef, opt_e) in sdef.fields.iter().zip(fields) {
                    if let Some(e) = opt_e {
                        self.emit_expr(e, &fdef.ty)?;
                    } else {
                        let fir = self.env.intern_ir(&fdef.ty);
                        self.emit(InstructionV2::ZeroInit(fir));
                    }
                }
                self.emit(InstructionV2::MakeStruct { ty: sdef.ir_id });
                self.emit_wrap_from_underlying(struct_ty);
                Ok(())
            }
            _ => unreachable!("this expression family is dispatched elsewhere"),
        }
    }
}

// --- place ---
impl<'a> FnLowerer<'a, '_, '_, '_> {
    fn emit_place_expr(&mut self, expr: &Expr, target_ty: &GoType) -> Go1Result<()> {
        match &expr.kind {
            ExprKind::Error { .. } => Ok(()),
            ExprKind::Const(val) => {
                let under = self.env.underlying(target_ty).clone();
                self.emit_const(val, &under, &expr.span)?;
                self.emit_wrap_from_underlying(target_ty);
                Ok(())
            }
            ExprKind::Load(slot) => {
                self.emit(InstructionV2::LoadLocal(*slot));
                Ok(())
            }
            ExprKind::LoadCell { slot, ty } => {
                let ptr_ty = GoType::Pointer(Box::new(ty.clone()));
                let ptr_ir = self.env.intern_ir(&ptr_ty);
                self.emit(InstructionV2::LoadLocal(*slot));
                self.emit(InstructionV2::LoadPtrAt {
                    ptr_ty: ptr_ir,
                    volatile: false,
                    atomic: false,
                    source: self.span(&expr.span),
                });
                Ok(())
            }
            ExprKind::AddrOf(inner) => match &inner.kind {
                ExprKind::LoadCell { slot, .. } => {
                    self.emit(InstructionV2::LoadLocal(*slot));
                    Ok(())
                }
                ExprKind::PtrField { base_ptr, path } => {
                    let bty = base_ptr.concrete_ty();
                    self.emit_expr(base_ptr, &bty)?;
                    let mut cur_ptr_ty = bty;
                    for &(sid, fidx) in path {
                        let cur_ir = self.env.intern_ir(&cur_ptr_ty);
                        let fty = self.env.structs[sid].fields[fidx].ty.clone();
                        let next_ptr_ty = GoType::Pointer(Box::new(fty));
                        let next_ir = self.env.intern_ir(&next_ptr_ty);
                        self.emit(InstructionV2::FieldPtr {
                            ptr_ty: cur_ir,
                            field_idx: fidx,
                            out_ptr_ty: next_ir,
                        });
                        cur_ptr_ty = next_ptr_ty;
                    }
                    Ok(())
                }
                _ => {
                    // Composite literal address `&Pair{...}` -> heap allocate & store
                    let ity = inner.concrete_ty();
                    let ptr_ty = GoType::Pointer(Box::new(ity.clone()));
                    let ptr_ir = self.env.intern_ir(&ptr_ty);
                    let ptr_slot = self.new_local(&ptr_ty, expr.span.clone())?;
                    self.emit(InstructionV2::HeapAllocAt {
                        ptr_ty: ptr_ir,
                        count_on_stack: false,
                        source: self.span(&expr.span),
                    });
                    self.emit(InstructionV2::StoreLocal(ptr_slot));
                    self.emit(InstructionV2::LoadLocal(ptr_slot));
                    self.emit_expr(inner, &ity)?;
                    self.emit(InstructionV2::StorePtrAt {
                        ptr_ty: ptr_ir,
                        volatile: false,
                        atomic: false,
                        source: self.span(&expr.span),
                    });
                    self.emit(InstructionV2::LoadLocal(ptr_slot));
                    Ok(())
                }
            },
            ExprKind::Deref(inner) => {
                let pty = inner.concrete_ty();
                self.emit_expr(inner, &pty)?;
                let ptr_ir = self.env.intern_ir(&pty);
                self.emit(InstructionV2::LoadPtrAt {
                    ptr_ty: ptr_ir,
                    volatile: false,
                    atomic: false,
                    source: self.span(&expr.span),
                });
                Ok(())
            }
            ExprKind::PtrField { base_ptr, path } => {
                let bty = base_ptr.concrete_ty();
                self.emit_expr(base_ptr, &bty)?;
                let mut cur_ptr_ty = bty;
                for &(sid, fidx) in path {
                    let cur_ir = self.env.intern_ir(&cur_ptr_ty);
                    let fty = self.env.structs[sid].fields[fidx].ty.clone();
                    let next_ptr_ty = GoType::Pointer(Box::new(fty));
                    let next_ir = self.env.intern_ir(&next_ptr_ty);
                    self.emit(InstructionV2::FieldPtr {
                        ptr_ty: cur_ir,
                        field_idx: fidx,
                        out_ptr_ty: next_ir,
                    });
                    cur_ptr_ty = next_ptr_ty;
                }
                let final_ir = self.env.intern_ir(&cur_ptr_ty);
                self.emit(InstructionV2::LoadPtrAt {
                    ptr_ty: final_ir,
                    volatile: false,
                    atomic: false,
                    source: self.span(&expr.span),
                });
                Ok(())
            }
            ExprKind::Field { base, path } => {
                let base_ty = base.concrete_ty();
                self.emit_expr(base, &base_ty)?;
                self.emit_unwrap_to_underlying(&base_ty);
                for &(sid, fidx) in path {
                    let ir_ty = self.env.structs[sid].ir_id;
                    self.emit(InstructionV2::ProjectField {
                        ty: ir_ty,
                        field_idx: fidx,
                    });
                }
                Ok(())
            }
            _ => unreachable!("this expression family is dispatched elsewhere"),
        }
    }
}

// --- slice ---
impl<'a> FnLowerer<'a, '_, '_, '_> {
    fn emit_slice_expr(&mut self, expr: &Expr, _target_ty: &GoType) -> Go1Result<()> {
        match &expr.kind {
            ExprKind::SliceIndex {
                base,
                index,
                slice_ty,
            } => {
                let bty = base.concrete_ty();
                self.emit_expr(base, &bty)?;
                self.emit_unwrap_to_underlying(&bty);
                let idx_ty = index.ty.clone().unwrap_or(GoType::Int);
                self.emit_expr(index, &idx_ty)?;
                self.emit_unwrap_to_underlying(&idx_ty);
                let sir = self.env.intern_ir(slice_ty);
                self.emit(InstructionV2::SliceGetAt {
                    slice_ty: sir,
                    source: self.span(&index.span),
                });
                Ok(())
            }
            ExprKind::StringIndex { base, index } => {
                let bty = base.concrete_ty();
                self.emit_expr(base, &bty)?;
                self.emit_unwrap_to_underlying(&bty);
                let idx_ty = index.ty.clone().unwrap_or(GoType::Int);
                self.emit_expr(index, &idx_ty)?;
                self.emit_unwrap_to_underlying(&idx_ty);
                self.emit(InstructionV2::StringIndexAt {
                    source: self.span(&index.span),
                });
                Ok(())
            }
            ExprKind::SliceSub {
                base,
                low,
                high,
                max,
                slice_ty,
            } => {
                let bty = base.concrete_ty();
                let bunder_static = self.env.underlying(&bty).clone();
                let s_slot = self.new_local(slice_ty, base.span.clone())?;
                // If slicing an addressable in-memory fixed array (`d.x[:]` or heap-escaped `arr[:]`), alias it in-place!
                let aliased = if matches!(bunder_static, GoType::Array(..)) {
                    match &base.kind {
                        ExprKind::PtrField { base_ptr, path } => {
                            let bp_ty = base_ptr.concrete_ty();
                            self.emit_expr(base_ptr, &bp_ty)?;
                            let mut cur_ptr_ty = bp_ty;
                            for &(sid, fidx) in path {
                                let fty = self.env.structs[sid].fields[fidx].ty.clone();
                                let next_ptr_ty = GoType::Pointer(Box::new(fty));
                                let cur_ir = self.env.intern_ir(&cur_ptr_ty);
                                let next_ir = self.env.intern_ir(&next_ptr_ty);
                                self.emit(InstructionV2::FieldPtr {
                                    ptr_ty: cur_ir,
                                    field_idx: fidx,
                                    out_ptr_ty: next_ir,
                                });
                                cur_ptr_ty = next_ptr_ty;
                            }
                            let sir = self.env.intern_ir(slice_ty);
                            let apir = self.env.intern_ir(&cur_ptr_ty);
                            self.emit(InstructionV2::SliceFromArrayPtr {
                                slice_ty: sir,
                                array_ptr_ty: apir,
                            });
                            self.emit(InstructionV2::StoreLocal(s_slot));
                            true
                        }
                        ExprKind::LoadCell { slot, ty } => {
                            let arr_ptr_ty = GoType::Pointer(Box::new(ty.clone()));
                            let sir = self.env.intern_ir(slice_ty);
                            let apir = self.env.intern_ir(&arr_ptr_ty);
                            self.emit(InstructionV2::LoadLocal(*slot));
                            self.emit(InstructionV2::SliceFromArrayPtr {
                                slice_ty: sir,
                                array_ptr_ty: apir,
                            });
                            self.emit(InstructionV2::StoreLocal(s_slot));
                            true
                        }
                        _ => false,
                    }
                } else {
                    false
                };
                if !aliased {
                    self.emit_expr(base, &bty)?;
                    let bunder = self.emit_unwrap_to_underlying(&bty);
                    if let GoType::Array(_, arr_len) = bunder {
                        let arr_slot = self.new_local(&bunder, base.span.clone())?;
                        self.emit(InstructionV2::StoreLocal(arr_slot));
                        let sir = self.env.intern_ir(slice_ty);
                        let air = self.env.intern_ir(&bunder);
                        let i64_id = self.env.table.i64_id();
                        let sp = self.span(&expr.span);
                        self.emit(InstructionV2::ConstInt {
                            ty: i64_id,
                            bits: arr_len,
                        });
                        self.emit(InstructionV2::ConstInt {
                            ty: i64_id,
                            bits: arr_len,
                        });
                        self.emit(InstructionV2::SliceMakeAt {
                            slice_ty: sir,
                            has_cap: true,
                            source: sp.clone(),
                        });
                        self.emit(InstructionV2::StoreLocal(s_slot));
                        for idx in 0..arr_len {
                            self.emit(InstructionV2::LoadLocal(s_slot));
                            self.emit(InstructionV2::ConstInt {
                                ty: i64_id,
                                bits: idx,
                            });
                            self.emit(InstructionV2::LoadLocal(arr_slot));
                            self.emit(InstructionV2::ConstInt {
                                ty: i64_id,
                                bits: idx,
                            });
                            self.emit(InstructionV2::IndexArrayAt {
                                ty: air,
                                source: sp.clone(),
                            });
                            self.emit(InstructionV2::SliceSetAt {
                                slice_ty: sir,
                                source: sp.clone(),
                            });
                        }
                    } else {
                        self.emit(InstructionV2::StoreLocal(s_slot));
                    }
                }
                self.emit(InstructionV2::LoadLocal(s_slot));
                let i64_id = self.env.table.i64_id();
                if let Some(lo) = low {
                    let lty = lo.ty.clone().unwrap_or(GoType::Int);
                    self.emit_expr(lo, &lty)?;
                } else {
                    self.emit(InstructionV2::ConstInt {
                        ty: i64_id,
                        bits: 0,
                    });
                }
                if let Some(hi) = high {
                    let hty = hi.ty.clone().unwrap_or(GoType::Int);
                    self.emit_expr(hi, &hty)?;
                } else {
                    let sir = self.env.intern_ir(slice_ty);
                    self.emit(InstructionV2::LoadLocal(s_slot));
                    self.emit(InstructionV2::SliceLen(sir));
                }
                if let Some(mx) = max {
                    let mty = mx.ty.clone().unwrap_or(GoType::Int);
                    self.emit_expr(mx, &mty)?;
                }
                let sir = self.env.intern_ir(slice_ty);
                self.emit(InstructionV2::SliceSubAt {
                    slice_ty: sir,
                    has_max: max.is_some(),
                    source: self.span(&expr.span),
                });
                Ok(())
            }
            ExprKind::StringSub { base, low, high } => {
                let bty = base.concrete_ty();
                self.emit_expr(base, &bty)?;
                self.emit_unwrap_to_underlying(&bty);
                let s_slot = self.new_local(&GoType::String, base.span.clone())?;
                self.emit(InstructionV2::StoreLocal(s_slot));
                self.emit(InstructionV2::LoadLocal(s_slot));
                let i64_id = self.env.table.i64_id();
                if let Some(lo) = low {
                    let lty = lo.ty.clone().unwrap_or(GoType::Int);
                    self.emit_expr(lo, &lty)?;
                } else {
                    self.emit(InstructionV2::ConstInt {
                        ty: i64_id,
                        bits: 0,
                    });
                }
                if let Some(hi) = high {
                    let hty = hi.ty.clone().unwrap_or(GoType::Int);
                    self.emit_expr(hi, &hty)?;
                } else {
                    self.emit(InstructionV2::LoadLocal(s_slot));
                    self.emit(InstructionV2::StringLen);
                }
                self.emit(InstructionV2::StringSliceAt {
                    source: self.span(&expr.span),
                });
                Ok(())
            }
            ExprKind::MapIndex { base, key, map_ty } => {
                let bty = base.concrete_ty();
                let GoType::Map(kty, _) = self.env.underlying(map_ty).clone() else {
                    unreachable!()
                };
                self.emit_expr(base, &bty)?;
                self.emit_unwrap_to_underlying(&bty);
                self.emit_expr(key, &kty)?;
                let mir = self.env.intern_ir(map_ty);
                self.emit(InstructionV2::MapGetAt {
                    map_ty: mir,
                    source: self.span(&expr.span),
                });
                self.emit(InstructionV2::Drop);
                Ok(())
            }
            ExprKind::Index {
                base,
                index,
                array_ty,
            } => {
                let base_ty = base.concrete_ty();
                self.emit_expr(base, &base_ty)?;
                self.emit_unwrap_to_underlying(&base_ty);
                let idx_ty = index.ty.clone().unwrap_or(GoType::Int);
                self.emit_expr(index, &idx_ty)?;
                self.emit_unwrap_to_underlying(&idx_ty);
                let arr_ir = self.env.intern_ir(array_ty);
                self.emit(InstructionV2::IndexArrayAt {
                    ty: arr_ir,
                    source: self.span(&index.span),
                });
                Ok(())
            }
            _ => unreachable!("this expression family is dispatched elsewhere"),
        }
    }
}

// --- unary ---
impl<'a> FnLowerer<'a, '_, '_, '_> {
    fn emit_unary_expr(&mut self, expr: &Expr, target_ty: &GoType) -> Go1Result<()> {
        match &expr.kind {
            ExprKind::BuiltinComplex(r, i) => {
                let comp = self
                    .env
                    .underlying(target_ty)
                    .complex_component()
                    .expect("complex");
                self.emit_expr(r, &comp)?;
                self.emit_expr(i, &comp)?;
                let ir_ty = self.env.intern_ir(target_ty);
                self.emit(InstructionV2::ComplexOpAt {
                    ty: ir_ty,
                    op: ComplexOp::Make,
                    source: self.span(&expr.span),
                });
                Ok(())
            }
            ExprKind::BuiltinReal(arg) => {
                let cty = arg.concrete_ty();
                self.emit_expr(arg, &cty)?;
                let u = self.emit_unwrap_to_underlying(&cty);
                let ir_ty = self.env.intern_ir(&u);
                self.emit(InstructionV2::ComplexOpAt {
                    ty: ir_ty,
                    op: ComplexOp::Real,
                    source: self.span(&expr.span),
                });
                Ok(())
            }
            ExprKind::BuiltinImag(arg) => {
                let cty = arg.concrete_ty();
                self.emit_expr(arg, &cty)?;
                let u = self.emit_unwrap_to_underlying(&cty);
                let ir_ty = self.env.intern_ir(&u);
                self.emit(InstructionV2::ComplexOpAt {
                    ty: ir_ty,
                    op: ComplexOp::Imag,
                    source: self.span(&expr.span),
                });
                Ok(())
            }
            ExprKind::Convert { target, inner } => {
                let src_ty = inner.concrete_ty();
                self.emit_expr(inner, &src_ty)?;
                let src_u = self.emit_unwrap_to_underlying(&src_ty);
                let tgt_u = self.env.underlying(target).clone();
                let from_ir = self.env.intern_ir(&src_u);
                let to_ir = self.env.intern_ir(&tgt_u);
                if from_ir != to_ir {
                    let is_bytes =
                        |t: &GoType| matches!(t, GoType::Slice(e) if **e == GoType::Uint8);
                    let is_runes =
                        |t: &GoType| matches!(t, GoType::Slice(e) if **e == GoType::Int32);
                    let mode = if src_u == GoType::String && is_bytes(&tgt_u) {
                        CastMode::StringToBytes
                    } else if is_bytes(&src_u) && tgt_u == GoType::String {
                        CastMode::BytesToString
                    } else if src_u == GoType::String && is_runes(&tgt_u) {
                        CastMode::StringToRunes
                    } else if is_runes(&src_u) && tgt_u == GoType::String {
                        CastMode::RunesToString
                    } else if src_u.is_integer() && tgt_u == GoType::String {
                        CastMode::RuneToString
                    } else if src_u.is_integer() && tgt_u.is_integer() {
                        CastMode::IntToInt
                    } else if src_u.is_integer() && tgt_u.is_float() {
                        CastMode::IntToFloat
                    } else if src_u.is_float() && tgt_u.is_integer() {
                        CastMode::FloatToIntGo
                    } else if src_u.is_float() && tgt_u.is_float() {
                        CastMode::FloatToFloat
                    } else {
                        CastMode::ComplexToComplex
                    };
                    self.emit(InstructionV2::CastAt {
                        from: from_ir,
                        to: to_ir,
                        mode,
                        source: self.span(&expr.span),
                    });
                }
                self.emit_wrap_from_underlying(target);
                Ok(())
            }
            ExprKind::Unary {
                op,
                op_span,
                operand,
            } => {
                self.emit_expr(operand, target_ty)?;
                let u = self.emit_unwrap_to_underlying(target_ty);
                let ir_ty = self.env.intern_ir(&u);
                match op {
                    UnaryOp::Plus => {}
                    UnaryOp::Not => self.emit(InstructionV2::Not),
                    UnaryOp::BitNot => self.emit(InstructionV2::IntOpAt {
                        ty: ir_ty,
                        op: IntOp::BitNot,
                        overflow: OverflowMode::Wrapping,
                        source: self.span(op_span),
                    }),
                    UnaryOp::Neg => {
                        if u.is_complex() {
                            self.emit(InstructionV2::ComplexOpAt {
                                ty: ir_ty,
                                op: ComplexOp::Neg,
                                source: self.span(op_span),
                            });
                        } else if u.is_float() {
                            self.emit(InstructionV2::FloatOpAt {
                                ty: ir_ty,
                                op: FloatOp::Neg,
                                source: self.span(op_span),
                            });
                        } else {
                            self.emit(InstructionV2::IntOpAt {
                                ty: ir_ty,
                                op: IntOp::Neg,
                                overflow: OverflowMode::Wrapping,
                                source: self.span(op_span),
                            });
                        }
                    }
                }
                self.emit_wrap_from_underlying(target_ty);
                Ok(())
            }
            _ => unreachable!("this expression family is dispatched elsewhere"),
        }
    }
}

// --- emit_multi_expr ---
impl<'a> FnLowerer<'a, '_, '_, '_> {
    fn emit_multi_expr(&mut self, expr: &Expr) -> Go1Result<()> {
        if !self.emit_ir || self.current_block.is_none() || expr.is_poisoned() {
            return Ok(());
        }
        match &expr.kind {
            ExprKind::Call { function, args } => self.emit_call(*function, args),
            ExprKind::MapIndex { base, key, map_ty } => {
                let bty = base.concrete_ty();
                let GoType::Map(kty, _) = self.env.underlying(map_ty).clone() else {
                    unreachable!()
                };
                self.emit_expr(base, &bty)?;
                self.emit_unwrap_to_underlying(&bty);
                self.emit_expr(key, &kty)?;
                let mir = self.env.intern_ir(map_ty);
                self.emit(InstructionV2::MapGetAt {
                    map_ty: mir,
                    source: self.span(&expr.span),
                });
                Ok(())
            }
            ExprKind::TypeAssert {
                base,
                src_iface_ty,
                target_ty,
                checked,
            } => {
                self.emit_expr(base, src_iface_ty)?;
                let src_ir = self.env.intern_ir(src_iface_ty);
                let tgt_ir = self.env.intern_ir(target_ty);
                self.emit(InstructionV2::TypeAssertAt {
                    src_iface_ty: src_ir,
                    target_ty: tgt_ir,
                    checked: *checked,
                    source: self.span(&expr.span),
                });
                Ok(())
            }
            ExprKind::CallIndirect { .. }
            | ExprKind::CallMethod { .. }
            | ExprKind::CallInterface { .. }
            | ExprKind::CallDirectTyped { .. }
            | ExprKind::StdlibIntrinsic { .. }
            | ExprKind::ChanRecv { .. } => {
                let dummy = GoType::Unit;
                self.emit_expr(expr, &dummy)
            }
            _ => {
                let ty = expr.concrete_ty();
                self.emit_expr(expr, &ty)
            }
        }
    }

    fn emit_call(&mut self, func_idx: usize, args: &[Expr]) -> Go1Result<()> {
        let callee_name = self
            .indices
            .iter()
            .find_map(|(name, &i)| (i == func_idx).then_some(name.as_str()))
            .expect("callee exists");
        let param_tys: Vec<GoType> = self.definitions[callee_name]
            .params
            .iter()
            .map(|p| p.ty.clone())
            .collect();
        if args.iter().skip(1).any(Expr::can_branch) {
            let mut slots = Vec::with_capacity(args.len());
            for (arg, pty) in args.iter().zip(&param_tys) {
                self.emit_expr(arg, pty)?;
                let slot = self.new_local(pty, arg.span.clone())?;
                self.emit(InstructionV2::StoreLocal(slot));
                slots.push(slot);
            }
            for slot in slots {
                self.emit(InstructionV2::LoadLocal(slot));
            }
        } else {
            for (arg, pty) in args.iter().zip(&param_tys) {
                self.emit_expr(arg, pty)?;
            }
        }
        self.emit(InstructionV2::CallDirect { function: func_idx });
        Ok(())
    }

    fn emit_logical(&mut self, left: &Expr, right: &Expr, short_val: bool) -> Go1Result<()> {
        let out = self.new_local(&GoType::Bool, left.span.start..right.span.end)?;
        self.emit_expr(left, &GoType::Bool)?;
        let short = self.new_block();
        let eval = self.new_block();
        let join = self.new_block();
        let (if_true, if_false) = if short_val {
            (short, eval)
        } else {
            (eval, short)
        };
        self.end_block(TerminatorV2::Branch { if_true, if_false });

        self.current_block = Some(short);
        self.emit(InstructionV2::ConstBool(short_val));
        self.emit(InstructionV2::StoreLocal(out));
        self.end_block(TerminatorV2::Jump { target: join });

        self.current_block = Some(eval);
        self.emit_expr(right, &GoType::Bool)?;
        self.emit(InstructionV2::StoreLocal(out));
        self.end_block(TerminatorV2::Jump { target: join });

        self.current_block = Some(join);
        self.emit(InstructionV2::LoadLocal(out));
        Ok(())
    }

    fn emit_const(&mut self, val: &ConstValue, ty: &GoType, span: &Range<usize>) -> Go1Result<()> {
        let ir_ty = self.env.intern_ir(ty);
        match ty {
            GoType::Bool => {
                let ConstValue::Bool(b) = val else {
                    unreachable!("validated bool const")
                };
                self.emit(InstructionV2::ConstBool(*b));
            }
            t if t.is_integer() => {
                let (width, signed) = t.int_info().unwrap();
                let big = val
                    .as_exact_bigint()
                    .ok_or_else(|| const_overflow(self.cursor.file, span.clone(), ty, self.env))?;
                let bits = big
                    .to_bits_checked(width.bits(), signed)
                    .ok_or_else(|| const_overflow(self.cursor.file, span.clone(), ty, self.env))?;
                self.emit(InstructionV2::ConstInt { ty: ir_ty, bits });
            }
            GoType::Float32 => {
                let f = val
                    .as_exact_float()
                    .ok_or_else(|| const_overflow(self.cursor.file, span.clone(), ty, self.env))?;
                let bits = f
                    .to_f32_bits()
                    .map_err(|_| const_overflow(self.cursor.file, span.clone(), ty, self.env))?;
                self.emit(InstructionV2::ConstFloat {
                    ty: ir_ty,
                    bits: u64::from(bits),
                });
            }
            GoType::Float64 => {
                let f = val
                    .as_exact_float()
                    .ok_or_else(|| const_overflow(self.cursor.file, span.clone(), ty, self.env))?;
                let bits = f
                    .to_f64_bits()
                    .map_err(|_| const_overflow(self.cursor.file, span.clone(), ty, self.env))?;
                self.emit(InstructionV2::ConstFloat { ty: ir_ty, bits });
            }
            GoType::Complex64 => {
                let (re, im) = val
                    .as_exact_complex()
                    .ok_or_else(|| const_overflow(self.cursor.file, span.clone(), ty, self.env))?;
                let rb = re
                    .to_f32_bits()
                    .map_err(|_| const_overflow(self.cursor.file, span.clone(), ty, self.env))?;
                let ib = im
                    .to_f32_bits()
                    .map_err(|_| const_overflow(self.cursor.file, span.clone(), ty, self.env))?;
                self.emit(InstructionV2::ConstComplex {
                    ty: ir_ty,
                    re_bits: u64::from(rb),
                    im_bits: u64::from(ib),
                });
            }
            GoType::Complex128 => {
                let (re, im) = val
                    .as_exact_complex()
                    .ok_or_else(|| const_overflow(self.cursor.file, span.clone(), ty, self.env))?;
                let rb = re
                    .to_f64_bits()
                    .map_err(|_| const_overflow(self.cursor.file, span.clone(), ty, self.env))?;
                let ib = im
                    .to_f64_bits()
                    .map_err(|_| const_overflow(self.cursor.file, span.clone(), ty, self.env))?;
                self.emit(InstructionV2::ConstComplex {
                    ty: ir_ty,
                    re_bits: rb,
                    im_bits: ib,
                });
            }
            GoType::String => {
                let ConstValue::Str(bytes) = val else {
                    unreachable!("validated string const")
                };
                self.emit(InstructionV2::ConstString(bytes.clone()));
            }
            GoType::Pointer(_)
            | GoType::Slice(_)
            | GoType::Map(_, _)
            | GoType::Func { .. }
            | GoType::Interface(_)
            | GoType::Chan(_, _) => {
                self.emit(InstructionV2::ConstNull(ir_ty));
            }
            GoType::Unit => {}
            _ => unreachable!(),
        }
        Ok(())
    }

    fn declare_local(
        &mut self,
        name: &Token<'a>,
        ty: GoType,
        init: Option<&Expr>,
    ) -> Go1Result<()> {
        if let Some(prev) = self.scopes.last().and_then(|s| s.get(name.text)) {
            let mut err = go1_error(
                self.cursor.file,
                name.span.clone(),
                "E-GO1-BIND",
                "bind",
                format!("duplicate local {:?}", name.text),
            );
            err.related.push(RelatedSpan::new(
                self.cursor.file,
                prev.declaration.start,
                prev.declaration.end,
                "first declared here",
            ));
            return Err(err);
        }
        let init_is_nil = matches!(self.env.underlying(&ty), GoType::Pointer(_))
            && match init {
                None => true,
                Some(e) => matches!(e.kind, ExprKind::Const(ConstValue::Nil)),
            };
        let nil_span = if init_is_nil {
            Some(init.map_or_else(|| name.span.clone(), |e| e.span.clone()))
        } else {
            None
        };
        let escapes = self.escaped.contains(name.text);
        if escapes {
            let ptr_ty = GoType::Pointer(Box::new(ty.clone()));
            let ptr_ir = self.env.intern_ir(&ptr_ty);
            let slot = self.new_local(&ptr_ty, name.span.clone())?;
            self.emit(InstructionV2::HeapAllocAt {
                ptr_ty: ptr_ir,
                count_on_stack: false,
                source: self.span(&name.span),
            });
            self.emit(InstructionV2::StoreLocal(slot));
            if let Some(expr) = init {
                self.emit_expr(expr, &ty)?;
                let vslot = self.new_local(&ty, expr.span.clone())?;
                self.emit(InstructionV2::StoreLocal(vslot));
                self.emit(InstructionV2::LoadLocal(slot));
                self.emit(InstructionV2::LoadLocal(vslot));
                self.emit(InstructionV2::StorePtrAt {
                    ptr_ty: ptr_ir,
                    volatile: false,
                    atomic: false,
                    source: self.span(&name.span),
                });
            }
            return self.register_local_full(name, slot, ty, true, init_is_nil, nil_span);
        }
        let slot = self.new_local(&ty, name.span.clone())?;
        if let Some(expr) = init {
            self.emit_expr(expr, &ty)?;
        } else {
            let ir_ty = self.env.intern_ir(&ty);
            self.emit(InstructionV2::ZeroInit(ir_ty));
        }
        self.emit(InstructionV2::StoreLocal(slot));
        self.register_local_full(name, slot, ty, false, init_is_nil, nil_span)
    }

    fn register_local(&mut self, name: &Token<'a>, slot: usize, ty: GoType) -> Go1Result<()> {
        self.register_local_full(name, slot, ty, false, false, None)
    }
}

// --- expr ---
impl Expr {
    fn is_poisoned(&self) -> bool {
        matches!(self.kind, ExprKind::Error { .. })
            || self.ty.as_ref().is_some_and(GoType::is_poisoned)
    }

    fn poison_info(&self) -> (Option<String>, bool) {
        match &self.kind {
            ExprKind::Error {
                root_fp,
                cascade_recorded,
            } => (root_fp.clone(), *cascade_recorded),
            _ => (None, false),
        }
    }

    fn error_expr(span: Range<usize>, root_fp: Option<String>, cascade_recorded: bool) -> Self {
        Self {
            span,
            ty: Some(GoType::Error),
            multi: Vec::new(),
            kind: ExprKind::Error {
                root_fp,
                cascade_recorded,
            },
        }
    }

    fn concrete_ty(&self) -> GoType {
        match &self.ty {
            Some(t) => t.clone(),
            None => match &self.kind {
                ExprKind::Const(c) => c.default_go_type(),
                _ => GoType::Unit,
            },
        }
    }

    fn can_branch(&self) -> bool {
        match &self.kind {
            ExprKind::Binary {
                op: BinOp::And | BinOp::Or,
                ..
            } => true,
            ExprKind::Binary { left, right, .. }
            | ExprKind::Index {
                base: left,
                index: right,
                ..
            }
            | ExprKind::SliceIndex {
                base: left,
                index: right,
                ..
            }
            | ExprKind::StringIndex {
                base: left,
                index: right,
            }
            | ExprKind::BuiltinCopy {
                dst: left,
                src: right,
                ..
            } => left.can_branch() || right.can_branch(),
            ExprKind::Unary { operand, .. }
            | ExprKind::Convert { inner: operand, .. }
            | ExprKind::BuiltinReal(operand)
            | ExprKind::BuiltinImag(operand)
            | ExprKind::BuiltinLen(operand)
            | ExprKind::BuiltinCap(operand) => operand.can_branch(),
            ExprKind::BuiltinMinMax { .. } => true,
            ExprKind::AddrOf(operand)
            | ExprKind::Deref(operand)
            | ExprKind::PtrField {
                base_ptr: operand, ..
            }
            | ExprKind::Field { base: operand, .. } => operand.can_branch(),
            ExprKind::SliceSub {
                base,
                low,
                high,
                max,
                ..
            } => {
                base.can_branch()
                    || low.as_ref().is_some_and(|e| e.can_branch())
                    || high.as_ref().is_some_and(|e| e.can_branch())
                    || max.as_ref().is_some_and(|e| e.can_branch())
            }
            ExprKind::StringSub { base, low, high } => {
                base.can_branch()
                    || low.as_ref().is_some_and(|e| e.can_branch())
                    || high.as_ref().is_some_and(|e| e.can_branch())
            }
            ExprKind::BuiltinMakeSlice { len, cap, .. } => {
                len.can_branch() || cap.as_ref().is_some_and(|e| e.can_branch())
            }
            ExprKind::BuiltinAppend { slice, elems, .. } => {
                slice.can_branch() || elems.iter().any(Expr::can_branch)
            }
            ExprKind::BuiltinComplex(a, b) => a.can_branch() || b.can_branch(),
            ExprKind::ArrayLit { elems, .. } | ExprKind::SliceLit { elems, .. } => {
                elems.iter().any(Expr::can_branch)
            }
            ExprKind::StructLit { fields, .. } => fields.iter().flatten().any(Expr::can_branch),
            ExprKind::MapLit { entries, .. } => entries
                .iter()
                .any(|(k, v)| k.can_branch() || v.can_branch()),
            ExprKind::MapIndex { base, key, .. } => base.can_branch() || key.can_branch(),
            ExprKind::TypeAssert { base, .. } | ExprKind::ChanRecv { chan: base, .. } => {
                base.can_branch()
            }
            ExprKind::ChanMake { cap, .. } => cap.as_ref().is_some_and(|e| e.can_branch()),
            ExprKind::Call { args, .. }
            | ExprKind::CallDirectTyped { args, .. }
            | ExprKind::StdlibIntrinsic { args, .. } => args.iter().any(Expr::can_branch),
            ExprKind::CallIndirect { callee, args, .. } => {
                callee.can_branch() || args.iter().any(Expr::can_branch)
            }
            ExprKind::CallMethod { receiver, args, .. }
            | ExprKind::CallInterface { receiver, args, .. } => {
                receiver.can_branch() || args.iter().any(Expr::can_branch)
            }
            _ => false,
        }
    }
}

struct FnLowerer<'a, 'proj, 'facts, 'bag> {
    cursor: Cursor<'a>,
    definitions: &'proj BTreeMap<String, FunctionDecl<'a>>,
    indices: &'proj BTreeMap<String, usize>,
    pkg_consts: &'proj BTreeMap<String, ConstDef>,
    templates: &'proj GenericTemplates<'a>,
    env: &'proj mut GoTypeEnv,
    results: &'proj [GoType],
    function: &'a str,
    facts: Option<&'facts mut AnalysisFacts>,
    emit_ir: bool,
    escaped: BTreeSet<String>,
    captured_in_closure: BTreeSet<String>,
    scopes: Vec<BTreeMap<String, Local>>,
    local_consts: Vec<BTreeMap<String, ConstDef>>,
    loops: Vec<LoopCtx>,
    blocks: Vec<BlockIrV2>,
    current_block: Option<usize>,
    next_slot: usize,
    next_select_site: u32,
    iota: Option<i64>,
    named_results: Vec<String>,
    bag: Option<&'bag mut DiagnosticBag>,
    recovery_steps: usize,
    expr_depth: DepthGuard,
    block_depth: DepthGuard,
    has_defer: bool,
    recover_block: Option<usize>,
    in_yield_range: bool,
    pending_label: Option<String>,
}

impl<'a> FnLowerer<'a, '_, '_, '_> {
    fn in_recovery_mode(&self) -> bool {
        self.bag.is_some()
    }

    fn push_diag(&mut self, mut diag: Box<Diagnostic>) -> String {
        let fp = diag
            .fingerprint
            .clone()
            .unwrap_or_else(|| diag.compute_fingerprint().0);
        diag.fingerprint = Some(fp.clone());
        if let Some(bag) = self.bag.as_deref_mut() {
            bag.push_boxed(diag);
        }
        self.emit_ir = false;
        fp
    }

    fn push_warning(&mut self, mut diag: Box<Diagnostic>) {
        let fp = diag
            .fingerprint
            .clone()
            .unwrap_or_else(|| diag.compute_fingerprint().0);
        diag.fingerprint = Some(fp);
        if let Some(bag) = self.bag.as_deref_mut() {
            bag.push_boxed(diag);
        }
    }

    fn mark_local_read(&mut self, name: &str) {
        if let Some(loc) = self.scopes.iter_mut().rev().find_map(|s| s.get_mut(name)) {
            loc.read_count += 1;
        }
    }

    fn mark_slot_read(&mut self, slot: usize) {
        for sc in self.scopes.iter_mut().rev() {
            for loc in sc.values_mut() {
                if loc.slot == slot {
                    loc.read_count += 1;
                    return;
                }
            }
        }
    }

    fn set_slot_nil(&mut self, slot: usize, is_nil: bool, span: Option<Range<usize>>) {
        for sc in self.scopes.iter_mut().rev() {
            for loc in sc.values_mut() {
                if loc.slot == slot {
                    loc.definitely_nil = is_nil;
                    loc.nil_assign_span = span;
                    return;
                }
            }
        }
    }

    fn set_slot_closed(&mut self, slot: usize, closed: bool, span: Option<Range<usize>>) {
        for sc in self.scopes.iter_mut().rev() {
            for loc in sc.values_mut() {
                if loc.slot == slot {
                    loc.definitely_closed = closed;
                    loc.close_span = span;
                    return;
                }
            }
        }
    }

    fn snapshot_nil_closed(&self) -> Vec<BTreeMap<String, (bool, bool)>> {
        self.scopes
            .iter()
            .map(|sc| {
                sc.iter()
                    .map(|(k, v)| (k.clone(), (v.definitely_nil, v.definitely_closed)))
                    .collect()
            })
            .collect()
    }

    fn restore_nil_closed(&mut self, snap: &[BTreeMap<String, (bool, bool)>]) {
        for (sc, saved) in self.scopes.iter_mut().zip(snap.iter()) {
            for (k, (dnil, dclosed)) in saved {
                if let Some(loc) = sc.get_mut(k) {
                    loc.definitely_nil = *dnil;
                    loc.definitely_closed = *dclosed;
                }
            }
        }
    }

    fn merge_nil_closed(
        &mut self,
        then_snap: &[BTreeMap<String, (bool, bool)>],
        else_snap: &[BTreeMap<String, (bool, bool)>],
        then_term: bool,
        else_term: bool,
    ) {
        for (idx, sc) in self.scopes.iter_mut().enumerate() {
            let (Some(ts), Some(es)) = (then_snap.get(idx), else_snap.get(idx)) else {
                continue;
            };
            for (k, loc) in sc.iter_mut() {
                let (tn, tc) = ts
                    .get(k)
                    .copied()
                    .unwrap_or((loc.definitely_nil, loc.definitely_closed));
                let (en, ec) = es
                    .get(k)
                    .copied()
                    .unwrap_or((loc.definitely_nil, loc.definitely_closed));
                (loc.definitely_nil, loc.definitely_closed) = match (then_term, else_term) {
                    (true, true) => (false, false),
                    (true, false) => (en, ec),
                    (false, true) => (tn, tc),
                    (false, false) => (tn && en, tc && ec),
                };
            }
        }
    }
}

// --- expr_kind ---
#[derive(Clone)]
enum ExprKind {
    Const(ConstValue),
    Load(usize),
    LoadCell {
        slot: usize,
        ty: GoType,
    },
    AddrOf(Box<Expr>),
    Deref(Box<Expr>),
    Field {
        base: Box<Expr>,
        path: Vec<(usize, usize)>,
    },
    PtrField {
        base_ptr: Box<Expr>,
        path: Vec<(usize, usize)>,
    },
    Index {
        base: Box<Expr>,
        index: Box<Expr>,
        array_ty: GoType,
    },
    SliceIndex {
        base: Box<Expr>,
        index: Box<Expr>,
        slice_ty: GoType,
    },
    StringIndex {
        base: Box<Expr>,
        index: Box<Expr>,
    },
    SliceSub {
        base: Box<Expr>,
        low: Option<Box<Expr>>,
        high: Option<Box<Expr>>,
        max: Option<Box<Expr>>,
        slice_ty: GoType,
    },
    StringSub {
        base: Box<Expr>,
        low: Option<Box<Expr>>,
        high: Option<Box<Expr>>,
    },
    ArrayLit {
        array_ty: GoType,
        elems: Vec<Expr>,
    },
    SliceLit {
        slice_ty: GoType,
        elems: Vec<Expr>,
    },
    StructLit {
        struct_ty: GoType,
        fields: Vec<Option<Expr>>,
    },
    BuiltinNew(GoType),
    /// Go 1.26: `new(expr)` allocates a variable initialized to `expr` and returns `*T`.
    BuiltinNewExpr {
        elem_ty: GoType,
        init: Box<Expr>,
    },
    /// Go `recover()` built-in returning `any`.
    BuiltinRecover,
    /// Go 1.27: uninstantiated generic function reference awaiting expected concrete `func` type.
    GenericFuncRef(String),
    BuiltinMakeSlice {
        slice_ty: GoType,
        len: Box<Expr>,
        cap: Option<Box<Expr>>,
    },
    BuiltinLen(Box<Expr>),
    BuiltinCap(Box<Expr>),
    BuiltinMinMax {
        is_min: bool,
        args: Vec<Expr>,
    },
    BuiltinAppend {
        slice: Box<Expr>,
        elems: Vec<Expr>,
        slice_ty: GoType,
        spread: bool,
    },
    BuiltinCopy {
        dst: Box<Expr>,
        src: Box<Expr>,
        slice_ty: GoType,
    },
    Call {
        function: usize,
        args: Vec<Expr>,
    },
    // M4: Maps, Closures, Methods & Interfaces
    MapMake {
        map_ty: GoType,
    },
    MapLit {
        map_ty: GoType,
        entries: Vec<(Expr, Expr)>,
    },
    MapIndex {
        base: Box<Expr>,
        key: Box<Expr>,
        map_ty: GoType,
    },
    FuncValue {
        func_ty: GoType,
        function: usize,
    },
    ClosureLit {
        func_ty: GoType,
        function: usize,
        env_struct: Option<ClosureEnvSpec>,
    },
    CallIndirect {
        callee: Box<Expr>,
        func_ty: GoType,
        args: Vec<Expr>,
    },
    CallMethod {
        receiver: Box<Expr>,
        auto_addr: bool,
        auto_deref: bool,
        embed_path: Vec<(usize, usize)>,
        function: usize,
        param_tys: Vec<GoType>,
        args: Vec<Expr>,
    },
    CallInterface {
        receiver: Box<Expr>,
        iface_ty: GoType,
        method_idx: usize,
        param_tys: Vec<GoType>,
        args: Vec<Expr>,
    },
    TypeAssert {
        base: Box<Expr>,
        src_iface_ty: GoType,
        target_ty: GoType,
        checked: bool,
    },
    // M5: Channels & Monomorphized Generic Calls
    ChanMake {
        chan_ty: GoType,
        cap: Option<Box<Expr>>,
    },
    ChanRecv {
        chan: Box<Expr>,
        chan_ty: GoType,
        checked: bool,
    },
    CallDirectTyped {
        function: usize,
        param_tys: Vec<GoType>,
        args: Vec<Expr>,
    },
    StdlibIntrinsic {
        op: StdlibBuiltinOp,
        param_tys: Vec<GoType>,
        args: Vec<Expr>,
    },
    BuiltinComplex(Box<Expr>, Box<Expr>),
    BuiltinReal(Box<Expr>),
    BuiltinImag(Box<Expr>),
    Convert {
        target: GoType,
        inner: Box<Expr>,
    },
    Unary {
        op: UnaryOp,
        op_span: Range<usize>,
        operand: Box<Expr>,
    },
    Binary {
        op: BinOp,
        op_span: Range<usize>,
        left: Box<Expr>,
        right: Box<Expr>,
    },
    Error {
        root_fp: Option<String>,
        cascade_recorded: bool,
    },
}

#[derive(Clone, Copy)]
enum UnaryOp {
    Plus,
    Neg,
    Not,
    BitNot,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    BitAnd,
    BitOr,
    BitXor,
    BitClear,
    Shl,
    Shr,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    And,
    Or,
}

#[derive(Clone)]
enum GoLvalueStep {
    Field(usize /* struct_id */, usize /* field_idx */),
    Index(GoType, usize /* idx_slot */, Range<usize>),
}

// --- fold_binary_fn ---
fn fold_binary(
    op: BinOp,
    lhs: &ConstValue,
    rhs: &ConstValue,
    file: &str,
    span: &Range<usize>,
) -> Go1Result<ConstValue> {
    if let (ConstValue::Str(a), ConstValue::Str(b)) = (lhs, rhs) {
        return match op {
            BinOp::Add => {
                let mut combined = a.clone();
                combined.extend_from_slice(b);
                Ok(ConstValue::Str(combined))
            }
            BinOp::Eq => Ok(ConstValue::Bool(a == b)),
            BinOp::Ne => Ok(ConstValue::Bool(a != b)),
            BinOp::Lt => Ok(ConstValue::Bool(a < b)),
            BinOp::Le => Ok(ConstValue::Bool(a <= b)),
            BinOp::Gt => Ok(ConstValue::Bool(a > b)),
            BinOp::Ge => Ok(ConstValue::Bool(a >= b)),
            _ => Err(go1_error(
                file,
                span.clone(),
                "E-TYPE-OPERATOR",
                "type_check",
                "invalid operator on string constants",
            )),
        };
    }
    if matches!(op, BinOp::And | BinOp::Or) {
        let (ConstValue::Bool(l), ConstValue::Bool(r)) = (lhs, rhs) else {
            return Err(go1_error(
                file,
                span.clone(),
                "E-TYPE-OPERATOR",
                "type_check",
                "logical operator requires bool constants",
            ));
        };
        return Ok(ConstValue::Bool(if op == BinOp::And {
            *l && *r
        } else {
            *l || *r
        }));
    }
    if matches!(op, BinOp::Shl | BinOp::Shr) {
        let li = lhs.as_exact_bigint().ok_or_else(|| {
            go1_error(
                file,
                span.clone(),
                "E-TYPE-OPERATOR",
                "type_check",
                "shift requires integer constant",
            )
        })?;
        let ri = rhs.as_exact_bigint().ok_or_else(|| {
            go1_error(
                file,
                span.clone(),
                "E-TYPE-OPERATOR",
                "type_check",
                "shift count requires integer constant",
            )
        })?;
        let shift = ri.to_u64().ok_or_else(|| {
            go1_error(
                file,
                span.clone(),
                "E-CHECK-CONST-OVERFLOW",
                "type_check",
                "invalid constant shift count",
            )
        })?;
        if shift > 4096 {
            return Err(go1_error(
                file,
                span.clone(),
                "E-CHECK-CONST-OVERFLOW",
                "type_check",
                "constant shift count exceeds 4096",
            ));
        }
        let res = if op == BinOp::Shl {
            li.shl(shift as usize)
        } else {
            li.shr(shift as usize)
        };
        return Ok(if matches!(lhs, ConstValue::Rune(_)) {
            ConstValue::Rune(res)
        } else {
            ConstValue::Int(res)
        });
    }
    if matches!(lhs, ConstValue::Bool(_)) || matches!(rhs, ConstValue::Bool(_)) {
        if let (ConstValue::Bool(l), ConstValue::Bool(r)) = (lhs, rhs) {
            return match op {
                BinOp::Eq => Ok(ConstValue::Bool(l == r)),
                BinOp::Ne => Ok(ConstValue::Bool(l != r)),
                _ => Err(go1_error(
                    file,
                    span.clone(),
                    "E-TYPE-OPERATOR",
                    "type_check",
                    "invalid operator on bool constants",
                )),
            };
        }
        return Err(go1_error(
            file,
            span.clone(),
            "E-TYPE-OPERATOR",
            "type_check",
            "cannot mix bool and numeric constants",
        ));
    }

    let max_rank = lhs.rank().max(rhs.rank());
    match max_rank {
        1 | 2 => {
            let l = lhs.as_exact_bigint().unwrap();
            let r = rhs.as_exact_bigint().unwrap();
            let wrap = |v: BigInt| {
                if max_rank == 2 {
                    ConstValue::Rune(v)
                } else {
                    ConstValue::Int(v)
                }
            };
            match op {
                BinOp::Add => Ok(wrap(l.add(&r))),
                BinOp::Sub => Ok(wrap(l.sub(&r))),
                BinOp::Mul => Ok(wrap(l.mul(&r))),
                BinOp::Div => {
                    let (q, _) = l.div_rem(&r).ok_or_else(|| {
                        go1_error(
                            file,
                            span.clone(),
                            "E-CHECK-DIV-ZERO",
                            "type_check",
                            "division by constant zero",
                        )
                    })?;
                    Ok(wrap(q))
                }
                BinOp::Rem => {
                    let (_, rem) = l.div_rem(&r).ok_or_else(|| {
                        go1_error(
                            file,
                            span.clone(),
                            "E-CHECK-DIV-ZERO",
                            "type_check",
                            "remainder by constant zero",
                        )
                    })?;
                    Ok(wrap(rem))
                }
                BinOp::BitAnd | BinOp::BitOr | BinOp::BitXor | BinOp::BitClear => {
                    if let (Some(lu), Some(ru)) = (l.to_u64(), r.to_u64()) {
                        let res = match op {
                            BinOp::BitAnd => lu & ru,
                            BinOp::BitOr => lu | ru,
                            BinOp::BitXor => lu ^ ru,
                            BinOp::BitClear => lu & !ru,
                            _ => unreachable!(),
                        };
                        Ok(wrap(BigInt::from_u64(res)))
                    } else if let (Some(li), Some(ri)) = (l.to_i64(), r.to_i64()) {
                        let res = match op {
                            BinOp::BitAnd => li & ri,
                            BinOp::BitOr => li | ri,
                            BinOp::BitXor => li ^ ri,
                            BinOp::BitClear => li & !ri,
                            _ => unreachable!(),
                        };
                        Ok(wrap(BigInt::from_i64(res)))
                    } else {
                        Err(go1_error(
                            file,
                            span.clone(),
                            "E-CHECK-CONST-OVERFLOW",
                            "type_check",
                            "constant bitwise operand exceeds 64-bit range",
                        ))
                    }
                }
                BinOp::Eq => Ok(ConstValue::Bool(l == r)),
                BinOp::Ne => Ok(ConstValue::Bool(l != r)),
                BinOp::Lt => Ok(ConstValue::Bool(l < r)),
                BinOp::Le => Ok(ConstValue::Bool(l <= r)),
                BinOp::Gt => Ok(ConstValue::Bool(l > r)),
                BinOp::Ge => Ok(ConstValue::Bool(l >= r)),
                _ => Err(go1_error(
                    file,
                    span.clone(),
                    "E-TYPE-OPERATOR",
                    "type_check",
                    "unsupported constant bitwise op",
                )),
            }
        }
        3 => {
            let l = lhs.as_exact_float().unwrap();
            let r = rhs.as_exact_float().unwrap();
            match op {
                BinOp::Add => Ok(ConstValue::Float(l.add(&r))),
                BinOp::Sub => Ok(ConstValue::Float(l.sub(&r))),
                BinOp::Mul => Ok(ConstValue::Float(l.mul(&r))),
                BinOp::Div => l.div(&r).map(ConstValue::Float).ok_or_else(|| {
                    go1_error(
                        file,
                        span.clone(),
                        "E-CHECK-DIV-ZERO",
                        "type_check",
                        "division by constant zero",
                    )
                }),
                BinOp::Eq => Ok(ConstValue::Bool(l.cmp_exact(&r) == Ordering::Equal)),
                BinOp::Ne => Ok(ConstValue::Bool(l.cmp_exact(&r) != Ordering::Equal)),
                BinOp::Lt => Ok(ConstValue::Bool(l.cmp_exact(&r) == Ordering::Less)),
                BinOp::Le => Ok(ConstValue::Bool(l.cmp_exact(&r) != Ordering::Greater)),
                BinOp::Gt => Ok(ConstValue::Bool(l.cmp_exact(&r) == Ordering::Greater)),
                BinOp::Ge => Ok(ConstValue::Bool(l.cmp_exact(&r) != Ordering::Less)),
                _ => Err(go1_error(
                    file,
                    span.clone(),
                    "E-TYPE-OPERATOR",
                    "type_check",
                    "invalid operator on float constants",
                )),
            }
        }
        4 => {
            let (a, b) = lhs.as_exact_complex().unwrap();
            let (c, d) = rhs.as_exact_complex().unwrap();
            match op {
                BinOp::Add => Ok(ConstValue::Complex(a.add(&c), b.add(&d))),
                BinOp::Sub => Ok(ConstValue::Complex(a.sub(&c), b.sub(&d))),
                BinOp::Mul => {
                    let re = a.mul(&c).sub(&b.mul(&d));
                    let im = a.mul(&d).add(&b.mul(&c));
                    Ok(ConstValue::Complex(re, im))
                }
                BinOp::Div => {
                    let denom = c.mul(&c).add(&d.mul(&d));
                    let re = a.mul(&c).add(&b.mul(&d)).div(&denom).ok_or_else(|| {
                        go1_error(
                            file,
                            span.clone(),
                            "E-CHECK-DIV-ZERO",
                            "type_check",
                            "division by constant zero",
                        )
                    })?;
                    let im = b.mul(&c).sub(&a.mul(&d)).div(&denom).ok_or_else(|| {
                        go1_error(
                            file,
                            span.clone(),
                            "E-CHECK-DIV-ZERO",
                            "type_check",
                            "division by constant zero",
                        )
                    })?;
                    Ok(ConstValue::Complex(re, im))
                }
                BinOp::Eq => Ok(ConstValue::Bool(
                    a.cmp_exact(&c) == Ordering::Equal && b.cmp_exact(&d) == Ordering::Equal,
                )),
                BinOp::Ne => Ok(ConstValue::Bool(
                    a.cmp_exact(&c) != Ordering::Equal || b.cmp_exact(&d) != Ordering::Equal,
                )),
                _ => Err(go1_error(
                    file,
                    span.clone(),
                    "E-TYPE-OPERATOR",
                    "type_check",
                    "invalid operator on complex constants",
                )),
            }
        }
        _ => unreachable!(),
    }
}

// --- is_const_zero_fn ---
fn is_const_zero(val: &ConstValue) -> bool {
    match val {
        ConstValue::Int(i) | ConstValue::Rune(i) => i.is_zero(),
        ConstValue::Float(f) => f.is_zero(),
        ConstValue::Complex(r, i) => r.is_zero() && i.is_zero(),
        ConstValue::Bool(_) | ConstValue::Str(_) | ConstValue::Nil => false,
    }
}

fn parse_go_number_literal(text: &str, file: &str, span: Range<usize>) -> Go1Result<ConstValue> {
    if let Some(imag_body) = text.strip_suffix('i') {
        let f = if imag_body.starts_with("0x") || imag_body.starts_with("0X") {
            if imag_body.contains(['p', 'P']) {
                ExactFloat::parse_hex(imag_body)
            } else {
                let clean: String = imag_body[2..].chars().filter(|&c| c != '_').collect();
                BigInt::from_radix(&clean, 16)
                    .map(|b| ExactFloat::from_bigint(&b))
                    .ok_or(utiny_base::numerics::ScalarFloatError::Malformed)
            }
        } else {
            ExactFloat::parse_decimal(imag_body)
        }
        .map_err(|_| {
            go1_error(
                file,
                span,
                "E-GO1-SYNTAX",
                "parse",
                format!("invalid imaginary literal {text}"),
            )
        })?;
        return Ok(ConstValue::Complex(ExactFloat::zero(false), f));
    }
    let is_hex = text.starts_with("0x") || text.starts_with("0X");
    let is_float = if is_hex {
        text.contains('.') || text.contains(['p', 'P'])
    } else {
        text.contains('.') || text.contains(['e', 'E'])
    };
    if is_float {
        let f = if is_hex {
            ExactFloat::parse_hex(text)
        } else {
            ExactFloat::parse_decimal(text)
        }
        .map_err(|_| {
            go1_error(
                file,
                span,
                "E-GO1-SYNTAX",
                "parse",
                format!("invalid float literal {text}"),
            )
        })?;
        return Ok(ConstValue::Float(f));
    }
    let clean: String = text.chars().filter(|&c| c != '_').collect();
    let (radix, digits) = if let Some(h) = clean
        .strip_prefix("0x")
        .or_else(|| clean.strip_prefix("0X"))
    {
        (16, h)
    } else if let Some(b) = clean
        .strip_prefix("0b")
        .or_else(|| clean.strip_prefix("0B"))
    {
        (2, b)
    } else if let Some(o) = clean
        .strip_prefix("0o")
        .or_else(|| clean.strip_prefix("0O"))
    {
        (8, o)
    } else if clean.len() > 1 && clean.starts_with('0') {
        (8, &clean[1..])
    } else {
        (10, clean.as_str())
    };
    let big = BigInt::from_radix(digits, radix).ok_or_else(|| {
        go1_error(
            file,
            span,
            "E-GO1-SYNTAX",
            "parse",
            format!("invalid integer literal {text}"),
        )
    })?;
    Ok(ConstValue::Int(big))
}

fn decode_go_string(text: &str) -> Option<Vec<u8>> {
    if let Some(raw) = text.strip_prefix('`').and_then(|s| s.strip_suffix('`')) {
        return Some(raw.as_bytes().to_vec());
    }
    let inner = text.strip_prefix('"')?.strip_suffix('"')?;
    let mut out = Vec::new();
    let mut chars = inner.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            let mut buf = [0_u8; 4];
            out.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
            continue;
        }
        match chars.next()? {
            'n' => out.push(b'\n'),
            'r' => out.push(b'\r'),
            't' => out.push(b'\t'),
            '\\' => out.push(b'\\'),
            '"' => out.push(b'"'),
            '0' => out.push(0),
            'x' => {
                let h1 = chars.next()?;
                let h2 = chars.next()?;
                let s = format!("{h1}{h2}");
                out.push(u8::from_str_radix(&s, 16).ok()?);
            }
            _ => return None,
        }
    }
    Some(out)
}

fn decode_go_rune(text: &str) -> Option<char> {
    let inner = text.strip_prefix('\'')?.strip_suffix('\'')?;
    if let Some(esc) = inner.strip_prefix('\\') {
        match esc {
            "n" => Some('\n'),
            "r" => Some('\r'),
            "t" => Some('\t'),
            "\\" => Some('\\'),
            "'" => Some('\''),
            "0" => Some('\0'),
            _ if esc.starts_with('x') && esc.len() == 3 => u32::from_str_radix(&esc[1..], 16)
                .ok()
                .and_then(char::from_u32),
            _ if esc.starts_with('u') && esc.len() == 5 => u32::from_str_radix(&esc[1..], 16)
                .ok()
                .and_then(char::from_u32),
            _ if esc.starts_with('U') && esc.len() == 9 => u32::from_str_radix(&esc[1..], 16)
                .ok()
                .and_then(char::from_u32),
            _ => None,
        }
    } else {
        let mut chars = inner.chars();
        let c = chars.next()?;
        if chars.next().is_some() {
            return None;
        }
        Some(c)
    }
}

fn unify_type_pattern(
    pat: &[Token<'_>],
    actual: &GoType,
    tp_names: &BTreeSet<&str>,
    out: &mut BTreeMap<String, GoType>,
) {
    if pat.len() >= 2 && pat[0].text == "..." {
        if let GoType::Slice(inner) = actual {
            unify_type_pattern(&pat[1..], inner, tp_names, out);
        } else {
            unify_type_pattern(&pat[1..], actual, tp_names, out);
        }
        return;
    }
    if pat.len() == 1 && tp_names.contains(pat[0].text) {
        out.entry(pat[0].text.to_owned())
            .or_insert_with(|| actual.clone());
        return;
    }
    if pat.len() >= 2 && pat[0].text == "*" {
        if let GoType::Pointer(inner) = actual {
            unify_type_pattern(&pat[1..], inner, tp_names, out);
        }
        return;
    }
    if pat.len() >= 3 && pat[0].text == "[" && pat[1].text == "]" {
        if let GoType::Slice(inner) = actual {
            unify_type_pattern(&pat[2..], inner, tp_names, out);
        }
        return;
    }
    if pat.len() >= 3 && pat[0].text == "chan" && pat[1].text == "<-" {
        if let GoType::Chan(inner, _) = actual {
            unify_type_pattern(&pat[2..], inner, tp_names, out);
        }
        return;
    }
    if pat.len() >= 3 && pat[0].text == "<-" && pat[1].text == "chan" {
        if let GoType::Chan(inner, _) = actual {
            unify_type_pattern(&pat[2..], inner, tp_names, out);
        }
        return;
    }
    if pat.len() >= 2 && pat[0].text == "chan" {
        if let GoType::Chan(inner, _) = actual {
            unify_type_pattern(&pat[1..], inner, tp_names, out);
        }
        return;
    }
    if pat.len() >= 4 && pat[0].text == "map" && pat[1].text == "[" {
        if let GoType::Map(key_ty, val_ty) = actual {
            let mut depth = 0usize;
            let mut close_idx = None;
            for (idx, t) in pat.iter().enumerate().skip(1) {
                if t.text == "[" {
                    depth += 1;
                } else if t.text == "]" {
                    depth -= 1;
                    if depth == 0 {
                        close_idx = Some(idx);
                        break;
                    }
                }
            }
            if let Some(cidx) = close_idx {
                unify_type_pattern(&pat[2..cidx], key_ty, tp_names, out);
                if cidx + 1 < pat.len() {
                    unify_type_pattern(&pat[cidx + 1..], val_ty, tp_names, out);
                }
            }
        }
    }
}

fn binary_op(tok: &str) -> Option<(BinOp, u8)> {
    Some(match tok {
        "||" => (BinOp::Or, 1),
        "&&" => (BinOp::And, 2),
        "==" => (BinOp::Eq, 3),
        "!=" => (BinOp::Ne, 3),
        "<" => (BinOp::Lt, 3),
        "<=" => (BinOp::Le, 3),
        ">" => (BinOp::Gt, 3),
        ">=" => (BinOp::Ge, 3),
        "+" => (BinOp::Add, 4),
        "-" => (BinOp::Sub, 4),
        "|" => (BinOp::BitOr, 4),
        "^" => (BinOp::BitXor, 4),
        "*" => (BinOp::Mul, 5),
        "/" => (BinOp::Div, 5),
        "%" => (BinOp::Rem, 5),
        "<<" => (BinOp::Shl, 5),
        ">>" => (BinOp::Shr, 5),
        "&" => (BinOp::BitAnd, 5),
        "&^" => (BinOp::BitClear, 5),
        _ => return None,
    })
}

#[allow(clippy::too_many_arguments)]
fn type_mismatch(
    file: &str,
    span: Range<usize>,
    code: &str,
    expected: &GoType,
    actual: &GoType,
    env: &GoTypeEnv,
    constraint: &str,
    explain: &str,
) -> Box<Diagnostic> {
    let exp = env.display_name(expected);
    let act = env.display_name(actual);
    let mut diag = go1_error(
        file,
        span,
        code,
        "type_check",
        format!("expected {exp}, found {act} (go1/0.2 performs no implicit type conversion)"),
    );
    diag.expected = Some(Box::new(exp.into()));
    diag.actual = Some(Box::new(act.into()));
    diag.constraint_id = Some(constraint.to_owned());
    diag.explain_id = Some(explain.to_owned());
    diag.note.push(
        "no machine-applicable edit is offered because implicit conversion is disallowed in Go"
            .to_owned(),
    );
    diag
}

// --- local ---
#[derive(Clone)]
struct Local {
    slot: usize,
    ty: GoType,
    is_heap_cell: bool,
    is_param: bool,
    is_named_result: bool,
    declaration: Range<usize>,
    poison_root: Option<String>,
    read_count: usize,
    definitely_nil: bool,
    nil_assign_span: Option<Range<usize>>,
    definitely_closed: bool,
    close_span: Option<Range<usize>>,
}

impl Local {
    fn param(slot: usize, ty: GoType, is_heap_cell: bool, declaration: Range<usize>) -> Self {
        Self {
            slot,
            ty,
            is_heap_cell,
            is_param: true,
            is_named_result: false,
            declaration,
            poison_root: None,
            read_count: 0,
            definitely_nil: false,
            nil_assign_span: None,
            definitely_closed: false,
            close_span: None,
        }
    }

    fn named_result(slot: usize, ty: GoType, declaration: Range<usize>) -> Self {
        Self {
            slot,
            ty,
            is_heap_cell: false,
            is_param: false,
            is_named_result: true,
            declaration,
            poison_root: None,
            read_count: 1,
            definitely_nil: false,
            nil_assign_span: None,
            definitely_closed: false,
            close_span: None,
        }
    }

    fn variable(
        slot: usize,
        ty: GoType,
        is_heap_cell: bool,
        declaration: Range<usize>,
        definitely_nil: bool,
        nil_assign_span: Option<Range<usize>>,
    ) -> Self {
        Self {
            slot,
            ty,
            is_heap_cell,
            is_param: false,
            is_named_result: false,
            declaration,
            poison_root: None,
            read_count: 0,
            definitely_nil,
            nil_assign_span,
            definitely_closed: false,
            close_span: None,
        }
    }

    fn poisoned(slot: usize, declaration: Range<usize>, poison_root: Option<String>) -> Self {
        Self {
            slot,
            ty: GoType::Error,
            is_heap_cell: false,
            is_param: false,
            is_named_result: false,
            declaration,
            poison_root,
            read_count: 1,
            definitely_nil: false,
            nil_assign_span: None,
            definitely_closed: false,
            close_span: None,
        }
    }
}

struct LoopCtx {
    continue_block: Option<usize>,
    breaks: Vec<usize>,
    has_break: bool,
    label: Option<String>,
}

#[derive(Clone)]
struct Expr {
    span: Range<usize>,
    ty: Option<GoType>,
    multi: Vec<GoType>,
    kind: ExprKind,
}

type ClosureEnvSpec = (usize, GoType, Vec<(usize, GoType)>);

// --- lower_function_bag_fn ---
#[allow(clippy::too_many_arguments)]
pub(super) fn lower_function_bag<'a>(
    decl: &FunctionDecl<'a>,
    definitions: &BTreeMap<String, FunctionDecl<'a>>,
    indices: &BTreeMap<String, usize>,
    pkg_consts: &BTreeMap<String, ConstDef>,
    templates: &GenericTemplates<'a>,
    env: &mut GoTypeEnv,
    emit_ir: bool,
    facts: Option<&mut AnalysisFacts>,
    bag: &mut DiagnosticBag,
    recovery_steps: &mut usize,
) -> Option<FunctionIrV2> {
    let steps_in = *recovery_steps;
    match lower_function_impl(
        decl,
        definitions,
        indices,
        pkg_consts,
        templates,
        env,
        emit_ir,
        facts,
        Some(bag),
        steps_in,
    ) {
        Ok((ir, rem)) => {
            *recovery_steps = rem;
            ir
        }
        Err(err) => {
            bag.push_boxed(err);
            *recovery_steps = recovery_steps.saturating_sub(1);
            None
        }
    }
}

// --- lower_function_impl_fn ---
#[allow(clippy::too_many_arguments)]
fn lower_function_impl<'a>(
    decl: &FunctionDecl<'a>,
    definitions: &BTreeMap<String, FunctionDecl<'a>>,
    indices: &BTreeMap<String, usize>,
    pkg_consts: &BTreeMap<String, ConstDef>,
    templates: &GenericTemplates<'a>,
    env: &mut GoTypeEnv,
    emit_ir: bool,
    facts: Option<&mut AnalysisFacts>,
    mut bag: Option<&mut DiagnosticBag>,
    recovery_steps: usize,
) -> Go1Result<(Option<FunctionIrV2>, usize)> {
    if let Some(init_toks) = decl.synth_init {
        let source_len = init_toks.last().map_or(decl.name.span.end, |t| t.span.end);
        let mut lowerer = FnLowerer {
            cursor: Cursor::new(init_toks, decl.file, source_len),
            definitions,
            indices,
            pkg_consts,
            templates,
            env,
            results: &decl.results,
            function: &decl.canonical_name,
            facts,
            emit_ir,
            escaped: BTreeSet::new(),
            captured_in_closure: BTreeSet::new(),
            scopes: vec![BTreeMap::new()],
            local_consts: vec![BTreeMap::new()],
            loops: Vec::new(),
            blocks: Vec::new(),
            current_block: None,
            next_slot: 0,
            next_select_site: 0,
            iota: None,
            named_results: Vec::new(),
            bag: bag.as_deref_mut(),
            recovery_steps,
            expr_depth: DepthGuard::new(MAX_PARSE_DEPTH),
            block_depth: DepthGuard::new(MAX_PARSE_DEPTH),
            has_defer: false,
            recover_block: None,
            in_yield_range: false,
            pending_label: None,
        };
        if emit_ir {
            lowerer.current_block = Some(lowerer.new_block());
        }
        let target_ty = decl.results[0].clone();
        if init_toks.is_empty() {
            let ir_ty = lowerer.env.intern_ir(&target_ty);
            lowerer.emit(InstructionV2::ZeroInit(ir_ty));
        } else {
            let expr = lowerer.parse_expr(1)?;
            lowerer.emit_expr(&expr, &target_ty)?;
        }
        lowerer.end_block(TerminatorV2::Return { count: 1 });
        let rem = lowerer.recovery_steps;
        let results_ir = vec![lowerer.env.intern_ir(&target_ty)];
        return Ok((
            emit_ir.then(|| FunctionIrV2 {
                name: decl.canonical_name.clone(),
                params: Vec::new(),
                results: results_ir,
                entry: 0,
                blocks: lowerer.blocks,
            }),
            rem,
        ));
    }
    let source_len = decl.body.last().expect("body").span.end;
    let has_defer = decl.body.iter().any(|t| t.text == "defer");
    let (mut escaped, captured_in_closure) = collect_escaped_names(decl.body, env);
    if has_defer {
        for rname in decl.result_names.iter().flatten() {
            escaped.insert(rname.text.to_owned());
        }
    }
    let bag_err_before = bag.as_ref().map_or(0, |b| b.error_count());
    let mut lowerer = FnLowerer {
        cursor: Cursor::new(decl.body, decl.file, source_len),
        definitions,
        indices,
        pkg_consts,
        templates,
        env,
        results: &decl.results,
        function: &decl.canonical_name,
        facts,
        emit_ir,
        escaped,
        captured_in_closure,
        scopes: vec![BTreeMap::new()],
        local_consts: vec![BTreeMap::new()],
        loops: Vec::new(),
        blocks: Vec::new(),
        current_block: None,
        next_slot: decl.params.len(),
        next_select_site: 0,
        iota: None,
        named_results: Vec::new(),
        bag,
        recovery_steps,
        expr_depth: DepthGuard::new(MAX_PARSE_DEPTH),
        block_depth: DepthGuard::new(MAX_PARSE_DEPTH),
        has_defer,
        recover_block: None,
        in_yield_range: false,
        pending_label: None,
    };

    if emit_ir {
        lowerer.current_block = Some(lowerer.new_block());
    }

    for (slot, param) in decl.params.iter().enumerate() {
        let is_unnamed_recv = slot == 0
            && decl.receiver.is_some()
            && (param.name.text == "*" || lowerer.env.lookup_type(param.name.text).is_some());
        if param.name.text == "_" || is_unnamed_recv {
            continue;
        }
        let param_escapes = lowerer.escaped.contains(param.name.text);
        let (final_slot, is_heap_cell) = if param_escapes {
            let ptr_ty = GoType::Pointer(Box::new(param.ty.clone()));
            let ptr_ir = lowerer.env.intern_ir(&ptr_ty);
            let cell_slot = lowerer.new_local(&ptr_ty, param.name.span.clone())?;
            let sp = lowerer.span(&param.name.span);
            lowerer.emit(InstructionV2::HeapAllocAt {
                ptr_ty: ptr_ir,
                count_on_stack: false,
                source: sp.clone(),
            });
            lowerer.emit(InstructionV2::StoreLocal(cell_slot));
            lowerer.emit(InstructionV2::LoadLocal(cell_slot));
            lowerer.emit(InstructionV2::LoadLocal(slot));
            lowerer.emit(InstructionV2::StorePtrAt {
                ptr_ty: ptr_ir,
                volatile: false,
                atomic: false,
                source: sp,
            });
            (cell_slot, true)
        } else {
            (slot, false)
        };
        let local = Local::param(
            final_slot,
            param.ty.clone(),
            is_heap_cell,
            param.name.span.clone(),
        );
        if let Some(prev) = lowerer.scopes[0].insert(param.name.text.to_owned(), local) {
            let mut err = go1_error(
                decl.file,
                param.name.span.clone(),
                "E-GO1-BIND",
                "bind",
                format!("duplicate parameter {:?}", param.name.text),
            );
            err.anchor = Some(format!(
                "fn:{}/param:{}",
                decl.canonical_name, param.name.text
            ));
            err.related.push(RelatedSpan::new(
                decl.file,
                prev.declaration.start,
                prev.declaration.end,
                "first declared here",
            ));
            if lowerer.in_recovery_mode() {
                lowerer.push_diag(err);
                continue;
            }
            return Err(err);
        }
        if let Some(facts) = lowerer.facts.as_deref_mut() {
            facts.declare(
                param.name.text,
                decl.file,
                &param.name.span,
                EntityKind::ParameterV2(lowerer.env.display_name(&param.ty)),
            );
        }
    }

    // Bind named return parameters as zero-initialized locals in function scope
    for (rname_opt, rty) in decl.result_names.iter().zip(&decl.results) {
        if let Some(rtok) = rname_opt {
            lowerer.declare_local(rtok, rty.clone(), None)?;
            if let Some(loc) = lowerer.scopes[0].get_mut(rtok.text) {
                loc.is_named_result = true;
                loc.read_count += 1;
            }
            lowerer.named_results.push(rtok.text.to_owned());
        }
    }

    let terminates = lowerer.parse_block_contents()?;
    if let Some(root_scope) = lowerer.scopes.first().cloned() {
        lowerer.check_unused_scope(&root_scope)?;
    }
    let had_fn_errors = lowerer
        .bag
        .as_ref()
        .is_some_and(|b| b.error_count() > bag_err_before);
    if !terminates && !decl.results.is_empty() && !had_fn_errors && !lowerer.has_defer {
        let ret_list: Vec<String> = decl
            .results
            .iter()
            .map(|r| lowerer.env.display_name(r))
            .collect();
        let ret_s = ret_list.join(", ");
        let mut err = go1_error(
            decl.file,
            decl.body.last().expect("closing brace").span.clone(),
            "E-CHECK-MISSING-RETURN",
            "type_check",
            format!(
                "not all control paths in function {:?} return a value",
                decl.name.text
            ),
        );
        err.constraint_id = Some("return.paths".to_owned());
        err.anchor = Some(format!("fn:{}/return", decl.canonical_name));
        err.related.push(
            RelatedSpan::new(
                decl.file,
                decl.name.span.start,
                decl.name.span.end,
                format!("expected `{ret_s}` return value on all paths"),
            )
            .with_kind("declaration"),
        );
        *err.help = vec![format!(
            "add a `return` statement returning `{ret_s}` on all control-flow paths"
        )];
        if lowerer.in_recovery_mode() {
            lowerer.push_diag(err);
        } else {
            return Err(err);
        }
    }
    if decl.results.is_empty() && lowerer.current_block.is_some() {
        if lowerer.has_defer {
            let end_sp = decl.body.last().map_or(0..0, |t| t.span.clone());
            let src = lowerer.span(&end_sp);
            lowerer.emit(InstructionV2::DeferRun { source: src });
        }
        lowerer.end_block(TerminatorV2::Return { count: 0 });
    } else if !decl.results.is_empty() && lowerer.current_block.is_some() && lowerer.has_defer {
        // Function ends after panic() with defer: emit unreachable recover/return tail
        lowerer.emit_named_or_zero_return(&decl.body.last().map_or(0..0, |t| t.span.clone()));
    }

    let rem = lowerer.recovery_steps;
    let should_emit = lowerer.emit_ir && !had_fn_errors;
    let blocks = lowerer.blocks;
    let params = decl.params.iter().map(|p| env.intern_ir(&p.ty)).collect();
    let results = decl.results.iter().map(|r| env.intern_ir(r)).collect();

    Ok((
        should_emit.then(|| FunctionIrV2 {
            name: decl.canonical_name.clone(),
            params,
            results,
            entry: 0,
            blocks,
        }),
        rem,
    ))
}

// --- lower_instantiated_body ---
impl<'a> FnLowerer<'a, '_, '_, '_> {
    fn lower_instantiated_body(
        &mut self,
        file: &'a str,
        canonical_name: &str,
        params: &[(&'a Token<'a>, GoType)],
        results: &[GoType],
        result_names: &[Option<&'a Token<'a>>],
        body_tokens: &'a [Token<'a>],
    ) -> Go1Result<Option<FunctionIrV2>> {
        let end = body_tokens.last().map_or(0, |t| t.span.end);
        let (escaped, cap) = collect_escaped_names(body_tokens, self.env);
        let mut child = FnLowerer {
            cursor: Cursor::new(body_tokens, file, end),
            definitions: self.definitions,
            indices: self.indices,
            pkg_consts: self.pkg_consts,
            templates: self.templates,
            env: self.env,
            results,
            function: self.function,
            facts: None,
            emit_ir: self.emit_ir,
            escaped,
            captured_in_closure: cap,
            scopes: vec![BTreeMap::new()],
            local_consts: vec![BTreeMap::new()],
            loops: Vec::new(),
            blocks: Vec::new(),
            current_block: None,
            next_slot: params.len(),
            next_select_site: 0,
            iota: None,
            named_results: Vec::new(),
            bag: None,
            recovery_steps: 0,
            expr_depth: self.expr_depth,
            block_depth: self.block_depth,
            has_defer: false,
            recover_block: None,
            in_yield_range: false,
            pending_label: None,
        };
        if child.emit_ir {
            child.current_block = Some(child.new_block());
        }
        for (slot, (ptok, pty)) in params.iter().enumerate() {
            let (final_slot, is_heap_cell) = if child.escaped.contains(ptok.text) {
                let ptr_ty = GoType::Pointer(Box::new(pty.clone()));
                let ptr_ir = child.env.intern_ir(&ptr_ty);
                let cell_slot = child.new_local(&ptr_ty, ptok.span.clone())?;
                let sp = child.span(&ptok.span);
                child.emit(InstructionV2::HeapAllocAt {
                    ptr_ty: ptr_ir,
                    count_on_stack: false,
                    source: sp.clone(),
                });
                child.emit(InstructionV2::StoreLocal(cell_slot));
                child.emit(InstructionV2::LoadLocal(cell_slot));
                child.emit(InstructionV2::LoadLocal(slot));
                child.emit(InstructionV2::StorePtrAt {
                    ptr_ty: ptr_ir,
                    volatile: false,
                    atomic: false,
                    source: sp,
                });
                (cell_slot, true)
            } else {
                (slot, false)
            };
            child.scopes[0].insert(
                ptok.text.to_owned(),
                Local::param(final_slot, pty.clone(), is_heap_cell, ptok.span.clone()),
            );
        }
        // Declare zero-initialized named return variables if present
        if result_names.iter().all(Option::is_some) && !result_names.is_empty() {
            for (opt_tok, rty) in result_names.iter().zip(results) {
                let rtok = opt_tok.expect("named result");
                let slot = child.new_local(rty, rtok.span.clone())?;
                let ir_ty = child.env.intern_ir(rty);
                child.emit(InstructionV2::ZeroInit(ir_ty));
                child.emit(InstructionV2::StoreLocal(slot));
                child.scopes[0].insert(
                    rtok.text.to_owned(),
                    Local::named_result(slot, rty.clone(), rtok.span.clone()),
                );
                child.named_results.push(rtok.text.to_owned());
            }
        }
        let terminates = child.parse_block_contents()?;
        if !terminates && !results.is_empty() {
            return Err(go1_error(
                file,
                body_tokens.last().expect("brace").span.clone(),
                "E-CHECK-MISSING-RETURN",
                "type_check",
                format!("generic function {canonical_name:?} can end without returning"),
            ));
        }
        if results.is_empty() && child.current_block.is_some() {
            child.end_block(TerminatorV2::Return { count: 0 });
        }
        let blocks = child.blocks;
        let ir_params = params.iter().map(|(_, t)| self.env.intern_ir(t)).collect();
        let ir_results = results.iter().map(|r| self.env.intern_ir(r)).collect();
        Ok(self.emit_ir.then(|| FunctionIrV2 {
            name: canonical_name.to_owned(),
            params: ir_params,
            results: ir_results,
            entry: 0,
            blocks,
        }))
    }

    fn parse_bracket_expr(&mut self, open_span: Range<usize>) -> Go1Result<Expr> {
        if self.cursor.consume("]") {
            let elem_ty = self.cursor.expect_type(self.env)?;
            let slice_ty = GoType::Slice(Box::new(elem_ty.clone()));
            self.env.intern_ir(&slice_ty);
            if self.cursor.consume("(") {
                let inner = self.parse_expr(1)?;
                let end = self
                    .cursor
                    .peek()
                    .map_or(self.cursor.source_len, |t| t.span.end);
                self.cursor.expect(")")?;
                return self.check_conversion(slice_ty, inner, open_span.start..end);
            }
            self.cursor.expect("{")?;
            let mut elems = Vec::new();
            while !self.cursor.consume("}") {
                if self.cursor.consume(";") {
                    continue;
                }
                let e = self.parse_composite_element(&elem_ty)?;
                self.check_assignable(&e, &elem_ty, None, "E-TYPE-ARRAY-INIT")?;
                elems.push(e);
                if self.cursor.consume("}") {
                    break;
                }
                self.cursor.expect(",")?;
                let _ = self.cursor.consume(";");
            }
            return Ok(Expr {
                span: open_span,
                ty: Some(slice_ty.clone()),
                multi: Vec::new(),
                kind: ExprKind::SliceLit { slice_ty, elems },
            });
        }
        let inferred = self.cursor.consume("...");
        let declared_len = if inferred {
            None
        } else {
            let ltok = self
                .cursor
                .tokens
                .next()
                .ok_or_else(|| self.cursor.error("expected array length"))?;
            Some(parse_go_array_len(ltok, self.cursor.file)?)
        };
        self.cursor.expect("]")?;
        let elem_ty = self.cursor.expect_type(self.env)?;
        self.cursor.expect("{")?;
        let mut elems = Vec::new();
        while !self.cursor.consume("}") {
            if self.cursor.consume(";") {
                continue;
            }
            let e = self.parse_composite_element(&elem_ty)?;
            self.check_assignable(&e, &elem_ty, None, "E-TYPE-ARRAY-INIT")?;
            elems.push(e);
            if self.cursor.consume("}") {
                break;
            }
            self.cursor.expect(",")?;
            let _ = self.cursor.consume(";");
        }
        let final_len = match declared_len {
            Some(n) => {
                if (elems.len() as u64) > n {
                    return Err(go1_error(
                        self.cursor.file,
                        open_span,
                        "E-TYPE-ARRAY-INIT",
                        "type_check",
                        format!(
                            "array literal has {} elements but declared length is {n}",
                            elems.len()
                        ),
                    ));
                }
                n
            }
            None => elems.len() as u64,
        };
        let arr_ty = GoType::Array(Box::new(elem_ty), final_len);
        self.env.intern_ir(&arr_ty);
        Ok(Expr {
            span: open_span,
            ty: Some(arr_ty.clone()),
            multi: Vec::new(),
            kind: ExprKind::ArrayLit {
                array_ty: arr_ty,
                elems,
            },
        })
    }
}

// --- max_parse_depth ---
const MAX_PARSE_DEPTH: usize = 48;

pub(super) fn infer_pkg_var_type<'a>(
    file: &'a str,
    tokens: &'a [Token<'a>],
    definitions: &BTreeMap<String, FunctionDecl<'a>>,
    pkg_consts: &BTreeMap<String, ConstDef>,
    templates: &GenericTemplates<'a>,
    env: &mut GoTypeEnv,
    decl_span: Range<usize>,
) -> Go1Result<GoType> {
    let indices: BTreeMap<String, usize> = definitions
        .keys()
        .enumerate()
        .map(|(i, k)| (k.clone(), i))
        .collect();
    let end = tokens.last().map_or(decl_span.end, |t| t.span.end);
    let mut lowerer = FnLowerer {
        cursor: Cursor::new(tokens, file, end),
        definitions,
        indices: &indices,
        pkg_consts,
        templates,
        env,
        results: &[],
        function: "<var>",
        facts: None,
        emit_ir: false,
        escaped: BTreeSet::new(),
        captured_in_closure: BTreeSet::new(),
        scopes: vec![BTreeMap::new()],
        local_consts: vec![BTreeMap::new()],
        loops: Vec::new(),
        blocks: Vec::new(),
        current_block: None,
        next_slot: 0,
        next_select_site: 0,
        iota: None,
        named_results: Vec::new(),
        bag: None,
        recovery_steps: 0,
        expr_depth: DepthGuard::new(MAX_PARSE_DEPTH),
        block_depth: DepthGuard::new(MAX_PARSE_DEPTH),
        has_defer: false,
        recover_block: None,
        in_yield_range: false,
        pending_label: None,
    };
    let expr = lowerer.parse_expr(1)?;
    if let Some(ty) = expr.ty {
        Ok(ty)
    } else if let ExprKind::Const(c) = expr.kind {
        Ok(c.default_go_type())
    } else {
        Err(go1_error(
            file,
            decl_span,
            "E-GO1-TYPE",
            "type_check",
            "cannot infer package-level variable type",
        ))
    }
}

pub(super) fn eval_const_tokens(
    file: &str,
    tokens: &[Token<'_>],
    annotated_ty: Option<GoType>,
    iota: i64,
    pkg_consts: &BTreeMap<String, ConstDef>,
    env: &mut GoTypeEnv,
    decl_span: Range<usize>,
) -> Go1Result<ConstDef> {
    let empty_defs = BTreeMap::new();
    let empty_idx = BTreeMap::new();
    let empty_tpl = GenericTemplates::default();
    let end = tokens.last().map_or(decl_span.end, |t| t.span.end);
    let mut lowerer = FnLowerer {
        cursor: Cursor::new(tokens, file, end),
        definitions: &empty_defs,
        indices: &empty_idx,
        pkg_consts,
        templates: &empty_tpl,
        env,
        results: &[],
        function: "<const>",
        facts: None,
        emit_ir: false,
        escaped: BTreeSet::new(),
        captured_in_closure: BTreeSet::new(),
        scopes: vec![BTreeMap::new()],
        local_consts: vec![BTreeMap::new()],
        loops: Vec::new(),
        blocks: Vec::new(),
        current_block: None,
        next_slot: 0,
        next_select_site: 0,
        iota: Some(iota),
        named_results: Vec::new(),
        bag: None,
        recovery_steps: 0,
        expr_depth: DepthGuard::new(MAX_PARSE_DEPTH),
        block_depth: DepthGuard::new(MAX_PARSE_DEPTH),
        has_defer: false,
        recover_block: None,
        in_yield_range: false,
        pending_label: None,
    };
    let expr = lowerer.parse_expr(1)?;
    if lowerer.cursor.peek().is_some() {
        return Err(lowerer
            .cursor
            .error("unexpected token in constant expression"));
    }
    let val = match expr.kind {
        ExprKind::Const(v) => v,
        _ => {
            return Err(go1_error(
                file,
                expr.span,
                "E-GO1-CONST",
                "type_check",
                "initializer is not a constant expression",
            ));
        }
    };
    let final_ty = match (annotated_ty, expr.ty) {
        (Some(expected), Some(actual)) => {
            if expected != actual {
                return Err(type_mismatch(
                    file,
                    expr.span,
                    "E-TYPE-ASSIGN",
                    &expected,
                    &actual,
                    lowerer.env,
                    "go1/0.2.assign.exact-type",
                    "type.assign.exact",
                ));
            }
            Some(expected)
        }
        (Some(expected), None) => {
            validate_const_representable(
                file,
                &expr.span,
                &val,
                &expected,
                lowerer.env,
                "E-TYPE-ASSIGN",
            )?;
            Some(expected)
        }
        (None, actual) => actual,
    };
    Ok(ConstDef {
        ty: final_ty,
        value: val,
        file: file.to_owned(),
        span: decl_span,
    })
}

fn collect_escaped_names(
    tokens: &[Token<'_>],
    env: &GoTypeEnv,
) -> (BTreeSet<String>, BTreeSet<String>) {
    let mut escaped = BTreeSet::new();
    let mut captured_in_closure = BTreeSet::new();
    let mut i = 0;
    while i < tokens.len() {
        if tokens[i].text == "&" {
            let mut j = i + 1;
            while tokens.get(j).is_some_and(|t| t.text == "(") {
                j += 1;
            }
            if let Some(tok) = tokens.get(j) {
                if is_identifier(tok.text) {
                    escaped.insert(tok.text.to_owned());
                }
            }
        } else if tokens[i].text == "func" {
            // Find matching `{ ... }` of closure literal and collect identifiers inside it
            let mut k = i + 1;
            let mut pdepth = 0_usize;
            while k < tokens.len() {
                match tokens[k].text {
                    "(" => pdepth += 1,
                    ")" => pdepth = pdepth.saturating_sub(1),
                    "{" if pdepth == 0 => break,
                    _ => {}
                }
                k += 1;
            }
            if k < tokens.len() && tokens[k].text == "{" {
                let mut bdepth = 1_usize;
                k += 1;
                while k < tokens.len() && bdepth > 0 {
                    match tokens[k].text {
                        "{" => bdepth += 1,
                        "}" => bdepth -= 1,
                        id if is_identifier(id) => {
                            captured_in_closure.insert(id.to_owned());
                            escaped.insert(id.to_owned());
                        }
                        _ => {}
                    }
                    k += 1;
                }
            }
        } else if tokens[i].text == "range" {
            // Go 1.23 range-over-func lowers body into a yield closure; escape outer locals referenced inside body.
            let mut k = i + 1;
            let mut pdepth = 0_usize;
            while k < tokens.len() {
                match tokens[k].text {
                    "(" | "[" => pdepth += 1,
                    ")" | "]" => pdepth = pdepth.saturating_sub(1),
                    "{" if pdepth == 0 => break,
                    _ => {}
                }
                k += 1;
            }
            if k < tokens.len() && tokens[k].text == "{" {
                let mut bdepth = 1_usize;
                k += 1;
                while k < tokens.len() && bdepth > 0 {
                    match tokens[k].text {
                        "{" => bdepth += 1,
                        "}" => bdepth -= 1,
                        id if is_identifier(id) => {
                            captured_in_closure.insert(id.to_owned());
                            escaped.insert(id.to_owned());
                        }
                        _ => {}
                    }
                    k += 1;
                }
            }
        } else if is_identifier(tokens[i].text)
            && tokens.get(i + 1).is_some_and(|t| t.text == ".")
            && tokens.get(i + 2).is_some_and(|t| is_identifier(t.text))
            && tokens.get(i + 3).is_some_and(|t| t.text == "(")
        {
            let mname = tokens[i + 2].text;
            if env
                .methods
                .iter()
                .any(|((_, mn), info)| mn == mname && info.is_ptr_recv)
            {
                escaped.insert(tokens[i].text.to_owned());
            }
        }
        i += 1;
    }
    (escaped, captured_in_closure)
}

// --- parse_call ---
impl<'a> FnLowerer<'a, '_, '_, '_> {
    fn parse_call(&mut self, name: &Token<'a>) -> Go1Result<Expr> {
        let Some(callee) = self.definitions.get(name.text) else {
            return Err(go1_error(
                self.cursor.file,
                name.span.clone(),
                "E-GO1-BIND",
                "bind",
                format!("unknown function {:?}", name.text),
            ));
        };
        let is_variadic = callee.variadic;
        let param_tys: Vec<GoType> = callee.params.iter().map(|p| p.ty.clone()).collect();
        let param_spans: Vec<(&str, Range<usize>)> = callee
            .params
            .iter()
            .map(|p| (callee.file, p.name.span.clone()))
            .collect();
        let callee_results = callee.results.clone();
        let mut raw_args = Vec::new();
        let mut spread_last = false;
        let closing = loop {
            if let Some(t) = self.cursor.peek().filter(|t| t.text == ")") {
                self.cursor.tokens.next();
                break t;
            }
            raw_args.push(self.parse_expr(1)?);
            if self.cursor.consume("...") {
                spread_last = true;
            }
            if self.cursor.peek().is_none_or(|t| t.text != ")") {
                self.cursor.expect(",")?;
            }
        };
        let span = name.span.start..closing.span.end;
        let args = if is_variadic && !param_tys.is_empty() {
            let fixed = param_tys.len() - 1;
            let var_slice_ty = param_tys[fixed].clone();
            let GoType::Slice(var_elem_ty) = self.env.underlying(&var_slice_ty).clone() else {
                unreachable!()
            };
            if spread_last {
                if raw_args.len() != param_tys.len() {
                    return Err(go1_error(
                        self.cursor.file,
                        span,
                        "E-GO1-CALL-ARITY",
                        "type_check",
                        format!(
                            "function {:?} expects {} arguments with `...`, found {}",
                            name.text,
                            param_tys.len(),
                            raw_args.len()
                        ),
                    ));
                }
                let mut out = Vec::with_capacity(raw_args.len());
                for (arg, pty) in raw_args.into_iter().zip(&param_tys) {
                    let arg = self.resolve_generic_func_ref(arg, pty)?;
                    self.check_assignable(&arg, pty, None, "E-TYPE-ARGUMENT")?;
                    out.push(arg);
                }
                out
            } else {
                if raw_args.len() < fixed {
                    return Err(go1_error(
                        self.cursor.file,
                        span,
                        "E-GO1-CALL-ARITY",
                        "type_check",
                        format!(
                            "function {:?} expects at least {fixed} arguments, found {}",
                            name.text,
                            raw_args.len()
                        ),
                    ));
                }
                let mut out = Vec::with_capacity(param_tys.len());
                let mut rest = Vec::new();
                for (idx, arg) in raw_args.into_iter().enumerate() {
                    if idx < fixed {
                        let arg = self.resolve_generic_func_ref(arg, &param_tys[idx])?;
                        self.check_assignable(&arg, &param_tys[idx], None, "E-TYPE-ARGUMENT")?;
                        out.push(arg);
                    } else {
                        let arg = self.resolve_generic_func_ref(arg, &var_elem_ty)?;
                        self.check_assignable(&arg, &var_elem_ty, None, "E-TYPE-ARGUMENT")?;
                        rest.push(arg);
                    }
                }
                out.push(Expr {
                    span: span.clone(),
                    ty: Some(var_slice_ty.clone()),
                    multi: Vec::new(),
                    kind: ExprKind::SliceLit {
                        slice_ty: var_slice_ty,
                        elems: rest,
                    },
                });
                out
            }
        } else {
            if raw_args.len() != param_tys.len() {
                let mut err = go1_error(
                    self.cursor.file,
                    span,
                    "E-GO1-CALL-ARITY",
                    "type_check",
                    format!(
                        "function {:?} expects {} arguments, found {}",
                        name.text,
                        param_tys.len(),
                        raw_args.len()
                    ),
                );
                err.expected = Some(Box::new(param_tys.len().into()));
                err.actual = Some(Box::new(raw_args.len().into()));
                return Err(err);
            }
            let mut out = Vec::with_capacity(raw_args.len());
            for (arg_idx, (arg, pty)) in raw_args.into_iter().zip(&param_tys).enumerate() {
                let arg = self.resolve_generic_func_ref(arg, pty)?;
                if let Err(mut err) = self.check_assignable(&arg, pty, None, "E-TYPE-ARGUMENT") {
                    err.anchor = Some(format!(
                        "fn:{}/call:{}/arg:{arg_idx}",
                        self.function, name.text
                    ));
                    let (pfile, psp) = &param_spans[arg_idx];
                    err.related.push(
                        RelatedSpan::new(*pfile, psp.start, psp.end, "parameter declared here")
                            .with_kind("parameter"),
                    );
                    if self.in_recovery_mode() {
                        self.push_diag(err);
                        out.push(arg);
                        continue;
                    }
                    return Err(err);
                }
                out.push(arg);
            }
            out
        };
        if let Some(facts) = self.facts.as_deref_mut() {
            facts.call(self.cursor.file, &name.span, self.function, name.text);
        }
        let (ty, multi) = match callee_results.as_slice() {
            [] => (Some(GoType::Unit), Vec::new()),
            [single] => (Some(single.clone()), Vec::new()),
            many => (None, many.to_vec()),
        };
        Ok(Expr {
            span,
            ty,
            multi,
            kind: ExprKind::Call {
                function: self.indices[name.text],
                args,
            },
        })
    }

    fn check_conversion(
        &mut self,
        target: GoType,
        inner: Expr,
        span: Range<usize>,
    ) -> Go1Result<Expr> {
        let inner = self.resolve_generic_func_ref(inner, &target)?;
        if inner.is_poisoned() || target.is_poisoned() {
            let (root, rec) = inner.poison_info();
            return Ok(Expr::error_expr(span, root, rec));
        }
        let tgt_u = self.env.underlying(&target);
        let is_bytes_slice = |t: &GoType| matches!(t, GoType::Slice(e) if **e == GoType::Uint8);
        let is_runes_slice = |t: &GoType| matches!(t, GoType::Slice(e) if **e == GoType::Int32);
        if let ExprKind::Const(ref val) = inner.kind {
            if inner.ty.is_none() {
                let is_runtime_str_conv = (matches!(val, ConstValue::Str(_))
                    && (is_bytes_slice(tgt_u) || is_runes_slice(tgt_u)))
                    || (matches!(val, ConstValue::Int(_) | ConstValue::Rune(_))
                        && *tgt_u == GoType::String);
                if !is_runtime_str_conv {
                    validate_const_representable(
                        self.cursor.file,
                        &span,
                        val,
                        &target,
                        self.env,
                        "E-TYPE-CONVERSION",
                    )?;
                    return Ok(Expr {
                        span,
                        ty: Some(target),
                        multi: Vec::new(),
                        kind: ExprKind::Const(val.clone()),
                    });
                }
            }
        }
        let src_ty = inner.concrete_ty();
        if src_ty == target {
            return Ok(Expr {
                span,
                ty: Some(target),
                multi: Vec::new(),
                kind: inner.kind,
            });
        }
        let src_u = self.env.underlying(&src_ty);
        let valid = src_u == tgt_u
            || ((src_u.is_integer() || src_u.is_float())
                && (tgt_u.is_integer() || tgt_u.is_float()))
            || (src_u.is_complex() && tgt_u.is_complex())
            || (*src_u == GoType::String && (is_bytes_slice(tgt_u) || is_runes_slice(tgt_u)))
            || (*tgt_u == GoType::String
                && (is_bytes_slice(src_u) || is_runes_slice(src_u) || src_u.is_integer()));
        if !valid {
            return Err(type_mismatch(
                self.cursor.file,
                span,
                "E-TYPE-CONVERSION",
                &target,
                &src_ty,
                self.env,
                "go1/0.2.conversion.explicit",
                "type.conversion.go_explicit",
            ));
        }
        Ok(Expr {
            span,
            ty: Some(target.clone()),
            multi: Vec::new(),
            kind: ExprKind::Convert {
                target,
                inner: Box::new(inner),
            },
        })
    }
}

// --- parse_call_arg_list ---
impl<'a> FnLowerer<'a, '_, '_, '_> {
    fn parse_call_arg_list(
        &mut self,
        param_tys: &[GoType],
        callee_span: &Range<usize>,
    ) -> Go1Result<(Vec<Expr>, usize)> {
        self.parse_call_arg_list_variadic(param_tys, false, callee_span)
    }

    fn parse_call_arg_list_variadic(
        &mut self,
        param_tys: &[GoType],
        variadic: bool,
        callee_span: &Range<usize>,
    ) -> Go1Result<(Vec<Expr>, usize)> {
        let mut raw_args = Vec::new();
        let mut spread_last = false;
        let closing = loop {
            if let Some(t) = self.cursor.peek().filter(|t| t.text == ")") {
                self.cursor.tokens.next();
                break t;
            }
            let arg = self.parse_expr(1)?;
            let is_spread = self.cursor.consume("...");
            raw_args.push(arg);
            if is_spread {
                spread_last = true;
            }
            if self.cursor.peek().is_none_or(|t| t.text != ")") {
                self.cursor.expect(",")?;
            }
        };
        let call_span = callee_span.start..closing.span.end;
        if variadic && !param_tys.is_empty() {
            let fixed = param_tys.len() - 1;
            let var_slice_ty = param_tys[fixed].clone();
            let GoType::Slice(var_elem_ty) = self.env.underlying(&var_slice_ty).clone() else {
                unreachable!("variadic parameter is always a slice")
            };
            if spread_last {
                if raw_args.len() != param_tys.len() {
                    return Err(go1_error(
                        self.cursor.file,
                        call_span,
                        "E-GO1-CALL-ARITY",
                        "type_check",
                        format!(
                            "expected {} arguments with `...`, found {}",
                            param_tys.len(),
                            raw_args.len()
                        ),
                    ));
                }
                let mut out = Vec::with_capacity(raw_args.len());
                for (arg, pty) in raw_args.into_iter().zip(param_tys) {
                    let arg = self.resolve_generic_func_ref(arg, pty)?;
                    self.check_assignable(&arg, pty, None, "E-TYPE-ARGUMENT")?;
                    out.push(arg);
                }
                return Ok((out, closing.span.end));
            }
            if raw_args.len() < fixed {
                return Err(go1_error(
                    self.cursor.file,
                    call_span,
                    "E-GO1-CALL-ARITY",
                    "type_check",
                    format!(
                        "expected at least {fixed} arguments, found {}",
                        raw_args.len()
                    ),
                ));
            }
            let mut out = Vec::with_capacity(param_tys.len());
            let mut rest_elems = Vec::new();
            for (idx, arg) in raw_args.into_iter().enumerate() {
                if idx < fixed {
                    let arg = self.resolve_generic_func_ref(arg, &param_tys[idx])?;
                    self.check_assignable(&arg, &param_tys[idx], None, "E-TYPE-ARGUMENT")?;
                    out.push(arg);
                } else {
                    let arg = self.resolve_generic_func_ref(arg, &var_elem_ty)?;
                    self.check_assignable(&arg, &var_elem_ty, None, "E-TYPE-ARGUMENT")?;
                    rest_elems.push(arg);
                }
            }
            out.push(Expr {
                span: call_span,
                ty: Some(var_slice_ty.clone()),
                multi: Vec::new(),
                kind: ExprKind::SliceLit {
                    slice_ty: var_slice_ty,
                    elems: rest_elems,
                },
            });
            return Ok((out, closing.span.end));
        }
        if raw_args.len() != param_tys.len() {
            return Err(go1_error(
                self.cursor.file,
                call_span,
                "E-GO1-CALL-ARITY",
                "type_check",
                format!(
                    "expected {} arguments, found {}",
                    param_tys.len(),
                    raw_args.len()
                ),
            ));
        }
        let mut out = Vec::with_capacity(raw_args.len());
        for (arg, pty) in raw_args.into_iter().zip(param_tys) {
            let arg = self.resolve_generic_func_ref(arg, pty)?;
            self.check_assignable(&arg, pty, None, "E-TYPE-ARGUMENT")?;
            out.push(arg);
        }
        Ok((out, closing.span.end))
    }

    fn parse_indirect_call(&mut self, callee: Expr) -> Go1Result<Expr> {
        let fty = callee.concrete_ty();
        let GoType::Func { params, results } = self.env.underlying(&fty).clone() else {
            return Err(go1_error(
                self.cursor.file,
                callee.span,
                "E-TYPE-CALL",
                "type_check",
                format!(
                    "cannot call non-function type {}",
                    self.env.display_name(&fty)
                ),
            ));
        };
        let (args, end) = self.parse_call_arg_list(&params, &callee.span)?;
        let (ty, multi) = match results.as_slice() {
            [] => (Some(GoType::Unit), Vec::new()),
            [single] => (Some(single.clone()), Vec::new()),
            many => (None, many.to_vec()),
        };
        Ok(Expr {
            span: callee.span.start..end,
            ty,
            multi,
            kind: ExprKind::CallIndirect {
                callee: Box::new(callee),
                func_ty: fty,
                args,
            },
        })
    }

    fn parse_primary(&mut self) -> Go1Result<Expr> {
        if self.expr_depth.depth() >= MAX_PARSE_DEPTH {
            return Err(self
                .cursor
                .error("expression nesting exceeds maximum depth"));
        }
        let tok = self
            .cursor
            .tokens
            .next()
            .ok_or_else(|| self.cursor.error("expected expression"))?;
        if tok.text == "(" {
            let start = tok.span.start;
            let mut inner = self.parse_expr(1)?;
            let end = self
                .cursor
                .peek()
                .map_or(self.cursor.source_len, |t| t.span.end);
            self.cursor.expect(")")?;
            inner.span = start..end;
            return Ok(inner);
        }
        self.parse_primary_non_paren(tok)
    }
}

// --- parse_closure_literal ---
impl<'a> FnLowerer<'a, '_, '_, '_> {
    fn parse_closure_literal(&mut self, start_span: Range<usize>) -> Go1Result<Expr> {
        self.cursor.expect("(")?;
        let mut param_tokens: Vec<(&'a Token<'a>, GoType)> = Vec::new();
        while !self.cursor.consume(")") {
            let mut names = vec![self.cursor.expect_identifier()?];
            while self.cursor.consume(",") {
                names.push(self.cursor.expect_identifier()?);
            }
            let ty = self.cursor.expect_type(self.env)?;
            for n in names {
                param_tokens.push((n, ty.clone()));
            }
            if self.cursor.consume(")") {
                break;
            }
            self.cursor.expect(",")?;
        }
        let mut results = Vec::new();
        let mut result_names: Vec<Option<&'a Token<'a>>> = Vec::new();
        if self.cursor.consume("(") {
            while !self.cursor.consume(")") {
                let mut rnames: Vec<&'a Token<'a>> = Vec::new();
                let saved = self.cursor.clone();
                if let Some(first) = self.cursor.peek() {
                    if is_identifier(first.text)
                        && GoType::from_builtin_name(first.text).is_none()
                        && self.env.lookup_type(first.text).is_none()
                        && !self.templates.types.contains_key(first.text)
                    {
                        while self.cursor.peek().is_some_and(|t| is_identifier(t.text)) {
                            rnames.push(self.cursor.tokens.next().unwrap());
                            if !self.cursor.consume(",") {
                                break;
                            }
                        }
                        if self
                            .cursor
                            .peek()
                            .is_some_and(|t| t.text != ")" && t.text != ",")
                        {
                            // named return parameter(s)
                        } else {
                            self.cursor = saved;
                            rnames.clear();
                        }
                    }
                }
                let ty = self
                    .consume_type_with_generics()?
                    .ok_or_else(|| self.cursor.error("expected closure return type"))?;
                if rnames.is_empty() {
                    results.push(ty);
                    result_names.push(None);
                } else {
                    for rn in rnames {
                        results.push(ty.clone());
                        result_names.push(Some(rn));
                    }
                }
                if self.cursor.consume(")") {
                    break;
                }
                self.cursor.expect(",")?;
            }
        } else if let Some(ty) = self.consume_type_with_generics()? {
            results.push(ty);
            result_names.push(None);
        }

        // Capture body token slice `{ ... }`
        let remaining = self.cursor.tokens.as_slice();
        self.cursor.expect("{")?;
        let mut depth = 1_usize;
        while depth != 0 {
            let tok = self
                .cursor
                .tokens
                .next()
                .ok_or_else(|| self.cursor.error("expected '}' in closure literal"))?;
            match tok.text {
                "{" => depth += 1,
                "}" => depth -= 1,
                _ => {}
            }
        }
        let body_tokens = &remaining[..remaining.len() - self.cursor.tokens.len()];
        let end = body_tokens.last().map_or(start_span.end, |t| t.span.end);

        // Free outer variables referenced inside the closure body
        let param_names: BTreeSet<&str> = param_tokens
            .iter()
            .map(|(t, _)| t.text)
            .chain(result_names.iter().flatten().map(|t| t.text))
            .collect();
        let captured = self.capture_free_vars(body_tokens, &param_names);

        // Build the optional capture environment struct `*CaptureEnv`
        let (env_struct, env_ptr_ty) = self.build_capture_env(&captured, &start_span);

        let func_ty = GoType::Func {
            params: param_tokens.iter().map(|(_, ty)| ty.clone()).collect(),
            results: results.clone(),
        };
        self.env.intern_ir(&func_ty);

        // Lower closure body with child FnLowerer
        let (child_escaped, child_cap) = collect_escaped_names(body_tokens, self.env);
        let param_offset = usize::from(env_ptr_ty.is_some());
        let closure_name = format!(
            "__closure${}${}",
            self.function,
            self.env.extra_functions.len()
        );
        let mut child = FnLowerer {
            cursor: Cursor::new(body_tokens, self.cursor.file, end),
            definitions: self.definitions,
            indices: self.indices,
            pkg_consts: self.pkg_consts,
            templates: self.templates,
            env: self.env,
            results: &results,
            function: self.function,
            facts: None,
            emit_ir: self.emit_ir,
            escaped: child_escaped,
            captured_in_closure: child_cap,
            scopes: vec![BTreeMap::new()],
            local_consts: vec![BTreeMap::new()],
            loops: Vec::new(),
            blocks: Vec::new(),
            current_block: None,
            next_slot: param_offset + param_tokens.len(),
            next_select_site: 0,
            iota: None,
            named_results: Vec::new(),
            bag: None,
            recovery_steps: 0,
            expr_depth: self.expr_depth,
            block_depth: self.block_depth,
            has_defer: false,
            recover_block: None,
            in_yield_range: false,
            pending_label: None,
        };
        if child.emit_ir {
            child.current_block = Some(child.new_block());
        }
        for (rname_opt, rty) in result_names.iter().zip(&results) {
            if let Some(rtok) = rname_opt {
                child.declare_local(rtok, rty.clone(), None)?;
                child.named_results.push(rtok.text.to_owned());
            }
        }
        // Unpack captured cell pointers from env_ptr (slot 0) into child locals
        if let Some(ref ept) = env_ptr_ty {
            let ept_ir = child.env.intern_ir(ept);
            for (idx, (cname, outer_loc)) in captured.iter().enumerate() {
                let cptr_ty = GoType::Pointer(Box::new(outer_loc.ty.clone()));
                let cptr_ir = child.env.intern_ir(&cptr_ty);
                let cell_slot = child.new_local(&cptr_ty, start_span.clone())?;
                child.emit(InstructionV2::LoadLocal(0));
                child.emit(InstructionV2::FieldPtr {
                    ptr_ty: ept_ir,
                    field_idx: idx,
                    out_ptr_ty: cptr_ir,
                });
                let ptr_to_cptr = child.env.intern_ir(&GoType::Pointer(Box::new(cptr_ty)));
                let _ = ptr_to_cptr;
                // Wait: FieldPtr yields *(*T) i.e. pointer to the field storing *T!
                let field_ptr_ty =
                    GoType::Pointer(Box::new(GoType::Pointer(Box::new(outer_loc.ty.clone()))));
                let field_ptr_ir = child.env.intern_ir(&field_ptr_ty);
                // Replace last FieldPtr out_ptr_ty with field_ptr_ir
                if let Some(blk_idx) = child.current_block {
                    if let Some(InstructionV2::FieldPtr { out_ptr_ty, .. }) =
                        child.blocks[blk_idx].instructions.last_mut()
                    {
                        *out_ptr_ty = field_ptr_ir;
                    }
                }
                child.emit(InstructionV2::LoadPtrAt {
                    ptr_ty: field_ptr_ir,
                    volatile: false,
                    atomic: false,
                    source: child.span(&start_span),
                });
                child.emit(InstructionV2::StoreLocal(cell_slot));
                child.scopes[0].insert(
                    cname.clone(),
                    Local::param(
                        cell_slot,
                        outer_loc.ty.clone(),
                        true,
                        outer_loc.declaration.clone(),
                    ),
                );
            }
        }
        // Bind closure parameters
        for (i, (ptok, pty)) in param_tokens.iter().enumerate() {
            let pslot = param_offset + i;
            let final_slot = if child.escaped.contains(ptok.text) {
                let ptr_ty = GoType::Pointer(Box::new(pty.clone()));
                let ptr_ir = child.env.intern_ir(&ptr_ty);
                let cell_slot = child.new_local(&ptr_ty, ptok.span.clone())?;
                let sp = child.span(&ptok.span);
                child.emit(InstructionV2::HeapAllocAt {
                    ptr_ty: ptr_ir,
                    count_on_stack: false,
                    source: sp.clone(),
                });
                child.emit(InstructionV2::StoreLocal(cell_slot));
                child.emit(InstructionV2::LoadLocal(cell_slot));
                child.emit(InstructionV2::LoadLocal(pslot));
                child.emit(InstructionV2::StorePtrAt {
                    ptr_ty: ptr_ir,
                    volatile: false,
                    atomic: false,
                    source: sp,
                });
                (cell_slot, true)
            } else {
                (pslot, false)
            };
            child.scopes[0].insert(
                ptok.text.to_owned(),
                Local::param(final_slot.0, pty.clone(), final_slot.1, ptok.span.clone()),
            );
        }
        let terminates = child.parse_block_contents()?;
        if !terminates && !results.is_empty() {
            return Err(go1_error(
                self.cursor.file,
                start_span.start..end,
                "E-CHECK-MISSING-RETURN",
                "type_check",
                "closure can end without returning a value",
            ));
        }
        if results.is_empty() && child.current_block.is_some() {
            child.end_block(TerminatorV2::Return { count: 0 });
        }
        let blocks = child.blocks;
        let mut ir_params = Vec::with_capacity(param_offset + param_tokens.len());
        if let Some(ref ept) = env_ptr_ty {
            ir_params.push(self.env.intern_ir(ept));
        }
        for (_, pty) in &param_tokens {
            ir_params.push(self.env.intern_ir(pty));
        }
        let ir_results: Vec<_> = results.iter().map(|r| self.env.intern_ir(r)).collect();
        let fn_idx = if self.emit_ir {
            self.env.alloc_extra_fn(FunctionIrV2 {
                name: closure_name,
                params: ir_params,
                results: ir_results,
                entry: 0,
                blocks,
            })
        } else {
            0
        };

        Ok(Expr {
            span: start_span.start..end,
            ty: Some(func_ty.clone()),
            multi: Vec::new(),
            kind: ExprKind::ClosureLit {
                func_ty,
                function: fn_idx,
                env_struct,
            },
        })
    }
}

// --- capture ---
/// The generated closure capture environment: the struct id, the pointer type
/// passed to the closure as a hidden first parameter, and the `(slot, *T)`
/// pairs unpacked into locals when the closure body starts.
type ClosureEnvParts = (usize, GoType, Vec<(usize, GoType)>);

impl<'a> FnLowerer<'a, '_, '_, '_> {
    /// Free outer variables of the closure body that name locals of the
    /// enclosing function, in name order.
    fn capture_free_vars(
        &self,
        body_tokens: &[Token<'a>],
        param_names: &BTreeSet<&str>,
    ) -> Vec<(String, Local)> {
        let mut referenced: BTreeSet<&str> = BTreeSet::new();
        for tok in body_tokens {
            if is_identifier(tok.text) && !param_names.contains(tok.text) {
                referenced.insert(tok.text);
            }
        }
        let mut captured: Vec<(String, Local)> = Vec::new();
        for name in referenced {
            if let Some(loc) = self.find_local(name) {
                captured.push((name.to_owned(), loc));
            }
        }
        captured
    }

    /// Build the optional capture environment struct `*CaptureEnv`.
    fn build_capture_env(
        &mut self,
        captured: &[(String, Local)],
        start_span: &Range<usize>,
    ) -> (Option<ClosureEnvParts>, Option<GoType>) {
        if captured.is_empty() {
            return (None, None);
        }
        let env_name = format!("__closure_env_{}", self.env.structs.len());
        let mut fields = Vec::with_capacity(captured.len());
        let mut ir_fields = Vec::with_capacity(captured.len());
        let mut cap_slots = Vec::with_capacity(captured.len());
        for (idx, (cname, loc)) in captured.iter().enumerate() {
            let cptr_ty = GoType::Pointer(Box::new(loc.ty.clone()));
            let cptr_ir = self.env.intern_ir(&cptr_ty);
            let off = (idx as u64) * 8;
            fields.push(GoStructField {
                name: cname.clone(),
                ty: cptr_ty.clone(),
                embedded: false,
                byte_offset: off,
            });
            ir_fields.push(StructFieldDef {
                name: cname.clone(),
                ty: cptr_ir,
                byte_offset: off,
                bitfield: None,
                embedded: false,
            });
            cap_slots.push((loc.slot, cptr_ty));
        }
        let size = (captured.len() as u64) * 8;
        let def_digest = digest_bytes(format!("go1.cenv:{env_name}:{ir_fields:?}").as_bytes());
        let ir_id = self.env.table.intern(TypeKind::Struct {
            nominal_id: NominalId {
                profile: GO1_PROFILE.to_owned(),
                file: self.cursor.file.to_owned(),
                name: env_name.clone(),
                def_digest: def_digest.clone(),
            },
            fields: ir_fields,
            size,
            align: 8,
            has_flex_array: false,
        });
        let sid = self.env.structs.len();
        self.env.structs.push(GoStructDef {
            name: env_name,
            file: self.cursor.file.to_owned(),
            span: start_span.clone(),
            fields,
            size,
            align: 8,
            ir_id,
            def_digest,
        });
        let ptr_ty = GoType::Pointer(Box::new(GoType::Struct(sid)));
        self.env.intern_ir(&ptr_ty);
        (Some((sid, ptr_ty.clone(), cap_slots)), Some(ptr_ty))
    }
}

// --- parse_composite_element ---
impl<'a> FnLowerer<'a, '_, '_, '_> {
    fn parse_composite_element(&mut self, elem_ty: &GoType) -> Go1Result<Expr> {
        if self.cursor.peek().is_some_and(|t| t.text == "{") {
            let span = self.cursor.peek().unwrap().span.clone();
            self.cursor.expect("{")?;
            let under = self.env.underlying(elem_ty).clone();
            return match under {
                GoType::Struct(_) | GoType::Map(..) => {
                    self.parse_struct_literal(elem_ty.clone(), span)
                }
                GoType::Slice(inner_elem) => {
                    let mut elems = Vec::new();
                    while !self.cursor.consume("}") {
                        if self.cursor.consume(";") {
                            continue;
                        }
                        let e = self.parse_composite_element(&inner_elem)?;
                        self.check_assignable(&e, &inner_elem, None, "E-TYPE-ARRAY-INIT")?;
                        elems.push(e);
                        if self.cursor.consume("}") {
                            break;
                        }
                        self.cursor.expect(",")?;
                        let _ = self.cursor.consume(";");
                    }
                    Ok(Expr {
                        span,
                        ty: Some(elem_ty.clone()),
                        multi: Vec::new(),
                        kind: ExprKind::SliceLit {
                            slice_ty: elem_ty.clone(),
                            elems,
                        },
                    })
                }
                GoType::Array(inner_elem, len) => {
                    let mut elems = Vec::new();
                    while !self.cursor.consume("}") {
                        if self.cursor.consume(";") {
                            continue;
                        }
                        let e = self.parse_composite_element(&inner_elem)?;
                        self.check_assignable(&e, &inner_elem, None, "E-TYPE-ARRAY-INIT")?;
                        elems.push(e);
                        if self.cursor.consume("}") {
                            break;
                        }
                        self.cursor.expect(",")?;
                        let _ = self.cursor.consume(";");
                    }
                    if (elems.len() as u64) > len {
                        return Err(go1_error(
                            self.cursor.file,
                            span,
                            "E-TYPE-ARRAY-INIT",
                            "type_check",
                            format!(
                                "array literal has {} elements but length is {len}",
                                elems.len()
                            ),
                        ));
                    }
                    Ok(Expr {
                        span,
                        ty: Some(elem_ty.clone()),
                        multi: Vec::new(),
                        kind: ExprKind::ArrayLit {
                            array_ty: elem_ty.clone(),
                            elems,
                        },
                    })
                }
                _ => Err(go1_error(
                    self.cursor.file,
                    span,
                    "E-TYPE-STRUCT-INIT",
                    "type_check",
                    format!(
                        "cannot construct omitted-type composite literal for {}",
                        self.env.display_name(elem_ty)
                    ),
                )),
            };
        }
        let raw = self.parse_expr(1)?;
        self.resolve_generic_func_ref(raw, elem_ty)
    }
}

// --- parse_defer_stmt ---
impl<'a> FnLowerer<'a, '_, '_, '_> {
    fn parse_defer_stmt(&mut self) -> Go1Result<()> {
        let defer_tok = self.cursor.tokens.next().expect("defer");
        let call = self.parse_expr(1)?;
        let span = defer_tok.span.start..call.span.end;
        if !self.emit_ir || self.current_block.is_none() {
            return Ok(());
        }
        let src = self.span(&span);
        let rb = self.ensure_recover_block(&span);

        let (target, eval_slots) = self.defer_target(&call, &span)?;

        // Build synthetic 0-param 0-result thunk function capturing pre-evaluated slots
        let thunk_ty = GoType::Func {
            params: Vec::new(),
            results: Vec::new(),
        };
        let thunk_ir = self.env.intern_ir(&thunk_ty);

        let (env_ptr_ty, thunk_params, mut thunk_insts) = if eval_slots.is_empty() {
            (None, Vec::new(), Vec::new())
        } else {
            let env_name = format!("__defer_env_{}", self.env.structs.len());
            let mut fields = Vec::with_capacity(eval_slots.len());
            let mut ir_fields = Vec::with_capacity(eval_slots.len());
            let mut offset = 0u64;
            let mut max_align = 1u64;
            for (idx, (_, ty)) in eval_slots.iter().enumerate() {
                let (fsz, fal) = self.env.size_and_align(ty).unwrap_or((8, 8));
                offset = align_up(offset, fal);
                let fir = self.env.intern_ir(ty);
                fields.push(GoStructField {
                    name: format!("a{idx}"),
                    ty: ty.clone(),
                    embedded: false,
                    byte_offset: offset,
                });
                ir_fields.push(StructFieldDef {
                    name: format!("a{idx}"),
                    ty: fir,
                    byte_offset: offset,
                    bitfield: None,
                    embedded: false,
                });
                offset += fsz;
                max_align = max_align.max(fal);
            }
            let size = align_up(offset, max_align);
            let def_digest = digest_bytes(format!("go1.denv:{env_name}:{ir_fields:?}").as_bytes());
            let env_ir = self.env.table.intern(TypeKind::Struct {
                nominal_id: NominalId {
                    profile: GO1_PROFILE.to_owned(),
                    file: self.cursor.file.to_owned(),
                    name: env_name.clone(),
                    def_digest: def_digest.clone(),
                },
                fields: ir_fields,
                size,
                align: max_align,
                has_flex_array: false,
            });
            let sid = self.env.structs.len();
            self.env.structs.push(GoStructDef {
                name: env_name,
                file: self.cursor.file.to_owned(),
                span: span.clone(),
                fields,
                size,
                align: max_align,
                ir_id: env_ir,
                def_digest,
            });
            let env_struct_ty = GoType::Struct(sid);
            let ptr_ty = GoType::Pointer(Box::new(env_struct_ty));
            let ptr_ir = self.env.intern_ir(&ptr_ty);

            // Allocate & initialize env struct on heap in outer frame
            let env_slot = self.new_local(&ptr_ty, span.clone())?;
            self.emit(InstructionV2::HeapAllocAt {
                ptr_ty: ptr_ir,
                count_on_stack: false,
                source: src.clone(),
            });
            self.emit(InstructionV2::StoreLocal(env_slot));
            self.emit(InstructionV2::LoadLocal(env_slot));
            for (slot, _) in &eval_slots {
                self.emit(InstructionV2::LoadLocal(*slot));
            }
            self.emit(InstructionV2::MakeStruct { ty: env_ir });
            self.emit(InstructionV2::StorePtrAt {
                ptr_ty: ptr_ir,
                volatile: false,
                atomic: false,
                source: src.clone(),
            });
            self.emit(InstructionV2::LoadLocal(env_slot));

            // Inside thunk: load all captured values from env ptr (local 0)
            let mut insts = Vec::new();
            for (idx, (_, ty)) in eval_slots.iter().enumerate() {
                let fptr_ty = GoType::Pointer(Box::new(ty.clone()));
                let fptr_ir = self.env.intern_ir(&fptr_ty);
                insts.push(InstructionV2::LoadLocal(0));
                insts.push(InstructionV2::FieldPtr {
                    ptr_ty: ptr_ir,
                    field_idx: idx,
                    out_ptr_ty: fptr_ir,
                });
                insts.push(InstructionV2::LoadPtrAt {
                    ptr_ty: fptr_ir,
                    volatile: false,
                    atomic: false,
                    source: src.clone(),
                });
            }
            (Some(ptr_ir), vec![ptr_ir], insts)
        };

        let drop_cnt = match target {
            DeferTarget::Direct {
                function,
                result_count,
            } => {
                thunk_insts.push(InstructionV2::CallDirect { function });
                result_count
            }
            DeferTarget::Indirect {
                callee_ty,
                result_count,
            } => {
                let fir = self.env.intern_ir(&callee_ty);
                thunk_insts.push(InstructionV2::CallIndirectAt {
                    func_ty: fir,
                    source: src.clone(),
                });
                result_count
            }
            DeferTarget::Interface {
                iface_ty,
                method_idx,
                result_count,
            } => {
                let iir = self.env.intern_ir(&iface_ty);
                thunk_insts.push(InstructionV2::CallInterfaceAt {
                    iface_ty: iir,
                    method_idx,
                    source: src.clone(),
                });
                result_count
            }
        };
        for _ in 0..drop_cnt {
            thunk_insts.push(InstructionV2::Drop);
        }
        let thunk_name = format!("__defer_thunk_{}", self.env.extra_functions.len());
        let thunk_fn_idx = self.env.alloc_extra_fn(FunctionIrV2 {
            name: thunk_name,
            params: thunk_params,
            results: Vec::new(),
            entry: 0,
            blocks: vec![BlockIrV2 {
                instructions: thunk_insts,
                terminator: TerminatorV2::Return { count: 0 },
            }],
        });
        self.emit(InstructionV2::MakeClosure {
            func_ty: thunk_ir,
            function: thunk_fn_idx,
            env_ptr_ty,
        });
        self.emit(InstructionV2::DeferPush {
            func_ty: thunk_ir,
            recover_block: rb,
        });
        Ok(())
    }
}

// --- defer_target ---
/// How a deferred call is dispatched once the thunk runs.
enum DeferTarget {
    Direct {
        function: usize,
        result_count: usize,
    },
    Indirect {
        callee_ty: GoType,
        result_count: usize,
    },
    Interface {
        iface_ty: GoType,
        method_idx: usize,
        result_count: usize,
    },
}

impl<'a> FnLowerer<'a, '_, '_, '_> {
    /// Evaluate the deferred callee and its arguments at the defer site into
    /// local slots, and classify how the thunk dispatches the call.
    fn defer_target(
        &mut self,
        call: &Expr,
        span: &Range<usize>,
    ) -> Go1Result<(DeferTarget, Vec<(usize, GoType)>)> {
        let mut eval_slots: Vec<(usize, GoType)> = Vec::new();
        let target = match &call.kind {
            ExprKind::Call { function, args } => {
                let callee_name = self
                    .indices
                    .iter()
                    .find_map(|(name, &i)| (i == *function).then_some(name.as_str()))
                    .expect("callee");
                let fdecl = &self.definitions[callee_name];
                let param_tys: Vec<GoType> = fdecl.params.iter().map(|p| p.ty.clone()).collect();
                let res_cnt = fdecl.results.len();
                for (arg, pty) in args.iter().zip(&param_tys) {
                    let s = self.new_local(pty, arg.span.clone())?;
                    self.emit_expr(arg, pty)?;
                    self.emit(InstructionV2::StoreLocal(s));
                    eval_slots.push((s, pty.clone()));
                }
                DeferTarget::Direct {
                    function: *function,
                    result_count: res_cnt,
                }
            }
            ExprKind::CallDirectTyped {
                function,
                param_tys,
                args,
            } => {
                let res_cnt = if !call.multi.is_empty() {
                    call.multi.len()
                } else if call.ty.as_ref().is_some_and(|t| *t != GoType::Unit) {
                    1
                } else {
                    0
                };
                for (arg, pty) in args.iter().zip(param_tys) {
                    let s = self.new_local(pty, arg.span.clone())?;
                    self.emit_expr(arg, pty)?;
                    self.emit(InstructionV2::StoreLocal(s));
                    eval_slots.push((s, pty.clone()));
                }
                DeferTarget::Direct {
                    function: *function,
                    result_count: res_cnt,
                }
            }
            ExprKind::CallIndirect {
                callee,
                func_ty,
                args,
            } => {
                let GoType::Func { params, results } = self.env.underlying(func_ty).clone() else {
                    unreachable!()
                };
                let cs = self.new_local(func_ty, callee.span.clone())?;
                self.emit_expr(callee, func_ty)?;
                self.emit(InstructionV2::StoreLocal(cs));
                eval_slots.push((cs, func_ty.clone()));
                for (arg, pty) in args.iter().zip(&params) {
                    let s = self.new_local(pty, arg.span.clone())?;
                    self.emit_expr(arg, pty)?;
                    self.emit(InstructionV2::StoreLocal(s));
                    eval_slots.push((s, pty.clone()));
                }
                DeferTarget::Indirect {
                    callee_ty: func_ty.clone(),
                    result_count: results.len(),
                }
            }
            ExprKind::CallMethod {
                receiver,
                auto_addr,
                auto_deref,
                embed_path,
                function,
                param_tys,
                args,
            } => {
                // Evaluate receiver + args eagerly
                let rty = receiver.concrete_ty();
                let mut cur_ty = rty.clone();
                if *auto_addr {
                    let addr_expr = Expr {
                        span: receiver.span.clone(),
                        ty: Some(GoType::Pointer(Box::new(rty.clone()))),
                        multi: Vec::new(),
                        kind: ExprKind::AddrOf(receiver.clone()),
                    };
                    cur_ty = GoType::Pointer(Box::new(rty));
                    let rs = self.new_local(&cur_ty, receiver.span.clone())?;
                    self.emit_expr(&addr_expr, &cur_ty)?;
                    self.emit(InstructionV2::StoreLocal(rs));
                    eval_slots.push((rs, cur_ty));
                } else if *auto_deref {
                    let GoType::Pointer(inner) = rty else {
                        unreachable!()
                    };
                    let deref_expr = Expr {
                        span: receiver.span.clone(),
                        ty: Some((*inner).clone()),
                        multi: Vec::new(),
                        kind: ExprKind::Deref(receiver.clone()),
                    };
                    cur_ty = *inner;
                    let rs = self.new_local(&cur_ty, receiver.span.clone())?;
                    self.emit_expr(&deref_expr, &cur_ty)?;
                    self.emit(InstructionV2::StoreLocal(rs));
                    eval_slots.push((rs, cur_ty));
                } else {
                    let _ = embed_path;
                    let rs = self.new_local(&cur_ty, receiver.span.clone())?;
                    self.emit_expr(receiver, &cur_ty)?;
                    self.emit(InstructionV2::StoreLocal(rs));
                    eval_slots.push((rs, cur_ty));
                }
                for (arg, pty) in args.iter().zip(param_tys) {
                    let s = self.new_local(pty, arg.span.clone())?;
                    self.emit_expr(arg, pty)?;
                    self.emit(InstructionV2::StoreLocal(s));
                    eval_slots.push((s, pty.clone()));
                }
                let res_cnt = if !call.multi.is_empty() {
                    call.multi.len()
                } else if call.ty.as_ref().is_some_and(|t| *t != GoType::Unit) {
                    1
                } else {
                    0
                };
                DeferTarget::Direct {
                    function: *function,
                    result_count: res_cnt,
                }
            }
            ExprKind::CallInterface {
                receiver,
                iface_ty,
                method_idx,
                param_tys,
                args,
            } => {
                let rs = self.new_local(iface_ty, receiver.span.clone())?;
                self.emit_expr(receiver, iface_ty)?;
                self.emit(InstructionV2::StoreLocal(rs));
                eval_slots.push((rs, iface_ty.clone()));
                for (arg, pty) in args.iter().zip(param_tys) {
                    let s = self.new_local(pty, arg.span.clone())?;
                    self.emit_expr(arg, pty)?;
                    self.emit(InstructionV2::StoreLocal(s));
                    eval_slots.push((s, pty.clone()));
                }
                let res_cnt = if !call.multi.is_empty() {
                    call.multi.len()
                } else if call.ty.as_ref().is_some_and(|t| *t != GoType::Unit) {
                    1
                } else {
                    0
                };
                DeferTarget::Interface {
                    iface_ty: iface_ty.clone(),
                    method_idx: *method_idx,
                    result_count: res_cnt,
                }
            }
            _ => {
                return Err(go1_error(
                    self.cursor.file,
                    span.clone(),
                    "E-GO1-SYNTAX",
                    "type_check",
                    "defer statement requires a function or method call",
                ));
            }
        };
        Ok((target, eval_slots))
    }
}

// --- parse_deref_assign ---
impl<'a> FnLowerer<'a, '_, '_, '_> {
    fn parse_deref_assign(&mut self) -> Go1Result<()> {
        let star = self.cursor.tokens.next().expect("*");
        let ptr_expr = self.parse_operand()?;
        let ptr_ty = ptr_expr.concrete_ty();
        let GoType::Pointer(target) = self.env.underlying(&ptr_ty).clone() else {
            return Err(go1_error(
                self.cursor.file,
                star.span.clone(),
                "E-TYPE-OPERATOR",
                "type_check",
                "cannot dereference non-pointer expression",
            ));
        };
        let ptr_ir = self.env.intern_ir(&ptr_ty);
        // Store targets through an obvious-nil pointer are undefined exactly
        // like loads; primary_deref only guards the load path, so guard the
        // assignment/inc-dec lowering here too (TEST-CHK-MEM-CONC-01 go1
        // store-target half).
        let deref_span = star.span.start..ptr_expr.span.end;
        self.check_nil_deref(&ptr_expr, &deref_span)?;
        if let Some(inc_op) = match self.cursor.peek().map(|t| t.text) {
            Some("++") => Some(BinOp::Add),
            Some("--") => Some(BinOp::Sub),
            _ => None,
        } {
            let op_span = self.cursor.tokens.next().unwrap().span.clone();
            let ptr_slot = self.new_local(&ptr_ty, ptr_expr.span.clone())?;
            self.emit_expr(&ptr_expr, &ptr_ty)?;
            self.emit(InstructionV2::StoreLocal(ptr_slot));
            let deref_expr = Expr {
                span: star.span.start..ptr_expr.span.end,
                ty: Some((*target).clone()),
                multi: Vec::new(),
                kind: ExprKind::Deref(Box::new(Expr {
                    span: ptr_expr.span.clone(),
                    ty: Some(ptr_ty.clone()),
                    multi: Vec::new(),
                    kind: ExprKind::Load(ptr_slot),
                })),
            };
            let one = Expr {
                span: op_span.clone(),
                ty: None,
                multi: Vec::new(),
                kind: ExprKind::Const(ConstValue::Int(BigInt::one())),
            };
            let bin = self.check_binary(inc_op, op_span, deref_expr, one)?;
            self.emit(InstructionV2::LoadLocal(ptr_slot));
            self.emit_expr(&bin, &target)?;
            self.emit(InstructionV2::StorePtrAt {
                ptr_ty: ptr_ir,
                volatile: false,
                atomic: false,
                source: self.span(&star.span),
            });
            return Ok(());
        }
        self.cursor.expect("=")?;
        let rhs = self.parse_expr(1)?;
        self.check_assignable(&rhs, &target, None, "E-TYPE-ASSIGN")?;
        self.emit_expr(&ptr_expr, &ptr_ty)?;
        let pslot = self.new_local(&ptr_ty, ptr_expr.span.clone())?;
        self.emit(InstructionV2::StoreLocal(pslot));
        self.emit_expr(&rhs, &target)?;
        let vslot = self.new_local(&target, rhs.span.clone())?;
        self.emit(InstructionV2::StoreLocal(vslot));
        self.emit(InstructionV2::LoadLocal(pslot));
        self.emit(InstructionV2::LoadLocal(vslot));
        self.emit(InstructionV2::StorePtrAt {
            ptr_ty: ptr_ir,
            volatile: false,
            atomic: false,
            source: self.span(&star.span),
        });
        Ok(())
    }
}

// --- parse_for ---
impl<'a> FnLowerer<'a, '_, '_, '_> {
    fn parse_for(&mut self) -> Go1Result<bool> {
        self.cursor.expect("for")?;
        if self
            .cursor
            .tokens
            .as_slice()
            .iter()
            .take_while(|t| t.text != "{")
            .any(|t| t.text == "range")
        {
            return self.parse_for_range();
        }
        self.scopes.push(BTreeMap::new());
        self.local_consts.push(BTreeMap::new());
        let (has_clause, init_var) = self.parse_for_init()?;
        let head = self.current_block.map(|_| self.new_block());
        self.jump_to(head);
        self.current_block = head;
        let cond = if self
            .cursor
            .peek()
            .is_some_and(|t| t.text == "{" || (has_clause && t.text == ";"))
        {
            None
        } else {
            let c = self.parse_expr(1)?;
            self.check_assignable(&c, &GoType::Bool, None, "E-TYPE-OPERATOR")?;
            Some(c)
        };
        if has_clause {
            self.cursor.expect(";")?;
        }
        let (body_blk, mut exit) = match &cond {
            Some(c) => self.branch_on(c)?,
            None => (head, None),
        };
        let cont_blk = if has_clause && self.cursor.peek().is_some_and(|t| t.text != "{") {
            let post = head.map(|_| self.new_block());
            self.current_block = post;
            self.parse_named_statement()?;
            self.jump_to(head);
            post
        } else {
            head
        };
        self.loops.push(LoopCtx {
            continue_block: cont_blk,
            breaks: Vec::new(),
            has_break: false,
            label: self.pending_label.take(),
        });
        self.current_block = body_blk;
        // Go 1.22+ per-iteration loop variable capture: fresh heap cell per iteration
        if let Some(iv_tok) = init_var.filter(|t| self.captured_in_closure.contains(t.text)) {
            if let Some(outer_loc) = self.find_local(iv_tok.text) {
                self.scopes.push(BTreeMap::new());
                self.local_consts.push(BTreeMap::new());
                let ptr_ty = GoType::Pointer(Box::new(outer_loc.ty.clone()));
                let ptr_ir = self.env.intern_ir(&ptr_ty);
                let cell_slot = self.new_local(&ptr_ty, iv_tok.span.clone())?;
                let sp = self.span(&iv_tok.span);
                self.emit(InstructionV2::HeapAllocAt {
                    ptr_ty: ptr_ir,
                    count_on_stack: false,
                    source: sp.clone(),
                });
                self.emit(InstructionV2::StoreLocal(cell_slot));
                self.emit(InstructionV2::LoadLocal(cell_slot));
                if outer_loc.is_heap_cell {
                    self.emit(InstructionV2::LoadLocal(outer_loc.slot));
                    self.emit(InstructionV2::LoadPtrAt {
                        ptr_ty: ptr_ir,
                        volatile: false,
                        atomic: false,
                        source: sp.clone(),
                    });
                } else {
                    self.emit(InstructionV2::LoadLocal(outer_loc.slot));
                }
                self.emit(InstructionV2::StorePtrAt {
                    ptr_ty: ptr_ir,
                    volatile: false,
                    atomic: false,
                    source: sp,
                });
                self.register_local_with_escape(iv_tok, cell_slot, outer_loc.ty, true)?;
                self.parse_block_contents()?;
                self.scopes.pop();
                self.local_consts.pop();
            } else {
                self.parse_block()?;
            }
        } else {
            self.parse_block()?;
        }
        self.jump_to(cont_blk);
        let ctx = self.loops.pop().expect("loop ctx");
        if !ctx.breaks.is_empty() {
            let target = *exit.get_or_insert_with(|| self.new_block());
            for b in ctx.breaks {
                self.blocks[b].terminator = TerminatorV2::Jump { target };
            }
        }
        self.current_block = exit;
        self.scopes.pop();
        self.local_consts.pop();
        Ok(cond.is_none() && !ctx.has_break)
    }
}

// --- parse_for_init ---
impl<'a> FnLowerer<'a, '_, '_, '_> {
    fn parse_for_init(&mut self) -> Go1Result<(bool, Option<&'a Token<'a>>)> {
        if self.cursor.consume(";") {
            return Ok((true, None));
        }
        let slice = self.cursor.tokens.as_slice();
        if matches!(slice, [name, op, ..] if is_identifier(name.text) && matches!(op.text, "=" | ":=" | "+=" | "-=" | "*=" | "/=" | ","))
        {
            let init_tok = if slice[1].text == ":=" {
                Some(&slice[0])
            } else {
                None
            };
            self.parse_named_statement()?;
            self.cursor.expect(";")?;
            return Ok((true, init_tok));
        }
        Ok((false, None))
    }

    fn parse_loop_control(&mut self) -> Go1Result<()> {
        let tok = self.cursor.tokens.next().expect("loop control");
        let target_label = if self
            .cursor
            .peek()
            .is_some_and(|t| is_identifier(t.text) && !matches!(t.text, "case" | "default"))
        {
            Some(self.cursor.expect_identifier()?.text.to_owned())
        } else {
            None
        };
        // Go 1.23 range-over-func yield closure: `break` returns false, `continue` returns true
        if self.in_yield_range && self.loops.is_empty() && target_label.is_none() {
            self.emit(InstructionV2::ConstBool(tok.text == "continue"));
            self.end_block(TerminatorV2::Return { count: 1 });
            return Ok(());
        }
        let ctx = if let Some(ref lbl) = target_label {
            self.loops
                .iter_mut()
                .rev()
                .find(|c| c.label.as_deref() == Some(lbl.as_str()))
                .ok_or_else(|| {
                    go1_error(
                        self.cursor.file,
                        tok.span.clone(),
                        "E-GO1-LOOP-CONTROL",
                        "bind",
                        format!("unknown loop label {lbl:?}"),
                    )
                })?
        } else {
            self.loops.last_mut().ok_or_else(|| {
                go1_error(
                    self.cursor.file,
                    tok.span.clone(),
                    "E-GO1-LOOP-CONTROL",
                    "bind",
                    format!("{} requires an enclosing loop", tok.text),
                )
            })?
        };
        if tok.text == "break" {
            ctx.has_break = true;
            ctx.breaks.extend(self.current_block.take());
        } else {
            let target = ctx.continue_block;
            self.jump_to(target);
        }
        Ok(())
    }

    // ---- Expressions ----

    fn parse_expr(&mut self, min_prec: u8) -> Go1Result<Expr> {
        if !self.expr_depth.enter() {
            return Err(self
                .cursor
                .error("expression nesting exceeds maximum depth"));
        }
        let res = self.parse_expr_inner(min_prec);
        self.expr_depth.leave();
        res
    }

    fn parse_expr_inner(&mut self, min_prec: u8) -> Go1Result<Expr> {
        let mut left = self.parse_operand()?;
        while let Some((op, prec)) = self.cursor.peek().and_then(|t| binary_op(t.text)) {
            if prec < min_prec {
                break;
            }
            let op_tok = self.cursor.tokens.next().expect("op");
            let right = self.parse_expr(prec + 1)?;
            left = self.check_binary(op, op_tok.span.clone(), left, right)?;
        }
        Ok(left)
    }

    fn parse_operand(&mut self) -> Go1Result<Expr> {
        let base = self.parse_primary()?;
        self.parse_postfix(base)
    }

    fn parse_postfix(&mut self, mut expr: Expr) -> Go1Result<Expr> {
        while self
            .cursor
            .peek()
            .is_some_and(|t| matches!(t.text, "." | "(" | "["))
        {
            let before = self.cursor.tokens.len();
            expr = self.parse_postfix_step(expr)?;
            if self.cursor.tokens.len() == before {
                break;
            }
        }
        Ok(expr)
    }
}

// --- parse_for_range ---
impl<'a> FnLowerer<'a, '_, '_, '_> {
    fn parse_for_range(&mut self) -> Go1Result<bool> {
        self.scopes.push(BTreeMap::new());
        self.local_consts.push(BTreeMap::new());
        let mut key_var: Option<Option<&'a Token<'a>>> = None;
        let mut val_var: Option<Option<&'a Token<'a>>> = None;
        let mut is_short = false;
        if !self.cursor.consume("range") {
            let k = if self.cursor.consume("_") {
                None
            } else {
                Some(self.cursor.expect_identifier()?)
            };
            key_var = Some(k);
            if self.cursor.consume(",") {
                let v = if self.cursor.consume("_") {
                    None
                } else {
                    Some(self.cursor.expect_identifier()?)
                };
                val_var = Some(v);
            }
            is_short = self.cursor.consume(":=");
            if !is_short {
                self.cursor.expect("=")?;
            }
            self.cursor.expect("range")?;
        }
        let coll = self.parse_expr(1)?;
        let coll_ty = coll.concrete_ty();
        let under = self.env.underlying(&coll_ty).clone();
        let rspan = coll.span.clone();
        let i64_id = self.env.table.i64_id();

        if matches!(under, GoType::Chan(..)) {
            return self.parse_range_channel(
                &coll, coll_ty, under, rspan, i64_id, key_var, val_var, is_short,
            );
        }

        if under.is_integer() {
            return self.parse_range_integer(
                &coll, coll_ty, under, rspan, i64_id, key_var, val_var, is_short,
            );
        }

        if under == GoType::String {
            return self.parse_range_string(
                &coll, coll_ty, under, rspan, i64_id, key_var, val_var, is_short,
            );
        }

        if matches!(under, GoType::Func { .. }) {
            if let Some(done) = self.parse_range_function(
                &coll,
                coll_ty.clone(),
                under.clone(),
                rspan.clone(),
                i64_id,
                key_var,
                val_var,
                is_short,
            )? {
                return Ok(done);
            }
        }

        let array_range_info = match &under {
            GoType::Array(ety, len) => Some(((**ety).clone(), *len, false)),
            GoType::Pointer(inner) => match self.env.underlying(inner) {
                GoType::Array(ety, len) => Some(((**ety).clone(), *len, true)),
                _ => None,
            },
            _ => None,
        };
        if let Some(array_info) = array_range_info {
            return self.parse_range_array(
                &coll, coll_ty, under, rspan, i64_id, key_var, val_var, is_short, array_info,
            );
        }

        self.parse_range_map_slice(
            &coll, coll_ty, under, rspan, i64_id, key_var, val_var, is_short,
        )
    }
}

// --- array ---
impl<'a> FnLowerer<'a, '_, '_, '_> {
    #[allow(clippy::too_many_arguments)]
    fn parse_range_array(
        &mut self,
        coll: &Expr,
        coll_ty: GoType,
        under: GoType,
        rspan: std::ops::Range<usize>,
        i64_id: TypeId,
        key_var: Option<Option<&'a Token<'a>>>,
        val_var: Option<Option<&'a Token<'a>>>,
        is_short: bool,
        array_info: (GoType, u64, bool),
    ) -> Go1Result<bool> {
        // Go Core: fixed array [N]T or pointer to fixed array *[N]T
        let (elem_ty, arr_len, is_ptr_arr) = array_info;
        let arr_ty = GoType::Array(Box::new(elem_ty.clone()), arr_len);
        let arr_ir = self.env.intern_ir(&arr_ty);
        let arr_slot = self.new_local(&arr_ty, rspan.clone())?;
        let idx_slot = self.new_local(&GoType::Int, rspan.clone())?;
        self.emit_expr(coll, &coll_ty)?;
        self.emit_unwrap_to_underlying(&coll_ty);
        if is_ptr_arr {
            let ptr_ir = self.env.intern_ir(&under);
            self.emit(InstructionV2::LoadPtrAt {
                ptr_ty: ptr_ir,
                volatile: false,
                atomic: false,
                source: self.span(&rspan),
            });
        }
        self.emit(InstructionV2::StoreLocal(arr_slot));
        self.emit(InstructionV2::ConstInt {
            ty: i64_id,
            bits: 0,
        });
        self.emit(InstructionV2::StoreLocal(idx_slot));
        let head = self.current_block.map(|_| self.new_block());
        let body_blk = self.current_block.map(|_| self.new_block());
        let post_blk = self.current_block.map(|_| self.new_block());
        let mut exit_blk = self.current_block.map(|_| self.new_block());
        self.jump_to(head);

        self.current_block = head;
        self.emit(InstructionV2::LoadLocal(idx_slot));
        self.emit(InstructionV2::ConstInt {
            ty: i64_id,
            bits: arr_len,
        });
        self.emit(InstructionV2::CompareAt {
            ty: i64_id,
            op: CompareOpV2::Lt,
            source: self.span(&rspan),
        });
        if let (Some(b), Some(e)) = (body_blk, exit_blk) {
            self.end_block(TerminatorV2::Branch {
                if_true: b,
                if_false: e,
            });
        }
        self.loops.push(LoopCtx {
            continue_block: post_blk,
            breaks: Vec::new(),
            has_break: false,
            label: self.pending_label.take(),
        });
        self.current_block = body_blk;
        self.scopes.push(BTreeMap::new());
        self.local_consts.push(BTreeMap::new());
        if let Some(Some(ktok)) = key_var {
            self.emit(InstructionV2::LoadLocal(idx_slot));
            if is_short {
                self.store_new_local_from_stack(ktok, GoType::Int)?;
            } else {
                let loc = self.lookup_local(ktok)?;
                self.store_existing_local_from_stack(&loc, &ktok.span)?;
            }
        }
        if let Some(Some(vtok)) = val_var {
            self.emit(InstructionV2::LoadLocal(arr_slot));
            self.emit(InstructionV2::LoadLocal(idx_slot));
            self.emit(InstructionV2::IndexArrayAt {
                ty: arr_ir,
                source: self.span(&vtok.span),
            });
            if is_short {
                self.store_new_local_from_stack(vtok, elem_ty)?;
            } else {
                let loc = self.lookup_local(vtok)?;
                self.store_existing_local_from_stack(&loc, &vtok.span)?;
            }
        }
        self.parse_block_contents()?;
        self.scopes.pop();
        self.local_consts.pop();
        self.jump_to(post_blk);

        self.current_block = post_blk;
        self.emit(InstructionV2::LoadLocal(idx_slot));
        self.emit(InstructionV2::ConstInt {
            ty: i64_id,
            bits: 1,
        });
        self.emit(InstructionV2::IntOpAt {
            ty: i64_id,
            op: IntOp::Add,
            overflow: OverflowMode::Wrapping,
            source: self.span(&rspan),
        });
        self.emit(InstructionV2::StoreLocal(idx_slot));
        self.jump_to(head);

        let ctx = self.loops.pop().expect("loop ctx");
        if !ctx.breaks.is_empty() {
            let target = *exit_blk.get_or_insert_with(|| self.new_block());
            for b in ctx.breaks {
                self.blocks[b].terminator = TerminatorV2::Jump { target };
            }
        }
        self.current_block = exit_blk;
        self.scopes.pop();
        self.local_consts.pop();
        Ok(false)
    }
}

// --- channel ---
impl<'a> FnLowerer<'a, '_, '_, '_> {
    #[allow(clippy::too_many_arguments)]
    fn parse_range_channel(
        &mut self,
        coll: &Expr,
        coll_ty: GoType,
        under: GoType,
        rspan: std::ops::Range<usize>,
        _i64_id: TypeId,
        key_var: Option<Option<&'a Token<'a>>>,
        _val_var: Option<Option<&'a Token<'a>>>,
        is_short: bool,
    ) -> Go1Result<bool> {
        if let GoType::Chan(elem_ty, dir) = under.clone() {
            if dir == ChanDir::SendOnly {
                return Err(go1_error(
                    self.cursor.file,
                    rspan,
                    "E-TYPE-CHAN-DIR",
                    "type_check",
                    "cannot range over send-only channel",
                ));
            }
            let ch_slot = self.new_local(&under, rspan.clone())?;
            self.emit_expr(coll, &coll_ty)?;
            self.emit_unwrap_to_underlying(&coll_ty);
            self.emit(InstructionV2::StoreLocal(ch_slot));
            let cir = self.env.intern_ir(&under);
            let head = self.current_block.map(|_| self.new_block());
            let body_blk = self.current_block.map(|_| self.new_block());
            let mut exit_blk = self.current_block.map(|_| self.new_block());
            self.jump_to(head);

            self.current_block = head;
            let recv_slot = self.new_local(&elem_ty, rspan.clone())?;
            let ok_slot = self.new_local(&GoType::Bool, rspan.clone())?;
            self.emit(InstructionV2::LoadLocal(ch_slot));
            self.emit(InstructionV2::ChanRecvAt {
                chan_ty: cir,
                checked: true,
                source: self.span(&rspan),
            });
            self.emit(InstructionV2::StoreLocal(ok_slot));
            self.emit(InstructionV2::StoreLocal(recv_slot));
            self.emit(InstructionV2::LoadLocal(ok_slot));
            if let (Some(b), Some(e)) = (body_blk, exit_blk) {
                self.end_block(TerminatorV2::Branch {
                    if_true: b,
                    if_false: e,
                });
            }

            self.loops.push(LoopCtx {
                continue_block: head,
                breaks: Vec::new(),
                has_break: false,
                label: self.pending_label.take(),
            });
            self.current_block = body_blk;
            self.scopes.push(BTreeMap::new());
            self.local_consts.push(BTreeMap::new());
            if let Some(Some(ktok)) = key_var {
                self.emit(InstructionV2::LoadLocal(recv_slot));
                if is_short {
                    self.store_new_local_from_stack(ktok, *elem_ty)?;
                } else {
                    let loc = self.lookup_local(ktok)?;
                    self.store_existing_local_from_stack(&loc, &ktok.span)?;
                }
            }
            self.parse_block_contents()?;
            self.scopes.pop();
            self.local_consts.pop();
            self.jump_to(head);

            let ctx = self.loops.pop().expect("loop ctx");
            if !ctx.breaks.is_empty() {
                let target = *exit_blk.get_or_insert_with(|| self.new_block());
                for b in ctx.breaks {
                    self.blocks[b].terminator = TerminatorV2::Jump { target };
                }
            }
            self.current_block = exit_blk;
            self.scopes.pop();
            self.local_consts.pop();
            return Ok(false);
        }
        unreachable!("channel ranges are dispatched by parse_for_range")
    }
}

// --- four_byte ---
impl<'a> FnLowerer<'a, '_, '_, '_> {
    #[allow(clippy::too_many_arguments)]
    fn emit_utf8_four_byte(
        &mut self,
        block: Option<usize>,
        body_blk: Option<usize>,
        b0_slot: usize,
        s_slot: usize,
        idx_slot: usize,
        rune_slot: usize,
        width_slot: usize,
        rspan: &std::ops::Range<usize>,
    ) -> Go1Result<()> {
        let u8_id = self.env.table.u8_id();
        let i32_id = self.env.table.i32_id();
        let i64_id = self.env.table.i64_id();
        let src_sp = self.span(rspan);
        self.current_block = block;
        // 4-byte: ((b0 & 0x07) << 18) | ((b1 & 0x3F) << 12) | ((b2 & 0x3F) << 6) | (b3 & 0x3F)
        self.emit(InstructionV2::LoadLocal(b0_slot));
        self.emit(InstructionV2::ConstInt {
            ty: i32_id,
            bits: 0x07,
        });
        self.emit(InstructionV2::IntOpAt {
            ty: i32_id,
            op: IntOp::BitAnd,
            overflow: OverflowMode::Wrapping,
            source: src_sp.clone(),
        });
        self.emit(InstructionV2::ConstInt {
            ty: i32_id,
            bits: 18,
        });
        self.emit(InstructionV2::IntOpAt {
            ty: i32_id,
            op: IntOp::Shl,
            overflow: OverflowMode::Wrapping,
            source: src_sp.clone(),
        });
        for (byte_off, shift) in [(1u64, 12u64), (2u64, 6u64), (3u64, 0u64)] {
            self.emit(InstructionV2::LoadLocal(s_slot));
            self.emit(InstructionV2::LoadLocal(idx_slot));
            self.emit(InstructionV2::ConstInt {
                ty: i64_id,
                bits: byte_off,
            });
            self.emit(InstructionV2::IntOpAt {
                ty: i64_id,
                op: IntOp::Add,
                overflow: OverflowMode::Wrapping,
                source: src_sp.clone(),
            });
            self.emit(InstructionV2::StringIndexAt {
                source: src_sp.clone(),
            });
            self.emit(InstructionV2::CastAt {
                from: u8_id,
                to: i32_id,
                mode: CastMode::IntToInt,
                source: src_sp.clone(),
            });
            self.emit(InstructionV2::ConstInt {
                ty: i32_id,
                bits: 0x3F,
            });
            self.emit(InstructionV2::IntOpAt {
                ty: i32_id,
                op: IntOp::BitAnd,
                overflow: OverflowMode::Wrapping,
                source: src_sp.clone(),
            });
            if shift > 0 {
                self.emit(InstructionV2::ConstInt {
                    ty: i32_id,
                    bits: shift,
                });
                self.emit(InstructionV2::IntOpAt {
                    ty: i32_id,
                    op: IntOp::Shl,
                    overflow: OverflowMode::Wrapping,
                    source: src_sp.clone(),
                });
            }
            self.emit(InstructionV2::IntOpAt {
                ty: i32_id,
                op: IntOp::BitOr,
                overflow: OverflowMode::Wrapping,
                source: src_sp.clone(),
            });
        }
        self.emit(InstructionV2::StoreLocal(rune_slot));
        self.emit(InstructionV2::ConstInt {
            ty: i64_id,
            bits: 4,
        });
        self.emit(InstructionV2::StoreLocal(width_slot));
        self.jump_to(body_blk);
        Ok(())
    }
}

// --- function ---
impl<'a> FnLowerer<'a, '_, '_, '_> {
    #[allow(clippy::too_many_arguments)]
    fn parse_range_function(
        &mut self,
        coll: &Expr,
        coll_ty: GoType,
        under: GoType,
        rspan: std::ops::Range<usize>,
        _i64_id: TypeId,
        key_var: Option<Option<&'a Token<'a>>>,
        val_var: Option<Option<&'a Token<'a>>>,
        _is_short: bool,
    ) -> Go1Result<Option<bool>> {
        // Go 1.23: Range-over-function iterators (`iter.Seq[V]` / `iter.Seq2[K, V]` / `func(func(...) bool)`)
        if let GoType::Func {
            params: ref seq_params,
            results: ref seq_results,
        } = under
        {
            if seq_params.len() == 1 && seq_results.is_empty() {
                if let GoType::Func {
                    params: yield_params,
                    results: yield_results,
                } = self.env.underlying(&seq_params[0]).clone()
                {
                    if yield_results == vec![GoType::Bool] && yield_params.len() <= 2 {
                        let yield_func_ty = seq_params[0].clone();
                        let yield_func_ir = self.env.intern_ir(&yield_func_ty);
                        // Capture loop body tokens `{ ... }`
                        let remaining = self.cursor.tokens.as_slice();
                        self.cursor.expect("{")?;
                        let mut depth = 1_usize;
                        while depth != 0 {
                            let t = self
                                .cursor
                                .tokens
                                .next()
                                .ok_or_else(|| self.cursor.error("expected '}'"))?;
                            match t.text {
                                "{" => depth += 1,
                                "}" => depth -= 1,
                                _ => {}
                            }
                        }
                        let body_tokens = &remaining[..remaining.len() - self.cursor.tokens.len()];

                        // Determine outer captured locals referenced in body_tokens
                        let mut referenced: BTreeSet<&str> = BTreeSet::new();
                        for t in body_tokens {
                            if is_identifier(t.text) {
                                referenced.insert(t.text);
                            }
                        }
                        let mut captured: Vec<(String, Local)> = Vec::new();
                        let mut seen_cap: BTreeSet<String> = BTreeSet::new();
                        let bound_k = key_var.flatten().map(|t| t.text);
                        let bound_v = val_var.flatten().map(|t| t.text);
                        for scope in self.scopes.iter().rev() {
                            for (name, loc) in scope {
                                if referenced.contains(name.as_str())
                                    && bound_k != Some(name.as_str())
                                    && bound_v != Some(name.as_str())
                                    && !seen_cap.contains(name)
                                {
                                    seen_cap.insert(name.clone());
                                    captured.push((name.clone(), loc.clone()));
                                }
                            }
                        }
                        captured.sort_by(|a, b| a.0.cmp(&b.0));

                        let env_info = self.build_yield_env(captured, rspan.clone());

                        let (child_escaped, child_captured) =
                            collect_escaped_names(body_tokens, self.env);
                        let end_pos = body_tokens.last().map_or(rspan.end, |t| t.span.end);
                        let child_results = vec![GoType::Bool];
                        let has_env = env_info.is_some();
                        let mut child = FnLowerer {
                            cursor: Cursor::new(body_tokens, self.cursor.file, end_pos),
                            definitions: self.definitions,
                            indices: self.indices,
                            pkg_consts: self.pkg_consts,
                            templates: self.templates,
                            env: self.env,
                            results: &child_results,
                            function: self.function,
                            facts: None,
                            emit_ir: self.emit_ir,
                            escaped: child_escaped,
                            captured_in_closure: child_captured,
                            scopes: vec![BTreeMap::new()],
                            local_consts: self.local_consts.clone(),
                            loops: Vec::new(),
                            blocks: Vec::new(),
                            current_block: None,
                            next_slot: (if has_env { 1 } else { 0 }) + yield_params.len(),
                            next_select_site: 0,
                            iota: self.iota,
                            named_results: Vec::new(),
                            bag: None,
                            recovery_steps: 0,
                            expr_depth: DepthGuard::new(MAX_PARSE_DEPTH),
                            block_depth: DepthGuard::new(MAX_PARSE_DEPTH),
                            has_defer: false,
                            recover_block: None,
                            in_yield_range: true,
                            pending_label: None,
                        };
                        if child.emit_ir {
                            child.current_block = Some(child.new_block());
                        }
                        if let Some((env_ptr_ir, _, ref caps)) = env_info {
                            for (idx, (cname, outer_loc)) in caps.iter().enumerate() {
                                let cptr_ty = GoType::Pointer(Box::new(outer_loc.ty.clone()));
                                let _cptr_ir = child.env.intern_ir(&cptr_ty);
                                let ptr_to_cptr =
                                    child.env.intern_ir(&GoType::Pointer(Box::new(cptr_ty)));
                                let local_cell_slot = child.new_local(
                                    &GoType::Pointer(Box::new(outer_loc.ty.clone())),
                                    outer_loc.declaration.clone(),
                                )?;
                                child.emit(InstructionV2::LoadLocal(0));
                                child.emit(InstructionV2::FieldPtr {
                                    ptr_ty: env_ptr_ir,
                                    field_idx: idx,
                                    out_ptr_ty: ptr_to_cptr,
                                });
                                child.emit(InstructionV2::LoadPtrAt {
                                    ptr_ty: ptr_to_cptr,
                                    volatile: false,
                                    atomic: false,
                                    source: child.span(&outer_loc.declaration),
                                });
                                child.emit(InstructionV2::StoreLocal(local_cell_slot));
                                child.scopes[0].insert(
                                    cname.clone(),
                                    Local::param(
                                        local_cell_slot,
                                        outer_loc.ty.clone(),
                                        true,
                                        outer_loc.declaration.clone(),
                                    ),
                                );
                            }
                        }
                        let param_base = if has_env { 1 } else { 0 };
                        if let Some(Some(ktok)) = key_var {
                            if let Some(kty) = yield_params.first() {
                                child.scopes[0].insert(
                                    ktok.text.to_owned(),
                                    Local::param(param_base, kty.clone(), false, ktok.span.clone()),
                                );
                            }
                        }
                        if let Some(Some(vtok)) = val_var {
                            if let Some(vty) = yield_params.get(1) {
                                child.scopes[0].insert(
                                    vtok.text.to_owned(),
                                    Local::param(
                                        param_base + 1,
                                        vty.clone(),
                                        false,
                                        vtok.span.clone(),
                                    ),
                                );
                            }
                        }
                        child.parse_block_contents()?;
                        if child.current_block.is_some() {
                            child.emit(InstructionV2::ConstBool(true));
                            child.end_block(TerminatorV2::Return { count: 1 });
                        }
                        let mut fn_params = Vec::new();
                        if let Some((env_ptr_ir, _, _)) = &env_info {
                            fn_params.push(*env_ptr_ir);
                        }
                        for pty in &yield_params {
                            fn_params.push(child.env.intern_ir(pty));
                        }
                        let bool_ir = child.env.table.bool_id();
                        let child_blocks = child.blocks;
                        let yield_fn_name =
                            format!("__yield_closure_{}", self.env.extra_functions.len());
                        let yield_fn_idx = if self.emit_ir {
                            self.env.alloc_extra_fn(FunctionIrV2 {
                                name: yield_fn_name,
                                params: fn_params,
                                results: vec![bool_ir],
                                entry: 0,
                                blocks: child_blocks,
                            })
                        } else {
                            0
                        };

                        // Emit `seq(yield_closure)` in outer function
                        self.emit_expr(coll, &coll_ty)?;
                        self.emit_unwrap_to_underlying(&coll_ty);
                        let env_ptr_ir_opt = if let Some((env_ptr_ir, env_ptr_ty, caps)) = env_info
                        {
                            let GoType::Pointer(ref inner_struct) = env_ptr_ty else {
                                unreachable!()
                            };
                            let env_struct_ir = self.env.intern_ir(inner_struct);
                            let env_slot = self.new_local(&env_ptr_ty, rspan.clone())?;
                            let sp = self.span(&rspan);
                            self.emit(InstructionV2::HeapAllocAt {
                                ptr_ty: env_ptr_ir,
                                count_on_stack: false,
                                source: sp.clone(),
                            });
                            self.emit(InstructionV2::StoreLocal(env_slot));
                            self.emit(InstructionV2::LoadLocal(env_slot));
                            for (_, outer_loc) in &caps {
                                self.emit(InstructionV2::LoadLocal(outer_loc.slot));
                            }
                            self.emit(InstructionV2::MakeStruct { ty: env_struct_ir });
                            self.emit(InstructionV2::StorePtrAt {
                                ptr_ty: env_ptr_ir,
                                volatile: false,
                                atomic: false,
                                source: sp,
                            });
                            self.emit(InstructionV2::LoadLocal(env_slot));
                            Some(env_ptr_ir)
                        } else {
                            None
                        };
                        self.emit(InstructionV2::MakeClosure {
                            func_ty: yield_func_ir,
                            function: yield_fn_idx,
                            env_ptr_ty: env_ptr_ir_opt,
                        });
                        let seq_ir = self.env.intern_ir(&under);
                        self.emit(InstructionV2::CallIndirectAt {
                            func_ty: seq_ir,
                            source: self.span(&rspan),
                        });
                        self.scopes.pop();
                        self.local_consts.pop();
                        return Ok(Some(false));
                    }
                }
            }
        }
        Ok(None)
    }
}

// --- integer ---
impl<'a> FnLowerer<'a, '_, '_, '_> {
    #[allow(clippy::too_many_arguments)]
    fn parse_range_integer(
        &mut self,
        coll: &Expr,
        coll_ty: GoType,
        under: GoType,
        rspan: std::ops::Range<usize>,
        i64_id: TypeId,
        key_var: Option<Option<&'a Token<'a>>>,
        _val_var: Option<Option<&'a Token<'a>>>,
        is_short: bool,
    ) -> Go1Result<bool> {
        // Go 1.22: `for i := range N` / `for range N` (range over integer)
        if under.is_integer() {
            let n_slot = self.new_local(&GoType::Int, rspan.clone())?;
            let idx_slot = self.new_local(&GoType::Int, rspan.clone())?;
            self.emit_expr(coll, &coll_ty)?;
            self.emit_unwrap_to_underlying(&coll_ty);
            let under_ir = self.env.intern_ir(&under);
            if under_ir != i64_id {
                self.emit(InstructionV2::CastAt {
                    from: under_ir,
                    to: i64_id,
                    mode: CastMode::IntToInt,
                    source: self.span(&rspan),
                });
            }
            self.emit(InstructionV2::StoreLocal(n_slot));
            self.emit(InstructionV2::ConstInt {
                ty: i64_id,
                bits: 0,
            });
            self.emit(InstructionV2::StoreLocal(idx_slot));
            let head = self.current_block.map(|_| self.new_block());
            let body_blk = self.current_block.map(|_| self.new_block());
            let post_blk = self.current_block.map(|_| self.new_block());
            let mut exit_blk = self.current_block.map(|_| self.new_block());
            self.jump_to(head);

            self.current_block = head;
            self.emit(InstructionV2::LoadLocal(idx_slot));
            self.emit(InstructionV2::LoadLocal(n_slot));
            self.emit(InstructionV2::CompareAt {
                ty: i64_id,
                op: CompareOpV2::Lt,
                source: self.span(&rspan),
            });
            if let (Some(b), Some(e)) = (body_blk, exit_blk) {
                self.end_block(TerminatorV2::Branch {
                    if_true: b,
                    if_false: e,
                });
            }
            self.loops.push(LoopCtx {
                continue_block: post_blk,
                breaks: Vec::new(),
                has_break: false,
                label: self.pending_label.take(),
            });
            self.current_block = body_blk;
            self.scopes.push(BTreeMap::new());
            self.local_consts.push(BTreeMap::new());
            if let Some(Some(ktok)) = key_var {
                self.emit(InstructionV2::LoadLocal(idx_slot));
                if under_ir != i64_id {
                    self.emit(InstructionV2::CastAt {
                        from: i64_id,
                        to: under_ir,
                        mode: CastMode::IntToInt,
                        source: self.span(&ktok.span),
                    });
                }
                if is_short {
                    self.store_new_local_from_stack(ktok, coll_ty.clone())?;
                } else {
                    let loc = self.lookup_local(ktok)?;
                    self.store_existing_local_from_stack(&loc, &ktok.span)?;
                }
            }
            self.parse_block_contents()?;
            self.scopes.pop();
            self.local_consts.pop();
            self.jump_to(post_blk);

            self.current_block = post_blk;
            self.emit(InstructionV2::LoadLocal(idx_slot));
            self.emit(InstructionV2::ConstInt {
                ty: i64_id,
                bits: 1,
            });
            self.emit(InstructionV2::IntOpAt {
                ty: i64_id,
                op: IntOp::Add,
                overflow: OverflowMode::Wrapping,
                source: self.span(&rspan),
            });
            self.emit(InstructionV2::StoreLocal(idx_slot));
            self.jump_to(head);

            let ctx = self.loops.pop().expect("loop ctx");
            if !ctx.breaks.is_empty() {
                let target = *exit_blk.get_or_insert_with(|| self.new_block());
                for b in ctx.breaks {
                    self.blocks[b].terminator = TerminatorV2::Jump { target };
                }
            }
            self.current_block = exit_blk;
            self.scopes.pop();
            self.local_consts.pop();
            return Ok(false);
        }
        unreachable!("integer ranges are dispatched by parse_for_range")
    }
}

// --- map_slice ---
impl<'a> FnLowerer<'a, '_, '_, '_> {
    #[allow(clippy::too_many_arguments)]
    fn parse_range_map_slice(
        &mut self,
        coll: &Expr,
        coll_ty: GoType,
        under: GoType,
        rspan: std::ops::Range<usize>,
        i64_id: TypeId,
        key_var: Option<Option<&'a Token<'a>>>,
        val_var: Option<Option<&'a Token<'a>>>,
        is_short: bool,
    ) -> Go1Result<bool> {
        let (keys_slot, vals_slot, len_slot, key_ty, val_ty, is_map, slice_elem_ty) = match under {
            GoType::Map(kty, vty) => {
                let ks_ty = GoType::Slice(kty.clone());
                let vs_ty = GoType::Slice(vty.clone());
                let ks_ir = self.env.intern_ir(&ks_ty);
                let vs_ir = self.env.intern_ir(&vs_ty);
                let map_ir = self.env.intern_ir(&GoType::Map(kty.clone(), vty.clone()));
                let kslot = self.new_local(&ks_ty, rspan.clone())?;
                let vslot = self.new_local(&vs_ty, rspan.clone())?;
                let lslot = self.new_local(&GoType::Int, rspan.clone())?;
                self.emit_expr(coll, &coll_ty)?;
                self.emit_unwrap_to_underlying(&coll_ty);
                self.emit(InstructionV2::MapEntriesAt {
                    map_ty: map_ir,
                    keys_slice_ty: ks_ir,
                    vals_slice_ty: vs_ir,
                    source: self.span(&rspan),
                });
                self.emit(InstructionV2::StoreLocal(vslot));
                self.emit(InstructionV2::StoreLocal(kslot));
                self.emit(InstructionV2::LoadLocal(kslot));
                self.emit(InstructionV2::SliceLen(ks_ir));
                self.emit(InstructionV2::StoreLocal(lslot));
                (Some(kslot), Some(vslot), lslot, *kty, *vty, true, None)
            }
            GoType::Slice(ety) => {
                let s_ty = GoType::Slice(ety.clone());
                let s_ir = self.env.intern_ir(&s_ty);
                let sslot = self.new_local(&s_ty, rspan.clone())?;
                let lslot = self.new_local(&GoType::Int, rspan.clone())?;
                self.emit_expr(coll, &coll_ty)?;
                self.emit_unwrap_to_underlying(&coll_ty);
                self.emit(InstructionV2::StoreLocal(sslot));
                self.emit(InstructionV2::LoadLocal(sslot));
                self.emit(InstructionV2::SliceLen(s_ir));
                self.emit(InstructionV2::StoreLocal(lslot));
                (
                    None,
                    Some(sslot),
                    lslot,
                    GoType::Int,
                    *ety.clone(),
                    false,
                    Some(*ety),
                )
            }
            _ => {
                return Err(go1_error(
                    self.cursor.file,
                    rspan,
                    "E-TYPE-RANGE",
                    "type_check",
                    format!("cannot range over type {}", self.env.display_name(&coll_ty)),
                ));
            }
        };

        let idx_slot = self.new_local(&GoType::Int, rspan.clone())?;
        self.emit(InstructionV2::ConstInt {
            ty: i64_id,
            bits: 0,
        });
        self.emit(InstructionV2::StoreLocal(idx_slot));

        let head = self.current_block.map(|_| self.new_block());
        let body_blk = self.current_block.map(|_| self.new_block());
        let post_blk = self.current_block.map(|_| self.new_block());
        let mut exit_blk = self.current_block.map(|_| self.new_block());
        self.jump_to(head);

        self.current_block = head;
        self.emit(InstructionV2::LoadLocal(idx_slot));
        self.emit(InstructionV2::LoadLocal(len_slot));
        self.emit(InstructionV2::CompareAt {
            ty: i64_id,
            op: CompareOpV2::Lt,
            source: self.span(&rspan),
        });
        if let (Some(b), Some(e)) = (body_blk, exit_blk) {
            self.end_block(TerminatorV2::Branch {
                if_true: b,
                if_false: e,
            });
        }

        self.current_block = post_blk;
        self.emit(InstructionV2::LoadLocal(idx_slot));
        self.emit(InstructionV2::ConstInt {
            ty: i64_id,
            bits: 1,
        });
        self.emit(InstructionV2::IntOpAt {
            ty: i64_id,
            op: IntOp::Add,
            overflow: OverflowMode::Wrapping,
            source: self.span(&rspan),
        });
        self.emit(InstructionV2::StoreLocal(idx_slot));
        self.jump_to(head);

        self.loops.push(LoopCtx {
            continue_block: post_blk,
            breaks: Vec::new(),
            has_break: false,
            label: self.pending_label.take(),
        });
        self.current_block = body_blk;
        self.scopes.push(BTreeMap::new());
        self.local_consts.push(BTreeMap::new());

        if let Some(Some(ktok)) = key_var {
            if is_map {
                let ks_ir = self.env.intern_ir(&GoType::Slice(Box::new(key_ty.clone())));
                self.emit(InstructionV2::LoadLocal(keys_slot.unwrap()));
                self.emit(InstructionV2::LoadLocal(idx_slot));
                self.emit(InstructionV2::SliceGetAt {
                    slice_ty: ks_ir,
                    source: self.span(&ktok.span),
                });
            } else {
                self.emit(InstructionV2::LoadLocal(idx_slot));
            }
            if is_short {
                self.store_new_local_from_stack(ktok, key_ty.clone())?;
            } else {
                let loc = self.lookup_local(ktok)?;
                self.store_existing_local_from_stack(&loc, &ktok.span)?;
            }
        }
        if let Some(Some(vtok)) = val_var {
            let vs_ty = GoType::Slice(Box::new(slice_elem_ty.unwrap_or_else(|| val_ty.clone())));
            let vs_ir = self.env.intern_ir(&vs_ty);
            self.emit(InstructionV2::LoadLocal(vals_slot.unwrap()));
            self.emit(InstructionV2::LoadLocal(idx_slot));
            self.emit(InstructionV2::SliceGetAt {
                slice_ty: vs_ir,
                source: self.span(&vtok.span),
            });
            if is_short {
                self.store_new_local_from_stack(vtok, val_ty)?;
            } else {
                let loc = self.lookup_local(vtok)?;
                self.store_existing_local_from_stack(&loc, &vtok.span)?;
            }
        }

        self.parse_block_contents()?;
        self.scopes.pop();
        self.local_consts.pop();
        self.jump_to(post_blk);

        let ctx = self.loops.pop().expect("loop ctx");
        if !ctx.breaks.is_empty() {
            let target = *exit_blk.get_or_insert_with(|| self.new_block());
            for b in ctx.breaks {
                self.blocks[b].terminator = TerminatorV2::Jump { target };
            }
        }
        self.current_block = exit_blk;
        self.scopes.pop();
        self.local_consts.pop();
        Ok(false)
    }
}

// --- string ---
impl<'a> FnLowerer<'a, '_, '_, '_> {
    #[allow(clippy::too_many_arguments)]
    fn parse_range_string(
        &mut self,
        coll: &Expr,
        coll_ty: GoType,
        under: GoType,
        rspan: std::ops::Range<usize>,
        i64_id: TypeId,
        key_var: Option<Option<&'a Token<'a>>>,
        val_var: Option<Option<&'a Token<'a>>>,
        is_short: bool,
    ) -> Go1Result<bool> {
        // Go Core: `for idx, r := range str` (UTF-8 rune iteration with exact byte indices)
        if under == GoType::String {
            let s_slot = self.new_local(&GoType::String, rspan.clone())?;
            let len_slot = self.new_local(&GoType::Int, rspan.clone())?;
            let idx_slot = self.new_local(&GoType::Int, rspan.clone())?;
            let rune_slot = self.new_local(&GoType::Int32, rspan.clone())?;
            let width_slot = self.new_local(&GoType::Int, rspan.clone())?;
            self.emit_expr(coll, &coll_ty)?;
            self.emit_unwrap_to_underlying(&coll_ty);
            self.emit(InstructionV2::StoreLocal(s_slot));
            self.emit(InstructionV2::LoadLocal(s_slot));
            self.emit(InstructionV2::StringLen);
            self.emit(InstructionV2::StoreLocal(len_slot));
            self.emit(InstructionV2::ConstInt {
                ty: i64_id,
                bits: 0,
            });
            self.emit(InstructionV2::StoreLocal(idx_slot));

            let head = self.current_block.map(|_| self.new_block());
            let decode_blk = self.current_block.map(|_| self.new_block());
            let body_blk = self.current_block.map(|_| self.new_block());
            let post_blk = self.current_block.map(|_| self.new_block());
            let mut exit_blk = self.current_block.map(|_| self.new_block());
            self.jump_to(head);

            self.current_block = head;
            self.emit(InstructionV2::LoadLocal(idx_slot));
            self.emit(InstructionV2::LoadLocal(len_slot));
            self.emit(InstructionV2::CompareAt {
                ty: i64_id,
                op: CompareOpV2::Lt,
                source: self.span(&rspan),
            });
            if let (Some(d), Some(e)) = (decode_blk, exit_blk) {
                self.end_block(TerminatorV2::Branch {
                    if_true: d,
                    if_false: e,
                });
            }
            let src_sp = self.span(&rspan);
            self.emit_utf8_decode(
                decode_blk, body_blk, s_slot, idx_slot, rune_slot, width_slot, &rspan,
            )?;
            self.loops.push(LoopCtx {
                continue_block: post_blk,
                breaks: Vec::new(),
                has_break: false,
                label: self.pending_label.take(),
            });
            self.current_block = body_blk;
            self.scopes.push(BTreeMap::new());
            self.local_consts.push(BTreeMap::new());
            if let Some(Some(ktok)) = key_var {
                self.emit(InstructionV2::LoadLocal(idx_slot));
                if is_short {
                    self.store_new_local_from_stack(ktok, GoType::Int)?;
                } else {
                    let loc = self.lookup_local(ktok)?;
                    self.store_existing_local_from_stack(&loc, &ktok.span)?;
                }
            }
            if let Some(Some(vtok)) = val_var {
                self.emit(InstructionV2::LoadLocal(rune_slot));
                if is_short {
                    self.store_new_local_from_stack(vtok, GoType::Int32)?;
                } else {
                    let loc = self.lookup_local(vtok)?;
                    self.store_existing_local_from_stack(&loc, &vtok.span)?;
                }
            }
            self.parse_block_contents()?;
            self.scopes.pop();
            self.local_consts.pop();
            self.jump_to(post_blk);

            self.current_block = post_blk;
            self.emit(InstructionV2::LoadLocal(idx_slot));
            self.emit(InstructionV2::LoadLocal(width_slot));
            self.emit(InstructionV2::IntOpAt {
                ty: i64_id,
                op: IntOp::Add,
                overflow: OverflowMode::Wrapping,
                source: src_sp,
            });
            self.emit(InstructionV2::StoreLocal(idx_slot));
            self.jump_to(head);

            let ctx = self.loops.pop().expect("loop ctx");
            if !ctx.breaks.is_empty() {
                let target = *exit_blk.get_or_insert_with(|| self.new_block());
                for b in ctx.breaks {
                    self.blocks[b].terminator = TerminatorV2::Jump { target };
                }
            }
            self.current_block = exit_blk;
            self.scopes.pop();
            self.local_consts.pop();
            return Ok(false);
        }
        unreachable!("string ranges are dispatched by parse_for_range")
    }
}

// --- three_byte ---
impl<'a> FnLowerer<'a, '_, '_, '_> {
    #[allow(clippy::too_many_arguments)]
    fn emit_utf8_three_byte(
        &mut self,
        block: Option<usize>,
        body_blk: Option<usize>,
        b0_slot: usize,
        s_slot: usize,
        idx_slot: usize,
        rune_slot: usize,
        width_slot: usize,
        rspan: &std::ops::Range<usize>,
    ) -> Go1Result<()> {
        let u8_id = self.env.table.u8_id();
        let i32_id = self.env.table.i32_id();
        let i64_id = self.env.table.i64_id();
        let src_sp = self.span(rspan);
        self.current_block = block;
        // ((b0 & 0x0F) << 12) | ((b1 & 0x3F) << 6) | (b2 & 0x3F)
        self.emit(InstructionV2::LoadLocal(b0_slot));
        self.emit(InstructionV2::ConstInt {
            ty: i32_id,
            bits: 0x0F,
        });
        self.emit(InstructionV2::IntOpAt {
            ty: i32_id,
            op: IntOp::BitAnd,
            overflow: OverflowMode::Wrapping,
            source: src_sp.clone(),
        });
        self.emit(InstructionV2::ConstInt {
            ty: i32_id,
            bits: 12,
        });
        self.emit(InstructionV2::IntOpAt {
            ty: i32_id,
            op: IntOp::Shl,
            overflow: OverflowMode::Wrapping,
            source: src_sp.clone(),
        });
        for (byte_off, shift) in [(1u64, 6u64), (2u64, 0u64)] {
            self.emit(InstructionV2::LoadLocal(s_slot));
            self.emit(InstructionV2::LoadLocal(idx_slot));
            self.emit(InstructionV2::ConstInt {
                ty: i64_id,
                bits: byte_off,
            });
            self.emit(InstructionV2::IntOpAt {
                ty: i64_id,
                op: IntOp::Add,
                overflow: OverflowMode::Wrapping,
                source: src_sp.clone(),
            });
            self.emit(InstructionV2::StringIndexAt {
                source: src_sp.clone(),
            });
            self.emit(InstructionV2::CastAt {
                from: u8_id,
                to: i32_id,
                mode: CastMode::IntToInt,
                source: src_sp.clone(),
            });
            self.emit(InstructionV2::ConstInt {
                ty: i32_id,
                bits: 0x3F,
            });
            self.emit(InstructionV2::IntOpAt {
                ty: i32_id,
                op: IntOp::BitAnd,
                overflow: OverflowMode::Wrapping,
                source: src_sp.clone(),
            });
            if shift > 0 {
                self.emit(InstructionV2::ConstInt {
                    ty: i32_id,
                    bits: shift,
                });
                self.emit(InstructionV2::IntOpAt {
                    ty: i32_id,
                    op: IntOp::Shl,
                    overflow: OverflowMode::Wrapping,
                    source: src_sp.clone(),
                });
            }
            self.emit(InstructionV2::IntOpAt {
                ty: i32_id,
                op: IntOp::BitOr,
                overflow: OverflowMode::Wrapping,
                source: src_sp.clone(),
            });
        }
        self.emit(InstructionV2::StoreLocal(rune_slot));
        self.emit(InstructionV2::ConstInt {
            ty: i64_id,
            bits: 3,
        });
        self.emit(InstructionV2::StoreLocal(width_slot));
        self.jump_to(body_blk);
        Ok(())
    }
}

// --- two_byte ---
impl<'a> FnLowerer<'a, '_, '_, '_> {
    #[allow(clippy::too_many_arguments)]
    fn emit_utf8_two_byte(
        &mut self,
        block: Option<usize>,
        body_blk: Option<usize>,
        b0_slot: usize,
        s_slot: usize,
        idx_slot: usize,
        rune_slot: usize,
        width_slot: usize,
        rspan: &std::ops::Range<usize>,
    ) -> Go1Result<()> {
        let u8_id = self.env.table.u8_id();
        let i32_id = self.env.table.i32_id();
        let i64_id = self.env.table.i64_id();
        let src_sp = self.span(rspan);
        // 2-byte: ((b0 & 0x1F) << 6) | (s[idx+1] & 0x3F)
        self.current_block = block;
        self.emit(InstructionV2::LoadLocal(b0_slot));
        self.emit(InstructionV2::ConstInt {
            ty: i32_id,
            bits: 0x1F,
        });
        self.emit(InstructionV2::IntOpAt {
            ty: i32_id,
            op: IntOp::BitAnd,
            overflow: OverflowMode::Wrapping,
            source: src_sp.clone(),
        });
        self.emit(InstructionV2::ConstInt {
            ty: i32_id,
            bits: 6,
        });
        self.emit(InstructionV2::IntOpAt {
            ty: i32_id,
            op: IntOp::Shl,
            overflow: OverflowMode::Wrapping,
            source: src_sp.clone(),
        });
        self.emit(InstructionV2::LoadLocal(s_slot));
        self.emit(InstructionV2::LoadLocal(idx_slot));
        self.emit(InstructionV2::ConstInt {
            ty: i64_id,
            bits: 1,
        });
        self.emit(InstructionV2::IntOpAt {
            ty: i64_id,
            op: IntOp::Add,
            overflow: OverflowMode::Wrapping,
            source: src_sp.clone(),
        });
        self.emit(InstructionV2::StringIndexAt {
            source: src_sp.clone(),
        });
        self.emit(InstructionV2::CastAt {
            from: u8_id,
            to: i32_id,
            mode: CastMode::IntToInt,
            source: src_sp.clone(),
        });
        self.emit(InstructionV2::ConstInt {
            ty: i32_id,
            bits: 0x3F,
        });
        self.emit(InstructionV2::IntOpAt {
            ty: i32_id,
            op: IntOp::BitAnd,
            overflow: OverflowMode::Wrapping,
            source: src_sp.clone(),
        });
        self.emit(InstructionV2::IntOpAt {
            ty: i32_id,
            op: IntOp::BitOr,
            overflow: OverflowMode::Wrapping,
            source: src_sp.clone(),
        });
        self.emit(InstructionV2::StoreLocal(rune_slot));
        self.emit(InstructionV2::ConstInt {
            ty: i64_id,
            bits: 2,
        });
        self.emit(InstructionV2::StoreLocal(width_slot));
        self.jump_to(body_blk);
        Ok(())
    }
}

// --- utf8 ---
impl<'a> FnLowerer<'a, '_, '_, '_> {
    #[allow(clippy::too_many_arguments)]
    fn emit_utf8_decode(
        &mut self,
        decode_blk: Option<usize>,
        body_blk: Option<usize>,
        s_slot: usize,
        idx_slot: usize,
        rune_slot: usize,
        width_slot: usize,
        rspan: &std::ops::Range<usize>,
    ) -> Go1Result<()> {
        let i64_id = self.env.table.i64_id();
        // Decode UTF-8 sequence at s[idx] into (rune_slot: i32, width_slot: i64)
        self.current_block = decode_blk;
        let u8_id = self.env.table.u8_id();
        let i32_id = self.env.table.i32_id();
        let b0_slot = self.new_local(&GoType::Int32, rspan.clone())?;
        let src_sp = self.span(rspan);
        self.emit(InstructionV2::LoadLocal(s_slot));
        self.emit(InstructionV2::LoadLocal(idx_slot));
        self.emit(InstructionV2::StringIndexAt {
            source: src_sp.clone(),
        });
        self.emit(InstructionV2::CastAt {
            from: u8_id,
            to: i32_id,
            mode: CastMode::IntToInt,
            source: src_sp.clone(),
        });
        self.emit(InstructionV2::StoreLocal(b0_slot));

        // Check 1-byte ASCII: b0 < 0x80
        let ascii_blk = self.current_block.map(|_| self.new_block());
        let non_ascii_blk = self.current_block.map(|_| self.new_block());
        self.emit(InstructionV2::LoadLocal(b0_slot));
        self.emit(InstructionV2::ConstInt {
            ty: i32_id,
            bits: 0x80,
        });
        self.emit(InstructionV2::CompareAt {
            ty: i32_id,
            op: CompareOpV2::Lt,
            source: src_sp.clone(),
        });
        if let (Some(a), Some(na)) = (ascii_blk, non_ascii_blk) {
            self.end_block(TerminatorV2::Branch {
                if_true: a,
                if_false: na,
            });
        }
        self.current_block = ascii_blk;
        self.emit(InstructionV2::LoadLocal(b0_slot));
        self.emit(InstructionV2::StoreLocal(rune_slot));
        self.emit(InstructionV2::ConstInt {
            ty: i64_id,
            bits: 1,
        });
        self.emit(InstructionV2::StoreLocal(width_slot));
        self.jump_to(body_blk);

        // Multi-byte UTF-8: check 2-byte `(b0 & 0xE0) == 0xC0`, 3-byte `(b0 & 0xF0) == 0xE0`, 4-byte `(b0 & 0xF8) == 0xF0`
        self.current_block = non_ascii_blk;
        let two_blk = self.current_block.map(|_| self.new_block());
        let not_two_blk = self.current_block.map(|_| self.new_block());
        self.emit(InstructionV2::LoadLocal(b0_slot));
        self.emit(InstructionV2::ConstInt {
            ty: i32_id,
            bits: 0xE0,
        });
        self.emit(InstructionV2::IntOpAt {
            ty: i32_id,
            op: IntOp::BitAnd,
            overflow: OverflowMode::Wrapping,
            source: src_sp.clone(),
        });
        self.emit(InstructionV2::ConstInt {
            ty: i32_id,
            bits: 0xC0,
        });
        self.emit(InstructionV2::CompareAt {
            ty: i32_id,
            op: CompareOpV2::Eq,
            source: src_sp.clone(),
        });
        if let (Some(t2), Some(nt2)) = (two_blk, not_two_blk) {
            self.end_block(TerminatorV2::Branch {
                if_true: t2,
                if_false: nt2,
            });
        }
        self.emit_utf8_two_byte(
            two_blk, body_blk, b0_slot, s_slot, idx_slot, rune_slot, width_slot, rspan,
        )?;
        // 3-byte or 4-byte / invalid fallback
        self.current_block = not_two_blk;
        let three_blk = self.current_block.map(|_| self.new_block());
        let four_or_inv_blk = self.current_block.map(|_| self.new_block());
        self.emit(InstructionV2::LoadLocal(b0_slot));
        self.emit(InstructionV2::ConstInt {
            ty: i32_id,
            bits: 0xF0,
        });
        self.emit(InstructionV2::IntOpAt {
            ty: i32_id,
            op: IntOp::BitAnd,
            overflow: OverflowMode::Wrapping,
            source: src_sp.clone(),
        });
        self.emit(InstructionV2::ConstInt {
            ty: i32_id,
            bits: 0xE0,
        });
        self.emit(InstructionV2::CompareAt {
            ty: i32_id,
            op: CompareOpV2::Eq,
            source: src_sp.clone(),
        });
        if let (Some(t3), Some(f4)) = (three_blk, four_or_inv_blk) {
            self.end_block(TerminatorV2::Branch {
                if_true: t3,
                if_false: f4,
            });
        }
        self.emit_utf8_three_byte(
            three_blk, body_blk, b0_slot, s_slot, idx_slot, rune_slot, width_slot, rspan,
        )?;
        self.emit_utf8_four_byte(
            four_or_inv_blk,
            body_blk,
            b0_slot,
            s_slot,
            idx_slot,
            rune_slot,
            width_slot,
            rspan,
        )?;
        Ok(())
    }
}

// --- yield_env ---
type YieldEnvInfo = Option<(TypeId, GoType, Vec<(String, Local)>)>;

impl<'a> FnLowerer<'a, '_, '_, '_> {
    fn build_yield_env(
        &mut self,
        captured: Vec<(String, Local)>,
        rspan: std::ops::Range<usize>,
    ) -> YieldEnvInfo {
        if captured.is_empty() {
            return None;
        }
        let env_name = format!("__yield_env_{}", self.env.structs.len());
        let mut fields = Vec::with_capacity(captured.len());
        let mut ir_fields = Vec::with_capacity(captured.len());
        let mut offset = 0u64;
        for (idx, (cname, loc)) in captured.iter().enumerate() {
            let cptr_ty = GoType::Pointer(Box::new(loc.ty.clone()));
            let cptr_ir = self.env.intern_ir(&cptr_ty);
            fields.push(GoStructField {
                name: format!("c{idx}_{cname}"),
                ty: cptr_ty,
                embedded: false,
                byte_offset: offset,
            });
            ir_fields.push(StructFieldDef {
                name: format!("c{idx}_{cname}"),
                ty: cptr_ir,
                byte_offset: offset,
                bitfield: None,
                embedded: false,
            });
            offset += 8;
        }
        let def_digest = digest_bytes(format!("go1.yenv:{env_name}:{ir_fields:?}").as_bytes());
        let env_ir = self.env.table.intern(TypeKind::Struct {
            nominal_id: NominalId {
                profile: GO1_PROFILE.to_owned(),
                file: self.cursor.file.to_owned(),
                name: env_name.clone(),
                def_digest: def_digest.clone(),
            },
            fields: ir_fields,
            size: offset,
            align: 8,
            has_flex_array: false,
        });
        let sid = self.env.structs.len();
        self.env.structs.push(GoStructDef {
            name: env_name,
            file: self.cursor.file.to_owned(),
            span: rspan.clone(),
            fields,
            size: offset,
            align: 8,
            ir_id: env_ir,
            def_digest,
        });
        let env_ptr_ty = GoType::Pointer(Box::new(GoType::Struct(sid)));
        let env_ptr_ir = self.env.intern_ir(&env_ptr_ty);
        Some((env_ptr_ir, env_ptr_ty, captured))
    }
}

// --- parse_generic_call ---
impl<'a> FnLowerer<'a, '_, '_, '_> {
    fn parse_generic_call(&mut self, name_tok: &Token<'a>) -> Go1Result<Expr> {
        let tpl = &self.templates.funcs[name_tok.text];
        let explicit_type_args = if self.cursor.consume("[") {
            let mut list = Vec::new();
            while !self.cursor.consume("]") {
                list.push(
                    self.consume_type_with_generics()?
                        .ok_or_else(|| self.cursor.error("expected type argument"))?,
                );
                if self.cursor.consume("]") {
                    break;
                }
                self.cursor.expect(",")?;
            }
            Some(list)
        } else {
            None
        };
        self.cursor.expect("(")?;
        let mut raw_args = Vec::new();
        let mut spread_last = false;
        let closing = loop {
            if let Some(t) = self.cursor.peek().filter(|t| t.text == ")") {
                self.cursor.tokens.next();
                break t;
            }
            raw_args.push(self.parse_expr(1)?);
            if self.cursor.consume("...") {
                spread_last = true;
            }
            if self.cursor.peek().is_none_or(|t| t.text != ")") {
                self.cursor.expect(",")?;
            }
        };
        let call_span = name_tok.span.start..closing.span.end;
        let fixed_count = if tpl.variadic && !tpl.param_specs.is_empty() {
            tpl.param_specs.len() - 1
        } else {
            tpl.param_specs.len()
        };
        if tpl.variadic {
            if (spread_last && raw_args.len() != tpl.param_specs.len())
                || (!spread_last && raw_args.len() < fixed_count)
            {
                return Err(go1_error(
                    self.cursor.file,
                    call_span,
                    "E-GO1-CALL-ARITY",
                    "type_check",
                    format!(
                        "generic function {:?} expects at least {fixed_count} arguments, found {}",
                        name_tok.text,
                        raw_args.len()
                    ),
                ));
            }
        } else if raw_args.len() != tpl.param_specs.len() {
            return Err(go1_error(
                self.cursor.file,
                call_span,
                "E-GO1-CALL-ARITY",
                "type_check",
                format!(
                    "generic function {:?} expects {} arguments, found {}",
                    name_tok.text,
                    tpl.param_specs.len(),
                    raw_args.len()
                ),
            ));
        }

        let type_args: Vec<GoType> = if let Some(explicit) = explicit_type_args {
            if explicit.len() != tpl.type_params.len() {
                return Err(go1_error(
                    self.cursor.file,
                    call_span,
                    "E-TYPE-GENERIC-ARITY",
                    "type_check",
                    format!(
                        "generic function {:?} expects {} type arguments, found {}",
                        name_tok.text,
                        tpl.type_params.len(),
                        explicit.len()
                    ),
                ));
            }
            explicit
        } else {
            let tp_names: BTreeSet<&str> =
                tpl.type_params.iter().map(|p| p.name.as_str()).collect();
            let mut inferred: BTreeMap<String, GoType> = BTreeMap::new();
            for (idx, arg) in raw_args.iter().enumerate() {
                let pspec_idx = if tpl.variadic && idx >= fixed_count {
                    fixed_count
                } else {
                    idx
                };
                if let Some((_, pty_toks)) = tpl.param_specs.get(pspec_idx) {
                    let arg_ty = arg.concrete_ty();
                    unify_type_pattern(pty_toks, &arg_ty, &tp_names, &mut inferred);
                }
            }
            let mut out = Vec::with_capacity(tpl.type_params.len());
            for tp in &tpl.type_params {
                let Some(ty) = inferred.get(&tp.name).cloned() else {
                    return Err(go1_error(
                        self.cursor.file,
                        call_span,
                        "E-TYPE-GENERIC-INFER",
                        "type_check",
                        format!(
                            "cannot infer type argument {} for generic function {:?}",
                            tp.name, name_tok.text
                        ),
                    ));
                };
                out.push(ty);
            }
            out
        };

        let (fn_idx, param_tys, result_tys) =
            self.instantiate_generic_func_by_args(name_tok.text, &type_args, call_span.clone())?;

        // Pack variadic trailing arguments into slice literal if needed
        let args = if tpl.variadic && !spread_last && !param_tys.is_empty() {
            let var_slice_ty = param_tys[fixed_count].clone();
            let GoType::Slice(var_elem_ty) = self.env.underlying(&var_slice_ty).clone() else {
                unreachable!()
            };
            let mut packed = Vec::with_capacity(param_tys.len());
            let mut rest = Vec::new();
            for (idx, arg) in raw_args.into_iter().enumerate() {
                if idx < fixed_count {
                    self.check_assignable(&arg, &param_tys[idx], None, "E-TYPE-ARGUMENT")?;
                    packed.push(arg);
                } else {
                    self.check_assignable(&arg, &var_elem_ty, None, "E-TYPE-ARGUMENT")?;
                    rest.push(arg);
                }
            }
            packed.push(Expr {
                span: call_span.clone(),
                ty: Some(var_slice_ty.clone()),
                multi: Vec::new(),
                kind: ExprKind::SliceLit {
                    slice_ty: var_slice_ty,
                    elems: rest,
                },
            });
            packed
        } else {
            for (arg, pty) in raw_args.iter().zip(&param_tys) {
                self.check_assignable(arg, pty, None, "E-TYPE-ARGUMENT")?;
            }
            raw_args
        };
        let (ty, multi) = match result_tys.as_slice() {
            [] => (Some(GoType::Unit), Vec::new()),
            [single] => (Some(single.clone()), Vec::new()),
            many => (None, many.to_vec()),
        };
        Ok(Expr {
            span: call_span,
            ty,
            multi,
            kind: ExprKind::CallDirectTyped {
                function: fn_idx,
                param_tys,
                args,
            },
        })
    }

    fn instantiate_generic_func_by_args(
        &mut self,
        name: &str,
        type_args: &[GoType],
        call_span: Range<usize>,
    ) -> Go1Result<(usize, Vec<GoType>, Vec<GoType>)> {
        let tpl = &self.templates.funcs[name];
        // Bind type parameters into `env.by_name` BEFORE checking constraints so Go 1.26 self-referential constraints like `Adder[A]` resolve!
        let mut saved: Vec<(String, Option<GoType>)> = Vec::new();
        for (tp, arg_ty) in tpl.type_params.iter().zip(type_args) {
            let prev = self.env.by_name.insert(tp.name.clone(), arg_ty.clone());
            saved.push((tp.name.clone(), prev));
        }
        let mut check_err = None;
        for (arg_ty, tp) in type_args.iter().zip(&tpl.type_params) {
            if let Err(e) = self.env.check_generic_constraint_with_templates(
                arg_ty,
                &tp.constraint,
                Some(self.templates),
                self.cursor.file,
                call_span.clone(),
            ) {
                check_err = Some(e);
                break;
            }
        }
        if let Some(err) = check_err {
            for (pname, prev) in saved {
                if let Some(p) = prev {
                    self.env.by_name.insert(pname, p);
                } else {
                    self.env.by_name.remove(&pname);
                }
            }
            return Err(err);
        }

        let mangled = format!(
            "{name}${}",
            type_args
                .iter()
                .map(|t| self.env.display_name(t))
                .collect::<Vec<_>>()
                .join("$")
        );
        if let Some(existing) = self.env.instantiated_funcs.get(&mangled).cloned() {
            for (pname, prev) in saved {
                if let Some(p) = prev {
                    self.env.by_name.insert(pname, p);
                } else {
                    self.env.by_name.remove(&pname);
                }
            }
            return Ok(existing);
        }

        let mut param_tys = Vec::with_capacity(tpl.param_specs.len());
        let mut param_toks = Vec::with_capacity(tpl.param_specs.len());
        for (ptok, pty_toks) in &tpl.param_specs {
            let pty = self.resolve_type_slice_with_generics(pty_toks, tpl.file)?;
            param_tys.push(pty.clone());
            param_toks.push((*ptok, pty));
        }
        let mut result_tys = Vec::with_capacity(tpl.result_specs.len());
        let mut result_names = Vec::with_capacity(tpl.result_specs.len());
        for (rname, rtoks) in &tpl.result_specs {
            result_names.push(*rname);
            result_tys.push(self.resolve_type_slice_with_generics(rtoks, tpl.file)?);
        }
        let fn_idx = if self.emit_ir {
            self.env.reserve_extra_fn()
        } else {
            0
        };
        self.env.instantiated_funcs.insert(
            mangled.clone(),
            (fn_idx, param_tys.clone(), result_tys.clone()),
        );
        let ir_opt = self.lower_instantiated_body(
            tpl.file,
            &mangled,
            &param_toks,
            &result_tys,
            &result_names,
            tpl.body,
        )?;
        if let Some(ir) = ir_opt {
            self.env.set_extra_fn(fn_idx, ir);
        }
        for (pname, prev) in saved {
            if let Some(p) = prev {
                self.env.by_name.insert(pname, p);
            } else {
                self.env.by_name.remove(&pname);
            }
        }
        Ok((fn_idx, param_tys, result_tys))
    }
}

// --- parse_generic_method_call ---
impl<'a> FnLowerer<'a, '_, '_, '_> {
    /// Go 1.27: Generic method call `recv.Method[T](args)` or `recv.Method(args)`.
    fn parse_generic_method_call(
        &mut self,
        recv_expr: Expr,
        base_ty: &GoType,
        gkey: &(String, String),
        method_tok: &Token<'a>,
    ) -> Go1Result<Expr> {
        let mtpl = &self.templates.generic_methods[gkey];
        let explicit_type_args = if self.cursor.consume("[") {
            let mut list = Vec::new();
            while !self.cursor.consume("]") {
                list.push(
                    self.consume_type_with_generics()?
                        .ok_or_else(|| self.cursor.error("expected type argument"))?,
                );
                if self.cursor.consume("]") {
                    break;
                }
                self.cursor.expect(",")?;
            }
            Some(list)
        } else {
            None
        };
        self.cursor.expect("(")?;
        let mut raw_args = Vec::new();
        let mut spread_last = false;
        let closing = loop {
            if let Some(t) = self.cursor.peek().filter(|t| t.text == ")") {
                self.cursor.tokens.next();
                break t;
            }
            raw_args.push(self.parse_expr(1)?);
            if self.cursor.consume("...") {
                spread_last = true;
            }
            if self.cursor.peek().is_none_or(|t| t.text != ")") {
                self.cursor.expect(",")?;
            }
        };
        let call_span = recv_expr.span.start..closing.span.end;
        let fixed_count = if mtpl.variadic && !mtpl.param_specs.is_empty() {
            mtpl.param_specs.len() - 1
        } else {
            mtpl.param_specs.len()
        };
        let type_args: Vec<GoType> = if let Some(explicit) = explicit_type_args {
            if explicit.len() != mtpl.method_type_params.len() {
                return Err(go1_error(
                    self.cursor.file,
                    call_span,
                    "E-TYPE-GENERIC-ARITY",
                    "type_check",
                    format!(
                        "generic method {:?} expects {} type arguments, found {}",
                        method_tok.text,
                        mtpl.method_type_params.len(),
                        explicit.len()
                    ),
                ));
            }
            explicit
        } else {
            let tp_names: BTreeSet<&str> = mtpl
                .method_type_params
                .iter()
                .map(|p| p.name.as_str())
                .collect();
            let mut inferred: BTreeMap<String, GoType> = BTreeMap::new();
            for (idx, arg) in raw_args.iter().enumerate() {
                let pspec_idx = if mtpl.variadic && idx >= fixed_count {
                    fixed_count
                } else {
                    idx
                };
                if let Some((_, pty_toks)) = mtpl.param_specs.get(pspec_idx) {
                    let arg_ty = arg.concrete_ty();
                    unify_type_pattern(pty_toks, &arg_ty, &tp_names, &mut inferred);
                }
            }
            let mut out = Vec::with_capacity(mtpl.method_type_params.len());
            for tp in &mtpl.method_type_params {
                let Some(ty) = inferred.get(&tp.name).cloned() else {
                    return Err(go1_error(
                        self.cursor.file,
                        call_span,
                        "E-TYPE-GENERIC-INFER",
                        "type_check",
                        format!(
                            "cannot infer type argument {} for generic method {:?}",
                            tp.name, method_tok.text
                        ),
                    ));
                };
                out.push(ty);
            }
            out
        };

        let mut saved: Vec<(String, Option<GoType>)> = Vec::new();
        for (tp, arg_ty) in mtpl.method_type_params.iter().zip(&type_args) {
            let prev = self.env.by_name.insert(tp.name.clone(), arg_ty.clone());
            saved.push((tp.name.clone(), prev));
        }
        for (arg_ty, tp) in type_args.iter().zip(&mtpl.method_type_params) {
            if let Err(err) = self.env.check_generic_constraint_with_templates(
                arg_ty,
                &tp.constraint,
                Some(self.templates),
                self.cursor.file,
                call_span.clone(),
            ) {
                for (pname, prev) in saved {
                    if let Some(p) = prev {
                        self.env.by_name.insert(pname, p);
                    } else {
                        self.env.by_name.remove(&pname);
                    }
                }
                return Err(err);
            }
        }

        let mangled = format!(
            "{}.{}${}",
            gkey.0,
            gkey.1,
            type_args
                .iter()
                .map(|t| self.env.display_name(t))
                .collect::<Vec<_>>()
                .join("$")
        );
        let base_inner = match base_ty {
            GoType::Pointer(inner) => (**inner).clone(),
            other => other.clone(),
        };
        let recv_ty = if mtpl.recv_is_ptr {
            GoType::Pointer(Box::new(base_inner))
        } else {
            base_inner
        };
        self.env.intern_ir(&recv_ty);

        let (fn_idx, explicit_params, result_tys) =
            if let Some(existing) = self.env.instantiated_funcs.get(&mangled).cloned() {
                existing
            } else {
                let mut explicit_params = Vec::with_capacity(mtpl.param_specs.len());
                let recv_tok = mtpl.recv_param_name.unwrap_or(mtpl.method_name);
                let mut full_param_toks = vec![(recv_tok, recv_ty.clone())];
                for (ptok, pty_toks) in &mtpl.param_specs {
                    let pty = self.resolve_type_slice_with_generics(pty_toks, mtpl.file)?;
                    explicit_params.push(pty.clone());
                    full_param_toks.push((*ptok, pty));
                }
                let mut result_tys = Vec::with_capacity(mtpl.result_specs.len());
                let mut result_names = Vec::with_capacity(mtpl.result_specs.len());
                for (rname, rtoks) in &mtpl.result_specs {
                    result_names.push(*rname);
                    result_tys.push(self.resolve_type_slice_with_generics(rtoks, mtpl.file)?);
                }
                let fn_idx = if self.emit_ir {
                    self.env.reserve_extra_fn()
                } else {
                    0
                };
                self.env.instantiated_funcs.insert(
                    mangled.clone(),
                    (fn_idx, explicit_params.clone(), result_tys.clone()),
                );
                let ir_opt = self.lower_instantiated_body(
                    mtpl.file,
                    &mangled,
                    &full_param_toks,
                    &result_tys,
                    &result_names,
                    mtpl.body,
                )?;
                if let Some(ir) = ir_opt {
                    self.env.set_extra_fn(fn_idx, ir);
                }
                (fn_idx, explicit_params, result_tys)
            };
        for (pname, prev) in saved {
            if let Some(p) = prev {
                self.env.by_name.insert(pname, p);
            } else {
                self.env.by_name.remove(&pname);
            }
        }

        let args = if mtpl.variadic && !spread_last && !explicit_params.is_empty() {
            let var_slice_ty = explicit_params[fixed_count].clone();
            let GoType::Slice(var_elem_ty) = self.env.underlying(&var_slice_ty).clone() else {
                unreachable!()
            };
            let mut packed = Vec::with_capacity(explicit_params.len());
            let mut rest = Vec::new();
            for (idx, arg) in raw_args.into_iter().enumerate() {
                if idx < fixed_count {
                    self.check_assignable(&arg, &explicit_params[idx], None, "E-TYPE-ARGUMENT")?;
                    packed.push(arg);
                } else {
                    self.check_assignable(&arg, &var_elem_ty, None, "E-TYPE-ARGUMENT")?;
                    rest.push(arg);
                }
            }
            packed.push(Expr {
                span: call_span.clone(),
                ty: Some(var_slice_ty.clone()),
                multi: Vec::new(),
                kind: ExprKind::SliceLit {
                    slice_ty: var_slice_ty,
                    elems: rest,
                },
            });
            packed
        } else {
            for (arg, pty) in raw_args.iter().zip(&explicit_params) {
                self.check_assignable(arg, pty, None, "E-TYPE-ARGUMENT")?;
            }
            raw_args
        };
        let base_is_ptr = matches!(base_ty, GoType::Pointer(_));
        let auto_addr = mtpl.recv_is_ptr && !base_is_ptr;
        let auto_deref = !mtpl.recv_is_ptr && base_is_ptr;
        let (ty, multi) = match result_tys.as_slice() {
            [] => (Some(GoType::Unit), Vec::new()),
            [single] => (Some(single.clone()), Vec::new()),
            many => (None, many.to_vec()),
        };
        Ok(Expr {
            span: call_span,
            ty,
            multi,
            kind: ExprKind::CallMethod {
                receiver: Box::new(recv_expr),
                auto_addr,
                auto_deref,
                embed_path: Vec::new(),
                function: fn_idx,
                param_tys: explicit_params,
                args,
            },
        })
    }
}

// --- parse_go_stmt ---
impl<'a> FnLowerer<'a, '_, '_, '_> {
    fn parse_go_stmt(&mut self) -> Go1Result<()> {
        let go_tok = self.cursor.tokens.next().expect("go");
        let call = self.parse_expr(1)?;
        let span = go_tok.span.start..call.span.end;
        if !self.emit_ir || self.current_block.is_none() {
            return Ok(());
        }
        let src = self.span(&span);
        match &call.kind {
            ExprKind::Call { function, args } => {
                let callee_name = self
                    .indices
                    .iter()
                    .find_map(|(name, &i)| (i == *function).then_some(name.as_str()))
                    .expect("callee");
                let param_tys: Vec<GoType> = self.definitions[callee_name]
                    .params
                    .iter()
                    .map(|p| p.ty.clone())
                    .collect();
                for (arg, pty) in args.iter().zip(&param_tys) {
                    self.emit_expr(arg, pty)?;
                }
                self.emit(InstructionV2::SpawnGoroutineDirect {
                    function: *function,
                    source: src,
                });
                Ok(())
            }
            ExprKind::CallDirectTyped {
                function,
                param_tys,
                args,
            } => {
                for (arg, pty) in args.iter().zip(param_tys) {
                    self.emit_expr(arg, pty)?;
                }
                self.emit(InstructionV2::SpawnGoroutineDirect {
                    function: *function,
                    source: src,
                });
                Ok(())
            }
            ExprKind::CallIndirect {
                callee,
                func_ty,
                args,
            } => {
                let GoType::Func { params, .. } = self.env.underlying(func_ty).clone() else {
                    unreachable!()
                };
                self.emit_expr(callee, func_ty)?;
                for (arg, pty) in args.iter().zip(&params) {
                    self.emit_expr(arg, pty)?;
                }
                let fir = self.env.intern_ir(func_ty);
                self.emit(InstructionV2::SpawnGoroutineIndirect {
                    func_ty: fir,
                    source: src,
                });
                Ok(())
            }
            _ => Err(go1_error(
                self.cursor.file,
                span,
                "E-GO1-SYNTAX",
                "type_check",
                "go statement requires a function or closure call",
            )),
        }
    }
}

// --- parse_map_literal ---
impl<'a> FnLowerer<'a, '_, '_, '_> {
    fn parse_map_literal(&mut self, open_span: Range<usize>) -> Go1Result<Expr> {
        self.cursor.expect("[")?;
        let key_ty = self.cursor.expect_type(self.env)?;
        self.cursor.expect("]")?;
        if !self.env.is_comparable(&key_ty) {
            return Err(go1_error(
                self.cursor.file,
                open_span,
                "E-TYPE-MAP-KEY",
                "type_check",
                format!(
                    "invalid map key type {} (not comparable)",
                    self.env.display_name(&key_ty)
                ),
            ));
        }
        let val_ty = self.cursor.expect_type(self.env)?;
        let map_ty = GoType::Map(Box::new(key_ty.clone()), Box::new(val_ty.clone()));
        self.env.intern_ir(&map_ty);
        self.cursor.expect("{")?;
        let mut entries = Vec::new();
        while !self.cursor.consume("}") {
            if self.cursor.consume(";") {
                continue;
            }
            let k = self.parse_expr(1)?;
            self.check_assignable(&k, &key_ty, None, "E-TYPE-ASSIGN")?;
            self.cursor.expect(":")?;
            let v = self.parse_expr(1)?;
            self.check_assignable(&v, &val_ty, None, "E-TYPE-ASSIGN")?;
            entries.push((k, v));
            if self.cursor.consume("}") {
                break;
            }
            self.cursor.expect(",")?;
            let _ = self.cursor.consume(";");
        }
        Ok(Expr {
            span: open_span,
            ty: Some(map_ty.clone()),
            multi: Vec::new(),
            kind: ExprKind::MapLit { map_ty, entries },
        })
    }
}

// --- parse_multi_assign_rest ---
impl<'a> FnLowerer<'a, '_, '_, '_> {
    fn parse_multi_assign_rest(
        &mut self,
        mut targets: Vec<Option<&'a Token<'a>>>,
    ) -> Go1Result<()> {
        loop {
            if self.cursor.consume("_") {
                targets.push(None);
            } else {
                targets.push(Some(self.cursor.expect_identifier()?));
            }
            if !self.cursor.consume(",") {
                break;
            }
        }
        let is_short = self.cursor.consume(":=");
        if !is_short {
            self.cursor.expect("=")?;
        }
        let mut rhs = self.parse_expr(1)?;
        if self.cursor.consume(",") {
            let mut rhs_list = vec![rhs];
            loop {
                rhs_list.push(self.parse_expr(1)?);
                if !self.cursor.consume(",") {
                    break;
                }
            }
            if rhs_list.len() != targets.len() {
                return Err(go1_error(
                    self.cursor.file,
                    rhs_list[0].span.clone(),
                    "E-TYPE-ASSIGN",
                    "type_check",
                    format!(
                        "assignment count mismatch: {} variables but {} values",
                        targets.len(),
                        rhs_list.len()
                    ),
                ));
            }
            // Evaluate all RHS expressions into temp slots before mutating any LHS (handles swaps like `a, b = b, a%b`)
            let mut temp_slots: Vec<(usize, GoType)> = Vec::with_capacity(targets.len());
            for (target, rexpr) in targets.iter().zip(&rhs_list) {
                let target_ty = match target {
                    None => self.resolve_expr_type(rexpr, None)?,
                    Some(tok) if is_short => {
                        if let Some(existing) = self.scopes.last().and_then(|s| s.get(tok.text)) {
                            let existing_ty = existing.ty.clone();
                            self.check_assignable(rexpr, &existing_ty, None, "E-TYPE-ASSIGN")?;
                            existing_ty
                        } else {
                            self.resolve_expr_type(rexpr, None)?
                        }
                    }
                    Some(tok) => {
                        let loc = self.lookup_local(tok)?;
                        self.check_assignable(rexpr, &loc.ty, None, "E-TYPE-ASSIGN")?;
                        loc.ty
                    }
                };
                let slot = self.new_local(&target_ty, rexpr.span.clone())?;
                self.emit_expr(rexpr, &target_ty)?;
                self.emit(InstructionV2::StoreLocal(slot));
                temp_slots.push((slot, target_ty));
            }
            for (target, (slot, rty)) in targets.iter().zip(temp_slots) {
                match target {
                    None => {}
                    Some(tok) if is_short => {
                        self.emit(InstructionV2::LoadLocal(slot));
                        if let Some(existing) =
                            self.scopes.last().and_then(|s| s.get(tok.text)).cloned()
                        {
                            self.store_existing_local_from_stack(&existing, &tok.span)?;
                        } else {
                            self.store_new_local_from_stack(tok, rty)?;
                        }
                    }
                    Some(tok) => {
                        let loc = self.lookup_local(tok)?;
                        self.emit(InstructionV2::LoadLocal(slot));
                        self.store_existing_local_from_stack(&loc, &tok.span)?;
                    }
                }
            }
            return Ok(());
        }
        // Support comma-ok map lookup `v, ok := m[k]` and type assertion `v, ok := x.(T)`
        let mut rhs_types = rhs.multi.clone();
        if rhs_types.is_empty() && targets.len() == 2 {
            match &mut rhs.kind {
                ExprKind::MapIndex { map_ty, .. } => {
                    let GoType::Map(_, val_ty) = self.env.underlying(map_ty).clone() else {
                        unreachable!()
                    };
                    rhs_types = vec![*val_ty, GoType::Bool];
                }
                ExprKind::TypeAssert {
                    target_ty, checked, ..
                } => {
                    *checked = true;
                    rhs_types = vec![target_ty.clone(), GoType::Bool];
                }
                ExprKind::ChanRecv {
                    chan_ty, checked, ..
                } => {
                    let GoType::Chan(elem, _) = self.env.underlying(chan_ty).clone() else {
                        unreachable!()
                    };
                    *checked = true;
                    rhs_types = vec![*elem, GoType::Bool];
                }
                _ => {}
            }
        }
        if rhs_types.len() != targets.len() {
            return Err(go1_error(
                self.cursor.file,
                rhs.span,
                "E-TYPE-ASSIGN",
                "type_check",
                format!(
                    "assignment count mismatch: {} variables but {} values",
                    targets.len(),
                    rhs_types.len().max(1)
                ),
            ));
        }
        self.emit_multi_expr(&rhs)?;
        for (target, rty) in targets.iter().zip(&rhs_types).rev() {
            match target {
                None => self.emit(InstructionV2::Drop),
                Some(tok) if is_short => {
                    self.store_new_local_from_stack(tok, rty.clone())?;
                }
                Some(tok) => {
                    let loc = self.lookup_local(tok)?;
                    if loc.ty != *rty {
                        return Err(type_mismatch(
                            self.cursor.file,
                            tok.span.clone(),
                            "E-TYPE-ASSIGN",
                            &loc.ty,
                            rty,
                            self.env,
                            "go1/0.2.assign.exact-type",
                            "type.assign.exact",
                        ));
                    }
                    self.store_existing_local_from_stack(&loc, &tok.span)?;
                }
            }
        }
        Ok(())
    }

    fn store_new_local_from_stack(&mut self, tok: &Token<'a>, ty: GoType) -> Go1Result<()> {
        if self.escaped.contains(tok.text) {
            let tmp = self.new_local(&ty, tok.span.clone())?;
            self.emit(InstructionV2::StoreLocal(tmp));
            let ptr_ty = GoType::Pointer(Box::new(ty.clone()));
            let ptr_ir = self.env.intern_ir(&ptr_ty);
            let cell_slot = self.new_local(&ptr_ty, tok.span.clone())?;
            let sp = self.span(&tok.span);
            self.emit(InstructionV2::HeapAllocAt {
                ptr_ty: ptr_ir,
                count_on_stack: false,
                source: sp.clone(),
            });
            self.emit(InstructionV2::StoreLocal(cell_slot));
            self.emit(InstructionV2::LoadLocal(cell_slot));
            self.emit(InstructionV2::LoadLocal(tmp));
            self.emit(InstructionV2::StorePtrAt {
                ptr_ty: ptr_ir,
                volatile: false,
                atomic: false,
                source: sp,
            });
            self.register_local_with_escape(tok, cell_slot, ty, true)
        } else {
            let slot = self.new_local(&ty, tok.span.clone())?;
            self.emit(InstructionV2::StoreLocal(slot));
            self.register_local_with_escape(tok, slot, ty, false)
        }
    }

    fn store_existing_local_from_stack(
        &mut self,
        loc: &Local,
        span: &Range<usize>,
    ) -> Go1Result<()> {
        if loc.is_heap_cell {
            let tmp = self.new_local(&loc.ty, span.clone())?;
            self.emit(InstructionV2::StoreLocal(tmp));
            let ptr_ty = GoType::Pointer(Box::new(loc.ty.clone()));
            let ptr_ir = self.env.intern_ir(&ptr_ty);
            self.emit(InstructionV2::LoadLocal(loc.slot));
            self.emit(InstructionV2::LoadLocal(tmp));
            self.emit(InstructionV2::StorePtrAt {
                ptr_ty: ptr_ir,
                volatile: false,
                atomic: false,
                source: self.span(span),
            });
        } else {
            self.emit(InstructionV2::StoreLocal(loc.slot));
        }
        Ok(())
    }

    fn parse_var(&mut self) -> Go1Result<()> {
        self.cursor.expect("var")?;
        if self.cursor.consume("(") {
            while !self.cursor.consume(")") {
                if self.cursor.consume(";") {
                    continue;
                }
                self.parse_single_var_spec()?;
                let _ = self.cursor.consume(";");
            }
            return Ok(());
        }
        self.parse_single_var_spec()
    }
}

// --- parse_named_statement ---
impl<'a> FnLowerer<'a, '_, '_, '_> {
    fn parse_named_statement(&mut self) -> Go1Result<()> {
        let first = self.cursor.expect_identifier()?;
        if first.text == "close" && self.cursor.consume("(") {
            return self.parse_close_stmt(first);
        }
        if first.text == "clear" && self.cursor.consume("(") {
            return self.parse_clear_stmt(first);
        }
        if first.text == "panic" && self.cursor.consume("(") {
            return self.parse_panic_stmt(first);
        }
        if first.text == "copy" && self.cursor.consume("(") {
            return self.parse_copy_stmt(first);
        }
        if first.text == "delete" && self.cursor.consume("(") {
            return self.parse_delete_stmt(first);
        }
        if self.templates.funcs.contains_key(first.text)
            && self
                .cursor
                .peek()
                .is_some_and(|t| matches!(t.text, "(" | "["))
        {
            return self.parse_generic_call_stmt(first);
        }
        if self.cursor.consume("(") {
            return self.parse_indirect_call_stmt(first);
        }
        if self.cursor.consume(",") {
            return self.parse_multi_assign_rest(vec![Some(first)]);
        }
        if self.cursor.consume(":=") {
            return self.parse_short_var_decl_stmt(first);
        }
        // Optional postfix selector/index/call chain on a package-level variable.
        if self.parse_pkgvar_call_stmt(first)? {
            return Ok(());
        }

        let loc = self.lookup_local(first)?;
        if let Some(facts) = self.facts.as_deref_mut() {
            facts.local(self.cursor.file, &first.span, &loc.declaration);
        }
        let mut lhs = if loc.ty.is_poisoned() {
            Expr::error_expr(first.span.clone(), loc.poison_root.clone(), false)
        } else {
            Expr {
                span: first.span.clone(),
                ty: Some(loc.ty.clone()),
                multi: Vec::new(),
                kind: if loc.is_heap_cell {
                    ExprKind::LoadCell {
                        slot: loc.slot,
                        ty: loc.ty.clone(),
                    }
                } else {
                    ExprKind::Load(loc.slot)
                },
            }
        };
        lhs = self.parse_postfix(lhs)?;

        if self.cursor.consume(",") {
            return self.parse_multi_lvalue_assign(lhs, loc);
        }
        if self.cursor.consume("<-") {
            return self.parse_channel_send_stmt(lhs);
        }
        if matches!(
            lhs.kind,
            ExprKind::CallMethod { .. }
                | ExprKind::CallInterface { .. }
                | ExprKind::CallIndirect { .. }
        ) {
            return self.parse_discarded_call_stmt(first, &lhs);
        }
        if self.parse_incdec_stmt(first, &lhs, &loc)?.is_some() {
            return Ok(());
        }
        if self
            .parse_compound_assign_stmt(first, &lhs, &loc)?
            .is_some()
        {
            return Ok(());
        }
        self.parse_plain_assign_stmt(first, &lhs, &loc)
    }
}

// --- assign ---
impl<'a> FnLowerer<'a, '_, '_, '_> {
    /// Handles a general multi-lvalue assignment after the separator comma was consumed.
    fn parse_multi_lvalue_assign(&mut self, lhs: Expr, loc: Local) -> Go1Result<()> {
        let mut lhs_items: Vec<(Expr, Local)> = vec![(lhs, loc)];
        loop {
            let next_tok = self.cursor.expect_identifier()?;
            let next_loc = self.lookup_local(next_tok)?;
            let base = Expr {
                span: next_tok.span.clone(),
                ty: Some(next_loc.ty.clone()),
                multi: Vec::new(),
                kind: if next_loc.is_heap_cell {
                    ExprKind::LoadCell {
                        slot: next_loc.slot,
                        ty: next_loc.ty.clone(),
                    }
                } else {
                    ExprKind::Load(next_loc.slot)
                },
            };
            let full_lhs = self.parse_postfix(base)?;
            lhs_items.push((full_lhs, next_loc));
            if !self.cursor.consume(",") {
                break;
            }
        }
        self.cursor.expect("=")?;
        let mut rhs_list = Vec::new();
        loop {
            rhs_list.push(self.parse_expr(1)?);
            if !self.cursor.consume(",") {
                break;
            }
        }
        if rhs_list.len() == 1 && rhs_list[0].multi.len() == lhs_items.len() {
            let r_expr = &rhs_list[0];
            let mut temp_slots = Vec::with_capacity(lhs_items.len());
            for ((l_expr, _), actual_ty) in lhs_items.iter().zip(&r_expr.multi) {
                let lty = l_expr.concrete_ty();
                if actual_ty != &lty {
                    return Err(type_mismatch(
                        self.cursor.file,
                        r_expr.span.clone(),
                        "E-TYPE-ASSIGN",
                        &lty,
                        actual_ty,
                        self.env,
                        "type.assign.exact",
                        "type.assign.exact",
                    ));
                }
                temp_slots.push((self.new_local(&lty, r_expr.span.clone())?, lty));
            }
            self.emit_multi_expr(r_expr)?;
            for (slot, _) in temp_slots.iter().rev() {
                self.emit(InstructionV2::StoreLocal(*slot));
            }
            for ((l_expr, l_loc), (slot, lty)) in lhs_items.iter().zip(temp_slots) {
                let tmp = Expr {
                    span: r_expr.span.clone(),
                    ty: Some(lty),
                    multi: Vec::new(),
                    kind: ExprKind::Load(slot),
                };
                self.store_lvalue(l_expr, &tmp, l_loc)?;
            }
            return Ok(());
        }
        if rhs_list.len() != lhs_items.len() {
            return Err(go1_error(
                self.cursor.file,
                rhs_list[0].span.clone(),
                "E-TYPE-ASSIGN",
                "type_check",
                format!(
                    "assignment count mismatch: {} targets but {} values",
                    lhs_items.len(),
                    rhs_list.len()
                ),
            ));
        }
        let mut temp_loads = Vec::with_capacity(lhs_items.len());
        for ((l_expr, _), r_expr) in lhs_items.iter().zip(&rhs_list) {
            let lty = l_expr.concrete_ty();
            self.check_assignable(r_expr, &lty, None, "E-TYPE-ASSIGN")?;
            let slot = self.new_local(&lty, r_expr.span.clone())?;
            self.emit_expr(r_expr, &lty)?;
            self.emit(InstructionV2::StoreLocal(slot));
            temp_loads.push(Expr {
                span: r_expr.span.clone(),
                ty: Some(lty),
                multi: Vec::new(),
                kind: ExprKind::Load(slot),
            });
        }
        for ((l_expr, l_loc), tmp) in lhs_items.iter().zip(&temp_loads) {
            self.store_lvalue(l_expr, tmp, l_loc)?;
        }
        Ok(())
    }

    /// Handles a plain `=` assignment.
    fn parse_plain_assign_stmt(
        &mut self,
        first: &Token<'a>,
        lhs: &Expr,
        loc: &Local,
    ) -> Go1Result<()> {
        self.cursor.expect("=")?;
        let rhs = self.parse_expr(1)?;
        let is_bare_local = matches!(lhs.kind, ExprKind::Load(_) | ExprKind::LoadCell { .. });
        if is_bare_local {
            let rhs_is_nil = matches!(rhs.kind, ExprKind::Const(ConstValue::Nil));
            self.set_slot_nil(
                loc.slot,
                rhs_is_nil,
                if rhs_is_nil {
                    Some(rhs.span.clone())
                } else {
                    None
                },
            );
            self.set_slot_closed(loc.slot, false, None);
        } else {
            self.mark_local_read(first.text);
        }
        self.store_lvalue(lhs, &rhs, loc)
    }
}

// --- builtins ---
impl<'a> FnLowerer<'a, '_, '_, '_> {
    /// Handles a `close(channel)` statement.
    fn parse_close_stmt(&mut self, first: &Token<'a>) -> Go1Result<()> {
        let ch_expr = self.parse_expr(1)?;
        let end = self
            .cursor
            .peek()
            .map_or(self.cursor.source_len, |t| t.span.end);
        self.cursor.expect(")")?;
        let cty = ch_expr.concrete_ty();
        let GoType::Chan(_, dir) = self.env.underlying(&cty).clone() else {
            return Err(go1_error(
                self.cursor.file,
                ch_expr.span,
                "E-TYPE-ARGUMENT",
                "type_check",
                "close() requires a channel argument",
            ));
        };
        if dir == ChanDir::RecvOnly {
            return Err(go1_error(
                self.cursor.file,
                first.span.start..end,
                "E-TYPE-CHAN-DIR",
                "type_check",
                "cannot close receive-only channel",
            ));
        }
        if let ExprKind::Load(slot) | ExprKind::LoadCell { slot, .. } = ch_expr.kind {
            self.set_slot_closed(slot, true, Some(first.span.start..end));
        }
        if self.emit_ir && self.current_block.is_some() {
            self.emit_expr(&ch_expr, &cty)?;
            let u = self.emit_unwrap_to_underlying(&cty);
            let cir = self.env.intern_ir(&u);
            self.emit(InstructionV2::ChanCloseAt {
                chan_ty: cir,
                source: self.span(&(first.span.start..end)),
            });
        }
        Ok(())
    }

    /// Handles a `panic(value)` statement.
    fn parse_panic_stmt(&mut self, first: &Token<'a>) -> Go1Result<()> {
        let msg = self.parse_expr(1)?;
        let end = self
            .cursor
            .peek()
            .map_or(self.cursor.source_len, |t| t.span.end);
        self.cursor.expect(")")?;
        let any_ty = GoType::Interface(0);
        if self.emit_ir && self.current_block.is_some() {
            self.emit_expr(&msg, &any_ty)?;
            let any_ir = self.env.intern_ir(&any_ty);
            self.emit(InstructionV2::PanicAt {
                any_ty: any_ir,
                source: self.span(&(first.span.start..end)),
            });
        }
        Ok(())
    }

    /// Handles a `copy(dst, src)` statement.
    fn parse_copy_stmt(&mut self, first: &Token<'a>) -> Go1Result<()> {
        let dst = self.parse_expr(1)?;
        self.cursor.expect(",")?;
        let src = self.parse_expr(1)?;
        let end = self
            .cursor
            .peek()
            .map_or(self.cursor.source_len, |t| t.span.end);
        self.cursor.expect(")")?;
        let dty = dst.concrete_ty();
        let sty = src.concrete_ty();
        if dty != sty || !matches!(self.env.underlying(&dty), GoType::Slice(_)) {
            return Err(go1_error(
                self.cursor.file,
                first.span.start..end,
                "E-TYPE-ARGUMENT",
                "type_check",
                "copy() requires matching slice types",
            ));
        }
        let copy_expr = Expr {
            span: first.span.start..end,
            ty: Some(GoType::Int),
            multi: Vec::new(),
            kind: ExprKind::BuiltinCopy {
                dst: Box::new(dst),
                src: Box::new(src),
                slice_ty: dty,
            },
        };
        self.emit_expr(&copy_expr, &GoType::Int)?;
        self.emit(InstructionV2::Drop);
        Ok(())
    }

    /// Handles a `delete(map, key)` statement.
    fn parse_delete_stmt(&mut self, first: &Token<'a>) -> Go1Result<()> {
        let map_expr = self.parse_expr(1)?;
        self.cursor.expect(",")?;
        let key_expr = self.parse_expr(1)?;
        let end = self
            .cursor
            .peek()
            .map_or(self.cursor.source_len, |t| t.span.end);
        self.cursor.expect(")")?;
        let mty = map_expr.concrete_ty();
        let GoType::Map(kty, _) = self.env.underlying(&mty).clone() else {
            return Err(go1_error(
                self.cursor.file,
                map_expr.span,
                "E-TYPE-ARGUMENT",
                "type_check",
                "delete() first argument must be a map",
            ));
        };
        self.check_assignable(&key_expr, &kty, None, "E-TYPE-ARGUMENT")?;
        if self.emit_ir && self.current_block.is_some() {
            self.emit_expr(&map_expr, &mty)?;
            self.emit_unwrap_to_underlying(&mty);
            self.emit_expr(&key_expr, &kty)?;
            let map_under = self.env.underlying(&mty).clone();
            let map_ir = self.env.intern_ir(&map_under);
            self.emit(InstructionV2::MapDeleteAt {
                map_ty: map_ir,
                source: self.span(&(first.span.start..end)),
            });
        }
        Ok(())
    }
}

// --- calls ---
impl<'a> FnLowerer<'a, '_, '_, '_> {
    /// Handles a discarded statement-level call to a generic function.
    fn parse_generic_call_stmt(&mut self, first: &Token<'a>) -> Go1Result<()> {
        let call = self.parse_generic_call(first)?;
        self.emit_multi_expr(&call)?;
        let drop_count = if !call.multi.is_empty() {
            call.multi.len()
        } else if call.ty.as_ref().is_some_and(|t| *t != GoType::Unit) {
            1
        } else {
            0
        };
        for _ in 0..drop_count {
            self.emit(InstructionV2::Drop);
        }
        Ok(())
    }

    /// Handles a discarded statement-level call through a local callee or package function.
    fn parse_indirect_call_stmt(&mut self, first: &Token<'a>) -> Go1Result<()> {
        let call = if let Some(local) = self.find_local(first.text) {
            self.mark_local_read(first.text);
            let callee = Expr {
                span: first.span.clone(),
                ty: Some(local.ty.clone()),
                multi: Vec::new(),
                kind: if local.is_heap_cell {
                    ExprKind::LoadCell {
                        slot: local.slot,
                        ty: local.ty,
                    }
                } else {
                    ExprKind::Load(local.slot)
                },
            };
            self.parse_indirect_call(callee)?
        } else {
            self.parse_call(first)?
        };
        self.emit_multi_expr(&call)?;
        let drop_count = if !call.multi.is_empty() {
            call.multi.len()
        } else if call.ty.as_ref().is_some_and(|t| *t != GoType::Unit) {
            1
        } else {
            0
        };
        for _ in 0..drop_count {
            self.emit(InstructionV2::Drop);
        }
        Ok(())
    }

    /// Handles a discarded statement-level call on a package-level variable chain.
    fn parse_pkgvar_call_stmt(&mut self, first: &Token<'a>) -> Go1Result<bool> {
        let pkgvar_name = format!("__utiny_pkgvar_{}", first.text);
        if self.find_local(first.text).is_none() {
            if let Some(vdecl) = self.definitions.get(&pkgvar_name) {
                if let Some(&vidx) = self.indices.get(&pkgvar_name) {
                    let ty = vdecl.results.first().cloned().unwrap_or(GoType::Unit);
                    let mut lhs = Expr {
                        span: first.span.clone(),
                        ty: Some(ty),
                        multi: Vec::new(),
                        kind: ExprKind::CallDirectTyped {
                            function: vidx,
                            param_tys: Vec::new(),
                            args: Vec::new(),
                        },
                    };
                    lhs = self.parse_postfix(lhs)?;
                    if matches!(
                        lhs.kind,
                        ExprKind::CallMethod { .. }
                            | ExprKind::CallInterface { .. }
                            | ExprKind::CallIndirect { .. }
                            | ExprKind::CallDirectTyped { .. }
                    ) {
                        self.emit_multi_expr(&lhs)?;
                        let drop_count = if !lhs.multi.is_empty() {
                            lhs.multi.len()
                        } else if lhs.ty.as_ref().is_some_and(|t| *t != GoType::Unit) {
                            1
                        } else {
                            0
                        };
                        for _ in 0..drop_count {
                            self.emit(InstructionV2::Drop);
                        }
                        return Ok(true);
                    }
                }
            }
        }
        Ok(false)
    }

    /// Handles a discarded statement-level method, interface or indirect call.
    fn parse_discarded_call_stmt(&mut self, first: &Token<'a>, lhs: &Expr) -> Go1Result<()> {
        self.mark_local_read(first.text);
        self.emit_multi_expr(lhs)?;
        let drop_count = if !lhs.multi.is_empty() {
            lhs.multi.len()
        } else if lhs.ty.as_ref().is_some_and(|t| *t != GoType::Unit) {
            1
        } else {
            0
        };
        for _ in 0..drop_count {
            self.emit(InstructionV2::Drop);
        }
        Ok(())
    }
}

// --- chan ---
impl<'a> FnLowerer<'a, '_, '_, '_> {
    /// Handles a channel send after `<-` was consumed.
    fn parse_channel_send_stmt(&mut self, lhs: Expr) -> Go1Result<()> {
        let raw_val = self.parse_expr(1)?;
        let cty = lhs.concrete_ty();
        let GoType::Chan(elem_ty, dir) = self.env.underlying(&cty).clone() else {
            return Err(go1_error(
                self.cursor.file,
                lhs.span,
                "E-TYPE-OPERATOR",
                "type_check",
                format!(
                    "cannot send to non-channel type {}",
                    self.env.display_name(&cty)
                ),
            ));
        };
        let val = self.resolve_generic_func_ref(raw_val, &elem_ty)?;
        if dir == ChanDir::RecvOnly {
            return Err(go1_error(
                self.cursor.file,
                lhs.span.start..val.span.end,
                "E-TYPE-CHAN-DIR",
                "type_check",
                "cannot send to receive-only channel",
            ));
        }
        if let ExprKind::Load(slot) | ExprKind::LoadCell { slot, .. } = lhs.kind {
            self.mark_slot_read(slot);
            if let Some((cname, cloc)) = self.find_local_by_slot(slot) {
                if cloc.definitely_closed {
                    let cspan = cloc.close_span.clone();
                    let mut err = go1_error(
                        self.cursor.file,
                        lhs.span.start..val.span.end,
                        "E-CHECK-CHAN-CLOSED-SEND",
                        "type_check",
                        format!("send on closed channel `{cname}`"),
                    );
                    err.anchor = Some(format!("fn:{}/closed_send:{cname}", self.function));
                    if let Some(sp) = cspan {
                        err.related.push(
                            RelatedSpan::new(
                                self.cursor.file,
                                sp.start,
                                sp.end,
                                format!("channel `{cname}` closed here"),
                            )
                            .with_kind("close"),
                        );
                    }
                    if self.in_recovery_mode() {
                        self.push_diag(err);
                        return Ok(());
                    }
                    return Err(err);
                }
            }
        }
        self.check_assignable(&val, &elem_ty, None, "E-TYPE-ASSIGN")?;
        if self.emit_ir && self.current_block.is_some() {
            let sp = self.span(&(lhs.span.start..val.span.end));
            self.emit_expr(&lhs, &cty)?;
            let u = self.emit_unwrap_to_underlying(&cty);
            let cir = self.env.intern_ir(&u);
            self.emit_expr(&val, &elem_ty)?;
            self.emit(InstructionV2::ChanSendAt {
                chan_ty: cir,
                source: sp,
            });
        }
        Ok(())
    }
}

// --- clear ---
impl<'a> FnLowerer<'a, '_, '_, '_> {
    /// Handles a `clear(map_or_slice)` statement.
    fn parse_clear_stmt(&mut self, first: &Token<'a>) -> Go1Result<()> {
        let arg = self.parse_expr(1)?;
        let end = self
            .cursor
            .peek()
            .map_or(self.cursor.source_len, |t| t.span.end);
        self.cursor.expect(")")?;
        let ty = arg.concrete_ty();
        let sp = self.span(&(first.span.start..end));
        match self.env.underlying(&ty).clone() {
            GoType::Map(kty, vty) => {
                if self.emit_ir && self.current_block.is_some() {
                    let map_under = GoType::Map(kty.clone(), vty.clone());
                    let map_ir = self.env.intern_ir(&map_under);
                    let keys_slice_ty = GoType::Slice(kty);
                    let vals_slice_ty = GoType::Slice(vty);
                    let keys_ir = self.env.intern_ir(&keys_slice_ty);
                    let vals_ir = self.env.intern_ir(&vals_slice_ty);
                    let i64_id = self.env.table.i64_id();
                    let map_slot = self.new_local(&map_under, arg.span.clone())?;
                    self.emit_expr(&arg, &ty)?;
                    self.emit_unwrap_to_underlying(&ty);
                    self.emit(InstructionV2::StoreLocal(map_slot));
                    let keys_slot = self.new_local(&keys_slice_ty, arg.span.clone())?;
                    let vals_slot = self.new_local(&vals_slice_ty, arg.span.clone())?;
                    self.emit(InstructionV2::LoadLocal(map_slot));
                    self.emit(InstructionV2::MapEntriesAt {
                        map_ty: map_ir,
                        keys_slice_ty: keys_ir,
                        vals_slice_ty: vals_ir,
                        source: sp.clone(),
                    });
                    self.emit(InstructionV2::StoreLocal(vals_slot));
                    self.emit(InstructionV2::StoreLocal(keys_slot));
                    let len_slot = self.new_local(&GoType::Int, arg.span.clone())?;
                    self.emit(InstructionV2::LoadLocal(keys_slot));
                    self.emit(InstructionV2::SliceLen(keys_ir));
                    self.emit(InstructionV2::StoreLocal(len_slot));
                    let idx_slot = self.new_local(&GoType::Int, arg.span.clone())?;
                    self.emit(InstructionV2::ConstInt {
                        ty: i64_id,
                        bits: 0,
                    });
                    self.emit(InstructionV2::StoreLocal(idx_slot));
                    let head = self.current_block.map(|_| self.new_block());
                    let body_b = self.current_block.map(|_| self.new_block());
                    let done_b = self.current_block.map(|_| self.new_block());
                    self.jump_to(head);
                    self.current_block = head;
                    self.emit(InstructionV2::LoadLocal(idx_slot));
                    self.emit(InstructionV2::LoadLocal(len_slot));
                    self.emit(InstructionV2::CompareAt {
                        ty: i64_id,
                        op: CompareOpV2::Lt,
                        source: sp.clone(),
                    });
                    if let (Some(b), Some(d)) = (body_b, done_b) {
                        self.end_block(TerminatorV2::Branch {
                            if_true: b,
                            if_false: d,
                        });
                    }
                    self.current_block = body_b;
                    self.emit(InstructionV2::LoadLocal(map_slot));
                    self.emit(InstructionV2::LoadLocal(keys_slot));
                    self.emit(InstructionV2::LoadLocal(idx_slot));
                    self.emit(InstructionV2::SliceGetAt {
                        slice_ty: keys_ir,
                        source: sp.clone(),
                    });
                    self.emit(InstructionV2::MapDeleteAt {
                        map_ty: map_ir,
                        source: sp.clone(),
                    });
                    self.emit(InstructionV2::LoadLocal(idx_slot));
                    self.emit(InstructionV2::ConstInt {
                        ty: i64_id,
                        bits: 1,
                    });
                    self.emit(InstructionV2::IntOpAt {
                        ty: i64_id,
                        op: IntOp::Add,
                        overflow: OverflowMode::Wrapping,
                        source: sp,
                    });
                    self.emit(InstructionV2::StoreLocal(idx_slot));
                    self.jump_to(head);
                    self.current_block = done_b;
                }
                Ok(())
            }
            GoType::Slice(ety) => {
                if self.emit_ir && self.current_block.is_some() {
                    let sir = self.env.intern_ir(&GoType::Slice(ety.clone()));
                    let eir = self.env.intern_ir(&ety);
                    let i64_id = self.env.table.i64_id();
                    let s_slot = self.new_local(&GoType::Slice(ety), arg.span.clone())?;
                    self.emit_expr(&arg, &ty)?;
                    self.emit_unwrap_to_underlying(&ty);
                    self.emit(InstructionV2::StoreLocal(s_slot));
                    let len_slot = self.new_local(&GoType::Int, arg.span.clone())?;
                    self.emit(InstructionV2::LoadLocal(s_slot));
                    self.emit(InstructionV2::SliceLen(sir));
                    self.emit(InstructionV2::StoreLocal(len_slot));
                    let idx_slot = self.new_local(&GoType::Int, arg.span.clone())?;
                    self.emit(InstructionV2::ConstInt {
                        ty: i64_id,
                        bits: 0,
                    });
                    self.emit(InstructionV2::StoreLocal(idx_slot));
                    let head = self.current_block.map(|_| self.new_block());
                    let body_b = self.current_block.map(|_| self.new_block());
                    let done_b = self.current_block.map(|_| self.new_block());
                    self.jump_to(head);
                    self.current_block = head;
                    self.emit(InstructionV2::LoadLocal(idx_slot));
                    self.emit(InstructionV2::LoadLocal(len_slot));
                    self.emit(InstructionV2::CompareAt {
                        ty: i64_id,
                        op: CompareOpV2::Lt,
                        source: sp.clone(),
                    });
                    if let (Some(b), Some(d)) = (body_b, done_b) {
                        self.end_block(TerminatorV2::Branch {
                            if_true: b,
                            if_false: d,
                        });
                    }
                    self.current_block = body_b;
                    self.emit(InstructionV2::LoadLocal(s_slot));
                    self.emit(InstructionV2::LoadLocal(idx_slot));
                    self.emit(InstructionV2::ZeroInit(eir));
                    self.emit(InstructionV2::SliceSetAt {
                        slice_ty: sir,
                        source: sp.clone(),
                    });
                    self.emit(InstructionV2::LoadLocal(idx_slot));
                    self.emit(InstructionV2::ConstInt {
                        ty: i64_id,
                        bits: 1,
                    });
                    self.emit(InstructionV2::IntOpAt {
                        ty: i64_id,
                        op: IntOp::Add,
                        overflow: OverflowMode::Wrapping,
                        source: sp,
                    });
                    self.emit(InstructionV2::StoreLocal(idx_slot));
                    self.jump_to(head);
                    self.current_block = done_b;
                }
                Ok(())
            }
            _ => Err(go1_error(
                self.cursor.file,
                arg.span,
                "E-TYPE-ARGUMENT",
                "type_check",
                "clear() requires a map or slice argument",
            )),
        }
    }
}

// --- decl ---
impl<'a> FnLowerer<'a, '_, '_, '_> {
    /// Handles a short variable declaration after `:=` was consumed.
    fn parse_short_var_decl_stmt(&mut self, first: &Token<'a>) -> Go1Result<()> {
        let expr_start = self.cursor.tokens.as_slice();
        let expr = match self.parse_expr(1) {
            Ok(e) => e,
            Err(mut err) if self.in_recovery_mode() => {
                if err.anchor.is_none() {
                    err.anchor = Some(format!("fn:{}/var:{}", self.function, first.text));
                }
                let fp = self.push_diag(err);
                self.poison_local_symbol(first.text, &fp);
                self.skip_failed_expr_tail(expr_start);
                return self.bind_poisoned_local(first, Some(fp));
            }
            Err(err) => return Err(err),
        };
        if expr.is_poisoned() {
            let (root_fp, _) = expr.poison_info();
            if let Some(ref fp) = root_fp {
                self.poison_local_symbol(first.text, fp);
            }
            return self.bind_poisoned_local(first, root_fp);
        }
        let ty = self.resolve_expr_type(&expr, None)?;
        self.declare_local(first, ty, Some(&expr))
    }
}

// --- incdec ---
impl<'a> FnLowerer<'a, '_, '_, '_> {
    /// Handles a postfix `++`/`--` statement.
    fn parse_incdec_stmt(
        &mut self,
        first: &Token<'a>,
        lhs: &Expr,
        loc: &Local,
    ) -> Go1Result<Option<()>> {
        let inc_op = match self.cursor.peek().map(|t| t.text) {
            Some("++") => Some(BinOp::Add),
            Some("--") => Some(BinOp::Sub),
            _ => None,
        };
        let Some(inc_op) = inc_op else {
            return Ok(None);
        };
        self.mark_local_read(first.text);
        let op_span = self.cursor.tokens.next().unwrap().span.clone();
        let lty = lhs.concrete_ty();
        if !self.env.underlying(&lty).is_numeric() {
            return Err(go1_error(
                self.cursor.file,
                lhs.span.clone(),
                "E-TYPE-OPERATOR",
                "type_check",
                "inc/dec requires numeric operand",
            ));
        }
        let one = Expr {
            span: op_span.clone(),
            ty: None,
            multi: Vec::new(),
            kind: ExprKind::Const(ConstValue::Int(BigInt::one())),
        };
        let bin = self.check_binary(inc_op, op_span, lhs.clone(), one)?;
        self.store_lvalue(lhs, &bin, loc)?;
        Ok(Some(()))
    }

    /// Handles a compound assignment statement.
    fn parse_compound_assign_stmt(
        &mut self,
        first: &Token<'a>,
        lhs: &Expr,
        loc: &Local,
    ) -> Go1Result<Option<()>> {
        let compound = match self.cursor.peek().map(|t| t.text) {
            Some("+=") => Some(BinOp::Add),
            Some("-=") => Some(BinOp::Sub),
            Some("*=") => Some(BinOp::Mul),
            Some("/=") => Some(BinOp::Div),
            Some("%=") => Some(BinOp::Rem),
            Some("&=") => Some(BinOp::BitAnd),
            Some("|=") => Some(BinOp::BitOr),
            Some("^=") => Some(BinOp::BitXor),
            Some("&^=") => Some(BinOp::BitClear),
            Some("<<=") => Some(BinOp::Shl),
            Some(">>=") => Some(BinOp::Shr),
            _ => None,
        };
        let Some(op) = compound else {
            return Ok(None);
        };
        self.mark_local_read(first.text);
        let op_span = self.cursor.tokens.next().unwrap().span.clone();
        let rhs = self.parse_expr(1)?;
        let bin = self.check_binary(op, op_span, lhs.clone(), rhs)?;
        self.store_lvalue(lhs, &bin, loc)?;
        Ok(Some(()))
    }
}

// --- parse_postfix_step ---
impl<'a> FnLowerer<'a, '_, '_, '_> {
    #[inline(never)]
    fn parse_postfix_step(&mut self, expr: Expr) -> Go1Result<Expr> {
        if expr.is_poisoned() {
            return self.parse_postfix_poisoned(expr);
        }
        if self.cursor.consume(".") {
            self.parse_selector_suffix(expr)
        } else if self.cursor.consume("(") {
            self.parse_indirect_call(expr)
        } else if self.cursor.consume("[") {
            self.parse_index_suffix(expr)
        } else {
            Ok(expr)
        }
    }
}

// --- index ---
impl<'a> FnLowerer<'a, '_, '_, '_> {
    fn parse_index_suffix(&mut self, expr: Expr) -> Go1Result<Expr> {
        let base_ty = expr.concrete_ty();
        let under = self.env.underlying(&base_ty).clone();
        let low = if self.cursor.peek().is_some_and(|t| t.text == ":") {
            None
        } else {
            Some(self.parse_expr(1)?)
        };
        if self.cursor.consume(":") {
            let high = if self
                .cursor
                .peek()
                .is_some_and(|t| matches!(t.text, "]" | ":"))
            {
                None
            } else {
                Some(self.parse_expr(1)?)
            };
            let max = if self.cursor.consume(":") {
                Some(self.parse_expr(1)?)
            } else {
                None
            };
            let end = self
                .cursor
                .peek()
                .map_or(self.cursor.source_len, |t| t.span.end);
            self.cursor.expect("]")?;
            let span = expr.span.start..end;
            return match under {
                GoType::Slice(_) => Ok(Expr {
                    span,
                    ty: Some(base_ty),
                    multi: Vec::new(),
                    kind: ExprKind::SliceSub {
                        base: Box::new(expr),
                        low: low.map(Box::new),
                        high: high.map(Box::new),
                        max: max.map(Box::new),
                        slice_ty: under,
                    },
                }),
                GoType::Array(elem_ty, _) => {
                    let slice_ty = GoType::Slice(elem_ty);
                    self.env.intern_ir(&slice_ty);
                    Ok(Expr {
                        span,
                        ty: Some(slice_ty.clone()),
                        multi: Vec::new(),
                        kind: ExprKind::SliceSub {
                            base: Box::new(expr),
                            low: low.map(Box::new),
                            high: high.map(Box::new),
                            max: max.map(Box::new),
                            slice_ty,
                        },
                    })
                }
                GoType::String => {
                    if max.is_some() {
                        return Err(go1_error(
                            self.cursor.file,
                            span,
                            "E-TYPE-INDEX",
                            "type_check",
                            "3-index slice is not allowed on string",
                        ));
                    }
                    Ok(Expr {
                        span,
                        ty: Some(GoType::String),
                        multi: Vec::new(),
                        kind: ExprKind::StringSub {
                            base: Box::new(expr),
                            low: low.map(Box::new),
                            high: high.map(Box::new),
                        },
                    })
                }
                _ => Err(go1_error(
                    self.cursor.file,
                    span,
                    "E-TYPE-INDEX",
                    "type_check",
                    format!("cannot slice type {}", self.env.display_name(&base_ty)),
                )),
            };
        }

        let idx_expr = low.ok_or_else(|| self.cursor.error("expected index expression"))?;
        let end = self
            .cursor
            .peek()
            .map_or(self.cursor.source_len, |t| t.span.end);
        self.cursor.expect("]")?;
        let span = expr.span.start..end;
        match under.clone() {
            GoType::Array(elem_ty, len) => {
                if let ExprKind::Const(ref cval) = idx_expr.kind {
                    let Some(bi) = cval.as_exact_bigint() else {
                        return Err(go1_error(
                            self.cursor.file,
                            idx_expr.span.clone(),
                            "E-TYPE-INDEX",
                            "type_check",
                            "array index must be integer",
                        ));
                    };
                    if bi.is_negative() || bi.to_u64().is_none_or(|u| u >= len) {
                        return Err(go1_error(
                            self.cursor.file,
                            idx_expr.span.clone(),
                            "E-CHECK-ARRAY-BOUNDS",
                            "type_check",
                            format!("constant array index out of bounds for length {len}"),
                        ));
                    }
                } else if !self.env.underlying(&idx_expr.concrete_ty()).is_integer() {
                    return Err(go1_error(
                        self.cursor.file,
                        idx_expr.span.clone(),
                        "E-TYPE-INDEX",
                        "type_check",
                        "array index must be integer",
                    ));
                }
                Ok(Expr {
                    span,
                    ty: Some(*elem_ty),
                    multi: Vec::new(),
                    kind: ExprKind::Index {
                        base: Box::new(expr),
                        index: Box::new(idx_expr),
                        array_ty: under,
                    },
                })
            }
            GoType::Slice(elem_ty) => {
                if !self.env.underlying(&idx_expr.concrete_ty()).is_integer() {
                    return Err(go1_error(
                        self.cursor.file,
                        idx_expr.span.clone(),
                        "E-TYPE-INDEX",
                        "type_check",
                        "slice index must be integer",
                    ));
                }
                Ok(Expr {
                    span,
                    ty: Some(*elem_ty),
                    multi: Vec::new(),
                    kind: ExprKind::SliceIndex {
                        base: Box::new(expr),
                        index: Box::new(idx_expr),
                        slice_ty: under,
                    },
                })
            }
            GoType::String => {
                if !self.env.underlying(&idx_expr.concrete_ty()).is_integer() {
                    return Err(go1_error(
                        self.cursor.file,
                        idx_expr.span.clone(),
                        "E-TYPE-INDEX",
                        "type_check",
                        "string index must be integer",
                    ));
                }
                Ok(Expr {
                    span,
                    ty: Some(GoType::Uint8),
                    multi: Vec::new(),
                    kind: ExprKind::StringIndex {
                        base: Box::new(expr),
                        index: Box::new(idx_expr),
                    },
                })
            }
            GoType::Map(kty, vty) => {
                self.check_assignable(&idx_expr, &kty, None, "E-TYPE-INDEX")?;
                Ok(Expr {
                    span,
                    ty: Some(*vty),
                    multi: Vec::new(),
                    kind: ExprKind::MapIndex {
                        base: Box::new(expr),
                        key: Box::new(idx_expr),
                        map_ty: under,
                    },
                })
            }
            _ => Err(go1_error(
                self.cursor.file,
                expr.span.clone(),
                "E-TYPE-INDEX",
                "type_check",
                format!("cannot index type {}", self.env.display_name(&base_ty)),
            )),
        }
    }
}

// --- poisoned ---
impl<'a> FnLowerer<'a, '_, '_, '_> {
    fn parse_postfix_poisoned(&mut self, expr: Expr) -> Go1Result<Expr> {
        let (root_fp, recorded) = expr.poison_info();
        if self.cursor.consume(".") {
            if self.cursor.consume("(") {
                let _ = self.cursor.expect_type(self.env);
                let end = self
                    .cursor
                    .peek()
                    .map_or(self.cursor.source_len, |t| t.span.end);
                let _ = self.cursor.consume(")");
                if !recorded {
                    self.record_suppressed(root_fp.as_deref());
                }
                return Ok(Expr::error_expr(expr.span.start..end, root_fp, true));
            }
            let end = self
                .cursor
                .tokens
                .next()
                .map_or(expr.span.end, |t| t.span.end);
            if !recorded {
                self.record_suppressed(root_fp.as_deref());
            }
            return Ok(Expr::error_expr(expr.span.start..end, root_fp, true));
        }
        if self.cursor.consume("(") {
            while let Some(t) = self.cursor.peek() {
                if t.text == ")" {
                    let end = t.span.end;
                    self.cursor.tokens.next();
                    if !recorded {
                        self.record_suppressed(root_fp.as_deref());
                    }
                    return Ok(Expr::error_expr(expr.span.start..end, root_fp, true));
                }
                let _ = self.parse_expr(1);
                if !self.cursor.consume(",") {
                    let _ = self.cursor.consume(")");
                    break;
                }
            }
            if !recorded {
                self.record_suppressed(root_fp.as_deref());
            }
            return Ok(Expr::error_expr(expr.span, root_fp, true));
        }
        if self.cursor.consume("[") {
            let mut depth = 1usize;
            let mut end = expr.span.end;
            while depth > 0 {
                let Some(t) = self.cursor.tokens.next() else {
                    break;
                };
                end = t.span.end;
                if t.text == "[" {
                    depth += 1;
                } else if t.text == "]" {
                    depth -= 1;
                }
            }
            if !recorded {
                self.record_suppressed(root_fp.as_deref());
            }
            return Ok(Expr::error_expr(expr.span.start..end, root_fp, true));
        }
        Ok(expr)
    }
}

// --- selector ---
impl<'a> FnLowerer<'a, '_, '_, '_> {
    fn parse_selector_suffix(&mut self, expr: Expr) -> Go1Result<Expr> {
        // Type assertion: `x.(T)`
        if self.cursor.consume("(") {
            let target_ty = self.cursor.expect_type(self.env)?;
            let end = self
                .cursor
                .peek()
                .map_or(self.cursor.source_len, |t| t.span.end);
            self.cursor.expect(")")?;
            let base_ty = expr.concrete_ty();
            if !matches!(self.env.underlying(&base_ty), GoType::Interface(_)) {
                return Err(go1_error(
                    self.cursor.file,
                    expr.span.start..end,
                    "E-TYPE-TYPE-ASSERT",
                    "type_check",
                    format!(
                        "invalid type assertion on non-interface type {}",
                        self.env.display_name(&base_ty)
                    ),
                ));
            }
            return Ok(Expr {
                span: expr.span.start..end,
                ty: Some(target_ty.clone()),
                multi: Vec::new(),
                kind: ExprKind::TypeAssert {
                    base: Box::new(expr),
                    src_iface_ty: base_ty,
                    target_ty,
                    checked: false,
                },
            });
        }

        let field_tok = self.cursor.expect_identifier()?;
        let base_ty = expr.concrete_ty();
        let under = self.env.underlying(&base_ty).clone();

        // Check interface method call first
        if let GoType::Interface(iid) = under {
            if self.cursor.consume("(") {
                let methods = self.env.interfaces[iid].methods.clone();
                let Some(midx) = methods.iter().position(|m| m.name == field_tok.text) else {
                    return Err(go1_error(
                        self.cursor.file,
                        field_tok.span.clone(),
                        "E-TYPE-UNKNOWN-METHOD",
                        "type_check",
                        format!(
                            "interface {} has no method {:?}",
                            self.env.display_name(&base_ty),
                            field_tok.text
                        ),
                    ));
                };
                let sig = &methods[midx];
                let (args, end) = self.parse_call_arg_list(&sig.params, &field_tok.span)?;
                let (ty, multi) = match sig.results.as_slice() {
                    [] => (Some(GoType::Unit), Vec::new()),
                    [single] => (Some(single.clone()), Vec::new()),
                    many => (None, many.to_vec()),
                };
                return Ok(Expr {
                    span: expr.span.start..end,
                    ty,
                    multi,
                    kind: ExprKind::CallInterface {
                        receiver: Box::new(expr),
                        iface_ty: base_ty,
                        method_idx: midx,
                        param_tys: sig.params.clone(),
                        args,
                    },
                });
            }
            return Err(go1_error(
                self.cursor.file,
                field_tok.span.clone(),
                "E-TYPE-UNKNOWN-FIELD",
                "type_check",
                format!(
                    "cannot select field {:?} on interface {}",
                    field_tok.text,
                    self.env.display_name(&base_ty)
                ),
            ));
        }

        // Check concrete method call `x.Method(...)`
        if self.cursor.peek().is_some_and(|t| t.text == "(") {
            if let Some((embed_path, info)) = self.env.resolve_method(&base_ty, field_tok.text) {
                self.cursor.expect("(")?;
                let (args, end) = self.parse_call_arg_list_variadic(
                    &info.params,
                    info.variadic,
                    &field_tok.span,
                )?;
                let base_is_ptr = matches!(base_ty, GoType::Pointer(_));
                let auto_addr = info.is_ptr_recv && !base_is_ptr;
                let auto_deref = !info.is_ptr_recv && base_is_ptr;
                let (ty, multi) = match info.results.as_slice() {
                    [] => (Some(GoType::Unit), Vec::new()),
                    [single] => (Some(single.clone()), Vec::new()),
                    many => (None, many.to_vec()),
                };
                return Ok(Expr {
                    span: expr.span.start..end,
                    ty,
                    multi,
                    kind: ExprKind::CallMethod {
                        receiver: Box::new(expr),
                        auto_addr,
                        auto_deref,
                        embed_path,
                        function: info.fn_index,
                        param_tys: info.params,
                        args,
                    },
                });
            }
        }

        // Go 1.27: Generic method call `x.Method[T](...)` or `x.Method(...)`
        if self
            .cursor
            .peek()
            .is_some_and(|t| matches!(t.text, "(" | "["))
        {
            let base_inner = match &base_ty {
                GoType::Pointer(inner) => inner.as_ref(),
                other => other,
            };
            if let Some(base_name) = self.env.type_base_name(base_inner) {
                let gkey = (base_name.clone(), field_tok.text.to_owned());
                if self.templates.generic_methods.contains_key(&gkey) {
                    return self.parse_generic_method_call(expr, &base_ty, &gkey, field_tok);
                }
            }
        }

        match under {
            GoType::Struct(sid) => {
                let (path, leaf_ty) = self.env.resolve_selector(
                    sid,
                    field_tok.text,
                    self.cursor.file,
                    field_tok.span.clone(),
                )?;
                let span = expr.span.start..field_tok.span.end;
                Ok(Expr {
                    span,
                    ty: Some(leaf_ty),
                    multi: Vec::new(),
                    kind: ExprKind::Field {
                        base: Box::new(expr),
                        path,
                    },
                })
            }
            GoType::Pointer(target) => {
                let GoType::Struct(sid) = *self.env.underlying(&target) else {
                    return Err(go1_error(
                        self.cursor.file,
                        field_tok.span.clone(),
                        "E-TYPE-UNKNOWN-FIELD",
                        "type_check",
                        format!(
                            "cannot select field {:?} on pointer to non-struct",
                            field_tok.text
                        ),
                    ));
                };
                let (path, leaf_ty) = self.env.resolve_selector(
                    sid,
                    field_tok.text,
                    self.cursor.file,
                    field_tok.span.clone(),
                )?;
                let span = expr.span.start..field_tok.span.end;
                Ok(Expr {
                    span,
                    ty: Some(leaf_ty),
                    multi: Vec::new(),
                    kind: ExprKind::PtrField {
                        base_ptr: Box::new(expr),
                        path,
                    },
                })
            }
            _ => Err(go1_error(
                self.cursor.file,
                field_tok.span.clone(),
                "E-TYPE-UNKNOWN-FIELD",
                "type_check",
                format!(
                    "cannot select field {:?} on non-struct type {}",
                    field_tok.text,
                    self.env.display_name(&base_ty)
                ),
            )),
        }
    }
}

// --- parse_primary_non_paren ---
impl<'a> FnLowerer<'a, '_, '_, '_> {
    #[inline(never)]
    fn parse_primary_non_paren(&mut self, tok: &'a Token<'a>) -> Go1Result<Expr> {
        let span = tok.span.clone();
        match tok.text {
            "+" | "-" | "!" | "^" => self.parse_unary(tok),
            "<-" => self.primary_recv(tok, span),
            "&" => self.primary_addr(tok, span),
            "*" => self.primary_deref(tok, span),
            "(" => self.primary_paren(tok, span),
            "[" => self.parse_bracket_expr(span),
            "true" | "false" | "nil" | "iota" => self.primary_const_literal(tok, span),
            text if text.starts_with('"') || text.starts_with('`') => {
                self.primary_const_literal(tok, span)
            }
            text if text.starts_with('\'') => self.primary_const_literal(tok, span),
            text if text.as_bytes()[0].is_ascii_digit() || text.starts_with('.') => {
                self.primary_const_literal(tok, span)
            }
            "new" if self.cursor.consume("(") => self.primary_new(tok, span),
            "recover" if self.cursor.consume("(") => self.primary_recover(tok, span),
            "struct" => self.primary_struct(tok, span),
            "map" => self.parse_map_literal(span),
            "func" => self.parse_closure_literal(span),
            "make" if self.cursor.consume("(") => self.primary_make(tok, span),
            "append" if self.cursor.consume("(") => self.primary_append(tok, span),
            "copy" if self.cursor.consume("(") => self.primary_copy(tok, span),
            "complex" if self.cursor.consume("(") => self.primary_complex(tok, span),
            "real" | "imag" if self.cursor.consume("(") => self.primary_real_imag(tok, span),
            "min" | "max"
                if self.scopes.iter().all(|s| !s.contains_key(tok.text))
                    && !self.definitions.contains_key(tok.text)
                    && self.cursor.consume("(") =>
            {
                self.primary_min_max(tok, span)
            }
            "len" | "cap" if self.cursor.consume("(") => self.primary_len_cap(tok, span),
            text if self.templates.types.contains_key(text) => {
                self.primary_template_conversion(tok, span)
            }
            text if self.env.lookup_type(text).is_some() => {
                self.primary_named_conversion(tok, span)
            }
            name if is_identifier(name) => self.primary_identifier(tok, span),
            _ => Err(go1_error(
                self.cursor.file,
                span,
                "E-GO1-SYNTAX",
                "parse",
                "expected expression",
            )),
        }
    }
}

// --- allocation ---
impl<'a> FnLowerer<'a, '_, '_, '_> {
    fn primary_new(
        &mut self,
        _tok: &'a Token<'a>,
        span: std::ops::Range<usize>,
    ) -> Go1Result<Expr> {
        // Go 1.26: `new` accepts either a type `new(T)` OR an arbitrary expression `new(expr)`.
        let saved = self.cursor.clone();
        let mut parsed_type_only: Option<GoType> = None;
        if let Ok(Some(ty)) = self.consume_type_with_generics() {
            if self.cursor.peek().is_some_and(|t| t.text == ")") {
                parsed_type_only = Some(ty);
            } else {
                self.cursor = saved;
            }
        } else {
            self.cursor = saved;
        }
        if let Some(ty) = parsed_type_only {
            let end = self
                .cursor
                .peek()
                .map_or(self.cursor.source_len, |t| t.span.end);
            self.cursor.expect(")")?;
            let ptr_ty = GoType::Pointer(Box::new(ty.clone()));
            self.env.intern_ir(&ptr_ty);
            Ok(Expr {
                span: span.start..end,
                ty: Some(ptr_ty),
                multi: Vec::new(),
                kind: ExprKind::BuiltinNew(ty),
            })
        } else {
            let init_expr = self.parse_expr(1)?;
            let end = self
                .cursor
                .peek()
                .map_or(self.cursor.source_len, |t| t.span.end);
            self.cursor.expect(")")?;
            let elem_ty = self.resolve_expr_type(&init_expr, None)?;
            let ptr_ty = GoType::Pointer(Box::new(elem_ty.clone()));
            self.env.intern_ir(&ptr_ty);
            Ok(Expr {
                span: span.start..end,
                ty: Some(ptr_ty),
                multi: Vec::new(),
                kind: ExprKind::BuiltinNewExpr {
                    elem_ty,
                    init: Box::new(init_expr),
                },
            })
        }
    }

    fn primary_recover(
        &mut self,
        _tok: &'a Token<'a>,
        span: std::ops::Range<usize>,
    ) -> Go1Result<Expr> {
        let end = self
            .cursor
            .peek()
            .map_or(self.cursor.source_len, |t| t.span.end);
        self.cursor.expect(")")?;
        Ok(Expr {
            span: span.start..end,
            ty: Some(GoType::Interface(0)),
            multi: Vec::new(),
            kind: ExprKind::BuiltinRecover,
        })
    }

    fn primary_struct(
        &mut self,
        _tok: &'a Token<'a>,
        span: std::ops::Range<usize>,
    ) -> Go1Result<Expr> {
        // Inline anonymous empty struct composite literal: `struct{}{}`
        let ty = if self.cursor.consume("{") && self.cursor.consume("}") {
            let sname = "__empty_struct".to_owned();
            if let Some(existing) = self.env.by_name.get(&sname).cloned() {
                existing
            } else {
                let def_digest = digest_bytes(b"go1.struct:__empty_struct");
                let ir_id = self.env.table.intern(TypeKind::Struct {
                    nominal_id: NominalId {
                        profile: GO1_PROFILE.to_owned(),
                        file: self.cursor.file.to_owned(),
                        name: sname.clone(),
                        def_digest: def_digest.clone(),
                    },
                    fields: Vec::new(),
                    size: 0,
                    align: 1,
                    has_flex_array: false,
                });
                let sid = self.env.structs.len();
                self.env.structs.push(GoStructDef {
                    name: sname.clone(),
                    file: self.cursor.file.to_owned(),
                    span: span.clone(),
                    fields: Vec::new(),
                    size: 0,
                    align: 1,
                    ir_id,
                    def_digest,
                });
                let st = GoType::Struct(sid);
                self.env.by_name.insert(sname, st.clone());
                st
            }
        } else {
            return Err(self.cursor.error("expected '{}' after inline struct"));
        };
        self.cursor.expect("{")?;
        self.parse_struct_literal(ty, span)
    }

    fn primary_make(
        &mut self,
        _tok: &'a Token<'a>,
        span: std::ops::Range<usize>,
    ) -> Go1Result<Expr> {
        let ty = self.cursor.expect_type(self.env)?;
        match ty.clone() {
            GoType::Slice(_) => {
                self.cursor.expect(",")?;
                let len = self.parse_expr(1)?;
                let cap = if self.cursor.consume(",") {
                    Some(Box::new(self.parse_expr(1)?))
                } else {
                    None
                };
                let end = self
                    .cursor
                    .peek()
                    .map_or(self.cursor.source_len, |t| t.span.end);
                self.cursor.expect(")")?;
                Ok(Expr {
                    span: span.start..end,
                    ty: Some(ty.clone()),
                    multi: Vec::new(),
                    kind: ExprKind::BuiltinMakeSlice {
                        slice_ty: ty,
                        len: Box::new(len),
                        cap,
                    },
                })
            }
            GoType::Map(_, _) => {
                if self.cursor.consume(",") {
                    // Optional size hint ignored deterministically
                    let _ = self.parse_expr(1)?;
                }
                let end = self
                    .cursor
                    .peek()
                    .map_or(self.cursor.source_len, |t| t.span.end);
                self.cursor.expect(")")?;
                Ok(Expr {
                    span: span.start..end,
                    ty: Some(ty.clone()),
                    multi: Vec::new(),
                    kind: ExprKind::MapMake { map_ty: ty },
                })
            }
            GoType::Chan(_, dir) => {
                if dir != ChanDir::Both {
                    return Err(go1_error(
                        self.cursor.file,
                        span,
                        "E-TYPE-CHAN-DIR",
                        "type_check",
                        "make() requires a bidirectional channel type",
                    ));
                }
                let cap = if self.cursor.consume(",") {
                    Some(Box::new(self.parse_expr(1)?))
                } else {
                    None
                };
                let end = self
                    .cursor
                    .peek()
                    .map_or(self.cursor.source_len, |t| t.span.end);
                self.cursor.expect(")")?;
                Ok(Expr {
                    span: span.start..end,
                    ty: Some(ty.clone()),
                    multi: Vec::new(),
                    kind: ExprKind::ChanMake { chan_ty: ty, cap },
                })
            }
            _ => Err(go1_error(
                self.cursor.file,
                span,
                "E-TYPE-ARGUMENT",
                "type_check",
                "make() requires a slice, map, or chan type",
            )),
        }
    }
}

// --- arithmetic ---
impl<'a> FnLowerer<'a, '_, '_, '_> {
    fn primary_complex(
        &mut self,
        _tok: &'a Token<'a>,
        span: std::ops::Range<usize>,
    ) -> Go1Result<Expr> {
        let r = self.parse_expr(1)?;
        self.cursor.expect(",")?;
        let i = self.parse_expr(1)?;
        let end = self
            .cursor
            .peek()
            .map_or(self.cursor.source_len, |t| t.span.end);
        self.cursor.expect(")")?;
        self.check_builtin_complex(r, i, span.start..end)
    }

    fn primary_real_imag(
        &mut self,
        tok: &'a Token<'a>,
        span: std::ops::Range<usize>,
    ) -> Go1Result<Expr> {
        let is_real = tok.text == "real";
        let arg = self.parse_expr(1)?;
        let end = self
            .cursor
            .peek()
            .map_or(self.cursor.source_len, |t| t.span.end);
        self.cursor.expect(")")?;
        self.check_builtin_real_imag(is_real, arg, span.start..end)
    }

    fn primary_min_max(
        &mut self,
        tok: &'a Token<'a>,
        span: std::ops::Range<usize>,
    ) -> Go1Result<Expr> {
        let is_min = tok.text == "min";
        let mut args = Vec::new();
        while !self.cursor.consume(")") {
            args.push(self.parse_expr(1)?);
            if self.cursor.consume(")") {
                break;
            }
            self.cursor.expect(",")?;
        }
        let end = self
            .cursor
            .peek()
            .map_or(self.cursor.source_len, |t| t.span.start);
        if args.is_empty() {
            return Err(go1_error(
                self.cursor.file,
                span.start..end,
                "E-GO1-CALL-ARITY",
                "type_check",
                format!("{}() requires at least 1 argument", tok.text),
            ));
        }
        if args.iter().any(Expr::is_poisoned) {
            let root = args.iter().find_map(|a| a.poison_info().0);
            return Ok(Expr::error_expr(span.start..end, root, true));
        }
        // Determine unified target type from first typed argument (or default to first resolved type)
        let target_ty = if let Some(typed) = args.iter().find_map(|a| a.ty.clone()) {
            typed
        } else {
            self.resolve_expr_type(&args[0], None)?
        };
        for arg in &args {
            self.check_assignable(arg, &target_ty, None, "E-TYPE-ARGUMENT")?;
        }
        Ok(Expr {
            span: span.start..end,
            ty: Some(target_ty),
            multi: Vec::new(),
            kind: ExprKind::BuiltinMinMax { is_min, args },
        })
    }
}

// --- conversion ---
impl<'a> FnLowerer<'a, '_, '_, '_> {
    fn primary_template_conversion(
        &mut self,
        tok: &'a Token<'a>,
        span: std::ops::Range<usize>,
    ) -> Go1Result<Expr> {
        let text = tok.text;
        let target = self.parse_generic_type_instantiation(text, span.clone())?;
        if self.cursor.consume("{") {
            return self.parse_struct_literal(target, span);
        }
        self.cursor.expect("(")?;
        let inner = self.parse_expr(1)?;
        let end = self
            .cursor
            .peek()
            .map_or(self.cursor.source_len, |t| t.span.end);
        self.cursor.expect(")")?;
        self.check_conversion(target, inner, span.start..end)
    }

    fn primary_named_conversion(
        &mut self,
        tok: &'a Token<'a>,
        span: std::ops::Range<usize>,
    ) -> Go1Result<Expr> {
        let text = tok.text;
        let target = self.env.lookup_type(text).unwrap();
        if self.cursor.consume("{") {
            return self.parse_struct_literal(target, span);
        }
        self.cursor.expect("(")?;
        let inner = self.parse_expr(1)?;
        let end = self
            .cursor
            .peek()
            .map_or(self.cursor.source_len, |t| t.span.end);
        self.cursor.expect(")")?;
        self.check_conversion(target, inner, span.start..end)
    }

    fn primary_identifier(
        &mut self,
        tok: &'a Token<'a>,
        span: std::ops::Range<usize>,
    ) -> Go1Result<Expr> {
        let name = tok.text;
        if self.templates.funcs.contains_key(name) {
            if self
                .cursor
                .peek()
                .is_some_and(|t| matches!(t.text, "(" | "["))
            {
                return self.parse_generic_call(tok);
            }
            // Go 1.27: uninstantiated generic function used as value (inferred in assignment/conversion/composite/send context)
            return Ok(Expr {
                span,
                ty: None,
                multi: Vec::new(),
                kind: ExprKind::GenericFuncRef(name.to_owned()),
            });
        }
        if self.cursor.consume("(") {
            if let Some(intr) = self.try_parse_stdlib_intrinsic(tok)? {
                return Ok(intr);
            }
            if let Some(local) = self.find_local(name) {
                self.mark_local_read(name);
                let callee = Expr {
                    span: span.clone(),
                    ty: Some(local.ty.clone()),
                    multi: Vec::new(),
                    kind: if local.is_heap_cell {
                        ExprKind::LoadCell {
                            slot: local.slot,
                            ty: local.ty,
                        }
                    } else {
                        ExprKind::Load(local.slot)
                    },
                };
                return self.parse_indirect_call(callee);
            }
            return self.parse_call(tok);
        }
        if let Some(local) = self.find_local(name) {
            self.mark_local_read(name);
            if let Some(facts) = self.facts.as_deref_mut() {
                facts.local(self.cursor.file, &span, &local.declaration);
            }
            if local.ty.is_poisoned() {
                return Ok(Expr::error_expr(span, local.poison_root, false));
            }
            let kind = if local.is_heap_cell {
                ExprKind::LoadCell {
                    slot: local.slot,
                    ty: local.ty.clone(),
                }
            } else {
                ExprKind::Load(local.slot)
            };
            return Ok(Expr {
                span,
                ty: Some(local.ty),
                multi: Vec::new(),
                kind,
            });
        }
        if let Some(cdef) = self.find_const(name) {
            return Ok(Expr {
                span,
                ty: cdef.ty.clone(),
                multi: Vec::new(),
                kind: ExprKind::Const(cdef.value.clone()),
            });
        }
        let pkgvar_name = format!("__utiny_pkgvar_{name}");
        if let Some(vdecl) = self.definitions.get(&pkgvar_name) {
            if let Some(&vidx) = self.indices.get(&pkgvar_name) {
                let ty = vdecl.results.first().cloned().unwrap_or(GoType::Unit);
                return Ok(Expr {
                    span,
                    ty: Some(ty),
                    multi: Vec::new(),
                    kind: ExprKind::CallDirectTyped {
                        function: vidx,
                        param_tys: Vec::new(),
                        args: Vec::new(),
                    },
                });
            }
        }
        if let Some(fdecl) = self.definitions.get(name) {
            if fdecl.receiver.is_none() {
                let func_ty = GoType::Func {
                    params: fdecl.params.iter().map(|p| p.ty.clone()).collect(),
                    results: fdecl.results.clone(),
                };
                self.env.intern_ir(&func_ty);
                return Ok(Expr {
                    span,
                    ty: Some(func_ty.clone()),
                    multi: Vec::new(),
                    kind: ExprKind::FuncValue {
                        func_ty,
                        function: self.indices[name],
                    },
                });
            }
        }
        let mut err = go1_error(
            self.cursor.file,
            span.clone(),
            "E-GO1-BIND",
            "bind",
            format!("undeclared identifier {name:?}"),
        );
        err.anchor = Some(format!("fn:{}/ident:{name}", self.function));
        self.attach_ident_typo_help(name, &mut err);
        if self.in_recovery_mode() {
            let fp = self.push_diag(err);
            return Ok(Expr::error_expr(span, Some(fp), true));
        }
        Err(err)
    }
}

// --- literal ---
impl<'a> FnLowerer<'a, '_, '_, '_> {
    fn primary_const_literal(
        &mut self,
        tok: &'a Token<'a>,
        span: std::ops::Range<usize>,
    ) -> Go1Result<Expr> {
        match tok.text {
            "true" => Ok(Expr {
                span,
                ty: None,
                multi: Vec::new(),
                kind: ExprKind::Const(ConstValue::Bool(true)),
            }),
            "false" => Ok(Expr {
                span,
                ty: None,
                multi: Vec::new(),
                kind: ExprKind::Const(ConstValue::Bool(false)),
            }),
            "nil" => Ok(Expr {
                span,
                ty: None,
                multi: Vec::new(),
                kind: ExprKind::Const(ConstValue::Nil),
            }),
            "iota" => {
                let val = self.iota.ok_or_else(|| {
                    go1_error(
                        self.cursor.file,
                        span.clone(),
                        "E-GO1-BIND",
                        "bind",
                        "cannot use iota outside a const declaration",
                    )
                })?;
                Ok(Expr {
                    span,
                    ty: None,
                    multi: Vec::new(),
                    kind: ExprKind::Const(ConstValue::Int(BigInt::from_i64(val))),
                })
            }
            text if text.starts_with('"') || text.starts_with('`') => {
                let bytes = decode_go_string(text).ok_or_else(|| {
                    go1_error(
                        self.cursor.file,
                        span.clone(),
                        "E-GO1-SYNTAX",
                        "parse",
                        format!("invalid string literal {text}"),
                    )
                })?;
                Ok(Expr {
                    span,
                    ty: None,
                    multi: Vec::new(),
                    kind: ExprKind::Const(ConstValue::Str(bytes)),
                })
            }
            text if text.starts_with('\'') => {
                let ch = decode_go_rune(text).ok_or_else(|| {
                    go1_error(
                        self.cursor.file,
                        span.clone(),
                        "E-GO1-SYNTAX",
                        "parse",
                        format!("invalid rune literal {text}"),
                    )
                })?;
                Ok(Expr {
                    span,
                    ty: None,
                    multi: Vec::new(),
                    kind: ExprKind::Const(ConstValue::Rune(BigInt::from_i64(i64::from(ch as u32)))),
                })
            }
            text if text.as_bytes()[0].is_ascii_digit() || text.starts_with('.') => {
                let val = parse_go_number_literal(text, self.cursor.file, span.clone())?;
                Ok(Expr {
                    span,
                    ty: None,
                    multi: Vec::new(),
                    kind: ExprKind::Const(val),
                })
            }
            _ => Err(go1_error(
                self.cursor.file,
                span,
                "E-GO1-SYNTAX",
                "parse",
                "expected expression",
            )),
        }
    }
}

// --- sequence ---
impl<'a> FnLowerer<'a, '_, '_, '_> {
    fn primary_append(
        &mut self,
        _tok: &'a Token<'a>,
        span: std::ops::Range<usize>,
    ) -> Go1Result<Expr> {
        let slice = self.parse_expr(1)?;
        let st = slice.concrete_ty();
        let GoType::Slice(elem_ty) = self.env.underlying(&st).clone() else {
            return Err(go1_error(
                self.cursor.file,
                slice.span,
                "E-TYPE-ARGUMENT",
                "type_check",
                "append() first argument must be a slice",
            ));
        };
        let mut elems = Vec::new();
        let mut spread = false;
        while self.cursor.consume(",") {
            let e = self.parse_expr(1)?;
            if self.cursor.consume("...") {
                spread = true;
                let ety = e.concrete_ty();
                let ok_spread = self.env.underlying(&ety) == self.env.underlying(&st)
                    || (*elem_ty == GoType::Uint8 && *self.env.underlying(&ety) == GoType::String);
                if !ok_spread {
                    self.check_assignable(&e, &st, None, "E-TYPE-ARGUMENT")?;
                }
                elems.push(e);
                break;
            }
            self.check_assignable(&e, &elem_ty, None, "E-TYPE-ARGUMENT")?;
            elems.push(e);
        }
        let end = self
            .cursor
            .peek()
            .map_or(self.cursor.source_len, |t| t.span.end);
        self.cursor.expect(")")?;
        Ok(Expr {
            span: span.start..end,
            ty: Some(st.clone()),
            multi: Vec::new(),
            kind: ExprKind::BuiltinAppend {
                slice: Box::new(slice),
                elems,
                slice_ty: st,
                spread,
            },
        })
    }

    fn primary_copy(
        &mut self,
        _tok: &'a Token<'a>,
        span: std::ops::Range<usize>,
    ) -> Go1Result<Expr> {
        let dst = self.parse_expr(1)?;
        self.cursor.expect(",")?;
        let src = self.parse_expr(1)?;
        let end = self
            .cursor
            .peek()
            .map_or(self.cursor.source_len, |t| t.span.end);
        self.cursor.expect(")")?;
        let dty = dst.concrete_ty();
        let sty = src.concrete_ty();
        if dty != sty || !matches!(self.env.underlying(&dty), GoType::Slice(_)) {
            return Err(go1_error(
                self.cursor.file,
                span,
                "E-TYPE-ARGUMENT",
                "type_check",
                "copy() requires matching slice types",
            ));
        }
        Ok(Expr {
            span: span.start..end,
            ty: Some(GoType::Int),
            multi: Vec::new(),
            kind: ExprKind::BuiltinCopy {
                dst: Box::new(dst),
                src: Box::new(src),
                slice_ty: dty,
            },
        })
    }

    fn primary_len_cap(
        &mut self,
        tok: &'a Token<'a>,
        span: std::ops::Range<usize>,
    ) -> Go1Result<Expr> {
        let is_len = tok.text == "len";
        let arg = self.parse_expr(1)?;
        let end = self
            .cursor
            .peek()
            .map_or(self.cursor.source_len, |t| t.span.end);
        self.cursor.expect(")")?;
        let arg_ty = arg.concrete_ty();
        match self.env.underlying(&arg_ty).clone() {
            GoType::Array(_, len) => Ok(Expr {
                span: span.start..end,
                ty: None,
                multi: Vec::new(),
                kind: ExprKind::Const(ConstValue::Int(BigInt::from_u64(len))),
            }),
            GoType::Slice(_) | GoType::Chan(_, _) => Ok(Expr {
                span: span.start..end,
                ty: Some(GoType::Int),
                multi: Vec::new(),
                kind: if is_len {
                    ExprKind::BuiltinLen(Box::new(arg))
                } else {
                    ExprKind::BuiltinCap(Box::new(arg))
                },
            }),
            GoType::String | GoType::Map(_, _) if is_len => Ok(Expr {
                span: span.start..end,
                ty: Some(GoType::Int),
                multi: Vec::new(),
                kind: ExprKind::BuiltinLen(Box::new(arg)),
            }),
            _ => Err(go1_error(
                self.cursor.file,
                arg.span,
                "E-TYPE-ARGUMENT",
                "type_check",
                format!(
                    "{}() does not accept {}",
                    tok.text,
                    self.env.display_name(&arg_ty)
                ),
            )),
        }
    }
}

// --- unary ---
impl<'a> FnLowerer<'a, '_, '_, '_> {
    fn primary_recv(
        &mut self,
        _tok: &'a Token<'a>,
        span: std::ops::Range<usize>,
    ) -> Go1Result<Expr> {
        let ch_expr = self.parse_operand()?;
        let end = ch_expr.span.end;
        let cty = ch_expr.concrete_ty();
        let GoType::Chan(elem, dir) = self.env.underlying(&cty).clone() else {
            return Err(go1_error(
                self.cursor.file,
                span,
                "E-TYPE-OPERATOR",
                "type_check",
                format!(
                    "cannot receive from non-channel type {}",
                    self.env.display_name(&cty)
                ),
            ));
        };
        if dir == ChanDir::SendOnly {
            return Err(go1_error(
                self.cursor.file,
                span.start..end,
                "E-TYPE-CHAN-DIR",
                "type_check",
                "cannot receive from send-only channel",
            ));
        }
        Ok(Expr {
            span: span.start..end,
            ty: Some(*elem),
            multi: Vec::new(),
            kind: ExprKind::ChanRecv {
                chan: Box::new(ch_expr),
                chan_ty: cty,
                checked: false,
            },
        })
    }

    fn primary_addr(
        &mut self,
        _tok: &'a Token<'a>,
        span: std::ops::Range<usize>,
    ) -> Go1Result<Expr> {
        let inner = self.parse_operand()?;
        let end = inner.span.end;
        let inner_ty = inner.concrete_ty();
        let ptr_ty = GoType::Pointer(Box::new(inner_ty));
        self.env.intern_ir(&ptr_ty);
        Ok(Expr {
            span: span.start..end,
            ty: Some(ptr_ty),
            multi: Vec::new(),
            kind: ExprKind::AddrOf(Box::new(inner)),
        })
    }

    fn primary_deref(
        &mut self,
        _tok: &'a Token<'a>,
        span: std::ops::Range<usize>,
    ) -> Go1Result<Expr> {
        let inner = self.parse_operand()?;
        let end = inner.span.end;
        let deref_span = span.start..end;
        let inner_ty = inner.concrete_ty();
        let GoType::Pointer(target) = self.env.underlying(&inner_ty).clone() else {
            return Err(go1_error(
                self.cursor.file,
                span,
                "E-TYPE-OPERATOR",
                "type_check",
                format!(
                    "cannot dereference non-pointer type {}",
                    self.env.display_name(&inner_ty)
                ),
            ));
        };
        self.check_nil_deref(&inner, &deref_span)?;
        Ok(Expr {
            span: deref_span,
            ty: Some(*target),
            multi: Vec::new(),
            kind: ExprKind::Deref(Box::new(inner)),
        })
    }

    fn primary_paren(
        &mut self,
        _tok: &'a Token<'a>,
        span: std::ops::Range<usize>,
    ) -> Go1Result<Expr> {
        let mut inner = self.parse_expr(1)?;
        let end = self
            .cursor
            .peek()
            .map_or(self.cursor.source_len, |t| t.span.end);
        self.cursor.expect(")")?;
        inner.span = span.start..end;
        Ok(inner)
    }
}

// --- parse_return ---
impl<'a> FnLowerer<'a, '_, '_, '_> {
    fn parse_return(&mut self) -> Go1Result<()> {
        let kw = self.cursor.peek().expect("return");
        self.cursor.expect("return")?;
        let empty = self
            .cursor
            .peek()
            .is_none_or(|t| matches!(t.text, "}" | ";"));
        if empty {
            if !self.results.is_empty() {
                if self.named_results.len() == self.results.len() {
                    if self.has_defer {
                        let src = self.span(&kw.span);
                        self.emit(InstructionV2::DeferRun { source: src });
                    }
                    self.emit_named_or_zero_return(&kw.span);
                    return Ok(());
                }
                return Err(go1_error(
                    self.cursor.file,
                    kw.span.clone(),
                    "E-TYPE-RETURN",
                    "type_check",
                    "not enough return values",
                ));
            }
            if self.has_defer {
                let src = self.span(&kw.span);
                self.emit(InstructionV2::DeferRun { source: src });
            }
            self.end_block(TerminatorV2::Return { count: 0 });
            return Ok(());
        }
        let mut exprs = vec![self.parse_expr(1)?];
        while self.cursor.consume(",") {
            exprs.push(self.parse_expr(1)?);
        }
        if exprs.len() == 1 && !exprs[0].multi.is_empty() {
            if exprs[0].multi.len() != self.results.len() {
                return Err(go1_error(
                    self.cursor.file,
                    exprs[0].span.clone(),
                    "E-TYPE-RETURN",
                    "type_check",
                    "return value count mismatch",
                ));
            }
            for (actual, expected) in exprs[0].multi.iter().zip(self.results) {
                if actual != expected {
                    return Err(type_mismatch(
                        self.cursor.file,
                        exprs[0].span.clone(),
                        "E-TYPE-RETURN",
                        expected,
                        actual,
                        self.env,
                        "go1/0.2.return.exact-type",
                        "type.return.exact",
                    ));
                }
            }
            self.emit_multi_expr(&exprs[0])?;
            if self.has_defer {
                let mut temp_slots = Vec::with_capacity(self.results.len());
                for rty in self.results.iter().rev() {
                    let s = self.new_local(rty, kw.span.clone())?;
                    self.emit(InstructionV2::StoreLocal(s));
                    temp_slots.push(s);
                }
                temp_slots.reverse();
                if self.named_results.len() == self.results.len() {
                    let names = self.named_results.clone();
                    for (n, s) in names.iter().zip(&temp_slots) {
                        if let Some(loc) = self.find_local(n) {
                            self.emit(InstructionV2::LoadLocal(*s));
                            self.store_existing_local_from_stack(&loc, &kw.span)?;
                        }
                    }
                    let src = self.span(&kw.span);
                    self.emit(InstructionV2::DeferRun { source: src });
                    self.emit_named_or_zero_return(&kw.span);
                    return Ok(());
                }
                let src = self.span(&kw.span);
                self.emit(InstructionV2::DeferRun { source: src });
                for s in temp_slots {
                    self.emit(InstructionV2::LoadLocal(s));
                }
            }
            self.end_block(TerminatorV2::Return {
                count: self.results.len(),
            });
            return Ok(());
        }
        if exprs.len() != self.results.len() {
            return Err(go1_error(
                self.cursor.file,
                kw.span.clone(),
                "E-TYPE-RETURN",
                "type_check",
                format!(
                    "expected {} return values, found {}",
                    self.results.len(),
                    exprs.len()
                ),
            ));
        }
        let resolved_exprs: Vec<Expr> = exprs
            .into_iter()
            .zip(self.results)
            .map(|(e, expected)| self.resolve_generic_func_ref(e, expected))
            .collect::<Go1Result<Vec<_>>>()?;
        if self.has_defer {
            let mut temp_slots = Vec::with_capacity(resolved_exprs.len());
            for (idx, (expr, expected)) in resolved_exprs.iter().zip(self.results).enumerate() {
                if let Err(mut err) = self.check_assignable(expr, expected, None, "E-TYPE-RETURN") {
                    err.anchor = Some(format!("fn:{}/return:{idx}", self.function));
                    if self.in_recovery_mode() {
                        self.push_diag(err);
                        continue;
                    }
                    return Err(err);
                }
                self.emit_expr(expr, expected)?;
                let slot = self.new_local(expected, expr.span.clone())?;
                self.emit(InstructionV2::StoreLocal(slot));
                temp_slots.push(slot);
            }
            if self.named_results.len() == self.results.len() {
                let names = self.named_results.clone();
                for (n, s) in names.iter().zip(&temp_slots) {
                    if let Some(loc) = self.find_local(n) {
                        self.emit(InstructionV2::LoadLocal(*s));
                        self.store_existing_local_from_stack(&loc, &kw.span)?;
                    }
                }
                let src = self.span(&kw.span);
                self.emit(InstructionV2::DeferRun { source: src });
                self.emit_named_or_zero_return(&kw.span);
                return Ok(());
            }
            let src = self.span(&kw.span);
            self.emit(InstructionV2::DeferRun { source: src });
            for slot in temp_slots {
                self.emit(InstructionV2::LoadLocal(slot));
            }
            self.end_block(TerminatorV2::Return {
                count: self.results.len(),
            });
            return Ok(());
        }
        let need_spill =
            self.current_block.is_some() && resolved_exprs.iter().skip(1).any(Expr::can_branch);
        if need_spill {
            let mut slots = Vec::with_capacity(resolved_exprs.len());
            for (idx, (expr, expected)) in resolved_exprs.iter().zip(self.results).enumerate() {
                if let Err(mut err) = self.check_assignable(expr, expected, None, "E-TYPE-RETURN") {
                    err.anchor = Some(format!("fn:{}/return:{idx}", self.function));
                    if self.in_recovery_mode() {
                        self.push_diag(err);
                        continue;
                    }
                    return Err(err);
                }
                self.emit_expr(expr, expected)?;
                let slot = self.new_local(expected, expr.span.clone())?;
                self.emit(InstructionV2::StoreLocal(slot));
                slots.push(slot);
            }
            for slot in slots {
                self.emit(InstructionV2::LoadLocal(slot));
            }
        } else {
            for (idx, (expr, expected)) in resolved_exprs.iter().zip(self.results).enumerate() {
                if let Err(mut err) = self.check_assignable(expr, expected, None, "E-TYPE-RETURN") {
                    err.anchor = Some(format!("fn:{}/return:{idx}", self.function));
                    if self.in_recovery_mode() {
                        self.push_diag(err);
                        continue;
                    }
                    return Err(err);
                }
                self.emit_expr(expr, expected)?;
            }
        }
        self.end_block(TerminatorV2::Return {
            count: self.results.len(),
        });
        Ok(())
    }

    fn parse_if(&mut self) -> Go1Result<bool> {
        self.cursor.expect("if")?;
        // Detect optional Go init statement `if v, ok := m[k]; ok { ... }` before `{`
        let has_init = {
            let mut depth = 0usize;
            let mut found_semi = false;
            for t in self.cursor.tokens.as_slice() {
                if depth == 0 && t.text == "{" {
                    break;
                }
                if depth == 0 && t.text == ";" {
                    found_semi = true;
                    break;
                }
                match t.text {
                    "(" | "[" | "{" => depth += 1,
                    ")" | "]" | "}" => depth = depth.saturating_sub(1),
                    _ => {}
                }
            }
            found_semi
        };
        if has_init {
            self.scopes.push(BTreeMap::new());
            self.local_consts.push(BTreeMap::new());
            let _ = self.parse_statement()?;
            self.cursor.expect(";")?;
        }
        let cond = self.parse_expr(1)?;
        self.check_assignable(&cond, &GoType::Bool, None, "E-TYPE-OPERATOR")?;
        if self.in_recovery_mode() {
            if let ExprKind::Const(ConstValue::Bool(b)) = cond.kind {
                let mut w = Diagnostic::warning_with_span(
                    "W-CONST-CONDITION",
                    "type_check",
                    format!("`if` condition is always {b}"),
                    self.span(&cond.span),
                    "simplify the branch or replace the constant condition with a runtime check",
                );
                w.anchor = Some(format!(
                    "fn:{}/const_cond:{}",
                    self.function, cond.span.start
                ));
                self.push_warning(w);
            }
        }
        let (then_blk, else_blk) = self.branch_on(&cond)?;
        let pre_state = self.snapshot_nil_closed();
        self.current_block = then_blk;
        let then_term = self.parse_block()?;
        let then_end = self.current_block;
        let then_state = self.snapshot_nil_closed();
        self.restore_nil_closed(&pre_state);
        self.current_block = else_blk;
        let else_term = if self.cursor.consume("else") {
            if self.cursor.peek().is_some_and(|t| t.text == "if") {
                self.parse_if()?
            } else {
                self.parse_block()?
            }
        } else {
            false
        };
        let else_state = self.snapshot_nil_closed();
        self.merge_nil_closed(&then_state, &else_state, then_term, else_term);
        if let (Some(te), Some(ee)) = (then_end, self.current_block) {
            let join = self.new_block();
            self.blocks[te].terminator = TerminatorV2::Jump { target: join };
            self.blocks[ee].terminator = TerminatorV2::Jump { target: join };
            self.current_block = Some(join);
        } else {
            self.current_block = self.current_block.or(then_end);
        }
        if has_init {
            self.scopes.pop();
            self.local_consts.pop();
        }
        Ok(then_term && else_term)
    }
}

// --- parse_select ---
impl<'a> FnLowerer<'a, '_, '_, '_> {
    fn parse_select(&mut self) -> Go1Result<bool> {
        let sel_tok = self.cursor.tokens.next().expect("select");
        self.cursor.expect("{")?;
        let (default_body, chan_clauses) = self.parse_select_clauses()?;

        let mut ops: Vec<SelectCaseOp> = Vec::with_capacity(chan_clauses.len());
        let mut recv_slots: Vec<(Option<usize>, Option<usize>)> =
            Vec::with_capacity(chan_clauses.len());

        for clause in &chan_clauses {
            match clause {
                ParsedSelectClause::Send {
                    chan_expr,
                    val_expr,
                    chan_ty,
                    elem_ty,
                    ..
                } => {
                    self.emit_expr(chan_expr, chan_ty)?;
                    let u = self.emit_unwrap_to_underlying(chan_ty);
                    let cir = self.env.intern_ir(&u);
                    self.emit_expr(val_expr, elem_ty)?;
                    ops.push(SelectCaseOp::Send { chan_ty: cir });
                    recv_slots.push((None, None));
                }
                ParsedSelectClause::Recv {
                    chan_expr,
                    chan_ty,
                    elem_ty,
                    var_tok,
                    ok_tok,
                    ..
                } => {
                    let dst_slot = if var_tok.is_some() {
                        let eir = self.env.intern_ir(elem_ty);
                        let s = self.new_local(elem_ty, chan_expr.span.clone())?;
                        self.emit(InstructionV2::ZeroInit(eir));
                        self.emit(InstructionV2::StoreLocal(s));
                        Some(s)
                    } else {
                        None
                    };
                    let ok_slot = if ok_tok.is_some() {
                        let bir = self.env.table.bool_id();
                        let s = self.new_local(&GoType::Bool, chan_expr.span.clone())?;
                        self.emit(InstructionV2::ZeroInit(bir));
                        self.emit(InstructionV2::StoreLocal(s));
                        Some(s)
                    } else {
                        None
                    };
                    self.emit_expr(chan_expr, chan_ty)?;
                    let u = self.emit_unwrap_to_underlying(chan_ty);
                    let cir = self.env.intern_ir(&u);
                    ops.push(SelectCaseOp::Recv {
                        chan_ty: cir,
                        dst_slot,
                        ok_slot,
                    });
                    recv_slots.push((dst_slot, ok_slot));
                }
                ParsedSelectClause::Default { .. } => unreachable!(),
            }
        }

        let site_id = self.next_select_site;
        self.next_select_site += 1;
        let pick_slot = self.new_local(&GoType::Int, sel_tok.span.clone())?;
        self.emit(InstructionV2::SelectAt {
            cases: ops,
            has_default: default_body.is_some(),
            site_id,
            source: self.span(&sel_tok.span),
        });
        self.emit(InstructionV2::StoreLocal(pick_slot));

        let i64_id = self.env.table.i64_id();
        let mut join_ends = Vec::new();
        for (idx, (clause, (dst_slot, ok_slot))) in
            chan_clauses.into_iter().zip(recv_slots).enumerate()
        {
            let body_blk = self.current_block.map(|_| self.new_block());
            let next_blk = self.current_block.map(|_| self.new_block());
            self.emit(InstructionV2::LoadLocal(pick_slot));
            self.emit(InstructionV2::ConstInt {
                ty: i64_id,
                bits: idx as u64,
            });
            self.emit(InstructionV2::CompareAt {
                ty: i64_id,
                op: CompareOpV2::Eq,
                source: self.span(&sel_tok.span),
            });
            if let (Some(b), Some(n)) = (body_blk, next_blk) {
                self.end_block(TerminatorV2::Branch {
                    if_true: b,
                    if_false: n,
                });
            }
            self.current_block = body_blk;
            self.scopes.push(BTreeMap::new());
            self.local_consts.push(BTreeMap::new());
            let body_tokens = match clause {
                ParsedSelectClause::Send { body, .. } => body,
                ParsedSelectClause::Recv {
                    elem_ty,
                    var_tok,
                    ok_tok,
                    is_short,
                    body,
                    ..
                } => {
                    if let (Some(vtok), Some(ds)) = (var_tok, dst_slot) {
                        self.emit(InstructionV2::LoadLocal(ds));
                        if is_short {
                            self.store_new_local_from_stack(vtok, elem_ty)?;
                        } else {
                            let loc = self.lookup_local(vtok)?;
                            self.store_existing_local_from_stack(&loc, &vtok.span)?;
                        }
                    }
                    if let (Some(otok), Some(os)) = (ok_tok, ok_slot) {
                        self.emit(InstructionV2::LoadLocal(os));
                        if is_short {
                            self.store_new_local_from_stack(otok, GoType::Bool)?;
                        } else {
                            let loc = self.lookup_local(otok)?;
                            self.store_existing_local_from_stack(&loc, &otok.span)?;
                        }
                    }
                    body
                }
                ParsedSelectClause::Default { .. } => unreachable!(),
            };
            self.parse_inline_stmt_slice(body_tokens)?;
            self.scopes.pop();
            self.local_consts.pop();
            if let Some(end_b) = self.current_block.take() {
                join_ends.push(end_b);
            }
            self.current_block = next_blk;
        }
        if let Some(def_tokens) = default_body {
            self.scopes.push(BTreeMap::new());
            self.local_consts.push(BTreeMap::new());
            self.parse_inline_stmt_slice(def_tokens)?;
            self.scopes.pop();
            self.local_consts.pop();
        }
        if let Some(end_b) = self.current_block.take() {
            join_ends.push(end_b);
        }
        if !join_ends.is_empty() {
            let join = self.new_block();
            for b in join_ends {
                self.blocks[b].terminator = TerminatorV2::Jump { target: join };
            }
            self.current_block = Some(join);
        }
        Ok(false)
    }
}

// --- clauses ---
enum ParsedSelectClause<'a> {
    Send {
        chan_expr: Expr,
        val_expr: Box<Expr>,
        chan_ty: GoType,
        elem_ty: GoType,
        body: &'a [Token<'a>],
    },
    Recv {
        chan_expr: Expr,
        chan_ty: GoType,
        elem_ty: GoType,
        var_tok: Option<&'a Token<'a>>,
        ok_tok: Option<&'a Token<'a>>,
        is_short: bool,
        body: &'a [Token<'a>],
    },
    Default {
        body: &'a [Token<'a>],
    },
}

impl<'a> FnLowerer<'a, '_, '_, '_> {
    /// Parses every clause of a select statement and separates the optional
    /// default body from the channel cases.
    fn parse_select_clauses(
        &mut self,
    ) -> Go1Result<(Option<&'a [Token<'a>]>, Vec<ParsedSelectClause<'a>>)> {
        let mut clauses: Vec<ParsedSelectClause<'a>> = Vec::new();
        while !self.cursor.consume("}") {
            if self.cursor.consume(";") {
                continue;
            }
            if self.cursor.consume("default") {
                self.cursor.expect(":")?;
                let body = self.capture_select_case_body();
                clauses.push(ParsedSelectClause::Default { body });
                continue;
            }
            self.cursor.expect("case")?;
            // Detect recv vs send:
            // `case <-ch:`
            // `case v := <-ch:` / `case v, ok := <-ch:` / `case v = <-ch:` / `case v, ok = <-ch:`
            // `case ch <- val:`
            let clause = if self.cursor.consume("<-") {
                let ch_expr = self.parse_expr(1)?;
                self.cursor.expect(":")?;
                let body = self.capture_select_case_body();
                let cty = ch_expr.concrete_ty();
                let GoType::Chan(elem, dir) = self.env.underlying(&cty).clone() else {
                    return Err(go1_error(
                        self.cursor.file,
                        ch_expr.span,
                        "E-TYPE-OPERATOR",
                        "type_check",
                        "select case requires channel receive",
                    ));
                };
                if dir == ChanDir::SendOnly {
                    return Err(go1_error(
                        self.cursor.file,
                        ch_expr.span,
                        "E-TYPE-CHAN-DIR",
                        "type_check",
                        "cannot receive from send-only channel",
                    ));
                }
                ParsedSelectClause::Recv {
                    chan_expr: ch_expr,
                    chan_ty: cty,
                    elem_ty: *elem,
                    var_tok: None,
                    ok_tok: None,
                    is_short: false,
                    body,
                }
            } else if matches!(
                self.cursor.tokens.as_slice(),
                [a, op, ..] if (is_identifier(a.text) || a.text == "_") && matches!(op.text, ":=" | "=" | ",")
            ) {
                let var_tok = if self.cursor.consume("_") {
                    None
                } else {
                    Some(self.cursor.expect_identifier()?)
                };
                let ok_tok = if self.cursor.consume(",") {
                    if self.cursor.consume("_") {
                        None
                    } else {
                        Some(self.cursor.expect_identifier()?)
                    }
                } else {
                    None
                };
                let is_short = self.cursor.consume(":=");
                if !is_short {
                    self.cursor.expect("=")?;
                }
                self.cursor.expect("<-")?;
                let ch_expr = self.parse_expr(1)?;
                self.cursor.expect(":")?;
                let body = self.capture_select_case_body();
                let cty = ch_expr.concrete_ty();
                let GoType::Chan(elem, dir) = self.env.underlying(&cty).clone() else {
                    return Err(go1_error(
                        self.cursor.file,
                        ch_expr.span,
                        "E-TYPE-OPERATOR",
                        "type_check",
                        "select case requires channel receive",
                    ));
                };
                if dir == ChanDir::SendOnly {
                    return Err(go1_error(
                        self.cursor.file,
                        ch_expr.span,
                        "E-TYPE-CHAN-DIR",
                        "type_check",
                        "cannot receive from send-only channel",
                    ));
                }
                ParsedSelectClause::Recv {
                    chan_expr: ch_expr,
                    chan_ty: cty,
                    elem_ty: *elem,
                    var_tok,
                    ok_tok,
                    is_short,
                    body,
                }
            } else {
                let ch_expr = self.parse_expr(1)?;
                self.cursor.expect("<-")?;
                let val_expr = self.parse_expr(1)?;
                self.cursor.expect(":")?;
                let body = self.capture_select_case_body();
                let cty = ch_expr.concrete_ty();
                let GoType::Chan(elem, dir) = self.env.underlying(&cty).clone() else {
                    return Err(go1_error(
                        self.cursor.file,
                        ch_expr.span,
                        "E-TYPE-OPERATOR",
                        "type_check",
                        "select send requires a channel",
                    ));
                };
                if dir == ChanDir::RecvOnly {
                    return Err(go1_error(
                        self.cursor.file,
                        ch_expr.span,
                        "E-TYPE-CHAN-DIR",
                        "type_check",
                        "cannot send to receive-only channel",
                    ));
                }
                self.check_assignable(&val_expr, &elem, None, "E-TYPE-ASSIGN")?;
                ParsedSelectClause::Send {
                    chan_expr: ch_expr,
                    val_expr: Box::new(val_expr),
                    chan_ty: cty,
                    elem_ty: *elem,
                    body,
                }
            };
            clauses.push(clause);
        }

        // Separate channel cases and optional default
        let mut default_body: Option<&'a [Token<'a>]> = None;
        let mut chan_clauses: Vec<ParsedSelectClause<'a>> = Vec::new();
        for c in clauses {
            match c {
                ParsedSelectClause::Default { body } => default_body = Some(body),
                other => chan_clauses.push(other),
            }
        }
        Ok((default_body, chan_clauses))
    }
}

// --- parse_single_var_spec ---
impl<'a> FnLowerer<'a, '_, '_, '_> {
    fn parse_single_var_spec(&mut self) -> Go1Result<()> {
        let name = self.cursor.expect_identifier()?;
        if self.cursor.consume(",") {
            let mut names = vec![name];
            loop {
                names.push(self.cursor.expect_identifier()?);
                if !self.cursor.consume(",") {
                    break;
                }
            }
            let explicit_ty = self.consume_type_with_generics()?;
            let ty =
                explicit_ty.ok_or_else(|| self.cursor.error("var requires type or initializer"))?;
            for n in names {
                self.declare_local(n, ty.clone(), None)?;
            }
            return Ok(());
        }
        let explicit_ty = self.consume_type_with_generics()?;
        if self.cursor.consume("=") {
            let expr_start = self.cursor.tokens.as_slice();
            let raw_expr = match self.parse_expr(1) {
                Ok(e) => e,
                Err(mut err) if self.in_recovery_mode() => {
                    if err.anchor.is_none() {
                        err.anchor = Some(format!("fn:{}/var:{}", self.function, name.text));
                    }
                    let fp = self.push_diag(err);
                    self.poison_local_symbol(name.text, &fp);
                    self.skip_failed_expr_tail(expr_start);
                    return self.bind_poisoned_local(name, Some(fp));
                }
                Err(err) => return Err(err),
            };
            let expr = if let Some(ref t) = explicit_ty {
                self.resolve_generic_func_ref(raw_expr, t)?
            } else {
                raw_expr
            };
            let target_ty = match explicit_ty {
                Some(t) => {
                    if expr.is_poisoned() {
                        let (root_fp, recorded) = expr.poison_info();
                        if !recorded {
                            self.record_suppressed(root_fp.as_deref());
                        }
                        if let Some(ref fp) = root_fp {
                            self.poison_local_symbol(name.text, fp);
                        }
                        return self.bind_poisoned_local(name, root_fp);
                    }
                    match self.check_assignable(&expr, &t, Some(&name.span), "E-TYPE-ASSIGN") {
                        Ok(()) => t,
                        Err(mut err) if self.in_recovery_mode() => {
                            err.anchor = Some(format!("fn:{}/var:{}", self.function, name.text));
                            self.enrich_assign_diagnostic(&mut err, &expr, &t);
                            let fp = self.push_diag(err);
                            self.poison_local_symbol(name.text, &fp);
                            return self.bind_poisoned_local(name, Some(fp));
                        }
                        Err(mut err) => {
                            err.anchor = Some(format!("fn:{}/var:{}", self.function, name.text));
                            self.enrich_assign_diagnostic(&mut err, &expr, &t);
                            return Err(err);
                        }
                    }
                }
                None => {
                    if expr.is_poisoned() {
                        let (root_fp, _) = expr.poison_info();
                        if let Some(ref fp) = root_fp {
                            self.poison_local_symbol(name.text, fp);
                        }
                        return self.bind_poisoned_local(name, root_fp);
                    }
                    self.resolve_expr_type(&expr, None)?
                }
            };
            self.declare_local(name, target_ty, Some(&expr))
        } else {
            let ty =
                explicit_ty.ok_or_else(|| self.cursor.error("var requires type or initializer"))?;
            self.declare_local(name, ty, None)
        }
    }
}

// --- parse_struct_literal ---
impl<'a> FnLowerer<'a, '_, '_, '_> {
    fn parse_struct_literal(
        &mut self,
        target: GoType,
        start_span: Range<usize>,
    ) -> Go1Result<Expr> {
        // Go 1.24: Generic type alias to map (e.g. `Set[string]{"go": true}`)
        if let GoType::Map(kty, vty) = self.env.underlying(&target).clone() {
            let mut entries = Vec::new();
            while !self.cursor.consume("}") {
                if self.cursor.consume(";") {
                    continue;
                }
                let k = self.parse_expr(1)?;
                self.check_assignable(&k, &kty, None, "E-TYPE-ASSIGN")?;
                self.cursor.expect(":")?;
                let v = self.parse_composite_element(&vty)?;
                self.check_assignable(&v, &vty, None, "E-TYPE-ASSIGN")?;
                entries.push((k, v));
                if self.cursor.consume("}") {
                    break;
                }
                self.cursor.expect(",")?;
                let _ = self.cursor.consume(";");
            }
            return Ok(Expr {
                span: start_span,
                ty: Some(target.clone()),
                multi: Vec::new(),
                kind: ExprKind::MapLit {
                    map_ty: target,
                    entries,
                },
            });
        }
        let GoType::Struct(sid) = *self.env.underlying(&target) else {
            return Err(go1_error(
                self.cursor.file,
                start_span,
                "E-TYPE-STRUCT-INIT",
                "type_check",
                format!(
                    "cannot construct struct literal for non-struct type {}",
                    self.env.display_name(&target)
                ),
            ));
        };
        let sdef = self.env.structs[sid].clone();
        let mut fields: Vec<Option<Expr>> = vec![None; sdef.fields.len()];
        type PromotedInitMap = BTreeMap<usize, Vec<(Vec<(usize, usize)>, Expr, Range<usize>)>>;
        let mut promoted_fields: PromotedInitMap = BTreeMap::new();
        let mut positional = 0_usize;
        let mut saw_keyed = false;
        let mut saw_pos = false;

        while !self.cursor.consume("}") {
            if self.cursor.consume(";") {
                continue;
            }
            let is_keyed = matches!(
                self.cursor.tokens.as_slice(),
                [name, colon, ..] if is_identifier(name.text) && colon.text == ":"
            );
            if is_keyed {
                if saw_pos {
                    return Err(go1_error(
                        self.cursor.file,
                        self.cursor.peek().unwrap().span.clone(),
                        "E-TYPE-STRUCT-INIT",
                        "type_check",
                        "cannot mix keyed and unkeyed fields in struct literal",
                    ));
                }
                saw_keyed = true;
                let fname = self.cursor.expect_identifier()?;
                self.cursor.expect(":")?;
                if let Some(fidx) = sdef.fields.iter().position(|f| f.name == fname.text) {
                    if fields[fidx].is_some() || promoted_fields.contains_key(&fidx) {
                        return Err(go1_error(
                            self.cursor.file,
                            fname.span.clone(),
                            "E-TYPE-STRUCT-LIT-KEY",
                            "type_check",
                            format!("duplicate field {:?} in struct literal", fname.text),
                        ));
                    }
                    let val = self.parse_composite_element(&sdef.fields[fidx].ty)?;
                    self.check_assignable(&val, &sdef.fields[fidx].ty, None, "E-TYPE-STRUCT-INIT")?;
                    fields[fidx] = Some(val);
                } else {
                    // Go 1.27: promoted embedded field key (e.g. `Gopher{Name: "Gopher", Burrow: "B42"}`)
                    let path = match self.env.resolve_promoted_struct_field_path(sid, fname.text) {
                        Ok(Some(p)) if p.len() >= 2 => p,
                        Ok(_) => {
                            return Err(go1_error(
                                self.cursor.file,
                                fname.span.clone(),
                                "E-TYPE-UNKNOWN-FIELD",
                                "type_check",
                                format!(
                                    "unknown field {:?} in struct literal {}",
                                    fname.text, sdef.name
                                ),
                            ));
                        }
                        Err(_) => {
                            return Err(go1_error(
                                self.cursor.file,
                                fname.span.clone(),
                                "E-TYPE-STRUCT-LIT-KEY",
                                "type_check",
                                format!(
                                    "ambiguous promoted field {:?} in struct literal {}",
                                    fname.text, sdef.name
                                ),
                            ));
                        }
                    };
                    let top_idx = path[0].1;
                    if fields[top_idx].is_some() {
                        return Err(go1_error(
                            self.cursor.file,
                            fname.span.clone(),
                            "E-TYPE-STRUCT-LIT-KEY",
                            "type_check",
                            format!(
                                "promoted field {:?} conflicts with direct initialization of embedded field {}",
                                fname.text, sdef.fields[top_idx].name
                            ),
                        ));
                    }
                    let (leaf_sid, leaf_idx) = *path.last().unwrap();
                    let leaf_ty = self.env.structs[leaf_sid].fields[leaf_idx].ty.clone();
                    let val = self.parse_composite_element(&leaf_ty)?;
                    self.check_assignable(&val, &leaf_ty, None, "E-TYPE-STRUCT-INIT")?;
                    promoted_fields.entry(top_idx).or_default().push((
                        path[1..].to_vec(),
                        val,
                        fname.span.clone(),
                    ));
                }
            } else {
                if saw_keyed {
                    return Err(go1_error(
                        self.cursor.file,
                        self.cursor.peek().map(|t| t.span.clone()).unwrap_or(0..0),
                        "E-TYPE-STRUCT-INIT",
                        "type_check",
                        "cannot mix keyed and unkeyed fields in struct literal",
                    ));
                }
                saw_pos = true;
                if positional >= sdef.fields.len() {
                    return Err(go1_error(
                        self.cursor.file,
                        start_span,
                        "E-TYPE-STRUCT-INIT",
                        "type_check",
                        format!("too many values in struct literal {}", sdef.name),
                    ));
                }
                let val = self.parse_composite_element(&sdef.fields[positional].ty)?;
                self.check_assignable(
                    &val,
                    &sdef.fields[positional].ty,
                    None,
                    "E-TYPE-STRUCT-INIT",
                )?;
                fields[positional] = Some(val);
                positional += 1;
            }
            if self.cursor.consume("}") {
                break;
            }
            self.cursor.expect(",")?;
            let _ = self.cursor.consume(";");
        }
        if saw_pos && positional != sdef.fields.len() {
            return Err(go1_error(
                self.cursor.file,
                start_span,
                "E-TYPE-STRUCT-INIT",
                "type_check",
                format!(
                    "positional struct literal for {} requires all {} fields",
                    sdef.name,
                    sdef.fields.len()
                ),
            ));
        }
        // Materialize Go 1.27 promoted embedded field initializations into nested StructLits
        for (top_idx, sub_inits) in promoted_fields {
            let emb_ty = sdef.fields[top_idx].ty.clone();
            let GoType::Struct(emb_sid) = *self.env.underlying(&emb_ty) else {
                return Err(go1_error(
                    self.cursor.file,
                    start_span,
                    "E-TYPE-STRUCT-LIT-KEY",
                    "type_check",
                    "promoted struct literal key requires value-embedded struct",
                ));
            };
            let mut sub_fields: Vec<Option<Expr>> =
                vec![None; self.env.structs[emb_sid].fields.len()];
            for (sub_path, val, fspan) in sub_inits {
                let leaf_idx = sub_path[0].1;
                if sub_fields[leaf_idx].is_some() {
                    return Err(go1_error(
                        self.cursor.file,
                        fspan,
                        "E-TYPE-STRUCT-LIT-KEY",
                        "type_check",
                        "duplicate promoted field initialization in struct literal",
                    ));
                }
                sub_fields[leaf_idx] = Some(val);
            }
            fields[top_idx] = Some(Expr {
                span: start_span.clone(),
                ty: Some(emb_ty.clone()),
                multi: Vec::new(),
                kind: ExprKind::StructLit {
                    struct_ty: emb_ty,
                    fields: sub_fields,
                },
            });
        }
        Ok(Expr {
            span: start_span,
            ty: Some(target.clone()),
            multi: Vec::new(),
            kind: ExprKind::StructLit {
                struct_ty: target,
                fields,
            },
        })
    }
}

// --- parse_switch ---
impl<'a> FnLowerer<'a, '_, '_, '_> {
    fn parse_switch(&mut self) -> Go1Result<bool> {
        let sw_tok = self.cursor.tokens.next().expect("switch");
        let is_type_switch = self
            .cursor
            .tokens
            .as_slice()
            .iter()
            .take_while(|t| t.text != "{")
            .any(|t| t.text == "type");
        if !is_type_switch {
            return self.parse_value_switch(sw_tok);
        }
        self.scopes.push(BTreeMap::new());
        self.local_consts.push(BTreeMap::new());
        let bind_var = if matches!(
            self.cursor.tokens.as_slice(),
            [name, op, ..] if is_identifier(name.text) && op.text == ":="
        ) {
            let name = self.cursor.expect_identifier()?;
            self.cursor.expect(":=")?;
            Some(name)
        } else {
            None
        };
        let scrut = self.parse_type_switch_scrutinee()?;
        let scrut_ty = scrut.concrete_ty();
        if !matches!(self.env.underlying(&scrut_ty), GoType::Interface(_)) {
            return Err(go1_error(
                self.cursor.file,
                scrut.span,
                "E-TYPE-TYPE-ASSERT",
                "type_check",
                format!(
                    "cannot type switch on non-interface value of type {}",
                    self.env.display_name(&scrut_ty)
                ),
            ));
        }
        let scrut_slot = self.new_local(&scrut_ty, scrut.span.clone())?;
        self.emit_expr(&scrut, &scrut_ty)?;
        self.emit(InstructionV2::StoreLocal(scrut_slot));
        let scrut_ir = self.env.intern_ir(&scrut_ty);

        self.cursor.expect("{")?;
        let mut has_default = false;
        let mut all_term = true;
        let mut join_ends: Vec<usize> = Vec::new();

        while !self.cursor.consume("}") {
            if self.cursor.consume(";") {
                continue;
            }
            if self.cursor.consume("case") {
                let mut case_types: Vec<Option<GoType>> = Vec::new();
                loop {
                    if self.cursor.consume("nil") {
                        case_types.push(None);
                    } else {
                        case_types.push(Some(self.cursor.expect_type(self.env)?));
                    }
                    if !self.cursor.consume(",") {
                        break;
                    }
                }
                self.cursor.expect(":")?;
                let case_span = self
                    .cursor
                    .peek()
                    .map(|t| t.span.clone())
                    .unwrap_or(sw_tok.span.clone());
                let body_blk = self.current_block.map(|_| self.new_block());
                let next_blk = self.current_block.map(|_| self.new_block());
                let mut single_val_slot: Option<(usize, GoType)> = None;

                if case_types.len() == 1 {
                    match &case_types[0] {
                        None => {
                            let i64_id = self.env.table.i64_id();
                            self.emit(InstructionV2::LoadLocal(scrut_slot));
                            self.emit(InstructionV2::InterfaceTypeId(scrut_ir));
                            self.emit(InstructionV2::ConstInt {
                                ty: i64_id,
                                bits: 0,
                            });
                            self.emit(InstructionV2::CompareAt {
                                ty: i64_id,
                                op: CompareOpV2::Eq,
                                source: self.span(&case_span),
                            });
                            if let (Some(b), Some(n)) = (body_blk, next_blk) {
                                self.end_block(TerminatorV2::Branch {
                                    if_true: b,
                                    if_false: n,
                                });
                            }
                        }
                        Some(ty) => {
                            let target_ir = self.env.intern_ir(ty);
                            let vslot = self.new_local(ty, case_span.clone())?;
                            let ok_slot = self.new_local(&GoType::Bool, case_span.clone())?;
                            self.emit(InstructionV2::LoadLocal(scrut_slot));
                            self.emit(InstructionV2::TypeAssertAt {
                                src_iface_ty: scrut_ir,
                                target_ty: target_ir,
                                checked: true,
                                source: self.span(&case_span),
                            });
                            self.emit(InstructionV2::StoreLocal(ok_slot));
                            self.emit(InstructionV2::StoreLocal(vslot));
                            self.emit(InstructionV2::LoadLocal(ok_slot));
                            if let (Some(b), Some(n)) = (body_blk, next_blk) {
                                self.end_block(TerminatorV2::Branch {
                                    if_true: b,
                                    if_false: n,
                                });
                            }
                            single_val_slot = Some((vslot, ty.clone()));
                        }
                    }
                } else {
                    for ct in &case_types {
                        let try_next = self.current_block.map(|_| self.new_block());
                        match ct {
                            None => {
                                let i64_id = self.env.table.i64_id();
                                self.emit(InstructionV2::LoadLocal(scrut_slot));
                                self.emit(InstructionV2::InterfaceTypeId(scrut_ir));
                                self.emit(InstructionV2::ConstInt {
                                    ty: i64_id,
                                    bits: 0,
                                });
                                self.emit(InstructionV2::CompareAt {
                                    ty: i64_id,
                                    op: CompareOpV2::Eq,
                                    source: self.span(&case_span),
                                });
                            }
                            Some(ty) => {
                                let target_ir = self.env.intern_ir(ty);
                                let ok_slot = self.new_local(&GoType::Bool, case_span.clone())?;
                                self.emit(InstructionV2::LoadLocal(scrut_slot));
                                self.emit(InstructionV2::TypeAssertAt {
                                    src_iface_ty: scrut_ir,
                                    target_ty: target_ir,
                                    checked: true,
                                    source: self.span(&case_span),
                                });
                                self.emit(InstructionV2::StoreLocal(ok_slot));
                                self.emit(InstructionV2::Drop);
                                self.emit(InstructionV2::LoadLocal(ok_slot));
                            }
                        }
                        if let (Some(b), Some(tn)) = (body_blk, try_next) {
                            self.end_block(TerminatorV2::Branch {
                                if_true: b,
                                if_false: tn,
                            });
                        }
                        self.current_block = try_next;
                    }
                    self.jump_to(next_blk);
                }

                self.current_block = body_blk;
                self.scopes.push(BTreeMap::new());
                self.local_consts.push(BTreeMap::new());
                if let Some(bv) = bind_var {
                    if let Some((vslot, vty)) = single_val_slot {
                        self.register_local(bv, vslot, vty)?;
                    } else {
                        self.register_local(bv, scrut_slot, scrut_ty.clone())?;
                    }
                }
                let mut case_term = false;
                while self
                    .cursor
                    .peek()
                    .is_some_and(|t| !matches!(t.text, "case" | "default" | "}"))
                {
                    if self.cursor.consume(";") {
                        continue;
                    }
                    case_term = self.parse_statement()?;
                    let _ = self.cursor.consume(";");
                }
                self.scopes.pop();
                self.local_consts.pop();
                all_term &= case_term;
                if let Some(end_blk) = self.current_block.take() {
                    join_ends.push(end_blk);
                }
                self.current_block = next_blk;
            } else if self.cursor.consume("default") {
                self.cursor.expect(":")?;
                has_default = true;
                self.scopes.push(BTreeMap::new());
                self.local_consts.push(BTreeMap::new());
                if let Some(bv) = bind_var {
                    self.register_local(bv, scrut_slot, scrut_ty.clone())?;
                }
                let mut def_term = false;
                while self
                    .cursor
                    .peek()
                    .is_some_and(|t| !matches!(t.text, "case" | "default" | "}"))
                {
                    if self.cursor.consume(";") {
                        continue;
                    }
                    def_term = self.parse_statement()?;
                    let _ = self.cursor.consume(";");
                }
                self.scopes.pop();
                self.local_consts.pop();
                all_term &= def_term;
                if let Some(end_blk) = self.current_block.take() {
                    join_ends.push(end_blk);
                }
            } else {
                return Err(self.cursor.error("expected 'case' or 'default' in switch"));
            }
        }
        if let Some(fall_blk) = self.current_block.take() {
            join_ends.push(fall_blk);
        }
        self.scopes.pop();
        self.local_consts.pop();
        if !join_ends.is_empty() {
            let join = self.new_block();
            for b in join_ends {
                self.blocks[b].terminator = TerminatorV2::Jump { target: join };
            }
            self.current_block = Some(join);
        }
        Ok(has_default && all_term)
    }

    fn parse_type_switch_scrutinee(&mut self) -> Go1Result<Expr> {
        let mut expr = self.parse_primary()?;
        loop {
            if matches!(
                self.cursor.tokens.as_slice(),
                [dot, lp, ty_kw, rp, ..]
                    if dot.text == "." && lp.text == "(" && ty_kw.text == "type" && rp.text == ")"
            ) {
                self.cursor.tokens.next();
                self.cursor.tokens.next();
                self.cursor.tokens.next();
                self.cursor.tokens.next();
                return Ok(expr);
            }
            let before = self.cursor.tokens.len();
            expr = self.parse_postfix_step(expr)?;
            if self.cursor.tokens.len() == before {
                return Err(self.cursor.error("expected '.(type)' in type switch"));
            }
        }
    }
}

// --- parse_unary ---
impl<'a> FnLowerer<'a, '_, '_, '_> {
    fn parse_unary(&mut self, tok: &Token<'_>) -> Go1Result<Expr> {
        let operand = self.parse_operand()?;
        let span = tok.span.start..operand.span.end;
        let op = match tok.text {
            "+" => UnaryOp::Plus,
            "-" => UnaryOp::Neg,
            "!" => UnaryOp::Not,
            "^" => UnaryOp::BitNot,
            _ => unreachable!(),
        };
        if operand.is_poisoned() {
            let (root_fp, recorded) = operand.poison_info();
            if !recorded {
                self.record_suppressed(root_fp.as_deref());
            }
            return Ok(Expr::error_expr(span, root_fp, true));
        }
        if let ExprKind::Const(ref val) = operand.kind {
            let folded = fold_unary(op, val, self.cursor.file, &span)?;
            if let Some(ref ty) = operand.ty {
                validate_const_representable(
                    self.cursor.file,
                    &span,
                    &folded,
                    ty,
                    self.env,
                    "E-TYPE-ASSIGN",
                )?;
            }
            return Ok(Expr {
                span,
                ty: operand.ty,
                multi: Vec::new(),
                kind: ExprKind::Const(folded),
            });
        }
        let ty = operand.concrete_ty();
        let under = self.env.underlying(&ty);
        match op {
            UnaryOp::Not if *under != GoType::Bool => {
                return Err(type_mismatch(
                    self.cursor.file,
                    span,
                    "E-TYPE-OPERATOR",
                    &GoType::Bool,
                    &ty,
                    self.env,
                    "go1/0.2.operator.bool",
                    "type.operator.bool",
                ));
            }
            UnaryOp::BitNot if !under.is_integer() => {
                return Err(go1_error(
                    self.cursor.file,
                    span,
                    "E-TYPE-OPERATOR",
                    "type_check",
                    format!(
                        "bitwise NOT '^' requires integer operand, found {}",
                        self.env.display_name(&ty)
                    ),
                ));
            }
            UnaryOp::Plus | UnaryOp::Neg if !under.is_numeric() => {
                return Err(go1_error(
                    self.cursor.file,
                    span,
                    "E-TYPE-OPERATOR",
                    "type_check",
                    format!(
                        "unary {} requires numeric operand, found {}",
                        tok.text,
                        self.env.display_name(&ty)
                    ),
                ));
            }
            _ => {}
        }
        Ok(Expr {
            span,
            ty: Some(ty),
            multi: Vec::new(),
            kind: ExprKind::Unary {
                op,
                op_span: tok.span.clone(),
                operand: Box::new(operand),
            },
        })
    }

    fn try_parse_stdlib_intrinsic(&mut self, name_tok: &Token<'a>) -> Go1Result<Option<Expr>> {
        let (op, param_tys, results): (StdlibBuiltinOp, Vec<GoType>, Vec<GoType>) =
            match name_tok.text {
                "__utiny_write_stdout" => (
                    StdlibBuiltinOp::WriteStdoutStr,
                    vec![GoType::String],
                    vec![GoType::Int],
                ),
                "__utiny_write_stderr" => (
                    StdlibBuiltinOp::WriteStderrStr,
                    vec![GoType::String],
                    vec![GoType::Int],
                ),
                "__utiny_math_sqrt" => (
                    StdlibBuiltinOp::MathSqrt,
                    vec![GoType::Float64],
                    vec![GoType::Float64],
                ),
                "__utiny_math_floor" => (
                    StdlibBuiltinOp::MathFloor,
                    vec![GoType::Float64],
                    vec![GoType::Float64],
                ),
                "__utiny_math_ceil" => (
                    StdlibBuiltinOp::MathCeil,
                    vec![GoType::Float64],
                    vec![GoType::Float64],
                ),
                "__utiny_math_fabs" => (
                    StdlibBuiltinOp::MathFabs,
                    vec![GoType::Float64],
                    vec![GoType::Float64],
                ),
                "__utiny_math_sin" => (
                    StdlibBuiltinOp::MathSin,
                    vec![GoType::Float64],
                    vec![GoType::Float64],
                ),
                "__utiny_math_cos" => (
                    StdlibBuiltinOp::MathCos,
                    vec![GoType::Float64],
                    vec![GoType::Float64],
                ),
                "__utiny_math_pow" => (
                    StdlibBuiltinOp::MathPow,
                    vec![GoType::Float64, GoType::Float64],
                    vec![GoType::Float64],
                ),
                "__utiny_math_mod" => (
                    StdlibBuiltinOp::MathFmod,
                    vec![GoType::Float64, GoType::Float64],
                    vec![GoType::Float64],
                ),
                "__utiny_fmt_i64" => (
                    StdlibBuiltinOp::FormatI64,
                    vec![GoType::Int],
                    vec![GoType::String],
                ),
                "__utiny_fmt_f64" => (
                    StdlibBuiltinOp::FormatF64,
                    vec![GoType::Float64],
                    vec![GoType::String],
                ),
                "__utiny_parse_i64" => (
                    StdlibBuiltinOp::ParseI64,
                    vec![GoType::String],
                    vec![GoType::Int, GoType::Bool],
                ),
                "__utiny_parse_f64" => (
                    StdlibBuiltinOp::ParseF64,
                    vec![GoType::String],
                    vec![GoType::Float64, GoType::Bool],
                ),
                _ => return Ok(None),
            };
        let (args, end) = self.parse_call_arg_list(&param_tys, &name_tok.span)?;
        let (ty, multi) = match results.as_slice() {
            [] => (Some(GoType::Unit), Vec::new()),
            [single] => (Some(single.clone()), Vec::new()),
            many => (None, many.to_vec()),
        };
        Ok(Some(Expr {
            span: name_tok.span.start..end,
            ty,
            multi,
            kind: ExprKind::StdlibIntrinsic {
                op,
                param_tys,
                args,
            },
        }))
    }
}

// --- register_local_with_escape ---
impl<'a> FnLowerer<'a, '_, '_, '_> {
    fn register_local_with_escape(
        &mut self,
        name: &Token<'a>,
        slot: usize,
        ty: GoType,
        is_heap_cell: bool,
    ) -> Go1Result<()> {
        self.register_local_full(name, slot, ty, is_heap_cell, false, None)
    }

    fn register_local_full(
        &mut self,
        name: &Token<'a>,
        slot: usize,
        ty: GoType,
        is_heap_cell: bool,
        definitely_nil: bool,
        nil_assign_span: Option<Range<usize>>,
    ) -> Go1Result<()> {
        if let Some(facts) = self.facts.as_deref_mut() {
            facts.declare(
                name.text,
                self.cursor.file,
                &name.span,
                EntityKind::LocalV2(self.env.display_name(&ty)),
            );
        }
        self.scopes.last_mut().expect("scope").insert(
            name.text.to_owned(),
            Local::variable(
                slot,
                ty,
                is_heap_cell,
                name.span.clone(),
                definitely_nil,
                nil_assign_span,
            ),
        );
        Ok(())
    }

    fn lookup_local(&self, name: &Token<'_>) -> Go1Result<Local> {
        self.find_local(name.text).ok_or_else(|| {
            go1_error(
                self.cursor.file,
                name.span.clone(),
                "E-GO1-BIND",
                "bind",
                format!("unknown local {:?}", name.text),
            )
        })
    }

    fn find_local(&self, name: &str) -> Option<Local> {
        self.scopes.iter().rev().find_map(|s| s.get(name).cloned())
    }

    fn find_const(&self, name: &str) -> Option<&ConstDef> {
        self.local_consts
            .iter()
            .rev()
            .find_map(|s| s.get(name))
            .or_else(|| self.pkg_consts.get(name))
    }

    fn branch_on(&mut self, cond: &Expr) -> Go1Result<(Option<usize>, Option<usize>)> {
        if self.current_block.is_none() {
            return Ok((None, None));
        }
        self.emit_expr(cond, &GoType::Bool)?;
        let if_true = self.new_block();
        let if_false = self.new_block();
        self.end_block(TerminatorV2::Branch { if_true, if_false });
        Ok((Some(if_true), Some(if_false)))
    }

    fn jump_to(&mut self, target: Option<usize>) {
        if let Some(t) = target {
            self.end_block(TerminatorV2::Jump { target: t });
        }
    }

    fn new_block(&mut self) -> usize {
        let idx = self.blocks.len();
        self.blocks.push(BlockIrV2 {
            instructions: Vec::new(),
            terminator: TerminatorV2::Return { count: 0 },
        });
        idx
    }

    fn end_block(&mut self, term: TerminatorV2) {
        if let Some(idx) = self.current_block.take() {
            self.blocks[idx].terminator = term;
        }
    }

    fn new_local(&mut self, ty: &GoType, span: Range<usize>) -> Go1Result<usize> {
        let slot = self.next_slot;
        utiny_frontend_spi::local_slot_limit(self.cursor.file, span, slot)?;
        self.next_slot += 1;
        let ir_ty = self.env.intern_ir(ty);
        self.emit(InstructionV2::Local(slot, ir_ty));
        Ok(slot)
    }

    fn emit(&mut self, inst: InstructionV2) {
        if self.emit_ir {
            if let Some(idx) = self.current_block {
                self.blocks[idx].instructions.push(inst);
            }
        }
    }

    fn span(&self, range: &Range<usize>) -> SourceSpan {
        SourceSpan {
            file: self.cursor.file.to_owned(),
            start: range.start,
            end: range.end,
        }
    }
}

// --- resolve_generic_func_ref ---
impl<'a> FnLowerer<'a, '_, '_, '_> {
    /// Go 1.27: Generalized function type inference when assigning/converting/sending a generic function to a concrete `func` type.
    fn resolve_generic_func_ref(&mut self, expr: Expr, expected: &GoType) -> Go1Result<Expr> {
        let ExprKind::GenericFuncRef(ref name) = expr.kind else {
            return Ok(expr);
        };
        let GoType::Func { params, results } = self.env.underlying(expected).clone() else {
            return Err(go1_error(
                self.cursor.file,
                expr.span,
                "E-TYPE-GENERIC-INFER",
                "type_check",
                format!(
                    "cannot instantiate generic function {name:?} for non-function target type {}",
                    self.env.display_name(expected)
                ),
            ));
        };
        let tpl = &self.templates.funcs[name.as_str()];
        let tp_names: BTreeSet<&str> = tpl.type_params.iter().map(|p| p.name.as_str()).collect();
        let mut inferred: BTreeMap<String, GoType> = BTreeMap::new();
        for ((_, pty_toks), exp_pty) in tpl.param_specs.iter().zip(&params) {
            unify_type_pattern(pty_toks, exp_pty, &tp_names, &mut inferred);
        }
        for ((_, rty_toks), exp_rty) in tpl.result_specs.iter().zip(&results) {
            unify_type_pattern(rty_toks, exp_rty, &tp_names, &mut inferred);
        }
        let mut type_args = Vec::with_capacity(tpl.type_params.len());
        for tp in &tpl.type_params {
            let Some(ty) = inferred.get(&tp.name).cloned() else {
                return Err(go1_error(
                    self.cursor.file,
                    expr.span,
                    "E-TYPE-GENERIC-INFER",
                    "type_check",
                    format!(
                        "cannot infer type argument {} for generic function {name:?} from target type {}",
                        tp.name,
                        self.env.display_name(expected)
                    ),
                ));
            };
            type_args.push(ty);
        }
        let (fn_idx, inst_params, inst_results) =
            self.instantiate_generic_func_by_args(name, &type_args, expr.span.clone())?;
        let func_ty = GoType::Func {
            params: inst_params,
            results: inst_results,
        };
        self.env.intern_ir(&func_ty);
        Ok(Expr {
            span: expr.span,
            ty: Some(func_ty.clone()),
            multi: Vec::new(),
            kind: ExprKind::FuncValue {
                func_ty,
                function: fn_idx,
            },
        })
    }
}

// --- skip_failed_expr_tail ---
impl<'a> FnLowerer<'a, '_, '_, '_> {
    /// Consumes leftover tokens of an expression whose parsing aborted mid-way
    /// (e.g. inside `S{Y: 1}`) up to, but not consuming, the statement separator `;`
    /// or enclosing block `}`.
    fn skip_failed_expr_tail(&mut self, expr_start: &[Token<'a>]) {
        let consumed = expr_start.len().saturating_sub(self.cursor.tokens.len());
        let mut brace_depth = 0usize;
        let mut paren_depth = 0usize;
        for tok in &expr_start[..consumed] {
            match tok.text {
                "{" => brace_depth += 1,
                "}" => brace_depth = brace_depth.saturating_sub(1),
                "(" => paren_depth += 1,
                ")" => paren_depth = paren_depth.saturating_sub(1),
                _ => {}
            }
        }
        while let Some(tok) = self.cursor.peek() {
            match tok.text {
                "{" => {
                    brace_depth += 1;
                    self.cursor.tokens.next();
                }
                "}" => {
                    if brace_depth == 0 {
                        break;
                    }
                    brace_depth -= 1;
                    self.cursor.tokens.next();
                }
                "(" => {
                    paren_depth += 1;
                    self.cursor.tokens.next();
                }
                ")" => {
                    if paren_depth == 0 && brace_depth == 0 {
                        break;
                    }
                    paren_depth = paren_depth.saturating_sub(1);
                    self.cursor.tokens.next();
                }
                ";" if brace_depth == 0 && paren_depth == 0 => {
                    break;
                }
                _ => {
                    self.cursor.tokens.next();
                }
            }
        }
    }

    fn parse_block(&mut self) -> Go1Result<bool> {
        if !self.block_depth.enter() {
            return Err(self.cursor.error("block nesting exceeds maximum depth"));
        }
        self.scopes.push(BTreeMap::new());
        self.local_consts.push(BTreeMap::new());
        let term = self.parse_block_contents();
        let unused_res = self.pop_scope_checked();
        self.local_consts.pop();
        self.block_depth.leave();
        let term = term?;
        unused_res?;
        Ok(term)
    }

    fn parse_block_contents(&mut self) -> Go1Result<bool> {
        self.cursor.expect("{")?;
        let mut terminates = false;
        let mut terminated_at: Option<Range<usize>> = None;
        let mut warned_unreachable = false;
        while !self.cursor.consume("}") {
            if self.cursor.peek().is_none() {
                if self.in_recovery_mode() {
                    let err = self.cursor.error("expected '}'");
                    self.push_diag(err);
                    break;
                }
                return Err(self.cursor.error("expected '}'"));
            }
            if self.cursor.consume(";") {
                continue;
            }
            if let Some(ref tspan) = terminated_at {
                if !warned_unreachable && self.in_recovery_mode() {
                    warned_unreachable = true;
                    let stmt_span = self
                        .cursor
                        .peek()
                        .map_or(self.cursor.source_len..self.cursor.source_len, |t| {
                            t.span.clone()
                        });
                    let mut w = Diagnostic::warning_with_span(
                        "W-UNREACHABLE-CODE",
                        "type_check",
                        "unreachable statement after terminating control flow",
                        self.span(&stmt_span),
                        "remove the dead statement or adjust control flow",
                    );
                    w.anchor = Some(format!(
                        "fn:{}/unreachable:{}",
                        self.function, stmt_span.start
                    ));
                    w.related.push(
                        RelatedSpan::new(
                            self.cursor.file,
                            tspan.start,
                            tspan.end,
                            "control flow terminates here",
                        )
                        .with_kind("terminator"),
                    );
                    self.push_warning(w);
                }
            }
            let stmt_start_tok = self.cursor.peek().map(|t| (t.text, t.span.clone()));
            let prev_slice = self.cursor.tokens.as_slice();
            match self.parse_statement() {
                Ok(t) => {
                    if t {
                        terminates = true;
                    }
                    if terminated_at.is_none()
                        && (t
                            || matches!(
                                stmt_start_tok.as_ref().map(|(txt, _)| *txt),
                                Some("break" | "continue")
                            ))
                    {
                        terminated_at = stmt_start_tok.map(|(_, sp)| sp);
                    }
                    if self.cursor.consume("}") {
                        break;
                    }
                    if let Err(err) = self.cursor.expect(";") {
                        if self.in_recovery_mode() {
                            self.push_diag(err);
                            if !self.recover_to_stmt_boundary(prev_slice) {
                                break;
                            }
                        } else {
                            return Err(err);
                        }
                    }
                }
                Err(err) => {
                    if self.in_recovery_mode() {
                        self.push_diag(err);
                        if !self.recover_to_stmt_boundary(prev_slice) {
                            break;
                        }
                    } else {
                        return Err(err);
                    }
                }
            }
        }
        Ok(terminates)
    }

    fn parse_statement(&mut self) -> Go1Result<bool> {
        // Labeled statement: `label: stmt` (used for labeled break/continue)
        if matches!(
            self.cursor.tokens.as_slice(),
            [id, colon, ..] if is_identifier(id.text) && colon.text == ":"
        ) {
            let lbl = self.cursor.expect_identifier()?;
            self.cursor.expect(":")?;
            self.pending_label = Some(lbl.text.to_owned());
            let _ = self.cursor.consume(";");
            return self.parse_statement();
        }
        match self.cursor.peek().map(|t| t.text) {
            Some("{") => self.parse_block(),
            Some("if") => self.parse_if(),
            Some("switch") => self.parse_switch(),
            Some("for") => self.parse_for(),
            Some("break" | "continue") => self.parse_loop_control().map(|()| false),
            Some("var") => self.parse_var().map(|()| false),
            Some("const") => self.parse_local_const().map(|()| false),
            Some("return") => self.parse_return().map(|()| true),
            Some("go") => self.parse_go_stmt().map(|()| false),
            Some("defer") => self.parse_defer_stmt().map(|()| false),
            Some("select") => self.parse_select(),
            Some("<-") => {
                let expr = self.parse_expr(1)?;
                let ty = expr.concrete_ty();
                self.emit_expr(&expr, &ty)?;
                if ty != GoType::Unit {
                    self.emit(InstructionV2::Drop);
                }
                Ok(false)
            }
            Some("_") => self.parse_blank_assign().map(|()| false),
            Some("*") => self.parse_deref_assign().map(|()| false),
            Some(name) if is_identifier(name) => self.parse_named_statement().map(|()| false),
            _ => Err(self.cursor.error("expected Go statement")),
        }
    }

    fn parse_local_const(&mut self) -> Go1Result<()> {
        self.cursor.expect("const")?;
        let name = self.cursor.expect_identifier()?;
        let explicit_ty = self.cursor.consume_type(self.env)?;
        self.cursor.expect("=")?;
        let expr = self.parse_expr(1)?;
        let val = match expr.kind {
            ExprKind::Const(v) => v,
            _ => {
                return Err(go1_error(
                    self.cursor.file,
                    expr.span,
                    "E-GO1-CONST",
                    "type_check",
                    "const initializer must be a constant expression",
                ));
            }
        };
        let final_ty = match (explicit_ty, expr.ty) {
            (Some(e), Some(a)) if e != a => {
                return Err(type_mismatch(
                    self.cursor.file,
                    expr.span,
                    "E-TYPE-ASSIGN",
                    &e,
                    &a,
                    self.env,
                    "go1/0.2.assign.exact-type",
                    "type.assign.exact",
                ));
            }
            (Some(e), None) => {
                validate_const_representable(
                    self.cursor.file,
                    &expr.span,
                    &val,
                    &e,
                    self.env,
                    "E-TYPE-ASSIGN",
                )?;
                Some(e)
            }
            (Some(e), Some(_)) => Some(e),
            (None, a) => a,
        };
        self.local_consts.last_mut().expect("scope").insert(
            name.text.to_owned(),
            ConstDef {
                ty: final_ty,
                value: val,
                file: self.cursor.file.to_owned(),
                span: name.span.clone(),
            },
        );
        Ok(())
    }

    fn parse_blank_assign(&mut self) -> Go1Result<()> {
        self.cursor.expect("_")?;
        if self.cursor.consume(",") {
            return self.parse_multi_assign_rest(vec![None]);
        }
        self.cursor.expect("=")?;
        let expr = self.parse_expr(1)?;
        if expr.is_poisoned() {
            return Ok(());
        }
        let ty = self.resolve_expr_type(&expr, None)?;
        self.emit_expr(&expr, &ty)?;
        if ty != GoType::Unit {
            self.emit(InstructionV2::Drop);
        }
        Ok(())
    }
}

// --- store_lvalue ---
impl<'a> FnLowerer<'a, '_, '_, '_> {
    fn store_lvalue(&mut self, lhs: &Expr, rhs: &Expr, root_local: &Local) -> Go1Result<()> {
        if lhs.is_poisoned() || root_local.ty.is_poisoned() {
            let (root_fp, recorded) = if lhs.is_poisoned() {
                lhs.poison_info()
            } else {
                (root_local.poison_root.clone(), false)
            };
            if !recorded {
                self.record_suppressed(root_fp.as_deref());
            }
            return Ok(());
        }
        if rhs.is_poisoned() {
            let (root_fp, recorded) = rhs.poison_info();
            if !recorded {
                self.record_suppressed(root_fp.as_deref());
            }
            return Ok(());
        }
        let leaf_ty = lhs.concrete_ty();
        match self.check_assignable(
            rhs,
            &leaf_ty,
            Some(&root_local.declaration),
            "E-TYPE-ASSIGN",
        ) {
            Ok(()) => {}
            Err(mut err) if self.in_recovery_mode() => {
                self.enrich_assign_diagnostic(&mut err, rhs, &leaf_ty);
                if let Some((lname, _)) = self.find_local_by_slot(root_local.slot) {
                    err.anchor = Some(format!("fn:{}/assign:{lname}", self.function));
                }
                self.push_diag(err);
                return Ok(());
            }
            Err(mut err) => {
                self.enrich_assign_diagnostic(&mut err, rhs, &leaf_ty);
                return Err(err);
            }
        }
        match &lhs.kind {
            ExprKind::Load(_) => {
                self.emit_expr(rhs, &leaf_ty)?;
                self.emit(InstructionV2::StoreLocal(root_local.slot));
                return Ok(());
            }
            ExprKind::LoadCell { slot, ty } => {
                let ptr_ty = GoType::Pointer(Box::new(ty.clone()));
                let ptr_ir = self.env.intern_ir(&ptr_ty);
                self.emit_expr(rhs, &leaf_ty)?;
                let val_slot = self.new_local(&leaf_ty, rhs.span.clone())?;
                self.emit(InstructionV2::StoreLocal(val_slot));
                self.emit(InstructionV2::LoadLocal(*slot));
                self.emit(InstructionV2::LoadLocal(val_slot));
                self.emit(InstructionV2::StorePtrAt {
                    ptr_ty: ptr_ir,
                    volatile: false,
                    atomic: false,
                    source: self.span(&lhs.span),
                });
                return Ok(());
            }
            ExprKind::PtrField { base_ptr, path } => {
                let base_ty = base_ptr.concrete_ty();
                self.emit_expr(base_ptr, &base_ty)?;
                let mut cur_ptr_ty = base_ty;
                for &(sid, fidx) in path {
                    let cur_ir = self.env.intern_ir(&cur_ptr_ty);
                    let fty = self.env.structs[sid].fields[fidx].ty.clone();
                    let next_ptr_ty = GoType::Pointer(Box::new(fty));
                    let next_ir = self.env.intern_ir(&next_ptr_ty);
                    self.emit(InstructionV2::FieldPtr {
                        ptr_ty: cur_ir,
                        field_idx: fidx,
                        out_ptr_ty: next_ir,
                    });
                    cur_ptr_ty = next_ptr_ty;
                }
                let final_ptr_ir = self.env.intern_ir(&cur_ptr_ty);
                let ptr_slot = self.new_local(&cur_ptr_ty, lhs.span.clone())?;
                self.emit(InstructionV2::StoreLocal(ptr_slot));
                self.emit_expr(rhs, &leaf_ty)?;
                let val_slot = self.new_local(&leaf_ty, rhs.span.clone())?;
                self.emit(InstructionV2::StoreLocal(val_slot));
                self.emit(InstructionV2::LoadLocal(ptr_slot));
                self.emit(InstructionV2::LoadLocal(val_slot));
                self.emit(InstructionV2::StorePtrAt {
                    ptr_ty: final_ptr_ir,
                    volatile: false,
                    atomic: false,
                    source: self.span(&lhs.span),
                });
                return Ok(());
            }
            ExprKind::SliceIndex {
                base,
                index,
                slice_ty,
            } => {
                let bty = base.concrete_ty();
                self.emit_expr(base, &bty)?;
                let bunder = self.emit_unwrap_to_underlying(&bty);
                let bslot = self.new_local(&bunder, base.span.clone())?;
                self.emit(InstructionV2::StoreLocal(bslot));
                let idx_ty = index.ty.clone().unwrap_or(GoType::Int);
                self.emit_expr(index, &idx_ty)?;
                let idx_under = self.emit_unwrap_to_underlying(&idx_ty);
                let islot = self.new_local(&idx_under, index.span.clone())?;
                self.emit(InstructionV2::StoreLocal(islot));
                self.emit_expr(rhs, &leaf_ty)?;
                let vslot = self.new_local(&leaf_ty, rhs.span.clone())?;
                self.emit(InstructionV2::StoreLocal(vslot));
                self.emit(InstructionV2::LoadLocal(bslot));
                self.emit(InstructionV2::LoadLocal(islot));
                self.emit(InstructionV2::LoadLocal(vslot));
                let sir = self.env.intern_ir(slice_ty);
                self.emit(InstructionV2::SliceSetAt {
                    slice_ty: sir,
                    source: self.span(&index.span),
                });
                return Ok(());
            }
            ExprKind::Index {
                base,
                index,
                array_ty,
            } if matches!(base.kind, ExprKind::PtrField { .. }) => {
                let ExprKind::PtrField { base_ptr, path } = &base.kind else {
                    unreachable!()
                };
                let bty = base_ptr.concrete_ty();
                self.emit_expr(base_ptr, &bty)?;
                let mut cur_ptr_ty = bty;
                for &(sid, fidx) in path {
                    let fty = self.env.structs[sid].fields[fidx].ty.clone();
                    let next_ptr_ty = GoType::Pointer(Box::new(fty));
                    let cur_ir = self.env.intern_ir(&cur_ptr_ty);
                    let next_ir = self.env.intern_ir(&next_ptr_ty);
                    self.emit(InstructionV2::FieldPtr {
                        ptr_ty: cur_ir,
                        field_idx: fidx,
                        out_ptr_ty: next_ir,
                    });
                    cur_ptr_ty = next_ptr_ty;
                }
                let arr_ptr_slot = self.new_local(&cur_ptr_ty, base.span.clone())?;
                self.emit(InstructionV2::StoreLocal(arr_ptr_slot));
                let idx_ty = index.ty.clone().unwrap_or(GoType::Int);
                self.emit_expr(index, &idx_ty)?;
                self.emit_unwrap_to_underlying(&idx_ty);
                let idx_slot = self.new_local(&idx_ty, index.span.clone())?;
                self.emit(InstructionV2::StoreLocal(idx_slot));
                self.emit_expr(rhs, &leaf_ty)?;
                let val_slot = self.new_local(&leaf_ty, rhs.span.clone())?;
                self.emit(InstructionV2::StoreLocal(val_slot));

                let arr_ptr_ir = self.env.intern_ir(&cur_ptr_ty);
                let arr_ir = self.env.intern_ir(array_ty);
                let sp = self.span(&lhs.span);
                self.emit(InstructionV2::LoadLocal(arr_ptr_slot));
                self.emit(InstructionV2::LoadLocal(arr_ptr_slot));
                self.emit(InstructionV2::LoadPtrAt {
                    ptr_ty: arr_ptr_ir,
                    volatile: false,
                    atomic: false,
                    source: sp.clone(),
                });
                self.emit(InstructionV2::LoadLocal(idx_slot));
                self.emit(InstructionV2::LoadLocal(val_slot));
                self.emit(InstructionV2::SetArrayElemAt {
                    ty: arr_ir,
                    source: self.span(&index.span),
                });
                self.emit(InstructionV2::StorePtrAt {
                    ptr_ty: arr_ptr_ir,
                    volatile: false,
                    atomic: false,
                    source: sp,
                });
                return Ok(());
            }
            ExprKind::MapIndex { base, key, map_ty } => {
                let bty = base.concrete_ty();
                let GoType::Map(kty, _) = self.env.underlying(map_ty).clone() else {
                    unreachable!()
                };
                self.emit_expr(base, &bty)?;
                self.emit_unwrap_to_underlying(&bty);
                self.emit_expr(key, &kty)?;
                self.emit_expr(rhs, &leaf_ty)?;
                let mir = self.env.intern_ir(map_ty);
                self.emit(InstructionV2::MapSetAt {
                    map_ty: mir,
                    source: self.span(&lhs.span),
                });
                return Ok(());
            }
            _ => {}
        }

        self.store_rmw_chain(lhs, rhs, root_local, leaf_ty)
    }
}

// --- rmw_chain ---
impl<'a> FnLowerer<'a, '_, '_, '_> {
    /// Rebuilds a nested field/index assignment by writing each enclosing
    /// aggregate back in reverse order, matching Go value semantics.
    fn store_rmw_chain(
        &mut self,
        lhs: &Expr,
        rhs: &Expr,
        root_local: &Local,
        leaf_ty: GoType,
    ) -> Go1Result<()> {
        let mut steps = Vec::new();
        self.collect_lvalue_steps(lhs, &mut steps)?;
        self.emit_expr(rhs, &leaf_ty)?;
        let val_slot = self.new_local(&leaf_ty, rhs.span.clone())?;
        self.emit(InstructionV2::StoreLocal(val_slot));

        let mut containers: Vec<usize> = Vec::with_capacity(steps.len());
        if root_local.is_heap_cell {
            let ptr_ty = GoType::Pointer(Box::new(root_local.ty.clone()));
            let ptr_ir = self.env.intern_ir(&ptr_ty);
            self.emit(InstructionV2::LoadLocal(root_local.slot));
            self.emit(InstructionV2::LoadPtrAt {
                ptr_ty: ptr_ir,
                volatile: false,
                atomic: false,
                source: self.span(&lhs.span),
            });
        } else {
            self.emit(InstructionV2::LoadLocal(root_local.slot));
        }
        let mut cur_slot = self.new_local(&root_local.ty, lhs.span.clone())?;
        self.emit(InstructionV2::StoreLocal(cur_slot));
        containers.push(cur_slot);

        for step in &steps[..steps.len() - 1] {
            self.emit(InstructionV2::LoadLocal(cur_slot));
            let next_ty = match step {
                GoLvalueStep::Field(sid, fidx) => {
                    let ir_ty = self.env.structs[*sid].ir_id;
                    let fty = self.env.structs[*sid].fields[*fidx].ty.clone();
                    self.emit(InstructionV2::ProjectField {
                        ty: ir_ty,
                        field_idx: *fidx,
                    });
                    fty
                }
                GoLvalueStep::Index(aty, idx_slot, ispan) => {
                    let GoType::Array(elem_ty, _) = aty else {
                        unreachable!()
                    };
                    let arr_ir = self.env.intern_ir(aty);
                    self.emit(InstructionV2::LoadLocal(*idx_slot));
                    self.emit(InstructionV2::IndexArrayAt {
                        ty: arr_ir,
                        source: self.span(ispan),
                    });
                    (**elem_ty).clone()
                }
            };
            cur_slot = self.new_local(&next_ty, lhs.span.clone())?;
            self.emit(InstructionV2::StoreLocal(cur_slot));
            containers.push(cur_slot);
        }

        let mut updated_slot = val_slot;
        for (container_slot, step) in containers.into_iter().zip(steps).rev() {
            let new_ty = match step {
                GoLvalueStep::Field(sid, fidx) => {
                    let ir_ty = self.env.structs[sid].ir_id;
                    self.emit(InstructionV2::LoadLocal(container_slot));
                    self.emit(InstructionV2::LoadLocal(updated_slot));
                    self.emit(InstructionV2::SetField {
                        ty: ir_ty,
                        field_idx: fidx,
                    });
                    GoType::Struct(sid)
                }
                GoLvalueStep::Index(aty, idx_slot, ispan) => {
                    let arr_ir = self.env.intern_ir(&aty);
                    self.emit(InstructionV2::LoadLocal(container_slot));
                    self.emit(InstructionV2::LoadLocal(idx_slot));
                    self.emit(InstructionV2::LoadLocal(updated_slot));
                    self.emit(InstructionV2::SetArrayElemAt {
                        ty: arr_ir,
                        source: self.span(&ispan),
                    });
                    aty
                }
            };
            updated_slot = self.new_local(&new_ty, lhs.span.clone())?;
            self.emit(InstructionV2::StoreLocal(updated_slot));
        }
        if root_local.is_heap_cell {
            let ptr_ty = GoType::Pointer(Box::new(root_local.ty.clone()));
            let ptr_ir = self.env.intern_ir(&ptr_ty);
            self.emit(InstructionV2::LoadLocal(root_local.slot));
            self.emit(InstructionV2::LoadLocal(updated_slot));
            self.emit(InstructionV2::StorePtrAt {
                ptr_ty: ptr_ir,
                volatile: false,
                atomic: false,
                source: self.span(&lhs.span),
            });
        } else {
            self.emit(InstructionV2::LoadLocal(updated_slot));
            self.emit(InstructionV2::StoreLocal(root_local.slot));
        }
        Ok(())
    }
}

// --- validate_const_representable_fn ---
fn validate_const_representable(
    file: &str,
    span: &Range<usize>,
    val: &ConstValue,
    target: &GoType,
    env: &GoTypeEnv,
    code: &str,
) -> Go1Result<()> {
    if target.is_poisoned() {
        return Ok(());
    }
    let (constraint_id, explain_id) = match code {
        "E-TYPE-ARGUMENT" => ("type.argument.exact", "type.argument.exact"),
        "E-TYPE-RETURN" => ("type.return.exact", "type.return.exact"),
        "E-TYPE-CONVERSION" => ("type.conversion.go_explicit", "type.conversion.go_explicit"),
        _ => ("type.assign.exact", "type.assign.exact"),
    };
    let under = env.underlying(target);
    match under {
        GoType::Bool => match val {
            ConstValue::Bool(_) => Ok(()),
            _ => Err(type_mismatch(
                file,
                span.clone(),
                code,
                target,
                &val.default_go_type(),
                env,
                constraint_id,
                explain_id,
            )),
        },
        t if t.is_integer() => {
            if matches!(val, ConstValue::Bool(_)) {
                return Err(type_mismatch(
                    file,
                    span.clone(),
                    code,
                    target,
                    &GoType::Bool,
                    env,
                    constraint_id,
                    explain_id,
                ));
            }
            let (width, signed) = t.int_info().unwrap();
            let Some(big) = val.as_exact_bigint() else {
                return Err(const_overflow(file, span.clone(), target, env));
            };
            if big.to_bits_checked(width.bits(), signed).is_none() {
                return Err(const_overflow(file, span.clone(), target, env));
            }
            Ok(())
        }
        GoType::Float32 => {
            if matches!(val, ConstValue::Bool(_)) {
                return Err(type_mismatch(
                    file,
                    span.clone(),
                    code,
                    target,
                    &GoType::Bool,
                    env,
                    constraint_id,
                    explain_id,
                ));
            }
            let Some(f) = val.as_exact_float() else {
                return Err(const_overflow(file, span.clone(), target, env));
            };
            f.to_f32_bits()
                .map(|_| ())
                .map_err(|_| const_overflow(file, span.clone(), target, env))
        }
        GoType::Float64 => {
            if matches!(val, ConstValue::Bool(_)) {
                return Err(type_mismatch(
                    file,
                    span.clone(),
                    code,
                    target,
                    &GoType::Bool,
                    env,
                    constraint_id,
                    explain_id,
                ));
            }
            let Some(f) = val.as_exact_float() else {
                return Err(const_overflow(file, span.clone(), target, env));
            };
            f.to_f64_bits()
                .map(|_| ())
                .map_err(|_| const_overflow(file, span.clone(), target, env))
        }
        GoType::Complex64 => {
            let Some((re, im)) = val.as_exact_complex() else {
                return Err(type_mismatch(
                    file,
                    span.clone(),
                    code,
                    target,
                    &val.default_go_type(),
                    env,
                    constraint_id,
                    explain_id,
                ));
            };
            re.to_f32_bits()
                .and_then(|_| im.to_f32_bits())
                .map(|_| ())
                .map_err(|_| const_overflow(file, span.clone(), target, env))
        }
        GoType::Complex128 => {
            let Some((re, im)) = val.as_exact_complex() else {
                return Err(type_mismatch(
                    file,
                    span.clone(),
                    code,
                    target,
                    &val.default_go_type(),
                    env,
                    constraint_id,
                    explain_id,
                ));
            };
            re.to_f64_bits()
                .and_then(|_| im.to_f64_bits())
                .map(|_| ())
                .map_err(|_| const_overflow(file, span.clone(), target, env))
        }
        GoType::String => match val {
            ConstValue::Str(_) => Ok(()),
            _ => Err(type_mismatch(
                file,
                span.clone(),
                code,
                target,
                &val.default_go_type(),
                env,
                constraint_id,
                explain_id,
            )),
        },
        GoType::Pointer(_)
        | GoType::Slice(_)
        | GoType::Map(_, _)
        | GoType::Func { .. }
        | GoType::Interface(_)
        | GoType::Chan(_, _) => match val {
            ConstValue::Nil => Ok(()),
            _ => Err(type_mismatch(
                file,
                span.clone(),
                code,
                target,
                &val.default_go_type(),
                env,
                constraint_id,
                explain_id,
            )),
        },
        _ => Err(type_mismatch(
            file,
            span.clone(),
            code,
            target,
            &val.default_go_type(),
            env,
            constraint_id,
            explain_id,
        )),
    }
}

fn fold_unary(
    op: UnaryOp,
    val: &ConstValue,
    file: &str,
    span: &Range<usize>,
) -> Go1Result<ConstValue> {
    match (op, val) {
        (UnaryOp::Plus, ConstValue::Int(v)) => Ok(ConstValue::Int(v.clone())),
        (UnaryOp::Plus, ConstValue::Rune(v)) => Ok(ConstValue::Rune(v.clone())),
        (UnaryOp::Plus, ConstValue::Float(v)) => Ok(ConstValue::Float(v.clone())),
        (UnaryOp::Plus, ConstValue::Complex(r, i)) => Ok(ConstValue::Complex(r.clone(), i.clone())),
        (UnaryOp::Neg, ConstValue::Int(v)) => Ok(ConstValue::Int(v.negated())),
        (UnaryOp::Neg, ConstValue::Rune(v)) => Ok(ConstValue::Rune(v.negated())),
        (UnaryOp::Neg, ConstValue::Float(v)) => Ok(ConstValue::Float(v.negated())),
        (UnaryOp::Neg, ConstValue::Complex(r, i)) => {
            Ok(ConstValue::Complex(r.negated(), i.negated()))
        }
        (UnaryOp::Not, ConstValue::Bool(b)) => Ok(ConstValue::Bool(!b)),
        (UnaryOp::BitNot, ConstValue::Int(v)) => Ok(ConstValue::Int(BigInt::from_i64(-1).sub(v))),
        (UnaryOp::BitNot, ConstValue::Rune(v)) => Ok(ConstValue::Rune(BigInt::from_i64(-1).sub(v))),
        _ => Err(go1_error(
            file,
            span.clone(),
            "E-TYPE-OPERATOR",
            "type_check",
            "invalid unary operator on constant",
        )),
    }
}
