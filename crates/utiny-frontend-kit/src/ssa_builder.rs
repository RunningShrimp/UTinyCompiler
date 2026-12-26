//! Scoped SSA frontend builder wrapping `utiny_ir::ssa::SsaModuleBuilder`.
//!
//! Tracks lexical variable bindings via [`ScopeStack`] and provides structured
//! control-flow helpers (`emit_if_else`, `emit_while_loop`,
//! `emit_short_circuit_and`, `emit_short_circuit_or`) producing verified
//! [`SsaModule<Verified>`].

use std::collections::BTreeSet;

use utiny_base::diagnostic_bag::DiagnosticBag;
use utiny_ir::ssa::{
    BlockId, CallingConv, FuncBuilder, FuncId, Inst, Linkage, SsaModule, SsaModuleBuilder, SsaType,
    SsaTypeTable, Term, TypeId, ValueId, Verified, verify_ssa,
};

use crate::scope::ScopeStack;

/// Stateful frontend helper bridging lexical scopes and SSA basic-block construction.
pub struct SsaFrontendBuilder {
    module: SsaModuleBuilder,
    active: Option<FuncBuilder>,
    current_block: Option<BlockId>,
    terminated: BTreeSet<BlockId>,
    scopes: ScopeStack<(ValueId, TypeId)>,
}

impl SsaFrontendBuilder {
    pub fn new(module_id: impl Into<String>, target_triple: impl Into<String>) -> Self {
        Self {
            module: SsaModuleBuilder::new(module_id, target_triple),
            active: None,
            current_block: None,
            terminated: BTreeSet::new(),
            scopes: ScopeStack::new(),
        }
    }

    pub fn set_source_file(&mut self, path: impl Into<String>) {
        self.module.set_source_file(path);
    }

    pub fn intern_type(&mut self, ty: SsaType) -> TypeId {
        self.module.intern_type(ty)
    }

    pub fn module_mut(&mut self) -> &mut SsaModuleBuilder {
        &mut self.module
    }

    pub fn begin_function(
        &mut self,
        name: impl Into<String>,
        linkage: Linkage,
        calling_conv: CallingConv,
        params: Vec<(&str, TypeId)>,
        ret_ty: TypeId,
        variadic: bool,
    ) -> BlockId {
        assert!(self.active.is_none(), "nested function build is invalid");
        let mut fb =
            self.module
                .begin_function(name, linkage, calling_conv, params, ret_ty, variadic);
        let entry = fb.new_block("entry");
        fb.set_entry(entry);
        self.active = Some(fb);
        self.current_block = Some(entry);
        self.terminated.clear();
        self.scopes = ScopeStack::new();
        self.scopes.push();
        entry
    }

    pub fn param_value(&self, index: usize) -> ValueId {
        self.active
            .as_ref()
            .expect("no active function")
            .param_value(index)
    }

    pub fn finish_function(&mut self) -> FuncId {
        let fb = self.active.take().expect("no active function");
        self.current_block = None;
        self.terminated.clear();
        self.scopes = ScopeStack::new();
        self.module.finish_function(fb)
    }

    pub fn push_scope(&mut self) {
        self.scopes.push();
    }

    pub fn pop_scope(&mut self) {
        let _ = self.scopes.pop();
    }

    pub fn bind_local(&mut self, name: impl Into<String>, value: ValueId, ty: TypeId) {
        self.scopes.define(name, (value, ty));
    }

    pub fn lookup_local(&self, name: &str) -> Option<(ValueId, TypeId)> {
        self.scopes.lookup(name).copied()
    }

    pub fn new_block(&mut self, name: impl Into<String>) -> BlockId {
        self.active
            .as_mut()
            .expect("no active function")
            .new_block(name)
    }

    pub fn switch_to(&mut self, block: BlockId) {
        self.current_block = Some(block);
    }

    pub fn current_block(&self) -> BlockId {
        self.current_block.expect("no current block")
    }

    pub fn is_block_terminated(&self, block: BlockId) -> bool {
        self.terminated.contains(&block)
    }

    pub fn emit(&mut self, result_ty: TypeId, inst: Inst) -> ValueId {
        let bb = self.current_block();
        self.active
            .as_mut()
            .expect("no active function")
            .emit(bb, result_ty, inst)
    }

    pub fn terminate(&mut self, term: Term) {
        let bb = self.current_block();
        self.active
            .as_mut()
            .expect("no active function")
            .terminate(bb, term);
        self.terminated.insert(bb);
    }

    /// Emits `Br(target)` only when the current block has not already been terminated.
    pub fn ensure_br(&mut self, target: BlockId) {
        let bb = self.current_block();
        if !self.is_block_terminated(bb) {
            self.terminate(Term::Br(target));
        }
    }

    /// Emits a structured `if cond { then_fn } else { else_fn }` diamond.
    /// Returns the merge block positioned as the current block.
    pub fn emit_if_else(
        &mut self,
        cond: ValueId,
        then_fn: impl FnOnce(&mut Self),
        else_fn: impl FnOnce(&mut Self),
    ) -> BlockId {
        let then_bb = self.new_block("if.then");
        let else_bb = self.new_block("if.else");
        let merge_bb = self.new_block("if.merge");
        self.terminate(Term::CondBr {
            cond,
            then_bb,
            else_bb,
        });

        self.switch_to(then_bb);
        self.push_scope();
        then_fn(self);
        self.pop_scope();
        self.ensure_br(merge_bb);

        self.switch_to(else_bb);
        self.push_scope();
        else_fn(self);
        self.pop_scope();
        self.ensure_br(merge_bb);

        self.switch_to(merge_bb);
        merge_bb
    }

    /// Emits a structured `while cond_fn() { body_fn() }` loop.
    /// Returns `(cond_bb, exit_bb)` and leaves `exit_bb` active.
    pub fn emit_while_loop(
        &mut self,
        cond_fn: impl FnOnce(&mut Self) -> ValueId,
        body_fn: impl FnOnce(&mut Self),
    ) -> (BlockId, BlockId) {
        let cond_bb = self.new_block("while.cond");
        let body_bb = self.new_block("while.body");
        let exit_bb = self.new_block("while.exit");
        self.ensure_br(cond_bb);

        self.switch_to(cond_bb);
        let cond = cond_fn(self);
        self.terminate(Term::CondBr {
            cond,
            then_bb: body_bb,
            else_bb: exit_bb,
        });

        self.switch_to(body_bb);
        self.push_scope();
        body_fn(self);
        self.pop_scope();
        self.ensure_br(cond_bb);

        self.switch_to(exit_bb);
        (cond_bb, exit_bb)
    }

    /// Emits short-circuiting `lhs && rhs_fn()` producing an `i1` via `Phi`.
    pub fn emit_short_circuit_and(
        &mut self,
        lhs: ValueId,
        rhs_fn: impl FnOnce(&mut Self) -> ValueId,
    ) -> ValueId {
        let lhs_bb = self.current_block();
        let rhs_bb = self.new_block("and.rhs");
        let merge_bb = self.new_block("and.merge");
        let false_val = self.emit(
            SsaTypeTable::I1,
            Inst::ConstInt {
                ty: SsaTypeTable::I1,
                value: 0,
            },
        );
        self.terminate(Term::CondBr {
            cond: lhs,
            then_bb: rhs_bb,
            else_bb: merge_bb,
        });

        self.switch_to(rhs_bb);
        let rhs = rhs_fn(self);
        let rhs_end = self.current_block();
        let rhs_falls_through = !self.is_block_terminated(rhs_end);
        if rhs_falls_through {
            self.terminate(Term::Br(merge_bb));
        }

        self.switch_to(merge_bb);
        if rhs_falls_through {
            self.emit(
                SsaTypeTable::I1,
                Inst::Phi {
                    incoming: vec![(lhs_bb, false_val), (rhs_end, rhs)],
                },
            )
        } else {
            false_val
        }
    }

    /// Emits short-circuiting `lhs || rhs_fn()` producing an `i1` via `Phi`.
    pub fn emit_short_circuit_or(
        &mut self,
        lhs: ValueId,
        rhs_fn: impl FnOnce(&mut Self) -> ValueId,
    ) -> ValueId {
        let lhs_bb = self.current_block();
        let rhs_bb = self.new_block("or.rhs");
        let merge_bb = self.new_block("or.merge");
        let true_val = self.emit(
            SsaTypeTable::I1,
            Inst::ConstInt {
                ty: SsaTypeTable::I1,
                value: 1,
            },
        );
        self.terminate(Term::CondBr {
            cond: lhs,
            then_bb: merge_bb,
            else_bb: rhs_bb,
        });

        self.switch_to(rhs_bb);
        let rhs = rhs_fn(self);
        let rhs_end = self.current_block();
        let rhs_falls_through = !self.is_block_terminated(rhs_end);
        if rhs_falls_through {
            self.terminate(Term::Br(merge_bb));
        }

        self.switch_to(merge_bb);
        if rhs_falls_through {
            self.emit(
                SsaTypeTable::I1,
                Inst::Phi {
                    incoming: vec![(lhs_bb, true_val), (rhs_end, rhs)],
                },
            )
        } else {
            true_val
        }
    }

    /// Verifies and seals the built SSA module (`SsaModule<Verified>`).
    pub fn finish_verified(self) -> Result<SsaModule<Verified>, DiagnosticBag> {
        assert!(self.active.is_none(), "active function must be finished");
        verify_ssa(self.module.finish())
    }
}
