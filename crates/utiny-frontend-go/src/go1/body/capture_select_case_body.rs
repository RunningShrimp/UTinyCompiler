use super::*;

impl<'a> FnLowerer<'a, '_, '_, '_> {
    pub(super) fn capture_select_case_body(&mut self) -> &'a [Token<'a>] {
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

    pub(super) fn parse_inline_stmt_slice(&mut self, slice: &'a [Token<'a>]) -> Go1Result<()> {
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

    pub(super) fn parse_value_switch(&mut self, sw_tok: &Token<'a>) -> Go1Result<bool> {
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
