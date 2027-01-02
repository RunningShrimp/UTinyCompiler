//! SSA module, global, function, block, and sealed Typestate markers (`Unverified` / `Verified`).

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::marker::PhantomData;

use serde::{Deserialize, Serialize};
use utiny_base::diagnostic::SourceSpan;

use crate::ssa::arena::{Arena, BlockId, FuncId, GlobalId, SymbolRef, TypeId, ValueId};
use crate::ssa::inst::{CallingConv, InstNode, Linkage, Term};
use crate::ssa::text::dump_ssa_module;
use crate::ssa::types::SsaTypeTable;

/// Typestate marker for an SSA module that has not yet passed `verify_ssa`.
#[derive(Debug, Clone, Copy, Default)]
pub struct Unverified;

/// Sealed typestate marker constructed solely by `verify_ssa`.
#[derive(Debug, Clone, Copy)]
pub struct Verified(pub(crate) ());

/// Static initializer for a module-level global variable.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum GlobalInit {
    ZeroInit,
    Bytes(Vec<u8>),
    Int { ty: TypeId, value: u128 },
    Float { ty: TypeId, bits: u128 },
    SymbolAddr(SymbolRef),
    SymbolOffset { sym: SymbolRef, offset: i64 },
    Aggregate(Vec<GlobalInit>),
    Extern,
}

/// Module-level global variable or constant.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GlobalData {
    pub name: String,
    pub ty: TypeId,
    pub linkage: Linkage,
    pub is_const: bool,
    pub align: u32,
    pub section: Option<String>,
    pub init: GlobalInit,
    pub span: Option<SourceSpan>,
}

/// Function-level debug metadata for DWARF5 `!DISubprogram` emission.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DebugSubprogram {
    pub name: String,
    pub file: String,
    pub line: u32,
}

/// Typed SSA function parameter bound to a unique `ValueId`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SsaParam {
    pub name: String,
    pub ty: TypeId,
    pub value: ValueId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub byval_align: Option<u32>,
}

/// Origin of a defined SSA value inside a function.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ValueKind {
    Param { index: u32 },
    Inst { block: BlockId, index: u32 },
    CallBrResult { block: BlockId },
}

/// Type and defining site metadata for a single `ValueId`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ValueDef {
    pub ty: TypeId,
    pub kind: ValueKind,
}

/// Single-entry basic block containing contiguous `Phi` nodes, instructions, and one terminator.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SsaBlock {
    pub name: String,
    pub insts: Vec<InstNode>,
    pub term: Term,
}

/// Conservative function-level inlining hint (`NoInline` wins over `AlwaysInline` and `None`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum InlineHint {
    #[default]
    None,
    NoInline,
    AlwaysInline,
}

impl InlineHint {
    pub fn merge(self, other: Self) -> Self {
        match (self, other) {
            (Self::NoInline, _) | (_, Self::NoInline) => Self::NoInline,
            (Self::AlwaysInline, _) | (_, Self::AlwaysInline) => Self::AlwaysInline,
            (Self::None, Self::None) => Self::None,
        }
    }
}

/// Single SSA function definition or external declaration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SsaFunction {
    pub name: String,
    pub linkage: Linkage,
    pub calling_conv: CallingConv,
    pub params: Vec<SsaParam>,
    pub ret_ty: TypeId,
    pub variadic: bool,
    pub section: Option<String>,
    pub is_declaration: bool,
    pub blocks: Arena<SsaBlock>,
    pub values: Arena<ValueDef>,
    pub entry: Option<BlockId>,
    pub span: Option<SourceSpan>,
    pub debug_subprogram: Option<DebugSubprogram>,
    #[serde(default)]
    pub is_noreturn: bool,
    #[serde(default)]
    pub inline_hint: InlineHint,
}

/// ELF / Mach-O symbol visibility for non-internal symbols.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash, Serialize, Deserialize)]
pub enum SymbolVisibility {
    #[default]
    Default,
    Hidden,
    Protected,
}

impl SymbolVisibility {
    /// Merges two visibilities using the ELF System V gABI §4.2 most-restrictive rule
    /// (`Hidden > Protected > Default`).
    pub fn merge(self, other: Self) -> Self {
        match (self, other) {
            (Self::Hidden, _) | (_, Self::Hidden) => Self::Hidden,
            (Self::Protected, _) | (_, Self::Protected) => Self::Protected,
            (Self::Default, Self::Default) => Self::Default,
        }
    }
}

/// Module-level alias pointing to a concrete function or global definition in the same module.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SymbolAlias {
    pub name: String,
    pub target: SymbolRef,
    pub linkage: Linkage,
    pub span: Option<SourceSpan>,
}

/// Backing data container shared by `SsaModule<Unverified>` and `SsaModule<Verified>`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SsaModuleData {
    pub module_id: String,
    pub target_triple: String,
    pub source_file: Option<String>,
    pub types: SsaTypeTable,
    pub globals: Arena<GlobalData>,
    pub functions: Arena<SsaFunction>,
    #[serde(default)]
    pub aliases: Vec<SymbolAlias>,
    #[serde(default)]
    pub used_symbols: Vec<SymbolRef>,
    #[serde(default)]
    pub symbol_visibilities: Vec<(SymbolRef, SymbolVisibility)>,
    #[serde(default)]
    pub alias_visibilities: BTreeMap<String, SymbolVisibility>,
    #[serde(default)]
    pub module_asm: Vec<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub abi_layouts: BTreeMap<TypeId, utiny_abi::TypeLayout>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub thread_local_globals: BTreeSet<GlobalId>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub linker_used_symbols: BTreeSet<String>,
}

impl SsaModuleData {
    pub fn new(module_id: impl Into<String>, target_triple: impl Into<String>) -> Self {
        Self {
            module_id: module_id.into(),
            target_triple: target_triple.into(),
            source_file: None,
            types: SsaTypeTable::new(),
            globals: Arena::new(),
            functions: Arena::new(),
            aliases: Vec::new(),
            used_symbols: Vec::new(),
            symbol_visibilities: Vec::new(),
            alias_visibilities: BTreeMap::new(),
            module_asm: Vec::new(),
            abi_layouts: BTreeMap::new(),
            thread_local_globals: BTreeSet::new(),
            linker_used_symbols: BTreeSet::new(),
        }
    }

    pub fn global(&self, id: GlobalId) -> Option<&GlobalData> {
        self.globals.get(id.0)
    }

    pub fn function(&self, id: FuncId) -> Option<&SsaFunction> {
        self.functions.get(id.0)
    }

    pub fn is_global_thread_local(&self, gid: GlobalId) -> bool {
        self.thread_local_globals.contains(&gid)
    }

    pub fn thread_local_globals(&self) -> &BTreeSet<GlobalId> {
        &self.thread_local_globals
    }

    pub fn set_global_thread_local(&mut self, gid: GlobalId, is_tls: bool) {
        if is_tls {
            self.thread_local_globals.insert(gid);
        } else {
            self.thread_local_globals.remove(&gid);
        }
    }

    pub fn linker_used_symbols(&self) -> &BTreeSet<String> {
        &self.linker_used_symbols
    }

    pub fn set_linker_used_symbol(&mut self, name: impl Into<String>, used: bool) {
        let name = name.into();
        if used {
            self.linker_used_symbols.insert(name);
        } else {
            self.linker_used_symbols.remove(&name);
        }
    }

    pub fn symbol_visibility(&self, sym: SymbolRef) -> SymbolVisibility {
        self.symbol_visibilities
            .iter()
            .find(|(s, _)| *s == sym)
            .map(|(_, v)| *v)
            .unwrap_or(SymbolVisibility::Default)
    }

    pub fn alias_visibility(&self, name: &str) -> SymbolVisibility {
        self.alias_visibilities
            .get(name)
            .copied()
            .unwrap_or(SymbolVisibility::Default)
    }

    pub fn symbol_visibilities(&self) -> &[(SymbolRef, SymbolVisibility)] {
        &self.symbol_visibilities
    }

    pub fn alias_visibilities(&self) -> &BTreeMap<String, SymbolVisibility> {
        &self.alias_visibilities
    }

    pub fn set_symbol_visibility(&mut self, sym: SymbolRef, vis: SymbolVisibility) {
        if vis == SymbolVisibility::Default {
            self.symbol_visibilities.retain(|(s, _)| *s != sym);
        } else if let Some((_, existing)) =
            self.symbol_visibilities.iter_mut().find(|(s, _)| *s == sym)
        {
            *existing = vis;
        } else {
            self.symbol_visibilities.push((sym, vis));
        }
    }

    pub fn set_alias_visibility(&mut self, name: impl Into<String>, vis: SymbolVisibility) {
        let key = name.into();
        if vis == SymbolVisibility::Default {
            self.alias_visibilities.remove(&key);
        } else {
            self.alias_visibilities.insert(key, vis);
        }
    }
}

/// Typestate-gated SSA IR v3 module; only `SsaModule<Verified>` enters optimization/codegen.
#[derive(Debug, Clone)]
pub struct SsaModule<S = Unverified> {
    data: SsaModuleData,
    _state: PhantomData<S>,
}

impl SsaModule<Unverified> {
    pub fn new(module_id: impl Into<String>, target_triple: impl Into<String>) -> Self {
        Self::from_data(SsaModuleData::new(module_id, target_triple))
    }

    pub fn from_data(data: SsaModuleData) -> Self {
        Self {
            data,
            _state: PhantomData,
        }
    }

    pub fn data(&self) -> &SsaModuleData {
        &self.data
    }

    pub fn data_mut(&mut self) -> &mut SsaModuleData {
        &mut self.data
    }

    pub fn into_data(self) -> SsaModuleData {
        self.data
    }

    pub fn types(&self) -> &SsaTypeTable {
        &self.data.types
    }

    pub fn types_mut(&mut self) -> &mut SsaTypeTable {
        &mut self.data.types
    }

    pub fn globals(&self) -> &Arena<GlobalData> {
        &self.data.globals
    }

    pub fn globals_mut(&mut self) -> &mut Arena<GlobalData> {
        &mut self.data.globals
    }

    pub fn functions(&self) -> &Arena<SsaFunction> {
        &self.data.functions
    }

    pub fn functions_mut(&mut self) -> &mut Arena<SsaFunction> {
        &mut self.data.functions
    }

    pub fn aliases(&self) -> &[SymbolAlias] {
        &self.data.aliases
    }

    pub fn aliases_mut(&mut self) -> &mut Vec<SymbolAlias> {
        &mut self.data.aliases
    }

    pub fn used_symbols(&self) -> &[SymbolRef] {
        &self.data.used_symbols
    }

    pub fn used_symbols_mut(&mut self) -> &mut Vec<SymbolRef> {
        &mut self.data.used_symbols
    }

    pub fn symbol_visibility(&self, sym: SymbolRef) -> SymbolVisibility {
        self.data.symbol_visibility(sym)
    }

    pub fn alias_visibility(&self, name: &str) -> SymbolVisibility {
        self.data.alias_visibility(name)
    }

    pub fn symbol_visibilities(&self) -> &[(SymbolRef, SymbolVisibility)] {
        self.data.symbol_visibilities()
    }

    pub fn alias_visibilities(&self) -> &BTreeMap<String, SymbolVisibility> {
        self.data.alias_visibilities()
    }

    pub fn set_symbol_visibility(&mut self, sym: SymbolRef, vis: SymbolVisibility) {
        self.data.set_symbol_visibility(sym, vis);
    }

    pub fn set_alias_visibility(&mut self, name: impl Into<String>, vis: SymbolVisibility) {
        self.data.set_alias_visibility(name, vis);
    }

    pub fn is_global_thread_local(&self, gid: GlobalId) -> bool {
        self.data.is_global_thread_local(gid)
    }

    pub fn thread_local_globals(&self) -> &BTreeSet<GlobalId> {
        self.data.thread_local_globals()
    }

    pub fn set_global_thread_local(&mut self, gid: GlobalId, is_tls: bool) {
        self.data.set_global_thread_local(gid, is_tls);
    }

    pub fn linker_used_symbols(&self) -> &BTreeSet<String> {
        self.data.linker_used_symbols()
    }

    pub fn set_linker_used_symbol(&mut self, name: impl Into<String>, used: bool) {
        self.data.set_linker_used_symbol(name, used);
    }
}

impl SsaModule<Verified> {
    pub(crate) fn from_verified_data(data: SsaModuleData) -> Self {
        Self {
            data,
            _state: PhantomData,
        }
    }

    pub fn data(&self) -> &SsaModuleData {
        &self.data
    }

    pub fn types(&self) -> &SsaTypeTable {
        &self.data.types
    }

    pub fn globals(&self) -> &Arena<GlobalData> {
        &self.data.globals
    }

    pub fn functions(&self) -> &Arena<SsaFunction> {
        &self.data.functions
    }

    pub fn aliases(&self) -> &[SymbolAlias] {
        &self.data.aliases
    }

    pub fn used_symbols(&self) -> &[SymbolRef] {
        &self.data.used_symbols
    }

    pub fn symbol_visibility(&self, sym: SymbolRef) -> SymbolVisibility {
        self.data.symbol_visibility(sym)
    }

    pub fn alias_visibility(&self, name: &str) -> SymbolVisibility {
        self.data.alias_visibility(name)
    }

    pub fn symbol_visibilities(&self) -> &[(SymbolRef, SymbolVisibility)] {
        self.data.symbol_visibilities()
    }

    pub fn alias_visibilities(&self) -> &BTreeMap<String, SymbolVisibility> {
        self.data.alias_visibilities()
    }

    pub fn is_global_thread_local(&self, gid: GlobalId) -> bool {
        self.data.is_global_thread_local(gid)
    }

    pub fn thread_local_globals(&self) -> &BTreeSet<GlobalId> {
        self.data.thread_local_globals()
    }

    pub fn linker_used_symbols(&self) -> &BTreeSet<String> {
        self.data.linker_used_symbols()
    }

    pub fn module_id(&self) -> &str {
        &self.data.module_id
    }

    pub fn target_triple(&self) -> &str {
        &self.data.target_triple
    }

    pub fn source_file(&self) -> Option<&str> {
        self.data.source_file.as_deref()
    }

    pub fn module_asm(&self) -> &[String] {
        &self.data.module_asm
    }

    pub fn into_unverified(self) -> SsaModule<Unverified> {
        SsaModule::from_data(self.data)
    }
}

impl<S> fmt::Display for SsaModule<S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&dump_ssa_module(&self.data))
    }
}
