use super::*;

impl<'a> BodyLowerer<'a, '_, '_> {
    /// Lowers a `switch` statement: case tests, fallthrough tracking and the
    /// exit join. The dispatch consumed the `switch`.
    pub(super) fn parse_switch_statement(&mut self) -> C11Result<bool> {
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
