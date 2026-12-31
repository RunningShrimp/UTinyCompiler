//! Unified `IrVisitor` and `IrRewriter` traits for SSA IR v3.
//!
//! Verification, span extraction, and cross-module relocation all route through
//! these single traversal definitions so no instruction operand, block target,
//! type reference, or symbol reference can ever drift out of sync.

use utiny_base::diagnostic::SourceSpan;

use crate::ssa::arena::{BlockId, FuncId, GlobalId, SymbolRef, TypeId, ValueId};
use crate::ssa::inst::{GepIndex, InlineAsmPayload, Inst, InstNode, Term};
use crate::ssa::module::{GlobalData, GlobalInit, SsaBlock, SsaFunction, SsaModuleData};

/// Read-only visitor across SSA value **uses**, block references, types, symbols, and spans.
///
/// Note: `visit_value` visits operand uses only (not defining `param.value`, `InstNode.result`,
/// `CallBr.result`, or `func.values`), whereas [`IrRewriter`] rewrites both definitions and uses.
pub trait IrVisitor {
    fn visit_value(&mut self, _val: ValueId) {}
    fn visit_block_ref(&mut self, _block: BlockId) {}
    fn visit_type(&mut self, _ty: TypeId) {}
    fn visit_func_ref(&mut self, _func: FuncId) {}
    fn visit_global_ref(&mut self, _global: GlobalId) {}
    fn visit_span(&mut self, _span: &SourceSpan) {}
}

/// Mutable rewriter for relocating values, blocks, types, and symbols in place (both defs and uses).
pub trait IrRewriter {
    fn rewrite_value(&mut self, val: ValueId) -> ValueId {
        val
    }
    fn rewrite_block_ref(&mut self, block: BlockId) -> BlockId {
        block
    }
    fn rewrite_type(&mut self, ty: TypeId) -> TypeId {
        ty
    }
    fn rewrite_func_ref(&mut self, func: FuncId) -> FuncId {
        func
    }
    fn rewrite_global_ref(&mut self, global: GlobalId) -> GlobalId {
        global
    }
}

pub fn walk_module<V: IrVisitor + ?Sized>(visitor: &mut V, module: &SsaModuleData) {
    for (_, global) in module.globals.iter() {
        walk_global(visitor, global);
    }
    for (_, func) in module.functions.iter() {
        walk_function(visitor, func);
    }
    for &sym in &module.used_symbols {
        walk_symbol_ref(visitor, sym);
    }
    for &(sym, _) in &module.symbol_visibilities {
        walk_symbol_ref(visitor, sym);
    }
    for &gid in &module.thread_local_globals {
        visitor.visit_global_ref(gid);
    }
}

pub fn walk_global<V: IrVisitor + ?Sized>(visitor: &mut V, global: &GlobalData) {
    visitor.visit_type(global.ty);
    walk_global_init(visitor, &global.init);
    if let Some(span) = &global.span {
        visitor.visit_span(span);
    }
}

pub fn walk_global_init<V: IrVisitor + ?Sized>(visitor: &mut V, init: &GlobalInit) {
    match init {
        GlobalInit::ZeroInit | GlobalInit::Bytes(_) | GlobalInit::Extern => {}
        GlobalInit::Int { ty, .. } | GlobalInit::Float { ty, .. } => visitor.visit_type(*ty),
        GlobalInit::SymbolAddr(sym) | GlobalInit::SymbolOffset { sym, .. } => {
            walk_symbol_ref(visitor, *sym)
        }
        GlobalInit::Aggregate(items) => {
            for item in items {
                walk_global_init(visitor, item);
            }
        }
    }
}

pub fn walk_function<V: IrVisitor + ?Sized>(visitor: &mut V, func: &SsaFunction) {
    for param in &func.params {
        visitor.visit_type(param.ty);
    }
    visitor.visit_type(func.ret_ty);
    if let Some(entry) = func.entry {
        visitor.visit_block_ref(entry);
    }
    if let Some(span) = &func.span {
        visitor.visit_span(span);
    }
    for (_, block) in func.blocks.iter() {
        walk_block(visitor, block);
    }
}

pub fn walk_block<V: IrVisitor + ?Sized>(visitor: &mut V, block: &SsaBlock) {
    for node in &block.insts {
        walk_inst_node(visitor, node);
    }
    walk_term(visitor, &block.term);
}

pub fn walk_inst_node<V: IrVisitor + ?Sized>(visitor: &mut V, node: &InstNode) {
    visitor.visit_type(node.result_ty);
    walk_inst(visitor, &node.inst);
    if let Some(span) = &node.span {
        visitor.visit_span(span);
    }
}

pub fn walk_inline_asm<V: IrVisitor + ?Sized>(visitor: &mut V, asm: &InlineAsmPayload) {
    for &arg in &asm.args {
        visitor.visit_value(arg);
    }
    for &ty in &asm.arg_types {
        visitor.visit_type(ty);
    }
}

pub fn walk_symbol_ref<V: IrVisitor + ?Sized>(visitor: &mut V, sym: SymbolRef) {
    match sym {
        SymbolRef::Func(id) => visitor.visit_func_ref(id),
        SymbolRef::Global(id) => visitor.visit_global_ref(id),
    }
}

pub fn walk_inst<V: IrVisitor + ?Sized>(visitor: &mut V, inst: &Inst) {
    match inst {
        Inst::ConstInt { ty, .. } | Inst::ConstFloat { ty, .. } => visitor.visit_type(*ty),
        Inst::ConstNull | Inst::Fence { .. } => {}
        Inst::ConstAddr { sym } => walk_symbol_ref(visitor, *sym),
        Inst::BinOp { lhs, rhs, .. }
        | Inst::ICmp { lhs, rhs, .. }
        | Inst::FCmp { lhs, rhs, .. } => {
            visitor.visit_value(*lhs);
            visitor.visit_value(*rhs);
        }
        Inst::UnaryOp { operand, .. } => visitor.visit_value(*operand),
        Inst::Select {
            cond,
            then_val,
            else_val,
        } => {
            visitor.visit_value(*cond);
            visitor.visit_value(*then_val);
            visitor.visit_value(*else_val);
        }
        Inst::Trunc { val, to }
        | Inst::ZExt { val, to }
        | Inst::SExt { val, to }
        | Inst::FpCast { val, to, .. }
        | Inst::BitCast { val, to }
        | Inst::PtrToInt { val, to }
        | Inst::IntToPtr { val, to } => {
            visitor.visit_value(*val);
            visitor.visit_type(*to);
        }
        Inst::Alloca { ty, count, .. } => {
            visitor.visit_type(*ty);
            if let Some(c) = count {
                visitor.visit_value(*c);
            }
        }
        Inst::Load { ptr, ty, .. } => {
            visitor.visit_value(*ptr);
            visitor.visit_type(*ty);
        }
        Inst::Store { ptr, val, .. } | Inst::AtomicRmw { ptr, val, .. } => {
            visitor.visit_value(*ptr);
            visitor.visit_value(*val);
        }
        Inst::CmpXchg {
            ptr,
            expected,
            new_val,
            ..
        } => {
            visitor.visit_value(*ptr);
            visitor.visit_value(*expected);
            visitor.visit_value(*new_val);
        }
        Inst::Gep {
            base,
            base_ty,
            indices,
        } => {
            visitor.visit_value(*base);
            visitor.visit_type(*base_ty);
            for idx in indices {
                if let GepIndex::Elem(v) = idx {
                    visitor.visit_value(*v);
                }
            }
        }
        Inst::ExtractValue { agg, agg_ty, .. } => {
            visitor.visit_value(*agg);
            visitor.visit_type(*agg_ty);
        }
        Inst::InsertValue {
            agg, agg_ty, val, ..
        } => {
            visitor.visit_value(*agg);
            visitor.visit_type(*agg_ty);
            visitor.visit_value(*val);
        }
        Inst::Memcpy { dst, src, len, .. } => {
            visitor.visit_value(*dst);
            visitor.visit_value(*src);
            visitor.visit_value(*len);
        }
        Inst::Memset { dst, val, len, .. } => {
            visitor.visit_value(*dst);
            visitor.visit_value(*val);
            visitor.visit_value(*len);
        }
        Inst::Call { callee, args } => {
            visitor.visit_func_ref(*callee);
            for &arg in args {
                visitor.visit_value(arg);
            }
        }
        Inst::CallIndirect { callee, sig, args } => {
            visitor.visit_value(*callee);
            visitor.visit_type(*sig);
            for &arg in args {
                visitor.visit_value(arg);
            }
        }
        Inst::Phi { incoming } => {
            for &(bb, val) in incoming {
                visitor.visit_block_ref(bb);
                visitor.visit_value(val);
            }
        }
        Inst::VaCtl { ap, src, .. } => {
            visitor.visit_value(*ap);
            if let Some(s) = src {
                visitor.visit_value(*s);
            }
        }
        Inst::VaArg { ap, ty } => {
            visitor.visit_value(*ap);
            visitor.visit_type(*ty);
        }
        Inst::InlineAsm(asm) => walk_inline_asm(visitor, asm),
    }
}

pub fn walk_term<V: IrVisitor + ?Sized>(visitor: &mut V, term: &Term) {
    match term {
        Term::Br(bb) => visitor.visit_block_ref(*bb),
        Term::CondBr {
            cond,
            then_bb,
            else_bb,
        } => {
            visitor.visit_value(*cond);
            visitor.visit_block_ref(*then_bb);
            visitor.visit_block_ref(*else_bb);
        }
        Term::Switch {
            scrutinee,
            default_bb,
            cases,
        } => {
            visitor.visit_value(*scrutinee);
            visitor.visit_block_ref(*default_bb);
            for &(_, bb) in cases {
                visitor.visit_block_ref(bb);
            }
        }
        Term::CallBr {
            asm,
            ret_ty,
            normal,
            indirect,
            ..
        } => {
            walk_inline_asm(visitor, asm);
            visitor.visit_type(*ret_ty);
            visitor.visit_block_ref(*normal);
            for &bb in indirect {
                visitor.visit_block_ref(bb);
            }
        }
        Term::Ret(val) => {
            if let Some(v) = val {
                visitor.visit_value(*v);
            }
        }
        Term::Unreachable | Term::Trap(_) => {}
    }
}

pub fn rewrite_module<R: IrRewriter + ?Sized>(rewriter: &mut R, module: &mut SsaModuleData) {
    for (_, global) in module.globals.iter_mut() {
        rewrite_global(rewriter, global);
    }
    for (_, func) in module.functions.iter_mut() {
        rewrite_function(rewriter, func);
    }
    for sym in &mut module.used_symbols {
        *sym = rewrite_symbol_ref(rewriter, *sym);
    }
    for (sym, _) in &mut module.symbol_visibilities {
        *sym = rewrite_symbol_ref(rewriter, *sym);
    }
    if !module.thread_local_globals.is_empty() {
        module.thread_local_globals = module
            .thread_local_globals
            .iter()
            .map(|&gid| rewriter.rewrite_global_ref(gid))
            .collect();
    }
}

pub fn rewrite_global<R: IrRewriter + ?Sized>(rewriter: &mut R, global: &mut GlobalData) {
    global.ty = rewriter.rewrite_type(global.ty);
    rewrite_global_init(rewriter, &mut global.init);
}

pub fn rewrite_global_init<R: IrRewriter + ?Sized>(rewriter: &mut R, init: &mut GlobalInit) {
    match init {
        GlobalInit::ZeroInit | GlobalInit::Bytes(_) | GlobalInit::Extern => {}
        GlobalInit::Int { ty, .. } | GlobalInit::Float { ty, .. } => {
            *ty = rewriter.rewrite_type(*ty);
        }
        GlobalInit::SymbolAddr(sym) | GlobalInit::SymbolOffset { sym, .. } => {
            *sym = rewrite_symbol_ref(rewriter, *sym)
        }
        GlobalInit::Aggregate(items) => {
            for item in items {
                rewrite_global_init(rewriter, item);
            }
        }
    }
}

pub fn rewrite_symbol_ref<R: IrRewriter + ?Sized>(rewriter: &mut R, sym: SymbolRef) -> SymbolRef {
    match sym {
        SymbolRef::Func(id) => SymbolRef::Func(rewriter.rewrite_func_ref(id)),
        SymbolRef::Global(id) => SymbolRef::Global(rewriter.rewrite_global_ref(id)),
    }
}

pub fn rewrite_function<R: IrRewriter + ?Sized>(rewriter: &mut R, func: &mut SsaFunction) {
    for param in &mut func.params {
        param.ty = rewriter.rewrite_type(param.ty);
        param.value = rewriter.rewrite_value(param.value);
    }
    func.ret_ty = rewriter.rewrite_type(func.ret_ty);
    if let Some(entry) = &mut func.entry {
        *entry = rewriter.rewrite_block_ref(*entry);
    }
    for (_, vdef) in func.values.iter_mut() {
        vdef.ty = rewriter.rewrite_type(vdef.ty);
        match &mut vdef.kind {
            crate::ssa::module::ValueKind::Param { .. } => {}
            crate::ssa::module::ValueKind::Inst { block, .. }
            | crate::ssa::module::ValueKind::CallBrResult { block } => {
                *block = rewriter.rewrite_block_ref(*block);
            }
        }
    }
    for (_, block) in func.blocks.iter_mut() {
        rewrite_block(rewriter, block);
    }
}

pub fn rewrite_block<R: IrRewriter + ?Sized>(rewriter: &mut R, block: &mut SsaBlock) {
    for node in &mut block.insts {
        rewrite_inst_node(rewriter, node);
    }
    rewrite_term(rewriter, &mut block.term);
}

pub fn rewrite_inst_node<R: IrRewriter + ?Sized>(rewriter: &mut R, node: &mut InstNode) {
    node.result = rewriter.rewrite_value(node.result);
    node.result_ty = rewriter.rewrite_type(node.result_ty);
    rewrite_inst(rewriter, &mut node.inst);
}

pub fn rewrite_inline_asm<R: IrRewriter + ?Sized>(rewriter: &mut R, asm: &mut InlineAsmPayload) {
    for arg in &mut asm.args {
        *arg = rewriter.rewrite_value(*arg);
    }
    for ty in &mut asm.arg_types {
        *ty = rewriter.rewrite_type(*ty);
    }
}

pub fn rewrite_inst<R: IrRewriter + ?Sized>(rewriter: &mut R, inst: &mut Inst) {
    match inst {
        Inst::ConstInt { ty, .. } | Inst::ConstFloat { ty, .. } => {
            *ty = rewriter.rewrite_type(*ty);
        }
        Inst::ConstNull | Inst::Fence { .. } => {}
        Inst::ConstAddr { sym } => *sym = rewrite_symbol_ref(rewriter, *sym),
        Inst::BinOp { lhs, rhs, .. }
        | Inst::ICmp { lhs, rhs, .. }
        | Inst::FCmp { lhs, rhs, .. } => {
            *lhs = rewriter.rewrite_value(*lhs);
            *rhs = rewriter.rewrite_value(*rhs);
        }
        Inst::UnaryOp { operand, .. } => *operand = rewriter.rewrite_value(*operand),
        Inst::Select {
            cond,
            then_val,
            else_val,
        } => {
            *cond = rewriter.rewrite_value(*cond);
            *then_val = rewriter.rewrite_value(*then_val);
            *else_val = rewriter.rewrite_value(*else_val);
        }
        Inst::Trunc { val, to }
        | Inst::ZExt { val, to }
        | Inst::SExt { val, to }
        | Inst::FpCast { val, to, .. }
        | Inst::BitCast { val, to }
        | Inst::PtrToInt { val, to }
        | Inst::IntToPtr { val, to } => {
            *val = rewriter.rewrite_value(*val);
            *to = rewriter.rewrite_type(*to);
        }
        Inst::Alloca { ty, count, .. } => {
            *ty = rewriter.rewrite_type(*ty);
            if let Some(c) = count {
                *c = rewriter.rewrite_value(*c);
            }
        }
        Inst::Load { ptr, ty, .. } => {
            *ptr = rewriter.rewrite_value(*ptr);
            *ty = rewriter.rewrite_type(*ty);
        }
        Inst::Store { ptr, val, .. } | Inst::AtomicRmw { ptr, val, .. } => {
            *ptr = rewriter.rewrite_value(*ptr);
            *val = rewriter.rewrite_value(*val);
        }
        Inst::CmpXchg {
            ptr,
            expected,
            new_val,
            ..
        } => {
            *ptr = rewriter.rewrite_value(*ptr);
            *expected = rewriter.rewrite_value(*expected);
            *new_val = rewriter.rewrite_value(*new_val);
        }
        Inst::Gep {
            base,
            base_ty,
            indices,
        } => {
            *base = rewriter.rewrite_value(*base);
            *base_ty = rewriter.rewrite_type(*base_ty);
            for idx in indices {
                if let GepIndex::Elem(v) = idx {
                    *v = rewriter.rewrite_value(*v);
                }
            }
        }
        Inst::ExtractValue { agg, agg_ty, .. } => {
            *agg = rewriter.rewrite_value(*agg);
            *agg_ty = rewriter.rewrite_type(*agg_ty);
        }
        Inst::InsertValue {
            agg, agg_ty, val, ..
        } => {
            *agg = rewriter.rewrite_value(*agg);
            *agg_ty = rewriter.rewrite_type(*agg_ty);
            *val = rewriter.rewrite_value(*val);
        }
        Inst::Memcpy { dst, src, len, .. } => {
            *dst = rewriter.rewrite_value(*dst);
            *src = rewriter.rewrite_value(*src);
            *len = rewriter.rewrite_value(*len);
        }
        Inst::Memset { dst, val, len, .. } => {
            *dst = rewriter.rewrite_value(*dst);
            *val = rewriter.rewrite_value(*val);
            *len = rewriter.rewrite_value(*len);
        }
        Inst::Call { callee, args } => {
            *callee = rewriter.rewrite_func_ref(*callee);
            for arg in args {
                *arg = rewriter.rewrite_value(*arg);
            }
        }
        Inst::CallIndirect { callee, sig, args } => {
            *callee = rewriter.rewrite_value(*callee);
            *sig = rewriter.rewrite_type(*sig);
            for arg in args {
                *arg = rewriter.rewrite_value(*arg);
            }
        }
        Inst::Phi { incoming } => {
            for (bb, val) in incoming {
                *bb = rewriter.rewrite_block_ref(*bb);
                *val = rewriter.rewrite_value(*val);
            }
        }
        Inst::VaCtl { ap, src, .. } => {
            *ap = rewriter.rewrite_value(*ap);
            if let Some(s) = src {
                *s = rewriter.rewrite_value(*s);
            }
        }
        Inst::VaArg { ap, ty } => {
            *ap = rewriter.rewrite_value(*ap);
            *ty = rewriter.rewrite_type(*ty);
        }
        Inst::InlineAsm(asm) => rewrite_inline_asm(rewriter, asm),
    }
}

pub fn rewrite_term<R: IrRewriter + ?Sized>(rewriter: &mut R, term: &mut Term) {
    match term {
        Term::Br(bb) => *bb = rewriter.rewrite_block_ref(*bb),
        Term::CondBr {
            cond,
            then_bb,
            else_bb,
        } => {
            *cond = rewriter.rewrite_value(*cond);
            *then_bb = rewriter.rewrite_block_ref(*then_bb);
            *else_bb = rewriter.rewrite_block_ref(*else_bb);
        }
        Term::Switch {
            scrutinee,
            default_bb,
            cases,
        } => {
            *scrutinee = rewriter.rewrite_value(*scrutinee);
            *default_bb = rewriter.rewrite_block_ref(*default_bb);
            for (_, bb) in cases {
                *bb = rewriter.rewrite_block_ref(*bb);
            }
        }
        Term::CallBr {
            asm,
            ret_ty,
            result,
            normal,
            indirect,
        } => {
            rewrite_inline_asm(rewriter, asm);
            *ret_ty = rewriter.rewrite_type(*ret_ty);
            *result = rewriter.rewrite_value(*result);
            *normal = rewriter.rewrite_block_ref(*normal);
            for bb in indirect {
                *bb = rewriter.rewrite_block_ref(*bb);
            }
        }
        Term::Ret(val) => {
            if let Some(v) = val {
                *v = rewriter.rewrite_value(*v);
            }
        }
        Term::Unreachable | Term::Trap(_) => {}
    }
}
