//! Orthogonal single-assignment register IR v3 (`SsaModule<Verified>` narrow waist).

/// Contiguous arena storage and strongly typed index newtypes for SSA IR v3.
pub mod arena {
    use serde::{Deserialize, Serialize};

    /// Contiguous indexed storage with stable `u32` handles.
    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    pub struct Arena<T> {
        items: Vec<T>,
    }

    impl<T> Default for Arena<T> {
        fn default() -> Self {
            Self { items: Vec::new() }
        }
    }

    impl<T> Arena<T> {
        pub fn new() -> Self {
            Self::default()
        }

        pub fn len(&self) -> usize {
            self.items.len()
        }

        pub fn is_empty(&self) -> bool {
            self.items.is_empty()
        }

        pub fn alloc(&mut self, value: T) -> u32 {
            let id = u32::try_from(self.items.len()).expect("SSA arena exceeded u32::MAX entries");
            self.items.push(value);
            id
        }

        pub fn get(&self, index: u32) -> Option<&T> {
            self.items.get(index as usize)
        }

        pub fn get_mut(&mut self, index: u32) -> Option<&mut T> {
            self.items.get_mut(index as usize)
        }

        pub fn iter(&self) -> impl Iterator<Item = (u32, &T)> {
            self.items
                .iter()
                .enumerate()
                .map(|(i, item)| (i as u32, item))
        }

        pub fn iter_mut(&mut self) -> impl Iterator<Item = (u32, &mut T)> {
            self.items
                .iter_mut()
                .enumerate()
                .map(|(i, item)| (i as u32, item))
        }

        pub fn as_slice(&self) -> &[T] {
            &self.items
        }

        pub fn into_vec(self) -> Vec<T> {
            self.items
        }
    }

    macro_rules! define_id {
        ($name:ident, $doc:literal) => {
            #[doc = $doc]
            #[repr(transparent)]
            #[derive(
                Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
            )]
            pub struct $name(pub u32);
        };
    }

    define_id!(ValueId, "SSA value handle within a single `SsaFunction`.");
    define_id!(BlockId, "Basic block handle within a single `SsaFunction`.");
    define_id!(TypeId, "Interned type handle within an `SsaTypeTable`.");
    define_id!(FuncId, "Function handle within an `SsaModuleData`.");
    define_id!(
        GlobalId,
        "Global variable handle within an `SsaModuleData`."
    );

    /// Relocation-aware reference to a module-level function or global symbol.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
    pub enum SymbolRef {
        Func(FuncId),
        Global(GlobalId),
    }
}
pub mod builder;
pub mod inst;
pub mod linker;
pub mod module;
pub mod passes;
pub mod text;
pub mod types;
pub mod verify;
pub mod visitor;

pub use arena::{Arena, BlockId, FuncId, GlobalId, SymbolRef, TypeId, ValueId};
pub use builder::{FuncBuilder, SsaModuleBuilder};
pub use inst::{
    AsmDialect, AtomicOrdering, AtomicRmwOp, BinOp, CallingConv, DebugLoc, FCmpPred, FpCastOp,
    GepIndex, ICmpPred, InlineAsmPayload, Inst, InstNode, Linkage, MAX_SSA_INST_VARIANTS,
    SSA_INST_VARIANT_COUNT, Term, TrapCode, UnaryOp, VaOp,
};
pub use linker::link_ssa_modules;
pub use module::{
    DebugSubprogram, GlobalData, GlobalInit, InlineHint, SsaBlock, SsaFunction, SsaModule,
    SsaModuleData, SsaParam, SymbolAlias, SymbolVisibility, Unverified, ValueDef, ValueKind,
    Verified,
};
pub use passes::{
    ConstPropPass, CsePass, DcePass, GlobalDcePass, InlinePass, InstCombinePass, LicmPass,
    Mem2RegPass, MemOptPass, PassManager, PassStats, SimplifyCfgPass, SroaPass, SsaPass,
    optimize_ssa,
};
pub use text::dump_ssa_module;
pub use types::{FloatKind, MAX_SSA_TYPE_DEPTH, SsaType, SsaTypeTable};
pub use utiny_abi::{FieldLayout, ScalarAbiKind, TypeLayout};
pub use verify::{SsaCfg, verify_ssa};
pub use visitor::{
    IrRewriter, IrVisitor, rewrite_block, rewrite_function, rewrite_global, rewrite_global_init,
    rewrite_inline_asm, rewrite_inst, rewrite_inst_node, rewrite_module, rewrite_symbol_ref,
    rewrite_term, walk_block, walk_function, walk_global, walk_global_init, walk_inline_asm,
    walk_inst, walk_inst_node, walk_module, walk_symbol_ref, walk_term,
};
