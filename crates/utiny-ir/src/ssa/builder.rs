//! Ergonomic builders for constructing `SsaModule<Unverified>` instances.

use utiny_base::diagnostic::SourceSpan;

use crate::ssa::arena::{Arena, BlockId, FuncId, GlobalId, SymbolRef, TypeId, ValueId};
use crate::ssa::inst::{CallingConv, DebugLoc, Inst, InstNode, Linkage, Term};
use crate::ssa::module::{
    DebugSubprogram, GlobalData, GlobalInit, InlineHint, SsaBlock, SsaFunction, SsaModule,
    SsaModuleData, SsaParam, SymbolAlias, SymbolVisibility, Unverified, ValueDef, ValueKind,
};
use crate::ssa::types::SsaType;

/// Module-level SSA IR v3 builder.
pub struct SsaModuleBuilder {
    data: SsaModuleData,
}

impl SsaModuleBuilder {
    pub fn new(module_id: impl Into<String>, target_triple: impl Into<String>) -> Self {
        Self {
            data: SsaModuleData::new(module_id, target_triple),
        }
    }

    pub fn set_source_file(&mut self, path: impl Into<String>) {
        self.data.source_file = Some(path.into());
    }

    pub fn push_module_asm(&mut self, asm: impl Into<String>) {
        self.data.module_asm.push(asm.into());
    }

    pub fn intern_type(&mut self, ty: SsaType) -> TypeId {
        self.data.types.intern(ty)
    }

    pub fn add_global(&mut self, global: GlobalData) -> GlobalId {
        GlobalId(self.data.globals.alloc(global))
    }

    pub fn set_global_init(&mut self, id: GlobalId, ty: TypeId, init: GlobalInit) {
        let g = self
            .data
            .globals
            .get_mut(id.0)
            .expect("global id must exist");
        g.ty = ty;
        g.init = init;
    }

    pub fn add_alias(&mut self, alias: SymbolAlias) {
        self.data.aliases.push(alias);
    }

    pub fn mark_used(&mut self, sym: SymbolRef) {
        if !self.data.used_symbols.contains(&sym) {
            self.data.used_symbols.push(sym);
        }
    }

    pub fn set_symbol_visibility(&mut self, sym: SymbolRef, vis: SymbolVisibility) {
        self.data.set_symbol_visibility(sym, vis);
    }

    pub fn set_alias_visibility(&mut self, name: impl Into<String>, vis: SymbolVisibility) {
        self.data.set_alias_visibility(name, vis);
    }

    pub fn set_func_noreturn(&mut self, id: FuncId, noreturn: bool) {
        if let Some(f) = self.data.functions.get_mut(id.0) {
            f.is_noreturn = noreturn;
        }
    }

    pub fn set_func_inline_hint(&mut self, id: FuncId, hint: InlineHint) {
        if let Some(f) = self.data.functions.get_mut(id.0) {
            f.inline_hint = hint;
        }
    }

    pub fn declare_function(
        &mut self,
        name: impl Into<String>,
        calling_conv: CallingConv,
        param_types: Vec<TypeId>,
        ret_ty: TypeId,
        variadic: bool,
    ) -> FuncId {
        let mut values = Arena::new();
        let params = param_types
            .into_iter()
            .enumerate()
            .map(|(i, ty)| {
                let value = ValueId(values.alloc(ValueDef {
                    ty,
                    kind: ValueKind::Param { index: i as u32 },
                }));
                SsaParam {
                    name: format!("p{i}"),
                    ty,
                    value,
                    byval_align: None,
                }
            })
            .collect();
        FuncId(self.data.functions.alloc(SsaFunction {
            name: name.into(),
            linkage: Linkage::ExternDecl,
            calling_conv,
            params,
            ret_ty,
            variadic,
            section: None,
            is_declaration: true,
            blocks: Arena::new(),
            values,
            entry: None,
            span: None,
            debug_subprogram: None,
            is_noreturn: false,
            inline_hint: InlineHint::None,
        }))
    }

    pub fn begin_function(
        &mut self,
        name: impl Into<String>,
        linkage: Linkage,
        calling_conv: CallingConv,
        params: Vec<(&str, TypeId)>,
        ret_ty: TypeId,
        variadic: bool,
    ) -> FuncBuilder {
        let mut values = Arena::new();
        let ssa_params = params
            .into_iter()
            .enumerate()
            .map(|(i, (pname, ty))| {
                let value = ValueId(values.alloc(ValueDef {
                    ty,
                    kind: ValueKind::Param { index: i as u32 },
                }));
                SsaParam {
                    name: pname.to_owned(),
                    ty,
                    value,
                    byval_align: None,
                }
            })
            .collect();
        FuncBuilder {
            func: SsaFunction {
                name: name.into(),
                linkage,
                calling_conv,
                params: ssa_params,
                ret_ty,
                variadic,
                section: None,
                is_declaration: false,
                blocks: Arena::new(),
                values,
                entry: None,
                span: None,
                debug_subprogram: None,
                is_noreturn: false,
                inline_hint: InlineHint::None,
            },
        }
    }

    pub fn finish_function(&mut self, builder: FuncBuilder) -> FuncId {
        FuncId(self.data.functions.alloc(builder.func))
    }

    pub fn finish(self) -> SsaModule<Unverified> {
        SsaModule::from_data(self.data)
    }
}

/// Function-level SSA IR v3 builder maintaining consistent `ValueDef` records.
pub struct FuncBuilder {
    func: SsaFunction,
}

impl FuncBuilder {
    pub fn param_value(&self, index: usize) -> ValueId {
        self.func.params[index].value
    }

    pub fn set_section(&mut self, section: impl Into<String>) {
        self.func.section = Some(section.into());
    }

    pub fn set_noreturn(&mut self, noreturn: bool) {
        self.func.is_noreturn = noreturn;
    }

    pub fn set_inline_hint(&mut self, hint: InlineHint) {
        self.func.inline_hint = hint;
    }

    pub fn set_debug_subprogram(&mut self, dbg: DebugSubprogram) {
        self.func.debug_subprogram = Some(dbg);
    }

    pub fn new_block(&mut self, name: impl Into<String>) -> BlockId {
        BlockId(self.func.blocks.alloc(SsaBlock {
            name: name.into(),
            insts: Vec::new(),
            term: Term::Unreachable,
        }))
    }

    pub fn set_entry(&mut self, block: BlockId) {
        self.func.entry = Some(block);
    }

    pub fn alloc_value(&mut self, ty: TypeId, kind: ValueKind) -> ValueId {
        ValueId(self.func.values.alloc(ValueDef { ty, kind }))
    }

    pub fn emit(&mut self, block: BlockId, result_ty: TypeId, inst: Inst) -> ValueId {
        self.emit_with_loc(block, result_ty, inst, None, None)
    }

    pub fn emit_with_loc(
        &mut self,
        block: BlockId,
        result_ty: TypeId,
        inst: Inst,
        span: Option<SourceSpan>,
        debug_loc: Option<DebugLoc>,
    ) -> ValueId {
        let index = self
            .func
            .blocks
            .get(block.0)
            .expect("block must exist")
            .insts
            .len() as u32;
        let result = self.alloc_value(result_ty, ValueKind::Inst { block, index });
        let bb = self.func.blocks.get_mut(block.0).expect("block must exist");
        bb.insts.push(InstNode {
            inst,
            result,
            result_ty,
            span,
            debug_loc,
        });
        result
    }

    pub fn terminate(&mut self, block: BlockId, term: Term) {
        let bb = self.func.blocks.get_mut(block.0).expect("block must exist");
        bb.term = term;
    }

    pub fn alloca(&mut self, block: BlockId, ty: TypeId, align: u32) -> ValueId {
        self.emit(
            block,
            crate::ssa::types::SsaTypeTable::PTR,
            Inst::Alloca {
                ty,
                align,
                count: None,
            },
        )
    }

    pub fn alloca_dyn(
        &mut self,
        block: BlockId,
        ty: TypeId,
        align: u32,
        count: ValueId,
    ) -> ValueId {
        self.emit(
            block,
            crate::ssa::types::SsaTypeTable::PTR,
            Inst::Alloca {
                ty,
                align,
                count: Some(count),
            },
        )
    }

    pub fn memcpy(
        &mut self,
        block: BlockId,
        dst: ValueId,
        src: ValueId,
        len: ValueId,
        volatile: bool,
    ) -> ValueId {
        self.emit(
            block,
            crate::ssa::types::SsaTypeTable::VOID,
            Inst::Memcpy {
                dst,
                src,
                len,
                volatile,
                allow_overlap: false,
            },
        )
    }

    pub fn memmove(
        &mut self,
        block: BlockId,
        dst: ValueId,
        src: ValueId,
        len: ValueId,
        volatile: bool,
    ) -> ValueId {
        self.emit(
            block,
            crate::ssa::types::SsaTypeTable::VOID,
            Inst::Memcpy {
                dst,
                src,
                len,
                volatile,
                allow_overlap: true,
            },
        )
    }

    pub fn va_ctl(
        &mut self,
        block: BlockId,
        op: crate::ssa::inst::VaOp,
        ap: ValueId,
        src: Option<ValueId>,
    ) -> ValueId {
        self.emit(
            block,
            crate::ssa::types::SsaTypeTable::VOID,
            Inst::VaCtl { op, ap, src },
        )
    }

    pub fn va_arg(&mut self, block: BlockId, ap: ValueId, ty: TypeId) -> ValueId {
        self.emit(block, ty, Inst::VaArg { ap, ty })
    }
}
