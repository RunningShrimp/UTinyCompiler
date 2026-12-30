//! Orthogonal single-assignment register IR v3 (`SsaModule<Verified>` narrow waist).

pub mod arena;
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
    ConstPropPass, CsePass, DcePass, InlinePass, InstCombinePass, LicmPass, Mem2RegPass,
    MemOptPass, PassManager, PassStats, SimplifyCfgPass, SroaPass, SsaPass, optimize_ssa,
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
