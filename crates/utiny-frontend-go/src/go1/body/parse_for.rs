use super::*;

impl<'a> FnLowerer<'a, '_, '_, '_> {
    pub(super) fn parse_for(&mut self) -> Go1Result<bool> {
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
