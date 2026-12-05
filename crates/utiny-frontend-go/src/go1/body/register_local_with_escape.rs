use super::*;

impl<'a> FnLowerer<'a, '_, '_, '_> {
    pub(super) fn register_local_with_escape(
        &mut self,
        name: &Token<'a>,
        slot: usize,
        ty: GoType,
        is_heap_cell: bool,
    ) -> Go1Result<()> {
        self.register_local_full(name, slot, ty, is_heap_cell, false, None)
    }

    pub(super) fn register_local_full(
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

    pub(super) fn lookup_local(&self, name: &Token<'_>) -> Go1Result<Local> {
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

    pub(super) fn find_local(&self, name: &str) -> Option<Local> {
        self.scopes.iter().rev().find_map(|s| s.get(name).cloned())
    }

    pub(super) fn find_const(&self, name: &str) -> Option<&ConstDef> {
        self.local_consts
            .iter()
            .rev()
            .find_map(|s| s.get(name))
            .or_else(|| self.pkg_consts.get(name))
    }

    pub(super) fn branch_on(&mut self, cond: &Expr) -> Go1Result<(Option<usize>, Option<usize>)> {
        if self.current_block.is_none() {
            return Ok((None, None));
        }
        self.emit_expr(cond, &GoType::Bool)?;
        let if_true = self.new_block();
        let if_false = self.new_block();
        self.end_block(TerminatorV2::Branch { if_true, if_false });
        Ok((Some(if_true), Some(if_false)))
    }

    pub(super) fn jump_to(&mut self, target: Option<usize>) {
        if let Some(t) = target {
            self.end_block(TerminatorV2::Jump { target: t });
        }
    }

    pub(super) fn new_block(&mut self) -> usize {
        let idx = self.blocks.len();
        self.blocks.push(BlockIrV2 {
            instructions: Vec::new(),
            terminator: TerminatorV2::Return { count: 0 },
        });
        idx
    }

    pub(super) fn end_block(&mut self, term: TerminatorV2) {
        if let Some(idx) = self.current_block.take() {
            self.blocks[idx].terminator = term;
        }
    }

    pub(super) fn new_local(&mut self, ty: &GoType, span: Range<usize>) -> Go1Result<usize> {
        let slot = self.next_slot;
        utiny_frontend_spi::local_slot_limit(self.cursor.file, span, slot)?;
        self.next_slot += 1;
        let ir_ty = self.env.intern_ir(ty);
        self.emit(InstructionV2::Local(slot, ir_ty));
        Ok(slot)
    }

    pub(super) fn emit(&mut self, inst: InstructionV2) {
        if self.emit_ir {
            if let Some(idx) = self.current_block {
                self.blocks[idx].instructions.push(inst);
            }
        }
    }

    pub(super) fn span(&self, range: &Range<usize>) -> SourceSpan {
        SourceSpan {
            file: self.cursor.file.to_owned(),
            start: range.start,
            end: range.end,
        }
    }
}
