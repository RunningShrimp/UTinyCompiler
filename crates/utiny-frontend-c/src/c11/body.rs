use crate::c11::CStandardMode;
use utiny_frontend_kit::DepthGuard;

use super::{
    C11Result, C11Type, C11TypeEnv, FunctionDecl, GlobalVarDecl, Signature, Token, TokenKind,
    c11_error, c11_types_compatible, consume_declaration_attribute, is_declaration_attribute_start,
    is_type_specifier_start, parse_array_suffixes, parse_c11_float_literal, parse_c11_int_literal,
    parse_c23_attributes, parse_const_i128, parse_declarator, parse_pointer_stars,
    parse_static_assert_decl, parse_type_specifier_with_quals,
};
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use utiny_base::diagnostic::{Diagnostic, RelatedSpan, SourceSpan, find_similar_name};
use utiny_base::diagnostic_bag::DiagnosticBag;
use utiny_frontend_spi::facts::{AnalysisFacts, EntityKind};
use utiny_ir::v2::inst::{
    AsmOperandV2, BlockIrV2, CastMode, CompareOpV2, ComplexOp, FloatOp, FunctionIrV2,
    InstructionV2, IntOp, OverflowMode, TerminatorV2,
};
use utiny_ir::v2::types::Qualifiers;

// --- check_null_pointer_deref ---
impl<'a> BodyLowerer<'a, '_, '_> {
    fn check_null_pointer_deref(
        &mut self,
        ptr_expr: &Expr,
        deref_span: &Range<usize>,
    ) -> C11Result<()> {
        let mut null_decl: Option<Range<usize>> = None;
        let is_obvious_null = match ptr_expr {
            Expr::Null(_) => true,
            Expr::Cast(_, inner, _) if inner.const_int_value(self.env) == Some(0) => true,
            Expr::Var(name, _) => {
                if let Some(loc) = self.find_local(name) {
                    if loc.definitely_null && !loc.ty.is_poisoned() {
                        null_decl = loc
                            .null_assign_span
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
            other => other.const_int_value(self.env) == Some(0),
        };
        if is_obvious_null {
            let mut err = c11_error(
                self.file,
                deref_span.clone(),
                "E-CHECK-NULL-DEREF",
                "type_check",
                "dereference of null pointer",
            );
            err.anchor = Some(format!(
                "fn:{}/null_deref:{}",
                self.function, deref_span.start
            ));
            if let Some(sp) = null_decl {
                err.related.push(
                    RelatedSpan::new(
                        self.file,
                        sp.start,
                        sp.end,
                        "pointer initialized to null here",
                    )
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

    fn check_escaping_local_return(&mut self, expr: &Expr) -> C11Result<()> {
        if !matches!(self.return_type, C11Type::Pointer { .. }) {
            return Ok(());
        }
        let escaped_var: Option<(&str, Range<usize>)> = match expr {
            Expr::AddrOf(inner, _) => match inner.as_ref() {
                Expr::Var(name, _) => self
                    .find_local(name)
                    .filter(|l| !l.is_static_or_global && !l.is_param && !l.ty.is_poisoned())
                    .map(|l| (name.as_str(), l.declaration)),
                Expr::Field(base, _, _) | Expr::Index(base, _, _) => {
                    if let Expr::Var(name, _) = base.as_ref() {
                        self.find_local(name)
                            .filter(|l| {
                                !l.is_static_or_global && !l.is_param && !l.ty.is_poisoned()
                            })
                            .map(|l| (name.as_str(), l.declaration))
                    } else {
                        None
                    }
                }
                _ => None,
            },
            Expr::Var(name, _) => self
                .find_local(name)
                .filter(|l| {
                    !l.is_static_or_global
                        && !l.is_param
                        && matches!(l.ty, C11Type::Array(..) | C11Type::Vla(_))
                })
                .map(|l| (name.as_str(), l.declaration)),
            _ => None,
        };
        if let Some((name, decl_span)) = escaped_var {
            let mut err = c11_error(
                self.file,
                expr.span(),
                "E-CHECK-ESCAPING-LOCAL",
                "type_check",
                format!("returning address of local variable `{name}`"),
            );
            err.anchor = Some(format!("fn:{}/escape:{name}", self.function));
            err.related.push(
                RelatedSpan::new(
                    self.file,
                    decl_span.start,
                    decl_span.end,
                    format!("local variable `{name}` declared here"),
                )
                .with_kind("declaration"),
            );
            *err.help = vec![
                "return by value, allocate on the heap, or declare the variable `static`"
                    .to_owned(),
            ];
            if self.in_recovery_mode() {
                self.push_diag(err);
                return Ok(());
            }
            return Err(err);
        }
        Ok(())
    }

    fn record_suppressed_once(&mut self) {
        if !self.cascade_recorded_in_expr {
            self.cascade_recorded_in_expr = true;
            let root = self.last_poison_root.clone();
            if let Some(bag) = self.bag.as_deref_mut() {
                bag.record_suppressed_cascade(root.as_deref());
            }
        }
    }

    fn poison_local_symbol(&mut self, name: &str, fp: &str) {
        if let Some(bag) = self.bag.as_deref_mut() {
            bag.poison_symbol(format!("local:{name}"), fp.to_owned());
        }
    }

    fn bind_poisoned_local(&mut self, name: String, span: Range<usize>, root_fp: Option<String>) {
        let slot = self.next_slot;
        self.next_slot += 1;
        let mut loc = Local::new(
            slot,
            C11Type::Error,
            Qualifiers::default(),
            false,
            false,
            false,
            span,
            InitState::Initialized,
        );
        loc.poison_root = root_fp;
        self.scopes.last_mut().expect("scope").insert(name, loc);
    }

    fn recover_to_stmt_boundary(&mut self, prev_idx: usize) -> bool {
        if self.recovery_steps == 0 {
            return false;
        }
        self.recovery_steps -= 1;
        let mut brace_depth = 0usize;
        while let Some(tok) = self.tokens.get(self.index) {
            match &tok.kind {
                TokenKind::Symbol(s) if s == "{" => {
                    brace_depth += 1;
                    self.index += 1;
                }
                TokenKind::Symbol(s) if s == "}" => {
                    if brace_depth == 0 {
                        break;
                    }
                    brace_depth -= 1;
                    self.index += 1;
                }
                TokenKind::Symbol(s) if s == ";" && brace_depth == 0 => {
                    self.index += 1;
                    break;
                }
                _ => {
                    self.index += 1;
                }
            }
        }
        // STRICT MONOTONIC PROGRESS REDLINE
        if self.index <= prev_idx {
            self.index = (prev_idx + 1).min(self.tokens.len());
        }
        self.index < self.tokens.len()
    }

    fn peek(&self) -> Option<&'a Token> {
        self.tokens.get(self.index)
    }

    fn current_span(&self) -> Range<usize> {
        self.peek()
            .map(|t| t.span.clone())
            .unwrap_or(self.source_len..self.source_len)
    }

    fn peek_sym(&self, sym: &str) -> bool {
        matches!(self.peek(), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == sym)
    }

    fn consume_sym(&mut self, sym: &str) -> bool {
        if self.peek_sym(sym) {
            self.index += 1;
            true
        } else {
            false
        }
    }

    fn expect_sym(&mut self, sym: &str) -> C11Result<Range<usize>> {
        if let Some(Token {
            kind: TokenKind::Symbol(s),
            span,
        }) = self.peek()
        {
            if s == sym {
                self.index += 1;
                return Ok(span.clone());
            }
        }
        Err(c11_error(
            self.file,
            self.current_span(),
            "E-C11-SYNTAX",
            "parse",
            format!("expected symbol {sym}"),
        ))
    }

    fn peek_kw(&self, kw: &str) -> bool {
        matches!(self.peek(), Some(Token { kind: TokenKind::Keyword(k), .. }) if k == kw)
    }

    fn consume_kw(&mut self, kw: &str) -> bool {
        if self.peek_kw(kw) {
            self.index += 1;
            true
        } else {
            false
        }
    }

    fn expect_kw(&mut self, kw: &str) -> C11Result<()> {
        if self.consume_kw(kw) {
            Ok(())
        } else {
            Err(c11_error(
                self.file,
                self.current_span(),
                "E-C11-SYNTAX",
                "parse",
                format!("expected keyword {kw}"),
            ))
        }
    }

    fn expect_ident(&mut self) -> C11Result<(String, Range<usize>)> {
        if let Some(Token {
            kind: TokenKind::Ident(name),
            span,
        }) = self.peek()
        {
            self.index += 1;
            return Ok((name.clone(), span.clone()));
        }
        Err(c11_error(
            self.file,
            self.current_span(),
            "E-C11-SYNTAX",
            "parse",
            "expected identifier",
        ))
    }
}

// --- check_unused_scope ---
impl<'a> BodyLowerer<'a, '_, '_> {
    fn check_unused_scope(&mut self, scope: &BTreeMap<String, Local>) {
        if !self.in_recovery_mode() {
            return;
        }
        for (name, loc) in scope {
            if loc.is_static_or_global
                || loc.ty.is_poisoned()
                || loc.suppressed_unused
                || name.starts_with('_')
            {
                continue;
            }
            if loc.read_count == 0 {
                if loc.is_param {
                    let mut w = Diagnostic::warning_with_span(
                        "W-UNUSED-PARAM",
                        "type_check",
                        format!("unused parameter `{name}`"),
                        self.span(&loc.declaration),
                        format!(
                            "prefix with an underscore `_{name}` or suppress with `(void){name};`"
                        ),
                    );
                    w.anchor = Some(format!("fn:{}/unused_param:{name}", self.function));
                    self.push_warning(w);
                } else if loc.write_count > 0 {
                    let span = loc
                        .last_write_span
                        .clone()
                        .unwrap_or_else(|| loc.declaration.clone());
                    let mut w = Diagnostic::warning_with_span(
                        "W-WRITE-ONLY-LOCAL",
                        "type_check",
                        format!("value assigned to `{name}` is never read"),
                        self.span(&span),
                        format!("read `{name}` or remove the unused assignment"),
                    );
                    w.anchor = Some(format!("fn:{}/write_only:{name}", self.function));
                    w.related.push(
                        RelatedSpan::new(
                            self.file,
                            loc.declaration.start,
                            loc.declaration.end,
                            format!("variable `{name}` declared here"),
                        )
                        .with_kind("declaration"),
                    );
                    self.push_warning(w);
                } else {
                    let mut w = Diagnostic::warning_with_span(
                        "W-UNUSED-LOCAL",
                        "type_check",
                        format!("unused variable `{name}`"),
                        self.span(&loc.declaration),
                        format!(
                            "remove `{name}`, prefix with `_{name}`, or suppress with `(void){name};`"
                        ),
                    );
                    w.anchor = Some(format!("fn:{}/unused_local:{name}", self.function));
                    self.push_warning(w);
                }
            }
        }
    }

    fn find_local_mut(&mut self, name: &str) -> Option<&mut Local> {
        self.scopes.iter_mut().rev().find_map(|s| s.get_mut(name))
    }

    fn snapshot_inits(&self) -> Vec<BTreeMap<String, (InitState, bool)>> {
        self.scopes
            .iter()
            .map(|sc| {
                sc.iter()
                    .map(|(k, v)| (k.clone(), (v.init, v.definitely_null)))
                    .collect()
            })
            .collect()
    }

    fn restore_inits(&mut self, snap: &[BTreeMap<String, (InitState, bool)>]) {
        for (sc, saved) in self.scopes.iter_mut().zip(snap.iter()) {
            for (k, (init, dnull)) in saved {
                if let Some(loc) = sc.get_mut(k) {
                    loc.init = *init;
                    loc.definitely_null = *dnull;
                }
            }
        }
    }

    fn merge_branch_inits(
        &mut self,
        then_snap: &[BTreeMap<String, (InitState, bool)>],
        else_snap: &[BTreeMap<String, (InitState, bool)>],
        then_term: bool,
        else_term: bool,
        branch_span: &Range<usize>,
    ) {
        for (idx, sc) in self.scopes.iter_mut().enumerate() {
            let Some(ts) = then_snap.get(idx) else {
                continue;
            };
            let Some(es) = else_snap.get(idx) else {
                continue;
            };
            for (k, loc) in sc.iter_mut() {
                let (ti, tn) = ts
                    .get(k)
                    .copied()
                    .unwrap_or((loc.init, loc.definitely_null));
                let (ei, en) = es
                    .get(k)
                    .copied()
                    .unwrap_or((loc.init, loc.definitely_null));
                loc.init = match (then_term, else_term) {
                    (true, true) => InitState::Initialized,
                    (true, false) => ei,
                    (false, true) => ti,
                    (false, false) => match (ti, ei) {
                        (InitState::Initialized, InitState::Initialized) => InitState::Initialized,
                        (InitState::Uninitialized, InitState::Uninitialized) => {
                            InitState::Uninitialized
                        }
                        _ => {
                            loc.uninit_branch_span = Some(branch_span.clone());
                            InitState::MaybeInit
                        }
                    },
                };
                loc.definitely_null = match (then_term, else_term) {
                    (true, true) => false,
                    (true, false) => en,
                    (false, true) => tn,
                    (false, false) => tn && en,
                };
            }
        }
    }

    fn attach_ident_typo_help(&self, name: &str, err: &mut Diagnostic) {
        let mut local_cands: Vec<(String, Range<usize>)> = Vec::new();
        for sc in self.scopes.iter().rev() {
            for (k, loc) in sc {
                if !loc.ty.is_poisoned() && !local_cands.iter().any(|(n, _)| n == k) {
                    local_cands.push((k.clone(), loc.declaration.clone()));
                }
            }
        }
        if let Some(best) = find_similar_name(name, local_cands.iter().map(|(n, _)| n.as_str())) {
            *err.help = vec![format!(
                "a local variable with a similar name exists: `{best}`"
            )];
            if let Some((_, decl)) = local_cands.iter().find(|(n, _)| n == best) {
                err.related.push(
                    RelatedSpan::new(
                        self.file,
                        decl.start,
                        decl.end,
                        format!("similarly named variable `{best}` declared here"),
                    )
                    .with_kind("declaration"),
                );
            }
            return;
        }
        if let Some(best) = find_similar_name(name, self.visible.keys().map(String::as_str)) {
            *err.help = vec![format!("a function with a similar name exists: `{best}`")];
            if let Some(sp) = self.symbols.spans.get(best) {
                err.related.push(
                    RelatedSpan::new(
                        &sp.file,
                        sp.start,
                        sp.end,
                        format!("similarly named function `{best}` declared here"),
                    )
                    .with_kind("declaration"),
                );
            }
        }
    }

    fn check_implicit_narrowing(
        &mut self,
        expr: &Expr,
        from: &C11Type,
        to: &C11Type,
        target_decl_span: Option<&Range<usize>>,
    ) {
        if !self.in_recovery_mode() || from.is_poisoned() || to.is_poisoned() {
            return;
        }
        if matches!(expr, Expr::Cast(..)) {
            return;
        }
        if from.is_real_float() && to.is_integer() && *to != C11Type::Bool {
            let from_s = self.env.display_name(from);
            let to_s = self.env.display_name(to);
            let mut w = Diagnostic::warning_with_span(
                "W-C11-IMPLICIT-NARROWING",
                "type_check",
                format!(
                    "implicit conversion from `{from_s}` to `{to_s}` loses fractional precision"
                ),
                self.span(&expr.span()),
                format!("add an explicit cast `({to_s})` if truncation is intended"),
            );
            w.expected = Some(Box::new(to_s.into()));
            w.actual = Some(Box::new(from_s.into()));
            if let Some(sp) = target_decl_span {
                w.related.push(
                    RelatedSpan::new(self.file, sp.start, sp.end, "target type declared here")
                        .with_kind("declaration"),
                );
            }
            self.push_warning(w);
            return;
        }
        if let (Some((fw, _)), Some((tw, tsigned))) =
            (from.int_info(self.env), to.int_info(self.env))
        {
            if *to == C11Type::Bool || *from == C11Type::Bool {
                return;
            }
            if fw.bits() > tw.bits() {
                if let Some(cv) = expr.const_int_value(self.env) {
                    let (min, max) = int_width_bounds(tw.bits(), tsigned);
                    if cv >= min && cv <= max {
                        return;
                    }
                }
                let from_s = self.env.display_name(from);
                let to_s = self.env.display_name(to);
                let mut w = Diagnostic::warning_with_span(
                    "W-C11-IMPLICIT-NARROWING",
                    "type_check",
                    format!(
                        "implicit narrowing conversion from `{from_s}` to `{to_s}` may truncate value"
                    ),
                    self.span(&expr.span()),
                    format!("add an explicit cast `({to_s})` if narrowing is intended"),
                );
                w.expected = Some(Box::new(to_s.into()));
                w.actual = Some(Box::new(from_s.into()));
                if let Some(sp) = target_decl_span {
                    w.related.push(
                        RelatedSpan::new(self.file, sp.start, sp.end, "target type declared here")
                            .with_kind("declaration"),
                    );
                }
                self.push_warning(w);
            }
        }
    }
}

// --- emit_implicit_arithmetic_convert ---
impl<'a> BodyLowerer<'a, '_, '_> {
    /// Emits the C11 arithmetic conversion between two arithmetic types,
    /// including the enum wrapper the frontend puts around an enum's
    /// underlying integer type.
    fn emit_implicit_arithmetic_convert(
        &mut self,
        from: &C11Type,
        to: &C11Type,
        span: &Range<usize>,
    ) -> C11Result<()> {
        let from_unwrapped = if matches!(from, C11Type::Enum(_)) {
            let under = self.env.unwrap_enum(from).clone();
            self.emit_unwrap_enum(from, &under);
            under
        } else {
            from.clone()
        };
        let (to_unwrapped, wrap_enum_back) = if matches!(to, C11Type::Enum(_)) {
            (self.env.unwrap_enum(to).clone(), Some(to.clone()))
        } else {
            (to.clone(), None)
        };

        let from_ir = self.env.intern_ir(&from_unwrapped);
        let to_ir = self.env.intern_ir(&to_unwrapped);
        if from_ir != to_ir {
            let src = self.span(span);
            let i32_id = self.env.table.i32_id();
            if to_unwrapped == C11Type::Bool {
                self.emit(InstructionV2::CastAt {
                    from: from_ir,
                    to: to_ir,
                    mode: CastMode::ScalarToBool,
                    source: src,
                });
            } else if from_unwrapped == C11Type::Bool {
                if to_unwrapped.is_integer() {
                    self.emit(InstructionV2::CastAt {
                        from: from_ir,
                        to: to_ir,
                        mode: CastMode::BoolToInt,
                        source: src,
                    });
                } else if to_unwrapped.is_real_float() {
                    self.emit(InstructionV2::CastAt {
                        from: from_ir,
                        to: i32_id,
                        mode: CastMode::BoolToInt,
                        source: src.clone(),
                    });
                    self.emit(InstructionV2::CastAt {
                        from: i32_id,
                        to: to_ir,
                        mode: CastMode::IntToFloat,
                        source: src,
                    });
                } else {
                    let f_id = self
                        .env
                        .table
                        .float_id(to_unwrapped.float_width().expect("complex"));
                    self.emit(InstructionV2::CastAt {
                        from: from_ir,
                        to: i32_id,
                        mode: CastMode::BoolToInt,
                        source: src.clone(),
                    });
                    self.emit(InstructionV2::CastAt {
                        from: i32_id,
                        to: f_id,
                        mode: CastMode::IntToFloat,
                        source: src.clone(),
                    });
                    self.emit(InstructionV2::CastAt {
                        from: f_id,
                        to: to_ir,
                        mode: CastMode::FloatToComplex,
                        source: src,
                    });
                }
            } else if from_unwrapped.is_integer() && to_unwrapped.is_integer() {
                self.emit(InstructionV2::CastAt {
                    from: from_ir,
                    to: to_ir,
                    mode: CastMode::IntToInt,
                    source: src,
                });
            } else if from_unwrapped.is_integer() && to_unwrapped.is_real_float() {
                self.emit(InstructionV2::CastAt {
                    from: from_ir,
                    to: to_ir,
                    mode: CastMode::IntToFloat,
                    source: src,
                });
            } else if from_unwrapped.is_integer() && to_unwrapped.is_complex() {
                let f_id = self
                    .env
                    .table
                    .float_id(to_unwrapped.float_width().expect("complex"));
                self.emit(InstructionV2::CastAt {
                    from: from_ir,
                    to: f_id,
                    mode: CastMode::IntToFloat,
                    source: src.clone(),
                });
                self.emit(InstructionV2::CastAt {
                    from: f_id,
                    to: to_ir,
                    mode: CastMode::FloatToComplex,
                    source: src,
                });
            } else if from_unwrapped.is_real_float() && to_unwrapped.is_integer() {
                self.emit(InstructionV2::CastAt {
                    from: from_ir,
                    to: to_ir,
                    mode: CastMode::FloatToIntC11,
                    source: src,
                });
            } else if from_unwrapped.is_real_float() && to_unwrapped.is_real_float() {
                self.emit(InstructionV2::CastAt {
                    from: from_ir,
                    to: to_ir,
                    mode: CastMode::FloatToFloat,
                    source: src,
                });
            } else if from_unwrapped.is_real_float() && to_unwrapped.is_complex() {
                self.emit(InstructionV2::CastAt {
                    from: from_ir,
                    to: to_ir,
                    mode: CastMode::FloatToComplex,
                    source: src,
                });
            } else if from_unwrapped.is_complex() && to_unwrapped.is_complex() {
                self.emit(InstructionV2::CastAt {
                    from: from_ir,
                    to: to_ir,
                    mode: CastMode::ComplexToComplex,
                    source: src,
                });
            } else if from_unwrapped.is_complex() && to_unwrapped.is_real_float() {
                let elem_ty = self
                    .env
                    .table
                    .float_id(from_unwrapped.float_width().expect("complex"));
                self.emit(InstructionV2::ComplexOpAt {
                    ty: from_ir,
                    op: ComplexOp::Real,
                    source: src.clone(),
                });
                if elem_ty != to_ir {
                    self.emit(InstructionV2::CastAt {
                        from: elem_ty,
                        to: to_ir,
                        mode: CastMode::FloatToFloat,
                        source: src,
                    });
                }
            } else if from_unwrapped.is_complex() && to_unwrapped.is_integer() {
                let elem_ty = self
                    .env
                    .table
                    .float_id(from_unwrapped.float_width().expect("complex"));
                self.emit(InstructionV2::ComplexOpAt {
                    ty: from_ir,
                    op: ComplexOp::Real,
                    source: src.clone(),
                });
                self.emit(InstructionV2::CastAt {
                    from: elem_ty,
                    to: to_ir,
                    mode: CastMode::FloatToIntC11,
                    source: src,
                });
            }
        }
        if let Some((bits, signed)) = to_unwrapped.bitint_width() {
            self.emit_bitint_mask(bits, signed, span);
        }
        if let Some(enum_target) = wrap_enum_back {
            let enum_ir = self.env.intern_ir(&enum_target);
            self.emit(InstructionV2::WrapNamed {
                from: to_ir,
                to: enum_ir,
            });
        }
        Ok(())
    }
}

// --- emit_implicit_convert ---
impl<'a> BodyLowerer<'a, '_, '_> {
    /// Emits the conversion C11 applies when a context expects `to` and the
    /// operand has type `from` (6.3.1.3, 6.3.1.4, 6.3.2.3).
    ///
    /// The conversion is chosen by the shape of the operand: pointer-shaped
    /// pairs go to `emit_implicit_pointer_convert`, arithmetic pairs are
    /// unwrapped from their enum representation and cast by
    /// `emit_implicit_arithmetic_convert`.
    fn emit_implicit_convert(
        &mut self,
        from: &C11Type,
        to: &C11Type,
        span: &Range<usize>,
    ) -> C11Result<()> {
        if from.is_poisoned() || to.is_poisoned() {
            self.record_suppressed_once();
            return Ok(());
        }
        if c11_types_compatible(from, to, self.env) {
            return Ok(());
        }
        if self.emit_implicit_pointer_convert(from, to, span)? {
            return Ok(());
        }
        if !from.is_arithmetic() || !to.is_arithmetic() {
            let exp_s = self.env.display_name(to);
            let act_s = self.env.display_name(from);
            let mut err = c11_error(
                self.file,
                span.clone(),
                "E-TYPE-ASSIGN",
                "type_check",
                format!("incompatible types: cannot convert {act_s} to {exp_s}"),
            );
            err.expected = Some(Box::new(exp_s.into()));
            err.actual = Some(Box::new(act_s.into()));
            err.constraint_id = Some("type.assign.c11".to_owned());
            return Err(err);
        }
        self.emit_implicit_arithmetic_convert(from, to, span)
    }
}

// --- emit_implicit_pointer_convert ---
impl<'a> BodyLowerer<'a, '_, '_> {
    /// Emits the pointer-shaped half of `emit_implicit_convert`.
    ///
    /// Returns `Ok(true)` when the pair was handled here and `Ok(false)`
    /// when the pair is not pointer-shaped and the arithmetic path has to
    /// decide. `nullptr_t`, `void *` and variable-length-array conversions
    /// are C11's implicit conversions to and from the null pointer.
    fn emit_implicit_pointer_convert(
        &mut self,
        from: &C11Type,
        to: &C11Type,
        span: &Range<usize>,
    ) -> C11Result<bool> {
        if *from == C11Type::Nullptr {
            match to {
                C11Type::Nullptr => return Ok(true),
                C11Type::Pointer { .. } | C11Type::FuncPtr { .. } => {
                    self.emit(InstructionV2::Drop);
                    let tir = self.env.intern_ir(to);
                    self.emit(InstructionV2::ConstNull(tir));
                    return Ok(true);
                }
                C11Type::Bool => {
                    self.emit(InstructionV2::Drop);
                    self.emit(InstructionV2::ConstBool(false));
                    return Ok(true);
                }
                _ => {
                    let exp_s = self.env.display_name(to);
                    return Err(c11_error(
                        self.file,
                        span.clone(),
                        "E-TYPE-ASSIGN",
                        "type_check",
                        format!("cannot implicitly convert `nullptr_t` to `{exp_s}`"),
                    ));
                }
            }
        }
        if matches!(from, C11Type::Pointer { target, .. } if **target == C11Type::Void) {
            if matches!(to, C11Type::Pointer { .. }) {
                self.emit_pointer_cast(from, to, span);
                return Ok(true);
            }
            if matches!(to, C11Type::FuncPtr { .. }) {
                self.emit(InstructionV2::Drop);
                let tir = self.env.intern_ir(to);
                self.emit(InstructionV2::ConstNull(tir));
                return Ok(true);
            }
        }
        // C11 6.3.2.1p3: a function designator (function name) decays to a
        // pointer to the function in every context except sizeof and &.
        // Assignments to `F *` fields/variables expect the decayed pointer.
        if let (
            C11Type::FuncPtr {
                params: p1,
                return_type: r1,
            },
            C11Type::Pointer { target: t2, .. },
        ) = (from, to)
        {
            if let C11Type::FuncPtr {
                params: p2,
                return_type: r2,
            } = &**t2
            {
                if c11_types_compatible(r1, r2, self.env)
                    && p1.len() == p2.len()
                    && p1
                        .iter()
                        .zip(p2.iter())
                        .all(|(x, y)| c11_types_compatible(x, y, self.env))
                {
                    // The stack value is a `Func`-shaped reference (ConstFunc
                    // requires a Func TypeId); the target slot wants the
                    // decayed `F *` view, so emit the retype cast.
                    self.emit_pointer_cast(from, to, span);
                    return Ok(true);
                }
            }
        }
        if let (
            C11Type::Array(elem, _),
            C11Type::Pointer {
                target: t2,
                quals: _,
            },
        ) = (from, to)
        {
            // C11 6.3.2.1: array lvalue decays to a pointer to its first
            // element, then converts to the target pointer type.
            if **t2 == C11Type::Void || c11_types_compatible(elem, t2, self.env) {
                self.emit_pointer_cast(from, to, span);
                return Ok(true);
            }
        }
        if let (
            C11Type::Vla(elem),
            C11Type::Pointer {
                target: t2,
                quals: _,
            },
        ) = (from, to)
        {
            if **t2 == C11Type::Void || c11_types_compatible(elem, t2, self.env) {
                let elem_ptr = C11Type::Pointer {
                    target: elem.clone(),
                    quals: Qualifiers::default(),
                };
                self.emit_pointer_cast(&elem_ptr, to, span);
                return Ok(true);
            }
        }
        if let (
            C11Type::Pointer {
                target: t1,
                quals: q1,
            },
            C11Type::Pointer {
                target: t2,
                quals: q2,
            },
        ) = (from, to)
        {
            if q1.is_const && !q2.is_const {
                return Err(c11_error(
                    self.file,
                    span.clone(),
                    "E-TYPE-QUALIFIER-DISCARD",
                    "type_check",
                    "implicit conversion discards 'const' qualifier from pointer target",
                ));
            }
            // C11 6.5.16.1p1: the pointed-to type of the left operand has
            // all the qualifiers of the right one, so adding a top-level
            // qualifier (`char *` -> `const char *`) is a valid implicit
            // conversion. Only the immediate pointed-to type may gain the
            // qualifier: `char **` -> `const char **` stays rejected,
            // matching common C implementations.
            let qualifier_add = q2.is_const && !q1.is_const;
            if **t2 == C11Type::Void
                || **t1 == C11Type::Void
                || c11_types_compatible(t1, t2, self.env)
                || (qualifier_add && {
                    let mut t2_unqualified = (**t2).clone();
                    if let C11Type::Pointer { quals, .. } = &mut t2_unqualified {
                        *quals = Qualifiers::default();
                    }
                    c11_types_compatible(t1, &t2_unqualified, self.env)
                })
            {
                self.emit_pointer_cast(from, to, span);
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Emits a `PtrToPtr` cast when the two interned pointer types differ.
    fn emit_pointer_cast(&mut self, from: &C11Type, to: &C11Type, span: &Range<usize>) {
        let fir = self.env.intern_ir(from);
        let tir = self.env.intern_ir(to);
        if fir != tir {
            self.emit(InstructionV2::CastAt {
                from: fir,
                to: tir,
                mode: CastMode::PtrToPtr,
                source: self.span(span),
            });
        }
    }
}

// --- emit_unary_arith ---
impl<'a> BodyLowerer<'a, '_, '_> {
    fn emit_unary_arith(
        &mut self,
        ty: &C11Type,
        iop: IntOp,
        fop: FloatOp,
        cop: ComplexOp,
        span: &Range<usize>,
    ) {
        let ir_ty = self.env.intern_ir(ty);
        if ty.is_complex() {
            self.emit(InstructionV2::ComplexOpAt {
                ty: ir_ty,
                op: cop,
                source: self.span(span),
            });
        } else if ty.is_real_float() {
            self.emit(InstructionV2::FloatOpAt {
                ty: ir_ty,
                op: fop,
                source: self.span(span),
            });
        } else {
            let ovf = self.int_overflow(ty);
            self.emit(InstructionV2::IntOpAt {
                ty: ir_ty,
                op: iop,
                overflow: ovf,
                source: self.span(span),
            });
        }
    }

    fn emit_bitint_mask(&mut self, bits: u8, signed: bool, span: &Range<usize>) {
        if bits >= 64 {
            return;
        }
        let src = self.span(span);
        if signed {
            let i64_id = self.env.table.i64_id();
            let shift = 64u64 - u64::from(bits);
            self.emit(InstructionV2::ConstInt {
                ty: i64_id,
                bits: shift,
            });
            self.emit(InstructionV2::IntOpAt {
                ty: i64_id,
                op: IntOp::Shl,
                overflow: OverflowMode::Wrapping,
                source: src.clone(),
            });
            self.emit(InstructionV2::ConstInt {
                ty: i64_id,
                bits: shift,
            });
            self.emit(InstructionV2::IntOpAt {
                ty: i64_id,
                op: IntOp::Shr,
                overflow: OverflowMode::Wrapping,
                source: src,
            });
        } else {
            let u64_id = self.env.table.u64_id();
            let mask = (1u64 << bits) - 1;
            self.emit(InstructionV2::ConstInt {
                ty: u64_id,
                bits: mask,
            });
            self.emit(InstructionV2::IntOpAt {
                ty: u64_id,
                op: IntOp::BitAnd,
                overflow: OverflowMode::UnsignedWrap,
                source: src,
            });
        }
    }

    fn int_overflow(&self, ty: &C11Type) -> OverflowMode {
        if matches!(ty, C11Type::BitInt { .. }) {
            return OverflowMode::Wrapping;
        }
        if ty.int_info(self.env).is_some_and(|(_, signed)| signed) {
            OverflowMode::Checked
        } else {
            OverflowMode::UnsignedWrap
        }
    }

    fn lookup_local(&self, name: &str, span: &Range<usize>) -> C11Result<Local> {
        self.find_local(name).ok_or_else(|| {
            c11_error(
                self.file,
                span.clone(),
                "E-C11-DECLARATION",
                "type_check",
                format!("unknown local {name}"),
            )
        })
    }

    fn find_local(&self, name: &str) -> Option<Local> {
        self.scopes.iter().rev().find_map(|s| s.get(name).cloned())
    }

    fn alloc_slot(&mut self, ty: &C11Type, span: Range<usize>) -> C11Result<usize> {
        let slot = self.next_slot;
        utiny_frontend_spi::local_slot_limit(self.file, span, slot)?;
        self.next_slot += 1;
        let ir_ty = self.env.intern_ir(ty);
        self.emit(InstructionV2::Local(slot, ir_ty));
        Ok(slot)
    }

    fn alloc_slot_at_entry(&mut self, ty: &C11Type, span: Range<usize>) -> C11Result<usize> {
        let slot = self.next_slot;
        utiny_frontend_spi::local_slot_limit(self.file, span, slot)?;
        self.next_slot += 1;
        let ir_ty = self.env.intern_ir(ty);
        if self.emit_ir && !self.blocks.is_empty() {
            self.blocks[0]
                .instructions
                .insert(0, InstructionV2::Local(slot, ir_ty));
        }
        Ok(slot)
    }

    fn span(&self, range: &Range<usize>) -> SourceSpan {
        SourceSpan {
            file: self.file.to_owned(),
            start: range.start,
            end: range.end,
        }
    }

    fn new_block(&mut self) -> usize {
        let idx = self.blocks.len();
        self.blocks.push(BlockIrV2 {
            instructions: Vec::new(),
            terminator: TerminatorV2::Jump { target: idx },
        });
        idx
    }

    fn new_reachable_block(&mut self) -> Option<usize> {
        self.current.map(|_| self.new_block())
    }

    fn current_or_new(&mut self, hint: Option<usize>) -> Option<usize> {
        hint.map(|_| self.new_block())
    }

    fn branch(&mut self) -> (Option<usize>, Option<usize>) {
        if self.current.is_none() {
            return (None, None);
        }
        let if_true = self.new_block();
        let if_false = self.new_block();
        self.end(TerminatorV2::Branch { if_true, if_false });
        (Some(if_true), Some(if_false))
    }

    fn jump(&mut self, target: Option<usize>) {
        if let Some(target) = target {
            self.end(TerminatorV2::Jump { target });
        }
    }

    fn end(&mut self, term: TerminatorV2) {
        if let Some(blk) = self.current.take() {
            self.blocks[blk].terminator = term;
        }
    }

    fn emit(&mut self, inst: InstructionV2) {
        if self.emit_ir {
            if let Some(blk) = self.current {
                self.blocks[blk].instructions.push(inst);
            }
        }
    }
}

fn binary_op(sym: &str) -> Option<(BinOp, u8)> {
    Some(match sym {
        "||" => (BinOp::Or, 1),
        "&&" => (BinOp::And, 2),
        "|" => (BinOp::BitOr, 3),
        "^" => (BinOp::BitXor, 4),
        "&" => (BinOp::BitAnd, 5),
        "==" => (BinOp::Eq, 6),
        "!=" => (BinOp::Ne, 6),
        "<" => (BinOp::Lt, 7),
        "<=" => (BinOp::Le, 7),
        ">" => (BinOp::Gt, 7),
        ">=" => (BinOp::Ge, 7),
        "<<" => (BinOp::Shl, 8),
        ">>" => (BinOp::Shr, 8),
        "+" => (BinOp::Add, 9),
        "-" => (BinOp::Sub, 9),
        "*" => (BinOp::Mul, 10),
        "/" => (BinOp::Div, 10),
        "%" => (BinOp::Rem, 10),
        _ => return None,
    })
}

fn count_initializer_elements(tokens: &[Token], start_idx: usize) -> u64 {
    let mut i = start_idx;
    if !matches!(tokens.get(i), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == "=") {
        return 0;
    }
    i += 1;
    match tokens.get(i) {
        Some(Token {
            kind: TokenKind::StringLit(bytes),
            ..
        }) => (bytes.len() + 1) as u64,
        Some(Token {
            kind: TokenKind::Symbol(s),
            ..
        }) if s == "{" => {
            i += 1;
            let mut count = 0u64;
            let mut depth = 0usize;
            let mut has_item = false;
            while let Some(tok) = tokens.get(i) {
                match &tok.kind {
                    TokenKind::Symbol(s) if s == "{" || s == "(" || s == "[" => {
                        depth += 1;
                        has_item = true;
                    }
                    TokenKind::Symbol(s) if s == "}" => {
                        if depth == 0 {
                            if has_item {
                                count += 1;
                            }
                            break;
                        }
                        depth -= 1;
                    }
                    TokenKind::Symbol(s) if s == ")" || s == "]" => {
                        depth = depth.saturating_sub(1);
                    }
                    TokenKind::Symbol(s) if s == "," && depth == 0 => {
                        if has_item {
                            count += 1;
                            has_item = false;
                        }
                    }
                    _ => {
                        has_item = true;
                    }
                }
                i += 1;
            }
            count
        }
        _ => 0,
    }
}

fn int_width_bounds(bits: u8, signed: bool) -> (i128, i128) {
    if signed {
        let half = 1_i128 << (bits - 1);
        (-half, half - 1)
    } else {
        (0, (1_i128 << bits) - 1)
    }
}

// --- eval_sizeof_expr ---
impl<'a> BodyLowerer<'a, '_, '_> {
    fn eval_sizeof_expr(&self, expr: &Expr, span: &Range<usize>) -> C11Result<u64> {
        let ty = match expr {
            Expr::StringLit(bytes, _) => return Ok((bytes.len() + 1) as u64),
            Expr::IntLit(t, _, _) | Expr::FloatLit(t, _, _, _) | Expr::Cast(t, _, _) => t.clone(),
            Expr::Null(_) => C11Type::Pointer {
                target: Box::new(C11Type::Void),
                quals: Qualifiers::default(),
            },
            Expr::Var(name, _) => {
                if let Some(l) = self.find_local(name) {
                    l.ty
                } else if let Some((et, _)) = self.env.enum_consts.get(name) {
                    et.clone()
                } else {
                    C11Type::Int
                }
            }
            Expr::Deref(inner, _) => match self.expr_static_ty(inner) {
                Some(C11Type::Pointer { target, .. }) | Some(C11Type::Array(target, _)) => *target,
                _ => C11Type::Int,
            },
            Expr::Index(base, _, _) => match self.expr_static_ty(base) {
                Some(C11Type::Array(elem, _)) | Some(C11Type::Pointer { target: elem, .. }) => {
                    *elem
                }
                _ => C11Type::Int,
            },
            Expr::AddrOf(..) => C11Type::Pointer {
                target: Box::new(C11Type::Void),
                quals: Qualifiers::default(),
            },
            Expr::Field(..) | Expr::Arrow(..) => match self.expr_static_ty(expr) {
                Some(t) => t,
                _ => C11Type::Int,
            },
            _ => C11Type::Int,
        };
        let Some((sz, _)) = self.env.size_and_align(&ty) else {
            return Err(c11_error(
                self.file,
                span.clone(),
                "E-TYPE-INCOMPLETE",
                "type_check",
                "cannot apply sizeof to incomplete type",
            ));
        };
        Ok(sz)
    }

    fn expr_is_array_lvalue(&self, expr: &Expr) -> bool {
        matches!(self.expr_static_ty(expr), Some(C11Type::Array(..)))
    }

    fn lower_expr_converted(&mut self, expr: &Expr, expected: &C11Type) -> C11Result<()> {
        if matches!(expected, C11Type::Pointer { .. } | C11Type::FuncPtr { .. })
            && expr.const_int_value(self.env) == Some(0)
        {
            let tir = self.env.intern_ir(expected);
            self.emit(InstructionV2::ConstNull(tir));
            return Ok(());
        }
        if matches!(expected, C11Type::Pointer { .. }) {
            if let Expr::Var(name, vspan) = expr {
                if let Some(loc) = self.find_local(name) {
                    if let C11Type::Array(ref elem, _) = loc.ty {
                        if loc.is_stack_cell {
                            if let Some(facts) = self.facts.as_deref_mut() {
                                facts.local(self.file, vspan, &loc.declaration);
                            }
                            self.emit(InstructionV2::LoadLocal(loc.slot));
                            let arr_ptr_ir = self.env.ptr_ir_for(&loc.ty, Qualifiers::default());
                            let elem_ptr_ty = C11Type::Pointer {
                                target: elem.clone(),
                                quals: loc.quals,
                            };
                            let elem_ptr_ir = self.env.intern_ir(&elem_ptr_ty);
                            self.emit(InstructionV2::CastAt {
                                from: arr_ptr_ir,
                                to: elem_ptr_ir,
                                mode: CastMode::PtrToPtr,
                                source: self.span(vspan),
                            });
                            return self.emit_implicit_convert(&elem_ptr_ty, expected, vspan);
                        }
                    }
                }
            } else if matches!(
                expr,
                Expr::Field(..) | Expr::Arrow(..) | Expr::Index(..) | Expr::Deref(..)
            ) && self.expr_is_array_lvalue(expr)
            {
                let espan = expr.span();
                let addr_ty = self.lower_addr_of(expr, &espan)?;
                if let C11Type::Pointer {
                    ref target,
                    quals: pq,
                } = addr_ty
                {
                    if let C11Type::Array(ref elem, _) = **target {
                        let arr_ptr_ir = self.env.intern_ir(&addr_ty);
                        let elem_ptr_ty = C11Type::Pointer {
                            target: elem.clone(),
                            quals: pq,
                        };
                        let elem_ptr_ir = self.env.intern_ir(&elem_ptr_ty);
                        self.emit(InstructionV2::CastAt {
                            from: arr_ptr_ir,
                            to: elem_ptr_ir,
                            mode: CastMode::PtrToPtr,
                            source: self.span(&espan),
                        });
                        return self.emit_implicit_convert(&elem_ptr_ty, expected, &espan);
                    }
                }
            }
        }
        let aty = self.lower_expr(expr)?;
        self.check_implicit_narrowing(expr, &aty, expected, None);
        self.emit_implicit_convert(&aty, expected, &expr.span())
    }

    fn lower_call_args(&mut self, args: &[Expr], param_tys: &[C11Type]) -> C11Result<()> {
        let need_spill = self.current.is_some() && args.iter().skip(1).any(Expr::can_branch);
        if need_spill {
            let mut slots = Vec::with_capacity(args.len());
            for (arg_idx, (arg, param_ty)) in args.iter().zip(param_tys).enumerate() {
                if let Err(mut err) = self.lower_expr_converted(arg, param_ty) {
                    if err.anchor.is_none() {
                        err.anchor = Some(format!("fn:{}/arg:{arg_idx}", self.function));
                    }
                    if self.in_recovery_mode() {
                        self.push_diag(err);
                        continue;
                    }
                    return Err(err);
                }
                let slot = self.alloc_slot(param_ty, arg.span())?;
                self.emit(InstructionV2::StoreLocal(slot));
                slots.push(slot);
            }
            for slot in slots {
                self.emit(InstructionV2::LoadLocal(slot));
            }
        } else {
            for (arg_idx, (arg, param_ty)) in args.iter().zip(param_tys).enumerate() {
                if let Err(mut err) = self.lower_expr_converted(arg, param_ty) {
                    if err.anchor.is_none() {
                        err.anchor = Some(format!("fn:{}/arg:{arg_idx}", self.function));
                    }
                    if self.in_recovery_mode() {
                        self.push_diag(err);
                        continue;
                    }
                    return Err(err);
                }
            }
        }
        Ok(())
    }

    fn lower_condition(&mut self, expr: &Expr) -> C11Result<()> {
        let ty = self.lower_expr(expr)?;
        self.emit_scalar_to_bool(&ty, &expr.span())
    }

    fn emit_scalar_to_bool(&mut self, from: &C11Type, span: &Range<usize>) -> C11Result<()> {
        if from.is_poisoned() {
            self.record_suppressed_once();
            return Ok(());
        }
        if !from.is_scalar() {
            return Err(c11_error(
                self.file,
                span.clone(),
                "E-TYPE-OPERATOR",
                "type_check",
                "non-scalar expression cannot be used as condition",
            ));
        }
        if *from == C11Type::Bool {
            return Ok(());
        }
        let actual_from = if matches!(from, C11Type::Enum(_)) {
            let under = self.env.unwrap_enum(from).clone();
            self.emit_unwrap_enum(from, &under);
            under
        } else {
            from.clone()
        };
        let from_ir = self.env.intern_ir(&actual_from);
        let bool_id = self.env.table.bool_id();
        self.emit(InstructionV2::CastAt {
            from: from_ir,
            to: bool_id,
            mode: CastMode::ScalarToBool,
            source: self.span(span),
        });
        Ok(())
    }

    fn emit_unwrap_enum(&mut self, enum_ty: &C11Type, under: &C11Type) {
        let from_ir = self.env.intern_ir(enum_ty);
        let to_ir = self.env.intern_ir(under);
        self.emit(InstructionV2::UnwrapNamed {
            from: from_ir,
            to: to_ir,
        });
    }

    fn emit_explicit_cast(
        &mut self,
        from: &C11Type,
        to: &C11Type,
        span: &Range<usize>,
    ) -> C11Result<()> {
        if matches!(from, C11Type::Pointer { .. }) && matches!(to, C11Type::Pointer { .. }) {
            let fir = self.env.intern_ir(from);
            let tir = self.env.intern_ir(to);
            if fir != tir {
                self.emit(InstructionV2::CastAt {
                    from: fir,
                    to: tir,
                    mode: CastMode::PtrToPtr,
                    source: self.span(span),
                });
            }
            return Ok(());
        }
        if matches!(from, C11Type::Pointer { .. }) && to.is_integer() {
            self.emit_ptr_int_cast(from, to, CastMode::PtrToInt, span);
            return Ok(());
        }
        if from.is_integer() && matches!(to, C11Type::Pointer { .. }) {
            self.emit_ptr_int_cast(from, to, CastMode::IntToPtr, span);
            return Ok(());
        }
        self.emit_implicit_convert(from, to, span)
    }
}

// --- expr_static_ty_fn ---
// Static type inference for `sizeof(...)` operands and lvalue classification,
// split out of `eval_sizeof_expr.rs` to keep that dispatcher within budget.

impl<'a> BodyLowerer<'a, '_, '_> {
    /// Best-effort compile-time type of an expression without lowering it.
    /// Locals (including file-scope names surfaced as function locals) are
    /// resolved through `find_local`; compound forms recurse structurally.
    fn expr_static_ty(&self, e: &Expr) -> Option<C11Type> {
        match e {
            Expr::Var(name, _) => self.find_local(name).map(|l| l.ty),
            Expr::Field(obj, fname, _) => match self.expr_static_ty(obj)? {
                C11Type::Struct(sid) => self.env.structs[sid]
                    .fields
                    .iter()
                    .find(|f| f.name == *fname)
                    .map(|f| f.ty.clone()),
                C11Type::Union(uid) => self.env.unions[uid]
                    .fields
                    .iter()
                    .find(|(n, _)| n == fname)
                    .map(|(_, t)| t.clone()),
                _ => None,
            },
            Expr::Arrow(ptr, fname, _) => match self.expr_static_ty(ptr)? {
                C11Type::Pointer { target, .. } => match *target {
                    C11Type::Struct(sid) => self.env.structs[sid]
                        .fields
                        .iter()
                        .find(|f| f.name == *fname)
                        .map(|f| f.ty.clone()),
                    C11Type::Union(uid) => self.env.unions[uid]
                        .fields
                        .iter()
                        .find(|(n, _)| n == fname)
                        .map(|(_, t)| t.clone()),
                    _ => None,
                },
                _ => None,
            },
            Expr::Deref(ptr, _) => match self.expr_static_ty(ptr)? {
                C11Type::Pointer { target, .. } => Some(*target),
                _ => None,
            },
            Expr::Index(base, _, _) => match self.expr_static_ty(base)? {
                C11Type::Array(elem, _) | C11Type::Pointer { target: elem, .. } => Some(*elem),
                _ => None,
            },
            _ => None,
        }
    }
}

// --- global_init_fn ---
// Synthetic module-level global initializer (R2-01/R2-02 rework).
//
// Mutable file-scope globals must run their initializer EXACTLY ONCE at
// program start. Per-function prologue replay would reset mutations made by
// earlier calls, and the entry function only sees its own TU's globals
// (single-TU view), so cross-TU initializers never ran (found via the
// DaveGamble/cJSON acceptance case: `static internal_hooks global_hooks` in
// cJSON.c stayed zero-filled and the first indirect call crashed with
// E-VM-NULL-CALL). Instead the module emits one synthetic
// `__utiny_globals_init` function; the linker collects
// `module.init_functions`, remaps the indices, and prepends a `CallDirect`
// to each before the linked entry function's first instruction. The linked
// program does not retain the init list, so runtimes execute it exactly
// once and the dormant VM `__utiny_globals_init` hook never fires in
// addition.
//
// Const globals also replay their initializer here (their per-function
// prologue replay stays: constant expressions are idempotent and
// `mem.mark_readonly` is idempotent), so cross-TU const cells are
// non-zero even for functions of the entry TU that never reference them.

pub(in crate::c11) const GLOBALS_INIT_FN_NAME: &str = "__utiny_globals_init";

pub(in crate::c11) fn build_global_init_function(
    symbols: &Symbols<'_>,
    env: &mut C11TypeEnv,
    file: &str,
    bag: Option<&mut DiagnosticBag>,
    recovery_steps: usize,
) -> C11Result<(Option<FunctionIrV2>, usize)> {
    let ordered = order_all_globals(symbols.globals);
    if ordered.is_empty() {
        return Ok((None, recovery_steps));
    }
    let mut lowerer = BodyLowerer {
        tokens: &[],
        index: 0,
        source_len: 0,
        file,
        function: GLOBALS_INIT_FN_NAME,
        return_type: C11Type::Void,
        visible: symbols.signatures,
        symbols,
        env,
        facts: None,
        emit_ir: true,
        addressed: BTreeSet::new(),
        scopes: vec![BTreeMap::new()],
        loops: Vec::new(),
        next_slot: 0,
        blocks: Vec::new(),
        current: None,
        labels: BTreeMap::new(),
        bag,
        recovery_steps,
        last_poison_root: None,
        cascade_recorded_in_expr: false,
        expr_depth: DepthGuard::new(MAX_PARSE_DEPTH),
        block_depth: DepthGuard::new(MAX_PARSE_DEPTH),
        last_terminator_span: None,
        last_stmt_had_fallthrough_attr: false,
        stmt_expr_depth: usize::MAX,
        stmt_expr_result_ty: None,
    };
    lowerer.current = Some(lowerer.new_block());
    // Bind every global to its program-level cell, then run initializers in
    // dependency order (order_all_globals), mirroring the per-function
    // prologue in `lower_impl_fn`.
    for gv in ordered {
        if lowerer.scopes[0].contains_key(&gv.name) {
            continue;
        }
        let cell_ptr_ty = C11Type::Pointer {
            target: Box::new(gv.ty.clone()),
            quals: Qualifiers::default(),
        };
        let cell_ptr_ir = lowerer.env.intern_ir(&cell_ptr_ty);
        let slot = lowerer.alloc_slot(&cell_ptr_ty, gv.span.clone())?;
        lowerer.emit(InstructionV2::GlobalCell {
            name: gv.name.clone(),
            ptr_ty: cell_ptr_ir,
            source: lowerer.span(&gv.span),
        });
        lowerer.emit(InstructionV2::StoreLocal(slot));
        if let Some(init_toks) = &gv.init_tokens {
            let saved_tokens = std::mem::replace(&mut lowerer.tokens, init_toks.as_slice());
            let saved_index = std::mem::replace(&mut lowerer.index, 0);
            let saved_len = std::mem::replace(
                &mut lowerer.source_len,
                init_toks.last().map_or(gv.span.end, |t| t.span.end),
            );
            let init_item = lowerer.parse_initializer();
            lowerer.tokens = saved_tokens;
            lowerer.index = saved_index;
            lowerer.source_len = saved_len;
            let init_item = init_item?;
            lowerer.emit(InstructionV2::LoadLocal(slot));
            lowerer.lower_initializer(&init_item, &gv.ty, &gv.span)?;
            lowerer.emit(InstructionV2::StorePtrAt {
                ptr_ty: cell_ptr_ir,
                volatile: gv.quals.is_volatile,
                atomic: gv.quals.is_atomic,
                source: lowerer.span(&gv.span),
            });
        }
        if gv.quals.is_const {
            lowerer.emit(InstructionV2::LoadLocal(slot));
            lowerer.emit(InstructionV2::MarkReadonly {
                ptr_ty: cell_ptr_ir,
            });
        }
        lowerer.scopes[0].insert(
            gv.name.clone(),
            Local::new(
                slot,
                gv.ty.clone(),
                gv.quals,
                true,
                false,
                true,
                gv.span.clone(),
                InitState::Initialized,
            ),
        );
    }
    lowerer.end(TerminatorV2::Return { count: 0 });
    let rem = lowerer.recovery_steps;
    let blocks = lowerer.blocks;
    Ok((
        Some(FunctionIrV2 {
            name: GLOBALS_INIT_FN_NAME.to_owned(),
            params: Vec::new(),
            results: Vec::new(),
            entry: 0,
            blocks,
        }),
        rem,
    ))
}

// --- infer_generic_ctrl_fn ---
// `_Generic` controlling-expression type inference, split out of
// `lower_call.rs` to keep that dispatcher within budget.

impl<'a> BodyLowerer<'a, '_, '_> {
    fn infer_generic_ctrl_type(&self, expr: &Expr) -> C11Result<C11Type> {
        let raw = match expr {
            Expr::IntLit(t, _, _) | Expr::FloatLit(t, _, _, _) => t.clone(),
            Expr::BoolLit(..) => C11Type::Bool,
            Expr::Null(_) => C11Type::Pointer {
                target: Box::new(C11Type::Void),
                quals: Qualifiers::default(),
            },
            Expr::Nullptr(_) => C11Type::Nullptr,
            Expr::StringLit(..) => C11Type::Pointer {
                target: Box::new(C11Type::Char),
                quals: Qualifiers::default(),
            },
            Expr::SizeofType(..) | Expr::SizeofValue(..) | Expr::AlignofType(..) => C11Type::ULong,
            Expr::Cast(t, _, _) | Expr::CompoundLiteral(t, _, _) => t.clone(),
            Expr::Var(name, _) => {
                if let Some(loc) = self.find_local(name) {
                    loc.ty
                } else if let Some((t, _)) = self
                    .env
                    .enum_consts
                    .get(name)
                    .or_else(|| self.env.constexpr_vals.get(name))
                {
                    t.clone()
                } else if let Some(sig) = self.visible.get(name) {
                    C11Type::FuncPtr {
                        params: sig.params.clone(),
                        return_type: Box::new(sig.return_type.clone()),
                    }
                } else {
                    C11Type::Int
                }
            }
            Expr::AddrOf(inner, _) => {
                let it = self.infer_generic_ctrl_type(inner)?;
                C11Type::Pointer {
                    target: Box::new(it),
                    quals: Qualifiers::default(),
                }
            }
            Expr::Deref(inner, _) => match self.infer_generic_ctrl_type(inner)? {
                C11Type::Pointer { target, .. } | C11Type::Array(target, _) => *target,
                _ => C11Type::Int,
            },
            Expr::Index(base, _, _) => match self.infer_generic_ctrl_type(base)? {
                C11Type::Pointer { target, .. }
                | C11Type::Array(target, _)
                | C11Type::Vla(target) => *target,
                _ => C11Type::Int,
            },
            Expr::Field(base, fname, _) => match self.infer_generic_ctrl_type(base)? {
                C11Type::Struct(sid) => self
                    .env
                    .resolve_member_path(false, sid, fname)
                    .and_then(|p| p.last().map(|(_, _, _, t)| t.clone()))
                    .unwrap_or(C11Type::Int),
                C11Type::Union(uid) => self
                    .env
                    .resolve_member_path(true, uid, fname)
                    .and_then(|p| p.last().map(|(_, _, _, t)| t.clone()))
                    .unwrap_or(C11Type::Int),
                _ => C11Type::Int,
            },
            Expr::Arrow(base, fname, _) => match self.infer_generic_ctrl_type(base)? {
                C11Type::Pointer { target, .. } => match *target {
                    C11Type::Struct(sid) => self.env.structs[sid]
                        .flex_member
                        .as_ref()
                        .filter(|(n, _, _)| n == fname)
                        .map(|(_, elem_ty, _)| C11Type::Pointer {
                            target: Box::new(elem_ty.clone()),
                            quals: Qualifiers::default(),
                        })
                        .or_else(|| {
                            self.env
                                .resolve_member_path(false, sid, fname)
                                .and_then(|p| p.last().map(|(_, _, _, t)| t.clone()))
                        })
                        .unwrap_or(C11Type::Int),
                    C11Type::Union(uid) => self
                        .env
                        .resolve_member_path(true, uid, fname)
                        .and_then(|p| p.last().map(|(_, _, _, t)| t.clone()))
                        .unwrap_or(C11Type::Int),
                    _ => C11Type::Int,
                },
                _ => C11Type::Int,
            },
            Expr::Call(callee, _, _) => {
                if let Expr::Var(name, _) = callee.as_ref() {
                    self.visible
                        .get(name)
                        .map(|s| s.return_type.clone())
                        .unwrap_or(C11Type::Int)
                } else {
                    C11Type::Int
                }
            }
            Expr::Unary(UnaryOp::Not, _, _) => C11Type::Int,
            Expr::Unary(_, inner, _) => self.infer_generic_ctrl_type(inner)?,
            Expr::Binary(op, l, r, _) => {
                if matches!(
                    op,
                    BinOp::Eq
                        | BinOp::Ne
                        | BinOp::Lt
                        | BinOp::Le
                        | BinOp::Gt
                        | BinOp::Ge
                        | BinOp::And
                        | BinOp::Or
                ) {
                    C11Type::Int
                } else {
                    let lt = self.infer_generic_ctrl_type(l)?;
                    let rt = self.infer_generic_ctrl_type(r)?;
                    C11Type::usual_arith_conv(&lt, &rt, self.env)
                }
            }
            Expr::Ternary(_, y, n, _) => {
                let yt = self.infer_generic_ctrl_type(y)?;
                let nt = self.infer_generic_ctrl_type(n)?;
                if yt.is_arithmetic() && nt.is_arithmetic() {
                    C11Type::usual_arith_conv(&yt, &nt, self.env)
                } else {
                    yt
                }
            }
            Expr::Comma(_, r, _) => self.infer_generic_ctrl_type(r)?,
            Expr::PostIncDec(inner, _, _) | Expr::Assign(inner, _, _, _) => {
                self.infer_generic_ctrl_type(inner)?
            }
            Expr::Generic { .. } => C11Type::Int,
            // Statement-expression value types are only known after the
            // embedded block lowers; conservative Int fallback (a `_Generic`
            // controlling statement expression is not a kernel shape).
            Expr::StatementExpression { .. } => C11Type::Int,
        };
        // C11 §6.5.1.1p2: array-to-pointer decay + strip top-level pointer target const
        Ok(match raw {
            C11Type::Array(elem, _) | C11Type::Vla(elem) => C11Type::Pointer {
                target: elem,
                quals: Qualifiers::default(),
            },
            other => other,
        })
    }
}

// --- local ---
impl Local {
    #[allow(clippy::too_many_arguments)]
    fn new(
        slot: usize,
        ty: C11Type,
        quals: Qualifiers,
        is_stack_cell: bool,
        is_param: bool,
        is_static_or_global: bool,
        declaration: Range<usize>,
        init: InitState,
    ) -> Self {
        Self {
            slot,
            ty,
            quals,
            is_stack_cell,
            is_param,
            is_static_or_global,
            declaration,
            poison_root: None,
            init,
            uninit_branch_span: None,
            read_count: 0,
            write_count: 0,
            last_write_span: None,
            suppressed_unused: false,
            definitely_null: false,
            null_assign_span: None,
        }
    }
}

struct LoopCtx {
    continue_block: Option<usize>,
    breaks: Vec<usize>,
    has_break: bool,
}

#[derive(Debug, Clone)]
enum InitDesig {
    Field(String),
    Index(i128),
}

#[derive(Debug, Clone)]
enum InitItem {
    Expr(Expr),
    List(Vec<(Option<InitDesig>, InitItem)>, Range<usize>),
}

#[derive(Debug, Clone)]
enum Expr {
    IntLit(C11Type, u64, Range<usize>),
    FloatLit(C11Type, u64, bool, Range<usize>),
    BoolLit(bool, Range<usize>),
    StringLit(Vec<u8>, Range<usize>),
    Null(Range<usize>),
    Nullptr(Range<usize>),
    Var(String, Range<usize>),
    Field(Box<Expr>, String, Range<usize>),
    Arrow(Box<Expr>, String, Range<usize>),
    Index(Box<Expr>, Box<Expr>, Range<usize>),
    SizeofType(C11Type, Range<usize>),
    SizeofValue(Box<Expr>, Range<usize>),
    AlignofType(C11Type, Range<usize>),
    Cast(C11Type, Box<Expr>, Range<usize>),
    CompoundLiteral(C11Type, Box<InitItem>, Range<usize>),
    Generic {
        ctrl: Box<Expr>,
        assocs: Vec<(Option<C11Type>, Expr)>,
        span: Range<usize>,
    },
    AddrOf(Box<Expr>, Range<usize>),
    Deref(Box<Expr>, Range<usize>),
    Unary(UnaryOp, Box<Expr>, Range<usize>),
    Binary(BinOp, Box<Expr>, Box<Expr>, Range<usize>),
    Comma(Box<Expr>, Box<Expr>, Range<usize>),
    PostIncDec(Box<Expr>, bool, Range<usize>),
    Ternary(Box<Expr>, Box<Expr>, Box<Expr>, Range<usize>),
    Assign(Box<Expr>, Option<BinOp>, Box<Expr>, Range<usize>),
    Call(Box<Expr>, Vec<Expr>, Range<usize>),
    StatementExpression {
        body: Range<usize>,
        span: Range<usize>,
    },
}

#[derive(Debug, Clone, Copy)]
enum UnaryOp {
    Plus,
    Neg,
    Not,
    BitNot,
    Real,
    Imag,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    Shl,
    Shr,
    BitAnd,
    BitXor,
    BitOr,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    And,
    Or,
}

impl Expr {
    fn span(&self) -> Range<usize> {
        match self {
            Self::IntLit(_, _, s)
            | Self::FloatLit(_, _, _, s)
            | Self::BoolLit(_, s)
            | Self::StringLit(_, s)
            | Self::Null(s)
            | Self::Nullptr(s)
            | Self::Var(_, s)
            | Self::Field(_, _, s)
            | Self::Arrow(_, _, s)
            | Self::Index(_, _, s)
            | Self::SizeofType(_, s)
            | Self::SizeofValue(_, s)
            | Self::AlignofType(_, s)
            | Self::Cast(_, _, s)
            | Self::CompoundLiteral(_, _, s)
            | Self::Generic { span: s, .. }
            | Self::AddrOf(_, s)
            | Self::Deref(_, s)
            | Self::Unary(_, _, s)
            | Self::Binary(_, _, _, s)
            | Self::Comma(_, _, s)
            | Self::PostIncDec(_, _, s)
            | Self::Ternary(_, _, _, s)
            | Self::Assign(_, _, _, s)
            | Self::Call(_, _, s)
            | Self::StatementExpression { span: s, .. } => s.clone(),
        }
    }

    fn can_branch(&self) -> bool {
        match self {
            Self::Binary(BinOp::And | BinOp::Or, _, _, _) | Self::Ternary(..) => true,
            Self::Unary(_, e, _)
            | Self::PostIncDec(e, _, _)
            | Self::Cast(_, e, _)
            | Self::Field(e, _, _)
            | Self::Arrow(e, _, _)
            | Self::AddrOf(e, _)
            | Self::Deref(e, _) => e.can_branch(),
            Self::Assign(l, _, r, _)
            | Self::Index(l, r, _)
            | Self::Binary(_, l, r, _)
            | Self::Comma(l, r, _) => l.can_branch() || r.can_branch(),
            Self::Call(callee, args, _) => callee.can_branch() || args.iter().any(Expr::can_branch),
            Self::Generic { assocs, .. } => assocs.iter().any(|(_, e)| e.can_branch()),
            _ => false,
        }
    }

    fn const_int_value(&self, env: &C11TypeEnv) -> Option<i128> {
        match self {
            Self::IntLit(ty, bits, _) => {
                let (w, signed) = ty.int_info(env)?;
                Some(if signed {
                    i128::from(utiny_base::numerics::sign_extend(*bits, w.bits()))
                } else {
                    i128::from(*bits)
                })
            }
            Self::BoolLit(b, _) => Some(i128::from(*b)),
            Self::SizeofType(ty, _) => env.size_and_align(ty).map(|(sz, _)| i128::from(sz)),
            Self::AlignofType(ty, _) => env.size_and_align(ty).map(|(_, al)| i128::from(al)),
            Self::Unary(UnaryOp::Neg, inner, _) => Some(-inner.const_int_value(env)?),
            Self::Unary(UnaryOp::Plus, inner, _) => inner.const_int_value(env),
            Self::Unary(UnaryOp::BitNot, inner, _) => Some(!inner.const_int_value(env)?),
            Self::Unary(UnaryOp::Not, inner, _) => {
                Some(i128::from(inner.const_int_value(env)? == 0))
            }
            Self::Binary(op, l, r, _) => {
                let lv = l.const_int_value(env)?;
                let rv = r.const_int_value(env)?;
                Some(match op {
                    BinOp::Add => lv.checked_add(rv)?,
                    BinOp::Sub => lv.checked_sub(rv)?,
                    BinOp::Mul => lv.checked_mul(rv)?,
                    BinOp::Div => lv.checked_div(rv)?,
                    BinOp::Rem => lv.checked_rem(rv)?,
                    BinOp::Shl => lv.wrapping_shl(rv.clamp(0, 127) as u32),
                    BinOp::Shr => lv.wrapping_shr(rv.clamp(0, 127) as u32),
                    BinOp::BitAnd => lv & rv,
                    BinOp::BitXor => lv ^ rv,
                    BinOp::BitOr => lv | rv,
                    BinOp::Eq => i128::from(lv == rv),
                    BinOp::Ne => i128::from(lv != rv),
                    BinOp::Lt => i128::from(lv < rv),
                    BinOp::Le => i128::from(lv <= rv),
                    BinOp::Gt => i128::from(lv > rv),
                    BinOp::Ge => i128::from(lv >= rv),
                    BinOp::And => i128::from(lv != 0 && rv != 0),
                    BinOp::Or => i128::from(lv != 0 || rv != 0),
                })
            }
            Self::Var(name, _) => env
                .enum_consts
                .get(name)
                .or_else(|| env.constexpr_vals.get(name))
                .map(|(_, v)| *v),
            _ => None,
        }
    }
}

#[derive(Clone)]
enum LvalueStep {
    Field(C11Type, usize),
    UnionField(C11Type, usize, Range<usize>),
    Index(C11Type, usize, Range<usize>),
}

struct BodyLowerer<'a, 'facts, 'bag> {
    tokens: &'a [Token],
    index: usize,
    source_len: usize,
    file: &'a str,
    function: &'a str,
    return_type: C11Type,
    visible: &'a BTreeMap<String, Signature>,
    symbols: &'a Symbols<'a>,
    env: &'a mut C11TypeEnv,
    facts: Option<&'facts mut AnalysisFacts>,
    emit_ir: bool,
    addressed: BTreeSet<String>,
    scopes: Vec<BTreeMap<String, Local>>,
    loops: Vec<LoopCtx>,
    next_slot: usize,
    blocks: Vec<BlockIrV2>,
    current: Option<usize>,
    labels: BTreeMap<String, usize>,
    bag: Option<&'bag mut DiagnosticBag>,
    recovery_steps: usize,
    last_poison_root: Option<String>,
    cascade_recorded_in_expr: bool,
    expr_depth: DepthGuard,
    block_depth: DepthGuard,
    last_terminator_span: Option<Range<usize>>,
    last_stmt_had_fallthrough_attr: bool,
    /// GNU statement expression: while lowering an embedded `{ ... }` block
    /// the final expression statement's value stays on the IR stack.
    /// Statement-expression nesting: `usize::MAX` = not inside one; `1` =
    /// the root block (its final expression statement yields the value);
    /// `>= 2` = nested blocks (loop/if bodies) that must not leak values.
    stmt_expr_depth: usize,
    stmt_expr_result_ty: Option<C11Type>,
}

impl<'a> BodyLowerer<'a, '_, '_> {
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
}

// --- lower_addr_of ---
impl<'a> BodyLowerer<'a, '_, '_> {
    fn lower_addr_of(&mut self, target_expr: &Expr, span: &Range<usize>) -> C11Result<C11Type> {
        match target_expr {
            Expr::Var(name, vspan) => {
                let loc = self.lookup_local(name, vspan)?;
                if let Some(lm) = self.find_local_mut(name) {
                    // Taking address of local (e.g. out-param `&x`) initializes & uses it
                    lm.init = InitState::Initialized;
                    lm.read_count += 1;
                    lm.definitely_null = false;
                }
                if let Some(facts) = self.facts.as_deref_mut() {
                    facts.local(self.file, vspan, &loc.declaration);
                }
                if !loc.is_stack_cell {
                    return Err(c11_error(
                        self.file,
                        span.clone(),
                        "E-C11-LVALUE",
                        "type_check",
                        format!("cannot take address of non-addressable local {name}"),
                    ));
                }
                self.emit(InstructionV2::LoadLocal(loc.slot));
                let out_ty = C11Type::Pointer {
                    target: Box::new(loc.ty.clone()),
                    quals: loc.quals,
                };
                let src_ir = self.env.ptr_ir_for(&loc.ty, Qualifiers::default());
                let dst_ir = self.env.intern_ir(&out_ty);
                if src_ir != dst_ir {
                    self.emit(InstructionV2::CastAt {
                        from: src_ir,
                        to: dst_ir,
                        mode: CastMode::PtrToPtr,
                        source: self.span(span),
                    });
                }
                Ok(out_ty)
            }
            Expr::Field(base, fname, fspan) => {
                let base_ptr_ty = self.lower_addr_of(base, fspan)?;
                self.lower_field_ptr_from_ptr(&base_ptr_ty, fname, fspan)
            }
            Expr::Arrow(ptr_expr, fname, fspan) => {
                let ptr_ty = self.lower_expr_decayed(ptr_expr)?;
                self.lower_field_ptr_from_ptr(&ptr_ty, fname, fspan)
            }
            Expr::Index(base, idx_expr, ispan) => {
                let (elem_ptr_ty, elem_ptr_ir) = match base.as_ref() {
                    Expr::Var(name, vspan)
                        if self.find_local(name).is_some_and(|l| {
                            matches!(l.ty, C11Type::Array(..)) && l.is_stack_cell
                        }) =>
                    {
                        let loc = self.find_local(name).unwrap();
                        let C11Type::Array(ref elem, len) = loc.ty else {
                            unreachable!()
                        };
                        if let Some(cidx) = idx_expr.const_int_value(self.env) {
                            if cidx < 0 || (cidx as u128) > u128::from(len) {
                                let mut err = c11_error(
                                    self.file,
                                    idx_expr.span(),
                                    "E-CHECK-ARRAY-BOUNDS",
                                    "type_check",
                                    format!(
                                        "constant index {cidx} out of bounds for array length {len}"
                                    ),
                                );
                                err.related.push(
                                    RelatedSpan::new(
                                        self.file,
                                        loc.declaration.start,
                                        loc.declaration.end,
                                        format!("array `{name}` of length {len} declared here"),
                                    )
                                    .with_kind("declaration"),
                                );
                                return Err(err);
                            }
                        }
                        self.emit(InstructionV2::LoadLocal(loc.slot));
                        let arr_ptr_ir = self.env.ptr_ir_for(&loc.ty, Qualifiers::default());
                        let elem_ptr_ty = C11Type::Pointer {
                            target: elem.clone(),
                            quals: loc.quals,
                        };
                        let elem_ptr_ir = self.env.intern_ir(&elem_ptr_ty);
                        self.emit(InstructionV2::CastAt {
                            from: arr_ptr_ir,
                            to: elem_ptr_ir,
                            mode: CastMode::PtrToPtr,
                            source: self.span(vspan),
                        });
                        (elem_ptr_ty, elem_ptr_ir)
                    }
                    Expr::Field(..) | Expr::Arrow(..) | Expr::Index(..) | Expr::Deref(..) => {
                        let bspan = base.span();
                        let bptr = self.lower_addr_of(base, &bspan)?;
                        let bptr_ir = self.env.intern_ir(&bptr);
                        match bptr {
                            C11Type::Pointer { target, quals: pq } => match *target {
                                C11Type::Array(elem, _) => {
                                    let elem_ptr_ty = C11Type::Pointer {
                                        target: elem,
                                        quals: pq,
                                    };
                                    let elem_ptr_ir = self.env.intern_ir(&elem_ptr_ty);
                                    self.emit(InstructionV2::CastAt {
                                        from: bptr_ir,
                                        to: elem_ptr_ir,
                                        mode: CastMode::PtrToPtr,
                                        source: self.span(&bspan),
                                    });
                                    (elem_ptr_ty, elem_ptr_ir)
                                }
                                C11Type::Pointer {
                                    target: inner,
                                    quals: iq,
                                } => {
                                    self.emit(InstructionV2::LoadPtrAt {
                                        ptr_ty: bptr_ir,
                                        volatile: pq.is_volatile,
                                        atomic: pq.is_atomic,
                                        source: self.span(&bspan),
                                    });
                                    let pty = C11Type::Pointer {
                                        target: inner,
                                        quals: iq,
                                    };
                                    let ir = self.env.intern_ir(&pty);
                                    (pty, ir)
                                }
                                _ => {
                                    return Err(c11_error(
                                        self.file,
                                        ispan.clone(),
                                        "E-TYPE-INDEX",
                                        "type_check",
                                        "cannot take address of non-addressable subscript",
                                    ));
                                }
                            },
                            _ => {
                                return Err(c11_error(
                                    self.file,
                                    ispan.clone(),
                                    "E-TYPE-INDEX",
                                    "type_check",
                                    "cannot take address of non-addressable subscript",
                                ));
                            }
                        }
                    }
                    _ => {
                        let bty = self.lower_expr(base)?;
                        match bty {
                            C11Type::Pointer { target, quals } => {
                                let pty = C11Type::Pointer { target, quals };
                                let pir = self.env.intern_ir(&pty);
                                (pty, pir)
                            }
                            C11Type::Vla(elem) => {
                                let pty = C11Type::Pointer {
                                    target: elem,
                                    quals: Qualifiers::default(),
                                };
                                let pir = self.env.intern_ir(&pty);
                                (pty, pir)
                            }
                            _ => {
                                return Err(c11_error(
                                    self.file,
                                    ispan.clone(),
                                    "E-TYPE-INDEX",
                                    "type_check",
                                    "cannot take address of non-addressable subscript",
                                ));
                            }
                        }
                    }
                };
                let spilled_base = if self.current.is_some() && idx_expr.can_branch() {
                    let s = self.alloc_slot(&elem_ptr_ty, base.span())?;
                    self.emit(InstructionV2::StoreLocal(s));
                    Some(s)
                } else {
                    None
                };
                let idx_ty = self.lower_expr(idx_expr)?;
                if !idx_ty.is_integer() {
                    return Err(c11_error(
                        self.file,
                        idx_expr.span(),
                        "E-TYPE-INDEX",
                        "type_check",
                        "array index must be integer",
                    ));
                }
                if let Some(bs) = spilled_base {
                    let islot = self.alloc_slot(&idx_ty, idx_expr.span())?;
                    self.emit(InstructionV2::StoreLocal(islot));
                    self.emit(InstructionV2::LoadLocal(bs));
                    self.emit(InstructionV2::LoadLocal(islot));
                }
                self.emit(InstructionV2::PtrAddAt {
                    ptr_ty: elem_ptr_ir,
                    source: self.span(&idx_expr.span()),
                });
                Ok(elem_ptr_ty)
            }
            Expr::Deref(inner, _) => self.lower_expr(inner),
            _ => Err(c11_error(
                self.file,
                span.clone(),
                "E-C11-LVALUE",
                "type_check",
                "operand of '&' must be an addressable lvalue",
            )),
        }
    }
}

// --- lower_assignment ---
impl<'a> BodyLowerer<'a, '_, '_> {
    fn lower_assignment(
        &mut self,
        lhs: &Expr,
        compound: Option<BinOp>,
        rhs: &Expr,
        span: &Range<usize>,
    ) -> C11Result<C11Type> {
        if let Expr::Var(name, _) = lhs {
            if let Some(loc) = self.find_local(name) {
                if loc.ty.is_poisoned() {
                    self.last_poison_root = loc.poison_root;
                    self.record_suppressed_once();
                    return Ok(C11Type::Error);
                }
            }
        }
        if let Some(ty) = self.lower_bitfield_arrow_assignment(lhs, compound, rhs, span)? {
            return Ok(ty);
        }
        // The mem-store lowering takes the address of a deref/arrow lvalue
        // (`&*p` / `&p->field`), which bypasses the load-side deref check in
        // lower_expr access/member lowering. Obvious-null store targets must
        // be reported the same way as obvious-null loads (TEST-CHK-MEM-CONC-01
        // store-target half).
        match lhs {
            Expr::Deref(inner, _) => self.check_null_pointer_deref(inner, &lhs.span())?,
            Expr::Arrow(base, _, _) => self.check_null_pointer_deref(base, &lhs.span())?,
            _ => {}
        }
        let use_mem_store = match lhs {
            Expr::Deref(..) | Expr::Arrow(..) => true,
            Expr::Var(name, _) => self.find_local(name).is_some_and(|l| l.is_stack_cell),
            Expr::Field(base, _, _) => self.lvalue_root_uses_memory(base),
            Expr::Index(base, _, _) => {
                self.lvalue_root_uses_memory(base) || !self.expr_is_array_lvalue(base)
            }
            _ => false,
        };

        if use_mem_store {
            let ptr_ty = self.lower_addr_of(lhs, span)?;
            if ptr_ty.is_poisoned() {
                self.record_suppressed_once();
                return Ok(C11Type::Error);
            }
            let C11Type::Pointer {
                ref target, quals, ..
            } = ptr_ty
            else {
                return Err(c11_error(
                    self.file,
                    lhs.span(),
                    "E-C11-LVALUE",
                    "type_check",
                    "left-hand side of assignment must be a modifiable lvalue",
                ));
            };
            if quals.is_const {
                let mut err = c11_error(
                    self.file,
                    lhs.span(),
                    "E-TYPE-CONST-WRITE",
                    "type_check",
                    "cannot assign to const-qualified lvalue",
                );
                if let Expr::Var(vname, _) = lhs {
                    if let Some(vloc) = self.find_local(vname) {
                        err.related.push(
                            RelatedSpan::new(
                                self.file,
                                vloc.declaration.start,
                                vloc.declaration.end,
                                format!("`const` variable `{vname}` declared here"),
                            )
                            .with_kind("declaration"),
                        );
                    }
                }
                return Err(err);
            }
            let ptr_ir = self.env.intern_ir(&ptr_ty);
            let ptr_slot = self.alloc_slot(&ptr_ty, lhs.span())?;
            self.emit(InstructionV2::StoreLocal(ptr_slot));

            let leaf_ty = (**target).clone();
            if let Some(op) = compound {
                let res_ty = self.lower_binary(op, lhs, rhs, span)?;
                self.emit_implicit_convert(&res_ty, &leaf_ty, span)?;
            } else if matches!(leaf_ty, C11Type::Pointer { .. } | C11Type::FuncPtr { .. })
                && rhs.const_int_value(self.env) == Some(0)
            {
                self.lower_expr_converted(rhs, &leaf_ty)?;
            } else {
                let rty = self.lower_expr(rhs)?;
                self.check_implicit_narrowing(rhs, &rty, &leaf_ty, None);
                self.emit_implicit_convert(&rty, &leaf_ty, span)?;
            }
            if let Expr::Var(vname, _) = lhs {
                let rhs_is_null = matches!(leaf_ty, C11Type::Pointer { .. })
                    && (matches!(rhs, Expr::Null(_)) || rhs.const_int_value(self.env) == Some(0));
                if let Some(lm) = self.find_local_mut(vname) {
                    lm.init = InitState::Initialized;
                    lm.write_count += 1;
                    lm.last_write_span = Some(span.clone());
                    lm.definitely_null = rhs_is_null;
                    lm.null_assign_span = if rhs_is_null { Some(rhs.span()) } else { None };
                }
            }
            let val_slot = self.alloc_slot(&leaf_ty, span.clone())?;
            self.emit(InstructionV2::StoreLocal(val_slot));
            self.emit(InstructionV2::LoadLocal(ptr_slot));
            self.emit(InstructionV2::LoadLocal(val_slot));
            self.emit(InstructionV2::StorePtrAt {
                ptr_ty: ptr_ir,
                volatile: quals.is_volatile,
                atomic: quals.is_atomic,
                source: self.span(span),
            });
            self.emit(InstructionV2::LoadLocal(val_slot));
            return Ok(leaf_ty);
        }

        let (root_local, steps, leaf_ty) = self.decompose_value_lvalue(lhs)?;
        if root_local.quals.is_const {
            let mut err = c11_error(
                self.file,
                lhs.span(),
                "E-TYPE-CONST-WRITE",
                "type_check",
                "cannot assign to const-qualified variable",
            );
            err.related.push(
                RelatedSpan::new(
                    self.file,
                    root_local.declaration.start,
                    root_local.declaration.end,
                    "`const` variable declared here",
                )
                .with_kind("declaration"),
            );
            return Err(err);
        }
        if let Some(op) = compound {
            let res_ty = self.lower_binary(op, lhs, rhs, span)?;
            self.emit_implicit_convert(&res_ty, &leaf_ty, span)?;
        } else {
            self.lower_expr_converted(rhs, &leaf_ty)?;
        }
        if let Expr::Var(vname, _) = lhs {
            let rhs_is_null = matches!(leaf_ty, C11Type::Pointer { .. })
                && (matches!(rhs, Expr::Null(_)) || rhs.const_int_value(self.env) == Some(0));
            if let Some(lm) = self.find_local_mut(vname) {
                lm.init = InitState::Initialized;
                lm.write_count += 1;
                lm.last_write_span = Some(span.clone());
                lm.definitely_null = rhs_is_null;
                lm.null_assign_span = if rhs_is_null { Some(rhs.span()) } else { None };
            }
        }
        let val_slot = self.alloc_slot(&leaf_ty, span.clone())?;
        self.emit(InstructionV2::StoreLocal(val_slot));

        if steps.is_empty() {
            self.emit(InstructionV2::LoadLocal(val_slot));
            self.emit(InstructionV2::StoreLocal(root_local.slot));
            self.emit(InstructionV2::LoadLocal(val_slot));
            return Ok(leaf_ty);
        }

        let mut containers: Vec<usize> = Vec::with_capacity(steps.len());
        self.emit(InstructionV2::LoadLocal(root_local.slot));
        let mut cur_slot = self.alloc_slot(&root_local.ty, span.clone())?;
        self.emit(InstructionV2::StoreLocal(cur_slot));
        containers.push(cur_slot);
        for step in &steps[..steps.len() - 1] {
            self.emit(InstructionV2::LoadLocal(cur_slot));
            let next_ty = match step {
                LvalueStep::Field(sty, fidx) => {
                    let C11Type::Struct(sid) = sty else {
                        unreachable!()
                    };
                    let ir_ty = self.env.structs[*sid].ir_id;
                    let fty = self.env.structs[*sid].fields[*fidx].ty.clone();
                    self.emit(InstructionV2::ProjectField {
                        ty: ir_ty,
                        field_idx: *fidx,
                    });
                    fty
                }
                LvalueStep::UnionField(uty, fidx, uspan) => {
                    let C11Type::Union(uid) = uty else {
                        unreachable!()
                    };
                    let ir_ty = self.env.unions[*uid].ir_id;
                    let fty = self.env.unions[*uid].fields[*fidx].1.clone();
                    self.emit(InstructionV2::ReadUnionFieldAt {
                        ty: ir_ty,
                        field_idx: *fidx,
                        source: self.span(uspan),
                    });
                    fty
                }
                LvalueStep::Index(aty, idx_slot, ispan) => {
                    let C11Type::Array(elem_ty, _) = aty else {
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
            cur_slot = self.alloc_slot(&next_ty, span.clone())?;
            self.emit(InstructionV2::StoreLocal(cur_slot));
            containers.push(cur_slot);
        }

        let mut updated_slot = val_slot;
        for (container_slot, step) in containers.into_iter().zip(steps).rev() {
            let new_container_ty = match step {
                LvalueStep::Field(sty, fidx) => {
                    let C11Type::Struct(sid) = &sty else {
                        unreachable!()
                    };
                    let ir_ty = self.env.structs[*sid].ir_id;
                    self.emit(InstructionV2::LoadLocal(container_slot));
                    self.emit(InstructionV2::LoadLocal(updated_slot));
                    self.emit(InstructionV2::SetField {
                        ty: ir_ty,
                        field_idx: fidx,
                    });
                    sty
                }
                LvalueStep::UnionField(uty, fidx, uspan) => {
                    let C11Type::Union(uid) = &uty else {
                        unreachable!()
                    };
                    let ir_ty = self.env.unions[*uid].ir_id;
                    self.emit(InstructionV2::LoadLocal(container_slot));
                    self.emit(InstructionV2::LoadLocal(updated_slot));
                    self.emit(InstructionV2::WriteUnionFieldAt {
                        ty: ir_ty,
                        field_idx: fidx,
                        source: self.span(&uspan),
                    });
                    uty
                }
                LvalueStep::Index(aty, idx_slot, ispan) => {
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
            updated_slot = self.alloc_slot(&new_container_ty, span.clone())?;
            self.emit(InstructionV2::StoreLocal(updated_slot));
        }
        self.emit(InstructionV2::LoadLocal(updated_slot));
        self.emit(InstructionV2::StoreLocal(root_local.slot));
        self.emit(InstructionV2::LoadLocal(val_slot));
        Ok(leaf_ty)
    }
}

// --- bitfield ---
impl<'a> BodyLowerer<'a, '_, '_> {
    /// Lower `ptr->bitfield = value` / `ptr->bitfield op= value`; returns
    /// `None` when the left-hand side is not a bit-field arrow access.
    fn lower_bitfield_arrow_assignment(
        &mut self,
        lhs: &Expr,
        compound: Option<BinOp>,
        rhs: &Expr,
        span: &Range<usize>,
    ) -> C11Result<Option<C11Type>> {
        let Expr::Arrow(base, fname, aspan) = lhs else {
            return Ok(None);
        };
        let bf_info = match self.infer_generic_ctrl_type(base) {
            Ok(C11Type::Pointer { target, .. }) => match *target {
                C11Type::Struct(sid) => {
                    self.env
                        .resolve_member_path(false, sid, fname)
                        .and_then(|path| {
                            if path.len() == 1 {
                                let (u, aid, fi, ref fty) = path[0];
                                if !u && self.env.structs[aid].fields[fi].bitfield.is_some() {
                                    return Some((aid, fi, fty.clone()));
                                }
                            }
                            None
                        })
                }
                _ => None,
            },
            _ => None,
        };
        let Some((sid, fidx, fty)) = bf_info else {
            return Ok(None);
        };
        self.check_null_pointer_deref(base, aspan)?;
        let pty = self.lower_expr_decayed(base)?;
        let C11Type::Pointer { quals, .. } = pty else {
            unreachable!()
        };
        if quals.is_const {
            return Err(c11_error(
                self.file,
                lhs.span(),
                "E-TYPE-CONST-WRITE",
                "type_check",
                "cannot assign to const-qualified bit-field",
            ));
        }
        let ptr_ir = self.env.intern_ir(&pty);
        let ptr_slot = self.alloc_slot(&pty, base.span())?;
        self.emit(InstructionV2::StoreLocal(ptr_slot));
        let struct_ir = self.env.structs[sid].ir_id;
        let val_slot = self.alloc_slot(&fty, span.clone())?;
        if let Some(op) = compound {
            let old_ty = fty.clone();
            let old_slot = self.alloc_slot(&old_ty, span.clone())?;
            self.emit(InstructionV2::LoadLocal(ptr_slot));
            self.emit(InstructionV2::LoadPtrAt {
                ptr_ty: ptr_ir,
                volatile: quals.is_volatile,
                atomic: quals.is_atomic,
                source: self.span(aspan),
            });
            self.emit(InstructionV2::ProjectField {
                ty: struct_ir,
                field_idx: fidx,
            });
            self.emit(InstructionV2::StoreLocal(old_slot));
            let rty = self.lower_expr_decayed(rhs)?;
            let rslot = self.alloc_slot(&rty, rhs.span())?;
            self.emit(InstructionV2::StoreLocal(rslot));
            let common = C11Type::usual_arith_conv(&old_ty, &rty, self.env);
            self.emit(InstructionV2::LoadLocal(old_slot));
            self.emit_implicit_convert(&old_ty, &common, span)?;
            self.emit(InstructionV2::LoadLocal(rslot));
            self.emit_implicit_convert(&rty, &common, &rhs.span())?;
            let iop = match op {
                BinOp::Add => IntOp::Add,
                BinOp::Sub => IntOp::Sub,
                BinOp::Mul => IntOp::Mul,
                BinOp::Div => IntOp::Div,
                BinOp::Rem => IntOp::Rem,
                BinOp::Shl => IntOp::Shl,
                BinOp::Shr => IntOp::Shr,
                BinOp::BitAnd => IntOp::BitAnd,
                BinOp::BitXor => IntOp::BitXor,
                BinOp::BitOr => IntOp::BitOr,
                _ => unreachable!(),
            };
            let cir = self.env.intern_ir(&common);
            let ovf = self.int_overflow(&common);
            self.emit(InstructionV2::IntOpAt {
                ty: cir,
                op: iop,
                overflow: ovf,
                source: self.span(span),
            });
            self.emit_implicit_convert(&common, &fty, span)?;
        } else {
            self.lower_expr_converted(rhs, &fty)?;
        }
        self.emit(InstructionV2::StoreLocal(val_slot));
        self.emit(InstructionV2::LoadLocal(ptr_slot));
        self.emit(InstructionV2::LoadLocal(ptr_slot));
        self.emit(InstructionV2::LoadPtrAt {
            ptr_ty: ptr_ir,
            volatile: quals.is_volatile,
            atomic: quals.is_atomic,
            source: self.span(aspan),
        });
        self.emit(InstructionV2::LoadLocal(val_slot));
        self.emit(InstructionV2::SetField {
            ty: struct_ir,
            field_idx: fidx,
        });
        self.emit(InstructionV2::StorePtrAt {
            ptr_ty: ptr_ir,
            volatile: quals.is_volatile,
            atomic: quals.is_atomic,
            source: self.span(span),
        });
        self.emit(InstructionV2::LoadLocal(val_slot));
        Ok(Some(fty))
    }
}

// --- lower_binary ---
impl<'a> BodyLowerer<'a, '_, '_> {
    fn lower_binary(
        &mut self,
        op: BinOp,
        left: &Expr,
        right: &Expr,
        span: &Range<usize>,
    ) -> C11Result<C11Type> {
        let lty = self.lower_expr_decayed(left)?;
        let spilled_left = if self.current.is_some() && right.can_branch() && !lty.is_poisoned() {
            let slot = self.alloc_slot(&lty, left.span())?;
            self.emit(InstructionV2::StoreLocal(slot));
            Some(slot)
        } else {
            None
        };
        let rty = self.lower_expr_decayed(right)?;
        if lty.is_poisoned() || rty.is_poisoned() {
            self.record_suppressed_once();
            return Ok(C11Type::Error);
        }
        let spilled_right = if spilled_left.is_some() {
            let slot = self.alloc_slot(&rty, right.span())?;
            self.emit(InstructionV2::StoreLocal(slot));
            Some(slot)
        } else {
            None
        };

        if let Some(ty) =
            self.lower_func_ptr_compare(op, &lty, &rty, spilled_left, spilled_right, span)?
        {
            return Ok(ty);
        }
        if let Some(ty) = self.lower_pointer_binary(
            op,
            &lty,
            &rty,
            left,
            right,
            spilled_left,
            spilled_right,
            span,
        )? {
            return Ok(ty);
        }
        if matches!(op, BinOp::Shl | BinOp::Shr) {
            return self.lower_shift(
                op,
                &lty,
                &rty,
                left,
                right,
                spilled_left,
                spilled_right,
                span,
            );
        }

        if matches!(
            op,
            BinOp::Rem | BinOp::BitAnd | BinOp::BitXor | BinOp::BitOr
        ) && (!lty.is_integer() || !rty.is_integer())
        {
            return Err(c11_error(
                self.file,
                span.clone(),
                "E-TYPE-OPERATOR",
                "type_check",
                "operator requires integer operands",
            ));
        }
        if !lty.is_arithmetic() || !rty.is_arithmetic() {
            return Err(c11_error(
                self.file,
                span.clone(),
                "E-TYPE-OPERATOR",
                "type_check",
                "operator requires arithmetic operands",
            ));
        }

        let common = C11Type::usual_arith_conv(&lty, &rty, self.env);
        // 1. Static divide/remainder by constant zero -> E-CHECK-DIV-ZERO
        if matches!(op, BinOp::Div | BinOp::Rem)
            && common.is_integer()
            && right.const_int_value(self.env) == Some(0)
        {
            let mut err = c11_error(
                self.file,
                span.clone(),
                "E-CHECK-DIV-ZERO",
                "type_check",
                "compile-time integer division or remainder by zero",
            );
            err.anchor = Some(format!("fn:{}/div_zero:{}", self.function, span.start));
            if self.in_recovery_mode() {
                self.push_diag(err);
            } else {
                return Err(err);
            }
        }
        // 2. Static signed constant integer overflow -> E-CHECK-CONST-OVERFLOW
        if matches!(op, BinOp::Add | BinOp::Sub | BinOp::Mul) {
            if let (Some((cw, true)), Some(lv), Some(rv)) = (
                common.int_info(self.env),
                left.const_int_value(self.env),
                right.const_int_value(self.env),
            ) {
                let exact = match op {
                    BinOp::Add => lv.checked_add(rv),
                    BinOp::Sub => lv.checked_sub(rv),
                    BinOp::Mul => lv.checked_mul(rv),
                    _ => None,
                };
                let (min, max) = int_width_bounds(cw.bits(), true);
                if exact.is_none_or(|v| v < min || v > max) {
                    let cname = self.env.display_name(&common);
                    let mut err = c11_error(
                        self.file,
                        span.clone(),
                        "E-CHECK-CONST-OVERFLOW",
                        "type_check",
                        format!("constant integer expression overflows signed type `{cname}`"),
                    );
                    err.anchor = Some(format!("fn:{}/const_ovf:{}", self.function, span.start));
                    if self.in_recovery_mode() {
                        self.push_diag(err);
                    } else {
                        return Err(err);
                    }
                }
            }
        }
        // 3. Signed vs unsigned comparison warning -> W-C11-SIGN-COMPARE (non-negative literals exempt)
        if matches!(
            op,
            BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge
        ) && self.in_recovery_mode()
        {
            if let (Some((_, ls)), Some((_, rs))) = (lty.int_info(self.env), rty.int_info(self.env))
            {
                if ls != rs && lty != C11Type::Bool && rty != C11Type::Bool {
                    let signed_nonneg_lit = if ls {
                        left.const_int_value(self.env).is_some_and(|v| v >= 0)
                    } else {
                        right.const_int_value(self.env).is_some_and(|v| v >= 0)
                    };
                    if !signed_nonneg_lit {
                        let ls_name = self.env.display_name(&lty);
                        let rs_name = self.env.display_name(&rty);
                        let mut w = Diagnostic::warning_with_span(
                            "W-C11-SIGN-COMPARE",
                            "type_check",
                            format!(
                                "comparison between signed and unsigned integer types (`{ls_name}` and `{rs_name}`)"
                            ),
                            self.span(span),
                            "convert both operands to the same signedness explicitly",
                        );
                        w.anchor = Some(format!("fn:{}/sign_cmp:{}", self.function, span.start));
                        self.push_warning(w);
                    }
                }
            }
        }
        if matches!(op, BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge) && common.is_complex() {
            return Err(c11_error(
                self.file,
                span.clone(),
                "E-TYPE-OPERATOR",
                "type_check",
                "ordering comparison is not defined on complex numbers",
            ));
        }

        if let (Some(sl), Some(sr)) = (spilled_left, spilled_right) {
            self.emit(InstructionV2::LoadLocal(sl));
            self.emit_implicit_convert(&lty, &common, &left.span())?;
            self.emit(InstructionV2::LoadLocal(sr));
            self.emit_implicit_convert(&rty, &common, &right.span())?;
        } else if lty != common {
            let sr = self.alloc_slot(&rty, right.span())?;
            self.emit(InstructionV2::StoreLocal(sr));
            self.emit_implicit_convert(&lty, &common, &left.span())?;
            self.emit(InstructionV2::LoadLocal(sr));
            self.emit_implicit_convert(&rty, &common, &right.span())?;
        } else {
            self.emit_implicit_convert(&rty, &common, &right.span())?;
        }

        self.emit_common_binary(op, common, span)
    }
}

// --- common_op ---
impl<'a> BodyLowerer<'a, '_, '_> {
    fn emit_common_binary(
        &mut self,
        op: BinOp,
        common: C11Type,
        span: &Range<usize>,
    ) -> C11Result<C11Type> {
        match op {
            BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => {
                let cmp = match op {
                    BinOp::Eq => CompareOpV2::Eq,
                    BinOp::Ne => CompareOpV2::Ne,
                    BinOp::Lt => CompareOpV2::Lt,
                    BinOp::Le => CompareOpV2::Le,
                    BinOp::Gt => CompareOpV2::Gt,
                    BinOp::Ge => CompareOpV2::Ge,
                    _ => unreachable!(),
                };
                let ir_ty = self.env.intern_ir(&common);
                let bool_id = self.env.table.bool_id();
                let i32_id = self.env.table.i32_id();
                self.emit(InstructionV2::CompareAt {
                    ty: ir_ty,
                    op: cmp,
                    source: self.span(span),
                });
                self.emit(InstructionV2::CastAt {
                    from: bool_id,
                    to: i32_id,
                    mode: CastMode::BoolToInt,
                    source: self.span(span),
                });
                Ok(C11Type::Int)
            }
            _ => {
                let ir_ty = self.env.intern_ir(&common);
                if common.is_complex() {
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
                        source: self.span(span),
                    });
                } else if common.is_real_float() {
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
                        source: self.span(span),
                    });
                } else {
                    let iop = match op {
                        BinOp::Add => IntOp::Add,
                        BinOp::Sub => IntOp::Sub,
                        BinOp::Mul => IntOp::Mul,
                        BinOp::Div => IntOp::Div,
                        BinOp::Rem => IntOp::Rem,
                        BinOp::BitAnd => IntOp::BitAnd,
                        BinOp::BitXor => IntOp::BitXor,
                        BinOp::BitOr => IntOp::BitOr,
                        _ => unreachable!(),
                    };
                    let ovf = self.int_overflow(&common);
                    self.emit(InstructionV2::IntOpAt {
                        ty: ir_ty,
                        op: iop,
                        overflow: ovf,
                        source: self.span(span),
                    });
                    if let Some((bits, signed)) = common.bitint_width() {
                        self.emit_bitint_mask(bits, signed, span);
                    }
                }
                Ok(common)
            }
        }
    }
}

// --- func_ptr_compare ---
impl<'a> BodyLowerer<'a, '_, '_> {
    #[allow(clippy::too_many_arguments)]
    fn lower_func_ptr_compare(
        &mut self,
        op: BinOp,
        lty: &C11Type,
        rty: &C11Type,
        spilled_left: Option<usize>,
        spilled_right: Option<usize>,
        span: &Range<usize>,
    ) -> C11Result<Option<C11Type>> {
        if !(matches!(op, BinOp::Eq | BinOp::Ne)
            && ((matches!(lty, C11Type::FuncPtr { .. }) && matches!(rty, C11Type::FuncPtr { .. }))
                || (matches!(lty, C11Type::FuncPtr { .. })
                    && matches!(rty, C11Type::Pointer { target, .. } if **target == C11Type::Void))
                || (matches!(rty, C11Type::FuncPtr { .. })
                    && matches!(lty, C11Type::Pointer { target, .. } if **target == C11Type::Void))))
        {
            return Ok(None);
        }
        if let (Some(sl), Some(sr)) = (spilled_left, spilled_right) {
            self.emit(InstructionV2::LoadLocal(sl));
            self.emit(InstructionV2::LoadLocal(sr));
        }
        let fp_ty = if matches!(lty, C11Type::FuncPtr { .. }) {
            lty
        } else {
            rty
        };
        let fp_ir = self.env.intern_ir(fp_ty);
        if matches!(lty, C11Type::FuncPtr { .. }) && matches!(rty, C11Type::FuncPtr { .. }) {
            // Both operands are already FuncPtr of compatible type
        } else if matches!(lty, C11Type::FuncPtr { .. }) {
            // Stack: [fp, void_null] -> replace void_null with ConstNull(fp_ir)
            self.emit(InstructionV2::Drop);
            self.emit(InstructionV2::ConstNull(fp_ir));
        } else {
            // Stack: [void_null, fp] -> spill fp, drop void_null, push ConstNull(fp_ir), load fp
            let tmp = self.alloc_slot(fp_ty, span.clone())?;
            self.emit(InstructionV2::StoreLocal(tmp));
            self.emit(InstructionV2::Drop);
            self.emit(InstructionV2::ConstNull(fp_ir));
            self.emit(InstructionV2::LoadLocal(tmp));
        }
        let bool_id = self.env.table.bool_id();
        let i32_id = self.env.table.i32_id();
        self.emit(InstructionV2::CompareAt {
            ty: fp_ir,
            op: if op == BinOp::Eq {
                CompareOpV2::Eq
            } else {
                CompareOpV2::Ne
            },
            source: self.span(span),
        });
        self.emit(InstructionV2::CastAt {
            from: bool_id,
            to: i32_id,
            mode: CastMode::BoolToInt,
            source: self.span(span),
        });
        Ok(Some(C11Type::Int))
    }
}

// --- pointer_ops ---
impl<'a> BodyLowerer<'a, '_, '_> {
    #[allow(clippy::too_many_arguments)]
    fn lower_pointer_binary(
        &mut self,
        op: BinOp,
        lty: &C11Type,
        rty: &C11Type,
        left: &Expr,
        right: &Expr,
        spilled_left: Option<usize>,
        spilled_right: Option<usize>,
        span: &Range<usize>,
    ) -> C11Result<Option<C11Type>> {
        if !(matches!(lty, C11Type::Pointer { .. } | C11Type::Nullptr)
            || matches!(rty, C11Type::Pointer { .. } | C11Type::Nullptr))
        {
            return Ok(None);
        }
        if let (Some(sl), Some(sr)) = (spilled_left, spilled_right) {
            self.emit(InstructionV2::LoadLocal(sl));
            self.emit(InstructionV2::LoadLocal(sr));
        }
        match op {
            BinOp::Add if matches!(lty, C11Type::Pointer { .. }) && rty.is_integer() => {
                if matches!(lty, C11Type::Pointer { target, .. } if **target == C11Type::Void) {
                    return Err(c11_error(
                        self.file,
                        span.clone(),
                        "E-TYPE-PTR-ARITH",
                        "type_check",
                        "pointer arithmetic is disallowed on void*",
                    ));
                }
                let pir = self.env.intern_ir(lty);
                self.emit(InstructionV2::PtrAddAt {
                    ptr_ty: pir,
                    source: self.span(span),
                });
                Ok(Some(lty.clone()))
            }
            BinOp::Add if matches!(rty, C11Type::Pointer { .. }) && lty.is_integer() => {
                // C11 6.5.6: i + p is equivalent to p + i. The stack holds
                // [int, ptr]; spill both slots and reload as [ptr, int] so
                // PtrAddAt sees the pointer below the offset.
                if matches!(rty, C11Type::Pointer { target, .. } if **target == C11Type::Void) {
                    return Err(c11_error(
                        self.file,
                        span.clone(),
                        "E-TYPE-PTR-ARITH",
                        "type_check",
                        "pointer arithmetic is disallowed on void*",
                    ));
                }
                let lslot = self.alloc_slot(lty, left.span())?;
                self.emit(InstructionV2::StoreLocal(lslot));
                let rslot = self.alloc_slot(rty, right.span())?;
                self.emit(InstructionV2::StoreLocal(rslot));
                self.emit(InstructionV2::LoadLocal(rslot));
                self.emit(InstructionV2::LoadLocal(lslot));
                let pir = self.env.intern_ir(rty);
                self.emit(InstructionV2::PtrAddAt {
                    ptr_ty: pir,
                    source: self.span(span),
                });
                Ok(Some(rty.clone()))
            }
            BinOp::Sub if matches!(lty, C11Type::Pointer { .. }) && rty.is_integer() => {
                if matches!(lty, C11Type::Pointer { target, .. } if **target == C11Type::Void) {
                    return Err(c11_error(
                        self.file,
                        span.clone(),
                        "E-TYPE-PTR-ARITH",
                        "type_check",
                        "pointer arithmetic is disallowed on void*",
                    ));
                }
                let pir = self.env.intern_ir(lty);
                let r_ir = self.env.intern_ir(rty);
                let i64_id = self.env.table.i64_id();
                if r_ir != i64_id {
                    self.emit(InstructionV2::CastAt {
                        from: r_ir,
                        to: i64_id,
                        mode: CastMode::IntToInt,
                        source: self.span(&right.span()),
                    });
                }
                self.emit(InstructionV2::IntOpAt {
                    ty: i64_id,
                    op: IntOp::Neg,
                    overflow: OverflowMode::Checked,
                    source: self.span(span),
                });
                self.emit(InstructionV2::PtrAddAt {
                    ptr_ty: pir,
                    source: self.span(span),
                });
                Ok(Some(lty.clone()))
            }
            BinOp::Sub
                if matches!(lty, C11Type::Pointer { .. })
                    && matches!(rty, C11Type::Pointer { .. }) =>
            {
                if matches!(lty, C11Type::Pointer { target, .. } if **target == C11Type::Void) {
                    return Err(c11_error(
                        self.file,
                        span.clone(),
                        "E-TYPE-PTR-ARITH",
                        "type_check",
                        "cannot subtract void* pointers",
                    ));
                }
                let pir = self.env.intern_ir(lty);
                let rir = self.env.intern_ir(rty);
                if pir != rir {
                    self.emit(InstructionV2::CastAt {
                        from: rir,
                        to: pir,
                        mode: CastMode::PtrToPtr,
                        source: self.span(span),
                    });
                }
                self.emit(InstructionV2::PtrDiffAt {
                    ptr_ty: pir,
                    source: self.span(span),
                });
                Ok(Some(C11Type::Long))
            }
            BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => {
                let mut cmp_ir = self.env.intern_ir(lty);
                let rir = self.env.intern_ir(rty);
                if matches!(lty, C11Type::Pointer { .. } | C11Type::Nullptr)
                    && rty.is_integer()
                    && right.const_int_value(self.env) == Some(0)
                {
                    self.emit(InstructionV2::Drop);
                    self.emit(InstructionV2::ConstNull(cmp_ir));
                } else if matches!(rty, C11Type::Pointer { .. } | C11Type::Nullptr)
                    && lty.is_integer()
                    && left.const_int_value(self.env) == Some(0)
                {
                    let rslot = self.alloc_slot(rty, right.span())?;
                    self.emit(InstructionV2::StoreLocal(rslot));
                    self.emit(InstructionV2::Drop);
                    self.emit(InstructionV2::ConstNull(rir));
                    self.emit(InstructionV2::LoadLocal(rslot));
                    cmp_ir = rir;
                } else if cmp_ir != rir {
                    self.emit(InstructionV2::CastAt {
                        from: rir,
                        to: cmp_ir,
                        mode: CastMode::PtrToPtr,
                        source: self.span(span),
                    });
                }
                let cmp = match op {
                    BinOp::Eq => CompareOpV2::Eq,
                    BinOp::Ne => CompareOpV2::Ne,
                    BinOp::Lt => CompareOpV2::Lt,
                    BinOp::Le => CompareOpV2::Le,
                    BinOp::Gt => CompareOpV2::Gt,
                    BinOp::Ge => CompareOpV2::Ge,
                    _ => unreachable!(),
                };
                let bool_id = self.env.table.bool_id();
                let i32_id = self.env.table.i32_id();
                self.emit(InstructionV2::CompareAt {
                    ty: cmp_ir,
                    op: cmp,
                    source: self.span(span),
                });
                self.emit(InstructionV2::CastAt {
                    from: bool_id,
                    to: i32_id,
                    mode: CastMode::BoolToInt,
                    source: self.span(span),
                });
                Ok(Some(C11Type::Int))
            }
            _ => Err(c11_error(
                self.file,
                span.clone(),
                "E-TYPE-PTR-ARITH",
                "type_check",
                "invalid binary operator on pointer operands",
            )),
        }
    }
}

// --- shift ---
impl<'a> BodyLowerer<'a, '_, '_> {
    #[allow(clippy::too_many_arguments)]
    fn lower_shift(
        &mut self,
        op: BinOp,
        lty: &C11Type,
        rty: &C11Type,
        left: &Expr,
        right: &Expr,
        spilled_left: Option<usize>,
        spilled_right: Option<usize>,
        span: &Range<usize>,
    ) -> C11Result<C11Type> {
        if !lty.is_integer() || !rty.is_integer() {
            return Err(c11_error(
                self.file,
                span.clone(),
                "E-TYPE-OPERATOR",
                "type_check",
                "shift requires integer operands",
            ));
        }
        let pl = lty.integer_promotion(self.env);
        let pr = rty.integer_promotion(self.env);
        let r_tmp = if let Some(sr) = spilled_right {
            sr
        } else {
            let s = self.alloc_slot(rty, right.span())?;
            self.emit(InstructionV2::StoreLocal(s));
            s
        };
        if let Some(sl) = spilled_left {
            self.emit(InstructionV2::LoadLocal(sl));
        }
        self.emit_implicit_convert(lty, &pl, &left.span())?;
        self.emit(InstructionV2::LoadLocal(r_tmp));
        self.emit_implicit_convert(rty, &pr, &right.span())?;
        let ir_ty = self.env.intern_ir(&pl);
        let ovf = self.int_overflow(&pl);
        self.emit(InstructionV2::IntOpAt {
            ty: ir_ty,
            op: if op == BinOp::Shl {
                IntOp::Shl
            } else {
                IntOp::Shr
            },
            overflow: ovf,
            source: self.span(span),
        });
        Ok(pl)
    }
}

// --- lower_branch_hint_fn ---
// GNU branch-hint builtins (`__builtin_expect`, `__builtin_unreachable`),
// split out of `lower_call.rs` to keep that dispatcher within budget.

impl<'a> BodyLowerer<'a, '_, '_> {
    /// `__builtin_expect(a, b)` folds to `a` — `b` is a pure compile-time
    /// branch-prediction hint and is never evaluated — and
    /// `__builtin_unreachable()` produces no value and no code.
    fn lower_branch_hint_builtin(
        &mut self,
        name: &str,
        args: &[Expr],
        span: &Range<usize>,
    ) -> C11Result<C11Type> {
        if name == "__builtin_expect" {
            let Some(first) = args.first() else {
                return Err(c11_error(
                    self.file,
                    span.clone(),
                    "E-C11-CALL-TYPE",
                    "type_check",
                    "__builtin_expect requires an operand",
                ));
            };
            return self.lower_expr(first);
        }
        Ok(C11Type::Int)
    }
}

// --- lower_call ---
impl<'a> BodyLowerer<'a, '_, '_> {
    /// c11-native/0.5 kernel builtins (include/linux/compiler.h):
    fn lower_call(
        &mut self,
        callee: &Expr,
        args: &[Expr],
        span: &Range<usize>,
    ) -> C11Result<C11Type> {
        if let Expr::Var(name, nspan) = callee {
            if self.find_local(name).is_none() {
                if self.in_recovery_mode()
                    && self.env.fn_attrs.get(name).is_some_and(|a| a.deprecated)
                {
                    let mut w = Diagnostic::warning_with_span(
                        "W-C23-DEPRECATED",
                        "type_check",
                        format!("use of `[[deprecated]]` function `{name}`"),
                        self.span(nspan),
                        format!("migrate away from deprecated function `{name}`"),
                    );
                    w.anchor = Some(format!(
                        "fn:{}/deprecated:{name}:{}",
                        self.function, nspan.start
                    ));
                    self.push_warning(w);
                }
                if self.env.mode == CStandardMode::C11Native
                    && matches!(name.as_str(), "__builtin_expect" | "__builtin_unreachable")
                {
                    return self.lower_branch_hint_builtin(name, args, span);
                }
                let Some(sig) = self.visible.get(name) else {
                    return Err(c11_error(
                        self.file,
                        nspan.clone(),
                        "E-C11-DECLARATION",
                        "type_check",
                        format!("function {name} is not declared at this point"),
                    ));
                };
                if sig.is_variadic
                    && matches!(name.as_str(), "printf" | "sprintf" | "sscanf" | "fprintf")
                {
                    return self.lower_variadic_stdio_call(name, args, span);
                }
                if sig.is_variadic {
                    return Err(c11_error(
                        self.file,
                        nspan.clone(),
                        "E-ABI-VARARGS-UNSUPPORTED",
                        "link",
                        format!(
                            "variadic function '{name}' cannot cross the C ABI boundary: \
                             IR v2 cannot express varargs (ABI-CC-07); call a fixed-arity shim instead"
                        ),
                    ));
                }
                if sig.params.len() != args.len() {
                    let mut err = c11_error(
                        self.file,
                        span.clone(),
                        "E-C11-CALL-TYPE",
                        "type_check",
                        "argument count does not match function declaration",
                    );
                    err.expected = Some(Box::new(sig.params.len().into()));
                    err.actual = Some(Box::new(args.len().into()));
                    if let Some(sp) = self.symbols.spans.get(name) {
                        err.related.push(RelatedSpan::new(
                            sp.file.clone(),
                            sp.start,
                            sp.end,
                            "function declared here",
                        ));
                    }
                    return Err(err);
                }
                if let Some(&callee_idx) = self.symbols.indices.get(name) {
                    self.lower_call_args(args, &sig.params)?;
                    if let Some(facts) = self.facts.as_deref_mut() {
                        facts.call(self.file, nspan, self.function, name);
                    }
                    self.emit(InstructionV2::CallDirect {
                        function: callee_idx,
                    });
                    return Ok(sig.return_type.clone());
                }
                if let Some(&import_idx) = self.symbols.extern_imports.and_then(|map| map.get(name))
                {
                    self.lower_call_args(args, &sig.params)?;
                    if let Some(facts) = self.facts.as_deref_mut() {
                        facts.call(self.file, nspan, self.function, name);
                    }
                    self.emit(InstructionV2::CallExtern { import_idx });
                    return Ok(sig.return_type.clone());
                }
                return Err(c11_error(
                    self.file,
                    span.clone(),
                    "E-C11-UNDEFINED-FUNCTION",
                    "type_check",
                    format!("function {name} has no definition"),
                ));
            }
        }
        let callee_ty = self.lower_expr(callee)?;
        // C11 6.5.2.2p1: "pointer to function returning T" adjusts to its pointed-to type.
        let fptr_ty = match callee_ty {
            ty @ C11Type::FuncPtr { .. } => ty,
            C11Type::Pointer { target, .. } if matches!(*target, C11Type::FuncPtr { .. }) => {
                *target
            }
            _ => {
                return Err(c11_error(
                    self.file,
                    callee.span(),
                    "E-C11-TYPE",
                    "type_check",
                    "called object is not a function or function pointer",
                ));
            }
        };
        let C11Type::FuncPtr {
            params,
            return_type,
        } = fptr_ty.clone()
        else {
            unreachable!("callee normalized to FuncPtr above");
        };
        if params.len() != args.len() {
            return Err(c11_error(
                self.file,
                span.clone(),
                "E-C11-CALL-TYPE",
                "type_check",
                "argument count does not match function pointer signature",
            ));
        }
        let fn_slot = self.alloc_slot(&fptr_ty, callee.span())?;
        self.emit(InstructionV2::StoreLocal(fn_slot));
        let mut arg_slots = Vec::with_capacity(args.len());
        for (arg, pty) in args.iter().zip(&params) {
            self.lower_expr_converted(arg, pty)?;
            let s = self.alloc_slot(pty, arg.span())?;
            self.emit(InstructionV2::StoreLocal(s));
            arg_slots.push(s);
        }
        self.emit(InstructionV2::LoadLocal(fn_slot));
        for s in arg_slots {
            self.emit(InstructionV2::LoadLocal(s));
        }
        let func_ir = self.env.intern_ir(&fptr_ty);
        self.emit(InstructionV2::CallIndirectAt {
            func_ty: func_ir,
            source: self.span(span),
        });
        Ok(*return_type)
    }
}

// --- lower_expr ---
impl<'a> BodyLowerer<'a, '_, '_> {
    fn lower_expr(&mut self, expr: &Expr) -> C11Result<C11Type> {
        match expr {
            Expr::IntLit(..)
            | Expr::FloatLit(..)
            | Expr::StringLit(..)
            | Expr::BoolLit(..)
            | Expr::Nullptr(..)
            | Expr::Null(..) => self.lower_literal_expr(expr),
            Expr::CompoundLiteral(..) => self.lower_aggregate_expr(expr),
            Expr::Generic { .. }
            | Expr::SizeofType(..)
            | Expr::SizeofValue(..)
            | Expr::AlignofType(..)
            | Expr::Cast(..) => self.lower_type_op_expr(expr),
            Expr::Var(..) | Expr::AddrOf(..) | Expr::Deref(..) => self.lower_access_expr(expr),
            Expr::Arrow(..) | Expr::Field(..) => self.lower_member_expr(expr),
            Expr::Index(..) => self.lower_index_expr(expr),
            Expr::StatementExpression { body, span } => self.lower_stmt_expr(body, span),
            _ => self.lower_sequence_expr(expr),
        }
    }
}

// --- access ---
impl<'a> BodyLowerer<'a, '_, '_> {
    fn lower_access_expr(&mut self, expr: &Expr) -> C11Result<C11Type> {
        match expr {
            Expr::Var(name, span) => {
                if let Some(local) = self.find_local(name) {
                    if let Some(facts) = self.facts.as_deref_mut() {
                        facts.local(self.file, span, &local.declaration);
                    }
                    if local.ty.is_poisoned() {
                        self.last_poison_root = local.poison_root.clone();
                        return Ok(C11Type::Error);
                    }
                    if let Some(lm) = self.find_local_mut(name) {
                        lm.read_count += 1;
                    }
                    if local.init != InitState::Initialized && !local.is_static_or_global {
                        let msg = if local.init == InitState::MaybeInit {
                            format!("variable `{name}` may be uninitialized when used here")
                        } else {
                            format!("use of uninitialized local variable `{name}`")
                        };
                        let mut err = c11_error(
                            self.file,
                            span.clone(),
                            "E-CHECK-UNINIT-READ",
                            "type_check",
                            msg,
                        );
                        err.anchor = Some(format!("fn:{}/uninit:{name}", self.function));
                        err.related.push(
                            RelatedSpan::new(
                                self.file,
                                local.declaration.start,
                                local.declaration.end,
                                format!("variable `{name}` declared without initializer here"),
                            )
                            .with_kind("declaration"),
                        );
                        if let Some(bsp) = &local.uninit_branch_span {
                            err.related.push(
                                RelatedSpan::new(
                                    self.file,
                                    bsp.start,
                                    bsp.end,
                                    "branch does not initialize variable on all paths",
                                )
                                .with_kind("branch"),
                            );
                        }
                        if let Some(lm) = self.find_local_mut(name) {
                            lm.init = InitState::Initialized;
                        }
                        if self.in_recovery_mode() {
                            self.push_diag(err);
                        } else {
                            return Err(err);
                        }
                    }
                    if local.is_stack_cell {
                        self.emit(InstructionV2::LoadLocal(local.slot));
                        let ptr_ir = self.env.ptr_ir_for(&local.ty, Qualifiers::default());
                        self.emit(InstructionV2::LoadPtrAt {
                            ptr_ty: ptr_ir,
                            volatile: local.quals.is_volatile,
                            atomic: local.quals.is_atomic,
                            source: self.span(span),
                        });
                    } else {
                        self.emit(InstructionV2::LoadLocal(local.slot));
                    }
                    return Ok(local.ty);
                }
                if let Some((ty, val)) = self
                    .env
                    .enum_consts
                    .get(name)
                    .or_else(|| self.env.constexpr_vals.get(name))
                    .cloned()
                {
                    let ir_ty = self.env.intern_ir(&ty);
                    self.emit(InstructionV2::ConstInt {
                        ty: ir_ty,
                        bits: val as u64,
                    });
                    return Ok(ty);
                }
                if let Some(sig) = self.visible.get(name) {
                    if let Some(&fidx) = self
                        .symbols
                        .indices
                        .get(name)
                        .or_else(|| self.symbols.extern_thunks.and_then(|t| t.get(name)))
                    {
                        let fptr = C11Type::FuncPtr {
                            params: sig.params.clone(),
                            return_type: Box::new(sig.return_type.clone()),
                        };
                        let ir_ty = self.env.intern_ir(&fptr);
                        self.emit(InstructionV2::ConstFunc {
                            ty: ir_ty,
                            function: fidx,
                        });
                        return Ok(fptr);
                    }
                }
                let mut err = c11_error(
                    self.file,
                    span.clone(),
                    "E-C11-DECLARATION",
                    "type_check",
                    format!("unknown identifier {name}"),
                );
                err.anchor = Some(format!("fn:{}/ident:{name}", self.function));
                self.attach_ident_typo_help(name, &mut err);
                if self.in_recovery_mode() {
                    let fp = self.push_diag(err);
                    self.last_poison_root = Some(fp);
                    self.cascade_recorded_in_expr = true;
                    return Ok(C11Type::Error);
                }
                Err(err)
            }
            Expr::AddrOf(inner, span) => self.lower_addr_of(inner, span),
            Expr::Deref(inner, span) => {
                self.check_null_pointer_deref(inner, span)?;
                let pty = self.lower_expr_decayed(inner)?;
                if pty.is_poisoned() {
                    self.record_suppressed_once();
                    return Ok(C11Type::Error);
                }
                match pty {
                    C11Type::Pointer { ref target, quals } => {
                        if **target == C11Type::Void {
                            return Err(c11_error(
                                self.file,
                                span.clone(),
                                "E-TYPE-INCOMPLETE",
                                "type_check",
                                "cannot dereference void*",
                            ));
                        }
                        let ptr_ir = self.env.intern_ir(&pty);
                        self.emit(InstructionV2::LoadPtrAt {
                            ptr_ty: ptr_ir,
                            volatile: quals.is_volatile,
                            atomic: quals.is_atomic,
                            source: self.span(span),
                        });
                        Ok((**target).clone())
                    }
                    C11Type::FuncPtr { .. } => Ok(pty),
                    _ => Err(c11_error(
                        self.file,
                        span.clone(),
                        "E-TYPE-OPERATOR",
                        "type_check",
                        "cannot dereference non-pointer type",
                    )),
                }
            }
            _ => unreachable!("this expression family is dispatched elsewhere"),
        }
    }
}

// --- aggregate ---
impl<'a> BodyLowerer<'a, '_, '_> {
    fn lower_aggregate_expr(&mut self, expr: &Expr) -> C11Result<C11Type> {
        match expr {
            Expr::CompoundLiteral(ty, init, span) => {
                if let C11Type::Array(elem, _) = ty {
                    let arr_ptr_ty = C11Type::Pointer {
                        target: Box::new(ty.clone()),
                        quals: Qualifiers::default(),
                    };
                    let arr_ptr_ir = self.env.intern_ir(&arr_ptr_ty);
                    let elem_ptr_ty = C11Type::Pointer {
                        target: elem.clone(),
                        quals: Qualifiers::default(),
                    };
                    let elem_ptr_ir = self.env.intern_ir(&elem_ptr_ty);
                    let cell_slot = self.alloc_slot(&arr_ptr_ty, span.clone())?;
                    self.emit(InstructionV2::StackAllocAt {
                        ptr_ty: arr_ptr_ir,
                        count_on_stack: false,
                        readonly: false,
                        source: self.span(span),
                    });
                    self.emit(InstructionV2::StoreLocal(cell_slot));
                    self.emit(InstructionV2::LoadLocal(cell_slot));
                    self.lower_initializer(init, ty, span)?;
                    self.emit(InstructionV2::StorePtrAt {
                        ptr_ty: arr_ptr_ir,
                        volatile: false,
                        atomic: false,
                        source: self.span(span),
                    });
                    self.emit(InstructionV2::LoadLocal(cell_slot));
                    self.emit(InstructionV2::CastAt {
                        from: arr_ptr_ir,
                        to: elem_ptr_ir,
                        mode: CastMode::PtrToPtr,
                        source: self.span(span),
                    });
                    Ok(elem_ptr_ty)
                } else {
                    self.lower_initializer(init, ty, span)?;
                    Ok(ty.clone())
                }
            }
            _ => unreachable!("this expression family is dispatched elsewhere"),
        }
    }
}

// --- index ---
impl<'a> BodyLowerer<'a, '_, '_> {
    fn lower_index_expr(&mut self, expr: &Expr) -> C11Result<C11Type> {
        match expr {
            Expr::Index(base, idx_expr, span) => {
                let is_vla_or_ptr = if let Expr::Var(name, _) = base.as_ref() {
                    self.find_local(name)
                        .is_some_and(|l| matches!(l.ty, C11Type::Pointer { .. } | C11Type::Vla(_)))
                } else {
                    false
                };
                if is_vla_or_ptr {
                    let elem_ptr = self.lower_addr_of(expr, span)?;
                    let C11Type::Pointer {
                        ref target, quals, ..
                    } = elem_ptr
                    else {
                        unreachable!()
                    };
                    let ptr_ir = self.env.intern_ir(&elem_ptr);
                    self.emit(InstructionV2::LoadPtrAt {
                        ptr_ty: ptr_ir,
                        volatile: quals.is_volatile,
                        atomic: quals.is_atomic,
                        source: self.span(span),
                    });
                    return Ok((**target).clone());
                }

                let base_ty = self.lower_expr(base)?;
                if base_ty.is_poisoned() {
                    self.record_suppressed_once();
                    return Ok(C11Type::Error);
                }
                match base_ty.clone() {
                    C11Type::Array(elem_ty, len) => {
                        if let Some(cidx) = idx_expr.const_int_value(self.env) {
                            if cidx < 0 || (cidx as u128) >= u128::from(len) {
                                let mut err = c11_error(
                                    self.file,
                                    idx_expr.span(),
                                    "E-CHECK-ARRAY-BOUNDS",
                                    "type_check",
                                    format!(
                                        "constant index {cidx} out of bounds for array length {len}"
                                    ),
                                );
                                if let Expr::Var(aname, _) = base.as_ref() {
                                    if let Some(aloc) = self.find_local(aname) {
                                        err.related.push(
                                            RelatedSpan::new(
                                                self.file,
                                                aloc.declaration.start,
                                                aloc.declaration.end,
                                                format!(
                                                    "array `{aname}` of length {len} declared here"
                                                ),
                                            )
                                            .with_kind("declaration"),
                                        );
                                    }
                                }
                                return Err(err);
                            }
                        }
                        let spilled_arr = if self.current.is_some() && idx_expr.can_branch() {
                            let s = self.alloc_slot(&base_ty, base.span())?;
                            self.emit(InstructionV2::StoreLocal(s));
                            Some(s)
                        } else {
                            None
                        };
                        let idx_ty = self.lower_expr(idx_expr)?;
                        if !idx_ty.is_integer() {
                            return Err(c11_error(
                                self.file,
                                idx_expr.span(),
                                "E-TYPE-INDEX",
                                "type_check",
                                "array index must have integer type",
                            ));
                        }
                        if matches!(idx_ty, C11Type::Enum(_)) {
                            let under = self.env.unwrap_enum(&idx_ty).clone();
                            self.emit_unwrap_enum(&idx_ty, &under);
                        }
                        if let Some(aslot) = spilled_arr {
                            let eff_idx_ty = if matches!(idx_ty, C11Type::Enum(_)) {
                                self.env.unwrap_enum(&idx_ty).clone()
                            } else {
                                idx_ty
                            };
                            let islot = self.alloc_slot(&eff_idx_ty, idx_expr.span())?;
                            self.emit(InstructionV2::StoreLocal(islot));
                            self.emit(InstructionV2::LoadLocal(aslot));
                            self.emit(InstructionV2::LoadLocal(islot));
                        }
                        let arr_ir = self.env.intern_ir(&base_ty);
                        self.emit(InstructionV2::IndexArrayAt {
                            ty: arr_ir,
                            source: self.span(&idx_expr.span()),
                        });
                        Ok(*elem_ty)
                    }
                    C11Type::Pointer { target, quals } => {
                        if *target == C11Type::Void {
                            return Err(c11_error(
                                self.file,
                                span.clone(),
                                "E-TYPE-PTR-ARITH",
                                "type_check",
                                "cannot subscript void*",
                            ));
                        }
                        let ptr_ir = self.env.intern_ir(&base_ty);
                        let spilled_ptr = if self.current.is_some() && idx_expr.can_branch() {
                            let s = self.alloc_slot(&base_ty, base.span())?;
                            self.emit(InstructionV2::StoreLocal(s));
                            Some(s)
                        } else {
                            None
                        };
                        let idx_ty = self.lower_expr(idx_expr)?;
                        if !idx_ty.is_integer() {
                            return Err(c11_error(
                                self.file,
                                idx_expr.span(),
                                "E-TYPE-INDEX",
                                "type_check",
                                "pointer subscript index must be integer",
                            ));
                        }
                        if let Some(pslot) = spilled_ptr {
                            let islot = self.alloc_slot(&idx_ty, idx_expr.span())?;
                            self.emit(InstructionV2::StoreLocal(islot));
                            self.emit(InstructionV2::LoadLocal(pslot));
                            self.emit(InstructionV2::LoadLocal(islot));
                        }
                        self.emit(InstructionV2::PtrAddAt {
                            ptr_ty: ptr_ir,
                            source: self.span(&idx_expr.span()),
                        });
                        self.emit(InstructionV2::LoadPtrAt {
                            ptr_ty: ptr_ir,
                            volatile: quals.is_volatile,
                            atomic: quals.is_atomic,
                            source: self.span(span),
                        });
                        Ok(*target)
                    }
                    _ => Err(c11_error(
                        self.file,
                        span.clone(),
                        "E-TYPE-INDEX",
                        "type_check",
                        "subscript requires an array or pointer operand",
                    )),
                }
            }
            _ => unreachable!("this expression family is dispatched elsewhere"),
        }
    }
}

// --- literal ---
impl<'a> BodyLowerer<'a, '_, '_> {
    fn lower_literal_expr(&mut self, expr: &Expr) -> C11Result<C11Type> {
        match expr {
            Expr::IntLit(ty, bits, _) => {
                let ir_ty = self.env.intern_ir(ty);
                self.emit(InstructionV2::ConstInt {
                    ty: ir_ty,
                    bits: *bits,
                });
                Ok(ty.clone())
            }
            Expr::FloatLit(ty, bits, is_imag, _) => {
                let ir_ty = self.env.intern_ir(ty);
                if *is_imag {
                    self.emit(InstructionV2::ConstComplex {
                        ty: ir_ty,
                        re_bits: 0,
                        im_bits: *bits,
                    });
                } else {
                    self.emit(InstructionV2::ConstFloat {
                        ty: ir_ty,
                        bits: *bits,
                    });
                }
                Ok(ty.clone())
            }
            Expr::StringLit(bytes, span) => {
                let total_len = bytes.len() + 1;
                let arr_ty = C11Type::Array(Box::new(C11Type::Char), total_len as u64);
                let arr_ir = self.env.intern_ir(&arr_ty);
                let arr_ptr_ty = C11Type::Pointer {
                    target: Box::new(arr_ty),
                    quals: Qualifiers::default(),
                };
                let arr_ptr_ir = self.env.intern_ir(&arr_ptr_ty);
                // C11 6.4.5p5: a string literal has type `char[N+1]`, so
                // after the decay below it yields plain `char *` (decision
                // 28a / C11 6.5.16.1p1). Read-only enforcement stays in the
                // VM via MarkReadonly: writing through the pointer is
                // undefined behavior in C, not a type error.
                let char_ptr = C11Type::Pointer {
                    target: Box::new(C11Type::Char),
                    quals: Qualifiers::default(),
                };
                let char_ptr_ir = self.env.intern_ir(&char_ptr);
                let char_ir = self.env.intern_ir(&C11Type::Char);
                let cell_slot = self.alloc_slot(&arr_ptr_ty, span.clone())?;
                self.emit(InstructionV2::HeapAllocAt {
                    ptr_ty: arr_ptr_ir,
                    count_on_stack: false,
                    source: self.span(span),
                });
                self.emit(InstructionV2::StoreLocal(cell_slot));
                self.emit(InstructionV2::LoadLocal(cell_slot));
                for &b in bytes.iter().chain(std::iter::once(&0u8)) {
                    self.emit(InstructionV2::ConstInt {
                        ty: char_ir,
                        bits: (b as i8) as u64,
                    });
                }
                self.emit(InstructionV2::MakeArray {
                    ty: arr_ir,
                    len: total_len as u64,
                });
                self.emit(InstructionV2::StorePtrAt {
                    ptr_ty: arr_ptr_ir,
                    volatile: false,
                    atomic: false,
                    source: self.span(span),
                });
                self.emit(InstructionV2::LoadLocal(cell_slot));
                self.emit(InstructionV2::MarkReadonly { ptr_ty: arr_ptr_ir });
                self.emit(InstructionV2::LoadLocal(cell_slot));
                self.emit(InstructionV2::CastAt {
                    from: arr_ptr_ir,
                    to: char_ptr_ir,
                    mode: CastMode::PtrToPtr,
                    source: self.span(span),
                });
                Ok(char_ptr)
            }
            Expr::BoolLit(b, _) => {
                self.emit(InstructionV2::ConstBool(*b));
                Ok(C11Type::Bool)
            }
            Expr::Nullptr(_) => {
                let ir = self.env.intern_ir(&C11Type::Nullptr);
                self.emit(InstructionV2::ConstNull(ir));
                Ok(C11Type::Nullptr)
            }
            Expr::Null(_) => {
                let void_ptr = C11Type::Pointer {
                    target: Box::new(C11Type::Void),
                    quals: Qualifiers::default(),
                };
                let ir = self.env.intern_ir(&void_ptr);
                self.emit(InstructionV2::ConstNull(ir));
                Ok(void_ptr)
            }
            _ => unreachable!("this expression family is dispatched elsewhere"),
        }
    }
}

// --- member ---
impl<'a> BodyLowerer<'a, '_, '_> {
    fn lower_member_expr(&mut self, expr: &Expr) -> C11Result<C11Type> {
        match expr {
            Expr::Arrow(base, fname, span) => {
                self.check_null_pointer_deref(base, span)?;
                // ISO C11 §6.7.2.1p18: flexible array member `ptr->flex` decays to `elem_ty *` at `(uint8_t*)ptr + flex_off`
                let flex_info = match self.infer_generic_ctrl_type(base) {
                    Ok(C11Type::Pointer { target, .. }) => match *target {
                        C11Type::Struct(sid) => self.env.structs[sid]
                            .flex_member
                            .as_ref()
                            .filter(|(n, _, _)| n == fname)
                            .map(|(_, elem_ty, off)| (elem_ty.clone(), *off)),
                        _ => None,
                    },
                    _ => None,
                };
                if let Some((elem_ty, flex_off)) = flex_info {
                    let pty = self.lower_expr_decayed(base)?;
                    let C11Type::Pointer { quals, .. } = pty else {
                        unreachable!()
                    };
                    let src_ir = self.env.intern_ir(&pty);
                    let byte_ptr_ty = C11Type::Pointer {
                        target: Box::new(C11Type::UChar),
                        quals,
                    };
                    let byte_ptr_ir = self.env.intern_ir(&byte_ptr_ty);
                    let out_ptr_ty = C11Type::Pointer {
                        target: Box::new(elem_ty),
                        quals,
                    };
                    let out_ptr_ir = self.env.intern_ir(&out_ptr_ty);
                    let i64_id = self.env.table.i64_id();
                    self.emit(InstructionV2::CastAt {
                        from: src_ir,
                        to: byte_ptr_ir,
                        mode: CastMode::PtrToPtr,
                        source: self.span(span),
                    });
                    if flex_off > 0 {
                        self.emit(InstructionV2::ConstInt {
                            ty: i64_id,
                            bits: flex_off,
                        });
                        self.emit(InstructionV2::PtrAddAt {
                            ptr_ty: byte_ptr_ir,
                            source: self.span(span),
                        });
                    }
                    self.emit(InstructionV2::CastAt {
                        from: byte_ptr_ir,
                        to: out_ptr_ir,
                        mode: CastMode::PtrToPtr,
                        source: self.span(span),
                    });
                    return Ok(out_ptr_ty);
                }
                // Check if target field is a bitfield (cannot take FieldPtr; load struct + ProjectField instead!)
                let is_bf = match self.infer_generic_ctrl_type(base) {
                    Ok(C11Type::Pointer { target, .. }) => match *target {
                        C11Type::Struct(sid) => self
                            .env
                            .resolve_member_path(false, sid, fname)
                            .and_then(|p| {
                                p.last().map(|(u, aid, fi, _)| {
                                    !*u && self.env.structs[*aid].fields[*fi].bitfield.is_some()
                                })
                            })
                            .unwrap_or(false),
                        _ => false,
                    },
                    _ => false,
                };
                if is_bf {
                    let pty = self.lower_expr_decayed(base)?;
                    let C11Type::Pointer {
                        ref target, quals, ..
                    } = pty
                    else {
                        return Err(c11_error(
                            self.file,
                            span.clone(),
                            "E-TYPE-UNKNOWN-FIELD",
                            "type_check",
                            "arrow operator '->' requires pointer to struct or union",
                        ));
                    };
                    let C11Type::Struct(sid) = **target else {
                        unreachable!()
                    };
                    let ptr_ir = self.env.intern_ir(&pty);
                    self.emit(InstructionV2::LoadPtrAt {
                        ptr_ty: ptr_ir,
                        volatile: quals.is_volatile,
                        atomic: quals.is_atomic,
                        source: self.span(span),
                    });
                    let path = self
                        .env
                        .resolve_member_path(false, sid, fname)
                        .expect("bitfield path");
                    let mut cur_ty = (**target).clone();
                    for (step_u, step_aid, fidx, fty) in path {
                        if !step_u {
                            let ir_ty = self.env.structs[step_aid].ir_id;
                            self.emit(InstructionV2::ProjectField {
                                ty: ir_ty,
                                field_idx: fidx,
                            });
                        } else {
                            let ir_ty = self.env.unions[step_aid].ir_id;
                            self.emit(InstructionV2::ReadUnionFieldAt {
                                ty: ir_ty,
                                field_idx: fidx,
                                source: self.span(span),
                            });
                        }
                        cur_ty = fty;
                    }
                    return Ok(cur_ty);
                }
                let fptr_ty = self.lower_addr_of(expr, span)?;
                let C11Type::Pointer {
                    ref target, quals, ..
                } = fptr_ty
                else {
                    unreachable!()
                };
                let fptr_ir = self.env.intern_ir(&fptr_ty);
                self.emit(InstructionV2::LoadPtrAt {
                    ptr_ty: fptr_ir,
                    volatile: quals.is_volatile,
                    atomic: quals.is_atomic,
                    source: self.span(span),
                });
                Ok((**target).clone())
            }
            Expr::Field(base, fname, span) => {
                if let Expr::Var(vname, _) = base.as_ref() {
                    if let Some(loc) = self.find_local(vname) {
                        if loc.is_stack_cell && matches!(loc.ty, C11Type::Union(_)) {
                            let fptr_ty = self.lower_addr_of(expr, span)?;
                            let C11Type::Pointer { ref target, .. } = fptr_ty else {
                                unreachable!()
                            };
                            let fptr_ir = self.env.intern_ir(&fptr_ty);
                            self.emit(InstructionV2::LoadPtrAt {
                                ptr_ty: fptr_ir,
                                volatile: false,
                                atomic: false,
                                source: self.span(span),
                            });
                            return Ok((**target).clone());
                        }
                    }
                }
                let base_ty = self.lower_expr(base)?;
                if base_ty.is_poisoned() {
                    self.record_suppressed_once();
                    return Ok(C11Type::Error);
                }
                match base_ty {
                    C11Type::Struct(sid) => {
                        let sname = self.env.structs[sid].name.clone();
                        let Some(path) = self.env.resolve_member_path(false, sid, fname) else {
                            return Err(c11_error(
                                self.file,
                                span.clone(),
                                "E-TYPE-UNKNOWN-FIELD",
                                "type_check",
                                format!("struct {sname} has no field {fname}"),
                            ));
                        };
                        let mut cur_ty = base_ty;
                        for (step_is_union, step_agg_id, fidx, fty) in path {
                            if !step_is_union {
                                let ir_ty = self.env.structs[step_agg_id].ir_id;
                                self.emit(InstructionV2::ProjectField {
                                    ty: ir_ty,
                                    field_idx: fidx,
                                });
                            } else {
                                let ir_ty = self.env.unions[step_agg_id].ir_id;
                                self.emit(InstructionV2::ReadUnionFieldAt {
                                    ty: ir_ty,
                                    field_idx: fidx,
                                    source: self.span(span),
                                });
                            }
                            cur_ty = fty;
                        }
                        Ok(cur_ty)
                    }
                    C11Type::Union(uid) => {
                        let uname = self.env.unions[uid].name.clone();
                        let Some(path) = self.env.resolve_member_path(true, uid, fname) else {
                            return Err(c11_error(
                                self.file,
                                span.clone(),
                                "E-TYPE-UNKNOWN-FIELD",
                                "type_check",
                                format!("union {uname} has no field {fname}"),
                            ));
                        };
                        let mut cur_ty = base_ty;
                        for (step_is_union, step_agg_id, fidx, fty) in path {
                            if !step_is_union {
                                let ir_ty = self.env.structs[step_agg_id].ir_id;
                                self.emit(InstructionV2::ProjectField {
                                    ty: ir_ty,
                                    field_idx: fidx,
                                });
                            } else {
                                let ir_ty = self.env.unions[step_agg_id].ir_id;
                                self.emit(InstructionV2::ReadUnionFieldAt {
                                    ty: ir_ty,
                                    field_idx: fidx,
                                    source: self.span(span),
                                });
                            }
                            cur_ty = fty;
                        }
                        Ok(cur_ty)
                    }
                    _ => Err(c11_error(
                        self.file,
                        span.clone(),
                        "E-TYPE-UNKNOWN-FIELD",
                        "type_check",
                        format!("cannot access field {fname} on non-struct/union type"),
                    )),
                }
            }
            _ => unreachable!("this expression family is dispatched elsewhere"),
        }
    }
}

// --- sequence ---
impl<'a> BodyLowerer<'a, '_, '_> {
    fn lower_sequence_expr(&mut self, expr: &Expr) -> C11Result<C11Type> {
        match expr {
            Expr::Unary(op, inner, span) => self.lower_unary(*op, inner, span),
            Expr::Binary(BinOp::And, l, r, span) => self.lower_logical(l, r, false, span),
            Expr::Binary(BinOp::Or, l, r, span) => self.lower_logical(l, r, true, span),
            Expr::Binary(op, l, r, span) => self.lower_binary(*op, l, r, span),
            Expr::Ternary(cond, yes, no, span) => self.lower_ternary(cond, yes, no, span),
            Expr::Comma(l, r, _) => {
                let lty = self.lower_expr(l)?;
                if lty != C11Type::Void {
                    self.emit(InstructionV2::Drop);
                }
                self.lower_expr(r)
            }
            Expr::PostIncDec(target, is_inc, span) => {
                let old_ty = self.lower_expr(target)?;
                let old_slot = self.alloc_slot(&old_ty, span.clone())?;
                self.emit(InstructionV2::StoreLocal(old_slot));
                let op = if *is_inc { BinOp::Add } else { BinOp::Sub };
                let one = Expr::IntLit(C11Type::Int, 1, span.clone());
                let new_ty = self.lower_assignment(target, Some(op), &one, span)?;
                if new_ty != C11Type::Void {
                    self.emit(InstructionV2::Drop);
                }
                self.emit(InstructionV2::LoadLocal(old_slot));
                Ok(old_ty)
            }
            Expr::Assign(lhs, compound, rhs, span) => {
                self.lower_assignment(lhs, *compound, rhs, span)
            }
            Expr::Call(callee, args, span) => self.lower_call(callee, args, span),
            _ => unreachable!("this expression family is dispatched elsewhere"),
        }
    }
}

// --- type_op ---
impl<'a> BodyLowerer<'a, '_, '_> {
    fn lower_type_op_expr(&mut self, expr: &Expr) -> C11Result<C11Type> {
        match expr {
            Expr::Generic { ctrl, assocs, span } => {
                let ctrl_ty = self.infer_generic_ctrl_type(ctrl)?;
                let mut matched: Option<&Expr> = None;
                let mut default_expr: Option<&Expr> = None;
                for (opt_ty, aexpr) in assocs {
                    match opt_ty {
                        None => default_expr = Some(aexpr),
                        Some(cand) => {
                            if c11_types_compatible(&ctrl_ty, cand, self.env) {
                                matched = Some(aexpr);
                                break;
                            }
                        }
                    }
                }
                let Some(chosen) = matched.or(default_expr) else {
                    let cname = self.env.display_name(&ctrl_ty);
                    return Err(c11_error(
                        self.file,
                        span.clone(),
                        "E-C11-GENERIC-NO-MATCH",
                        "type_check",
                        format!(
                            "controlling expression type `{cname}` has no matching `_Generic` association"
                        ),
                    ));
                };
                self.lower_expr(chosen)
            }
            Expr::SizeofType(ty, span) => {
                let Some((sz, _)) = self.env.size_and_align(ty) else {
                    return Err(c11_error(
                        self.file,
                        span.clone(),
                        "E-TYPE-INCOMPLETE",
                        "type_check",
                        "cannot apply sizeof to incomplete type",
                    ));
                };
                let u64_id = self.env.table.u64_id();
                self.emit(InstructionV2::ConstInt {
                    ty: u64_id,
                    bits: sz,
                });
                Ok(C11Type::ULong)
            }
            Expr::SizeofValue(inner, span) => {
                let sz = self.eval_sizeof_expr(inner, span)?;
                let u64_id = self.env.table.u64_id();
                self.emit(InstructionV2::ConstInt {
                    ty: u64_id,
                    bits: sz,
                });
                Ok(C11Type::ULong)
            }
            Expr::AlignofType(ty, span) => {
                let Some((_, al)) = self.env.size_and_align(ty) else {
                    return Err(c11_error(
                        self.file,
                        span.clone(),
                        "E-TYPE-INCOMPLETE",
                        "type_check",
                        "cannot apply _Alignof to incomplete type",
                    ));
                };
                let u64_id = self.env.table.u64_id();
                self.emit(InstructionV2::ConstInt {
                    ty: u64_id,
                    bits: al,
                });
                Ok(C11Type::ULong)
            }
            Expr::Cast(target, inner, span) => {
                if matches!(target, C11Type::Pointer { .. } | C11Type::FuncPtr { .. })
                    && inner.const_int_value(self.env) == Some(0)
                {
                    let tir = self.env.intern_ir(target);
                    self.emit(InstructionV2::ConstNull(tir));
                    return Ok(target.clone());
                }
                if matches!(target, C11Type::Pointer { .. }) && self.expr_is_array_lvalue(inner) {
                    let ispan = inner.span();
                    let addr_ty = self.lower_addr_of(inner, &ispan)?;
                    let from_ir = self.env.intern_ir(&addr_ty);
                    let to_ir = self.env.intern_ir(target);
                    if from_ir != to_ir {
                        self.emit(InstructionV2::CastAt {
                            from: from_ir,
                            to: to_ir,
                            mode: CastMode::PtrToPtr,
                            source: self.span(span),
                        });
                    }
                    return Ok(target.clone());
                }
                let src_ty = self.lower_expr(inner)?;
                if *target == C11Type::Void {
                    if src_ty != C11Type::Void {
                        self.emit(InstructionV2::Drop);
                    }
                    return Ok(C11Type::Void);
                }
                if src_ty == C11Type::Void {
                    return Err(c11_error(
                        self.file,
                        span.clone(),
                        "E-TYPE-CONVERSION",
                        "type_check",
                        "cannot convert void expression to scalar type",
                    ));
                }
                self.emit_explicit_cast(&src_ty, target, span)?;
                Ok(target.clone())
            }
            _ => unreachable!("this expression family is dispatched elsewhere"),
        }
    }
}

// --- lower_expr_decayed ---
impl<'a> BodyLowerer<'a, '_, '_> {
    fn lower_expr_decayed(&mut self, expr: &Expr) -> C11Result<C11Type> {
        if matches!(
            expr,
            Expr::Var(..) | Expr::Field(..) | Expr::Arrow(..) | Expr::Index(..) | Expr::Deref(..)
        ) && self.expr_is_array_lvalue(expr)
        {
            let espan = expr.span();
            let addr_ty = self.lower_addr_of(expr, &espan)?;
            if let C11Type::Pointer {
                ref target,
                quals: pq,
            } = addr_ty
            {
                if let C11Type::Array(ref elem, _) = **target {
                    let arr_ptr_ir = self.env.intern_ir(&addr_ty);
                    let elem_ptr_ty = C11Type::Pointer {
                        target: elem.clone(),
                        quals: pq,
                    };
                    let elem_ptr_ir = self.env.intern_ir(&elem_ptr_ty);
                    self.emit(InstructionV2::CastAt {
                        from: arr_ptr_ir,
                        to: elem_ptr_ir,
                        mode: CastMode::PtrToPtr,
                        source: self.span(&espan),
                    });
                    return Ok(elem_ptr_ty);
                }
            }
        }
        let ty = self.lower_expr(expr)?;
        if let C11Type::Vla(elem) = ty {
            let pty = C11Type::Pointer {
                target: elem,
                quals: Qualifiers::default(),
            };
            self.env.intern_ir(&pty);
            return Ok(pty);
        }
        Ok(ty)
    }
}

// --- lower_field_ptr_from_ptr ---
impl<'a> BodyLowerer<'a, '_, '_> {
    fn lower_field_ptr_from_ptr(
        &mut self,
        ptr_ty: &C11Type,
        fname: &str,
        span: &Range<usize>,
    ) -> C11Result<C11Type> {
        let C11Type::Pointer { target, quals } = ptr_ty else {
            return Err(c11_error(
                self.file,
                span.clone(),
                "E-TYPE-UNKNOWN-FIELD",
                "type_check",
                "arrow operator '->' requires pointer to struct or union",
            ));
        };
        let (is_union, agg_id, agg_desc) = match target.as_ref() {
            C11Type::Struct(sid) => {
                if let Some((_, elem_ty, flex_off)) = self.env.structs[*sid]
                    .flex_member
                    .as_ref()
                    .filter(|(n, _, _)| n == fname)
                    .cloned()
                {
                    let src_ir = self.env.intern_ir(ptr_ty);
                    let byte_ptr_ty = C11Type::Pointer {
                        target: Box::new(C11Type::UChar),
                        quals: *quals,
                    };
                    let byte_ptr_ir = self.env.intern_ir(&byte_ptr_ty);
                    let out_ptr_ty = C11Type::Pointer {
                        target: Box::new(C11Type::Array(Box::new(elem_ty), 0)),
                        quals: *quals,
                    };
                    let out_ptr_ir = self.env.intern_ir(&out_ptr_ty);
                    let i64_id = self.env.table.i64_id();
                    self.emit(InstructionV2::CastAt {
                        from: src_ir,
                        to: byte_ptr_ir,
                        mode: CastMode::PtrToPtr,
                        source: self.span(span),
                    });
                    if flex_off > 0 {
                        self.emit(InstructionV2::ConstInt {
                            ty: i64_id,
                            bits: flex_off,
                        });
                        self.emit(InstructionV2::PtrAddAt {
                            ptr_ty: byte_ptr_ir,
                            source: self.span(span),
                        });
                    }
                    self.emit(InstructionV2::CastAt {
                        from: byte_ptr_ir,
                        to: out_ptr_ir,
                        mode: CastMode::PtrToPtr,
                        source: self.span(span),
                    });
                    return Ok(out_ptr_ty);
                }
                (
                    false,
                    *sid,
                    format!("struct {}", self.env.structs[*sid].name),
                )
            }
            C11Type::Union(uid) => (true, *uid, format!("union {}", self.env.unions[*uid].name)),
            _ => {
                return Err(c11_error(
                    self.file,
                    span.clone(),
                    "E-TYPE-UNKNOWN-FIELD",
                    "type_check",
                    "member access requires struct or union type",
                ));
            }
        };
        let Some(path) = self.env.resolve_member_path(is_union, agg_id, fname) else {
            return Err(c11_error(
                self.file,
                span.clone(),
                "E-TYPE-UNKNOWN-FIELD",
                "type_check",
                format!("{agg_desc} has no field {fname}"),
            ));
        };
        let mut cur_ptr_ty = ptr_ty.clone();
        for (step_is_union, step_agg_id, fidx, fty) in path {
            if !step_is_union
                && self.env.structs[step_agg_id].fields[fidx]
                    .bitfield
                    .is_some()
            {
                return Err(c11_error(
                    self.file,
                    span.clone(),
                    "E-TYPE-BITFIELD",
                    "type_check",
                    "cannot take address of a bit-field",
                ));
            }
            let cur_ptr_ir = self.env.intern_ir(&cur_ptr_ty);
            let next_ptr_ty = C11Type::Pointer {
                target: Box::new(fty),
                quals: *quals,
            };
            let next_ptr_ir = self.env.intern_ir(&next_ptr_ty);
            self.emit(InstructionV2::FieldPtr {
                ptr_ty: cur_ptr_ir,
                field_idx: fidx,
                out_ptr_ty: next_ptr_ir,
            });
            cur_ptr_ty = next_ptr_ty;
        }
        Ok(cur_ptr_ty)
    }
}

// --- lower_impl_fn ---
fn lower_impl(
    def: &FunctionDecl,
    symbols: &Symbols<'_>,
    env: &mut C11TypeEnv,
    emit_ir: bool,
    mut facts: Option<&mut AnalysisFacts>,
    bag: Option<&mut DiagnosticBag>,
    recovery_steps: usize,
) -> C11Result<(Option<FunctionIrV2>, usize)> {
    if let Some(facts) = facts.as_deref_mut() {
        for param in &def.params {
            facts.declare(
                &param.name,
                &def.file,
                &param.span,
                EntityKind::ParameterV2(env.display_name(&param.ty)),
            );
        }
    }
    let body_tokens = def.body.as_deref().expect("definition has body");
    let source_len = body_tokens.last().map_or(0, |t| t.span.end);
    let addressed = collect_addressed_names(body_tokens);
    let bag_err_before = bag.as_ref().map_or(0, |b| b.error_count());

    let mut initial_scope = BTreeMap::new();
    for (slot, param) in def.params.iter().enumerate() {
        let mut loc = Local::new(
            slot,
            param.ty.clone(),
            param.quals,
            false,
            true,
            false,
            param.span.clone(),
            InitState::Initialized,
        );
        loc.suppressed_unused = param.maybe_unused;
        initial_scope.insert(param.name.clone(), loc);
    }

    let mut lowerer = BodyLowerer {
        tokens: body_tokens,
        index: 0,
        source_len,
        file: &def.file,
        function: &def.signature.name,
        return_type: def.signature.return_type.clone(),
        visible: &def.visible,
        symbols,
        env,
        facts,
        emit_ir,
        addressed,
        scopes: vec![initial_scope],
        loops: Vec::new(),
        next_slot: def.params.len(),
        blocks: Vec::new(),
        current: None,
        labels: BTreeMap::new(),
        bag,
        recovery_steps,
        last_poison_root: None,
        cascade_recorded_in_expr: false,
        expr_depth: DepthGuard::new(MAX_PARSE_DEPTH),
        block_depth: DepthGuard::new(MAX_PARSE_DEPTH),
        last_terminator_span: None,
        last_stmt_had_fallthrough_attr: false,
        stmt_expr_depth: usize::MAX,
        stmt_expr_result_ty: None,
    };
    if emit_ir {
        lowerer.current = Some(lowerer.new_block());
    }
    // Spill any function parameter whose address is taken (`&param`) or that contains
    // an array/union field requiring addressable storage into a stack cell.
    for (slot, param) in def.params.iter().enumerate() {
        if lowerer.addressed.contains(&param.name) || type_needs_stack_cell(lowerer.env, &param.ty)
        {
            let cell_ptr_ty = C11Type::Pointer {
                target: Box::new(param.ty.clone()),
                quals: Qualifiers::default(),
            };
            let cell_ptr_ir = lowerer.env.intern_ir(&cell_ptr_ty);
            let cell_slot = lowerer.alloc_slot(&cell_ptr_ty, param.span.clone())?;
            lowerer.emit(InstructionV2::StackAllocAt {
                ptr_ty: cell_ptr_ir,
                count_on_stack: false,
                readonly: false,
                source: lowerer.span(&param.span),
            });
            lowerer.emit(InstructionV2::StoreLocal(cell_slot));
            lowerer.emit(InstructionV2::LoadLocal(cell_slot));
            lowerer.emit(InstructionV2::LoadLocal(slot));
            lowerer.emit(InstructionV2::StorePtrAt {
                ptr_ty: cell_ptr_ir,
                volatile: param.quals.is_volatile,
                atomic: param.quals.is_atomic,
                source: lowerer.span(&param.span),
            });
            if let Some(loc) = lowerer.scopes[0].get_mut(&param.name) {
                loc.slot = cell_slot;
                loc.is_stack_cell = true;
            }
        }
    }
    // Shared global cells (R2-01 rework, 2026-12-13): every function binds
    // each referenced file-scope variable to program-level storage via
    // GlobalCell plus a local pointer slot, so all frames observe the same
    // cell. Const globals replay their initializer in EVERY function
    // prologue: C11 6.7.9 makes file-scope initializers constant
    // expressions (no side effects), so replay is idempotent, and the entry
    // TU may not define (nor reference) a const global that a non-entry TU
    // reads — entry-only replay left such cells zero-filled (found via
    // kokke/tiny-AES-c and jibsen/tinf acceptance cases). mem.mark_readonly
    // is idempotent, so re-marking const cells is safe.
    if !symbols.globals.is_empty() {
        let ordered_globals = order_globals(symbols.globals, body_tokens);
        for gv in ordered_globals {
            if lowerer.scopes[0].contains_key(&gv.name) {
                continue;
            }
            let cell_ptr_ty = C11Type::Pointer {
                target: Box::new(gv.ty.clone()),
                quals: Qualifiers::default(),
            };
            let cell_ptr_ir = lowerer.env.intern_ir(&cell_ptr_ty);
            let slot = lowerer.alloc_slot(&cell_ptr_ty, gv.span.clone())?;
            lowerer.emit(InstructionV2::GlobalCell {
                name: gv.name.clone(),
                ptr_ty: cell_ptr_ir,
                source: lowerer.span(&gv.span),
            });
            lowerer.emit(InstructionV2::StoreLocal(slot));
            // Mutable globals initialize exactly once in the synthetic
            // module init function (see body/global_init_fn.rs and the
            // module.init_functions wiring in compile_tu); the per-function
            // prologue only binds the cell pointer so every frame shares the
            // same storage.
            // Const globals replay there too (constant expressions are
            // idempotent and the cell is marked read-only right after the
            // single initializer pass), so the prologue performs NO replay:
            // writing again here would hit the read-only cell (E-VM-CONST-
            // WRITE).
            lowerer.scopes[0].insert(
                gv.name.clone(),
                Local::new(
                    slot,
                    gv.ty.clone(),
                    gv.quals,
                    true,
                    false,
                    true,
                    gv.span.clone(),
                    InitState::Initialized,
                ),
            );
        }
    }
    let terminates = lowerer.parse_block(false)?;
    if let Some(root_scope) = lowerer.scopes.first().cloned() {
        lowerer.check_unused_scope(&root_scope);
    }
    let had_fn_errors = lowerer
        .bag
        .as_ref()
        .is_some_and(|b| b.error_count() > bag_err_before);
    if !terminates && lowerer.return_type != C11Type::Void && !def.is_entry() && !had_fn_errors {
        let close_span = body_tokens
            .last()
            .map_or_else(|| def.span.clone(), |t| t.span.clone());
        let ret_name = lowerer.env.display_name(&lowerer.return_type);
        let mut err = c11_error(
            &def.file,
            close_span,
            "E-CHECK-MISSING-RETURN",
            "type_check",
            format!("not all control paths return a value of type `{ret_name}`"),
        );
        err.constraint_id = Some("return.paths".to_owned());
        err.anchor = Some(format!("fn:{}/return", def.signature.name));
        err.related.push(
            RelatedSpan::new(
                &def.file,
                def.span.start,
                def.span.end,
                format!("expected `{ret_name}` return value on all paths"),
            )
            .with_kind("declaration"),
        );
        *err.help = vec![format!(
            "add a `return` statement returning `{ret_name}` on all control-flow paths"
        )];
        if lowerer.in_recovery_mode() {
            lowerer.push_diag(err);
        } else {
            return Err(err);
        }
    }
    if def.is_entry() && lowerer.current.is_some() {
        let i32_id = lowerer.env.table.i32_id();
        lowerer.emit(InstructionV2::ConstInt {
            ty: i32_id,
            bits: 0,
        });
        lowerer.end(TerminatorV2::Return { count: 1 });
    } else if lowerer.current.is_some() {
        lowerer.end(TerminatorV2::Return { count: 0 });
    }

    let rem = lowerer.recovery_steps;
    let should_emit = lowerer.emit_ir && !had_fn_errors;
    let blocks = lowerer.blocks;
    let params = def
        .signature
        .params
        .iter()
        .map(|t| env.intern_ir(t))
        .collect();
    let results = if def.signature.return_type == C11Type::Void {
        Vec::new()
    } else {
        vec![env.intern_ir(&def.signature.return_type)]
    };

    Ok((
        should_emit.then(|| FunctionIrV2 {
            name: def.signature.name.clone(),
            params,
            results,
            entry: 0,
            blocks,
        }),
        rem,
    ))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum InitState {
    Uninitialized,
    MaybeInit,
    Initialized,
}

#[derive(Clone)]
struct Local {
    slot: usize,
    ty: C11Type,
    quals: Qualifiers,
    is_stack_cell: bool,
    is_param: bool,
    is_static_or_global: bool,
    declaration: Range<usize>,
    poison_root: Option<String>,
    init: InitState,
    uninit_branch_span: Option<Range<usize>>,
    read_count: usize,
    write_count: usize,
    last_write_span: Option<Range<usize>>,
    suppressed_unused: bool,
    definitely_null: bool,
    null_assign_span: Option<Range<usize>>,
}

fn type_needs_stack_cell(env: &C11TypeEnv, ty: &C11Type) -> bool {
    let mut visited = std::collections::BTreeSet::new();
    type_needs_stack_cell_inner(env, ty, &mut visited)
}

fn type_needs_stack_cell_inner(
    env: &C11TypeEnv,
    ty: &C11Type,
    visited: &mut std::collections::BTreeSet<usize>,
) -> bool {
    match ty {
        C11Type::Union(_) | C11Type::Array(..) => true,
        C11Type::Struct(sid) => {
            if !visited.insert(*sid) {
                return false;
            }
            env.structs.get(*sid).is_some_and(|s| {
                s.fields
                    .iter()
                    .any(|f| type_needs_stack_cell_inner(env, &f.ty, visited))
            })
        }
        _ => false,
    }
}

// --- lower_initializer ---
impl<'a> BodyLowerer<'a, '_, '_> {
    fn lower_initializer(
        &mut self,
        init: &InitItem,
        expected: &C11Type,
        span: &Range<usize>,
    ) -> C11Result<()> {
        if let C11Type::Array(elem_ty, len) = expected {
            if matches!(**elem_ty, C11Type::Char | C11Type::SChar | C11Type::UChar) {
                let str_bytes = match init {
                    InitItem::Expr(Expr::StringLit(bytes, _)) => Some(bytes.as_slice()),
                    InitItem::List(items, _) => match items.as_slice() {
                        [(None, InitItem::Expr(Expr::StringLit(bytes, _)))] => {
                            Some(bytes.as_slice())
                        }
                        _ => None,
                    },
                    _ => None,
                };
                if let Some(bytes) = str_bytes {
                    let arr_ir = self.env.intern_ir(expected);
                    let elem_ir = self.env.intern_ir(elem_ty);
                    let total = *len as usize;
                    for i in 0..total {
                        let b = bytes.get(i).copied().unwrap_or(0);
                        self.emit(InstructionV2::ConstInt {
                            ty: elem_ir,
                            bits: u64::from(b),
                        });
                    }
                    self.emit(InstructionV2::MakeArray {
                        ty: arr_ir,
                        len: *len,
                    });
                    return Ok(());
                }
            }
        }
        match (init, expected) {
            (InitItem::Expr(expr), _) => self.lower_expr_converted(expr, expected),
            (InitItem::List(items, lspan), C11Type::Array(elem_ty, len)) => {
                let arr_ir = self.env.intern_ir(expected);
                let elem_ir = self.env.intern_ir(elem_ty);
                let has_index_desig = items
                    .iter()
                    .any(|(d, _)| matches!(d, Some(InitDesig::Index(_))));
                if has_index_desig {
                    let mut slots: Vec<Option<&InitItem>> = vec![None; *len as usize];
                    let mut cursor = 0usize;
                    for (desig, item) in items {
                        let idx = match desig {
                            Some(InitDesig::Index(ci)) => {
                                if *ci < 0 || (*ci as u128) >= u128::from(*len) {
                                    return Err(c11_error(
                                        self.file,
                                        lspan.clone(),
                                        "E-TYPE-ARRAY-INIT",
                                        "type_check",
                                        format!(
                                            "array designator index {ci} out of bounds for length {len}"
                                        ),
                                    ));
                                }
                                *ci as usize
                            }
                            Some(InitDesig::Field(_)) => {
                                return Err(c11_error(
                                    self.file,
                                    lspan.clone(),
                                    "E-TYPE-ARRAY-INIT",
                                    "type_check",
                                    "field designator cannot initialize an array",
                                ));
                            }
                            None => {
                                if (cursor as u64) >= *len {
                                    return Err(c11_error(
                                        self.file,
                                        lspan.clone(),
                                        "E-TYPE-ARRAY-INIT",
                                        "type_check",
                                        format!("too many initializers for array of length {len}"),
                                    ));
                                }
                                cursor
                            }
                        };
                        slots[idx] = Some(item);
                        cursor = idx + 1;
                    }
                    for slot in slots {
                        if let Some(item) = slot {
                            self.lower_initializer(item, elem_ty, lspan)?;
                        } else {
                            self.emit(InstructionV2::ZeroInit(elem_ir));
                        }
                    }
                    self.emit(InstructionV2::MakeArray {
                        ty: arr_ir,
                        len: *len,
                    });
                    return Ok(());
                }
                if (items.len() as u64) > *len {
                    return Err(c11_error(
                        self.file,
                        lspan.clone(),
                        "E-TYPE-ARRAY-INIT",
                        "type_check",
                        format!(
                            "too many initializers ({}) for array of length {len}",
                            items.len()
                        ),
                    ));
                }
                for (desig, item) in items {
                    if desig.is_some() {
                        return Err(c11_error(
                            self.file,
                            lspan.clone(),
                            "E-TYPE-ARRAY-INIT",
                            "type_check",
                            "field designator cannot initialize an array",
                        ));
                    }
                    self.lower_initializer(item, elem_ty, lspan)?;
                }
                for _ in (items.len() as u64)..*len {
                    self.emit(InstructionV2::ZeroInit(elem_ir));
                }
                self.emit(InstructionV2::MakeArray {
                    ty: arr_ir,
                    len: *len,
                });
                Ok(())
            }
            (InitItem::List(items, lspan), C11Type::Struct(sid)) => {
                let sdef = self.env.structs[*sid].clone();
                let mut field_inits: Vec<Option<&InitItem>> = vec![None; sdef.fields.len()];
                let mut cursor = 0_usize;
                for (desig, item) in items {
                    let target_idx = match desig {
                        Some(InitDesig::Field(fname)) => {
                            let Some(idx) = sdef.fields.iter().position(|f| f.name == *fname)
                            else {
                                return Err(c11_error(
                                    self.file,
                                    lspan.clone(),
                                    "E-TYPE-UNKNOWN-FIELD",
                                    "type_check",
                                    format!("struct {} has no field {fname}", sdef.name),
                                ));
                            };
                            cursor = idx + 1;
                            idx
                        }
                        Some(InitDesig::Index(_)) => {
                            return Err(c11_error(
                                self.file,
                                lspan.clone(),
                                "E-TYPE-STRUCT-INIT",
                                "type_check",
                                "array designator cannot initialize a struct",
                            ));
                        }
                        None => {
                            if cursor >= sdef.fields.len() {
                                return Err(c11_error(
                                    self.file,
                                    lspan.clone(),
                                    "E-TYPE-STRUCT-INIT",
                                    "type_check",
                                    format!("too many initializers for struct {}", sdef.name),
                                ));
                            }
                            let idx = cursor;
                            cursor += 1;
                            idx
                        }
                    };
                    field_inits[target_idx] = Some(item);
                }
                for (fdef, opt_init) in sdef.fields.iter().zip(field_inits) {
                    if let Some(item) = opt_init {
                        self.lower_initializer(item, &fdef.ty, lspan)?;
                    } else {
                        let fir = self.env.intern_ir(&fdef.ty);
                        self.emit(InstructionV2::ZeroInit(fir));
                    }
                }
                self.emit(InstructionV2::MakeStruct { ty: sdef.ir_id });
                Ok(())
            }
            (InitItem::List(items, lspan), C11Type::Union(uid)) => {
                let udef = self.env.unions[*uid].clone();
                if items.is_empty() {
                    self.emit(InstructionV2::ZeroInit(udef.ir_id));
                    return Ok(());
                }
                if items.len() > 1 {
                    return Err(c11_error(
                        self.file,
                        lspan.clone(),
                        "E-TYPE-UNION-INIT",
                        "type_check",
                        "union initializer may initialize only one member",
                    ));
                }
                let (desig, item) = &items[0];
                let fidx = match desig {
                    Some(InitDesig::Field(fname)) => udef
                        .fields
                        .iter()
                        .position(|(n, _)| n == fname)
                        .ok_or_else(|| {
                            c11_error(
                                self.file,
                                lspan.clone(),
                                "E-TYPE-UNKNOWN-FIELD",
                                "type_check",
                                format!("union {} has no field {fname}", udef.name),
                            )
                        })?,
                    Some(InitDesig::Index(_)) => {
                        return Err(c11_error(
                            self.file,
                            lspan.clone(),
                            "E-TYPE-UNION-INIT",
                            "type_check",
                            "array designator cannot initialize a union",
                        ));
                    }
                    None => 0,
                };
                self.lower_initializer(item, &udef.fields[fidx].1, lspan)?;
                self.emit(InstructionV2::MakeUnion {
                    ty: udef.ir_id,
                    field_idx: fidx,
                });
                Ok(())
            }
            (InitItem::List(items, lspan), scalar) => {
                if items.is_empty() {
                    let ir = self.env.intern_ir(scalar);
                    self.emit(InstructionV2::ZeroInit(ir));
                    return Ok(());
                }
                if items.len() != 1 || items[0].0.is_some() {
                    return Err(c11_error(
                        self.file,
                        span.clone(),
                        "E-TYPE-ASSIGN",
                        "type_check",
                        "scalar initializer list must contain a single expression",
                    ));
                }
                self.lower_initializer(&items[0].1, scalar, lspan)
            }
        }
    }

    fn get_or_create_label(&mut self, name: &str) -> Option<usize> {
        if !self.emit_ir {
            return None;
        }
        if let Some(&blk) = self.labels.get(name) {
            Some(blk)
        } else {
            let blk = self.new_block();
            self.labels.insert(name.to_owned(), blk);
            Some(blk)
        }
    }
}

// --- lower_logical ---
impl<'a> BodyLowerer<'a, '_, '_> {
    fn lower_logical(
        &mut self,
        left: &Expr,
        right: &Expr,
        short_val: bool,
        span: &Range<usize>,
    ) -> C11Result<C11Type> {
        self.lower_condition(left)?;
        if self.current.is_none() {
            let rty = self.lower_expr(right)?;
            self.emit_scalar_to_bool(&rty, &right.span())?;
            return Ok(C11Type::Int);
        }
        let slot = self.alloc_slot(&C11Type::Int, span.clone())?;
        let (yes, no) = self.branch();
        let (skip, eval) = if short_val { (yes, no) } else { (no, yes) };
        let join = self.new_block();
        let i32_id = self.env.table.i32_id();
        let bool_id = self.env.table.bool_id();
        self.current = skip;
        self.emit(InstructionV2::ConstInt {
            ty: i32_id,
            bits: u64::from(short_val),
        });
        self.emit(InstructionV2::StoreLocal(slot));
        self.jump(Some(join));

        self.current = eval;
        self.lower_condition(right)?;
        self.emit(InstructionV2::CastAt {
            from: bool_id,
            to: i32_id,
            mode: CastMode::BoolToInt,
            source: self.span(&right.span()),
        });
        self.emit(InstructionV2::StoreLocal(slot));
        self.jump(Some(join));

        self.current = Some(join);
        self.emit(InstructionV2::LoadLocal(slot));
        Ok(C11Type::Int)
    }

    fn lower_ternary(
        &mut self,
        cond: &Expr,
        yes_expr: &Expr,
        no_expr: &Expr,
        span: &Range<usize>,
    ) -> C11Result<C11Type> {
        self.lower_condition(cond)?;
        let (yes_blk, no_blk) = self.branch();
        let join = self.current_or_new(yes_blk.or(no_blk));
        self.current = yes_blk;
        let y_ty = self.lower_expr_decayed(yes_expr)?;
        let y_slot = if y_ty != C11Type::Void && self.current.is_some() {
            let s = self.alloc_slot(&y_ty, yes_expr.span())?;
            self.emit(InstructionV2::StoreLocal(s));
            Some(s)
        } else {
            None
        };
        let y_end = self.current;

        self.current = no_blk;
        let n_ty = self.lower_expr_decayed(no_expr)?;
        let n_slot = if n_ty != C11Type::Void && self.current.is_some() {
            let s = self.alloc_slot(&n_ty, no_expr.span())?;
            self.emit(InstructionV2::StoreLocal(s));
            Some(s)
        } else {
            None
        };
        let n_end = self.current;

        let res_ty = if y_ty == C11Type::Void && n_ty == C11Type::Void {
            C11Type::Void
        } else if y_ty.is_arithmetic() && n_ty.is_arithmetic() {
            C11Type::usual_arith_conv(&y_ty, &n_ty, self.env)
        } else if c11_types_compatible(&y_ty, &n_ty, self.env)
            || (matches!(&y_ty, C11Type::Pointer { .. })
                && matches!(&n_ty, C11Type::Pointer { target, .. } if **target == C11Type::Void))
        {
            y_ty.clone()
        } else if matches!(&n_ty, C11Type::Pointer { .. })
            && matches!(&y_ty, C11Type::Pointer { target, .. } if **target == C11Type::Void)
        {
            n_ty.clone()
        } else if matches!(&y_ty, C11Type::Pointer { .. })
            && (matches!(no_expr, Expr::Null(_)) || no_expr.const_int_value(self.env) == Some(0))
        {
            // C11 6.5.15: a null pointer constant unifies with a pointer branch.
            y_ty.clone()
        } else if matches!(&n_ty, C11Type::Pointer { .. })
            && (matches!(yes_expr, Expr::Null(_)) || yes_expr.const_int_value(self.env) == Some(0))
        {
            n_ty.clone()
        } else if let (C11Type::Array(y_elem, _), C11Type::Array(n_elem, _)) = (&y_ty, &n_ty) {
            // C11 6.5.15: two compatible-element arrays decay to a pointer to
            // their first element (qualified with the union of both quals).
            let _ = (y_elem, n_elem);
            if !c11_types_compatible(y_elem, n_elem, self.env) {
                return Err(c11_error(
                    self.file,
                    span.clone(),
                    "E-TYPE-OPERATOR",
                    "type_check",
                    "incompatible branches in ternary expression",
                ));
            }
            C11Type::Pointer {
                target: y_elem.clone(),
                quals: Qualifiers::default(),
            }
        } else if matches!(&y_ty, C11Type::Array(..)) && matches!(&n_ty, C11Type::Pointer { .. }) {
            // C11 6.5.15: one branch is an array (lvalue conversion decays it
            // to a pointer to its first element), the other a pointer.
            n_ty.clone()
        } else if matches!(&n_ty, C11Type::Array(..)) && matches!(&y_ty, C11Type::Pointer { .. }) {
            y_ty.clone()
        } else if let (
            C11Type::Pointer {
                target: t1,
                quals: q1,
            },
            C11Type::Pointer {
                target: t2,
                quals: q2,
            },
        ) = (&y_ty, &n_ty)
        {
            if c11_types_compatible(t1, t2, self.env) {
                C11Type::Pointer {
                    target: t1.clone(),
                    quals: Qualifiers {
                        is_const: q1.is_const || q2.is_const,
                        is_volatile: q1.is_volatile || q2.is_volatile,
                        is_restrict: q1.is_restrict || q2.is_restrict,
                        is_atomic: q1.is_atomic || q2.is_atomic,
                    },
                }
            } else {
                return Err(c11_error(
                    self.file,
                    span.clone(),
                    "E-TYPE-OPERATOR",
                    "type_check",
                    "incompatible branches in ternary expression",
                ));
            }
        } else {
            return Err(c11_error(
                self.file,
                span.clone(),
                "E-TYPE-OPERATOR",
                "type_check",
                "incompatible branches in ternary expression",
            ));
        };

        if res_ty == C11Type::Void {
            if let Some(yb) = y_end {
                self.current = Some(yb);
                self.jump(join);
            }
            if let Some(nb) = n_end {
                self.current = Some(nb);
                self.jump(join);
            }
            self.current = join;
            return Ok(C11Type::Void);
        }

        let res_slot = self.alloc_slot_at_entry(&res_ty, span.clone())?;
        if let (Some(yb), Some(ys)) = (y_end, y_slot) {
            self.current = Some(yb);
            self.emit(InstructionV2::LoadLocal(ys));
            self.emit_implicit_convert(&y_ty, &res_ty, &yes_expr.span())?;
            self.emit(InstructionV2::StoreLocal(res_slot));
            self.jump(join);
        }
        if let (Some(nb), Some(ns)) = (n_end, n_slot) {
            self.current = Some(nb);
            self.emit(InstructionV2::LoadLocal(ns));
            self.emit_implicit_convert(&n_ty, &res_ty, &no_expr.span())?;
            self.emit(InstructionV2::StoreLocal(res_slot));
            self.jump(join);
        }
        self.current = join;
        self.emit(InstructionV2::LoadLocal(res_slot));
        Ok(res_ty)
    }
}

// --- lower_stdio_call_fn ---
// Variadic stdio shim dispatch (N-15): printf/sprintf/sscanf/fprintf are
// lowered to fixed-arity `utiny_*` VM helpers, since IR v2 cannot express
// varargs (ABI-CC-07); the FILE* stream argument is dropped (VM exposes a
// single diagnostics stream).

impl<'a> BodyLowerer<'a, '_, '_> {
    fn lower_variadic_stdio_call(
        &mut self,
        name: &str,
        args: &[Expr],
        span: &Range<usize>,
    ) -> C11Result<C11Type> {
        let target_name = if name == "sscanf" && args.len() == 3 {
            "utiny_sscanf_d"
        } else if name == "printf" {
            match args.len() {
                1 => "utiny_printf_0",
                2 => {
                    let is_str_fmt = matches!(
                        &args[0],
                        Expr::StringLit(bytes, _) if bytes.windows(2).any(|w| w == b"%s")
                    );
                    if is_str_fmt {
                        "utiny_printf_s"
                    } else {
                        "utiny_printf_i"
                    }
                }
                _ => {
                    return Err(c11_error(
                        self.file,
                        span.clone(),
                        "E-C11-CALL-TYPE",
                        "type_check",
                        "unsupported variadic printf argument count",
                    ));
                }
            }
        } else if name == "fprintf" {
            // N-15 (C11 7.21.6.1): fprintf(stream, fmt, ...) — VM exposes a single
            // diagnostics stream, so the FILE* argument is dropped and the rest is
            // forwarded through the same fixed-arity printf shims.
            let rest = if args.is_empty() {
                &args[..0]
            } else {
                &args[1..]
            };
            match rest.len() {
                1 => "utiny_printf_0",
                2 => {
                    let is_str_fmt = matches!(
                        &rest[0],
                        Expr::StringLit(bytes, _) if bytes.windows(2).any(|w| w == b"%s")
                    );
                    if is_str_fmt {
                        "utiny_printf_s"
                    } else {
                        "utiny_printf_i"
                    }
                }
                _ => {
                    return Err(c11_error(
                        self.file,
                        span.clone(),
                        "E-C11-CALL-TYPE",
                        "type_check",
                        "unsupported variadic fprintf argument count",
                    ));
                }
            }
        } else if name == "sprintf" {
            match args.len() {
                2 => "utiny_sprintf_0",
                3 => {
                    // Inspect format string literal to choose double vs integer helper
                    let is_float_fmt = matches!(
                        &args[1],
                        Expr::StringLit(bytes, _) if bytes.iter().any(|b| matches!(b, b'f' | b'g' | b'e' | b'G' | b'F' | b'E'))
                    );
                    if is_float_fmt {
                        "utiny_sprintf_d"
                    } else {
                        "utiny_sprintf_i"
                    }
                }
                5 => "utiny_sprintf_iii",
                _ => {
                    return Err(c11_error(
                        self.file,
                        span.clone(),
                        "E-C11-CALL-TYPE",
                        "type_check",
                        "unsupported variadic sprintf argument count",
                    ));
                }
            }
        } else {
            return Err(c11_error(
                self.file,
                span.clone(),
                "E-C11-CALL-TYPE",
                "type_check",
                format!("unsupported variadic call to {name}"),
            ));
        };
        let target_sig = self
            .visible
            .get(target_name)
            .ok_or_else(|| {
                c11_error(
                    self.file,
                    span.clone(),
                    "E-C11-DECLARATION",
                    "type_check",
                    format!("virtual stdlib helper {target_name} is not declared"),
                )
            })?
            .clone();
        // fprintf drops the leading FILE* argument before forwarding to the shim.
        let call_args: &[Expr] = if name == "fprintf" && !args.is_empty() {
            &args[1..]
        } else {
            args
        };
        self.lower_call_args(call_args, &target_sig.params)?;
        if let Some(&fidx) = self.symbols.indices.get(target_name) {
            self.emit(InstructionV2::CallDirect { function: fidx });
        } else if let Some(&imp_idx) = self.symbols.extern_imports.and_then(|m| m.get(target_name))
        {
            self.emit(InstructionV2::CallExtern {
                import_idx: imp_idx,
            });
        }
        Ok(target_sig.return_type)
    }
}

// --- lower_stmt_expr_fn ---
impl<'a> BodyLowerer<'a, '_, '_> {
    /// GNU statement expression: lower the captured `{ ... }` block in
    /// place (statements and locals emit into the current block stream),
    /// then yield the value the final expression statement left on the
    /// IR stack (see `parse_expression_statement`).
    fn lower_stmt_expr(&mut self, body: &Range<usize>, span: &Range<usize>) -> C11Result<C11Type> {
        let saved_index = self.index;
        let saved_depth = self.stmt_expr_depth;
        let saved_result = self.stmt_expr_result_ty.clone();
        self.index = body.start;
        self.stmt_expr_depth = 0;
        self.stmt_expr_result_ty = None;
        let outcome = self.parse_block(true);
        self.index = saved_index;
        self.stmt_expr_depth = saved_depth;
        let result = self.stmt_expr_result_ty.take();
        self.stmt_expr_result_ty = saved_result;
        outcome?;
        let _ = span;
        Ok(result.unwrap_or(C11Type::Void))
    }
}

// --- lvalue_root_uses_memory ---
impl<'a> BodyLowerer<'a, '_, '_> {
    fn lvalue_root_uses_memory(&self, expr: &Expr) -> bool {
        match expr {
            Expr::Deref(..) | Expr::Arrow(..) => true,
            Expr::Var(name, _) => self.find_local(name).is_some_and(|l| {
                l.is_stack_cell || matches!(l.ty, C11Type::Pointer { .. } | C11Type::Vla(_))
            }),
            Expr::Field(b, _, _) | Expr::Index(b, _, _) => self.lvalue_root_uses_memory(b),
            _ => false,
        }
    }

    fn decompose_value_lvalue(
        &mut self,
        expr: &Expr,
    ) -> C11Result<(Local, Vec<LvalueStep>, C11Type)> {
        match expr {
            Expr::Var(name, span) => {
                let loc = self.lookup_local(name, span)?;
                if let Some(facts) = self.facts.as_deref_mut() {
                    facts.local(self.file, span, &loc.declaration);
                }
                let ty = loc.ty.clone();
                Ok((loc, Vec::new(), ty))
            }
            Expr::Field(base, fname, span) => {
                let (root, mut steps, base_ty) = self.decompose_value_lvalue(base)?;
                let (is_union, agg_id, agg_desc) = match base_ty {
                    C11Type::Struct(sid) => {
                        (false, sid, format!("struct {}", self.env.structs[sid].name))
                    }
                    C11Type::Union(uid) => {
                        (true, uid, format!("union {}", self.env.unions[uid].name))
                    }
                    _ => {
                        return Err(c11_error(
                            self.file,
                            span.clone(),
                            "E-TYPE-UNKNOWN-FIELD",
                            "type_check",
                            format!("cannot assign field {fname} on non-struct/union"),
                        ));
                    }
                };
                let Some(path) = self.env.resolve_member_path(is_union, agg_id, fname) else {
                    return Err(c11_error(
                        self.file,
                        span.clone(),
                        "E-TYPE-UNKNOWN-FIELD",
                        "type_check",
                        format!("{agg_desc} has no field {fname}"),
                    ));
                };
                let mut cur_ty = base_ty;
                for (step_is_union, _step_agg_id, fidx, fty) in path {
                    if !step_is_union {
                        steps.push(LvalueStep::Field(cur_ty, fidx));
                    } else {
                        steps.push(LvalueStep::UnionField(cur_ty, fidx, span.clone()));
                    }
                    cur_ty = fty;
                }
                Ok((root, steps, cur_ty))
            }
            Expr::Index(base, idx_expr, span) => {
                let (root, mut steps, base_ty) = self.decompose_value_lvalue(base)?;
                let C11Type::Array(elem_ty, len) = base_ty.clone() else {
                    return Err(c11_error(
                        self.file,
                        span.clone(),
                        "E-TYPE-INDEX",
                        "type_check",
                        "cannot index non-array lvalue",
                    ));
                };
                if let Some(cidx) = idx_expr.const_int_value(self.env) {
                    if cidx < 0 || (cidx as u128) >= u128::from(len) {
                        let mut err = c11_error(
                            self.file,
                            idx_expr.span(),
                            "E-CHECK-ARRAY-BOUNDS",
                            "type_check",
                            format!("constant index {cidx} out of bounds for array length {len}"),
                        );
                        err.related.push(
                            RelatedSpan::new(
                                self.file,
                                root.declaration.start,
                                root.declaration.end,
                                format!("array of length {len} declared here"),
                            )
                            .with_kind("declaration"),
                        );
                        return Err(err);
                    }
                }
                let idx_ty = self.lower_expr(idx_expr)?;
                if !idx_ty.is_integer() {
                    return Err(c11_error(
                        self.file,
                        idx_expr.span(),
                        "E-TYPE-INDEX",
                        "type_check",
                        "array index must be integer",
                    ));
                }
                let stored_idx_ty = if matches!(idx_ty, C11Type::Enum(_)) {
                    let under = self.env.unwrap_enum(&idx_ty).clone();
                    self.emit_unwrap_enum(&idx_ty, &under);
                    under
                } else {
                    idx_ty
                };
                let idx_slot = self.alloc_slot(&stored_idx_ty, idx_expr.span())?;
                self.emit(InstructionV2::StoreLocal(idx_slot));
                steps.push(LvalueStep::Index(base_ty, idx_slot, idx_expr.span()));
                Ok((root, steps, *elem_ty))
            }
            _ => Err(c11_error(
                self.file,
                expr.span(),
                "E-C11-LVALUE",
                "type_check",
                "left-hand side of assignment must be a modifiable lvalue",
            )),
        }
    }

    fn lower_unary(
        &mut self,
        op: UnaryOp,
        inner: &Expr,
        span: &Range<usize>,
    ) -> C11Result<C11Type> {
        let src_ty = self.lower_expr(inner)?;
        if src_ty.is_poisoned() {
            self.record_suppressed_once();
            return Ok(C11Type::Error);
        }
        match op {
            UnaryOp::Plus => {
                if !src_ty.is_arithmetic() {
                    return Err(c11_error(
                        self.file,
                        span.clone(),
                        "E-TYPE-OPERATOR",
                        "type_check",
                        "unary '+' requires arithmetic operand",
                    ));
                }
                let promoted = if src_ty.is_integer() {
                    src_ty.integer_promotion(self.env)
                } else {
                    src_ty.clone()
                };
                self.emit_implicit_convert(&src_ty, &promoted, span)?;
                Ok(promoted)
            }
            UnaryOp::Neg => {
                if !src_ty.is_arithmetic() {
                    return Err(c11_error(
                        self.file,
                        span.clone(),
                        "E-TYPE-OPERATOR",
                        "type_check",
                        "unary '-' requires arithmetic operand",
                    ));
                }
                let promoted = if src_ty.is_integer() {
                    src_ty.integer_promotion(self.env)
                } else {
                    src_ty.clone()
                };
                self.emit_implicit_convert(&src_ty, &promoted, span)?;
                self.emit_unary_arith(&promoted, IntOp::Neg, FloatOp::Neg, ComplexOp::Neg, span);
                Ok(promoted)
            }
            UnaryOp::BitNot => {
                if !src_ty.is_integer() {
                    return Err(c11_error(
                        self.file,
                        span.clone(),
                        "E-TYPE-OPERATOR",
                        "type_check",
                        "unary '~' requires integer operand",
                    ));
                }
                let promoted = src_ty.integer_promotion(self.env);
                self.emit_implicit_convert(&src_ty, &promoted, span)?;
                let ir_ty = self.env.intern_ir(&promoted);
                let ovf = self.int_overflow(&promoted);
                self.emit(InstructionV2::IntOpAt {
                    ty: ir_ty,
                    op: IntOp::BitNot,
                    overflow: ovf,
                    source: self.span(span),
                });
                Ok(promoted)
            }
            UnaryOp::Not => {
                self.emit_scalar_to_bool(&src_ty, span)?;
                self.emit(InstructionV2::Not);
                let bool_id = self.env.table.bool_id();
                let i32_id = self.env.table.i32_id();
                self.emit(InstructionV2::CastAt {
                    from: bool_id,
                    to: i32_id,
                    mode: CastMode::BoolToInt,
                    source: self.span(span),
                });
                Ok(C11Type::Int)
            }
            UnaryOp::Real | UnaryOp::Imag => {
                if let Some(real_ty) = src_ty.complex_real_type() {
                    let cop = if matches!(op, UnaryOp::Real) {
                        ComplexOp::Real
                    } else {
                        ComplexOp::Imag
                    };
                    let ir_ty = self.env.intern_ir(&src_ty);
                    self.emit(InstructionV2::ComplexOpAt {
                        ty: ir_ty,
                        op: cop,
                        source: self.span(span),
                    });
                    Ok(real_ty)
                } else if src_ty.is_arithmetic() {
                    if matches!(op, UnaryOp::Imag) {
                        self.emit(InstructionV2::Drop);
                        let ir_ty = self.env.intern_ir(&src_ty);
                        self.emit(InstructionV2::ZeroInit(ir_ty));
                    }
                    Ok(src_ty)
                } else {
                    Err(c11_error(
                        self.file,
                        span.clone(),
                        "E-TYPE-OPERATOR",
                        "type_check",
                        "__real__/__imag__ requires arithmetic operand",
                    ))
                }
            }
        }
    }
}

// --- max_parse_depth ---
const MAX_PARSE_DEPTH: usize = 48;

pub(super) struct Symbols<'a> {
    pub(super) indices: &'a BTreeMap<String, usize>,
    pub(super) signatures: &'a BTreeMap<String, Signature>,
    pub(super) spans: &'a BTreeMap<String, SourceSpan>,
    pub(super) extern_imports: Option<&'a BTreeMap<String, usize>>,
    pub(super) extern_thunks: Option<&'a BTreeMap<String, usize>>,
    pub(super) globals: &'a [GlobalVarDecl],
    pub(super) sources: &'a BTreeMap<String, String>,
}

fn collect_addressed_names(tokens: &[Token]) -> BTreeSet<String> {
    let mut set = BTreeSet::new();
    for i in 0..tokens.len() {
        // asm operand storage: `"constraint" ( name )` takes the address of
        // `name` (outputs write through the pointer; inputs may alias), so the
        // named local must live in a stack cell. `StringLit (` is otherwise
        // invalid C, so the over-approximation only affects asm operands.
        if i > 0
            && matches!(tokens[i].kind, TokenKind::Symbol(ref s) if s == "(")
            && matches!(tokens[i - 1].kind, TokenKind::StringLit(_))
        {
            if let Some(Token {
                kind: TokenKind::Ident(name),
                ..
            }) = tokens.get(i + 1)
            {
                set.insert(name.clone());
            }
        }
        if matches!(tokens[i].kind, TokenKind::Symbol(ref s) if s == "&") {
            let mut j = i + 1;
            while matches!(tokens.get(j), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == "(")
            {
                j += 1;
            }
            if let Some(Token {
                kind: TokenKind::Ident(name),
                ..
            }) = tokens.get(j)
            {
                set.insert(name.clone());
            }
        }
    }
    set
}

pub(super) fn lower_bag(
    def: &FunctionDecl,
    symbols: &Symbols<'_>,
    env: &mut C11TypeEnv,
    emit_ir: bool,
    facts: Option<&mut AnalysisFacts>,
    bag: &mut DiagnosticBag,
    recovery_steps: &mut usize,
) -> Option<FunctionIrV2> {
    let steps_in = *recovery_steps;
    match lower_impl(def, symbols, env, emit_ir, facts, Some(bag), steps_in) {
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

// --- order_globals_fn ---
// File-scope global materialization order.
//
// A function body references file-scope globals directly (`table[0]`) and
// indirectly through other globals' initializers (`static const T *const
// t[] = { &a, &b };` needs `a`/`b` materialized before `t`). This module
// computes the transitive reference closure and orders it
// dependencies-first; initializer cycles fall back to declaration order.

fn order_globals<'a>(
    globals: &'a [GlobalVarDecl],
    body_tokens: &[Token],
) -> Vec<&'a GlobalVarDecl> {
    let by_name: BTreeMap<&str, &GlobalVarDecl> =
        globals.iter().map(|gv| (gv.name.as_str(), gv)).collect();
    let mut needed: BTreeSet<&str> = BTreeSet::new();
    for tok in body_tokens {
        if let TokenKind::Ident(n) = &tok.kind {
            if let Some(gv) = by_name.get(n.as_str()) {
                needed.insert(gv.name.as_str());
            }
        }
    }
    let mut worklist: Vec<&str> = needed.iter().copied().collect();
    while let Some(name) = worklist.pop() {
        let Some(gv) = by_name.get(name).copied() else {
            continue;
        };
        let Some(init_toks) = gv.init_tokens.as_ref() else {
            continue;
        };
        for tok in init_toks {
            if let TokenKind::Ident(n) = &tok.kind {
                if let Some(dep) = by_name.get(n.as_str()) {
                    if needed.insert(dep.name.as_str()) {
                        worklist.push(dep.name.as_str());
                    }
                }
            }
        }
    }
    let mut ordered: Vec<&GlobalVarDecl> = Vec::new();
    let mut done: BTreeSet<&str> = BTreeSet::new();
    let mut visiting: BTreeSet<&str> = BTreeSet::new();
    for name in needed.iter() {
        visit_global(
            name,
            &by_name,
            &needed,
            &mut visiting,
            &mut done,
            &mut ordered,
        );
    }
    ordered
}

/// Orders EVERY file-scope global (declaration-order fallback) with its
/// transitive initializer dependencies resolved first. Used by the synthetic
/// module init function (`global_init_fn`), which must bind and initialize
/// all globals of the module — not only the ones a single function body
/// references.
fn order_all_globals(globals: &[GlobalVarDecl]) -> Vec<&GlobalVarDecl> {
    let by_name: BTreeMap<&str, &GlobalVarDecl> =
        globals.iter().map(|gv| (gv.name.as_str(), gv)).collect();
    let mut needed: BTreeSet<&str> = by_name.keys().copied().collect();
    let mut worklist: Vec<&str> = needed.iter().copied().collect();
    while let Some(name) = worklist.pop() {
        let Some(gv) = by_name.get(name).copied() else {
            continue;
        };
        let Some(init_toks) = gv.init_tokens.as_ref() else {
            continue;
        };
        for tok in init_toks {
            if let TokenKind::Ident(n) = &tok.kind {
                if let Some(dep) = by_name.get(n.as_str()) {
                    if needed.insert(dep.name.as_str()) {
                        worklist.push(dep.name.as_str());
                    }
                }
            }
        }
    }
    let mut ordered: Vec<&GlobalVarDecl> = Vec::new();
    let mut done: BTreeSet<&str> = BTreeSet::new();
    let mut visiting: BTreeSet<&str> = BTreeSet::new();
    for name in needed.iter() {
        visit_global(
            name,
            &by_name,
            &needed,
            &mut visiting,
            &mut done,
            &mut ordered,
        );
    }
    ordered
}

#[allow(clippy::too_many_arguments)]
fn visit_global<'a>(
    name: &'a str,
    by_name: &BTreeMap<&'a str, &'a GlobalVarDecl>,
    needed: &BTreeSet<&'a str>,
    visiting: &mut BTreeSet<&'a str>,
    done: &mut BTreeSet<&'a str>,
    ordered: &mut Vec<&'a GlobalVarDecl>,
) {
    if done.contains(name) || visiting.contains(name) || !needed.contains(name) {
        return;
    }
    visiting.insert(name);
    if let Some(gv) = by_name.get(name).copied() {
        if let Some(init_toks) = gv.init_tokens.as_ref() {
            for tok in init_toks {
                if let TokenKind::Ident(n) = &tok.kind {
                    visit_global(n.as_str(), by_name, needed, visiting, done, ordered);
                }
            }
        }
        visiting.remove(name);
        done.insert(name);
        ordered.push(gv);
    } else {
        visiting.remove(name);
        done.insert(name);
    }
}

// --- parse_asm_statement ---
impl<'a> BodyLowerer<'a, '_, '_> {
    /// Parses and lowers a GNU extended inline assembly statement:
    ///
    /// `asm [volatile] [inline] ( template
    ///     [ : output-operands [ : input-operands [ : clobbers ] ] ] ) ;`
    ///
    /// The asm spellings (`asm`, `__asm`, `__asm__`, `asm_inline`) are only
    /// keywords under the `c11-native` profile; other profiles never reach
    /// this arm and keep treating them as plain identifiers. Each output
    /// operand lowers to the address of its lvalue (the C emitter prints the
    /// pointer dereferenced through the operand's pointee type); each input
    /// operand lowers to its value. `asm goto` is rejected: the portable VM
    /// cannot model control transfers out of an opaque asm statement.
    fn parse_asm_statement(&mut self) -> C11Result<bool> {
        let start = self.current_span();
        if !(self.consume_kw("asm")
            || self.consume_kw("__asm__")
            || self.consume_kw("__asm")
            || self.consume_kw("asm_inline"))
        {
            return Err(c11_error(
                self.file,
                start,
                "E-C11-SYNTAX",
                "parse",
                "expected inline assembly keyword",
            ));
        }
        let mut volatile = false;
        loop {
            if self.consume_kw("volatile") || self.consume_kw("__volatile__") {
                volatile = true;
            } else if self.consume_kw("inline") {
                // `asm inline` (GCC): marks the block as size-optimizable;
                // there is no distinct lowering for it here.
            } else {
                break;
            }
        }
        if self.consume_kw("goto") {
            return Err(c11_error(
                self.file,
                self.current_span(),
                "E-C11-ASM-GOTO",
                "parse",
                "`asm goto` transfers control out of the asm statement, which the portable VM cannot model",
            ));
        }
        self.expect_sym("(")?;
        let template = self.parse_asm_template()?;
        let mut operands = Vec::new();
        let mut clobbers: Vec<String> = Vec::new();
        let mut section = 0usize;
        while self.consume_sym(":") {
            section += 1;
            match section {
                1 => self.parse_asm_operands(true, &mut operands)?,
                2 => self.parse_asm_operands(false, &mut operands)?,
                _ => self.parse_asm_clobbers(&mut clobbers)?,
            }
        }
        let close = self.expect_sym(")")?;
        self.expect_sym(";")?;
        let source = start.start..close.end;
        self.emit(InstructionV2::AsmAt {
            template,
            volatile,
            operands,
            clobbers,
            source: self.span(&source),
        });
        Ok(false)
    }

    /// One or more adjacent string literals, concatenated (GCC allows the
    /// template to be split across literals).
    fn parse_asm_template(&mut self) -> C11Result<String> {
        let mut template = String::new();
        let mut literals = 0usize;
        while let Some(Token {
            kind: TokenKind::StringLit(bytes),
            ..
        }) = self.peek()
        {
            template.push_str(&String::from_utf8_lossy(bytes));
            self.index += 1;
            literals += 1;
        }
        if literals == 0 {
            return Err(c11_error(
                self.file,
                self.current_span(),
                "E-C11-SYNTAX",
                "parse",
                "expected asm template string literal",
            ));
        }
        Ok(template)
    }

    /// Parses one operand list. Output operands lower to the address of the
    /// parenthesized lvalue; input operands lower to their value. The operand
    /// type follows the emitter contract: outputs carry the pointee type the
    /// asm writes through, inputs carry the value type.
    fn parse_asm_operands(
        &mut self,
        is_output: bool,
        operands: &mut Vec<AsmOperandV2>,
    ) -> C11Result<()> {
        if self.peek_sym(":") || self.peek_sym(")") {
            return Ok(());
        }
        loop {
            let mut name = None;
            if self.consume_sym("[") {
                name = Some(match self.peek() {
                    Some(Token {
                        kind: TokenKind::Ident(text),
                        ..
                    }) => {
                        let taken = text.clone();
                        self.index += 1;
                        taken
                    }
                    _ => {
                        return Err(c11_error(
                            self.file,
                            self.current_span(),
                            "E-C11-SYNTAX",
                            "parse",
                            "expected asm operand name after `[`",
                        ));
                    }
                });
                self.expect_sym("]")?;
            }
            let constraint = match self.peek() {
                Some(Token {
                    kind: TokenKind::StringLit(bytes),
                    ..
                }) => {
                    let taken = String::from_utf8_lossy(bytes).into_owned();
                    self.index += 1;
                    taken
                }
                _ => {
                    return Err(c11_error(
                        self.file,
                        self.current_span(),
                        "E-C11-SYNTAX",
                        "parse",
                        "expected asm operand constraint string",
                    ));
                }
            };
            // `+` marks a read-write output: the emitter prints the same
            // dereferenced pointer form and the downstream compiler reads the
            // initial value through it.
            let head = constraint.trim_start().as_bytes().first().copied();
            let starts_output = head == Some(b'=') || head == Some(b'+');
            if is_output != starts_output {
                return Err(c11_error(
                    self.file,
                    self.current_span(),
                    "E-C11-SYNTAX",
                    "parse",
                    if is_output {
                        "asm output operand constraint must start with `=`"
                    } else {
                        "asm input operand constraint must not start with `=`"
                    },
                ));
            }
            self.expect_sym("(")?;
            let expr = self.parse_expr()?;
            let ty = if is_output {
                let ptr_ty = self.lower_addr_of(&expr, &expr.span())?;
                let C11Type::Pointer { ref target, .. } = ptr_ty else {
                    return Err(c11_error(
                        self.file,
                        expr.span(),
                        "E-C11-LVALUE",
                        "type_check",
                        "asm output operand must be a modifiable lvalue",
                    ));
                };
                self.env.intern_ir(target)
            } else {
                let val_ty = self.lower_expr_decayed(&expr)?;
                self.env.intern_ir(&val_ty)
            };
            self.expect_sym(")")?;
            operands.push(AsmOperandV2 {
                name,
                constraint,
                ty,
                is_output,
            });
            if !self.consume_sym(",") {
                break;
            }
        }
        Ok(())
    }

    /// A comma-separated clobber list of string literals.
    fn parse_asm_clobbers(&mut self, clobbers: &mut Vec<String>) -> C11Result<()> {
        if self.peek_sym(":") || self.peek_sym(")") {
            return Ok(());
        }
        loop {
            match self.peek() {
                Some(Token {
                    kind: TokenKind::StringLit(bytes),
                    ..
                }) => {
                    clobbers.push(String::from_utf8_lossy(bytes).into_owned());
                    self.index += 1;
                }
                _ => {
                    return Err(c11_error(
                        self.file,
                        self.current_span(),
                        "E-C11-SYNTAX",
                        "parse",
                        "expected asm clobber string",
                    ));
                }
            }
            if !self.consume_sym(",") {
                break;
            }
        }
        Ok(())
    }
}

// --- parse_block ---
impl<'a> BodyLowerer<'a, '_, '_> {
    fn parse_block(&mut self, push_scope: bool) -> C11Result<bool> {
        if self.block_depth.depth() >= MAX_PARSE_DEPTH {
            return Err(c11_error(
                self.file,
                self.current_span(),
                "E-C11-SYNTAX",
                "parse",
                "block nesting exceeds maximum depth",
            ));
        }
        self.expect_sym("{")?;
        let _ = self.block_depth.enter();
        if self.stmt_expr_depth != usize::MAX {
            self.stmt_expr_depth += 1;
        }
        if push_scope {
            self.scopes.push(BTreeMap::new());
            self.env.local_type_scopes.push(BTreeMap::new());
            self.emit(InstructionV2::ScopeEnter);
        }
        let mut terminates = false;
        let mut terminated_at: Option<Range<usize>> = None;
        let mut warned_unreachable = false;
        while !self.consume_sym("}") {
            if self.peek().is_none() {
                if self.in_recovery_mode() {
                    let err = c11_error(
                        self.file,
                        self.current_span(),
                        "E-C11-SYNTAX",
                        "parse",
                        "expected symbol }",
                    );
                    self.push_diag(err);
                    break;
                }
                self.block_depth.leave();
                if self.stmt_expr_depth != usize::MAX {
                    self.stmt_expr_depth -= 1;
                }
                if push_scope {
                    self.scopes.pop();
                    self.env.local_type_scopes.pop();
                }
                return Err(c11_error(
                    self.file,
                    self.current_span(),
                    "E-C11-SYNTAX",
                    "parse",
                    "expected symbol }",
                ));
            }
            if self.consume_sym(";") {
                continue;
            }
            // A `label:` resets reachability inside this block
            let is_label = matches!(
                (self.tokens.get(self.index), self.tokens.get(self.index + 1)),
                (
                    Some(Token { kind: TokenKind::Ident(_), .. }),
                    Some(Token { kind: TokenKind::Symbol(s), .. })
                ) if s == ":"
            );
            if is_label {
                terminated_at = None;
                warned_unreachable = false;
            } else if let Some(ref tspan) = terminated_at {
                if !warned_unreachable && self.in_recovery_mode() {
                    warned_unreachable = true;
                    let stmt_span = self.current_span();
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
                            self.file,
                            tspan.start,
                            tspan.end,
                            "control flow terminates here",
                        )
                        .with_kind("terminator"),
                    );
                    self.push_warning(w);
                }
            }
            self.last_poison_root = None;
            self.cascade_recorded_in_expr = false;
            self.last_terminator_span = None;
            let prev_idx = self.index;
            let stmt_is_loop_jump = self.peek_kw("break") || self.peek_kw("continue");
            let res = if self.peek_kw("_Static_assert") || self.peek_kw("static_assert") {
                parse_static_assert_decl(
                    self.tokens,
                    &mut self.index,
                    self.file,
                    self.source_len,
                    self.env,
                )
                .map(|()| false)
            } else if matches!(
                (self.tokens.get(self.index), self.tokens.get(self.index + 1)),
                (
                    Some(Token { kind: TokenKind::Symbol(a), .. }),
                    Some(Token { kind: TokenKind::Symbol(b), .. })
                ) if a == "[" && b == "["
            ) {
                match parse_c23_attributes(self.tokens, &mut self.index, self.file, self.source_len)
                {
                    Ok(attrs) => {
                        if self.consume_sym(";") {
                            self.last_stmt_had_fallthrough_attr = attrs.fallthrough;
                            Ok(false)
                        } else if is_type_specifier_start(self.peek(), self.env) {
                            self.parse_local_decl_with_attrs(attrs)
                                .and_then(|()| self.expect_sym(";").map(|_| false))
                        } else {
                            self.parse_statement()
                        }
                    }
                    Err(e) => Err(e),
                }
            } else if is_type_specifier_start(self.peek(), self.env) {
                self.parse_local_decl()
                    .and_then(|()| self.expect_sym(";").map(|_| false))
            } else {
                self.parse_statement()
            };
            match res {
                Ok(t) => {
                    if t {
                        terminates = true;
                    }
                    let direct_term = self.last_terminator_span.take();
                    if terminated_at.is_none() && (t || stmt_is_loop_jump) {
                        terminated_at = direct_term
                            .or_else(|| self.tokens.get(prev_idx).map(|tok| tok.span.clone()));
                    }
                }
                Err(err) if self.in_recovery_mode() => {
                    self.push_diag(err);
                    if !self.recover_to_stmt_boundary(prev_idx) {
                        break;
                    }
                }
                Err(err) => {
                    self.block_depth.leave();
                    if self.stmt_expr_depth != usize::MAX {
                        self.stmt_expr_depth -= 1;
                    }
                    if push_scope {
                        self.scopes.pop();
                        self.env.local_type_scopes.pop();
                    }
                    return Err(err);
                }
            }
        }
        if push_scope {
            self.emit(InstructionV2::ScopeExit);
            if let Some(popped) = self.scopes.pop() {
                self.env.local_type_scopes.pop();
                self.check_unused_scope(&popped);
            }
        }
        self.block_depth.leave();
        if self.stmt_expr_depth != usize::MAX {
            self.stmt_expr_depth -= 1;
        }
        Ok(terminates)
    }

    fn parse_local_decl(&mut self) -> C11Result<()> {
        self.parse_local_decl_with_attrs(super::C23Attrs::default())
    }
}

// --- parse_expr ---
impl<'a> BodyLowerer<'a, '_, '_> {
    fn parse_expr(&mut self) -> C11Result<Expr> {
        if self.expr_depth.depth() >= MAX_PARSE_DEPTH {
            return Err(c11_error(
                self.file,
                self.current_span(),
                "E-C11-SYNTAX",
                "parse",
                "expression nesting exceeds maximum depth",
            ));
        }
        let _ = self.expr_depth.enter();
        let res = self.parse_expr_inner();
        self.expr_depth.leave();
        res
    }

    fn parse_expr_inner(&mut self) -> C11Result<Expr> {
        let mut lhs = self.parse_expr_no_comma()?;
        while self.consume_sym(",") {
            let rhs = self.parse_expr_no_comma()?;
            let span = lhs.span().start..rhs.span().end;
            lhs = Expr::Comma(Box::new(lhs), Box::new(rhs), span);
        }
        Ok(lhs)
    }

    fn parse_expr_no_comma(&mut self) -> C11Result<Expr> {
        self.parse_assign()
    }

    fn parse_assign(&mut self) -> C11Result<Expr> {
        let lhs = self.parse_ternary()?;
        let op = match self.peek() {
            Some(Token {
                kind: TokenKind::Symbol(s),
                ..
            }) => match s.as_str() {
                "=" => Some(None),
                "+=" => Some(Some(BinOp::Add)),
                "-=" => Some(Some(BinOp::Sub)),
                "*=" => Some(Some(BinOp::Mul)),
                "/=" => Some(Some(BinOp::Div)),
                "%=" => Some(Some(BinOp::Rem)),
                "<<=" => Some(Some(BinOp::Shl)),
                ">>=" => Some(Some(BinOp::Shr)),
                "&=" => Some(Some(BinOp::BitAnd)),
                "^=" => Some(Some(BinOp::BitXor)),
                "|=" => Some(Some(BinOp::BitOr)),
                _ => None,
            },
            _ => None,
        };
        if let Some(compound) = op {
            self.index += 1;
            let rhs = self.parse_assign()?;
            let span = lhs.span().start..rhs.span().end;
            return Ok(Expr::Assign(Box::new(lhs), compound, Box::new(rhs), span));
        }
        Ok(lhs)
    }

    fn parse_ternary(&mut self) -> C11Result<Expr> {
        let cond = self.parse_binary(1)?;
        if self.consume_sym("?") {
            let yes = self.parse_expr()?;
            self.expect_sym(":")?;
            let no = self.parse_ternary()?;
            let span = cond.span().start..no.span().end;
            return Ok(Expr::Ternary(
                Box::new(cond),
                Box::new(yes),
                Box::new(no),
                span,
            ));
        }
        Ok(cond)
    }

    fn parse_binary(&mut self, min_prec: u8) -> C11Result<Expr> {
        let mut left = self.parse_unary()?;
        while let Some(Token {
            kind: TokenKind::Symbol(s),
            ..
        }) = self.peek()
        {
            let Some((op, prec)) = binary_op(s) else {
                break;
            };
            if prec < min_prec {
                break;
            }
            self.index += 1;
            let right = self.parse_binary(prec + 1)?;
            let span = left.span().start..right.span().end;
            left = Expr::Binary(op, Box::new(left), Box::new(right), span);
        }
        Ok(left)
    }

    fn parse_unary(&mut self) -> C11Result<Expr> {
        let span = self.current_span();
        if let Some(builtin) = self.try_parse_builtin_unary() {
            return builtin;
        }
        if self.consume_kw("__real__") {
            let operand = self.parse_unary()?;
            let end = operand.span().end;
            return Ok(Expr::Unary(
                UnaryOp::Real,
                Box::new(operand),
                span.start..end,
            ));
        }
        if self.consume_kw("__imag__") {
            let operand = self.parse_unary()?;
            let end = operand.span().end;
            return Ok(Expr::Unary(
                UnaryOp::Imag,
                Box::new(operand),
                span.start..end,
            ));
        }
        let cast_entry = self.peek_sym("(")
            && (is_type_specifier_start(self.tokens.get(self.index + 1), self.env)
                || is_declaration_attribute_start(self.tokens, self.index + 1));
        if cast_entry {
            self.index += 1;
            let (ty, q) = parse_type_specifier_with_quals(
                self.tokens,
                &mut self.index,
                self.file,
                self.source_len,
                self.env,
            )?;
            let (mut ty, _) =
                parse_pointer_stars(ty, q, self.tokens, &mut self.index, self.file, self.env)?;
            // GNU cast attribute: `( __force unsigned long )x` consumes
            // declaration attributes between '(' and the type as well.
            while is_declaration_attribute_start(self.tokens, self.index) {
                consume_declaration_attribute(
                    self.tokens,
                    &mut self.index,
                    self.file,
                    self.source_len,
                )?;
            }
            // Optional array suffix for compound literal `(int[]){ 1, 2, 3 }` or `(int[4]){ ... }`
            let mut is_unsized_array_lit = false;
            if matches!(
                (self.tokens.get(self.index), self.tokens.get(self.index + 1)),
                (
                    Some(Token { kind: TokenKind::Symbol(a), .. }),
                    Some(Token { kind: TokenKind::Symbol(b), .. })
                ) if a == "[" && b == "]"
            ) {
                self.index += 2;
                is_unsized_array_lit = true;
            } else if self.peek_sym("[") {
                ty = parse_array_suffixes(
                    ty,
                    self.tokens,
                    &mut self.index,
                    self.file,
                    self.source_len,
                    self.env,
                )?;
            }
            self.expect_sym(")")?;
            if self.peek_sym("{") {
                let init = self.parse_initializer()?;
                let end = match &init {
                    InitItem::List(_, sp) => sp.end,
                    InitItem::Expr(e) => e.span().end,
                };
                if is_unsized_array_lit {
                    let count = match &init {
                        InitItem::List(items, _) => items.len().max(1) as u64,
                        InitItem::Expr(Expr::StringLit(bytes, _)) => (bytes.len() + 1) as u64,
                        _ => 1,
                    };
                    ty = C11Type::Array(Box::new(ty), count);
                    self.env.intern_ir(&ty);
                }
                return Ok(Expr::CompoundLiteral(ty, Box::new(init), span.start..end));
            }
            let operand = self.parse_unary()?;
            let end = operand.span().end;
            return Ok(Expr::Cast(ty, Box::new(operand), span.start..end));
        }
        if self.consume_sym("++") {
            let e = self.parse_unary()?;
            let end = e.span().end;
            let one = Expr::IntLit(C11Type::Int, 1, span.clone());
            return Ok(Expr::Assign(
                Box::new(e),
                Some(BinOp::Add),
                Box::new(one),
                span.start..end,
            ));
        }
        if self.consume_sym("--") {
            let e = self.parse_unary()?;
            let end = e.span().end;
            let one = Expr::IntLit(C11Type::Int, 1, span.clone());
            return Ok(Expr::Assign(
                Box::new(e),
                Some(BinOp::Sub),
                Box::new(one),
                span.start..end,
            ));
        }
        if self.consume_sym("&") {
            let e = self.parse_unary()?;
            let end = e.span().end;
            return Ok(Expr::AddrOf(Box::new(e), span.start..end));
        }
        if self.consume_sym("*") {
            let e = self.parse_unary()?;
            let end = e.span().end;
            return Ok(Expr::Deref(Box::new(e), span.start..end));
        }
        if self.consume_sym("+") {
            let e = self.parse_unary()?;
            let end = e.span().end;
            return Ok(Expr::Unary(UnaryOp::Plus, Box::new(e), span.start..end));
        }
        if self.consume_sym("-") {
            let e = self.parse_unary()?;
            let end = e.span().end;
            return Ok(Expr::Unary(UnaryOp::Neg, Box::new(e), span.start..end));
        }
        if self.consume_sym("!") {
            let e = self.parse_unary()?;
            let end = e.span().end;
            return Ok(Expr::Unary(UnaryOp::Not, Box::new(e), span.start..end));
        }
        if self.consume_sym("~") {
            let e = self.parse_unary()?;
            let end = e.span().end;
            return Ok(Expr::Unary(UnaryOp::BitNot, Box::new(e), span.start..end));
        }
        self.parse_postfix()
    }
}

// --- parse_expr_builtins ---
// `sizeof` / `_Alignof` / `offsetof` unary hooks and the explicit
// pointer↔integer cast emitter, split out of `parse_expr.rs` and
// `eval_sizeof_expr.rs` to keep those dispatchers within the layout budget.

impl<'a> BodyLowerer<'a, '_, '_> {
    /// Tries the builtin unary prefixes at the current token; returns
    /// `None` when none of them matches so the caller keeps parsing.
    fn try_parse_builtin_unary(&mut self) -> Option<C11Result<Expr>> {
        match self.parse_builtin_unary_inner() {
            Ok(Some(expr)) => Some(Ok(expr)),
            Ok(None) => None,
            Err(e) => Some(Err(e)),
        }
    }

    fn parse_builtin_unary_inner(&mut self) -> C11Result<Option<Expr>> {
        let span = self.current_span();
        if self.consume_kw("sizeof") {
            if self.peek_sym("(")
                && is_type_specifier_start(self.tokens.get(self.index + 1), self.env)
            {
                self.index += 1;
                let (ty, q) = parse_type_specifier_with_quals(
                    self.tokens,
                    &mut self.index,
                    self.file,
                    self.source_len,
                    self.env,
                )?;
                let (ty, _) =
                    parse_pointer_stars(ty, q, self.tokens, &mut self.index, self.file, self.env)?;
                let end = self.expect_sym(")")?.end;
                return Ok(Some(Expr::SizeofType(ty, span.start..end)));
            }
            let operand = self.parse_unary()?;
            let end = operand.span().end;
            return Ok(Some(Expr::SizeofValue(Box::new(operand), span.start..end)));
        }
        if self.consume_kw("_Alignof") || self.consume_kw("alignof") {
            self.expect_sym("(")?;
            let (ty, q) = parse_type_specifier_with_quals(
                self.tokens,
                &mut self.index,
                self.file,
                self.source_len,
                self.env,
            )?;
            let (ty, _) =
                parse_pointer_stars(ty, q, self.tokens, &mut self.index, self.file, self.env)?;
            let end = self.expect_sym(")")?.end;
            return Ok(Some(Expr::AlignofType(ty, span.start..end)));
        }
        // offsetof(T, m) expands to this builtin (virtual stddef.h); fold the
        // member offset at parse time from the interned IR layout.
        if let Some(Token {
            kind: TokenKind::Ident(name),
            ..
        }) = self.peek()
        {
            if name == "__builtin_offsetof" {
                self.index += 1;
                self.expect_sym("(")?;
                let (ty, q) = parse_type_specifier_with_quals(
                    self.tokens,
                    &mut self.index,
                    self.file,
                    self.source_len,
                    self.env,
                )?;
                let (ty, _) =
                    parse_pointer_stars(ty, q, self.tokens, &mut self.index, self.file, self.env)?;
                self.expect_sym(",")?;
                let (member, member_span) = self.expect_ident()?;
                let end = self.expect_sym(")")?.end;
                let Some(offset) = self.env.offsetof_fold(&ty, &member) else {
                    let desc = self.env.display_name(&ty);
                    return Err(c11_error(
                        self.file,
                        member_span,
                        "E-TYPE-UNKNOWN-FIELD",
                        "type_check",
                        format!("offsetof: {desc} has no field {member}"),
                    ));
                };
                return Ok(Some(Expr::IntLit(C11Type::ULong, offset, span.start..end)));
            }
        }
        Ok(None)
    }

    /// C11 6.3.2.3: explicit pointer↔integer casts are well-defined
    /// (implementation-defined value / mapping; null round-trips to 0).
    fn emit_ptr_int_cast(
        &mut self,
        from: &C11Type,
        to: &C11Type,
        mode: CastMode,
        span: &Range<usize>,
    ) {
        let fir = self.env.intern_ir(from);
        let tir = self.env.intern_ir(to);
        self.emit(InstructionV2::CastAt {
            from: fir,
            to: tir,
            mode,
            source: self.span(span),
        });
    }
}

// --- parse_local_decl_with_attrs ---
impl<'a> BodyLowerer<'a, '_, '_> {
    fn parse_local_decl_with_attrs(&mut self, mut attrs: super::C23Attrs) -> C11Result<()> {
        let extra_attrs =
            parse_c23_attributes(self.tokens, &mut self.index, self.file, self.source_len)?;
        attrs.merge(extra_attrs);
        // ISO C23 §6.7.1: `auto x = expr;` object type inference
        if self.env.mode.is_c23()
            && self.peek_kw("auto")
            && matches!(
                (
                    self.tokens.get(self.index + 1),
                    self.tokens.get(self.index + 2)
                ),
                (
                    Some(Token { kind: TokenKind::Ident(_), .. }),
                    Some(Token { kind: TokenKind::Symbol(s), .. })
                ) if s == "="
            )
        {
            self.index += 1; // consume `auto`
            let name = self.lower_auto_inferred_local()?;
            if attrs.maybe_unused {
                if let Some(loc) = self.find_local_mut(&name) {
                    loc.suppressed_unused = true;
                }
            }
            return Ok(());
        }
        let is_static_local = self.peek_kw("static");
        let is_constexpr_local = self.peek_kw("constexpr");
        // Handle C23 `typeof(local_var)` / `typeof_unqual(local_var)` cleanly before global type parser
        let outer_local_flag = std::mem::replace(&mut self.env.parsing_local_decl, true);
        let (base_ty, mut base_quals) = self.parse_local_decl_base_type()?;
        self.env.parsing_local_decl = outer_local_flag;
        if is_constexpr_local {
            base_quals.is_const = true;
        }
        // ISO C11 §6.7p1: a declaration may consist of declaration-specifiers with no
        // init-declarator (pure type declaration), e.g. `enum { A = 1 };` or
        // `struct S { int x; };` used for local type definitions.
        if matches!(
            self.tokens.get(self.index),
            Some(Token { kind: TokenKind::Symbol(s), .. }) if s == ";"
        ) {
            // leave `;` for the caller, which finishes the declaration
            return Ok(());
        }
        let mut declared_names: Vec<String> = Vec::new();
        loop {
            let saved = self.index;
            let (ty_stars, star_quals) = parse_pointer_stars(
                base_ty.clone(),
                base_quals,
                self.tokens,
                &mut self.index,
                self.file,
                self.env,
            )?;
            let is_vla_candidate = matches!(
                (self.tokens.get(self.index), self.tokens.get(self.index + 1)),
                (
                    Some(Token { kind: TokenKind::Ident(_), .. }),
                    Some(Token { kind: TokenKind::Symbol(s), .. })
                ) if s == "["
            );
            let mut unsized_array_decl: Option<(String, C11Type, Qualifiers, Range<usize>)> = None;
            if is_vla_candidate {
                let (name, span) = self.expect_ident()?;
                self.expect_sym("[")?;
                if self.consume_sym("]") {
                    // ISO C11 §6.7.9p22: unsized local array `T arr[] = { ... };`
                    let inferred_len = count_initializer_elements(self.tokens, self.index);
                    if inferred_len > 0 {
                        let arr_ty = C11Type::Array(Box::new(ty_stars.clone()), inferred_len);
                        self.env.intern_ir(&arr_ty);
                        unsized_array_decl = Some((name, arr_ty, star_quals, span));
                    } else {
                        self.index = saved;
                    }
                } else {
                    let len_expr = self.parse_expr()?;
                    self.expect_sym("]")?;
                    if len_expr.const_int_value(self.env).is_some() {
                        self.index = saved;
                    } else {
                        if star_quals.is_atomic {
                            return Err(c11_error(
                                self.file,
                                span,
                                "E-TYPE-ATOMIC-INVALID",
                                "type_check",
                                "'_Atomic' qualifier cannot be applied to a VLA",
                            ));
                        }
                        let len_ty = self.lower_expr(&len_expr)?;
                        if !len_ty.is_integer() {
                            return Err(c11_error(
                                self.file,
                                len_expr.span(),
                                "E-TYPE-ARRAY-LENGTH",
                                "type_check",
                                "VLA length must have integer type",
                            ));
                        }
                        let vla_ty = C11Type::Vla(Box::new(ty_stars));
                        let ptr_ir = self.env.intern_ir(&vla_ty);
                        let slot = self.alloc_slot(&vla_ty, span.clone())?;
                        self.emit(InstructionV2::StackAllocAt {
                            ptr_ty: ptr_ir,
                            count_on_stack: true,
                            readonly: false,
                            source: self.span(&span),
                        });
                        self.emit(InstructionV2::StoreLocal(slot));
                        self.register_local(
                            name,
                            slot,
                            vla_ty,
                            star_quals,
                            false,
                            false,
                            InitState::Initialized,
                            false,
                            None,
                            span,
                        )?;
                        if !self.consume_sym(",") {
                            break;
                        }
                        continue;
                    }
                }
            } else {
                self.index = saved;
            }

            let (name, ty, quals, span) = if let Some(inferred) = unsized_array_decl {
                inferred
            } else {
                parse_declarator(
                    base_ty.clone(),
                    base_quals,
                    self.tokens,
                    &mut self.index,
                    self.file,
                    self.source_len,
                    self.env,
                )?
            };
            if ty == C11Type::Void {
                return Err(c11_error(
                    self.file,
                    span,
                    "E-TYPE-INCOMPLETE",
                    "type_check",
                    "variable cannot have incomplete type void",
                ));
            }
            // Review r2 stopgaps R2-01/R2-02 (decision 27, reworked
            // 2026-12-13): a mutable `static` local WITH an initializer would
            // replay it at every call entry, so mutations are lost across
            // calls — still rejected. An UNINITIALIZED mutable `static` local
            // now lowers to real program-lifetime storage (a unique
            // GlobalCell, zero-filled per C11 6.7.10; see declare_cell_local
            // and declare_plain_local), which is what cJSON's
            // `static char version[15]` needs.
            if is_static_local && !quals.is_const && self.peek_sym("=") {
                self.push_diag(utiny_frontend_spi::unsupported_feature(
                    self.file,
                    span.clone(),
                    "mutable.static.local.init",
                    &format!(
                        "static local '{name}' is mutable and initialized; uninitialized mutable static locals are supported"
                    ),
                    "drop the initializer, add `const`, or use an automatic (non-static) variable instead",
                ));
            }
            if let Some(prev) = self.scopes.last().and_then(|s| s.get(&name)) {
                let mut err = c11_error(
                    self.file,
                    span,
                    "E-C11-DECLARATION",
                    "type_check",
                    format!("duplicate declaration of {name}"),
                );
                err.related.push(RelatedSpan::new(
                    self.file,
                    prev.declaration.start,
                    prev.declaration.end,
                    "previous declaration",
                ));
                return Err(err);
            }

            let needs_cell = self.addressed.contains(&name) || type_needs_stack_cell(self.env, &ty);
            if needs_cell {
                if self.declare_cell_local(name.clone(), ty, quals, span, is_static_local)? {
                    declared_names.push(name);
                }
            } else if self.declare_plain_local(
                name.clone(),
                ty,
                quals,
                span,
                is_static_local,
                is_constexpr_local,
            )? {
                declared_names.push(name);
            }
            if !self.consume_sym(",") {
                break;
            }
        }
        if attrs.maybe_unused {
            for dname in declared_names {
                if let Some(loc) = self.find_local_mut(&dname) {
                    loc.suppressed_unused = true;
                }
            }
        }
        Ok(())
    }
}

// --- auto_inference ---
impl<'a> BodyLowerer<'a, '_, '_> {
    /// Lower an ISO C23 `auto name = expr;` local. The type is inferred from
    /// the initializer; a variable that is addressed or holds an aggregate is
    /// wrapped in a slot cell like any other such local.
    fn lower_auto_inferred_local(&mut self) -> C11Result<String> {
        let (name, span) = self.expect_ident()?;
        self.expect_sym("=")?;
        let init_expr = self.parse_expr_no_comma()?;
        let init_ty = self.lower_expr(&init_expr)?;
        let needs_cell = self.addressed.contains(&name)
            || matches!(init_ty, C11Type::Array(..) | C11Type::Union(_));
        if needs_cell {
            let cell_ptr_ty = C11Type::Pointer {
                target: Box::new(init_ty.clone()),
                quals: Qualifiers::default(),
            };
            let cell_ptr_ir = self.env.intern_ir(&cell_ptr_ty);
            let tmp_val = self.alloc_slot(&init_ty, span.clone())?;
            self.emit(InstructionV2::StoreLocal(tmp_val));
            let slot = self.alloc_slot(&cell_ptr_ty, span.clone())?;
            self.emit(InstructionV2::StackAllocAt {
                ptr_ty: cell_ptr_ir,
                count_on_stack: false,
                readonly: false,
                source: self.span(&span),
            });
            self.emit(InstructionV2::StoreLocal(slot));
            self.emit(InstructionV2::LoadLocal(slot));
            self.emit(InstructionV2::LoadLocal(tmp_val));
            self.emit(InstructionV2::StorePtrAt {
                ptr_ty: cell_ptr_ir,
                volatile: false,
                atomic: false,
                source: self.span(&span),
            });
            self.register_local(
                name.clone(),
                slot,
                init_ty,
                Qualifiers::default(),
                true,
                false,
                InitState::Initialized,
                false,
                None,
                span,
            )?;
        } else {
            let slot = self.alloc_slot(&init_ty, span.clone())?;
            self.emit(InstructionV2::StoreLocal(slot));
            self.register_local(
                name.clone(),
                slot,
                init_ty,
                Qualifiers::default(),
                false,
                false,
                InitState::Initialized,
                false,
                None,
                span,
            )?;
        }
        Ok(name)
    }
}

// --- base_type ---
impl<'a> BodyLowerer<'a, '_, '_> {
    /// Parse the declaration specifiers of a local declaration, including the
    /// C23 `typeof(name)` / `typeof_unqual(name)` forms that reuse a visible
    /// local's type instead of going through the global type parser.
    fn parse_local_decl_base_type(&mut self) -> C11Result<(C11Type, Qualifiers)> {
        let (base_ty, base_quals) = if matches!(
            self.peek(),
            Some(Token { kind: TokenKind::Keyword(k), .. }) if k == "typeof" || k == "typeof_unqual"
        ) {
            let strip_quals = self.peek_kw("typeof_unqual");
            let save = self.index;
            self.index += 1;
            if self.consume_sym("(") {
                if let Some(Token {
                    kind: TokenKind::Ident(vname),
                    ..
                }) = self.peek().cloned()
                {
                    if let Some(loc) = self.find_local(&vname) {
                        if matches!(
                            self.tokens.get(self.index + 1),
                            Some(Token { kind: TokenKind::Symbol(s), .. }) if s == ")"
                        ) {
                            self.index += 2;
                            let q = if strip_quals {
                                Qualifiers::default()
                            } else {
                                loc.quals
                            };
                            (loc.ty, q)
                        } else {
                            self.index = save;
                            parse_type_specifier_with_quals(
                                self.tokens,
                                &mut self.index,
                                self.file,
                                self.source_len,
                                self.env,
                            )?
                        }
                    } else {
                        self.index = save;
                        parse_type_specifier_with_quals(
                            self.tokens,
                            &mut self.index,
                            self.file,
                            self.source_len,
                            self.env,
                        )?
                    }
                } else {
                    self.index = save;
                    parse_type_specifier_with_quals(
                        self.tokens,
                        &mut self.index,
                        self.file,
                        self.source_len,
                        self.env,
                    )?
                }
            } else {
                self.index = save;
                parse_type_specifier_with_quals(
                    self.tokens,
                    &mut self.index,
                    self.file,
                    self.source_len,
                    self.env,
                )?
            }
        } else {
            parse_type_specifier_with_quals(
                self.tokens,
                &mut self.index,
                self.file,
                self.source_len,
                self.env,
            )?
        };
        Ok((base_ty, base_quals))
    }
}

// --- declare_cell ---
impl<'a> BodyLowerer<'a, '_, '_> {
    /// Allocate and register a local that needs a cell (it is addressed, or it
    /// holds a union or array). Returns whether the local is live: false when
    /// it was bound as poisoned instead of being registered.
    fn declare_cell_local(
        &mut self,
        name: String,
        ty: C11Type,
        quals: Qualifiers,
        span: Range<usize>,
        is_static_local: bool,
    ) -> C11Result<bool> {
        let mut registered = false;
        let cell_ptr_ty = C11Type::Pointer {
            target: Box::new(ty.clone()),
            quals: Qualifiers::default(),
        };
        let cell_ptr_ir = self.env.intern_ir(&cell_ptr_ty);
        let slot = self.alloc_slot(&cell_ptr_ty, span.clone())?;
        if is_static_local && quals.is_const {
            self.emit(InstructionV2::HeapAllocAt {
                ptr_ty: cell_ptr_ir,
                count_on_stack: false,
                source: self.span(&span),
            });
        } else if is_static_local {
            // R2-02 rework: an uninitialized mutable static local gets
            // unique program-lifetime storage. GlobalCell is zero-filled on
            // first reference and shared across calls, so the variable keeps
            // its value between invocations (cJSON `static char
            // version[15]`). The name embeds the enclosing function to avoid
            // collisions between static locals of different functions.
            // Initializers on mutable static locals are rejected upstream.
            let unique_name = format!("__utiny_sl_{}_{}", self.function, name);
            self.emit(InstructionV2::GlobalCell {
                name: unique_name,
                ptr_ty: cell_ptr_ir,
                source: self.span(&span),
            });
        } else {
            self.emit(InstructionV2::StackAllocAt {
                ptr_ty: cell_ptr_ir,
                count_on_stack: false,
                readonly: false,
                source: self.span(&span),
            });
        }
        self.emit(InstructionV2::StoreLocal(slot));
        let mut poisoned_fp: Option<Option<String>> = None;
        let mut has_init = false;
        let mut init_is_null = false;
        let mut null_sp: Option<Range<usize>> = None;
        if self.consume_sym("=") {
            has_init = true;
            let init = self.parse_initializer()?;
            if let InitItem::Expr(ref e) = init {
                if matches!(ty, C11Type::Pointer { .. })
                    && (matches!(e, Expr::Null(_)) || e.const_int_value(self.env) == Some(0))
                {
                    init_is_null = true;
                    null_sp = Some(e.span());
                }
            }
            self.emit(InstructionV2::LoadLocal(slot));
            match self.lower_initializer(&init, &ty, &span) {
                Ok(()) => {
                    if let Some(root) = self.last_poison_root.clone() {
                        self.poison_local_symbol(&name, &root);
                        poisoned_fp = Some(Some(root));
                    } else {
                        self.emit(InstructionV2::StorePtrAt {
                            ptr_ty: cell_ptr_ir,
                            volatile: quals.is_volatile,
                            atomic: quals.is_atomic,
                            source: self.span(&span),
                        });
                    }
                }
                Err(mut err) if self.in_recovery_mode() => {
                    if err.anchor.is_none() {
                        err.anchor = Some(format!("fn:{}/var:{name}", self.function));
                    }
                    err.related.push(
                        RelatedSpan::new(self.file, span.start, span.end, "variable declared here")
                            .with_kind("declaration"),
                    );
                    let fp = self.push_diag(err);
                    self.poison_local_symbol(&name, &fp);
                    poisoned_fp = Some(Some(fp));
                }
                Err(mut err) => {
                    if err.anchor.is_none() {
                        err.anchor = Some(format!("fn:{}/var:{name}", self.function));
                    }
                    return Err(err);
                }
            }
        }
        if let Some(root) = poisoned_fp {
            self.bind_poisoned_local(name, span, root);
        } else {
            if quals.is_const {
                self.emit(InstructionV2::LoadLocal(slot));
                self.emit(InstructionV2::MarkReadonly {
                    ptr_ty: cell_ptr_ir,
                });
            }
            let is_agg = matches!(
                ty,
                C11Type::Array(..) | C11Type::Struct(_) | C11Type::Union(_)
            );
            let init_state = if has_init || is_static_local || is_agg {
                InitState::Initialized
            } else {
                InitState::Uninitialized
            };
            registered = true;
            self.register_local(
                name,
                slot,
                ty,
                quals,
                true,
                is_static_local,
                init_state,
                init_is_null,
                null_sp,
                span,
            )?;
        }
        Ok(registered)
    }
}

// --- declare_plain ---
impl<'a> BodyLowerer<'a, '_, '_> {
    /// Allocate and register a local that needs no cell. Returns whether the
    /// local is live: false when it was bound as poisoned instead.
    fn declare_plain_local(
        &mut self,
        name: String,
        ty: C11Type,
        quals: Qualifiers,
        span: Range<usize>,
        is_static_local: bool,
        is_constexpr_local: bool,
    ) -> C11Result<bool> {
        // R2-02 rework: mutable static scalars also need program-lifetime
        // storage; route them through the cell path, which binds a unique
        // GlobalCell instead of a fresh per-call stack slot. Static const
        // scalars keep the plain value-semantics path (their initializer is
        // a constant expression, so per-call replay is idempotent).
        if is_static_local && !quals.is_const {
            return self.declare_cell_local(name, ty, quals, span, true);
        }
        let mut registered = false;
        let slot = self.alloc_slot(&ty, span.clone())?;
        let mut poisoned_fp: Option<Option<String>> = None;
        let mut has_init = false;
        let mut init_is_null = false;
        let mut null_sp: Option<Range<usize>> = None;
        if self.consume_sym("=") {
            has_init = true;
            let init = self.parse_initializer()?;
            if is_constexpr_local {
                let is_const_ok = match &init {
                    InitItem::Expr(e) => {
                        e.const_int_value(self.env).is_some() || matches!(e, Expr::FloatLit(..))
                    }
                    _ => true,
                };
                if !is_const_ok {
                    return Err(c11_error(
                        self.file,
                        span.clone(),
                        "E-C23-CONSTEXPR",
                        "type_check",
                        "constexpr local initializer must be a compile-time constant expression",
                    ));
                }
                if let InitItem::Expr(e) = &init {
                    if let Some(cv) = e.const_int_value(self.env) {
                        self.env
                            .constexpr_vals
                            .insert(name.clone(), (ty.clone(), cv));
                    }
                }
            }
            if let InitItem::Expr(ref e) = init {
                if matches!(ty, C11Type::Pointer { .. })
                    && (matches!(e, Expr::Null(_) | Expr::Nullptr(_))
                        || e.const_int_value(self.env) == Some(0))
                {
                    init_is_null = true;
                    null_sp = Some(e.span());
                }
            }
            match self.lower_initializer(&init, &ty, &span) {
                Ok(()) => {
                    if let Some(root) = self.last_poison_root.clone() {
                        self.poison_local_symbol(&name, &root);
                        poisoned_fp = Some(Some(root));
                    }
                }
                Err(mut err) if self.in_recovery_mode() => {
                    if err.anchor.is_none() {
                        err.anchor = Some(format!("fn:{}/var:{name}", self.function));
                    }
                    err.related.push(
                        RelatedSpan::new(self.file, span.start, span.end, "variable declared here")
                            .with_kind("declaration"),
                    );
                    let fp = self.push_diag(err);
                    self.poison_local_symbol(&name, &fp);
                    poisoned_fp = Some(Some(fp));
                }
                Err(mut err) => {
                    if err.anchor.is_none() {
                        err.anchor = Some(format!("fn:{}/var:{name}", self.function));
                    }
                    return Err(err);
                }
            }
        } else {
            if is_constexpr_local {
                return Err(c11_error(
                    self.file,
                    span.clone(),
                    "E-C23-CONSTEXPR",
                    "type_check",
                    "constexpr local declaration requires a constant initializer",
                ));
            }
            let ir_ty = self.env.intern_ir(&ty);
            self.emit(InstructionV2::ZeroInit(ir_ty));
        }
        if let Some(root) = poisoned_fp {
            self.bind_poisoned_local(name, span, root);
        } else {
            self.emit(InstructionV2::StoreLocal(slot));
            let is_agg = matches!(
                ty,
                C11Type::Array(..) | C11Type::Struct(_) | C11Type::Union(_)
            );
            let init_state = if has_init || is_static_local || is_agg {
                InitState::Initialized
            } else {
                InitState::Uninitialized
            };
            registered = true;
            self.register_local(
                name,
                slot,
                ty,
                quals,
                false,
                is_static_local,
                init_state,
                init_is_null,
                null_sp,
                span,
            )?;
        }
        Ok(registered)
    }
}

// --- parse_postfix ---
impl<'a> BodyLowerer<'a, '_, '_> {
    fn parse_postfix(&mut self) -> C11Result<Expr> {
        let mut expr = self.parse_primary()?;
        loop {
            if self.consume_sym(".") {
                let (field, fspan) = self.expect_ident()?;
                let span = expr.span().start..fspan.end;
                expr = Expr::Field(Box::new(expr), field, span);
            } else if self.consume_sym("->") {
                let (field, fspan) = self.expect_ident()?;
                let span = expr.span().start..fspan.end;
                expr = Expr::Arrow(Box::new(expr), field, span);
            } else if self.consume_sym("[") {
                let idx = self.parse_expr()?;
                let end = self.expect_sym("]")?.end;
                let span = expr.span().start..end;
                expr = Expr::Index(Box::new(expr), Box::new(idx), span);
            } else if self.consume_sym("(") {
                let mut args = Vec::new();
                if !self.consume_sym(")") {
                    loop {
                        args.push(self.parse_expr_no_comma()?);
                        if self.consume_sym(")") {
                            break;
                        }
                        self.expect_sym(",")?;
                    }
                }
                let end = self.tokens[self.index - 1].span.end;
                let span = expr.span().start..end;
                expr = Expr::Call(Box::new(expr), args, span);
            } else if self.consume_sym("++") {
                let end = self.tokens[self.index - 1].span.end;
                let span = expr.span().start..end;
                expr = Expr::PostIncDec(Box::new(expr), true, span);
            } else if self.consume_sym("--") {
                let end = self.tokens[self.index - 1].span.end;
                let span = expr.span().start..end;
                expr = Expr::PostIncDec(Box::new(expr), false, span);
            } else {
                break;
            }
        }
        Ok(expr)
    }

    fn parse_primary(&mut self) -> C11Result<Expr> {
        if self.expr_depth.depth() >= MAX_PARSE_DEPTH {
            return Err(c11_error(
                self.file,
                self.current_span(),
                "E-C11-SYNTAX",
                "parse",
                "expression nesting exceeds maximum depth",
            ));
        }
        let tok = self.peek().ok_or_else(|| {
            c11_error(
                self.file,
                self.current_span(),
                "E-C11-SYNTAX",
                "parse",
                "expected expression",
            )
        })?;
        let span = tok.span.clone();
        match &tok.kind {
            TokenKind::IntLit(text) => {
                let text = text.clone();
                self.index += 1;
                let (ty, bits) = parse_c11_int_literal(&text, self.file, span.clone())?;
                Ok(Expr::IntLit(ty, bits, span))
            }
            TokenKind::FloatLit(text) => {
                let text = text.clone();
                self.index += 1;
                let (ty, bits, imag) = parse_c11_float_literal(&text, self.file, span.clone())?;
                Ok(Expr::FloatLit(ty, bits, imag, span))
            }
            TokenKind::CharLit(val) => {
                let val = *val;
                self.index += 1;
                Ok(Expr::IntLit(C11Type::Int, (val as i64) as u64, span))
            }
            TokenKind::StringLit(bytes) => {
                let mut combined = bytes.clone();
                let mut end = span.end;
                self.index += 1;
                while let Some(Token {
                    kind: TokenKind::StringLit(more),
                    span: mspan,
                }) = self.tokens.get(self.index)
                {
                    combined.extend_from_slice(more);
                    end = mspan.end;
                    self.index += 1;
                }
                Ok(Expr::StringLit(combined, span.start..end))
            }
            TokenKind::Keyword(k) if k == "true" => {
                self.index += 1;
                Ok(Expr::BoolLit(true, span))
            }
            TokenKind::Keyword(k) if k == "false" => {
                self.index += 1;
                Ok(Expr::BoolLit(false, span))
            }
            TokenKind::Keyword(k) if k == "nullptr" => {
                self.index += 1;
                Ok(Expr::Nullptr(span))
            }
            TokenKind::Keyword(k) if k == "_Generic" => {
                self.index += 1;
                self.expect_sym("(")?;
                let ctrl = self.parse_expr_no_comma()?;
                self.expect_sym(",")?;
                let mut assocs = Vec::new();
                loop {
                    let assoc_ty = if self.consume_kw("default") {
                        None
                    } else {
                        let (base, q) = parse_type_specifier_with_quals(
                            self.tokens,
                            &mut self.index,
                            self.file,
                            self.source_len,
                            self.env,
                        )?;
                        let (t, _) = parse_pointer_stars(
                            base,
                            q,
                            self.tokens,
                            &mut self.index,
                            self.file,
                            self.env,
                        )?;
                        Some(t)
                    };
                    self.expect_sym(":")?;
                    let aexpr = self.parse_expr_no_comma()?;
                    assocs.push((assoc_ty, aexpr));
                    if self.consume_sym(")") {
                        break;
                    }
                    self.expect_sym(",")?;
                }
                let end = self.tokens[self.index - 1].span.end;
                Ok(Expr::Generic {
                    ctrl: Box::new(ctrl),
                    assocs,
                    span: span.start..end,
                })
            }
            TokenKind::Ident(name) if name == "NULL" => {
                self.index += 1;
                Ok(Expr::Null(span))
            }
            TokenKind::Ident(name) => {
                let name = name.clone();
                self.index += 1;
                Ok(Expr::Var(name, span))
            }
            TokenKind::Symbol(s) if s == "(" => {
                self.index += 1;
                // GNU statement expression `({ stmt; value; })`: capture the
                // balanced `{ ... }` token range; statements lower in place
                // when the enclosing expression lowers this node.
                if matches!(
                    self.tokens.get(self.index),
                    Some(Token { kind: TokenKind::Symbol(b), .. }) if b == "{"
                ) {
                    let start = self.index;
                    let mut depth = 0usize;
                    let mut end = None;
                    while let Some(t) = self.tokens.get(self.index) {
                        if let TokenKind::Symbol(sym) = &t.kind {
                            match sym.as_str() {
                                "{" | "(" | "[" => depth += 1,
                                "}" | ")" | "]" => {
                                    depth -= 1;
                                    if depth == 0 && sym == "}" {
                                        self.index += 1;
                                        end = Some(self.index);
                                        break;
                                    }
                                }
                                _ => {}
                            }
                        }
                        self.index += 1;
                    }
                    let Some(end) = end else {
                        return Err(c11_error(
                            self.file,
                            span,
                            "E-C11-SYNTAX",
                            "parse",
                            "unterminated statement expression",
                        ));
                    };
                    self.expect_sym(")")?;
                    let span = span.start..self.tokens[self.index - 1].span.end;
                    return Ok(Expr::StatementExpression {
                        body: start..end,
                        span,
                    });
                }
                let e = self.parse_expr()?;
                self.expect_sym(")")?;
                Ok(e)
            }
            _ => Err(c11_error(
                self.file,
                span,
                "E-C11-SYNTAX",
                "parse",
                "expected expression",
            )),
        }
    }
}

// --- parse_statement ---
impl<'a> BodyLowerer<'a, '_, '_> {
    /// Parses and lowers one statement, dispatching by leading keyword or
    /// label. Returns whether the statement terminates control flow.
    fn parse_statement(&mut self) -> C11Result<bool> {
        self.last_stmt_had_fallthrough_attr = false;
        if self.peek_kw("_Static_assert") || self.peek_kw("static_assert") {
            parse_static_assert_decl(
                self.tokens,
                &mut self.index,
                self.file,
                self.source_len,
                self.env,
            )?;
            return Ok(false);
        }
        if matches!(
            (self.tokens.get(self.index), self.tokens.get(self.index + 1)),
            (
                Some(Token { kind: TokenKind::Symbol(a), .. }),
                Some(Token { kind: TokenKind::Symbol(b), .. })
            ) if a == "[" && b == "["
        ) {
            let attrs =
                parse_c23_attributes(self.tokens, &mut self.index, self.file, self.source_len)?;
            if self.consume_sym(";") {
                self.last_stmt_had_fallthrough_attr = attrs.fallthrough;
                return Ok(false);
            }
            if is_type_specifier_start(self.peek(), self.env) {
                self.parse_local_decl_with_attrs(attrs)?;
                self.expect_sym(";")?;
                return Ok(false);
            }
        }
        if self.peek_sym("{") {
            return self.parse_block(true);
        }
        if self.consume_sym(";") {
            return Ok(false);
        }
        if self.peek_kw("asm")
            || self.peek_kw("__asm__")
            || self.peek_kw("__asm")
            || self.peek_kw("asm_inline")
        {
            return self.parse_asm_statement();
        }
        if self.consume_kw("goto") {
            return self.parse_goto_statement();
        }
        if self.is_label_statement() {
            return self.parse_labeled_statement();
        }
        if self.consume_kw("if") {
            return self.parse_if_statement();
        }
        if self.consume_kw("do") {
            return self.parse_do_while_statement();
        }
        if self.consume_kw("switch") {
            return self.parse_switch_statement();
        }
        if self.consume_kw("while") {
            return self.parse_while_statement();
        }
        if self.consume_kw("for") {
            return self.parse_for_statement();
        }
        if self.consume_kw("break") {
            return self.parse_break_statement();
        }
        if self.consume_kw("continue") {
            return self.parse_continue_statement();
        }
        if self.consume_kw("return") {
            return self.parse_return_statement();
        }
        self.parse_expression_statement()
    }
}

// --- control_flow ---
impl<'a> BodyLowerer<'a, '_, '_> {
    /// True when the next tokens are `ident :`, a label.
    fn is_label_statement(&self) -> bool {
        matches!(
            (self.tokens.get(self.index), self.tokens.get(self.index + 1)),
            (
                Some(Token { kind: TokenKind::Ident(_), .. }),
                Some(Token { kind: TokenKind::Symbol(s), .. })
            ) if s == ":"
        )
    }

    /// Lowers `goto label;`. The dispatch consumed the `goto`.
    fn parse_goto_statement(&mut self) -> C11Result<bool> {
        let goto_span = self.tokens[self.index - 1].span.clone();
        let (label, _) = self.expect_ident()?;
        self.expect_sym(";")?;
        let target = self.get_or_create_label(&label);
        self.jump(target);
        self.current = None;
        self.last_terminator_span = Some(goto_span);
        Ok(true)
    }

    /// Lowers a labeled statement, including a label directly before `}`.
    fn parse_labeled_statement(&mut self) -> C11Result<bool> {
        let (label, _) = self.expect_ident()?;
        self.index += 1; // consume `:`
        let target = self.get_or_create_label(&label);
        self.jump(target);
        self.current = target;
        if self.peek_sym("}") {
            return Ok(false);
        }
        if is_type_specifier_start(self.peek(), self.env) {
            self.parse_local_decl()?;
            self.expect_sym(";")?;
            return Ok(false);
        }
        self.parse_statement()
    }

    /// Lowers `break;`. The dispatch consumed the `break`.
    fn parse_break_statement(&mut self) -> C11Result<bool> {
        let span = self.tokens[self.index - 1].span.clone();
        self.expect_sym(";")?;
        let Some(ctx) = self.loops.last_mut() else {
            return Err(c11_error(
                self.file,
                span,
                "E-C11-LOOP-CONTROL",
                "type_check",
                "break requires an enclosing loop",
            ));
        };
        ctx.has_break = true;
        ctx.breaks.extend(self.current.take());
        self.last_terminator_span = Some(span);
        Ok(false)
    }

    /// Lowers `continue;`. The dispatch consumed the `continue`.
    fn parse_continue_statement(&mut self) -> C11Result<bool> {
        let span = self.tokens[self.index - 1].span.clone();
        self.expect_sym(";")?;
        let Some(ctx) = self.loops.last() else {
            return Err(c11_error(
                self.file,
                span,
                "E-C11-LOOP-CONTROL",
                "type_check",
                "continue requires an enclosing loop",
            ));
        };
        let target = ctx.continue_block;
        self.jump(target);
        self.last_terminator_span = Some(span);
        Ok(false)
    }
}

// --- expr_stmt ---
impl<'a> BodyLowerer<'a, '_, '_> {
    /// Lowers an expression statement: `(void)x;` unused suppression,
    /// `[[nodiscard]]` warning, then the value discard.
    fn parse_expression_statement(&mut self) -> C11Result<bool> {
        let expr = self.parse_expr()?;
        self.expect_sym(";")?;
        // Standard C idiom `(void)x;` suppresses unused local/param warnings without emitting IR
        if let Expr::Cast(C11Type::Void, inner, _) = &expr {
            if let Expr::Var(vname, _) = inner.as_ref() {
                if let Some(loc) = self.find_local_mut(vname) {
                    loc.suppressed_unused = true;
                    loc.read_count += 1;
                    return Ok(false);
                }
            }
        }
        // ISO C23 §6.7.12.7: warn if return value of a `[[nodiscard]]` function is discarded
        if let Expr::Call(callee, _, cspan) = &expr {
            if let Expr::Var(fname, _) = callee.as_ref() {
                if self.in_recovery_mode()
                    && self.env.fn_attrs.get(fname).is_some_and(|a| a.nodiscard)
                {
                    let mut w = Diagnostic::warning_with_span(
                        "W-C23-NODISCARD",
                        "type_check",
                        format!("ignoring return value of `[[nodiscard]]` function `{fname}`"),
                        self.span(cspan),
                        format!("assign the return value or explicitly cast `(void){fname}(...)`"),
                    );
                    w.anchor = Some(format!(
                        "fn:{}/nodiscard:{fname}:{}",
                        self.function, cspan.start
                    ));
                    self.push_warning(w);
                }
            }
        }
        match self.lower_expr(&expr) {
            Ok(ty) => {
                // Inside a GNU statement expression the final expression
                // statement's value is the whole expression's value: keep it
                // on the IR stack instead of dropping it.
                if self.stmt_expr_depth == 1
                    && matches!(
                        self.tokens.get(self.index),
                        Some(Token { kind: TokenKind::Symbol(s), .. }) if s == "}"
                    )
                {
                    self.stmt_expr_result_ty = Some(ty);
                } else if ty != C11Type::Void {
                    self.emit(InstructionV2::Drop);
                }
            }
            Err(err) if self.in_recovery_mode() => {
                self.push_diag(err);
            }
            Err(err) => return Err(err),
        }
        Ok(false)
    }
}

// --- if_stmt ---
impl<'a> BodyLowerer<'a, '_, '_> {
    /// Lowers an `if`/`else` chain. The dispatch consumed the `if`.
    fn parse_if_statement(&mut self) -> C11Result<bool> {
        let if_span = self.tokens[self.index - 1].span.clone();
        self.expect_sym("(")?;
        let cond = self.parse_expr()?;
        self.expect_sym(")")?;
        if self.in_recovery_mode() {
            if let Some(cv) = cond.const_int_value(self.env) {
                let truth = if cv != 0 { "true" } else { "false" };
                let mut w = Diagnostic::warning_with_span(
                    "W-CONST-CONDITION",
                    "type_check",
                    format!("`if` condition is always {truth}"),
                    self.span(&cond.span()),
                    "simplify the branch or replace the constant condition with a runtime check",
                );
                w.anchor = Some(format!(
                    "fn:{}/const_cond:{}",
                    self.function,
                    cond.span().start
                ));
                self.push_warning(w);
            }
        }
        self.lower_condition(&cond)?;
        let (yes, no) = self.branch();
        let pre_inits = self.snapshot_inits();
        self.current = yes;
        let then_term = self.parse_statement()?;
        let then_exit = self.current;
        let then_inits = self.snapshot_inits();
        self.restore_inits(&pre_inits);
        self.current = no;
        let else_term = if self.consume_kw("else") {
            self.parse_statement()?
        } else {
            false
        };
        let else_inits = self.snapshot_inits();
        self.merge_branch_inits(&then_inits, &else_inits, then_term, else_term, &if_span);
        self.current = match (then_exit, self.current) {
            (Some(y), Some(n)) => {
                let join = self.new_block();
                self.blocks[y].terminator = TerminatorV2::Jump { target: join };
                self.blocks[n].terminator = TerminatorV2::Jump { target: join };
                Some(join)
            }
            (y, n) => y.or(n),
        };
        Ok(then_term && else_term)
    }
}

// --- loops ---
impl<'a> BodyLowerer<'a, '_, '_> {
    /// Lowers `do { ... } while (cond);`. The dispatch consumed the `do`.
    fn parse_do_while_statement(&mut self) -> C11Result<bool> {
        let body_blk = self.new_reachable_block();
        let cond_blk = self.new_reachable_block();
        self.jump(body_blk);
        self.loops.push(LoopCtx {
            continue_block: cond_blk,
            breaks: Vec::new(),
            has_break: false,
        });
        self.current = body_blk;
        self.parse_statement()?;
        self.jump(cond_blk);
        self.current = cond_blk;
        self.expect_kw("while")?;
        self.expect_sym("(")?;
        let cond = self.parse_expr()?;
        self.expect_sym(")")?;
        self.expect_sym(";")?;
        self.lower_condition(&cond)?;
        let (yes, mut exit) = self.branch();
        if let (Some(y), Some(b)) = (yes, body_blk) {
            self.blocks[y].terminator = TerminatorV2::Jump { target: b };
        }
        let ctx = self.loops.pop().expect("loop ctx");
        if !ctx.breaks.is_empty() {
            let target = *exit.get_or_insert_with(|| self.new_block());
            for b in ctx.breaks {
                self.blocks[b].terminator = TerminatorV2::Jump { target };
            }
        }
        self.current = exit;
        Ok(false)
    }

    /// Lowers `while (cond) body`. The dispatch consumed the `while`.
    fn parse_while_statement(&mut self) -> C11Result<bool> {
        self.expect_sym("(")?;
        let cond = self.parse_expr()?;
        self.expect_sym(")")?;
        // Idiomatic `while (1)` / `while (true)` is exempt; warn only on always-false `while (0)`
        if self.in_recovery_mode() && cond.const_int_value(self.env) == Some(0) {
            let mut w = Diagnostic::warning_with_span(
                "W-CONST-CONDITION",
                "type_check",
                "`while` condition is always false",
                self.span(&cond.span()),
                "remove the dead loop or fix the loop condition",
            );
            w.anchor = Some(format!(
                "fn:{}/const_cond:{}",
                self.function,
                cond.span().start
            ));
            self.push_warning(w);
        }
        let always_true = cond.const_int_value(self.env).is_some_and(|v| v != 0);
        let head = self.new_reachable_block();
        self.jump(head);
        self.current = head;
        self.lower_condition(&cond)?;
        let (body_blk, mut exit) = self.branch();
        self.loops.push(LoopCtx {
            continue_block: head,
            breaks: Vec::new(),
            has_break: false,
        });
        self.current = body_blk;
        self.parse_statement()?;
        self.jump(head);
        let ctx = self.loops.pop().expect("loop ctx");
        if !ctx.breaks.is_empty() {
            let target = *exit.get_or_insert_with(|| self.new_block());
            for b in ctx.breaks {
                self.blocks[b].terminator = TerminatorV2::Jump { target };
            }
        }
        if always_true && !ctx.has_break {
            self.current = None;
            return Ok(true);
        }
        self.current = exit;
        Ok(false)
    }

    /// Lowers `for (init; cond; post) body`. The dispatch consumed the `for`.
    fn parse_for_statement(&mut self) -> C11Result<bool> {
        self.scopes.push(BTreeMap::new());
        self.emit(InstructionV2::ScopeEnter);
        self.expect_sym("(")?;
        if !self.peek_sym(";") {
            if is_type_specifier_start(self.peek(), self.env) {
                self.parse_local_decl()?;
            } else {
                let init_expr = self.parse_expr()?;
                let t = self.lower_expr(&init_expr)?;
                if t != C11Type::Void {
                    self.emit(InstructionV2::Drop);
                }
            }
        }
        self.expect_sym(";")?;
        let head = self.new_reachable_block();
        self.jump(head);
        self.current = head;
        let cond = if self.peek_sym(";") {
            None
        } else {
            Some(self.parse_expr()?)
        };
        self.expect_sym(";")?;
        let (body_blk, mut exit) = if let Some(ref c) = cond {
            self.lower_condition(c)?;
            self.branch()
        } else {
            (head, None)
        };
        let post_expr = if self.peek_sym(")") {
            None
        } else {
            Some(self.parse_expr()?)
        };
        self.expect_sym(")")?;
        let cont = if let Some(ref pe) = post_expr {
            let post_blk = head.map(|_| self.new_block());
            self.current = post_blk;
            let t = self.lower_expr(pe)?;
            if t != C11Type::Void {
                self.emit(InstructionV2::Drop);
            }
            self.jump(head);
            post_blk
        } else {
            head
        };
        self.loops.push(LoopCtx {
            continue_block: cont,
            breaks: Vec::new(),
            has_break: false,
        });
        self.current = body_blk;
        self.parse_statement()?;
        self.jump(cont);
        let ctx = self.loops.pop().expect("loop ctx");
        if !ctx.breaks.is_empty() {
            let target = *exit.get_or_insert_with(|| self.new_block());
            for b in ctx.breaks {
                self.blocks[b].terminator = TerminatorV2::Jump { target };
            }
        }
        self.current = exit;
        self.emit(InstructionV2::ScopeExit);
        if let Some(popped) = self.scopes.pop() {
            self.check_unused_scope(&popped);
        }
        Ok(cond.is_none() && !ctx.has_break)
    }
}

// --- return_stmt ---
impl<'a> BodyLowerer<'a, '_, '_> {
    /// Lowers `return;` and `return expr;`, including the C11/C23 type checks.
    /// The dispatch consumed the `return`.
    fn parse_return_statement(&mut self) -> C11Result<bool> {
        let span = self.tokens[self.index - 1].span.clone();
        if self.consume_sym(";") {
            if self.return_type != C11Type::Void {
                return Err(c11_error(
                    self.file,
                    span,
                    "E-TYPE-RETURN",
                    "type_check",
                    "non-void function must return a value",
                ));
            }
            self.end(TerminatorV2::Return { count: 0 });
            self.last_terminator_span = Some(span);
            return Ok(true);
        }
        let expr = self.parse_expr()?;
        if let Err(mut err) = self.expect_sym(";") {
            err.constraint_id = Some("syntax.return_semicolon".to_owned());
            err.explain_id = Some("syntax.return_semicolon".to_owned());
            return Err(err);
        }
        self.last_terminator_span = Some(span);
        if self.return_type == C11Type::Void {
            let mut err = c11_error(
                self.file,
                expr.span(),
                "E-TYPE-RETURN",
                "type_check",
                "void function cannot return a value",
            );
            err.anchor = Some(format!("fn:{}/return", self.function));
            if self.in_recovery_mode() {
                self.push_diag(err);
                return Ok(true);
            }
            return Err(err);
        }
        self.check_escaping_local_return(&expr)?;
        let ret_ty = self.return_type.clone();
        if let Err(mut err) = self.lower_expr_converted(&expr, &ret_ty) {
            if err.anchor.is_none() {
                err.anchor = Some(format!("fn:{}/return", self.function));
            }
            if self.in_recovery_mode() {
                self.push_diag(err);
                return Ok(true);
            }
            return Err(err);
        }
        self.end(TerminatorV2::Return { count: 1 });
        Ok(true)
    }
}

// --- switch ---
impl<'a> BodyLowerer<'a, '_, '_> {
    /// Lowers a `switch` statement: case tests, fallthrough tracking and the
    /// exit join. The dispatch consumed the `switch`.
    fn parse_switch_statement(&mut self) -> C11Result<bool> {
        let switch_span = self.tokens[self.index - 1].span.clone();
        self.expect_sym("(")?;
        let scrut = self.parse_expr()?;
        self.expect_sym(")")?;
        let scrut_ty = self.lower_expr(&scrut)?;
        let scrut_slot = self.alloc_slot(&scrut_ty, scrut.span())?;
        self.emit(InstructionV2::StoreLocal(scrut_slot));
        let scrut_ir = self.env.intern_ir(&scrut_ty);
        self.expect_sym("{")?;
        let mut breaks: Vec<usize> = Vec::new();
        let mut next_test_blk = self.current;
        let mut prev_fallthrough: Option<usize> = None;
        let mut prev_case_fell_through_stmt: Option<Range<usize>> = None;
        let mut prev_case_had_ft_attr = false;
        let mut default_blk: Option<usize> = None;
        let mut has_default = false;
        let mut case_values: BTreeSet<i128> = BTreeSet::new();
        let mut case_blocks: Vec<usize> = Vec::new();
        self.loops.push(LoopCtx {
            continue_block: None,
            breaks: Vec::new(),
            has_break: false,
        });
        while !self.consume_sym("}") {
            if self.consume_kw("case") {
                let case_kw_span = self.tokens[self.index - 1].span.clone();
                let had_attr = std::mem::take(&mut prev_case_had_ft_attr);
                if let Some(prev_end_span) = prev_case_fell_through_stmt.take() {
                    let has_ft_comment = had_attr
                        || self
                            .symbols
                            .sources
                            .get(self.file)
                            .and_then(|src| src.get(prev_end_span.end..case_kw_span.start))
                            .is_some_and(|gap| {
                                let lo = gap.to_ascii_lowercase();
                                lo.contains("fallthrough") || lo.contains("falls through")
                            });
                    if !has_ft_comment && self.in_recovery_mode() {
                        let mut w = Diagnostic::warning_with_span(
                            "W-C11-SWITCH-FALLTHROUGH",
                            "type_check",
                            "implicit fallthrough into next `case` label",
                            self.span(&case_kw_span),
                            "add `break;` or mark intentional fallthrough with `/* fallthrough */`",
                        );
                        w.anchor = Some(format!(
                            "fn:{}/fallthrough:{}",
                            self.function, case_kw_span.start
                        ));
                        w.related.push(
                            RelatedSpan::new(
                                self.file,
                                prev_end_span.start,
                                prev_end_span.end,
                                "previous non-empty case ends here without terminating",
                            )
                            .with_kind("fallthrough_source"),
                        );
                        self.push_warning(w);
                    }
                }
                let cexpr = self.parse_expr()?;
                if let Some(cv) = cexpr.const_int_value(self.env) {
                    case_values.insert(cv);
                }
                self.expect_sym(":")?;
                let body_blk = self.new_block();
                case_blocks.push(body_blk);
                if let Some(ft) = prev_fallthrough.take() {
                    self.blocks[ft].terminator = TerminatorV2::Jump { target: body_blk };
                }
                let next_test = self.new_block();
                if let Some(tb) = next_test_blk {
                    self.current = Some(tb);
                    self.emit(InstructionV2::LoadLocal(scrut_slot));
                    self.lower_expr_converted(&cexpr, &scrut_ty)?;
                    self.emit(InstructionV2::CompareAt {
                        ty: scrut_ir,
                        op: CompareOpV2::Eq,
                        source: self.span(&cexpr.span()),
                    });
                    self.end(TerminatorV2::Branch {
                        if_true: body_blk,
                        if_false: next_test,
                    });
                }
                next_test_blk = Some(next_test);
                self.current = Some(body_blk);
                let mut stmt_count = 0usize;
                let mut case_terminated = false;
                let mut case_had_ft_attr = false;
                let mut last_span: Option<Range<usize>> = None;
                while !self.peek_sym("}") && !self.peek_kw("case") && !self.peek_kw("default") {
                    stmt_count += 1;
                    self.last_terminator_span = None;
                    let st_start = self.current_span();
                    let t = self.parse_statement()?;
                    if self.last_stmt_had_fallthrough_attr {
                        case_had_ft_attr = true;
                    }
                    let st_end = self
                        .tokens
                        .get(self.index.saturating_sub(1))
                        .map_or(st_start.end, |tok| tok.span.end);
                    last_span = Some(st_start.start..st_end);
                    if t || self.last_terminator_span.is_some() {
                        case_terminated = true;
                    }
                }
                prev_fallthrough = self.current.take();
                if stmt_count > 0 && !case_terminated {
                    prev_case_fell_through_stmt = last_span;
                    prev_case_had_ft_attr = case_had_ft_attr;
                }
            } else if self.consume_kw("default") {
                let def_kw_span = self.tokens[self.index - 1].span.clone();
                let had_attr = std::mem::take(&mut prev_case_had_ft_attr);
                if let Some(prev_end_span) = prev_case_fell_through_stmt.take() {
                    let has_ft_comment = had_attr
                        || self
                            .symbols
                            .sources
                            .get(self.file)
                            .and_then(|src| src.get(prev_end_span.end..def_kw_span.start))
                            .is_some_and(|gap| {
                                let lo = gap.to_ascii_lowercase();
                                lo.contains("fallthrough") || lo.contains("falls through")
                            });
                    if !has_ft_comment && self.in_recovery_mode() {
                        let mut w = Diagnostic::warning_with_span(
                            "W-C11-SWITCH-FALLTHROUGH",
                            "type_check",
                            "implicit fallthrough into `default` label",
                            self.span(&def_kw_span),
                            "add `break;` or mark intentional fallthrough with `/* fallthrough */`",
                        );
                        w.anchor = Some(format!(
                            "fn:{}/fallthrough:{}",
                            self.function, def_kw_span.start
                        ));
                        w.related.push(
                            RelatedSpan::new(
                                self.file,
                                prev_end_span.start,
                                prev_end_span.end,
                                "previous non-empty case ends here without terminating",
                            )
                            .with_kind("fallthrough_source"),
                        );
                        self.push_warning(w);
                    }
                }
                self.expect_sym(":")?;
                has_default = true;
                let def_blk = self.new_block();
                default_blk = Some(def_blk);
                if let Some(ft) = prev_fallthrough.take() {
                    self.blocks[ft].terminator = TerminatorV2::Jump { target: def_blk };
                }
                self.current = Some(def_blk);
                while !self.peek_sym("}") && !self.peek_kw("case") && !self.peek_kw("default") {
                    self.parse_statement()?;
                }
                prev_fallthrough = self.current.take();
            } else {
                self.parse_statement()?;
            }
        }
        if !has_default && self.in_recovery_mode() {
            let exhaustive_enum = if let C11Type::Enum(eid) = scrut_ty {
                self.env.enums.get(eid).is_some_and(|ed| {
                    !ed.variants.is_empty()
                        && ed.variants.iter().all(|(_, v)| case_values.contains(v))
                })
            } else {
                false
            };
            if !exhaustive_enum {
                let mut w = Diagnostic::warning_with_span(
                    "W-C11-SWITCH-DEFAULT",
                    "type_check",
                    "`switch` statement is missing a `default` branch",
                    self.span(&switch_span),
                    "add a `default:` branch to handle unexpected values",
                );
                w.anchor = Some(format!(
                    "fn:{}/switch_default:{}",
                    self.function, switch_span.start
                ));
                self.push_warning(w);
            }
        }
        let ctx = self.loops.pop().expect("switch ctx");
        breaks.extend(ctx.breaks);
        if let Some(def_b) = default_blk {
            if prev_fallthrough.is_none() && breaks.is_empty() {
                if let Some(tb) = next_test_blk {
                    self.blocks[tb].terminator = TerminatorV2::Jump { target: def_b };
                }
                self.current = None;
                return Ok(true);
            }
        }
        let exit = self.new_block();
        if let Some(tb) = next_test_blk {
            let target = default_blk.unwrap_or(exit);
            self.blocks[tb].terminator = TerminatorV2::Jump { target };
        }
        if let Some(ft) = prev_fallthrough {
            self.blocks[ft].terminator = TerminatorV2::Jump { target: exit };
        }
        for b in breaks {
            self.blocks[b].terminator = TerminatorV2::Jump { target: exit };
        }
        self.current = Some(exit);
        Ok(false)
    }
}

// --- register_local ---
impl<'a> BodyLowerer<'a, '_, '_> {
    #[allow(clippy::too_many_arguments)]
    fn register_local(
        &mut self,
        name: String,
        slot: usize,
        ty: C11Type,
        quals: Qualifiers,
        is_stack_cell: bool,
        is_static_local: bool,
        init: InitState,
        definitely_null: bool,
        null_assign_span: Option<Range<usize>>,
        span: Range<usize>,
    ) -> C11Result<()> {
        if let Some(facts) = self.facts.as_deref_mut() {
            facts.declare(
                &name,
                self.file,
                &span,
                EntityKind::LocalV2(self.env.display_name(&ty)),
            );
        }
        let mut loc = Local::new(
            slot,
            ty.clone(),
            quals,
            is_stack_cell,
            false,
            is_static_local,
            span,
            init,
        );
        loc.definitely_null = definitely_null;
        loc.null_assign_span = null_assign_span;
        if let Some(type_scope) = self.env.local_type_scopes.last_mut() {
            type_scope.insert(name.clone(), ty.clone());
        }
        self.scopes.last_mut().expect("scope").insert(name, loc);
        Ok(())
    }

    fn parse_initializer(&mut self) -> C11Result<InitItem> {
        if self.peek_sym("{") {
            let start = self.expect_sym("{")?.start;
            let mut items = Vec::new();
            while !self.peek_sym("}") {
                let designator = if self.consume_sym(".") {
                    let (fname, _) = self.expect_ident()?;
                    self.expect_sym("=")?;
                    Some(InitDesig::Field(fname))
                } else if self.consume_sym("[") {
                    let idx_val = parse_const_i128(
                        self.tokens,
                        &mut self.index,
                        self.file,
                        self.source_len,
                        self.env,
                    )?;
                    self.expect_sym("]")?;
                    self.expect_sym("=")?;
                    Some(InitDesig::Index(idx_val))
                } else {
                    None
                };
                let val = self.parse_initializer()?;
                items.push((designator, val));
                if !self.consume_sym(",") {
                    break;
                }
            }
            let end = self.expect_sym("}")?.end;
            Ok(InitItem::List(items, start..end))
        } else {
            Ok(InitItem::Expr(self.parse_expr_no_comma()?))
        }
    }
}
