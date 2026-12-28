//! C11/C23/GNU11 semantic analyzer and constant expression evaluator.
//!
//! Consumes a [`ParsedUnit`] and produces a [`CheckedUnit`] with flat side tables
//! indexed by monotonic AST IDs (`expr_types`, `decl_symbols`, `type_name_types`,
//! `record_ids`, `enum_ids`, `const_values`, `generic_selected`).
//!
//! Pure `TargetSpec`-driven, deterministic (`BTreeMap`/`BTreeSet` only), with
//! explicit imports, safe Rust only, and zero host-target conditional code.

use std::collections::{BTreeMap, BTreeSet};

use utiny_base::diagnostic::{Diagnostic, DiagnosticLimits, SourceSpan};
use utiny_base::diagnostic_bag::DiagnosticBag;
use utiny_frontend_kit::diag::{bind_error, did_you_mean_message, type_error};
use utiny_frontend_kit::{DepthGuard, ScopeStack, TargetSpec};

use crate::c_v2::types::{CTypeArena, CTypeKind, EnumId, FieldLayoutInput, RecordId, TypeId};
use crate::c_v2::{
    AlignSpec, AsmStmt, AssignOp, AttrArg, BinaryOp, BlockItem, CAttr, DeclSpecs, Declaration,
    Declarator, DerivedDecl, EnumDef, Expr, ExprKind, ExternalDecl, FieldDecl, ForInit, FuncDef,
    InitDeclarator, Initializer, MacroOriginEntry, OffsetofStep, ParamList, ParsedUnit, RecordDef,
    RecordItem, RecordKind, StaticAssert, Stmt, StorageClass, TranslationUnit, TypeName,
    TypeQualifiers, TypeSpec, TypeofArg, UnaryOp, attach_macro_origins,
};
use crate::preproc::{CStandard, PackAction, PragmaPackEvent, VisibilityKind};

const MAX_SEMA_DEPTH: usize = 128;

/// Symbol visibility corresponding to ELF / Mach-O / GNU visibility modes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Visibility {
    Default,
    Hidden,
    Protected,
}

impl From<VisibilityKind> for Visibility {
    fn from(v: VisibilityKind) -> Self {
        match v {
            VisibilityKind::Default => Self::Default,
            VisibilityKind::Hidden => Self::Hidden,
            VisibilityKind::Protected => Self::Protected,
        }
    }
}

/// Stable index into [`CheckedUnit::symbols`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SymbolId(pub u32);

/// Semantic classification of a declared symbol.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SymbolKind {
    Var,
    Func,
    Typedef,
    EnumConst,
    Param,
}

/// Effective storage class of a symbol.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SymbolStorage {
    Auto,
    Static,
    Extern,
    Register,
    Typedef,
}

/// Metadata recorded for each resolved C declaration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SymbolInfo {
    pub id: SymbolId,
    pub name: String,
    pub kind: SymbolKind,
    pub ty: TypeId,
    pub storage: SymbolStorage,
    pub is_file_scope: bool,
    pub is_defined: bool,
    pub is_tentative: bool,
    pub is_inline: bool,
    pub is_gnu_inline: bool,
    pub is_noreturn: bool,
    pub is_thread_local: bool,
    pub is_weak: bool,
    pub is_used: bool,
    pub is_unused: bool,
    pub is_constructor: bool,
    pub is_destructor: bool,
    pub visibility: Visibility,
    pub section: Option<String>,
    pub alias_target: Option<String>,
    pub cleanup_fn: Option<String>,
    pub asm_label: Option<String>,
    pub min_align: u64,
    pub const_val: Option<i128>,
    pub referenced: bool,
    pub span: SourceSpan,
}

/// Folded compile-time constant value.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ConstVal {
    Int(i128),
    UInt(u128),
    Float(f64),
}

impl ConstVal {
    pub fn as_i128(&self) -> Option<i128> {
        match *self {
            Self::Int(v) => Some(v),
            Self::UInt(v) => Some(v as i128),
            Self::Float(_) => None,
        }
    }

    pub fn as_u128(&self) -> Option<u128> {
        match *self {
            Self::Int(v) => Some(v as u128),
            Self::UInt(v) => Some(v),
            Self::Float(_) => None,
        }
    }

    pub fn as_u64(&self) -> Option<u64> {
        self.as_u128().map(|v| v as u64)
    }

    pub fn as_f64(&self) -> f64 {
        match *self {
            Self::Int(v) => v as f64,
            Self::UInt(v) => v as f64,
            Self::Float(v) => v,
        }
    }

    pub fn is_nonzero(&self) -> bool {
        match *self {
            Self::Int(v) => v != 0,
            Self::UInt(v) => v != 0,
            Self::Float(v) => v != 0.0,
        }
    }
}

/// Configuration for [`check_parsed`].
#[derive(Debug, Clone)]
pub struct CSemaConfig {
    pub target: TargetSpec,
    pub standard: CStandard,
    pub char_unsigned: bool,
    pub short_wchar: bool,
    pub default_visibility: Visibility,
    pub pragma_packs: Vec<PragmaPackEvent>,
    pub macro_origins: Vec<MacroOriginEntry>,
    pub source_text: Option<String>,
}

impl CSemaConfig {
    pub fn new(target: TargetSpec, standard: CStandard) -> Self {
        Self {
            target,
            standard,
            char_unsigned: false,
            short_wchar: false,
            default_visibility: Visibility::Default,
            pragma_packs: Vec::new(),
            macro_origins: Vec::new(),
            source_text: None,
        }
    }
}

/// Output produced by [`check_parsed`].
#[derive(Debug, Clone)]
pub struct CheckedUnit {
    pub types: CTypeArena,
    pub symbols: Vec<SymbolInfo>,
    pub expr_types: Vec<TypeId>,
    pub expr_symbols: Vec<Option<SymbolId>>,
    pub decl_symbols: Vec<Option<SymbolId>>,
    pub init_decl_symbols: BTreeMap<u32, Vec<Option<SymbolId>>>,
    pub param_symbols: BTreeMap<u32, Vec<SymbolId>>,
    pub type_name_types: Vec<TypeId>,
    pub record_ids: Vec<Option<RecordId>>,
    pub enum_ids: Vec<Option<EnumId>>,
    pub const_values: BTreeMap<u32, ConstVal>,
    pub generic_selected: BTreeMap<u32, usize>,
    pub file_symbols: BTreeMap<String, SymbolId>,
    pub file_tags: BTreeMap<String, TagId>,
    pub diagnostics: DiagnosticBag,
}

impl CheckedUnit {
    /// Looks up the file-scope symbol with `name` (falling back to any matching symbol).
    pub fn lookup_symbol(&self, name: &str) -> Option<&SymbolInfo> {
        self.file_symbols
            .get(name)
            .and_then(|id| self.symbols.get(id.0 as usize))
            .or_else(|| self.symbols.iter().find(|s| s.name == name))
    }

    pub fn expr_type(&self, expr_id: usize) -> TypeId {
        self.expr_types
            .get(expr_id)
            .copied()
            .unwrap_or(CTypeArena::ERROR)
    }

    pub fn expr_symbol(&self, expr_id: usize) -> Option<SymbolId> {
        self.expr_symbols.get(expr_id).copied().flatten()
    }

    pub fn init_decl_symbol(&self, decl_id: u32, index: usize) -> Option<SymbolId> {
        self.init_decl_symbols
            .get(&decl_id)
            .and_then(|v| v.get(index))
            .copied()
            .flatten()
    }

    pub fn func_params(&self, decl_id: u32) -> &[SymbolId] {
        self.param_symbols
            .get(&decl_id)
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    pub fn type_name_type(&self, id: usize) -> TypeId {
        self.type_name_types
            .get(id)
            .copied()
            .unwrap_or(CTypeArena::ERROR)
    }

    pub fn record_id(&self, id: usize) -> Option<RecordId> {
        self.record_ids.get(id).copied().flatten()
    }

    pub fn enum_id(&self, id: usize) -> Option<EnumId> {
        self.enum_ids.get(id).copied().flatten()
    }
}

/// Tag namespace entry (struct/union record or enum).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TagId {
    Record(RecordId),
    Enum(EnumId),
}

#[derive(Debug, Default)]
struct AttrInfo {
    packed: bool,
    transparent_union: bool,
    noreturn: bool,
    weak: bool,
    used: bool,
    unused: bool,
    nodiscard: bool,
    deprecated: bool,
    gnu_inline: bool,
    constructor: bool,
    destructor: bool,
    visibility: Option<Visibility>,
    section: Option<String>,
    alias_target: Option<String>,
    cleanup_fn: Option<(String, SourceSpan)>,
    mode: Option<String>,
    min_align: u64,
}

type EdgeState = (BTreeSet<SymbolId>, BTreeMap<SymbolId, u128>);

enum BreakTarget {
    Loop {
        breaks: Option<BTreeSet<SymbolId>>,
        continues: Option<BTreeSet<SymbolId>>,
        pure_writes: BTreeSet<SymbolId>,
    },
    Switch {
        entry: BTreeSet<SymbolId>,
        breaks: Option<BTreeSet<SymbolId>>,
    },
}

struct TentativeEntry {
    sym_id: SymbolId,
    span: SourceSpan,
}

struct Sema<'a> {
    config: &'a CSemaConfig,
    record_pp_indices: &'a [usize],
    types: CTypeArena,
    symbols: Vec<SymbolInfo>,
    expr_types: Vec<TypeId>,
    expr_symbols: Vec<Option<SymbolId>>,
    decl_symbols: Vec<Option<SymbolId>>,
    init_decl_symbols: BTreeMap<u32, Vec<Option<SymbolId>>>,
    param_symbols: BTreeMap<u32, Vec<SymbolId>>,
    type_name_types: Vec<TypeId>,
    record_ids: Vec<Option<RecordId>>,
    enum_ids: Vec<Option<EnumId>>,
    const_values: BTreeMap<u32, ConstVal>,
    generic_selected: BTreeMap<u32, usize>,
    sym_scopes: ScopeStack<SymbolId>,
    tag_scopes: ScopeStack<TagId>,
    pragma_vis_stack: Vec<Visibility>,
    pack_stack: Vec<(Option<String>, Option<u32>)>,
    pack_current: Option<u32>,
    pack_cursor: usize,
    pending_tentative: Vec<TentativeEntry>,
    tentative_spans: BTreeMap<SymbolId, SourceSpan>,
    poisoned_locals: BTreeSet<SymbolId>,
    constexpr_syms: BTreeSet<SymbolId>,
    nodiscard_syms: BTreeSet<SymbolId>,
    deprecated_syms: BTreeSet<SymbolId>,
    initialized_locals: BTreeSet<SymbolId>,
    read_locals: BTreeSet<SymbolId>,
    written_locals: BTreeSet<SymbolId>,
    null_ptr_locals: BTreeSet<SymbolId>,
    break_stack: Vec<BreakTarget>,
    const_locals: BTreeMap<SymbolId, u128>,
    addr_taken_locals: BTreeSet<SymbolId>,
    fn_pure_written_decls: BTreeSet<(u32, usize)>,
    fn_pure_written_or_addr_taken: BTreeSet<SymbolId>,
    fn_has_goto: bool,
    seen_label_in_fn: bool,
    reachable_labels: BTreeSet<String>,
    fn_has_addr_label: bool,
    label_goto_edges: BTreeMap<String, Vec<EdgeState>>,
    local_label_scopes: Vec<BTreeMap<String, String>>,
    next_local_label_id: u32,
    active_label_edges: Option<Vec<EdgeState>>,
    entering_after_terminated: bool,
    unevaluated_depth: usize,
    current_ret_type: Option<TypeId>,
    current_fn_ret_span: Option<SourceSpan>,
    current_fn_is_main: bool,
    current_fn_params: Vec<SymbolId>,
    current_fn_locals: Vec<SymbolId>,
    loop_depth: usize,
    switch_depth: usize,
    in_function: bool,
    depth: DepthGuard,
    diags: DiagnosticBag,
}

/// Runs full C11/C23/GNU11 semantic analysis and constant evaluation on a [`ParsedUnit`].
pub fn check_parsed(parsed: &ParsedUnit, config: &CSemaConfig) -> CheckedUnit {
    let mut sema = Sema::new(&parsed.tu, config);
    sema.check_unit(&parsed.tu);
    sema.finalize_tentative_definitions();
    attach_macro_origins(&mut sema.diags, &config.macro_origins);
    let file_symbols = sema.sym_scopes.root().cloned().unwrap_or_default();
    let file_tags = sema.tag_scopes.root().cloned().unwrap_or_default();
    CheckedUnit {
        types: sema.types,
        symbols: sema.symbols,
        expr_types: sema.expr_types,
        expr_symbols: sema.expr_symbols,
        decl_symbols: sema.decl_symbols,
        init_decl_symbols: sema.init_decl_symbols,
        param_symbols: sema.param_symbols,
        type_name_types: sema.type_name_types,
        record_ids: sema.record_ids,
        enum_ids: sema.enum_ids,
        const_values: sema.const_values,
        generic_selected: sema.generic_selected,
        file_symbols,
        file_tags,
        diagnostics: sema.diags,
    }
}

impl<'a> Sema<'a> {
    fn new(tu: &'a TranslationUnit, config: &'a CSemaConfig) -> Self {
        let mut types = CTypeArena::new(config.target, config.char_unsigned, config.short_wchar);
        let mut sym_scopes = ScopeStack::new();
        sym_scopes.push();
        let mut tag_scopes = ScopeStack::new();
        tag_scopes.push();

        // Pre-seed builtin typedef `__builtin_va_list`.
        let mut symbols = Vec::new();
        let va_id = SymbolId(0);
        symbols.push(SymbolInfo {
            id: va_id,
            name: "__builtin_va_list".to_owned(),
            kind: SymbolKind::Typedef,
            ty: CTypeArena::VA_LIST,
            storage: SymbolStorage::Typedef,
            is_file_scope: true,
            is_defined: true,
            is_tentative: false,
            is_inline: false,
            is_gnu_inline: false,
            is_noreturn: false,
            is_thread_local: false,
            is_weak: false,
            is_used: false,
            is_unused: true,
            is_constructor: false,
            is_destructor: false,
            visibility: Visibility::Default,
            section: None,
            alias_target: None,
            cleanup_fn: None,
            asm_label: None,
            min_align: 0,
            const_val: None,
            referenced: true,
            span: SourceSpan {
                file: "<builtin>".to_owned(),
                start: 0,
                end: 0,
            },
        });
        sym_scopes.define("__builtin_va_list", va_id);
        if config.target.pointer_width == 8 {
            for (name, ty) in [
                ("__int128_t", CTypeArena::INT128),
                ("__uint128_t", CTypeArena::UINT128),
            ] {
                let id = SymbolId(symbols.len() as u32);
                symbols.push(SymbolInfo {
                    id,
                    name: name.to_owned(),
                    kind: SymbolKind::Typedef,
                    ty,
                    storage: SymbolStorage::Typedef,
                    is_file_scope: true,
                    is_defined: true,
                    is_tentative: false,
                    is_inline: false,
                    is_gnu_inline: false,
                    is_noreturn: false,
                    is_thread_local: false,
                    is_weak: false,
                    is_used: false,
                    is_unused: true,
                    is_constructor: false,
                    is_destructor: false,
                    visibility: Visibility::Default,
                    section: None,
                    alias_target: None,
                    cleanup_fn: None,
                    asm_label: None,
                    min_align: 0,
                    const_val: None,
                    referenced: true,
                    span: SourceSpan {
                        file: "<builtin>".to_owned(),
                        start: 0,
                        end: 0,
                    },
                });
                sym_scopes.define(name, id);
            }
        }
        // Ensure `types` stays untouched until needed.
        let _ = &mut types;

        Self {
            config,
            record_pp_indices: &tu.record_pp_indices,
            types,
            symbols,
            expr_types: vec![CTypeArena::ERROR; tu.expr_count],
            expr_symbols: vec![None; tu.expr_count],
            decl_symbols: vec![None; tu.decl_count],
            init_decl_symbols: BTreeMap::new(),
            param_symbols: BTreeMap::new(),
            type_name_types: vec![CTypeArena::ERROR; tu.type_name_count],
            record_ids: vec![None; tu.record_count],
            enum_ids: vec![None; tu.enum_count],
            const_values: BTreeMap::new(),
            generic_selected: BTreeMap::new(),
            sym_scopes,
            tag_scopes,
            pragma_vis_stack: Vec::new(),
            pack_stack: Vec::new(),
            pack_current: None,
            pack_cursor: 0,
            pending_tentative: Vec::new(),
            tentative_spans: BTreeMap::new(),
            poisoned_locals: BTreeSet::new(),
            constexpr_syms: BTreeSet::new(),
            nodiscard_syms: BTreeSet::new(),
            deprecated_syms: BTreeSet::new(),
            initialized_locals: BTreeSet::new(),
            read_locals: BTreeSet::new(),
            written_locals: BTreeSet::new(),
            null_ptr_locals: BTreeSet::new(),
            break_stack: Vec::new(),
            const_locals: BTreeMap::new(),
            addr_taken_locals: BTreeSet::new(),
            fn_pure_written_decls: BTreeSet::new(),
            fn_pure_written_or_addr_taken: BTreeSet::new(),
            fn_has_goto: false,
            seen_label_in_fn: false,
            reachable_labels: BTreeSet::new(),
            fn_has_addr_label: false,
            label_goto_edges: BTreeMap::new(),
            local_label_scopes: Vec::new(),
            next_local_label_id: 0,
            active_label_edges: None,
            entering_after_terminated: false,
            unevaluated_depth: 0,
            current_ret_type: None,
            current_fn_ret_span: None,
            current_fn_is_main: false,
            current_fn_params: Vec::new(),
            current_fn_locals: Vec::new(),
            loop_depth: 0,
            switch_depth: 0,
            in_function: false,
            depth: DepthGuard::new(MAX_SEMA_DEPTH),
            diags: DiagnosticBag::new(DiagnosticLimits::default()),
        }
    }

    fn is_file_scope(&self) -> bool {
        self.sym_scopes.depth() == 1
    }

    fn current_visibility(&self) -> Visibility {
        self.pragma_vis_stack
            .last()
            .copied()
            .unwrap_or(self.config.default_visibility)
    }

    fn advance_pack_to(&mut self, pp_idx: usize) {
        while self.pack_cursor < self.config.pragma_packs.len() {
            let ev = &self.config.pragma_packs[self.pack_cursor];
            if ev.token_index <= pp_idx {
                match &ev.action {
                    PackAction::Set(val) => {
                        self.pack_current = *val;
                    }
                    PackAction::Push(label, val) => {
                        self.pack_stack.push((label.clone(), self.pack_current));
                        if val.is_some() {
                            self.pack_current = *val;
                        }
                    }
                    PackAction::Pop(label) => {
                        if let Some(target_label) = label {
                            if let Some(pos) = self
                                .pack_stack
                                .iter()
                                .rposition(|(lbl, _)| lbl.as_deref() == Some(target_label.as_str()))
                            {
                                let (_, saved) = self.pack_stack.remove(pos);
                                self.pack_stack.truncate(pos);
                                self.pack_current = saved;
                            }
                        } else if let Some((_, saved)) = self.pack_stack.pop() {
                            self.pack_current = saved;
                        } else {
                            self.pack_current = None;
                        }
                    }
                }
                self.pack_cursor += 1;
            } else {
                break;
            }
        }
    }

    fn pack_for_record(&mut self, record_ast_id: usize) -> Option<u64> {
        let pp_idx = self.record_pp_indices.get(record_ast_id).copied()?;
        self.advance_pack_to(pp_idx);
        self.pack_current.map(u64::from)
    }

    fn emit_type_error(&mut self, msg: impl Into<String>, span: SourceSpan, help: &str) {
        self.diags
            .push_boxed(type_error("E-C-TYPE", msg, span, help));
    }

    fn emit_sema_error(&mut self, msg: impl Into<String>, span: SourceSpan, help: &str) {
        self.diags
            .push_boxed(bind_error("E-C-SEMA", msg, span, help));
    }

    fn emit_warning(&mut self, code: &str, msg: impl Into<String>, span: SourceSpan, help: &str) {
        self.diags.push_boxed(Diagnostic::warning_with_span(
            code,
            "type_check",
            msg,
            span,
            help,
        ));
    }

    fn alloc_symbol(&mut self, mut info: SymbolInfo) -> SymbolId {
        let id = SymbolId(self.symbols.len() as u32);
        info.id = id;
        self.symbols.push(info);
        id
    }

    fn enter_depth(&mut self, span: &SourceSpan) -> bool {
        if !self.depth.enter() {
            self.diags.push_boxed(bind_error(
                "E-C-DEPTH-01",
                format!("semantic nesting depth exceeded maximum ({MAX_SEMA_DEPTH})"),
                span.clone(),
                "simplify deeply nested types or expressions",
            ));
            return false;
        }
        true
    }

    fn leave_depth(&mut self) {
        self.depth.leave();
    }

    fn set_expr_type(&mut self, expr: &Expr, ty: TypeId) -> TypeId {
        if let Some(slot) = self.expr_types.get_mut(expr.expr_id) {
            *slot = ty;
        }
        ty
    }

    fn set_expr_symbol(&mut self, expr: &Expr, sym_id: SymbolId) {
        if let Some(slot) = self.expr_symbols.get_mut(expr.expr_id) {
            *slot = Some(sym_id);
        }
    }

    fn sizeof_for_expr(&self, ty: TypeId) -> Option<u64> {
        if self.config.standard.is_gnu()
            && matches!(
                self.types.get(ty).kind,
                CTypeKind::Void | CTypeKind::Func { .. }
            )
        {
            Some(1)
        } else {
            self.types.sizeof(ty)
        }
    }

    fn alignof_for_expr(&self, ty: TypeId) -> Option<u64> {
        if self.config.standard.is_gnu()
            && matches!(
                self.types.get(ty).kind,
                CTypeKind::Void | CTypeKind::Func { .. }
            )
        {
            Some(1)
        } else {
            self.types.alignof(ty)
        }
    }

    fn unqual_for_types_compat(&mut self, id: TypeId) -> TypeId {
        let ty = self.types.unqual(id);
        if let CTypeKind::Array { elem, len } = self.types.get(ty).kind.clone() {
            let ue = self.unqual_for_types_compat(elem);
            self.types.array_of(ue, len)
        } else {
            ty
        }
    }

    fn check_unit(&mut self, tu: &TranslationUnit) {
        for ext in &tu.decls {
            match ext {
                ExternalDecl::PragmaVisibility(vis) => match vis {
                    Some(v) => self.pragma_vis_stack.push(Visibility::from(*v)),
                    None => {
                        let _ = self.pragma_vis_stack.pop();
                    }
                },
                ExternalDecl::Decl(decl) => self.check_declaration(decl, true),
                ExternalDecl::FuncDef(fdef) => self.check_func_def(fdef),
                ExternalDecl::StaticAssert(sa) => self.check_static_assert(sa),
                ExternalDecl::Asm(asm) => self.check_asm_stmt(asm),
                ExternalDecl::Empty(_) => {}
            }
        }
    }

    fn finalize_tentative_definitions(&mut self) {
        let mut seen = BTreeSet::new();
        let entries = std::mem::take(&mut self.pending_tentative);
        for entry in entries {
            if !seen.insert(entry.sym_id) {
                continue;
            }
            let sym = &self.symbols[entry.sym_id.0 as usize];
            if sym.is_defined || !sym.is_tentative {
                continue;
            }
            let ty = sym.ty;
            let storage = sym.storage;
            let name = sym.name.clone();
            let span = self
                .tentative_spans
                .get(&entry.sym_id)
                .cloned()
                .unwrap_or(entry.span);
            match self.types.get(ty).kind.clone() {
                CTypeKind::Record(rid) => {
                    if !self.types.record(rid).complete {
                        self.emit_type_error(
                            format!("tentative definition of `{name}` has incomplete type"),
                            span,
                            "complete the struct/union definition or declare it `extern`",
                        );
                    } else {
                        let s = &mut self.symbols[entry.sym_id.0 as usize];
                        s.is_defined = true;
                        s.is_tentative = false;
                    }
                }
                CTypeKind::Array { elem, len: None } => {
                    if !self.types.is_complete(elem) {
                        self.emit_type_error(
                            format!(
                                "tentative definition of array `{name}` has incomplete element type"
                            ),
                            span,
                            "complete the element type before the end of the translation unit",
                        );
                    } else if storage == SymbolStorage::Static {
                        self.emit_type_error(
                            format!(
                                "static tentative array definition `{name}` has incomplete type"
                            ),
                            span,
                            "specify an explicit array bound or provide an initializer",
                        );
                    } else {
                        let completed = self.types.array_of(elem, Some(1));
                        let s = &mut self.symbols[entry.sym_id.0 as usize];
                        s.ty = completed;
                        s.is_defined = true;
                        s.is_tentative = false;
                    }
                }
                _ => {
                    let s = &mut self.symbols[entry.sym_id.0 as usize];
                    s.is_defined = true;
                    s.is_tentative = false;
                }
            }
        }
    }

    // ========================================================================
    // Attribute parsing
    // ========================================================================

    fn parse_attrs(&mut self, attrs: &[CAttr]) -> AttrInfo {
        let mut info = AttrInfo::default();
        for attr in attrs {
            match attr.name.as_str() {
                "packed" => info.packed = true,
                "transparent_union" => info.transparent_union = true,
                "noreturn" => info.noreturn = true,
                "weak" => info.weak = true,
                "used" => info.used = true,
                "unused" | "maybe_unused" => info.unused = true,
                "nodiscard" | "warn_unused_result" => info.nodiscard = true,
                "deprecated" => info.deprecated = true,
                "gnu_inline" => info.gnu_inline = true,
                "constructor" => info.constructor = true,
                "destructor" => info.destructor = true,
                "visibility" => {
                    if let Some(AttrArg::Str(s)) = attr.args.first() {
                        info.visibility = match s.as_str() {
                            "hidden" | "internal" => Some(Visibility::Hidden),
                            "protected" => Some(Visibility::Protected),
                            "default" => Some(Visibility::Default),
                            _ => info.visibility,
                        };
                    }
                }
                "section" => {
                    if let Some(AttrArg::Str(s)) = attr.args.first() {
                        info.section = Some(s.clone());
                    }
                }
                "alias" => {
                    if let Some(AttrArg::Str(s)) = attr.args.first() {
                        info.alias_target = Some(s.clone());
                    }
                }
                "cleanup" => {
                    if let Some(AttrArg::Ident(name)) = attr.args.first() {
                        info.cleanup_fn = Some((name.clone(), attr.span.clone()));
                    }
                }
                "mode" => {
                    if let Some(AttrArg::Ident(m)) = attr.args.first() {
                        info.mode = Some(m.clone());
                    }
                }
                "aligned" | "align" => {
                    let align = match attr.args.first() {
                        Some(AttrArg::Int(v)) => Some(*v as u64),
                        Some(AttrArg::Expr(e)) => self.eval_const_expr(e).and_then(|v| v.as_u64()),
                        None => Some(16),
                        _ => None,
                    };
                    if let Some(a) = align {
                        if a > 0 && a.is_power_of_two() {
                            info.min_align = info.min_align.max(a);
                        }
                    }
                }
                _ => {}
            }
        }
        info
    }

    fn merge_attr_info(a: &mut AttrInfo, b: AttrInfo) {
        a.packed |= b.packed;
        a.transparent_union |= b.transparent_union;
        a.noreturn |= b.noreturn;
        a.weak |= b.weak;
        a.used |= b.used;
        a.unused |= b.unused;
        a.nodiscard |= b.nodiscard;
        a.deprecated |= b.deprecated;
        a.gnu_inline |= b.gnu_inline;
        a.constructor |= b.constructor;
        a.destructor |= b.destructor;
        if b.visibility.is_some() {
            a.visibility = b.visibility;
        }
        if b.section.is_some() {
            a.section = b.section;
        }
        if b.alias_target.is_some() {
            a.alias_target = b.alias_target;
        }
        if b.cleanup_fn.is_some() {
            a.cleanup_fn = b.cleanup_fn;
        }
        if b.mode.is_some() {
            a.mode = b.mode;
        }
        a.min_align = a.min_align.max(b.min_align);
    }

    fn eval_align_specs(&mut self, aligns: &[AlignSpec]) -> u64 {
        let mut max_align = 0u64;
        for spec in aligns {
            let a = match spec {
                AlignSpec::Type(tn) => {
                    let ty = self.resolve_type_name(tn);
                    self.types.alignof(ty).unwrap_or(0)
                }
                AlignSpec::Expr(e) => self
                    .eval_const_expr(e)
                    .and_then(|v| v.as_u64())
                    .unwrap_or(0),
            };
            if a > 0 && a.is_power_of_two() {
                max_align = max_align.max(a);
            }
        }
        max_align
    }

    // ========================================================================
    // Types, records, enums, declarators
    // ========================================================================

    fn apply_qualifiers_checked(
        &mut self,
        base: TypeId,
        q: TypeQualifiers,
        span: &SourceSpan,
    ) -> TypeId {
        let mut ty = base;
        if q.is_restrict {
            if !self.types.is_ptr(ty) && !matches!(self.types.get(ty).kind, CTypeKind::Error) {
                self.diags.push_boxed(type_error(
                    "E-TYPE-RESTRICT-NON-PTR",
                    "`restrict` requires a pointer type",
                    span.clone(),
                    "remove `restrict` or declare a pointer type",
                ));
            } else {
                ty = self.types.qualify(ty, false, false, true);
            }
        }
        if q.is_const || q.is_volatile {
            ty = self.types.qualify(ty, q.is_const, q.is_volatile, false);
        }
        if q.is_atomic {
            let kind = self.types.get(ty).kind.clone();
            if matches!(kind, CTypeKind::Array { .. } | CTypeKind::Func { .. }) {
                self.diags.push_boxed(type_error(
                    "E-TYPE-ATOMIC-INVALID",
                    "`_Atomic` cannot qualify an array or function type",
                    span.clone(),
                    "apply `_Atomic` to a scalar, struct, union, or pointer type",
                ));
            } else if !matches!(kind, CTypeKind::Error) {
                let mut ct = self.types.get(ty).clone();
                ct.is_atomic = true;
                ty = self.types.intern(ct);
            }
        }
        ty
    }

    fn resolve_decl_specs(&mut self, specs: &DeclSpecs, allow_auto_type: bool) -> (TypeId, bool) {
        if !self.enter_depth(&specs.span) {
            return (CTypeArena::ERROR, false);
        }
        let res = self.resolve_decl_specs_inner(specs, allow_auto_type);
        self.leave_depth();
        res
    }

    fn resolve_decl_specs_inner(
        &mut self,
        specs: &DeclSpecs,
        allow_auto_type: bool,
    ) -> (TypeId, bool) {
        let mut has_void = false;
        let mut has_char = false;
        let mut has_short = false;
        let mut has_int = false;
        let mut long_count = 0u8;
        let mut has_float = false;
        let mut has_double = false;
        let mut has_signed = false;
        let mut has_unsigned = false;
        let mut has_bool = false;
        let mut has_complex = false;
        let mut has_int128 = false;
        let mut has_float128 = false;
        let mut has_auto_type = false;
        let mut explicit_ty: Option<TypeId> = None;

        for ts in &specs.type_specs {
            match ts {
                TypeSpec::Void => has_void = true,
                TypeSpec::Char => has_char = true,
                TypeSpec::Short => has_short = true,
                TypeSpec::Int => has_int = true,
                TypeSpec::Long => long_count = long_count.saturating_add(1),
                TypeSpec::Float | TypeSpec::Float32 => has_float = true,
                TypeSpec::Double | TypeSpec::Float64 | TypeSpec::Float32x => has_double = true,
                TypeSpec::Float16 | TypeSpec::Decimal32 => has_float = true,
                TypeSpec::Decimal64 => has_double = true,
                TypeSpec::Float128 | TypeSpec::Float64x | TypeSpec::Decimal128 => {
                    has_float128 = true
                }
                TypeSpec::Signed => has_signed = true,
                TypeSpec::Unsigned => has_unsigned = true,
                TypeSpec::Bool => has_bool = true,
                TypeSpec::Complex | TypeSpec::Imaginary => has_complex = true,
                TypeSpec::Int128 => has_int128 = true,
                TypeSpec::AutoType => has_auto_type = true,
                TypeSpec::BitInt(expr) => {
                    let bits = self
                        .eval_const_expr(expr)
                        .and_then(|v| v.as_u64())
                        .unwrap_or(32)
                        .max(1) as u32;
                    explicit_ty = Some(self.types.bit_int(bits, !has_unsigned));
                }
                TypeSpec::AtomicType(tn) => {
                    let inner = self.resolve_type_name(tn);
                    let q = TypeQualifiers {
                        is_atomic: true,
                        ..Default::default()
                    };
                    explicit_ty = Some(self.apply_qualifiers_checked(inner, q, &specs.span));
                }
                TypeSpec::Typeof(arg, unqual) => {
                    let raw_ty = match arg.as_ref() {
                        TypeofArg::Type(tn) => self.resolve_type_name(tn),
                        TypeofArg::Expr(e) => self.with_unevaluated(|s| s.check_expr_raw(e)),
                    };
                    explicit_ty = Some(if *unqual {
                        self.types.unqual(raw_ty)
                    } else {
                        raw_ty
                    });
                }
                TypeSpec::Record(rec) => {
                    let rid = self.check_record_def(rec);
                    explicit_ty = Some(self.types.record_type(rid));
                }
                TypeSpec::Enum(en) => {
                    let eid = self.check_enum_def(en);
                    explicit_ty = Some(self.types.enum_type(eid));
                }
                TypeSpec::TypedefName(name) => {
                    if let Some(&sym_id) = self.sym_scopes.lookup(name) {
                        let sym = &self.symbols[sym_id.0 as usize];
                        if sym.kind == SymbolKind::Typedef {
                            explicit_ty = Some(sym.ty);
                        } else {
                            self.emit_type_error(
                                format!("`{name}` does not name a type"),
                                specs.span.clone(),
                                "check that this identifier is a typedef name",
                            );
                            explicit_ty = Some(CTypeArena::ERROR);
                        }
                    } else {
                        self.emit_type_error(
                            format!("unknown type name `{name}`"),
                            specs.span.clone(),
                            "declare the typedef before using it",
                        );
                        explicit_ty = Some(CTypeArena::ERROR);
                    }
                }
            }
        }

        if has_signed && has_unsigned {
            self.emit_type_error(
                "cannot combine `signed` and `unsigned` type specifiers",
                specs.span.clone(),
                "specify at most one of `signed` or `unsigned`",
            );
        }
        if long_count > 2 {
            self.emit_type_error(
                "type specifier `long` specified more than twice",
                specs.span.clone(),
                "use at most `long long`",
            );
        }
        let base = if let Some(ty) = explicit_ty {
            if matches!(ts_bit_int(&specs.type_specs), Some(true)) && has_unsigned {
                if let CTypeKind::BitInt { bits, .. } = self.types.get(ty).kind {
                    self.types.bit_int(bits, false)
                } else {
                    ty
                }
            } else {
                ty
            }
        } else if has_auto_type && allow_auto_type {
            CTypeArena::ERROR
        } else if has_void {
            CTypeArena::VOID
        } else if has_bool {
            CTypeArena::BOOL
        } else if has_char {
            if has_signed {
                CTypeArena::SCHAR
            } else if has_unsigned {
                CTypeArena::UCHAR
            } else {
                CTypeArena::CHAR
            }
        } else if has_int128 {
            if has_unsigned {
                CTypeArena::UINT128
            } else {
                CTypeArena::INT128
            }
        } else if has_float128 {
            if has_complex {
                CTypeArena::COMPLEX_LONG_DOUBLE
            } else {
                CTypeArena::FLOAT128
            }
        } else if has_double {
            if long_count >= 1 {
                if has_complex {
                    CTypeArena::COMPLEX_LONG_DOUBLE
                } else {
                    CTypeArena::LONG_DOUBLE
                }
            } else if has_complex {
                CTypeArena::COMPLEX_DOUBLE
            } else {
                CTypeArena::DOUBLE
            }
        } else if has_float {
            if has_complex {
                CTypeArena::COMPLEX_FLOAT
            } else {
                CTypeArena::FLOAT
            }
        } else if has_short {
            if has_unsigned {
                CTypeArena::USHORT
            } else {
                CTypeArena::SHORT
            }
        } else if long_count >= 2 {
            if has_unsigned {
                CTypeArena::ULLONG
            } else {
                CTypeArena::LLONG
            }
        } else if long_count == 1 {
            if has_unsigned {
                CTypeArena::ULONG
            } else {
                CTypeArena::LONG
            }
        } else if has_unsigned {
            CTypeArena::UINT
        } else if has_signed || has_int {
            CTypeArena::INT
        } else {
            // Implicit int (C89 / K&R headers) or missing specifier
            CTypeArena::INT
        };

        let qualified = self.apply_qualifiers_checked(base, specs.quals, &specs.span);
        (qualified, has_auto_type)
    }

    fn resolve_declarator_type(
        &mut self,
        base: TypeId,
        decl: Option<&Declarator>,
        is_param: bool,
    ) -> TypeId {
        let Some(d) = decl else {
            return if is_param {
                match self.types.get(base).kind.clone() {
                    CTypeKind::Array { elem, .. } => self.types.ptr_to(elem),
                    CTypeKind::Func { .. } => self.types.ptr_to(base),
                    _ => base,
                }
            } else {
                base
            };
        };
        if !self.enter_depth(&d.span) {
            return CTypeArena::ERROR;
        }
        // `derived` is ordered inside-out (first applies directly to identifier).
        // Apply from outermost to innermost to construct the C type.
        let mut ty = base;
        let mut derived_depth = 0usize;
        for step in d.derived.iter().rev() {
            derived_depth += 1;
            if derived_depth > MAX_SEMA_DEPTH {
                self.diags.push_boxed(bind_error(
                    "E-C-DEPTH-01",
                    format!("declarator nesting depth exceeded maximum ({MAX_SEMA_DEPTH})"),
                    d.span.clone(),
                    "simplify deeply nested pointer/array/function declarators",
                ));
                self.leave_depth();
                return CTypeArena::ERROR;
            }
            match step {
                DerivedDecl::Pointer(q, _) => {
                    let ptr = self.types.ptr_to(ty);
                    ty = self.apply_qualifiers_checked(ptr, *q, &d.span);
                }
                DerivedDecl::Array(arr) => {
                    let len = if let Some(sz_expr) = &arr.size {
                        self.eval_const_expr(sz_expr).and_then(|v| v.as_u64())
                    } else {
                        None
                    };
                    ty = self.types.array_of(ty, len);
                }
                DerivedDecl::Func(plist) => {
                    ty = self.resolve_func_type(ty, plist, &d.span);
                }
                DerivedDecl::IdentList(names) => {
                    let params = vec![CTypeArena::INT; names.len()];
                    ty = self.types.func_type(ty, params, false);
                }
            }
        }
        self.leave_depth();
        if is_param {
            match self.types.get(ty).kind.clone() {
                CTypeKind::Array { elem, .. } => self.types.ptr_to(elem),
                CTypeKind::Func { .. } => self.types.ptr_to(ty),
                _ => ty,
            }
        } else {
            ty
        }
    }

    fn resolve_func_type(&mut self, ret: TypeId, plist: &ParamList, span: &SourceSpan) -> TypeId {
        if !self.enter_depth(span) {
            return CTypeArena::ERROR;
        }
        if plist.params.is_empty() {
            self.leave_depth();
            return self.types.func_type(ret, Vec::new(), plist.variadic);
        }
        // `(void)` denotes zero parameters in C.
        if plist.params.len() == 1
            && plist.params[0].declarator.is_none()
            && plist.params[0].specs.type_specs == [TypeSpec::Void]
        {
            self.leave_depth();
            return self.types.func_type(ret, Vec::new(), false);
        }
        let mut param_tys = Vec::with_capacity(plist.params.len());
        for p in &plist.params {
            let (pbase, _) = self.resolve_decl_specs(&p.specs, false);
            let pty = self.resolve_declarator_type(pbase, p.declarator.as_ref(), true);
            param_tys.push(pty);
        }
        self.leave_depth();
        self.types.func_type(ret, param_tys, plist.variadic)
    }

    fn resolve_type_name(&mut self, tn: &TypeName) -> TypeId {
        if !self.enter_depth(&tn.span) {
            return CTypeArena::ERROR;
        }
        let (base, _) = self.resolve_decl_specs(&tn.specs, false);
        let mut ty = self.resolve_declarator_type(base, tn.declarator.as_ref(), false);
        let attrs = self.parse_attrs(&tn.specs.attrs);
        if let Some(mode) = attrs.mode.as_deref() {
            if let Some(mapped) = self.types.apply_mode_attr(ty, mode) {
                ty = mapped;
            }
        }
        if let Some(slot) = self.type_name_types.get_mut(tn.type_name_id) {
            *slot = ty;
        }
        self.leave_depth();
        ty
    }

    fn check_record_def(&mut self, rec: &RecordDef) -> RecordId {
        let is_def = rec.items.is_some();
        let mut duplicate_def = false;
        let rid = if let Some(tag) = &rec.tag {
            let existing = if is_def {
                self.tag_scopes.lookup_in_current(tag).copied()
            } else {
                self.tag_scopes.lookup(tag).copied()
            };
            match existing {
                Some(TagId::Record(existing_rid)) => {
                    if self.types.record(existing_rid).kind != rec.kind {
                        self.emit_type_error(
                            format!("`{tag}` defined as a different kind of tag"),
                            rec.span.clone(),
                            "use matching `struct`/`union` tag keywords",
                        );
                    } else if is_def && self.types.record(existing_rid).complete {
                        self.emit_type_error(
                            format!("redefinition of `{tag}`"),
                            rec.span.clone(),
                            "remove the duplicate struct/union definition",
                        );
                        duplicate_def = true;
                    }
                    existing_rid
                }
                Some(TagId::Enum(_)) => {
                    self.emit_type_error(
                        format!("`{tag}` redeclared as a different kind of tag"),
                        rec.span.clone(),
                        "rename the tag to avoid colliding with the enum",
                    );
                    self.types.define_record(Some(tag.clone()), rec.kind)
                }
                None => {
                    let new_rid = self.types.define_record(Some(tag.clone()), rec.kind);
                    self.tag_scopes.define(tag.clone(), TagId::Record(new_rid));
                    new_rid
                }
            }
        } else {
            self.types.define_record(None, rec.kind)
        };

        if let Some(slot) = self.record_ids.get_mut(rec.record_id) {
            *slot = Some(rid);
        }

        if let Some(items) = &rec.items {
            if duplicate_def {
                return rid;
            }
            if !self.enter_depth(&rec.span) {
                return rid;
            }
            let attr_info = self.parse_attrs(&rec.attrs);
            let pack_align = self.pack_for_record(rec.record_id);
            let mut field_inputs = Vec::new();
            let mut has_any_field_decl = false;

            for item in items {
                match item {
                    RecordItem::StaticAssert(sa) => self.check_static_assert(sa),
                    RecordItem::Field(field) => {
                        has_any_field_decl = true;
                        self.collect_record_field(field, &mut field_inputs);
                    }
                }
            }

            if !has_any_field_decl && !self.config.standard.is_gnu() {
                self.diags.push_boxed(type_error(
                    "E-TYPE-EMPTY-STRUCT",
                    "empty struct/union is not permitted in strict ISO C",
                    rec.span.clone(),
                    "add at least one member or compile in GNU mode",
                ));
            } else {
                let is_struct = self.types.record(rid).kind == crate::c_v2::RecordKind::Struct;
                let mut seen_names: BTreeSet<String> = BTreeSet::new();
                let mut named_count = 0usize;
                let total_fields = field_inputs.len();
                for (idx, fi) in field_inputs.iter().enumerate() {
                    if let Some(ref fname) = fi.name {
                        if !seen_names.insert(fname.clone()) {
                            self.diags.push_boxed(type_error(
                                "E-TYPE-STRUCT-FIELD",
                                format!("duplicate member `{fname}` in struct/union"),
                                rec.span.clone(),
                                "rename or remove the duplicate member",
                            ));
                        }
                        named_count += 1;
                    }
                    let unqual_ty = self.types.unqual(fi.ty);
                    if let Some(bw) = fi.bit_width {
                        let max_bits = match self.types.get(unqual_ty).kind {
                            CTypeKind::Bool => 1u64,
                            _ => self.types.sizeof(fi.ty).unwrap_or(0).saturating_mul(8),
                        };
                        if max_bits == 0 || u64::from(bw) > max_bits {
                            self.diags.push_boxed(type_error(
                                "E-TYPE-BITFIELD",
                                format!(
                                    "bit-field width {bw} exceeds backing type width {max_bits}"
                                ),
                                rec.span.clone(),
                                format!("use a bit-field width <= {max_bits}"),
                            ));
                        }
                    }
                    let is_fam = matches!(
                        self.types.get(unqual_ty).kind,
                        CTypeKind::Array { len: None, .. }
                    );
                    if is_fam {
                        let valid_fam = is_struct && idx + 1 == total_fields && named_count >= 2;
                        if !valid_fam && !self.config.standard.is_gnu() {
                            self.diags.push_boxed(type_error(
                                "E-TYPE-FLEX-ARRAY",
                                "flexible array member must be the last member of a struct with at least one named member",
                                rec.span.clone(),
                                "place the flexible array member last after at least one named member",
                            ));
                        }
                    } else if !matches!(self.types.get(fi.ty).kind, CTypeKind::Error)
                        && !self.types.is_complete(fi.ty)
                    {
                        self.diags.push_boxed(type_error(
                            "E-TYPE-STRUCT-FIELD",
                            "struct/union member has incomplete type",
                            rec.span.clone(),
                            "use a complete member type or a pointer to an incomplete type",
                        ));
                    }
                }
            }

            self.types.set_record_body_with_pack(
                rid,
                field_inputs,
                attr_info.packed,
                attr_info.min_align,
                attr_info.transparent_union,
                pack_align,
            );
            const MAX_AGGREGATE_BYTES: u64 = 16 * 1024 * 1024;
            let rec_size = self.types.record(rid).size;
            if rec_size > MAX_AGGREGATE_BYTES {
                self.diags.push_boxed(Diagnostic::user_source_with_span(
                    "E-IR-AGGREGATE-SIZE",
                    "type_check",
                    format!(
                        "by-value aggregate exceeds the 16 MiB ({MAX_AGGREGATE_BYTES}-byte) limit (got {rec_size} bytes)"
                    ),
                    rec.span.clone(),
                    "allocate large buffers dynamically on the heap or reduce the array/struct size below 16 MiB",
                ));
            }
            self.leave_depth();
        }

        rid
    }

    fn collect_record_field(&mut self, field: &FieldDecl, out: &mut Vec<FieldLayoutInput>) {
        let (base_ty, _) = self.resolve_decl_specs(&field.specs, false);
        let mut spec_attrs = self.parse_attrs(&field.specs.attrs);
        let field_decl_attrs = self.parse_attrs(&field.attrs);
        Self::merge_attr_info(&mut spec_attrs, field_decl_attrs);
        let spec_align = self.eval_align_specs(&field.specs.aligns);
        spec_attrs.min_align = spec_attrs.min_align.max(spec_align);

        if field.declarators.is_empty() {
            // Only untagged struct/union specifiers declare anonymous members (C11 §6.7.2.1p13).
            if let CTypeKind::Record(rid) = self.types.get(base_ty).kind {
                if self.types.record(rid).tag.is_none() {
                    out.push(FieldLayoutInput {
                        name: None,
                        ty: base_ty,
                        bit_width: None,
                        min_align: spec_attrs.min_align,
                        packed: spec_attrs.packed,
                    });
                }
            }
            return;
        }

        for fd in &field.declarators {
            let mut fty = self.resolve_declarator_type(base_ty, fd.declarator.as_ref(), false);
            let mut fattrs = AttrInfo::default();
            Self::merge_attr_info(&mut fattrs, self.parse_attrs(&field.specs.attrs));
            Self::merge_attr_info(&mut fattrs, self.parse_attrs(&field.attrs));
            if let Some(d) = &fd.declarator {
                Self::merge_attr_info(&mut fattrs, self.parse_attrs(&d.attrs));
            }
            Self::merge_attr_info(&mut fattrs, self.parse_attrs(&fd.attrs));
            fattrs.min_align = fattrs.min_align.max(spec_align);

            if let Some(mode) = fattrs.mode.as_deref() {
                if let Some(mapped) = self.types.apply_mode_attr(fty, mode) {
                    fty = mapped;
                }
            }
            let name = fd.declarator.as_ref().and_then(|d| d.name.clone());
            let bit_width = fd
                .bit_width
                .as_ref()
                .and_then(|bw| self.eval_const_expr(bw))
                .and_then(|v| v.as_u64())
                .map(|w| w as u32);
            out.push(FieldLayoutInput {
                name,
                ty: fty,
                bit_width,
                min_align: fattrs.min_align,
                packed: fattrs.packed,
            });
        }
    }

    fn check_enum_def(&mut self, en: &EnumDef) -> EnumId {
        let is_def = en.variants.is_some();
        let mut duplicate_def = false;
        let eid = if let Some(tag) = &en.tag {
            let existing = if is_def {
                self.tag_scopes.lookup_in_current(tag).copied()
            } else {
                self.tag_scopes.lookup(tag).copied()
            };
            match existing {
                Some(TagId::Enum(existing_eid)) => {
                    if is_def && self.types.enum_info(existing_eid).complete {
                        self.emit_type_error(
                            format!("redefinition of enum `{tag}`"),
                            en.span.clone(),
                            "remove the duplicate enum definition",
                        );
                        duplicate_def = true;
                    }
                    existing_eid
                }
                Some(TagId::Record(_)) => {
                    self.emit_type_error(
                        format!("`{tag}` redeclared as a different kind of tag"),
                        en.span.clone(),
                        "rename the enum tag",
                    );
                    self.types.define_enum(Some(tag.clone()), CTypeArena::INT)
                }
                None => {
                    let new_eid = self.types.define_enum(Some(tag.clone()), CTypeArena::INT);
                    self.tag_scopes.define(tag.clone(), TagId::Enum(new_eid));
                    new_eid
                }
            }
        } else {
            self.types.define_enum(None, CTypeArena::INT)
        };

        if let Some(slot) = self.enum_ids.get_mut(en.enum_id) {
            *slot = Some(eid);
        }

        let explicit_underlying = en
            .underlying
            .as_deref()
            .map(|tn| self.resolve_type_name(tn));

        if let Some(variants) = &en.variants {
            if duplicate_def {
                return eid;
            }
            let attr_info = self.parse_attrs(&en.attrs);
            let mut next_val: i128 = 0;
            let mut min_v: i128 = 0;
            let mut max_v: i128 = 0;
            let mut first = true;
            let mut map = BTreeMap::new();

            for v in variants {
                let (val, explicit_ty) = if let Some(expr) = &v.value {
                    match self.eval_const_typed(expr) {
                        Some((cv, cty)) => {
                            let iv = match cv {
                                ConstVal::Int(i) => i,
                                ConstVal::UInt(u) => u as i128,
                                ConstVal::Float(_) => next_val,
                            };
                            (iv, Some(cty))
                        }
                        None => {
                            self.emit_sema_error(
                                format!(
                                    "enumerator value for `{}` is not an integer constant",
                                    v.name
                                ),
                                expr.span.clone(),
                                "use an integer constant expression",
                            );
                            (next_val, None)
                        }
                    }
                } else {
                    (next_val, None)
                };
                if first {
                    min_v = val;
                    max_v = val;
                    first = false;
                } else {
                    min_v = min_v.min(val);
                    max_v = max_v.max(val);
                }
                map.insert(v.name.clone(), val);
                next_val = val.saturating_add(1);

                // ISO C11 §6.7.2.2p3: enumerators enter scope immediately so subsequent
                // enumerators may reference them (e.g. `enum { A = 1, B = A + 1 }`).
                let const_ty = if let Some(u) = explicit_underlying {
                    u
                } else if val >= i128::from(i32::MIN) && val <= i128::from(i32::MAX) {
                    CTypeArena::INT
                } else if let Some(ety) = explicit_ty {
                    if self.types.is_int(ety) && self.types.int_rank(ety) >= 4 {
                        ety
                    } else {
                        self.pick_default_enum_type(val, val)
                    }
                } else {
                    self.pick_default_enum_type(val, val)
                };
                let sym_id = self.alloc_symbol(SymbolInfo {
                    id: SymbolId(0),
                    name: v.name.clone(),
                    kind: SymbolKind::EnumConst,
                    ty: const_ty,
                    storage: SymbolStorage::Static,
                    is_file_scope: self.is_file_scope(),
                    is_defined: true,
                    is_tentative: false,
                    is_inline: false,
                    is_gnu_inline: false,
                    is_noreturn: false,
                    is_thread_local: false,
                    is_weak: false,
                    is_used: false,
                    is_unused: true,
                    is_constructor: false,
                    is_destructor: false,
                    visibility: self.current_visibility(),
                    section: None,
                    alias_target: None,
                    cleanup_fn: None,
                    asm_label: None,
                    min_align: 0,
                    const_val: Some(val),
                    referenced: false,
                    span: v.span.clone(),
                });
                self.sym_scopes.define(v.name.clone(), sym_id);
            }

            let underlying = if let Some(u) = explicit_underlying {
                u
            } else if attr_info.packed {
                self.pick_packed_enum_type(min_v, max_v)
            } else {
                self.pick_default_enum_type(min_v, max_v)
            };

            let info = self.types.enum_mut(eid);
            info.underlying = underlying;
            info.variants = map;
            info.complete = true;
        } else if let Some(u) = explicit_underlying {
            self.types.enum_mut(eid).underlying = u;
        }

        eid
    }

    fn pick_packed_enum_type(&self, min_v: i128, max_v: i128) -> TypeId {
        if min_v >= 0 {
            if max_v <= i128::from(u8::MAX) {
                CTypeArena::UCHAR
            } else if max_v <= i128::from(u16::MAX) {
                CTypeArena::USHORT
            } else if max_v <= i128::from(u32::MAX) {
                CTypeArena::UINT
            } else if max_v <= i128::from(u64::MAX) {
                if self.config.target.pointer_width >= 8 {
                    CTypeArena::ULONG
                } else {
                    CTypeArena::ULLONG
                }
            } else {
                CTypeArena::UINT128
            }
        } else if min_v >= i128::from(i8::MIN) && max_v <= i128::from(i8::MAX) {
            CTypeArena::SCHAR
        } else if min_v >= i128::from(i16::MIN) && max_v <= i128::from(i16::MAX) {
            CTypeArena::SHORT
        } else if min_v >= i128::from(i32::MIN) && max_v <= i128::from(i32::MAX) {
            CTypeArena::INT
        } else if min_v >= i128::from(i64::MIN) && max_v <= i128::from(i64::MAX) {
            if self.config.target.pointer_width >= 8 {
                CTypeArena::LONG
            } else {
                CTypeArena::LLONG
            }
        } else {
            CTypeArena::INT128
        }
    }

    fn pick_default_enum_type(&self, min_v: i128, max_v: i128) -> TypeId {
        if min_v >= i128::from(i32::MIN) && max_v <= i128::from(i32::MAX) {
            CTypeArena::INT
        } else if min_v >= 0 && max_v <= i128::from(u32::MAX) {
            CTypeArena::UINT
        } else if min_v >= i128::from(i64::MIN) && max_v <= i128::from(i64::MAX) {
            if self.config.target.pointer_width >= 8 {
                CTypeArena::LONG
            } else {
                CTypeArena::LLONG
            }
        } else if min_v >= 0 && max_v <= i128::from(u64::MAX) {
            if self.config.target.pointer_width >= 8 {
                CTypeArena::ULONG
            } else {
                CTypeArena::ULLONG
            }
        } else if min_v >= 0 {
            CTypeArena::UINT128
        } else {
            CTypeArena::INT128
        }
    }

    // ========================================================================
    // Declarations & symbol merging
    // ========================================================================

    fn extract_storage(specs: &DeclSpecs, is_file_scope: bool) -> (SymbolStorage, bool) {
        let mut storage = if is_file_scope {
            SymbolStorage::Extern
        } else {
            SymbolStorage::Auto
        };
        let mut explicit = false;
        let mut tls = false;
        for sc in &specs.storage {
            match sc {
                StorageClass::Typedef => {
                    storage = SymbolStorage::Typedef;
                    explicit = true;
                }
                StorageClass::Static => {
                    storage = SymbolStorage::Static;
                    explicit = true;
                }
                StorageClass::Extern => {
                    storage = SymbolStorage::Extern;
                    explicit = true;
                }
                StorageClass::Register => {
                    storage = SymbolStorage::Register;
                    explicit = true;
                }
                StorageClass::Auto => {
                    storage = SymbolStorage::Auto;
                    explicit = true;
                }
                StorageClass::ThreadLocal => tls = true,
                StorageClass::Constexpr => {}
            }
        }
        // Distinguish implicit file-scope tentative definition (no `extern` keyword)
        // from explicit `extern` declaration by keeping `Extern` only when explicitly written.
        let eff = if is_file_scope && !explicit {
            SymbolStorage::Auto
        } else {
            storage
        };
        (eff, tls)
    }

    fn check_declaration(&mut self, decl: &Declaration, is_file_scope: bool) {
        let (base_ty, is_auto_type) = self.resolve_decl_specs(&decl.specs, !is_file_scope);
        let (storage, is_tls) = Self::extract_storage(&decl.specs, is_file_scope);
        let spec_attrs = self.parse_attrs(&decl.specs.attrs);
        let spec_align = self.eval_align_specs(&decl.specs.aligns);

        let mut first_sym = None;
        let mut all_syms = Vec::with_capacity(decl.declarators.len());
        for (decl_idx, id_decl) in decl.declarators.iter().enumerate() {
            let sym_id = self.check_init_declarator(
                decl,
                id_decl,
                base_ty,
                is_auto_type,
                storage,
                is_tls,
                &spec_attrs,
                spec_align,
                is_file_scope,
            );
            if let Some(sid) = sym_id {
                if self
                    .fn_pure_written_decls
                    .contains(&(decl.decl_id as u32, decl_idx))
                {
                    self.fn_pure_written_or_addr_taken.insert(sid);
                }
            }
            if first_sym.is_none() {
                first_sym = sym_id;
            }
            all_syms.push(sym_id);
        }
        if !all_syms.is_empty() {
            self.init_decl_symbols.insert(decl.decl_id as u32, all_syms);
        }
        if let Some(slot) = self.decl_symbols.get_mut(decl.decl_id) {
            *slot = first_sym;
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn check_init_declarator(
        &mut self,
        decl: &Declaration,
        id_decl: &InitDeclarator,
        base_ty: TypeId,
        is_auto_type: bool,
        storage: SymbolStorage,
        is_tls: bool,
        spec_attrs: &AttrInfo,
        spec_align: u64,
        is_file_scope: bool,
    ) -> Option<SymbolId> {
        let name = id_decl.declarator.name.clone()?;
        let mut attrs = AttrInfo::default();
        Self::merge_attr_info(&mut attrs, self.parse_attrs(&decl.specs.attrs));
        Self::merge_attr_info(&mut attrs, self.parse_attrs(&id_decl.declarator.attrs));
        for (idx, step) in id_decl.declarator.derived.iter().enumerate() {
            match step {
                DerivedDecl::Array(arr) => {
                    Self::merge_attr_info(&mut attrs, self.parse_attrs(&arr.attrs));
                }
                DerivedDecl::Pointer(_, pattrs) => {
                    let has_later_func = id_decl.declarator.derived[idx + 1..]
                        .iter()
                        .any(|d| matches!(d, DerivedDecl::Func(_) | DerivedDecl::IdentList(_)));
                    if has_later_func {
                        if matches!(
                            id_decl.declarator.derived.first(),
                            Some(DerivedDecl::Func(_) | DerivedDecl::IdentList(_))
                        ) {
                            continue;
                        }
                        let mut p_info = self.parse_attrs(pattrs);
                        p_info.noreturn = false;
                        Self::merge_attr_info(&mut attrs, p_info);
                    } else {
                        Self::merge_attr_info(&mut attrs, self.parse_attrs(pattrs));
                    }
                }
                _ => {}
            }
        }
        Self::merge_attr_info(&mut attrs, self.parse_attrs(&id_decl.attrs));
        attrs.min_align = attrs.min_align.max(spec_align).max(spec_attrs.min_align);

        let mut ty = self.resolve_declarator_type(base_ty, Some(&id_decl.declarator), false);
        if let Some(mode) = attrs.mode.as_deref() {
            if let Some(mapped) = self.types.apply_mode_attr(ty, mode) {
                ty = mapped;
            }
        }

        if is_auto_type {
            if let Some(Initializer::Expr(init_expr)) = &id_decl.init {
                let it = self.check_expr_decayed(init_expr);
                ty = self.types.unqual(it);
            } else {
                self.emit_type_error(
                    format!("`__auto_type` variable `{name}` requires a single initializer"),
                    id_decl.declarator.span.clone(),
                    "provide an initializer expression",
                );
            }
        }

        let is_func = matches!(self.types.get(ty).kind, CTypeKind::Func { .. });
        let kind = if storage == SymbolStorage::Typedef {
            SymbolKind::Typedef
        } else if is_func {
            SymbolKind::Func
        } else {
            SymbolKind::Var
        };

        // Validate GNU `cleanup(fn)` attribute on variables.
        let mut cleanup_name = None;
        if kind == SymbolKind::Var {
            if let Some((cb_name, cb_span)) = &attrs.cleanup_fn {
                if is_file_scope
                    || storage == SymbolStorage::Static
                    || storage == SymbolStorage::Extern
                {
                    self.emit_sema_error(
                        format!("`cleanup` attribute ignored on non-automatic variable `{name}`"),
                        cb_span.clone(),
                        "only automatic local variables may use `__attribute__((cleanup(...)))`",
                    );
                } else {
                    match self.sym_scopes.lookup(cb_name).copied() {
                        Some(cb_id) if self.symbols[cb_id.0 as usize].kind == SymbolKind::Func => {
                            self.symbols[cb_id.0 as usize].referenced = true;
                            cleanup_name = Some(cb_name.clone());
                        }
                        Some(_) => {
                            self.emit_sema_error(
                                format!("`cleanup` target `{cb_name}` is not a function"),
                                cb_span.clone(),
                                "specify a function taking a pointer to the variable type",
                            );
                        }
                        None => {
                            self.emit_sema_error(
                                format!("undeclared `cleanup` function `{cb_name}`"),
                                cb_span.clone(),
                                "declare the cleanup callback before referencing it",
                            );
                        }
                    }
                }
            }
        }

        let is_constexpr = decl.specs.storage.contains(&StorageClass::Constexpr);
        let is_tentative = is_file_scope
            && kind == SymbolKind::Var
            && id_decl.init.is_none()
            && storage != SymbolStorage::Extern
            && !is_func
            && matches!(
                self.types.get(ty).kind,
                CTypeKind::Record(_) | CTypeKind::Array { len: None, .. }
            );
        let is_defined = (kind == SymbolKind::Typedef)
            || (kind == SymbolKind::Var && id_decl.init.is_some())
            || (kind == SymbolKind::Var
                && is_file_scope
                && storage != SymbolStorage::Extern
                && !is_tentative)
            || (kind == SymbolKind::Var && !is_file_scope && storage != SymbolStorage::Extern);

        let visibility = attrs
            .visibility
            .unwrap_or_else(|| self.current_visibility());
        let asm_label = id_decl
            .asm_label
            .as_ref()
            .map(|s| String::from_utf8_lossy(&s.bytes).into_owned());

        // C11 §6.2.1p7: a variable declarator is in scope before its initializer.
        let is_gnu_self_init = self.config.standard.is_gnu()
            && !is_file_scope
            && !is_constexpr
            && kind == SymbolKind::Var
            && storage != SymbolStorage::Static
            && storage != SymbolStorage::Extern
            && matches!(&id_decl.init, Some(Initializer::Expr(e)) if {
                let mut cur = e;
                while let ExprKind::Paren(inner) = &cur.kind {
                    cur = inner;
                }
                matches!(&cur.kind, ExprKind::Ident(rhs_name) if rhs_name == &name)
            });

        let pre_sym_id = if !is_auto_type && kind == SymbolKind::Var {
            let id = self.define_or_merge_symbol(SymbolInfo {
                id: SymbolId(0),
                name: name.clone(),
                kind,
                ty,
                storage,
                is_file_scope,
                is_defined,
                is_tentative,
                is_inline: decl.specs.func_specs.is_inline,
                is_gnu_inline: attrs.gnu_inline,
                is_noreturn: decl.specs.func_specs.is_noreturn || attrs.noreturn,
                is_thread_local: is_tls,
                is_weak: attrs.weak,
                is_used: attrs.used,
                is_unused: attrs.unused,
                is_constructor: attrs.constructor,
                is_destructor: attrs.destructor,
                visibility,
                section: attrs.section.clone(),
                alias_target: attrs.alias_target.clone(),
                cleanup_fn: cleanup_name.clone(),
                asm_label: asm_label.clone(),
                min_align: attrs.min_align,
                const_val: None,
                referenced: false,
                span: id_decl.declarator.span.clone(),
            });
            if is_gnu_self_init && self.in_function {
                self.initialized_locals.insert(id);
            }
            Some(id)
        } else {
            None
        };

        let mut constexpr_val: Option<i128> = None;
        let mut init_is_null_ptr = false;
        // Handle initializer checking and array size completion.
        let mut init_failed = false;
        if let Some(init) = &id_decl.init {
            if is_file_scope {
                if let CTypeKind::Record(rid) = self.types.get(ty).kind {
                    if !self.types.record(rid).complete {
                        self.emit_type_error(
                            format!("variable `{name}` has incomplete type"),
                            id_decl.declarator.span.clone(),
                            "complete the struct/union definition before initializing it",
                        );
                        init_failed = true;
                    }
                }
            }
            if !is_auto_type && !init_failed {
                let init_target_ty = if let Some(id) = pre_sym_id {
                    self.symbols[id.0 as usize].ty
                } else {
                    ty
                };
                let (completed, ok) =
                    self.check_initializer(init_target_ty, init, &id_decl.declarator.span, &name);
                ty = completed;
                if !ok {
                    init_failed = true;
                }
            }
            if let Initializer::Expr(e) = init {
                if self.types.is_ptr(ty) && self.is_null_ptr_const(e) {
                    init_is_null_ptr = true;
                }
                if is_constexpr && !init_failed {
                    match self.eval_const_expr(e) {
                        Some(cv) => {
                            constexpr_val = cv.as_i128();
                        }
                        None => {
                            self.diags.push_boxed(type_error(
                                "E-C23-CONSTEXPR",
                                format!(
                                    "`constexpr` variable `{name}` initializer is not a constant expression"
                                ),
                                e.span.clone(),
                                "initialize `constexpr` objects with a compile-time constant expression",
                            ));
                            init_failed = true;
                        }
                    }
                }
            } else if is_constexpr {
                self.diags.push_boxed(type_error(
                    "E-C23-CONSTEXPR",
                    format!(
                        "`constexpr` variable `{name}` initializer is not a constant expression"
                    ),
                    id_decl.declarator.span.clone(),
                    "initialize `constexpr` objects with a compile-time constant expression",
                ));
                init_failed = true;
            }
        }

        let sym_id = if let Some(id) = pre_sym_id {
            if matches!(
                self.types.get(self.symbols[id.0 as usize].ty).kind,
                CTypeKind::Array { len: None, .. }
            ) && self.symbols[id.0 as usize].ty != ty
            {
                self.symbols[id.0 as usize].ty = ty;
            }
            if constexpr_val.is_some() {
                self.symbols[id.0 as usize].const_val = constexpr_val;
            }
            id
        } else {
            self.define_or_merge_symbol(SymbolInfo {
                id: SymbolId(0),
                name: name.clone(),
                kind,
                ty,
                storage,
                is_file_scope,
                is_defined,
                is_tentative,
                is_inline: decl.specs.func_specs.is_inline,
                is_gnu_inline: attrs.gnu_inline,
                is_noreturn: decl.specs.func_specs.is_noreturn || attrs.noreturn,
                is_thread_local: is_tls,
                is_weak: attrs.weak,
                is_used: attrs.used,
                is_unused: attrs.unused,
                is_constructor: attrs.constructor,
                is_destructor: attrs.destructor,
                visibility,
                section: attrs.section,
                alias_target: attrs.alias_target,
                cleanup_fn: cleanup_name,
                asm_label,
                min_align: attrs.min_align,
                const_val: constexpr_val,
                referenced: false,
                span: id_decl.declarator.span.clone(),
            })
        };

        if is_constexpr {
            self.constexpr_syms.insert(sym_id);
        }
        if attrs.nodiscard {
            self.nodiscard_syms.insert(sym_id);
        }
        if attrs.deprecated {
            self.deprecated_syms.insert(sym_id);
        }

        if is_tentative {
            self.tentative_spans
                .insert(sym_id, id_decl.declarator.span.clone());
            self.pending_tentative.push(TentativeEntry {
                sym_id,
                span: id_decl.declarator.span.clone(),
            });
        }

        if init_failed && !is_file_scope {
            self.poisoned_locals.insert(sym_id);
        }
        if !is_file_scope
            && kind == SymbolKind::Var
            && storage != SymbolStorage::Extern
            && self.in_function
        {
            self.current_fn_locals.push(sym_id);
            if id_decl.init.is_some()
                || storage == SymbolStorage::Static
                || matches!(
                    self.types.get(ty).kind,
                    CTypeKind::Array { .. } | CTypeKind::Record(_)
                )
            {
                self.initialized_locals.insert(sym_id);
            }
            if id_decl.init.is_some() {
                self.written_locals.insert(sym_id);
                if let Some(Initializer::Expr(init_e)) = &id_decl.init {
                    self.record_const_local(sym_id, init_e, ty);
                } else {
                    self.const_locals.remove(&sym_id);
                }
            }
            if init_is_null_ptr {
                self.null_ptr_locals.insert(sym_id);
            }
        }

        Some(sym_id)
    }

    fn define_or_merge_symbol(&mut self, incoming: SymbolInfo) -> SymbolId {
        self.define_or_merge_symbol_inner(incoming, false)
    }

    fn define_or_merge_symbol_at_file_scope(&mut self, mut incoming: SymbolInfo) -> SymbolId {
        incoming.is_file_scope = true;
        self.define_or_merge_symbol_inner(incoming, true)
    }

    fn define_or_merge_symbol_inner(
        &mut self,
        incoming: SymbolInfo,
        force_file_scope: bool,
    ) -> SymbolId {
        let name = incoming.name.clone();
        let is_block_extern = !force_file_scope
            && !incoming.is_file_scope
            && incoming.storage == SymbolStorage::Extern;
        let existing_id = if force_file_scope {
            self.sym_scopes.root().and_then(|r| r.get(&name).copied())
        } else if incoming.is_file_scope {
            self.sym_scopes.lookup_in_current(&name).copied()
        } else if is_block_extern {
            self.sym_scopes.root().and_then(|r| r.get(&name).copied())
        } else {
            None
        };

        if let Some(eid) = existing_id {
            let ex = self.symbols[eid.0 as usize].clone();
            // Conflicting symbol kinds (e.g. function vs variable, typedef vs variable).
            if ex.kind != incoming.kind {
                self.emit_type_error(
                    format!("redefinition of `{name}` as a different kind of symbol"),
                    incoming.span.clone(),
                    "rename one of the conflicting declarations",
                );
                if is_block_extern {
                    self.sym_scopes.define(name, eid);
                }
                return eid;
            }
            // Typedef redeclarations must have compatible types (C11 §6.7p3).
            if ex.kind == SymbolKind::Typedef {
                if !self.types.types_compatible(ex.ty, incoming.ty)
                    && !matches!(self.types.get(ex.ty).kind, CTypeKind::Error)
                    && !matches!(self.types.get(incoming.ty).kind, CTypeKind::Error)
                {
                    self.emit_type_error(
                        format!("typedef redefinition with different types for `{name}`"),
                        incoming.span.clone(),
                        "ensure duplicate typedefs refer to compatible types",
                    );
                }
                return eid;
            }
            if matches!(ex.kind, SymbolKind::Var | SymbolKind::Func) {
                let merged_ty = self.merge_types(ex.ty, incoming.ty, &incoming.span, &name);
                if is_block_extern {
                    self.symbols[eid.0 as usize].ty = merged_ty;
                    self.sym_scopes.define(name, eid);
                    return eid;
                }
                // ISO C11 §6.2.2p4 / §6.2.2p7: `static` after non-static declaration is invalid.
                if ex.storage != SymbolStorage::Static && incoming.storage == SymbolStorage::Static
                {
                    self.emit_type_error(
                        format!("static declaration of `{name}` follows non-static declaration"),
                        incoming.span.clone(),
                        "add `static` to the earlier declaration or remove it here",
                    );
                }
                let sym = &mut self.symbols[eid.0 as usize];
                sym.ty = merged_ty;
                if incoming.is_defined {
                    sym.is_defined = true;
                    sym.is_tentative = false;
                } else if incoming.is_tentative && !sym.is_defined {
                    sym.is_tentative = true;
                    sym.span = incoming.span.clone();
                }
                sym.is_inline |= incoming.is_inline;
                sym.is_gnu_inline |= incoming.is_gnu_inline;
                sym.is_noreturn |= incoming.is_noreturn;
                sym.is_thread_local |= incoming.is_thread_local;
                sym.is_weak |= incoming.is_weak;
                sym.is_used |= incoming.is_used;
                sym.is_unused |= incoming.is_unused;
                sym.is_constructor |= incoming.is_constructor;
                sym.is_destructor |= incoming.is_destructor;
                if incoming.visibility != Visibility::Default {
                    sym.visibility = incoming.visibility;
                }
                if incoming.section.is_some() {
                    sym.section = incoming.section;
                }
                if incoming.alias_target.is_some() {
                    sym.alias_target = incoming.alias_target;
                }
                if incoming.asm_label.is_some() {
                    sym.asm_label = incoming.asm_label;
                }
                sym.min_align = sym.min_align.max(incoming.min_align);
                return eid;
            }
        }

        let id = self.alloc_symbol(incoming);
        if force_file_scope {
            if let Some(root) = self.sym_scopes.root_mut() {
                root.insert(name, id);
            }
        } else {
            self.sym_scopes.define(name, id);
        }
        id
    }

    fn merge_types(&mut self, a: TypeId, b: TypeId, span: &SourceSpan, name: &str) -> TypeId {
        if a == b || matches!(self.types.get(a).kind, CTypeKind::Error) {
            return b;
        }
        if matches!(self.types.get(b).kind, CTypeKind::Error) {
            return a;
        }
        match (
            self.types.get(a).kind.clone(),
            self.types.get(b).kind.clone(),
        ) {
            (CTypeKind::Array { elem: ea, len: la }, CTypeKind::Array { elem: eb, len: lb }) => {
                if self.types.types_compatible(ea, eb) {
                    let len = la.or(lb);
                    self.types.array_of(ea, len)
                } else {
                    self.emit_type_error(
                        format!("conflicting array types for `{name}`"),
                        span.clone(),
                        "ensure all declarations have compatible element types",
                    );
                    b
                }
            }
            (
                CTypeKind::Func {
                    ret: ra,
                    params: pa,
                    variadic: va,
                },
                CTypeKind::Func {
                    ret: rb,
                    params: pb,
                    variadic: vb,
                },
            ) => {
                if pa.is_empty() && !va && !pb.is_empty() {
                    return self.types.func_type(rb, pb, vb);
                }
                if pb.is_empty() && !vb && !pa.is_empty() {
                    return self.types.func_type(ra, pa, va);
                }
                if self.types.types_compatible(a, b) {
                    a
                } else {
                    self.emit_type_error(
                        format!("conflicting types for function `{name}`"),
                        span.clone(),
                        "match the prototype parameter and return types",
                    );
                    a
                }
            }
            _ => {
                if self.types.types_compatible(a, b) {
                    a
                } else {
                    self.emit_type_error(
                        format!("conflicting types for `{name}`"),
                        span.clone(),
                        "ensure all declarations of this symbol have compatible types",
                    );
                    a
                }
            }
        }
    }

    fn check_initializer(
        &mut self,
        target_ty: TypeId,
        init: &Initializer,
        span: &SourceSpan,
        name: &str,
    ) -> (TypeId, bool) {
        if !self.enter_depth(span) {
            return (target_ty, false);
        }
        let res = self.check_initializer_inner(target_ty, init, span, name);
        self.leave_depth();
        res
    }

    fn check_initializer_inner(
        &mut self,
        target_ty: TypeId,
        init: &Initializer,
        _span: &SourceSpan,
        _name: &str,
    ) -> (TypeId, bool) {
        match init {
            Initializer::Expr(expr) => {
                if let (CTypeKind::Array { elem, len: None }, ExprKind::Str(parts)) =
                    (self.types.get(target_ty).kind.clone(), &expr.kind)
                {
                    let total_units = string_code_unit_count(parts);
                    let ty = self.types.array_of(elem, Some(total_units + 1));
                    let _ = self.check_expr_raw(expr);
                    return (ty, true);
                }
                let rhs_ty = self.check_expr_decayed(expr);
                let ok = self.check_assignable(target_ty, rhs_ty, expr, &expr.span);
                if (self.types.is_int(rhs_ty) || self.types.is_float(rhs_ty))
                    && !self.const_values.contains_key(&(expr.expr_id as u32))
                {
                    if let Some((val, _)) = self.eval_const_inner(expr) {
                        self.const_values.insert(expr.expr_id as u32, val);
                    }
                }
                (target_ty, ok)
            }
            Initializer::List(items, _) => {
                // Handle `char s[] = { "hello" };` (braced string literal for incomplete array).
                if let CTypeKind::Array { elem, len: None } = self.types.get(target_ty).kind.clone()
                {
                    if items.len() == 1 && items[0].designators.is_empty() {
                        if let Initializer::Expr(expr) = &items[0].init {
                            if let ExprKind::Str(parts) = &expr.kind {
                                if self.types.is_int(elem) {
                                    let total_units = string_code_unit_count(parts);
                                    let ty = self.types.array_of(elem, Some(total_units + 1));
                                    let _ = self.check_expr_raw(expr);
                                    return (ty, true);
                                }
                            }
                        }
                    }
                }

                let mut max_idx = 0u64;
                let mut cur_idx = 0u64;
                let mut cur_field_idx = 0usize;
                let mut all_ok = true;
                let is_array = matches!(self.types.get(target_ty).kind, CTypeKind::Array { .. });

                for item in items {
                    let elem_ty = if !item.designators.is_empty() {
                        let mut active_ty = target_ty;
                        let mut designator_ok = true;
                        for (di, des) in item.designators.iter().enumerate() {
                            match des {
                                crate::c_v2::Designator::Index(idx_e, dspan) => {
                                    match self.eval_const_expr(idx_e) {
                                        Some(cv) => {
                                            if let Some(iv) = cv.as_i128() {
                                                if iv < 0 {
                                                    self.emit_type_error(
                                                        "array designator index must be non-negative",
                                                        dspan.clone(),
                                                        "use a non-negative integer constant index",
                                                    );
                                                    designator_ok = false;
                                                    all_ok = false;
                                                } else {
                                                    let u = iv as u64;
                                                    if di == 0 {
                                                        cur_idx = u;
                                                    }
                                                }
                                            } else {
                                                designator_ok = false;
                                                all_ok = false;
                                            }
                                        }
                                        None => {
                                            designator_ok = false;
                                            all_ok = false;
                                        }
                                    }
                                    active_ty = match self.types.get(active_ty).kind.clone() {
                                        CTypeKind::Array { elem, .. } => elem,
                                        _ => CTypeArena::ERROR,
                                    };
                                }
                                crate::c_v2::Designator::IndexRange(lo_e, hi_e, dspan) => {
                                    let lo_v = self.eval_const_expr(lo_e).and_then(|v| v.as_i128());
                                    let hi_v = self.eval_const_expr(hi_e).and_then(|v| v.as_i128());
                                    match (lo_v, hi_v) {
                                        (Some(lo), Some(hi)) if lo >= 0 && hi >= lo => {
                                            if di == 0 {
                                                cur_idx = hi as u64;
                                            }
                                        }
                                        _ => {
                                            self.emit_type_error(
                                                "invalid array designator range",
                                                dspan.clone(),
                                                "ensure range bounds are non-negative with lo <= hi",
                                            );
                                            designator_ok = false;
                                            all_ok = false;
                                        }
                                    }
                                    active_ty = match self.types.get(active_ty).kind.clone() {
                                        CTypeKind::Array { elem, .. } => elem,
                                        _ => CTypeArena::ERROR,
                                    };
                                }
                                crate::c_v2::Designator::Field(fname, dspan) => {
                                    if let CTypeKind::Record(rid) = self.types.get(active_ty).kind {
                                        if let Some(found) = self.types.lookup_field(rid, fname) {
                                            if di == 0 {
                                                if let Some(&top_idx) = found.path.first() {
                                                    cur_field_idx = top_idx;
                                                }
                                            }
                                            active_ty = found.ty;
                                        } else {
                                            if self.types.record(rid).complete {
                                                self.emit_type_error(
                                                    format!("record has no member named `{fname}`"),
                                                    dspan.clone(),
                                                    "check the field name on the struct/union",
                                                );
                                            }
                                            active_ty = CTypeArena::ERROR;
                                            designator_ok = false;
                                            all_ok = false;
                                        }
                                    } else {
                                        self.emit_type_error(
                                            format!("field designator `.{fname}` used on non-record type"),
                                            dspan.clone(),
                                            "use a field designator only on a struct or union",
                                        );
                                        active_ty = CTypeArena::ERROR;
                                        designator_ok = false;
                                        all_ok = false;
                                    }
                                }
                            }
                        }
                        if designator_ok {
                            active_ty
                        } else {
                            CTypeArena::ERROR
                        }
                    } else {
                        match self.types.get(target_ty).kind.clone() {
                            CTypeKind::Array { elem, .. } => elem,
                            CTypeKind::Record(rid) => {
                                let fields = self.types.record(rid).fields.clone();
                                if cur_field_idx < fields.len() {
                                    fields[cur_field_idx].ty
                                } else {
                                    CTypeArena::ERROR
                                }
                            }
                            _ => target_ty,
                        }
                    };

                    match &item.init {
                        Initializer::Expr(e) => {
                            let rhs_ty = self.check_expr_decayed(e);
                            let elem_is_record =
                                matches!(self.types.get(elem_ty).kind, CTypeKind::Record(_));
                            let rhs_is_record =
                                matches!(self.types.get(rhs_ty).kind, CTypeKind::Record(_));
                            // Allow brace elision for scalar initializing a record member,
                            // but always reject mismatched records or record-to-scalar.
                            if !(elem_is_record && !rhs_is_record)
                                && !self.check_assignable(elem_ty, rhs_ty, e, &e.span)
                            {
                                all_ok = false;
                            }
                        }
                        Initializer::List(..) => {
                            let (_, ok) =
                                self.check_initializer(elem_ty, &item.init, &item.span, "");
                            all_ok &= ok;
                        }
                    }

                    if is_array {
                        if let CTypeKind::Array {
                            elem,
                            len: Some(arr_len),
                        } = self.types.get(target_ty).kind
                        {
                            let elem_u = self.types.unqual(elem);
                            let is_braced = matches!(item.init, Initializer::List(..));
                            let elem_is_agg = matches!(
                                self.types.get(elem_u).kind,
                                CTypeKind::Array { .. } | CTypeKind::Record(_)
                            );
                            if cur_idx >= arr_len && (is_braced || !elem_is_agg) {
                                self.diags.push_boxed(type_error(
                                    "E-TYPE-ARRAY-INIT",
                                    format!(
                                        "excess elements in array initializer (array length is {arr_len})"
                                    ),
                                    item.span.clone(),
                                    format!(
                                        "provide at most {arr_len} element(s) or omit the array bound"
                                    ),
                                ));
                                all_ok = false;
                            }
                        }
                        match cur_idx.checked_add(1) {
                            Some(next) => {
                                cur_idx = next;
                                max_idx = max_idx.max(next);
                            }
                            None => {
                                self.emit_type_error(
                                    "array designator index overflows addressable array size",
                                    item.span.clone(),
                                    "use a smaller array index constant",
                                );
                                max_idx = u64::MAX;
                                all_ok = false;
                            }
                        }
                    } else if let CTypeKind::Record(rid) = self.types.get(target_ty).kind {
                        if self.types.record(rid).kind == crate::c_v2::RecordKind::Struct {
                            cur_field_idx = cur_field_idx.saturating_add(1);
                        }
                    }
                }
                if let CTypeKind::Array { elem, len: None } = self.types.get(target_ty).kind.clone()
                {
                    (self.types.array_of(elem, Some(max_idx.max(1))), all_ok)
                } else {
                    (target_ty, all_ok)
                }
            }
        }
    }

    fn resolve_label_key(&self, name: &str) -> String {
        for scope in self.local_label_scopes.iter().rev() {
            if let Some(key) = scope.get(name) {
                return key.clone();
            }
        }
        name.to_owned()
    }

    fn eval_null_ptr_int_const(&mut self, expr: &Expr, depth: usize) -> Option<(ConstVal, TypeId)> {
        if depth > MAX_SEMA_DEPTH {
            return None;
        }
        let next = depth + 1;
        match &expr.kind {
            ExprKind::Paren(inner) => self.eval_null_ptr_int_const(inner, next),
            ExprKind::Int(lit) => {
                let ty = self.int_lit_type(lit);
                Some((self.cast_const_val(ConstVal::UInt(lit.value), ty), ty))
            }
            ExprKind::Char(ch) => Some(self.char_lit_val(ch)),
            ExprKind::Bool(b) => Some((ConstVal::Int(i128::from(*b)), CTypeArena::BOOL)),
            ExprKind::Ident(name) => {
                let sym_id = self.sym_scopes.lookup(name).copied()?;
                let sym = &self.symbols[sym_id.0 as usize];
                if sym.kind == SymbolKind::EnumConst || self.constexpr_syms.contains(&sym_id) {
                    let ty = sym.ty;
                    if !self.types.is_int(ty) {
                        return None;
                    }
                    let raw = sym.const_val?;
                    Some((self.cast_const_val(ConstVal::Int(raw), ty), ty))
                } else {
                    None
                }
            }
            ExprKind::SizeofType(tn) => {
                let ty = self.type_name_types.get(tn.type_name_id).copied()?;
                if matches!(self.types.get(ty).kind, CTypeKind::Error) {
                    return None;
                }
                let sz = self.sizeof_for_expr(ty)?;
                Some((ConstVal::UInt(u128::from(sz)), self.size_t_type()))
            }
            ExprKind::SizeofExpr(_)
            | ExprKind::AlignofExpr(_)
            | ExprKind::AlignofType(_)
            | ExprKind::Offsetof(..)
            | ExprKind::TypesCompatibleP(..) => {
                let cv = self.const_values.get(&(expr.expr_id as u32)).copied()?;
                Some((cv, self.size_t_type()))
            }
            ExprKind::Cast(tn, inner) => {
                let raw_t = self.type_name_types.get(tn.type_name_id).copied()?;
                let ty = self.types.unqual(raw_t);
                if !self.types.is_int(ty) {
                    return None;
                }
                let (v, _) = self.eval_null_ptr_int_const(inner, next)?;
                Some((self.cast_const_val(v, ty), ty))
            }
            ExprKind::Unary(op, inner) => {
                let (v, ty) = self.eval_null_ptr_int_const(inner, next)?;
                if !self.types.is_int(ty) {
                    return None;
                }
                let pty = self.types.int_promote(ty);
                let cv = self.cast_const_val(v, pty);
                let res = match op {
                    UnaryOp::Plus => cv,
                    UnaryOp::Minus => match cv {
                        ConstVal::Int(i) => ConstVal::Int(i.wrapping_neg()),
                        ConstVal::UInt(u) => ConstVal::UInt(u.wrapping_neg()),
                        ConstVal::Float(_) => return None,
                    },
                    UnaryOp::BitNot => match cv {
                        ConstVal::Int(i) => ConstVal::Int(!i),
                        ConstVal::UInt(u) => ConstVal::UInt(!u),
                        ConstVal::Float(_) => return None,
                    },
                    UnaryOp::LogNot => {
                        return Some((
                            ConstVal::Int(i128::from(!cv.is_nonzero())),
                            CTypeArena::INT,
                        ));
                    }
                    _ => return None,
                };
                Some((self.cast_const_val(res, pty), pty))
            }
            ExprKind::Binary(op, lhs, rhs) => {
                let (lv, lt) = self.eval_null_ptr_int_const(lhs, next)?;
                if !self.types.is_int(lt) {
                    return None;
                }
                if *op == BinaryOp::LogAnd {
                    if !lv.is_nonzero() {
                        return Some((ConstVal::Int(0), CTypeArena::INT));
                    }
                    let (rv, rt) = self.eval_null_ptr_int_const(rhs, next)?;
                    if !self.types.is_int(rt) {
                        return None;
                    }
                    return Some((ConstVal::Int(i128::from(rv.is_nonzero())), CTypeArena::INT));
                }
                if *op == BinaryOp::LogOr {
                    if lv.is_nonzero() {
                        return Some((ConstVal::Int(1), CTypeArena::INT));
                    }
                    let (rv, rt) = self.eval_null_ptr_int_const(rhs, next)?;
                    if !self.types.is_int(rt) {
                        return None;
                    }
                    return Some((ConstVal::Int(i128::from(rv.is_nonzero())), CTypeArena::INT));
                }
                let (rv, rt) = self.eval_null_ptr_int_const(rhs, next)?;
                if !self.types.is_int(rt) {
                    return None;
                }
                let common = self.types.usual_arith(lt, rt);
                let l = self.cast_const_val(lv, common).as_i128()?;
                let r = self.cast_const_val(rv, common).as_i128()?;
                let val = match op {
                    BinaryOp::Add => l.wrapping_add(r),
                    BinaryOp::Sub => l.wrapping_sub(r),
                    BinaryOp::Mul => l.wrapping_mul(r),
                    BinaryOp::Div => (r != 0).then(|| l.wrapping_div(r))?,
                    BinaryOp::Rem => (r != 0).then(|| l.wrapping_rem(r))?,
                    BinaryOp::BitAnd => l & r,
                    BinaryOp::BitOr => l | r,
                    BinaryOp::BitXor => l ^ r,
                    BinaryOp::Shl => {
                        let res_ty = self.types.int_promote(lt);
                        let ll = self.cast_const_val(lv, res_ty).as_u128()?;
                        let sh = rv.as_u128()?;
                        let bits = self.types.int_bit_width(res_ty);
                        let v = if sh >= u128::from(bits) {
                            0
                        } else {
                            ll.wrapping_shl(sh as u32)
                        };
                        return Some((self.cast_const_val(ConstVal::UInt(v), res_ty), res_ty));
                    }
                    BinaryOp::Shr => {
                        let res_ty = self.types.int_promote(lt);
                        let sh = rv.as_u128()?;
                        let bits = self.types.int_bit_width(res_ty);
                        let signed = self.types.is_signed_int(res_ty);
                        let v = if sh >= u128::from(bits) {
                            if signed && self.cast_const_val(lv, res_ty).as_i128()? < 0 {
                                ConstVal::Int(-1)
                            } else {
                                ConstVal::Int(0)
                            }
                        } else if signed {
                            ConstVal::Int(self.cast_const_val(lv, res_ty).as_i128()? >> (sh as u32))
                        } else {
                            ConstVal::UInt(
                                self.cast_const_val(lv, res_ty).as_u128()? >> (sh as u32),
                            )
                        };
                        return Some((self.cast_const_val(v, res_ty), res_ty));
                    }
                    BinaryOp::Eq => {
                        return Some((ConstVal::Int(i128::from(l == r)), CTypeArena::INT));
                    }
                    BinaryOp::Ne => {
                        return Some((ConstVal::Int(i128::from(l != r)), CTypeArena::INT));
                    }
                    BinaryOp::Lt => {
                        return Some((ConstVal::Int(i128::from(l < r)), CTypeArena::INT));
                    }
                    BinaryOp::Le => {
                        return Some((ConstVal::Int(i128::from(l <= r)), CTypeArena::INT));
                    }
                    BinaryOp::Gt => {
                        return Some((ConstVal::Int(i128::from(l > r)), CTypeArena::INT));
                    }
                    BinaryOp::Ge => {
                        return Some((ConstVal::Int(i128::from(l >= r)), CTypeArena::INT));
                    }
                    BinaryOp::LogAnd | BinaryOp::LogOr => return None,
                };
                Some((self.cast_const_val(ConstVal::Int(val), common), common))
            }
            ExprKind::Conditional {
                cond,
                then_expr,
                else_expr,
            } => {
                let (cv, _) = self.eval_null_ptr_int_const(cond, next)?;
                if cv.is_nonzero() {
                    match then_expr {
                        Some(t) => self.eval_null_ptr_int_const(t, next),
                        None => Some((cv, CTypeArena::INT)),
                    }
                } else {
                    self.eval_null_ptr_int_const(else_expr, next)
                }
            }
            _ => None,
        }
    }

    fn is_null_ptr_const(&mut self, expr: &Expr) -> bool {
        if !self.enter_depth(&expr.span) {
            return false;
        }
        let res = match &expr.kind {
            ExprKind::Nullptr => true,
            ExprKind::Int(i) => i.value == 0,
            ExprKind::Paren(inner) => self.is_null_ptr_const(inner),
            ExprKind::Cast(tn, inner) => {
                let raw_t = self.resolve_type_name(tn);
                let t = self.types.unqual(raw_t);
                if matches!(self.types.get(t).kind, CTypeKind::Ptr(p) if matches!(self.types.get(p).kind, CTypeKind::Void))
                {
                    self.is_null_ptr_const(inner)
                } else if self.types.is_int(t) {
                    self.eval_null_ptr_int_const(expr, 0)
                        .is_some_and(|(v, _)| v.as_i128() == Some(0))
                } else {
                    false
                }
            }
            _ => self
                .eval_null_ptr_int_const(expr, 0)
                .is_some_and(|(v, ty)| self.types.is_int(ty) && v.as_i128() == Some(0)),
        };
        self.leave_depth();
        res
    }

    fn check_assignable(
        &mut self,
        lhs_ty: TypeId,
        rhs_ty: TypeId,
        rhs_expr: &Expr,
        span: &SourceSpan,
    ) -> bool {
        if matches!(self.types.get(lhs_ty).kind, CTypeKind::Error)
            || matches!(self.types.get(rhs_ty).kind, CTypeKind::Error)
        {
            return true;
        }
        let lk = self.types.get(lhs_ty).kind.clone();
        let rk = self.types.get(rhs_ty).kind.clone();
        let mut inner_rhs = rhs_expr;
        while let ExprKind::Paren(e) = &inner_rhs.kind {
            inner_rhs = e;
        }
        if matches!(inner_rhs.kind, ExprKind::Nullptr)
            && !matches!(lk, CTypeKind::Ptr(_) | CTypeKind::Bool)
            && self.config.standard.is_c23()
        {
            self.emit_type_error(
                "cannot implicitly convert `nullptr` to non-pointer type",
                span.clone(),
                "assign `nullptr` only to pointer types or `nullptr_t`",
            );
            return false;
        }
        match (&lk, &rk) {
            (CTypeKind::Ptr(lp), CTypeKind::Ptr(rp)) => {
                if !matches!(inner_rhs.kind, ExprKind::Str(_)) {
                    let l_ty = self.types.get(*lp);
                    let r_ty = self.types.get(*rp);
                    let discards_const = r_ty.is_const && !l_ty.is_const;
                    let discards_volatile = r_ty.is_volatile && !l_ty.is_volatile;
                    if discards_const || discards_volatile {
                        let qual = if discards_const && discards_volatile {
                            "const volatile"
                        } else if discards_const {
                            "const"
                        } else {
                            "volatile"
                        };
                        self.diags.push_boxed(type_error(
                            "E-TYPE-QUALIFIER-DISCARD",
                            format!(
                                "implicit pointer conversion discards `{qual}` qualifier from target type"
                            ),
                            span.clone(),
                            format!("preserve `{qual}` on the destination pointer type or cast explicitly"),
                        ));
                        return false;
                    }
                }
                true
            }
            (CTypeKind::Record(la), CTypeKind::Record(rb)) => {
                if la == rb {
                    return true;
                }
                if self.types.is_transparent_union(*la) {
                    let fields = self.types.record(*la).fields.clone();
                    let rhs_u = self.types.unqual(rhs_ty);
                    if fields.iter().any(|f| {
                        let f_u = self.types.unqual(f.ty);
                        self.types.types_compatible(f_u, rhs_u)
                    }) {
                        return true;
                    }
                }
                self.emit_type_error(
                    "incompatible record types in assignment or initialization",
                    span.clone(),
                    "assign values of the same struct/union type",
                );
                false
            }
            (CTypeKind::Record(la), _) => {
                if self.types.is_transparent_union(*la) {
                    let fields = self.types.record(*la).fields.clone();
                    if fields.iter().any(|f| {
                        self.types.is_ptr(f.ty) && self.types.is_ptr(rhs_ty)
                            || self.types.is_int(f.ty) && self.types.is_int(rhs_ty)
                            || self.is_null_ptr_const(rhs_expr)
                    }) {
                        return true;
                    }
                }
                self.emit_type_error(
                    "cannot assign scalar value to record type",
                    span.clone(),
                    "use a value or compound initializer of the record type",
                );
                false
            }
            (_, CTypeKind::Record(_)) => {
                self.emit_type_error(
                    "cannot assign record value to scalar type",
                    span.clone(),
                    "extract a scalar field from the struct/union",
                );
                false
            }
            _ => {
                let lhs_unqual = self.types.unqual(lhs_ty);
                if self.types.is_int(lhs_ty)
                    && !matches!(self.types.get(lhs_unqual).kind, CTypeKind::Bool)
                {
                    let lhs_bits = self.types.sizeof(lhs_ty).unwrap_or(0) * 8;
                    if self.types.is_float(rhs_ty) && self.eval_const_expr_quiet(rhs_expr).is_none()
                    {
                        self.emit_warning(
                            "W-C11-IMPLICIT-NARROWING",
                            "implicit conversion from floating-point to integer truncates fractional part",
                            span.clone(),
                            "add an explicit cast if truncation is intended",
                        );
                    } else if self.types.is_int(rhs_ty)
                        && self.eval_const_expr_quiet(rhs_expr).is_none()
                    {
                        let rhs_bits = self.types.sizeof(rhs_ty).unwrap_or(0) * 8;
                        if rhs_bits > lhs_bits && lhs_bits > 0 {
                            self.emit_warning(
                                "W-C11-IMPLICIT-NARROWING",
                                format!(
                                    "implicit narrowing conversion from {rhs_bits}-bit integer to {lhs_bits}-bit integer"
                                ),
                                span.clone(),
                                "add an explicit cast if truncation is intended",
                            );
                        }
                    }
                }
                true
            }
        }
    }

    // ========================================================================
    // Function definitions & statements
    // ========================================================================

    fn check_func_def(&mut self, fdef: &FuncDef) {
        let (base_ret, _) = self.resolve_decl_specs(&fdef.specs, false);
        let mut attrs = AttrInfo::default();
        Self::merge_attr_info(&mut attrs, self.parse_attrs(&fdef.specs.attrs));
        Self::merge_attr_info(&mut attrs, self.parse_attrs(&fdef.declarator.attrs));
        for (idx, step) in fdef.declarator.derived.iter().enumerate() {
            if let DerivedDecl::Pointer(_, pattrs) = step {
                let has_later_func = fdef.declarator.derived[idx + 1..]
                    .iter()
                    .any(|d| matches!(d, DerivedDecl::Func(_) | DerivedDecl::IdentList(_)));
                if !has_later_func {
                    Self::merge_attr_info(&mut attrs, self.parse_attrs(pattrs));
                }
            }
        }
        let name = fdef
            .declarator
            .name
            .clone()
            .unwrap_or_else(|| "<anon>".to_owned());
        let (storage, is_tls) = Self::extract_storage(&fdef.specs, true);
        let visibility = attrs
            .visibility
            .unwrap_or_else(|| self.current_visibility());

        let prev_ret = self.current_ret_type;
        let prev_main = self.current_fn_is_main;
        let prev_params = std::mem::take(&mut self.current_fn_params);
        let prev_locals = std::mem::take(&mut self.current_fn_locals);
        let prev_in_fn = self.in_function;
        let prev_break_stack = std::mem::take(&mut self.break_stack);
        let prev_const_locals = std::mem::take(&mut self.const_locals);
        let prev_addr_taken = std::mem::take(&mut self.addr_taken_locals);
        let prev_pure_written_decls = std::mem::take(&mut self.fn_pure_written_decls);
        let prev_pure_written_syms = std::mem::take(&mut self.fn_pure_written_or_addr_taken);
        let prev_has_goto = std::mem::replace(&mut self.fn_has_goto, false);
        let prev_seen_label = std::mem::replace(&mut self.seen_label_in_fn, false);
        let prev_reachable_labels = std::mem::take(&mut self.reachable_labels);
        let prev_has_addr_label = std::mem::replace(&mut self.fn_has_addr_label, false);
        let prev_label_goto_edges = std::mem::take(&mut self.label_goto_edges);
        let prev_local_label_scopes = std::mem::take(&mut self.local_label_scopes);
        let prev_next_local_label_id = std::mem::replace(&mut self.next_local_label_id, 0);
        let prev_active_label_edges = std::mem::take(&mut self.active_label_edges);
        let prev_entering_term = self.entering_after_terminated;
        let prev_uneval_depth = self.unevaluated_depth;
        self.entering_after_terminated = false;
        self.unevaluated_depth = 0;
        self.current_fn_is_main = name == "main";
        self.in_function = true;

        // Push function prototype + body scope ONCE before resolving parameters so that
        // parameter tags do not leak into file scope and `#pragma pack` advances once.
        self.sym_scopes.push();
        self.tag_scopes.push();

        let mut param_sym_ids: Vec<SymbolId> = Vec::new();
        let mut func_ty = base_ret;
        let mut derived_depth = 0usize;
        for (idx, step) in fdef.declarator.derived.iter().enumerate().rev() {
            derived_depth += 1;
            if derived_depth > MAX_SEMA_DEPTH {
                self.diags.push_boxed(bind_error(
                    "E-C-DEPTH-01",
                    format!("declarator nesting depth exceeded maximum ({MAX_SEMA_DEPTH})"),
                    fdef.declarator.span.clone(),
                    "simplify deeply nested declarators",
                ));
                func_ty = CTypeArena::ERROR;
                break;
            }
            match step {
                DerivedDecl::Pointer(q, _) => {
                    let ptr = self.types.ptr_to(func_ty);
                    func_ty = self.apply_qualifiers_checked(ptr, *q, &fdef.declarator.span);
                }
                DerivedDecl::Array(arr) => {
                    let len = if let Some(sz_expr) = &arr.size {
                        self.eval_const_expr(sz_expr).and_then(|v| v.as_u64())
                    } else {
                        None
                    };
                    func_ty = self.types.array_of(func_ty, len);
                }
                DerivedDecl::Func(plist) if idx == 0 => {
                    if plist.params.is_empty() {
                        func_ty = self.types.func_type(func_ty, Vec::new(), plist.variadic);
                    } else if plist.params.len() == 1
                        && plist.params[0].declarator.is_none()
                        && plist.params[0].specs.type_specs == [TypeSpec::Void]
                    {
                        func_ty = self.types.func_type(func_ty, Vec::new(), false);
                    } else {
                        let mut param_tys = Vec::with_capacity(plist.params.len());
                        for p in &plist.params {
                            let (pb, _) = self.resolve_decl_specs(&p.specs, false);
                            let pty = self.resolve_declarator_type(pb, p.declarator.as_ref(), true);
                            param_tys.push(pty);

                            let mut pattrs = AttrInfo::default();
                            Self::merge_attr_info(&mut pattrs, self.parse_attrs(&p.specs.attrs));
                            Self::merge_attr_info(&mut pattrs, self.parse_attrs(&p.attrs));
                            let (pname, pspan, is_unnamed) = if let Some(d) = &p.declarator {
                                Self::merge_attr_info(&mut pattrs, self.parse_attrs(&d.attrs));
                                for step in &d.derived {
                                    if let DerivedDecl::Array(arr) = step {
                                        Self::merge_attr_info(
                                            &mut pattrs,
                                            self.parse_attrs(&arr.attrs),
                                        );
                                    }
                                }
                                match &d.name {
                                    Some(n) => (n.clone(), d.span.clone(), false),
                                    None => (String::new(), d.span.clone(), true),
                                }
                            } else {
                                (String::new(), p.span.clone(), true)
                            };
                            let pid = self.alloc_symbol(SymbolInfo {
                                id: SymbolId(0),
                                name: pname.clone(),
                                kind: SymbolKind::Param,
                                ty: pty,
                                storage: SymbolStorage::Auto,
                                is_file_scope: false,
                                is_defined: true,
                                is_tentative: false,
                                is_inline: false,
                                is_gnu_inline: false,
                                is_noreturn: false,
                                is_thread_local: false,
                                is_weak: false,
                                is_used: false,
                                is_unused: pattrs.unused || is_unnamed,
                                is_constructor: false,
                                is_destructor: false,
                                visibility: Visibility::Default,
                                section: None,
                                alias_target: None,
                                cleanup_fn: None,
                                asm_label: None,
                                min_align: 0,
                                const_val: None,
                                referenced: false,
                                span: pspan,
                            });
                            if !is_unnamed {
                                self.sym_scopes.define(pname, pid);
                            }
                            param_sym_ids.push(pid);
                        }
                        func_ty = self.types.func_type(func_ty, param_tys, plist.variadic);
                    }
                }
                DerivedDecl::Func(plist) => {
                    func_ty = self.resolve_func_type(func_ty, plist, &fdef.declarator.span);
                }
                DerivedDecl::IdentList(names) if idx == 0 => {
                    let mut kr_map: BTreeMap<String, (TypeId, SourceSpan, bool, SymbolStorage)> =
                        BTreeMap::new();
                    for kr in &fdef.kr_decls {
                        let (kr_base, _) = self.resolve_decl_specs(&kr.specs, false);
                        let (kr_storage, _) = Self::extract_storage(&kr.specs, false);
                        let kr_spec_attrs = self.parse_attrs(&kr.specs.attrs);
                        for id_decl in &kr.declarators {
                            if let Some(pname) = &id_decl.declarator.name {
                                let pty = self.resolve_declarator_type(
                                    kr_base,
                                    Some(&id_decl.declarator),
                                    true,
                                );
                                let mut pattrs = AttrInfo::default();
                                Self::merge_attr_info(
                                    &mut pattrs,
                                    AttrInfo {
                                        unused: kr_spec_attrs.unused,
                                        ..AttrInfo::default()
                                    },
                                );
                                Self::merge_attr_info(
                                    &mut pattrs,
                                    self.parse_attrs(&id_decl.declarator.attrs),
                                );
                                Self::merge_attr_info(
                                    &mut pattrs,
                                    self.parse_attrs(&id_decl.attrs),
                                );
                                kr_map.insert(
                                    pname.clone(),
                                    (
                                        pty,
                                        id_decl.declarator.span.clone(),
                                        pattrs.unused,
                                        kr_storage,
                                    ),
                                );
                            }
                        }
                    }
                    let mut param_tys = Vec::with_capacity(names.len());
                    for (pname, pspan) in names {
                        let (pty, sp, is_unused, pstorage) = kr_map.remove(pname).unwrap_or((
                            CTypeArena::INT,
                            pspan.clone(),
                            false,
                            SymbolStorage::Auto,
                        ));
                        param_tys.push(pty);
                        let pid = self.alloc_symbol(SymbolInfo {
                            id: SymbolId(0),
                            name: pname.clone(),
                            kind: SymbolKind::Param,
                            ty: pty,
                            storage: pstorage,
                            is_file_scope: false,
                            is_defined: true,
                            is_tentative: false,
                            is_inline: false,
                            is_gnu_inline: false,
                            is_noreturn: false,
                            is_thread_local: false,
                            is_weak: false,
                            is_used: false,
                            is_unused,
                            is_constructor: false,
                            is_destructor: false,
                            visibility: Visibility::Default,
                            section: None,
                            alias_target: None,
                            cleanup_fn: None,
                            asm_label: None,
                            min_align: 0,
                            const_val: None,
                            referenced: false,
                            span: sp,
                        });
                        self.sym_scopes.define(pname.clone(), pid);
                        param_sym_ids.push(pid);
                    }
                    for (extra_name, (_, extra_span, _, _)) in kr_map {
                        self.emit_sema_error(
                            format!(
                                "parameter `{extra_name}` not named in function identifier list"
                            ),
                            extra_span,
                            "add the parameter name to the K&R parameter list",
                        );
                    }
                    func_ty = self.types.func_type(func_ty, param_tys, false);
                }
                DerivedDecl::IdentList(names) => {
                    let params = vec![CTypeArena::INT; names.len()];
                    func_ty = self.types.func_type(func_ty, params, false);
                }
            }
        }

        // Define/merge the function symbol directly in file scope.
        let sym_id = self.define_or_merge_symbol_at_file_scope(SymbolInfo {
            id: SymbolId(0),
            name,
            kind: SymbolKind::Func,
            ty: func_ty,
            storage,
            is_file_scope: true,
            is_defined: true,
            is_tentative: false,
            is_inline: fdef.specs.func_specs.is_inline,
            is_gnu_inline: attrs.gnu_inline,
            is_noreturn: fdef.specs.func_specs.is_noreturn || attrs.noreturn,
            is_thread_local: is_tls,
            is_weak: attrs.weak,
            is_used: attrs.used,
            is_unused: attrs.unused,
            is_constructor: attrs.constructor,
            is_destructor: attrs.destructor,
            visibility,
            section: attrs.section,
            alias_target: attrs.alias_target,
            cleanup_fn: None,
            asm_label: None,
            min_align: attrs.min_align,
            const_val: None,
            referenced: false,
            span: fdef.declarator.span.clone(),
        });
        if attrs.nodiscard {
            self.nodiscard_syms.insert(sym_id);
        }
        if attrs.deprecated {
            self.deprecated_syms.insert(sym_id);
        }
        if let Some(slot) = self.decl_symbols.get_mut(fdef.decl_id) {
            *slot = Some(sym_id);
        }
        self.param_symbols
            .insert(fdef.decl_id as u32, param_sym_ids.clone());
        self.current_fn_params = param_sym_ids;

        let ret_ty = match self.types.get(func_ty).kind.clone() {
            CTypeKind::Func { ret, .. } => ret,
            _ => CTypeArena::INT,
        };
        let prev_ret_span = self.current_fn_ret_span.replace(fdef.specs.span.clone());
        self.current_ret_type = Some(ret_ty);

        let errs_before = self.diags.error_count();
        self.prescan_fn_uninit_info(&fdef.body);
        self.check_stmt(&fdef.body, false);
        let errs_after = self.diags.error_count();

        let is_noreturn = fdef.specs.func_specs.is_noreturn || attrs.noreturn;
        if errs_after == errs_before
            && !self.current_fn_is_main
            && !is_noreturn
            && !matches!(
                self.types.get(ret_ty).kind,
                CTypeKind::Void | CTypeKind::Error
            )
            && self.can_reach_func_exit(&fdef.body)
        {
            let fn_name = self.symbols[sym_id.0 as usize].name.clone();
            let mut diag = Diagnostic::user_source_with_span(
                "E-CHECK-MISSING-RETURN",
                "type_check",
                format!("non-void function `{fn_name}` does not return a value on all paths"),
                fdef.declarator.span.clone(),
                "add a `return` statement covering all control-flow paths",
            );
            diag.related.push(utiny_base::diagnostic::RelatedSpan::new(
                fdef.specs.span.file.clone(),
                fdef.specs.span.start,
                fdef.specs.span.end,
                format!("return type declared here for `{fn_name}`"),
            ));
            self.diags.push_boxed(diag);
        }

        if errs_after == errs_before {
            self.emit_unused_warnings();
        }

        self.tag_scopes.pop();
        self.sym_scopes.pop();

        self.current_ret_type = prev_ret;
        self.current_fn_ret_span = prev_ret_span;
        self.current_fn_is_main = prev_main;
        self.current_fn_params = prev_params;
        self.current_fn_locals = prev_locals;
        self.in_function = prev_in_fn;
        self.break_stack = prev_break_stack;
        self.const_locals = prev_const_locals;
        self.addr_taken_locals = prev_addr_taken;
        self.fn_pure_written_decls = prev_pure_written_decls;
        self.fn_pure_written_or_addr_taken = prev_pure_written_syms;
        self.fn_has_goto = prev_has_goto;
        self.seen_label_in_fn = prev_seen_label;
        self.reachable_labels = prev_reachable_labels;
        self.fn_has_addr_label = prev_has_addr_label;
        self.label_goto_edges = prev_label_goto_edges;
        self.local_label_scopes = prev_local_label_scopes;
        self.next_local_label_id = prev_next_local_label_id;
        self.active_label_edges = prev_active_label_edges;
        self.entering_after_terminated = prev_entering_term;
        self.unevaluated_depth = prev_uneval_depth;
    }

    fn emit_unused_warnings(&mut self) {
        if !self.current_fn_is_main {
            let params = self.current_fn_params.clone();
            for pid in params {
                let sym = &self.symbols[pid.0 as usize];
                if !sym.referenced
                    && !sym.is_unused
                    && !sym.is_used
                    && !sym.name.is_empty()
                    && !sym.name.starts_with('_')
                {
                    let msg = format!("unused parameter `{}`", sym.name);
                    let span = sym.span.clone();
                    self.emit_warning(
                        "W-UNUSED-PARAM",
                        msg,
                        span,
                        "prefix with `_` or mark with `[[maybe_unused]]`",
                    );
                }
            }
        }
        let locals = self.current_fn_locals.clone();
        for lid in locals {
            let sym = &self.symbols[lid.0 as usize];
            if sym.is_unused
                || sym.is_used
                || sym.storage == SymbolStorage::Extern
                || sym.cleanup_fn.is_some()
                || sym.name.starts_with('_')
            {
                continue;
            }
            if !sym.referenced {
                let msg = format!("unused local variable `{}`", sym.name);
                let span = sym.span.clone();
                self.emit_warning(
                    "W-UNUSED-LOCAL",
                    msg,
                    span,
                    "remove the variable, prefix with `_`, or mark with `[[maybe_unused]]`",
                );
            } else if self.written_locals.contains(&lid) && !self.read_locals.contains(&lid) {
                let msg = format!("variable `{}` is written but never read", sym.name);
                let span = sym.span.clone();
                self.emit_warning(
                    "W-WRITE-ONLY-LOCAL",
                    msg,
                    span,
                    "read the variable, remove the dead writes, or cast `(void)var;`",
                );
            }
        }
    }

    fn stmt_span(stmt: &Stmt) -> &SourceSpan {
        match stmt {
            Stmt::Compound(_, s)
            | Stmt::Expr(_, s)
            | Stmt::If { span: s, .. }
            | Stmt::Switch { span: s, .. }
            | Stmt::While { span: s, .. }
            | Stmt::DoWhile { span: s, .. }
            | Stmt::For { span: s, .. }
            | Stmt::Goto(_, s)
            | Stmt::GotoExpr(_, s)
            | Stmt::Continue(s)
            | Stmt::Break(s)
            | Stmt::Return(_, s)
            | Stmt::Label(_, _, _, s)
            | Stmt::Case { span: s, .. }
            | Stmt::Default(_, s)
            | Stmt::Error(s) => s,
            Stmt::Decl(d) => &d.span,
            Stmt::Asm(a) => &a.span,
        }
    }

    fn check_stmt(&mut self, stmt: &Stmt, open_scope: bool) {
        if !self.enter_depth(Self::stmt_span(stmt)) {
            return;
        }
        self.check_stmt_inner(stmt, open_scope);
        self.leave_depth();
    }

    fn check_if_stmt(&mut self, cond: &Expr, then_branch: &Stmt, else_branch: Option<&Stmt>) {
        let _ = self.check_expr_decayed(cond);
        let const_cond = self.eval_const_bool(cond);
        if self.eval_const_expr_quiet(cond).is_some() {
            self.emit_warning(
                "W-CONST-CONDITION",
                "condition is always constant",
                cond.span.clone(),
                "remove the redundant branch or use a runtime condition",
            );
        }
        let mut then_non_null = BTreeSet::new();
        let mut else_non_null = BTreeSet::new();
        self.non_null_syms_for_branch(cond, true, &mut then_non_null);
        self.non_null_syms_for_branch(cond, false, &mut else_non_null);
        let before = self.initialized_locals.clone();
        let before_const = self.const_locals.clone();
        let before_edges = self.active_label_edges.clone();
        let before_null = self.null_ptr_locals.clone();
        let mut mutated_in_if = BTreeSet::new();
        self.collect_assigned_syms_in_stmt(then_branch, &mut mutated_in_if);
        if let Some(el) = else_branch {
            self.collect_assigned_syms_in_stmt(el, &mut mutated_in_if);
        }

        let apply_branch_filter =
            |sema: &mut Self, on_true: bool, non_null: &BTreeSet<SymbolId>| {
                for s in non_null {
                    sema.null_ptr_locals.remove(s);
                }
                if let (Some((sym, bits, must_eq)), Some(edges)) =
                    (sema.branch_edge_filter(cond, on_true), &before_edges)
                {
                    let feasible = Self::filter_feasible_edges(edges, sym, bits, must_eq);
                    if !feasible.is_empty() {
                        sema.initialized_locals = Self::intersect_edge_inits(&feasible)
                            .union(&before)
                            .copied()
                            .collect();
                        sema.active_label_edges = Some(feasible);
                    }
                }
            };

        let check_dead = |sema: &mut Self, dead: &Stmt| {
            if stmt_has_label(dead) {
                sema.initialized_locals = before.clone();
                sema.const_locals = before_const.clone();
                sema.active_label_edges = before_edges.clone();
                sema.null_ptr_locals = before_null.clone();
                sema.entering_after_terminated = true;
                sema.check_stmt(dead, true);
                sema.entering_after_terminated = false;
            } else {
                sema.with_unevaluated(|s| s.check_stmt(dead, true));
            }
        };

        match const_cond {
            Some(true) => {
                apply_branch_filter(self, true, &then_non_null);
                self.check_stmt(then_branch, true);
                let after_then = self.initialized_locals.clone();
                let after_then_const = self.const_locals.clone();
                let after_then_null = self.null_ptr_locals.clone();
                if let Some(el) = else_branch {
                    check_dead(self, el);
                }
                self.initialized_locals = after_then;
                self.const_locals = after_then_const;
                self.null_ptr_locals = after_then_null;
            }
            Some(false) => {
                check_dead(self, then_branch);
                self.initialized_locals = before.clone();
                self.const_locals = before_const.clone();
                self.active_label_edges = before_edges.clone();
                self.null_ptr_locals = before_null.clone();
                if let Some(el) = else_branch {
                    apply_branch_filter(self, false, &else_non_null);
                    self.check_stmt(el, true);
                }
            }
            None => {
                apply_branch_filter(self, true, &then_non_null);
                self.check_stmt(then_branch, true);
                let after_then = self.initialized_locals.clone();
                let after_then_const = self.const_locals.clone();
                let after_then_null = self.null_ptr_locals.clone();
                let then_exits = self.stmt_definitely_exits(then_branch);
                let then_jumps = self.stmt_exits_or_jumps(then_branch);
                if let Some(el) = else_branch {
                    self.initialized_locals = before.clone();
                    self.const_locals = before_const;
                    self.active_label_edges = before_edges.clone();
                    self.null_ptr_locals = before_null;
                    apply_branch_filter(self, false, &else_non_null);
                    self.check_stmt(el, true);
                    let after_else = self.initialized_locals.clone();
                    let after_else_const = self.const_locals.clone();
                    let after_else_null = self.null_ptr_locals.clone();
                    let else_jumps = self.stmt_exits_or_jumps(el);
                    self.initialized_locals = match (then_jumps, else_jumps) {
                        (true, false) => after_else,
                        (false, true) | (true, true) => after_then,
                        (false, false) => after_then.intersection(&after_else).copied().collect(),
                    };
                    self.const_locals = match (then_jumps, else_jumps) {
                        (true, false) => after_else_const,
                        (false, true) | (true, true) => after_then_const,
                        (false, false) => {
                            let mut merged = after_then_const;
                            merged.retain(|k, v| after_else_const.get(k) == Some(v));
                            merged
                        }
                    };
                    self.null_ptr_locals = match (then_jumps, else_jumps) {
                        (true, false) => after_else_null,
                        (false, true) | (true, true) => after_then_null,
                        (false, false) => after_then_null
                            .intersection(&after_else_null)
                            .copied()
                            .collect(),
                    };
                } else {
                    self.initialized_locals = before;
                    self.const_locals = before_const;
                    if !then_exits {
                        for s in &mutated_in_if {
                            self.const_locals.remove(s);
                        }
                        self.const_locals
                            .retain(|k, v| after_then_const.get(k) == Some(v));
                    }
                    let mut fallthrough_null = before_null;
                    for s in &else_non_null {
                        fallthrough_null.remove(s);
                    }
                    self.null_ptr_locals = if then_jumps {
                        fallthrough_null
                    } else {
                        after_then_null
                            .intersection(&fallthrough_null)
                            .copied()
                            .collect()
                    };
                }
            }
        }
        self.active_label_edges = before_edges.map(|mut edges| {
            for (_, consts) in &mut edges {
                for s in &mutated_in_if {
                    consts.remove(s);
                }
            }
            edges
        });
    }

    fn check_stmt_inner(&mut self, stmt: &Stmt, open_scope: bool) {
        match stmt {
            Stmt::Compound(items, _) => {
                let mut terminated = self.entering_after_terminated;
                self.entering_after_terminated = false;
                if open_scope {
                    self.sym_scopes.push();
                    self.tag_scopes.push();
                }
                let mut local_lbls = BTreeMap::new();
                for item in items {
                    if let BlockItem::LocalLabels(names, _) = item {
                        for n in names {
                            let id = self.next_local_label_id;
                            self.next_local_label_id += 1;
                            local_lbls.insert(n.clone(), format!("__local#{id}#{n}"));
                        }
                    }
                }
                let pushed_lbls = !local_lbls.is_empty();
                if pushed_lbls {
                    self.local_label_scopes.push(local_lbls);
                }
                let mut warned_unreachable = false;
                for item in items {
                    let was_terminated = terminated;
                    if matches!(item, BlockItem::LocalLabels(..)) {
                        continue;
                    }
                    let wakes_from_terminated = match item {
                        BlockItem::Stmt(Stmt::Case { .. } | Stmt::Default(..)) => true,
                        BlockItem::Stmt(Stmt::Label(name, ..)) => {
                            self.fn_has_addr_label || self.reachable_labels.contains(name)
                        }
                        _ => false,
                    };
                    if wakes_from_terminated {
                        terminated = false;
                        warned_unreachable = false;
                    } else if terminated && !warned_unreachable {
                        let span = match item {
                            BlockItem::Decl(d) => d.span.clone(),
                            BlockItem::StaticAssert(sa) => sa.span.clone(),
                            BlockItem::LocalLabels(_, sp) => sp.clone(),
                            BlockItem::Stmt(s) => Self::stmt_span(s).clone(),
                        };
                        self.emit_warning(
                            "W-UNREACHABLE-CODE",
                            "unreachable statement or declaration",
                            span,
                            "remove the dead code or fix the preceding control flow",
                        );
                        warned_unreachable = true;
                    }
                    match item {
                        BlockItem::Decl(d) => {
                            if terminated {
                                self.with_unevaluated(|sema| sema.check_declaration(d, false));
                            } else {
                                self.check_declaration(d, false);
                            }
                        }
                        BlockItem::StaticAssert(sa) => self.check_static_assert(sa),
                        BlockItem::LocalLabels(..) => {}
                        BlockItem::Stmt(s) => {
                            self.entering_after_terminated =
                                wakes_from_terminated && was_terminated;
                            if terminated
                                && !stmt_has_case_or_reachable_label(
                                    s,
                                    &self.reachable_labels,
                                    self.fn_has_addr_label,
                                )
                            {
                                self.with_unevaluated(|sema| sema.check_stmt(s, true));
                            } else {
                                self.check_stmt(s, true);
                            }
                            self.entering_after_terminated = false;
                            if self.stmt_definitely_exits(s)
                                || matches!(s, Stmt::Break(_) | Stmt::Continue(_) | Stmt::Goto(..))
                            {
                                terminated = true;
                            }
                        }
                    }
                }
                if pushed_lbls {
                    self.local_label_scopes.pop();
                }
                if open_scope {
                    self.tag_scopes.pop();
                    self.sym_scopes.pop();
                }
            }
            Stmt::Decl(d) => self.check_declaration(d, false),
            Stmt::Expr(opt, _) => {
                if let Some(e) = opt {
                    let _ = self.check_expr_raw(e);
                    if let ExprKind::Call(callee, _) = &e.kind {
                        if let ExprKind::Ident(name) = &callee.kind {
                            if let Some(&sym_id) = self.sym_scopes.lookup(name) {
                                if self.nodiscard_syms.contains(&sym_id) {
                                    self.emit_warning(
                                        "W-C23-NODISCARD",
                                        format!(
                                            "ignoring return value of `[[nodiscard]]` function `{name}`"
                                        ),
                                        e.span.clone(),
                                        "use the return value or explicitly cast `(void)`",
                                    );
                                }
                            }
                        }
                    }
                }
            }
            Stmt::If {
                cond,
                then_branch,
                else_branch,
                ..
            } => self.check_if_stmt(cond, then_branch, else_branch.as_deref()),
            Stmt::Switch { cond, body, span } => {
                let _ = self.check_expr_decayed(cond);
                let mut has_default = false;
                if let Stmt::Compound(items, _) = body.as_ref() {
                    for (idx, item) in items.iter().enumerate() {
                        if matches!(item, BlockItem::Stmt(Stmt::Default(..))) {
                            has_default = true;
                        }
                        // Check fallthrough between non-empty case arms.
                        if let BlockItem::Stmt(Stmt::Case { stmt: inner, .. }) = item {
                            // Unwrap nested Case labels (stacked `case 0: case 1:`)
                            let mut cur = inner.as_ref();
                            while let Stmt::Case { stmt: next, .. } = cur {
                                cur = next.as_ref();
                            }
                            if matches!(cur, Stmt::Default(..)) {
                                has_default = true;
                                continue;
                            }
                            let mut arm_stmts: Vec<&Stmt> = vec![cur];
                            let mut next_is_case = false;
                            let mut has_fallthrough_attr = false;
                            let mut next_case_start = None;
                            for next in items.iter().skip(idx + 1) {
                                match next {
                                    BlockItem::Stmt(
                                        Stmt::Case { span: cs, .. } | Stmt::Default(_, cs),
                                    ) => {
                                        next_is_case = true;
                                        next_case_start = Some(cs.start);
                                        break;
                                    }
                                    BlockItem::Stmt(s) => {
                                        arm_stmts.push(s);
                                    }
                                    _ => {}
                                }
                            }
                            if let Some(last) = arm_stmts.last() {
                                if let Stmt::Expr(None, _) = last {
                                    // Empty statement (e.g. `[[fallthrough]];`)
                                    has_fallthrough_attr = true;
                                } else if let (Some(src), Some(next_start)) =
                                    (&self.config.source_text, next_case_start)
                                {
                                    let last_end = Self::stmt_span(last).end;
                                    if last_end <= next_start && next_start <= src.len() {
                                        let gap = &src[last_end..next_start];
                                        if gap.to_ascii_lowercase().contains("fallthrough")
                                            || gap.to_ascii_lowercase().contains("fall through")
                                        {
                                            has_fallthrough_attr = true;
                                        }
                                    }
                                }
                            }
                            let ends_transfer = arm_stmts.iter().any(|s| {
                                self.stmt_definitely_exits(s)
                                    || matches!(
                                        s,
                                        Stmt::Break(_) | Stmt::Continue(_) | Stmt::Goto(..)
                                    )
                            });
                            if next_is_case && !ends_transfer && !has_fallthrough_attr {
                                if let Some(last) = arm_stmts.last() {
                                    self.emit_warning(
                                        "W-C11-SWITCH-FALLTHROUGH",
                                        "implicit fallthrough between switch cases",
                                        Self::stmt_span(last).clone(),
                                        "add `break;`, `return;`, or `[[fallthrough]];`",
                                    );
                                }
                            }
                        }
                    }
                    if !has_default {
                        self.emit_warning(
                            "W-C11-SWITCH-DEFAULT",
                            "switch statement has no `default:` label",
                            span.clone(),
                            "add a `default:` branch to handle unexpected values",
                        );
                    }
                }
                let has_default_any = has_default || switch_has_default(body);
                let before_switch = self.initialized_locals.clone();
                let before_null = self.null_ptr_locals.clone();
                let mut assigned = BTreeSet::new();
                self.collect_assigned_syms_in_stmt(body, &mut assigned);
                for s in &assigned {
                    self.const_locals.remove(s);
                }
                self.active_label_edges = None;
                self.switch_depth += 1;
                self.break_stack.push(BreakTarget::Switch {
                    entry: before_switch.clone(),
                    breaks: None,
                });
                self.check_stmt(body, true);
                let break_inits = match self.break_stack.pop() {
                    Some(BreakTarget::Switch { breaks, .. }) => breaks,
                    _ => None,
                };
                self.switch_depth -= 1;
                let body_ended_terminated = self.stmt_ends_terminated(body);
                if !has_default_any {
                    self.initialized_locals = before_switch;
                } else if body_ended_terminated {
                    self.initialized_locals = break_inits.unwrap_or(before_switch);
                } else if let Some(bi) = break_inits {
                    self.initialized_locals =
                        self.initialized_locals.intersection(&bi).copied().collect();
                }
                for s in &assigned {
                    self.const_locals.remove(s);
                }
                self.active_label_edges = None;
                self.null_ptr_locals = before_null;
                for s in &assigned {
                    self.null_ptr_locals.remove(s);
                }
            }
            Stmt::While { cond, body, .. } => {
                let mut loop_assigned = BTreeSet::new();
                self.collect_assigned_syms_in_stmt(body, &mut loop_assigned);
                self.collect_assigned_syms_in_expr(cond, &mut loop_assigned);
                for s in &loop_assigned {
                    self.null_ptr_locals.remove(s);
                    self.const_locals.remove(s);
                }
                self.active_label_edges = None;
                let mut pure_writes = BTreeSet::new();
                let mut shadowed = Vec::new();
                self.collect_pure_written_syms_in_expr(cond, &mut shadowed, &mut pure_writes, 0);
                if self.eval_const_bool(cond) != Some(false) || stmt_has_label(body) {
                    self.collect_pure_written_syms_in_stmt(
                        body,
                        &mut shadowed,
                        &mut pure_writes,
                        0,
                    );
                }
                let cond_via_goto = self.fn_has_goto && stmt_has_label(body);
                if cond_via_goto {
                    self.break_stack.push(BreakTarget::Loop {
                        breaks: None,
                        continues: None,
                        pure_writes: std::mem::take(&mut pure_writes),
                    });
                }
                let _ = self.check_expr_decayed(cond);
                let before_init = self.initialized_locals.clone();
                let before_null = self.null_ptr_locals.clone();
                let mut body_non_null = BTreeSet::new();
                self.non_null_syms_for_branch(cond, true, &mut body_non_null);
                for s in &body_non_null {
                    self.null_ptr_locals.remove(s);
                }
                // `while (1)` / `while (true)` is intentionally exempt from W-CONST-CONDITION.
                self.loop_depth += 1;
                if !cond_via_goto {
                    self.break_stack.push(BreakTarget::Loop {
                        breaks: None,
                        continues: None,
                        pure_writes,
                    });
                }
                self.check_stmt(body, true);
                let break_inits = match self.break_stack.pop() {
                    Some(BreakTarget::Loop { breaks, .. }) => breaks,
                    _ => None,
                };
                self.loop_depth -= 1;
                if self.eval_const_bool(cond) == Some(true) {
                    self.initialized_locals = break_inits.unwrap_or(before_init);
                }
                for s in &loop_assigned {
                    self.const_locals.remove(s);
                }
                self.active_label_edges = None;
                self.null_ptr_locals = before_null;
            }
            Stmt::DoWhile { body, cond, .. } => {
                let mut loop_assigned = BTreeSet::new();
                self.collect_assigned_syms_in_stmt(body, &mut loop_assigned);
                self.collect_assigned_syms_in_expr(cond, &mut loop_assigned);
                for s in &loop_assigned {
                    self.null_ptr_locals.remove(s);
                    self.const_locals.remove(s);
                }
                self.active_label_edges = None;
                let before_null = self.null_ptr_locals.clone();
                let mut pure_writes = BTreeSet::new();
                let mut shadowed = Vec::new();
                self.collect_pure_written_syms_in_stmt(body, &mut shadowed, &mut pure_writes, 0);
                self.collect_pure_written_syms_in_expr(cond, &mut shadowed, &mut pure_writes, 0);
                self.loop_depth += 1;
                self.break_stack.push(BreakTarget::Loop {
                    breaks: None,
                    continues: None,
                    pure_writes,
                });
                self.check_stmt(body, true);
                let _ = self.break_stack.pop();
                self.loop_depth -= 1;
                let _ = self.check_expr_decayed(cond);
                for s in &loop_assigned {
                    self.const_locals.remove(s);
                }
                self.active_label_edges = None;
                self.null_ptr_locals = before_null;
            }
            Stmt::For {
                init,
                cond,
                step,
                body,
                ..
            } => {
                self.sym_scopes.push();
                self.tag_scopes.push();
                if let Some(init_node) = init {
                    match init_node.as_ref() {
                        ForInit::Decl(d) => self.check_declaration(d, false),
                        ForInit::Expr(e) => {
                            let _ = self.check_expr_raw(e);
                        }
                    }
                }
                let mut loop_assigned = BTreeSet::new();
                if let Some(c) = cond {
                    self.collect_assigned_syms_in_expr(c, &mut loop_assigned);
                }
                if let Some(s) = step {
                    self.collect_assigned_syms_in_expr(s, &mut loop_assigned);
                }
                self.collect_assigned_syms_in_stmt(body, &mut loop_assigned);
                for s in &loop_assigned {
                    self.null_ptr_locals.remove(s);
                    self.const_locals.remove(s);
                }
                self.active_label_edges = None;
                let before_null = self.null_ptr_locals.clone();
                let mut pure_writes = BTreeSet::new();
                let mut shadowed = Vec::new();
                if let Some(c) = cond {
                    self.collect_pure_written_syms_in_expr(c, &mut shadowed, &mut pure_writes, 0);
                }
                let cond_false = cond
                    .as_ref()
                    .is_some_and(|c| self.eval_const_bool(c) == Some(false));
                if !cond_false || stmt_has_label(body) {
                    self.collect_pure_written_syms_in_stmt(
                        body,
                        &mut shadowed,
                        &mut pure_writes,
                        0,
                    );
                    if let Some(s) = step {
                        self.collect_pure_written_syms_in_expr(
                            s,
                            &mut shadowed,
                            &mut pure_writes,
                            0,
                        );
                    }
                }
                let cond_via_goto = self.fn_has_goto && stmt_has_label(body);
                if cond_via_goto {
                    self.break_stack.push(BreakTarget::Loop {
                        breaks: None,
                        continues: None,
                        pure_writes: std::mem::take(&mut pure_writes),
                    });
                }
                if let Some(c) = cond {
                    let _ = self.check_expr_decayed(c);
                    let mut body_non_null = BTreeSet::new();
                    self.non_null_syms_for_branch(c, true, &mut body_non_null);
                    for s in &body_non_null {
                        self.null_ptr_locals.remove(s);
                    }
                }
                let after_cond_init = self.initialized_locals.clone();
                self.loop_depth += 1;
                if !cond_via_goto {
                    self.break_stack.push(BreakTarget::Loop {
                        breaks: None,
                        continues: None,
                        pure_writes,
                    });
                }
                self.check_stmt(body, true);
                let (break_inits, continue_inits) = match self.break_stack.pop() {
                    Some(BreakTarget::Loop {
                        breaks, continues, ..
                    }) => (breaks, continues),
                    _ => (None, None),
                };
                self.loop_depth -= 1;
                let body_ended_terminated = self.stmt_ends_terminated(body);
                if body_ended_terminated {
                    self.initialized_locals =
                        continue_inits.unwrap_or_else(|| after_cond_init.clone());
                } else if let Some(ci) = continue_inits {
                    self.initialized_locals =
                        self.initialized_locals.intersection(&ci).copied().collect();
                }
                if let Some(s) = step {
                    let _ = self.check_expr_raw(s);
                }
                if cond.is_none()
                    || cond
                        .as_ref()
                        .is_some_and(|c| self.eval_const_bool(c) == Some(true))
                {
                    self.initialized_locals = break_inits.unwrap_or(after_cond_init);
                } else {
                    self.initialized_locals = after_cond_init;
                }
                for s in &loop_assigned {
                    self.const_locals.remove(s);
                }
                self.active_label_edges = None;
                self.null_ptr_locals = before_null;
                self.tag_scopes.pop();
                self.sym_scopes.pop();
            }
            Stmt::Return(opt, span) => {
                let ret_ty = self.current_ret_type.unwrap_or(CTypeArena::VOID);
                let ret_is_void = matches!(self.types.get(ret_ty).kind, CTypeKind::Void);
                match opt {
                    None => {
                        if !ret_is_void && !matches!(self.types.get(ret_ty).kind, CTypeKind::Error)
                        {
                            self.emit_type_error(
                                "non-void function must return a value",
                                span.clone(),
                                "return an expression matching the function's return type",
                            );
                        }
                    }
                    Some(e) => {
                        let et = self.check_expr_decayed(e);
                        if ret_is_void {
                            let et_is_void = matches!(self.types.get(et).kind, CTypeKind::Void);
                            if !matches!(self.types.get(et).kind, CTypeKind::Error)
                                && !(self.config.standard.is_gnu() && et_is_void)
                            {
                                self.emit_type_error(
                                    "void function must not return a value",
                                    span.clone(),
                                    "use bare `return;` instead",
                                );
                            }
                        } else {
                            let _ = self.check_assignable(ret_ty, et, e, &e.span);
                            if self.types.is_ptr(ret_ty) {
                                let mut inner = e;
                                while let ExprKind::Paren(p) = &inner.kind {
                                    inner = p;
                                }
                                if let ExprKind::Unary(UnaryOp::AddrOf, target) = &inner.kind {
                                    if let ExprKind::Ident(name) = &target.kind {
                                        if let Some(&sym_id) = self.sym_scopes.lookup(name) {
                                            let sym = &self.symbols[sym_id.0 as usize];
                                            if !sym.is_file_scope
                                                && sym.kind == SymbolKind::Var
                                                && !matches!(
                                                    sym.storage,
                                                    SymbolStorage::Static | SymbolStorage::Extern
                                                )
                                            {
                                                self.diags.push_boxed(type_error(
                                                    "E-CHECK-ESCAPING-LOCAL",
                                                    format!(
                                                        "returning address of local variable `{name}`"
                                                    ),
                                                    e.span.clone(),
                                                    "return by value, allocate dynamically, or make the variable `static`",
                                                ));
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
            Stmt::GotoExpr(e, _) => {
                let _ = self.check_expr_decayed(e);
            }
            Stmt::Label(name, _, inner, _) => {
                self.seen_label_in_fn = true;
                let key = self.resolve_label_key(name);
                let after_term = self.entering_after_terminated;
                if let Some(mut edges) = self.label_goto_edges.get(&key).cloned() {
                    if !after_term {
                        edges.push((self.initialized_locals.clone(), BTreeMap::new()));
                    }
                    for (_, consts) in &mut edges {
                        for s in &self.addr_taken_locals {
                            consts.remove(s);
                        }
                    }
                    self.initialized_locals = Self::intersect_edge_inits(&edges);
                    self.active_label_edges = Some(edges);
                } else {
                    self.active_label_edges = None;
                }
                // Clear single-pass const facts at labels because a later backward goto may mutate locals.
                self.const_locals.clear();
                self.entering_after_terminated = false;
                self.null_ptr_locals.clear();
                self.check_stmt(inner, true);
            }
            Stmt::Case {
                low, high, stmt, ..
            } => {
                let _ = self.eval_const_expr(low);
                if let Some(h) = high {
                    let _ = self.eval_const_expr(h);
                }
                if let Some(BreakTarget::Switch { entry, .. }) = self
                    .break_stack
                    .iter()
                    .rev()
                    .find(|t| matches!(t, BreakTarget::Switch { .. }))
                {
                    if self.entering_after_terminated {
                        self.initialized_locals = entry.clone();
                    } else {
                        self.initialized_locals = self
                            .initialized_locals
                            .intersection(entry)
                            .copied()
                            .collect();
                    }
                }
                self.const_locals.clear();
                self.active_label_edges = None;
                if !matches!(stmt.as_ref(), Stmt::Case { .. } | Stmt::Default(..)) {
                    self.entering_after_terminated = false;
                }
                self.null_ptr_locals.clear();
                self.check_stmt(stmt, true);
            }
            Stmt::Default(inner, _) => {
                if let Some(BreakTarget::Switch { entry, .. }) = self
                    .break_stack
                    .iter()
                    .rev()
                    .find(|t| matches!(t, BreakTarget::Switch { .. }))
                {
                    if self.entering_after_terminated {
                        self.initialized_locals = entry.clone();
                    } else {
                        self.initialized_locals = self
                            .initialized_locals
                            .intersection(entry)
                            .copied()
                            .collect();
                    }
                }
                self.const_locals.clear();
                self.active_label_edges = None;
                if !matches!(inner.as_ref(), Stmt::Case { .. } | Stmt::Default(..)) {
                    self.entering_after_terminated = false;
                }
                self.null_ptr_locals.clear();
                self.check_stmt(inner, true);
            }
            Stmt::Asm(asm) => self.check_asm_stmt(asm),
            Stmt::Break(span) => {
                if self.loop_depth == 0 && self.switch_depth == 0 {
                    self.emit_type_error(
                        "`break` statement not within loop or switch",
                        span.clone(),
                        "move `break` inside a loop or switch statement",
                    );
                } else if let Some(target) = self.break_stack.last_mut() {
                    let breaks = match target {
                        BreakTarget::Loop { breaks, .. } | BreakTarget::Switch { breaks, .. } => {
                            breaks
                        }
                    };
                    match breaks {
                        None => *breaks = Some(self.initialized_locals.clone()),
                        Some(existing) => {
                            *existing = existing
                                .intersection(&self.initialized_locals)
                                .copied()
                                .collect();
                        }
                    }
                }
            }
            Stmt::Continue(span) => {
                if self.loop_depth == 0 {
                    self.emit_type_error(
                        "`continue` statement not within a loop",
                        span.clone(),
                        "move `continue` inside a loop statement",
                    );
                } else if let Some(BreakTarget::Loop { continues, .. }) = self
                    .break_stack
                    .iter_mut()
                    .rev()
                    .find(|t| matches!(t, BreakTarget::Loop { .. }))
                {
                    match continues {
                        None => *continues = Some(self.initialized_locals.clone()),
                        Some(existing) => {
                            *existing = existing
                                .intersection(&self.initialized_locals)
                                .copied()
                                .collect();
                        }
                    }
                }
            }
            Stmt::Goto(name, _) => {
                let key = self.resolve_label_key(name);
                self.label_goto_edges
                    .entry(key)
                    .or_default()
                    .push((self.initialized_locals.clone(), self.const_locals.clone()));
            }
            Stmt::Error(_) => {}
        }
    }

    fn check_asm_stmt(&mut self, asm: &AsmStmt) {
        for op in &asm.inputs {
            let _ = self.check_expr_raw(&op.expr);
        }
        for op in &asm.outputs {
            let trimmed = op.constraint.trim_start();
            let is_write_only = trimmed.starts_with('=');
            if is_write_only {
                let mut target = &op.expr;
                while let ExprKind::Paren(inner) = &target.kind {
                    target = inner;
                }
                if let ExprKind::Ident(name) = &target.kind {
                    let ty = self.resolve_ident_mode(name, target, false);
                    let mut cur = &op.expr;
                    loop {
                        self.set_expr_type(cur, ty);
                        if let ExprKind::Paren(inner) = &cur.kind {
                            cur = inner;
                        } else {
                            break;
                        }
                    }
                    if self.unevaluated_depth == 0 {
                        if let Some(sym_id) =
                            self.expr_symbols.get(target.expr_id).copied().flatten()
                        {
                            self.initialized_locals.insert(sym_id);
                            self.written_locals.insert(sym_id);
                            self.null_ptr_locals.remove(&sym_id);
                            self.invalidate_const_local(sym_id);
                        }
                    }
                    continue;
                }
            }
            let _ = self.check_expr_raw(&op.expr);
            if self.unevaluated_depth == 0 {
                self.invalidate_const_expr_target(&op.expr);
                let mut inner = &op.expr;
                while let ExprKind::Paren(e) = &inner.kind {
                    inner = e;
                }
                if let ExprKind::Ident(name) = &inner.kind {
                    if let Some(&sym_id) = self.sym_scopes.lookup(name) {
                        self.null_ptr_locals.remove(&sym_id);
                    }
                }
            }
        }
    }

    fn check_static_assert(&mut self, sa: &StaticAssert) {
        match self.eval_const_expr(&sa.cond) {
            None => {
                self.diags.push_boxed(bind_error(
                    "E-C-CONST",
                    "static assertion expression is not an integer constant expression",
                    sa.cond.span.clone(),
                    "use a compile-time constant expression",
                ));
            }
            Some(val) if !val.is_nonzero() => {
                let msg = match &sa.message {
                    Some(s) => format!(
                        "static assertion failed: {}",
                        String::from_utf8_lossy(&s.bytes)
                    ),
                    None => "static assertion failed".to_owned(),
                };
                self.diags.push_boxed(type_error(
                    "E-C-STATIC-ASSERT",
                    msg,
                    sa.span.clone(),
                    "fix the failing compile-time condition",
                ));
            }
            Some(_) => {}
        }
    }

    // ========================================================================
    // Expressions & type checking
    // ========================================================================

    fn check_expr_decayed(&mut self, expr: &Expr) -> TypeId {
        let ty = self.check_expr_raw(expr);
        self.types.decay(ty)
    }

    fn check_expr_raw(&mut self, expr: &Expr) -> TypeId {
        if !self.enter_depth(&expr.span) {
            return self.set_expr_type(expr, CTypeArena::ERROR);
        }
        let ty = self.check_expr_inner(expr);
        self.leave_depth();
        self.set_expr_type(expr, ty)
    }

    fn check_expr_inner(&mut self, expr: &Expr) -> TypeId {
        match &expr.kind {
            ExprKind::Error => CTypeArena::ERROR,
            ExprKind::Ident(name) => self.resolve_ident_expr(name, expr),
            ExprKind::Int(lit) => self.int_lit_type(lit),
            ExprKind::Float(lit) => match lit.suffix {
                crate::c_v2::FloatSuffix::Float | crate::c_v2::FloatSuffix::Float32 => {
                    CTypeArena::FLOAT
                }
                crate::c_v2::FloatSuffix::LongDouble => CTypeArena::LONG_DOUBLE,
                crate::c_v2::FloatSuffix::Float128 => CTypeArena::FLOAT128,
                _ => CTypeArena::DOUBLE,
            },
            ExprKind::Char(ch) => match ch.prefix {
                crate::c_v2::StringPrefix::L => self.types.wchar_type(),
                crate::c_v2::StringPrefix::U16 => CTypeArena::USHORT,
                crate::c_v2::StringPrefix::U32 => CTypeArena::UINT,
                _ => CTypeArena::INT,
            },
            ExprKind::Str(parts) => {
                let len = string_code_unit_count(parts) + 1;
                let elem = match parts.first().map(|p| p.prefix) {
                    Some(crate::c_v2::StringPrefix::L) => self.types.wchar_type(),
                    Some(crate::c_v2::StringPrefix::U16) => CTypeArena::USHORT,
                    Some(crate::c_v2::StringPrefix::U32) => CTypeArena::UINT,
                    _ => CTypeArena::CHAR,
                };
                self.types.array_of(elem, Some(len))
            }
            ExprKind::Bool(_) => CTypeArena::BOOL,
            ExprKind::Nullptr => CTypeArena::VOID_PTR,
            ExprKind::LabelAddr(_) => CTypeArena::VOID_PTR,
            ExprKind::Paren(inner) => self.check_expr_raw(inner),
            ExprKind::Unary(op, operand) => self.check_unary(*op, operand, &expr.span),
            ExprKind::PostInc(operand) | ExprKind::PostDec(operand) => {
                let ty = self.check_expr_raw(operand);
                self.check_modifiable(ty, &operand.span);
                if self.unevaluated_depth == 0 {
                    self.invalidate_const_expr_target(operand);
                }
                self.types.unqual(ty)
            }
            ExprKind::Binary(op, lhs, rhs) => self.check_binary(*op, lhs, rhs),
            ExprKind::Assign(op, lhs, rhs) => self.check_assign(*op, lhs, rhs, &expr.span),
            ExprKind::Conditional {
                cond,
                then_expr,
                else_expr,
            } => {
                let _ = self.check_expr_decayed(cond);
                let const_cond = self.eval_const_bool(cond);
                let mut then_non_null = BTreeSet::new();
                let mut else_non_null = BTreeSet::new();
                self.non_null_syms_for_branch(cond, true, &mut then_non_null);
                self.non_null_syms_for_branch(cond, false, &mut else_non_null);
                let before_null = self.null_ptr_locals.clone();
                let (lt, rt, final_null) = match const_cond {
                    Some(true) => {
                        for s in &then_non_null {
                            self.null_ptr_locals.remove(s);
                        }
                        let lt = match then_expr {
                            Some(t) => self.check_expr_decayed(t),
                            None => {
                                let ct = self.expr_type_or_check(cond);
                                self.types.decay(ct)
                            }
                        };
                        let after_then_null = self.null_ptr_locals.clone();
                        let rt = self.with_unevaluated(|s| s.check_expr_decayed(else_expr));
                        (lt, rt, after_then_null)
                    }
                    Some(false) => {
                        let lt = match then_expr {
                            Some(t) => self.with_unevaluated(|s| s.check_expr_decayed(t)),
                            None => {
                                let ct = self.expr_type_or_check(cond);
                                self.types.decay(ct)
                            }
                        };
                        self.null_ptr_locals = before_null;
                        for s in &else_non_null {
                            self.null_ptr_locals.remove(s);
                        }
                        let rt = self.check_expr_decayed(else_expr);
                        (lt, rt, self.null_ptr_locals.clone())
                    }
                    None => {
                        for s in &then_non_null {
                            self.null_ptr_locals.remove(s);
                        }
                        let lt = match then_expr {
                            Some(t) => self.check_expr_decayed(t),
                            None => {
                                let ct = self.expr_type_or_check(cond);
                                self.types.decay(ct)
                            }
                        };
                        let after_then_null = self.null_ptr_locals.clone();
                        self.null_ptr_locals = before_null;
                        for s in &else_non_null {
                            self.null_ptr_locals.remove(s);
                        }
                        let rt = self.check_expr_decayed(else_expr);
                        let merged = after_then_null
                            .intersection(&self.null_ptr_locals)
                            .copied()
                            .collect();
                        (lt, rt, merged)
                    }
                };
                self.null_ptr_locals = final_null;
                let then_is_npc = then_expr
                    .as_deref()
                    .is_some_and(|t| self.is_null_ptr_const(t));
                let else_is_npc = self.is_null_ptr_const(else_expr);
                self.merge_cond_types(lt, rt, then_is_npc, else_is_npc)
            }
            ExprKind::Comma(a, b) => {
                let _ = self.check_expr_raw(a);
                self.check_expr_decayed(b)
            }
            ExprKind::Cast(tn, inner) => {
                let ty = self.resolve_type_name(tn);
                let _ = self.check_expr_raw(inner);
                self.types.unqual(ty)
            }
            ExprKind::CompoundLiteral(tn, init) => {
                let ty = self.resolve_type_name(tn);
                let (completed, _) = self.check_initializer(ty, init, &expr.span, "");
                completed
            }
            ExprKind::Call(callee, args) => self.check_call(callee, args),
            ExprKind::Index(base, idx) => {
                let raw_bt = self.check_expr_raw(base);
                let bt = self.types.decay(raw_bt);
                let it = self.check_expr_decayed(idx);
                self.check_array_index_bounds(base, raw_bt, idx, false);
                if let CTypeKind::Ptr(elem) = self.types.get(bt).kind {
                    elem
                } else if let CTypeKind::Ptr(elem) = self.types.get(it).kind {
                    elem
                } else {
                    CTypeArena::ERROR
                }
            }
            ExprKind::Member(base, field) => {
                let bt = self.check_expr_raw(base);
                self.check_member_access(bt, field, &expr.span)
            }
            ExprKind::PtrMember(base, field) => {
                let bt = self.check_expr_decayed(base);
                if self.unevaluated_depth == 0 && self.is_obvious_null_ptr(base) {
                    self.diags.push_boxed(type_error(
                        "E-CHECK-NULL-DEREF",
                        "dereference of null pointer",
                        base.span.clone(),
                        "check that the pointer is non-null before dereferencing",
                    ));
                }
                if let CTypeKind::Ptr(pointee) = self.types.get(bt).kind {
                    self.check_member_access(pointee, field, &expr.span)
                } else {
                    if !matches!(self.types.get(bt).kind, CTypeKind::Error) {
                        self.diags.push_boxed(type_error(
                            "E-TYPE-UNKNOWN-FIELD",
                            format!(
                                "member access `->{field}` requires a pointer to struct or union"
                            ),
                            expr.span.clone(),
                            "use `->` only on a pointer to a struct or union",
                        ));
                    }
                    CTypeArena::ERROR
                }
            }
            ExprKind::SizeofExpr(inner) => {
                let ty = self.with_unevaluated(|s| s.check_expr_raw(inner));
                if let Some(sz) = self.sizeof_for_expr(ty) {
                    self.const_values
                        .insert(expr.expr_id as u32, ConstVal::UInt(u128::from(sz)));
                }
                self.size_t_type()
            }
            ExprKind::SizeofType(tn) => {
                let ty = self.resolve_type_name(tn);
                if !self.config.standard.is_gnu()
                    && matches!(self.types.get(ty).kind, CTypeKind::Void)
                {
                    self.emit_type_error(
                        "invalid application of `sizeof` to incomplete type `void`",
                        expr.span.clone(),
                        "pass a complete type to `sizeof` or compile in GNU mode",
                    );
                }
                if let Some(sz) = self.sizeof_for_expr(ty) {
                    self.const_values
                        .insert(expr.expr_id as u32, ConstVal::UInt(u128::from(sz)));
                }
                self.size_t_type()
            }
            ExprKind::AlignofExpr(inner) => {
                let ty = self.with_unevaluated(|s| s.check_expr_raw(inner));
                if let Some(al) = self.alignof_for_expr(ty) {
                    self.const_values
                        .insert(expr.expr_id as u32, ConstVal::UInt(u128::from(al)));
                }
                self.size_t_type()
            }
            ExprKind::AlignofType(tn) => {
                let ty = self.resolve_type_name(tn);
                if let Some(al) = self.alignof_for_expr(ty) {
                    self.const_values
                        .insert(expr.expr_id as u32, ConstVal::UInt(u128::from(al)));
                }
                self.size_t_type()
            }
            ExprKind::Generic {
                controlling,
                assocs,
            } => self.check_generic(expr.expr_id, controlling, assocs, &expr.span),
            ExprKind::StmtExpr(items) => {
                self.sym_scopes.push();
                self.tag_scopes.push();
                let mut local_lbls = BTreeMap::new();
                for item in items {
                    if let BlockItem::LocalLabels(names, _) = item {
                        for n in names {
                            let id = self.next_local_label_id;
                            self.next_local_label_id += 1;
                            local_lbls.insert(n.clone(), format!("__local#{id}#{n}"));
                        }
                    }
                }
                let pushed_lbls = !local_lbls.is_empty();
                if pushed_lbls {
                    self.local_label_scopes.push(local_lbls);
                }
                let mut last_ty = CTypeArena::VOID;
                for item in items {
                    match item {
                        BlockItem::Decl(d) => self.check_declaration(d, false),
                        BlockItem::StaticAssert(sa) => self.check_static_assert(sa),
                        BlockItem::LocalLabels(..) => {}
                        BlockItem::Stmt(s) => {
                            last_ty = self.check_stmt_expr_item(s);
                        }
                    }
                }
                if pushed_lbls {
                    self.local_label_scopes.pop();
                }
                self.tag_scopes.pop();
                self.sym_scopes.pop();
                last_ty
            }
            ExprKind::VaArg(ap, tn) => {
                let _ = self.check_expr_raw(ap);
                self.resolve_type_name(tn)
            }
            ExprKind::Offsetof(tn, steps) => {
                let mut cur_ty = self.resolve_type_name(tn);
                let mut const_off: u64 = 0;
                let mut all_const = true;
                let mut valid = true;
                for step in steps {
                    match step {
                        OffsetofStep::Field(name) => {
                            if !valid {
                                continue;
                            }
                            let CTypeKind::Record(rid) = self.types.get(cur_ty).kind else {
                                valid = false;
                                continue;
                            };
                            let Some(found) = self.types.lookup_field(rid, name) else {
                                valid = false;
                                continue;
                            };
                            if found.bit_width.is_some() {
                                self.emit_type_error(
                                    format!("cannot compute offset of bit-field `{name}`"),
                                    expr.span.clone(),
                                    "`offsetof` cannot be applied to bit-field members",
                                );
                                valid = false;
                                continue;
                            }
                            if all_const {
                                match const_off.checked_add(found.byte_offset) {
                                    Some(next) => const_off = next,
                                    None => valid = false,
                                }
                            }
                            cur_ty = found.ty;
                        }
                        OffsetofStep::Index(idx_expr) => {
                            let _ = self.check_expr_raw(idx_expr);
                            if !valid {
                                continue;
                            }
                            let CTypeKind::Array { elem, .. } = self.types.get(cur_ty).kind else {
                                valid = false;
                                continue;
                            };
                            if let Some(idx) =
                                self.eval_const_expr(idx_expr).and_then(|v| v.as_u64())
                            {
                                if all_const {
                                    match self
                                        .types
                                        .sizeof(elem)
                                        .and_then(|sz| sz.checked_mul(idx))
                                        .and_then(|delta| const_off.checked_add(delta))
                                    {
                                        Some(next) => const_off = next,
                                        None => valid = false,
                                    }
                                }
                            } else {
                                all_const = false;
                            }
                            cur_ty = elem;
                        }
                    }
                }
                if all_const && valid {
                    self.const_values
                        .insert(expr.expr_id as u32, ConstVal::UInt(u128::from(const_off)));
                }
                self.size_t_type()
            }
            ExprKind::TypesCompatibleP(t1, t2) => {
                let raw_a = self.resolve_type_name(t1);
                let raw_b = self.resolve_type_name(t2);
                let a = self.unqual_for_types_compat(raw_a);
                let b = self.unqual_for_types_compat(raw_b);
                let res = i128::from(self.types.types_compatible(a, b));
                self.const_values
                    .insert(expr.expr_id as u32, ConstVal::Int(res));
                CTypeArena::INT
            }
            ExprKind::ChooseExpr(cond, a, b) => match self.eval_const_expr(cond) {
                None => {
                    self.diags.push_boxed(bind_error(
                        "E-C-CONST",
                        "first argument to `__builtin_choose_expr` must be a constant expression",
                        cond.span.clone(),
                        "use an integer constant expression as the condition",
                    ));
                    CTypeArena::ERROR
                }
                Some(v) if v.is_nonzero() => self.check_expr_raw(a),
                Some(_) => self.check_expr_raw(b),
            },
        }
    }

    fn check_stmt_expr_item(&mut self, stmt: &Stmt) -> TypeId {
        match stmt {
            Stmt::Expr(Some(e), _) => self.check_expr_raw(e),
            Stmt::Label(_, _, inner, _) => self.check_stmt_expr_item(inner),
            Stmt::Case {
                low, high, stmt, ..
            } => {
                let _ = self.eval_const_expr(low);
                if let Some(h) = high {
                    let _ = self.eval_const_expr(h);
                }
                self.check_stmt_expr_item(stmt)
            }
            Stmt::Default(inner, _) => self.check_stmt_expr_item(inner),
            other => {
                self.check_stmt(other, true);
                CTypeArena::VOID
            }
        }
    }

    fn size_t_type(&self) -> TypeId {
        if self.config.target.pointer_width >= 8 {
            CTypeArena::ULONG
        } else {
            CTypeArena::UINT
        }
    }

    fn int_lit_type(&self, lit: &crate::c_v2::IntLit) -> TypeId {
        let lp64 = self.config.target.pointer_width >= 8;
        let long_max = if lp64 {
            i64::MAX as u128
        } else {
            i32::MAX as u128
        };
        let ulong_max = if lp64 {
            u64::MAX as u128
        } else {
            u32::MAX as u128
        };
        let is_non_decimal = lit.raw.starts_with("0x")
            || lit.raw.starts_with("0X")
            || lit.raw.starts_with("0b")
            || lit.raw.starts_with("0B")
            || (lit.raw.starts_with('0')
                && lit.raw.len() > 1
                && lit.raw.as_bytes()[1].is_ascii_digit());
        let v = lit.value;
        if lit.unsigned {
            if lit.long_count >= 2 {
                if v <= u64::MAX as u128 {
                    CTypeArena::ULLONG
                } else {
                    CTypeArena::UINT128
                }
            } else if lit.long_count == 1 {
                if v <= ulong_max {
                    CTypeArena::ULONG
                } else if v <= u64::MAX as u128 {
                    CTypeArena::ULLONG
                } else {
                    CTypeArena::UINT128
                }
            } else if v <= u32::MAX as u128 {
                CTypeArena::UINT
            } else if v <= ulong_max {
                CTypeArena::ULONG
            } else if v <= u64::MAX as u128 {
                CTypeArena::ULLONG
            } else {
                CTypeArena::UINT128
            }
        } else if lit.long_count >= 2 {
            if v <= i64::MAX as u128 {
                CTypeArena::LLONG
            } else if is_non_decimal && v <= u64::MAX as u128 {
                CTypeArena::ULLONG
            } else {
                CTypeArena::INT128
            }
        } else if lit.long_count == 1 {
            if v <= long_max {
                CTypeArena::LONG
            } else if is_non_decimal && v <= ulong_max {
                CTypeArena::ULONG
            } else if v <= i64::MAX as u128 {
                CTypeArena::LLONG
            } else if is_non_decimal && v <= u64::MAX as u128 {
                CTypeArena::ULLONG
            } else {
                CTypeArena::INT128
            }
        } else if v <= i32::MAX as u128 {
            CTypeArena::INT
        } else if is_non_decimal && v <= u32::MAX as u128 {
            CTypeArena::UINT
        } else if v <= long_max {
            CTypeArena::LONG
        } else if is_non_decimal && v <= ulong_max {
            CTypeArena::ULONG
        } else if v <= i64::MAX as u128 {
            CTypeArena::LLONG
        } else if is_non_decimal && v <= u64::MAX as u128 {
            CTypeArena::ULLONG
        } else {
            CTypeArena::INT128
        }
    }

    fn char_lit_val(&self, ch: &crate::c_v2::CharLit) -> (ConstVal, TypeId) {
        match ch.prefix {
            crate::c_v2::StringPrefix::L => {
                let ty = self.types.wchar_type();
                (
                    self.cast_const_val(ConstVal::UInt(u128::from(ch.value)), ty),
                    ty,
                )
            }
            crate::c_v2::StringPrefix::U16 => (
                ConstVal::UInt(u128::from(ch.value & 0xffff)),
                CTypeArena::USHORT,
            ),
            crate::c_v2::StringPrefix::U32 => {
                (ConstVal::UInt(u128::from(ch.value)), CTypeArena::UINT)
            }
            crate::c_v2::StringPrefix::U8 => {
                (ConstVal::Int(i128::from(ch.value & 0xff)), CTypeArena::INT)
            }
            crate::c_v2::StringPrefix::None => {
                // Single-byte narrow char literal is signed when target `char` is signed (P2 #32).
                let v = if ch.value <= 0xff && !self.config.char_unsigned {
                    i128::from((ch.value as u8) as i8)
                } else {
                    i128::from(ch.value as i32)
                };
                (ConstVal::Int(v), CTypeArena::INT)
            }
        }
    }

    fn expr_type_or_check(&mut self, expr: &Expr) -> TypeId {
        self.expr_types
            .get(expr.expr_id)
            .copied()
            .filter(|&t| t != CTypeArena::ERROR)
            .unwrap_or_else(|| self.check_expr_decayed(expr))
    }

    fn resolve_ident_expr(&mut self, name: &str, expr: &Expr) -> TypeId {
        self.resolve_ident_mode(name, expr, true)
    }

    fn resolve_ident_mode(&mut self, name: &str, expr: &Expr, is_read: bool) -> TypeId {
        if self.in_function && matches!(name, "__func__" | "__FUNCTION__" | "__PRETTY_FUNCTION__") {
            let cc = self.types.qualify(CTypeArena::CHAR, true, false, false);
            return self.types.ptr_to(cc);
        }
        if let Some(&sym_id) = self.sym_scopes.lookup(name) {
            self.symbols[sym_id.0 as usize].referenced = true;
            self.set_expr_symbol(expr, sym_id);
            if self.deprecated_syms.contains(&sym_id) {
                self.emit_warning(
                    "W-C23-DEPRECATED",
                    format!("use of deprecated symbol `{name}`"),
                    expr.span.clone(),
                    "migrate away from the deprecated symbol",
                );
            }
            if is_read && self.in_function && self.unevaluated_depth == 0 {
                let sym = &self.symbols[sym_id.0 as usize];
                if !sym.is_file_scope
                    && sym.kind == SymbolKind::Var
                    && sym.storage != SymbolStorage::Static
                    && sym.storage != SymbolStorage::Extern
                    && !self.initialized_locals.contains(&sym_id)
                    && !self.poisoned_locals.contains(&sym_id)
                {
                    let decl_span = sym.span.clone();
                    let enclosing_loop_writes = self.break_stack.iter().any(|t| {
                        matches!(t, BreakTarget::Loop { pure_writes, .. } if pure_writes.contains(&sym_id))
                    });
                    let can_reach_via_backedge =
                        enclosing_loop_writes || (self.fn_has_goto && self.seen_label_in_fn);
                    let is_definite = !self.fn_pure_written_or_addr_taken.contains(&sym_id)
                        || (!self.written_locals.contains(&sym_id)
                            && !self.addr_taken_locals.contains(&sym_id)
                            && !can_reach_via_backedge);
                    let mut diag = if is_definite || !self.config.standard.is_gnu() {
                        Diagnostic::user_source_with_span(
                            "E-CHECK-UNINIT-READ",
                            "type_check",
                            format!("read of uninitialized local variable `{name}`"),
                            expr.span.clone(),
                            "initialize the variable on all paths before reading it",
                        )
                    } else {
                        Diagnostic::warning_with_span(
                            "W-CHECK-MAYBE-UNINIT",
                            "type_check",
                            format!("variable `{name}` may be uninitialized on this path"),
                            expr.span.clone(),
                            "initialize the variable on all paths before reading it",
                        )
                    };
                    diag.related.push(utiny_base::diagnostic::RelatedSpan::new(
                        decl_span.file,
                        decl_span.start,
                        decl_span.end,
                        format!("variable `{name}` declared here without initializer"),
                    ));
                    self.diags.push_boxed(diag);
                    // Avoid cascading duplicate uninit reports for the same variable.
                    self.initialized_locals.insert(sym_id);
                }
                self.read_locals.insert(sym_id);
            }
            if self.poisoned_locals.contains(&sym_id) {
                return CTypeArena::ERROR;
            }
            return self.symbols[sym_id.0 as usize].ty;
        }
        if name.starts_with("__builtin_") {
            return CTypeArena::ERROR;
        }
        let suggestion = self.sym_scopes.find_similar_name(name).map(str::to_owned);
        let suffix = did_you_mean_message(suggestion.as_deref());
        let msg = if suffix.is_empty() {
            format!("use of undeclared identifier `{name}`")
        } else {
            format!("use of undeclared identifier `{name}`; {suffix}")
        };
        let help = if let Some(sim) = suggestion.as_deref() {
            format!("a similar name exists: `{sim}`")
        } else {
            "declare the identifier before referencing it".to_owned()
        };
        let mut diag = bind_error("E-C-UNDEF", msg, expr.span.clone(), help);
        if let Some(sim) = suggestion.as_deref() {
            if let Some(&sim_id) = self.sym_scopes.lookup(sim) {
                let s = &self.symbols[sim_id.0 as usize].span;
                diag.related.push(utiny_base::diagnostic::RelatedSpan::new(
                    s.file.clone(),
                    s.start,
                    s.end,
                    format!("`{sim}` declared here"),
                ));
            }
        }
        self.diags.push_boxed(diag);
        CTypeArena::ERROR
    }

    fn check_modifiable(&mut self, ty: TypeId, span: &SourceSpan) {
        match self.types.get(ty).kind {
            CTypeKind::Error => return,
            CTypeKind::Array { .. } => {
                self.emit_type_error(
                    "cannot modify expression of array type",
                    span.clone(),
                    "arrays are not modifiable lvalues",
                );
                return;
            }
            CTypeKind::Func { .. } => {
                self.emit_type_error(
                    "cannot modify expression of function type",
                    span.clone(),
                    "functions are not modifiable lvalues",
                );
                return;
            }
            _ => {}
        }
        if self.types.get(ty).is_const {
            self.diags.push_boxed(type_error(
                "E-TYPE-CONST-WRITE",
                "cannot assign to const-qualified object",
                span.clone(),
                "remove `const` or assign to a non-const object",
            ));
        }
    }

    fn check_array_index_bounds(
        &mut self,
        base: &Expr,
        raw_bt: TypeId,
        idx: &Expr,
        allow_one_past_end: bool,
    ) {
        if let CTypeKind::Array {
            len: Some(arr_len), ..
        } = self.types.get(raw_bt).kind
            && let Some(cv) = self.eval_const_expr_quiet(idx)
            && let Some(iv) = cv.as_i128()
            && (iv < 0
                || if allow_one_past_end {
                    (iv as u128) > u128::from(arr_len)
                } else {
                    (iv as u128) >= u128::from(arr_len)
                })
        {
            let mut exempt = false;
            if self.config.standard.is_gnu() && iv >= 0 {
                let mut b = base;
                while let ExprKind::Paren(inner) = &b.kind {
                    b = inner;
                }
                let member_info = match &b.kind {
                    ExprKind::Member(rec_expr, field) => self
                        .expr_types
                        .get(rec_expr.expr_id)
                        .copied()
                        .map(|t| (self.types.unqual(t), field.as_str())),
                    ExprKind::PtrMember(rec_expr, field) => self
                        .expr_types
                        .get(rec_expr.expr_id)
                        .copied()
                        .and_then(|t| {
                            let pty = self.types.decay(t);
                            match self.types.get(pty).kind {
                                CTypeKind::Ptr(pointee) => {
                                    Some((self.types.unqual(pointee), field.as_str()))
                                }
                                _ => None,
                            }
                        }),
                    _ => None,
                };
                if let Some((rty, field)) = member_info
                    && let CTypeKind::Record(rid) = self.types.get(rty).kind
                {
                    let rec = self.types.record(rid);
                    exempt = match rec.kind {
                        RecordKind::Union => true,
                        RecordKind::Struct => {
                            arr_len <= 1
                                && rec
                                    .fields
                                    .last()
                                    .is_some_and(|lf| lf.name.as_deref() == Some(field))
                        }
                    };
                }
            }
            if self.unevaluated_depth == 0 && !exempt {
                self.diags.push_boxed(type_error(
                    "E-CHECK-ARRAY-BOUNDS",
                    format!("array index {iv} is out of bounds for array of length {arr_len}"),
                    idx.span.clone(),
                    format!("use an index in range `0..{}`", arr_len.saturating_sub(1)),
                ));
            }
        }
    }

    fn peek_lvalue_type_readonly(&self, expr: &Expr) -> Option<TypeId> {
        match &expr.kind {
            ExprKind::Paren(inner) => self.peek_lvalue_type_readonly(inner),
            ExprKind::Ident(name) => self
                .sym_scopes
                .lookup(name)
                .map(|&sid| self.symbols[sid.0 as usize].ty),
            ExprKind::Member(base, field) => {
                let bt = self.peek_lvalue_type_readonly(base)?;
                if let CTypeKind::Record(rid) = self.types.get(bt).kind {
                    self.types.lookup_field(rid, field).map(|f| f.ty)
                } else {
                    None
                }
            }
            ExprKind::Index(base, _) => {
                let bt = self.peek_lvalue_type_readonly(base)?;
                match self.types.get(bt).kind {
                    CTypeKind::Array { elem, .. } => Some(elem),
                    _ => None,
                }
            }
            _ => None,
        }
    }

    fn check_addr_of_lvalue(&mut self, expr: &Expr, is_outermost: bool) -> TypeId {
        match &expr.kind {
            ExprKind::Paren(inner) => {
                let t = self.check_addr_of_lvalue(inner, is_outermost);
                self.set_expr_type(expr, t);
                t
            }
            ExprKind::Ident(name) => {
                let t = self.resolve_ident_mode(name, expr, false);
                self.set_expr_type(expr, t);
                if self.unevaluated_depth == 0
                    && let Some(&sym_id) = self.sym_scopes.lookup(name)
                {
                    self.initialized_locals.insert(sym_id);
                    self.read_locals.insert(sym_id);
                    self.null_ptr_locals.remove(&sym_id);
                    self.addr_taken_locals.insert(sym_id);
                    self.invalidate_const_local(sym_id);
                }
                t
            }
            ExprKind::Member(base, field) => {
                let bt = self.check_addr_of_lvalue(base, false);
                let ft = self.check_member_access(bt, field, &expr.span);
                self.set_expr_type(expr, ft);
                ft
            }
            ExprKind::Index(base, idx) => {
                let is_array_base = self
                    .peek_lvalue_type_readonly(base)
                    .is_some_and(|t| matches!(self.types.get(t).kind, CTypeKind::Array { .. }));
                let raw_bt = if is_array_base {
                    self.check_addr_of_lvalue(base, false)
                } else {
                    self.check_expr_raw(base)
                };
                let bt = self.types.decay(raw_bt);
                let it = self.check_expr_decayed(idx);
                self.check_array_index_bounds(base, raw_bt, idx, is_outermost);
                let elem_ty = if let CTypeKind::Ptr(elem) = self.types.get(bt).kind {
                    elem
                } else if let CTypeKind::Ptr(elem) = self.types.get(it).kind {
                    elem
                } else {
                    CTypeArena::ERROR
                };
                self.set_expr_type(expr, elem_ty);
                elem_ty
            }
            _ => {
                if matches!(
                    expr.kind,
                    ExprKind::Int(_) | ExprKind::Float(_) | ExprKind::Char(_)
                ) {
                    self.diags.push_boxed(type_error(
                        "E-C11-LVALUE",
                        "cannot take the address of an rvalue",
                        expr.span.clone(),
                        "take the address of an addressable lvalue",
                    ));
                }
                let t = self.check_expr_raw(expr);
                self.set_expr_type(expr, t);
                t
            }
        }
    }

    fn check_unary(&mut self, op: UnaryOp, operand: &Expr, span: &SourceSpan) -> TypeId {
        match op {
            UnaryOp::PreInc | UnaryOp::PreDec => {
                let ty = self.check_expr_raw(operand);
                self.check_modifiable(ty, &operand.span);
                if self.unevaluated_depth == 0 {
                    self.invalidate_const_expr_target(operand);
                }
                self.types.unqual(ty)
            }
            UnaryOp::AddrOf => {
                let ty = self.check_addr_of_lvalue(operand, true);
                if matches!(self.types.get(ty).kind, CTypeKind::Error) {
                    CTypeArena::ERROR
                } else {
                    self.types.ptr_to(ty)
                }
            }
            UnaryOp::Deref => {
                let ty = self.check_expr_decayed(operand);
                match self.types.get(ty).kind {
                    CTypeKind::Ptr(pointee) => {
                        if matches!(self.types.get(pointee).kind, CTypeKind::Void) {
                            if self.config.standard.is_gnu() {
                                pointee
                            } else {
                                self.diags.push_boxed(type_error(
                                    "E-TYPE-INCOMPLETE",
                                    "dereferencing pointer to incomplete type `void`",
                                    span.clone(),
                                    "cast the `void*` to a pointer to a complete object type before dereferencing",
                                ));
                                CTypeArena::ERROR
                            }
                        } else {
                            if self.unevaluated_depth == 0 && self.is_obvious_null_ptr(operand) {
                                self.diags.push_boxed(type_error(
                                    "E-CHECK-NULL-DEREF",
                                    "dereference of null pointer",
                                    operand.span.clone(),
                                    "check that the pointer is non-null before dereferencing",
                                ));
                            }
                            pointee
                        }
                    }
                    CTypeKind::Error => CTypeArena::ERROR,
                    _ => {
                        self.diags.push_boxed(type_error(
                            "E-TYPE-OPERATOR",
                            "indirection requires pointer operand",
                            span.clone(),
                            "dereference a pointer expression",
                        ));
                        CTypeArena::ERROR
                    }
                }
            }
            UnaryOp::Plus | UnaryOp::Minus => {
                let ty = self.check_expr_decayed(operand);
                if self.types.is_int(ty) {
                    self.types.int_promote(ty)
                } else {
                    ty
                }
            }
            UnaryOp::RealPart | UnaryOp::ImagPart => {
                let ty = self.check_expr_decayed(operand);
                match self.types.get(ty).kind {
                    CTypeKind::ComplexFloat => CTypeArena::FLOAT,
                    CTypeKind::ComplexDouble => CTypeArena::DOUBLE,
                    CTypeKind::ComplexLongDouble => CTypeArena::LONG_DOUBLE,
                    _ => ty,
                }
            }
            UnaryOp::BitNot => {
                let ty = self.check_expr_decayed(operand);
                if self.types.is_int(ty) {
                    self.types.int_promote(ty)
                } else {
                    ty
                }
            }
            UnaryOp::LogNot => {
                let _ = self.check_expr_decayed(operand);
                CTypeArena::INT
            }
        }
    }

    fn check_binary(&mut self, op: BinaryOp, lhs: &Expr, rhs: &Expr) -> TypeId {
        let lt = self.check_expr_decayed(lhs);
        let short_circuit = match op {
            BinaryOp::LogAnd => self.eval_const_bool(lhs) == Some(false),
            BinaryOp::LogOr => self.eval_const_bool(lhs) == Some(true),
            _ => false,
        };
        let saved_null = if matches!(op, BinaryOp::LogAnd | BinaryOp::LogOr) {
            let saved = self.null_ptr_locals.clone();
            let mut non_null = BTreeSet::new();
            self.non_null_syms_for_branch(lhs, op == BinaryOp::LogAnd, &mut non_null);
            for s in &non_null {
                self.null_ptr_locals.remove(s);
            }
            Some(saved)
        } else {
            None
        };
        let rt = if short_circuit {
            self.with_unevaluated(|s| s.check_expr_decayed(rhs))
        } else {
            self.check_expr_decayed(rhs)
        };
        if let Some(saved) = saved_null {
            self.null_ptr_locals = saved;
        }
        if matches!(self.types.get(lt).kind, CTypeKind::Error)
            || matches!(self.types.get(rt).kind, CTypeKind::Error)
        {
            return CTypeArena::ERROR;
        }
        if matches!(
            op,
            BinaryOp::Lt | BinaryOp::Gt | BinaryOp::Le | BinaryOp::Ge
        ) {
            let l_complex = matches!(
                self.types.get(lt).kind,
                CTypeKind::ComplexFloat | CTypeKind::ComplexDouble | CTypeKind::ComplexLongDouble
            );
            let r_complex = matches!(
                self.types.get(rt).kind,
                CTypeKind::ComplexFloat | CTypeKind::ComplexDouble | CTypeKind::ComplexLongDouble
            );
            if l_complex || r_complex {
                self.emit_type_error(
                    "ordered relational comparison is invalid on `_Complex` operands",
                    lhs.span.clone(),
                    "compare `__real__` and `__imag__` components individually",
                );
                return CTypeArena::ERROR;
            }
        }
        if matches!(op, BinaryOp::Div | BinaryOp::Rem) && self.types.is_int(rt) {
            if let Some(cv) = self.eval_const_expr_quiet(rhs) {
                if cv.as_i128() == Some(0) {
                    self.diags.push_boxed(type_error(
                        "E-CHECK-DIV-ZERO",
                        "division or remainder by zero",
                        rhs.span.clone(),
                        "ensure the divisor is non-zero",
                    ));
                }
            }
        }
        if matches!(
            op,
            BinaryOp::Lt | BinaryOp::Gt | BinaryOp::Le | BinaryOp::Ge | BinaryOp::Eq | BinaryOp::Ne
        ) && self.types.is_int(lt)
            && self.types.is_int(rt)
        {
            let ls = self.types.is_signed_int(lt);
            let rs = self.types.is_signed_int(rt);
            if ls != rs {
                let lhs_nonneg_lit = self
                    .eval_const_expr_quiet(lhs)
                    .and_then(|v| v.as_i128())
                    .is_some_and(|v| v >= 0);
                let rhs_nonneg_lit = self
                    .eval_const_expr_quiet(rhs)
                    .and_then(|v| v.as_i128())
                    .is_some_and(|v| v >= 0);
                let lit_exempt = (ls && lhs_nonneg_lit && !rs) || (rs && rhs_nonneg_lit && !ls);
                if !lit_exempt {
                    self.emit_warning(
                        "W-C11-SIGN-COMPARE",
                        "comparison of integer expressions with different signedness",
                        lhs.span.clone(),
                        "cast both operands explicitly to the same signedness",
                    );
                }
            }
        }
        if matches!(op, BinaryOp::Add | BinaryOp::Sub | BinaryOp::Mul)
            && self.types.is_int(lt)
            && self.types.is_int(rt)
            && self.types.is_signed_int(lt)
            && self.types.is_signed_int(rt)
        {
            let lu = self.types.unqual(lt);
            let ru = self.types.unqual(rt);
            let l_is_32 = matches!(self.types.get(lu).kind, CTypeKind::Int);
            let r_is_32 = matches!(self.types.get(ru).kind, CTypeKind::Int);
            if l_is_32 && r_is_32 {
                if let (Some(lv), Some(rv)) = (
                    self.eval_const_expr_quiet(lhs).and_then(|v| v.as_i128()),
                    self.eval_const_expr_quiet(rhs).and_then(|v| v.as_i128()),
                ) {
                    let full = match op {
                        BinaryOp::Add => lv.checked_add(rv),
                        BinaryOp::Sub => lv.checked_sub(rv),
                        BinaryOp::Mul => lv.checked_mul(rv),
                        _ => None,
                    };
                    if let Some(res) = full {
                        if res > i32::MAX as i128 || res < i32::MIN as i128 {
                            self.diags.push_boxed(type_error(
                                "E-CHECK-CONST-OVERFLOW",
                                format!("constant signed integer arithmetic overflow ({res})"),
                                lhs.span.clone(),
                                "use a wider integer type or reduce the constant operands",
                            ));
                        }
                    }
                }
            }
        }
        match op {
            BinaryOp::Lt
            | BinaryOp::Gt
            | BinaryOp::Le
            | BinaryOp::Ge
            | BinaryOp::Eq
            | BinaryOp::Ne
            | BinaryOp::LogAnd
            | BinaryOp::LogOr => CTypeArena::INT,
            BinaryOp::Shl | BinaryOp::Shr => self.types.int_promote(lt),
            BinaryOp::Add => {
                if self.types.is_ptr(lt) && self.types.is_ptr(rt) {
                    self.diags.push_boxed(type_error(
                        "E-TYPE-PTR-ARITH",
                        "invalid operands to binary `+` (cannot add two pointers)",
                        lhs.span.clone(),
                        "pointer addition requires one pointer and one integer operand",
                    ));
                    CTypeArena::ERROR
                } else if self.types.is_ptr(lt) {
                    lt
                } else if self.types.is_ptr(rt) {
                    rt
                } else {
                    self.types.usual_arith(lt, rt)
                }
            }
            BinaryOp::Sub => {
                if self.types.is_ptr(lt) && self.types.is_ptr(rt) {
                    if self.config.target.pointer_width >= 8 {
                        CTypeArena::LONG
                    } else {
                        CTypeArena::INT
                    }
                } else if self.types.is_ptr(lt) {
                    lt
                } else {
                    self.types.usual_arith(lt, rt)
                }
            }
            _ => self.types.usual_arith(lt, rt),
        }
    }

    fn check_assign(&mut self, op: AssignOp, lhs: &Expr, rhs: &Expr, span: &SourceSpan) -> TypeId {
        let mut parens = Vec::new();
        let mut target = lhs;
        while let ExprKind::Paren(inner) = &target.kind {
            parens.push(target);
            target = inner;
        }
        let lt = if op == AssignOp::Assign {
            if let ExprKind::Ident(name) = &target.kind {
                let t = self.resolve_ident_mode(name, target, false);
                self.set_expr_type(target, t);
                for p in &parens {
                    self.set_expr_type(p, t);
                }
                t
            } else {
                self.check_expr_raw(lhs)
            }
        } else {
            self.check_expr_raw(lhs)
        };
        let rt = self.check_expr_decayed(rhs);
        if matches!(self.types.get(lt).kind, CTypeKind::Error) {
            return CTypeArena::ERROR;
        }
        self.check_modifiable(lt, &lhs.span);
        if op == AssignOp::Assign {
            let _ = self.check_assignable(lt, rt, rhs, span);
        }
        if let ExprKind::Ident(name) = &target.kind {
            if let Some(&sym_id) = self.sym_scopes.lookup(name) {
                self.initialized_locals.insert(sym_id);
                self.written_locals.insert(sym_id);
                if self.unevaluated_depth == 0 {
                    if let Some(edges) = &mut self.active_label_edges {
                        for (_, consts) in edges.iter_mut() {
                            consts.remove(&sym_id);
                        }
                    }
                    if op == AssignOp::Assign {
                        self.record_const_local(sym_id, rhs, lt);
                    } else {
                        self.const_locals.remove(&sym_id);
                    }
                }
                if op == AssignOp::Assign && self.types.is_ptr(lt) {
                    if self.is_obvious_null_ptr(rhs) {
                        self.null_ptr_locals.insert(sym_id);
                    } else {
                        self.null_ptr_locals.remove(&sym_id);
                    }
                }
            }
        }
        self.types.unqual(lt)
    }

    fn merge_cond_types(
        &mut self,
        lt: TypeId,
        rt: TypeId,
        then_is_npc: bool,
        else_is_npc: bool,
    ) -> TypeId {
        if matches!(self.types.get(lt).kind, CTypeKind::Error) {
            return rt;
        }
        if matches!(self.types.get(rt).kind, CTypeKind::Error) {
            return lt;
        }
        if self.types.is_arithmetic(lt) && self.types.is_arithmetic(rt) {
            return self.types.usual_arith(lt, rt);
        }
        if then_is_npc && self.types.is_ptr(rt) {
            if let (CTypeKind::Ptr(lp), CTypeKind::Ptr(rp)) = (
                self.types.get(lt).kind.clone(),
                self.types.get(rt).kind.clone(),
            ) {
                let lpt = self.types.get(lp).clone();
                if matches!(lpt.kind, CTypeKind::Void)
                    && (lpt.is_const || lpt.is_volatile || lpt.is_restrict)
                {
                    let rpt = self.types.get(rp).clone();
                    let q = self.types.qualify(
                        rp,
                        rpt.is_const || lpt.is_const,
                        rpt.is_volatile || lpt.is_volatile,
                        rpt.is_restrict || lpt.is_restrict,
                    );
                    return self.types.ptr_to(q);
                }
            }
            return rt;
        }
        if else_is_npc && self.types.is_ptr(lt) {
            if let (CTypeKind::Ptr(lp), CTypeKind::Ptr(rp)) = (
                self.types.get(lt).kind.clone(),
                self.types.get(rt).kind.clone(),
            ) {
                let rpt = self.types.get(rp).clone();
                if matches!(rpt.kind, CTypeKind::Void)
                    && (rpt.is_const || rpt.is_volatile || rpt.is_restrict)
                {
                    let lpt = self.types.get(lp).clone();
                    let q = self.types.qualify(
                        lp,
                        lpt.is_const || rpt.is_const,
                        lpt.is_volatile || rpt.is_volatile,
                        lpt.is_restrict || rpt.is_restrict,
                    );
                    return self.types.ptr_to(q);
                }
            }
            return lt;
        }
        if let (CTypeKind::Ptr(lp), CTypeKind::Ptr(rp)) = (
            self.types.get(lt).kind.clone(),
            self.types.get(rt).kind.clone(),
        ) {
            let lpt = self.types.get(lp).clone();
            let rpt = self.types.get(rp).clone();
            if matches!(lpt.kind, CTypeKind::Void) && !matches!(rpt.kind, CTypeKind::Func { .. }) {
                let q = self.types.qualify(
                    lp,
                    lpt.is_const || rpt.is_const,
                    lpt.is_volatile || rpt.is_volatile,
                    lpt.is_restrict || rpt.is_restrict,
                );
                return self.types.ptr_to(q);
            }
            if matches!(rpt.kind, CTypeKind::Void) && !matches!(lpt.kind, CTypeKind::Func { .. }) {
                let q = self.types.qualify(
                    rp,
                    lpt.is_const || rpt.is_const,
                    lpt.is_volatile || rpt.is_volatile,
                    lpt.is_restrict || rpt.is_restrict,
                );
                return self.types.ptr_to(q);
            }
            return lt;
        }
        if self.types.is_ptr(lt) {
            lt
        } else if self.types.is_ptr(rt) {
            rt
        } else {
            lt
        }
    }

    fn check_call(&mut self, callee: &Expr, args: &[Expr]) -> TypeId {
        if let ExprKind::Ident(name) = &callee.kind {
            if let Some(ret_ty) = self.check_builtin_call_type(name, args) {
                return ret_ty;
            }
        }
        let ct = self.check_expr_decayed(callee);
        for a in args {
            let _ = self.check_expr_decayed(a);
        }
        match self.types.get(ct).kind.clone() {
            CTypeKind::Ptr(inner) => match self.types.get(inner).kind.clone() {
                CTypeKind::Func { ret, .. } => ret,
                _ => CTypeArena::ERROR,
            },
            CTypeKind::Func { ret, .. } => ret,
            _ => CTypeArena::ERROR,
        }
    }

    fn check_builtin_call_type(&mut self, name: &str, args: &[Expr]) -> Option<TypeId> {
        match name {
            "__builtin_expect" => {
                let first_ty = args
                    .first()
                    .map(|a| self.check_expr_decayed(a))
                    .unwrap_or(CTypeArena::LONG);
                for a in args.iter().skip(1) {
                    let _ = self.check_expr_decayed(a);
                }
                Some(first_ty)
            }
            "__builtin_constant_p" => {
                for a in args {
                    let _ = self.check_expr_raw(a);
                    let _ = self.eval_const_expr(a);
                }
                Some(CTypeArena::INT)
            }
            "__builtin_clz"
            | "__builtin_clzl"
            | "__builtin_clzll"
            | "__builtin_ctz"
            | "__builtin_ctzl"
            | "__builtin_ctzll"
            | "__builtin_ffs"
            | "__builtin_ffsl"
            | "__builtin_ffsll"
            | "__builtin_popcount"
            | "__builtin_popcountl"
            | "__builtin_popcountll"
            | "__builtin_parity"
            | "__builtin_parityl"
            | "__builtin_parityll"
            | "__builtin_isnan"
            | "__builtin_isinf"
            | "__builtin_isinf_sign"
            | "__builtin_isfinite"
            | "__builtin_signbit" => {
                for a in args {
                    let _ = self.check_expr_decayed(a);
                }
                Some(CTypeArena::INT)
            }
            "__builtin_bswap16" => {
                for a in args {
                    let _ = self.check_expr_decayed(a);
                }
                Some(CTypeArena::USHORT)
            }
            "__builtin_bswap32" => {
                for a in args {
                    let _ = self.check_expr_decayed(a);
                }
                Some(CTypeArena::UINT)
            }
            "__builtin_bswap64" => {
                for a in args {
                    let _ = self.check_expr_decayed(a);
                }
                Some(CTypeArena::ULLONG)
            }
            "__builtin_add_overflow"
            | "__builtin_sub_overflow"
            | "__builtin_mul_overflow"
            | "__builtin_add_overflow_p"
            | "__builtin_sub_overflow_p"
            | "__builtin_mul_overflow_p"
            | "__atomic_compare_exchange_n"
            | "__atomic_compare_exchange"
            | "__c11_atomic_compare_exchange_strong"
            | "__c11_atomic_compare_exchange_weak"
            | "__c11_atomic_is_lock_free"
            | "__sync_bool_compare_and_swap" => {
                for a in args {
                    let _ = self.check_expr_decayed(a);
                }
                Some(CTypeArena::BOOL)
            }
            "__builtin_va_start" | "__builtin_va_copy" => {
                for (idx, a) in args.iter().enumerate() {
                    if idx == 0 {
                        if let ExprKind::Ident(vname) = &a.kind {
                            let t = self.resolve_ident_mode(vname, a, false);
                            self.set_expr_type(a, t);
                            if let Some(&sym_id) = self.sym_scopes.lookup(vname) {
                                self.initialized_locals.insert(sym_id);
                                self.written_locals.insert(sym_id);
                            }
                            continue;
                        }
                    }
                    let _ = self.check_expr_decayed(a);
                }
                Some(CTypeArena::VOID)
            }
            "__builtin_unreachable"
            | "__builtin_trap"
            | "__builtin_abort"
            | "__builtin_prefetch"
            | "__builtin_assume"
            | "__builtin_va_end"
            | "__atomic_load"
            | "__atomic_store_n"
            | "__atomic_store"
            | "__atomic_thread_fence"
            | "__atomic_signal_fence"
            | "__c11_atomic_init"
            | "__c11_atomic_store"
            | "__c11_atomic_thread_fence"
            | "__c11_atomic_signal_fence"
            | "__sync_synchronize"
            | "__sync_lock_release" => {
                for a in args {
                    let _ = self.check_expr_decayed(a);
                }
                Some(CTypeArena::VOID)
            }
            "__builtin_alloca"
            | "__builtin_alloca_uninitialized"
            | "__builtin_memcpy"
            | "__builtin_memmove"
            | "__builtin_memset"
            | "__builtin_return_address"
            | "__builtin_frame_address"
            | "__builtin_extract_return_addr"
            | "__builtin_memchr" => {
                for a in args {
                    let _ = self.check_expr_decayed(a);
                }
                Some(CTypeArena::VOID_PTR)
            }
            "__builtin_strcpy" | "__builtin_strncpy" | "__builtin_strcat" | "__builtin_strncat" => {
                for a in args {
                    let _ = self.check_expr_decayed(a);
                }
                Some(self.types.ptr_to(CTypeArena::CHAR))
            }
            "__builtin_strlen" | "__builtin_object_size" | "__builtin_dynamic_object_size" => {
                for a in args {
                    let _ = self.check_expr_decayed(a);
                }
                Some(self.size_t_type())
            }
            "__builtin_strcmp" | "__builtin_strncmp" | "__builtin_memcmp" => {
                for a in args {
                    let _ = self.check_expr_decayed(a);
                }
                Some(CTypeArena::INT)
            }
            "__atomic_load_n"
            | "__atomic_exchange_n"
            | "__atomic_fetch_add"
            | "__atomic_fetch_sub"
            | "__atomic_fetch_and"
            | "__atomic_fetch_or"
            | "__atomic_fetch_xor"
            | "__atomic_fetch_nand"
            | "__atomic_add_fetch"
            | "__atomic_sub_fetch"
            | "__atomic_and_fetch"
            | "__atomic_or_fetch"
            | "__atomic_xor_fetch"
            | "__atomic_nand_fetch"
            | "__c11_atomic_load"
            | "__c11_atomic_exchange"
            | "__c11_atomic_fetch_add"
            | "__c11_atomic_fetch_sub"
            | "__c11_atomic_fetch_and"
            | "__c11_atomic_fetch_or"
            | "__c11_atomic_fetch_xor"
            | "__sync_fetch_and_add"
            | "__sync_fetch_and_sub"
            | "__sync_fetch_and_and"
            | "__sync_fetch_and_or"
            | "__sync_fetch_and_xor"
            | "__sync_fetch_and_nand"
            | "__sync_add_and_fetch"
            | "__sync_sub_and_fetch"
            | "__sync_and_and_fetch"
            | "__sync_or_and_fetch"
            | "__sync_xor_and_fetch"
            | "__sync_nand_and_fetch"
            | "__sync_val_compare_and_swap"
            | "__sync_lock_test_and_set" => {
                let mut first_pointee = CTypeArena::INT;
                for (idx, a) in args.iter().enumerate() {
                    let aty = self.check_expr_decayed(a);
                    if idx == 0 {
                        if let CTypeKind::Ptr(inner) = self.types.get(aty).kind {
                            first_pointee = self.types.unqual(inner);
                        }
                    }
                }
                Some(first_pointee)
            }
            _ => None,
        }
    }

    fn check_member_access(&mut self, base_ty: TypeId, field: &str, span: &SourceSpan) -> TypeId {
        if matches!(self.types.get(base_ty).kind, CTypeKind::Error) {
            return CTypeArena::ERROR;
        }
        let base_const = self.types.get(base_ty).is_const;
        let base_vol = self.types.get(base_ty).is_volatile;
        if let CTypeKind::Record(rid) = self.types.get(base_ty).kind {
            if let Some(found) = self.types.lookup_field(rid, field) {
                return self.types.qualify(found.ty, base_const, base_vol, false);
            }
            if self.types.record(rid).complete {
                self.diags.push_boxed(type_error(
                    "E-TYPE-UNKNOWN-FIELD",
                    format!("record has no member named `{field}`"),
                    span.clone(),
                    "check the field name on the struct/union definition",
                ));
            }
            return CTypeArena::ERROR;
        }
        self.diags.push_boxed(type_error(
            "E-TYPE-UNKNOWN-FIELD",
            format!("member access `.{field}` requires a struct or union"),
            span.clone(),
            "use a record expression or `->` on a pointer to record",
        ));
        CTypeArena::ERROR
    }

    fn check_generic(
        &mut self,
        expr_id: usize,
        controlling: &Expr,
        assocs: &[crate::c_v2::GenericAssoc],
        span: &SourceSpan,
    ) -> TypeId {
        let ctrl_raw = self.with_unevaluated(|s| s.check_expr_decayed(controlling));
        let ctrl_ty = self.types.unqual(ctrl_raw);
        let mut matched: Option<usize> = None;
        let mut default_idx: Option<usize> = None;
        for (idx, assoc) in assocs.iter().enumerate() {
            if let Some(tn) = &assoc.ty {
                let raw_a = self.resolve_type_name(tn);
                let aty = self.types.unqual(raw_a);
                if matched.is_none() && self.types.types_compatible(ctrl_ty, aty) {
                    matched = Some(idx);
                }
            } else {
                default_idx = Some(idx);
            }
        }
        let win_idx = matched.or(default_idx);
        if let Some(idx) = win_idx {
            self.generic_selected.insert(expr_id as u32, idx);
            // Preserve lvalue, const, and array types per C11 §6.5.1.1 (P1 #13).
            self.check_expr_raw(&assocs[idx].expr)
        } else {
            self.emit_type_error(
                "controlling expression type not compatible with any `_Generic` association",
                span.clone(),
                "add a matching type association or a `default:` branch",
            );
            CTypeArena::ERROR
        }
    }

    // ========================================================================
    // Constant expression evaluator
    // ========================================================================

    fn eval_const_expr_quiet(&mut self, expr: &Expr) -> Option<ConstVal> {
        let mut inner = expr;
        while let ExprKind::Paren(e) = &inner.kind {
            inner = e;
        }
        match &inner.kind {
            ExprKind::Int(lit) => Some(ConstVal::UInt(lit.value)),
            ExprKind::Char(ch) => Some(self.char_lit_val(ch).0),
            ExprKind::Bool(b) => Some(ConstVal::Int(i128::from(*b))),
            ExprKind::Nullptr => Some(ConstVal::Int(0)),
            ExprKind::Ident(name) => {
                let sym_id = self.sym_scopes.lookup(name).copied()?;
                let sym = &self.symbols[sym_id.0 as usize];
                if sym.kind == SymbolKind::EnumConst || self.constexpr_syms.contains(&sym_id) {
                    sym.const_val.map(ConstVal::Int)
                } else {
                    None
                }
            }
            ExprKind::Unary(UnaryOp::Minus, sub) => {
                let v = self.eval_const_expr_quiet(sub)?;
                match v {
                    ConstVal::Int(i) => i.checked_neg().map(ConstVal::Int),
                    ConstVal::UInt(u) => (u as i128).checked_neg().map(ConstVal::Int),
                    ConstVal::Float(f) => Some(ConstVal::Float(-f)),
                }
            }
            ExprKind::Unary(UnaryOp::Plus, sub) => self.eval_const_expr_quiet(sub),
            _ => None,
        }
    }

    fn eval_const_int_readonly_depth(&self, expr: &Expr, mut depth: usize) -> Option<i128> {
        if depth > MAX_SEMA_DEPTH {
            return None;
        }
        let mut inner = expr;
        while let ExprKind::Paren(e) = &inner.kind {
            depth += 1;
            if depth > MAX_SEMA_DEPTH {
                return None;
            }
            inner = e;
        }
        if let Some(cv) = self.const_values.get(&(inner.expr_id as u32)) {
            if let Some(v) = cv.as_i128() {
                return Some(v);
            }
        }
        let next = depth + 1;
        match &inner.kind {
            ExprKind::Int(lit) => Some(lit.value as i128),
            ExprKind::Char(ch) => Some(i128::from(ch.value)),
            ExprKind::Bool(b) => Some(i128::from(*b)),
            ExprKind::Nullptr => Some(0),
            ExprKind::Ident(name) => {
                let sym_id = self.sym_scopes.lookup(name).copied()?;
                let sym = &self.symbols[sym_id.0 as usize];
                if sym.kind == SymbolKind::EnumConst || self.constexpr_syms.contains(&sym_id) {
                    sym.const_val
                } else {
                    None
                }
            }
            ExprKind::Unary(UnaryOp::Plus, sub) => self.eval_const_int_readonly_depth(sub, next),
            ExprKind::Unary(UnaryOp::Minus, sub) => {
                self.eval_const_int_readonly_depth(sub, next)?.checked_neg()
            }
            ExprKind::Unary(UnaryOp::BitNot, sub) => {
                Some(!self.eval_const_int_readonly_depth(sub, next)?)
            }
            ExprKind::Unary(UnaryOp::LogNot, sub) => {
                Some(i128::from(!self.eval_const_bool_depth(sub, next)?))
            }
            ExprKind::Cast(_, sub) => self.eval_const_int_readonly_depth(sub, next),
            ExprKind::Binary(op, l, r) => {
                if matches!(op, BinaryOp::LogAnd | BinaryOp::LogOr) {
                    return self.eval_const_bool_depth(inner, depth).map(i128::from);
                }
                let lv = self.eval_const_int_readonly_depth(l, next)?;
                let rv = self.eval_const_int_readonly_depth(r, next)?;
                match op {
                    BinaryOp::Add => lv.checked_add(rv),
                    BinaryOp::Sub => lv.checked_sub(rv),
                    BinaryOp::Mul => lv.checked_mul(rv),
                    BinaryOp::Div => (rv != 0).then(|| lv.wrapping_div(rv)),
                    BinaryOp::Rem => (rv != 0).then(|| lv.wrapping_rem(rv)),
                    BinaryOp::BitAnd => Some(lv & rv),
                    BinaryOp::BitOr => Some(lv | rv),
                    BinaryOp::BitXor => Some(lv ^ rv),
                    BinaryOp::Shl => (0..128).contains(&rv).then(|| lv.wrapping_shl(rv as u32)),
                    BinaryOp::Shr => (0..128).contains(&rv).then(|| lv.wrapping_shr(rv as u32)),
                    BinaryOp::Eq => Some(i128::from(lv == rv)),
                    BinaryOp::Ne => Some(i128::from(lv != rv)),
                    BinaryOp::Lt => Some(i128::from(lv < rv)),
                    BinaryOp::Le => Some(i128::from(lv <= rv)),
                    BinaryOp::Gt => Some(i128::from(lv > rv)),
                    BinaryOp::Ge => Some(i128::from(lv >= rv)),
                    BinaryOp::LogAnd | BinaryOp::LogOr => None,
                }
            }
            _ => None,
        }
    }

    fn eval_const_bool(&self, expr: &Expr) -> Option<bool> {
        self.eval_const_bool_depth(expr, 0)
    }

    fn eval_const_bool_depth(&self, expr: &Expr, mut depth: usize) -> Option<bool> {
        if depth > MAX_SEMA_DEPTH {
            return None;
        }
        let mut inner = expr;
        while let ExprKind::Paren(e) = &inner.kind {
            depth += 1;
            if depth > MAX_SEMA_DEPTH {
                return None;
            }
            inner = e;
        }
        let next = depth + 1;
        match &inner.kind {
            ExprKind::Unary(UnaryOp::LogNot, sub) => {
                self.eval_const_bool_depth(sub, next).map(|b| !b)
            }
            ExprKind::Binary(BinaryOp::LogOr, l, r) => match self.eval_const_bool_depth(l, next) {
                Some(true) => Some(true),
                Some(false) => self.eval_const_bool_depth(r, next),
                None => None,
            },
            ExprKind::Binary(BinaryOp::LogAnd, l, r) => match self.eval_const_bool_depth(l, next) {
                Some(false) => Some(false),
                Some(true) => self.eval_const_bool_depth(r, next),
                None => None,
            },
            _ => {
                if let Some(cv) = self.const_values.get(&(inner.expr_id as u32)) {
                    return Some(cv.is_nonzero());
                }
                self.eval_const_int_readonly_depth(inner, depth)
                    .map(|v| v != 0)
            }
        }
    }

    fn is_obvious_null_ptr(&mut self, expr: &Expr) -> bool {
        let mut inner = expr;
        while let ExprKind::Paren(e) = &inner.kind {
            inner = e;
        }
        if matches!(inner.kind, ExprKind::Nullptr) {
            return true;
        }
        if let ExprKind::Ident(name) = &inner.kind {
            if let Some(&sym_id) = self.sym_scopes.lookup(name) {
                return self.null_ptr_locals.contains(&sym_id);
            }
        }
        self.is_null_ptr_const(inner)
    }

    /// Collects local pointer symbols guaranteed to be non-null when `cond`
    /// evaluates to `on_true`.
    fn non_null_syms_for_branch(
        &mut self,
        cond: &Expr,
        on_true: bool,
        out: &mut BTreeSet<SymbolId>,
    ) {
        let mut inner = cond;
        while let ExprKind::Paren(e) = &inner.kind {
            inner = e;
        }
        match &inner.kind {
            ExprKind::Ident(name) if on_true => {
                if let Some(&sym_id) = self.sym_scopes.lookup(name) {
                    out.insert(sym_id);
                }
            }
            ExprKind::Unary(UnaryOp::LogNot, sub) => {
                self.non_null_syms_for_branch(sub, !on_true, out);
            }
            ExprKind::Binary(BinaryOp::Ne, lhs, rhs) if on_true => {
                self.insert_non_null_eq_operand(lhs, rhs, out);
                self.insert_non_null_eq_operand(rhs, lhs, out);
            }
            ExprKind::Binary(BinaryOp::Eq, lhs, rhs) if !on_true => {
                self.insert_non_null_eq_operand(lhs, rhs, out);
                self.insert_non_null_eq_operand(rhs, lhs, out);
            }
            ExprKind::Binary(BinaryOp::LogAnd, lhs, rhs) if on_true => {
                self.non_null_syms_for_branch(lhs, true, out);
                self.non_null_syms_for_branch(rhs, true, out);
            }
            ExprKind::Binary(BinaryOp::LogOr, lhs, rhs) if !on_true => {
                self.non_null_syms_for_branch(lhs, false, out);
                self.non_null_syms_for_branch(rhs, false, out);
            }
            _ => {}
        }
    }

    fn insert_non_null_eq_operand(
        &mut self,
        cand: &Expr,
        other: &Expr,
        out: &mut BTreeSet<SymbolId>,
    ) {
        if !self.is_null_ptr_const(other) {
            return;
        }
        let mut inner = cand;
        while let ExprKind::Paren(e) = &inner.kind {
            inner = e;
        }
        if let ExprKind::Ident(name) = &inner.kind {
            if let Some(&sym_id) = self.sym_scopes.lookup(name) {
                out.insert(sym_id);
            }
        }
    }

    fn with_unevaluated<T>(&mut self, f: impl FnOnce(&mut Self) -> T) -> T {
        let saved_init = self.initialized_locals.clone();
        let saved_null = self.null_ptr_locals.clone();
        let saved_written = self.written_locals.clone();
        let saved_read = self.read_locals.clone();
        let saved_const = self.const_locals.clone();
        let saved_edges = self.active_label_edges.clone();
        let saved_addr = self.addr_taken_locals.clone();
        self.unevaluated_depth += 1;
        let out = f(self);
        self.unevaluated_depth -= 1;
        self.initialized_locals = saved_init;
        self.null_ptr_locals = saved_null;
        self.written_locals = saved_written;
        self.read_locals = saved_read;
        self.const_locals = saved_const;
        self.active_label_edges = saved_edges;
        self.addr_taken_locals = saved_addr;
        out
    }

    fn eval_const_typed_quiet(&mut self, expr: &Expr) -> Option<(ConstVal, TypeId)> {
        let diag_len = self.diags.len();
        let out = self.with_unevaluated(|s| s.eval_const_typed(expr));
        self.diags.truncate(diag_len);
        out
    }

    fn value_fits_in_type(&self, cv: ConstVal, ty: TypeId) -> bool {
        let unq = self.types.get(ty);
        if matches!(unq.kind, CTypeKind::Bool) {
            return matches!(cv, ConstVal::Int(0 | 1) | ConstVal::UInt(0 | 1));
        }
        if !self.types.is_int(ty) {
            return false;
        }
        let bits = self.types.int_bit_width(ty);
        if self.types.is_signed_int(ty) {
            if bits >= 128 {
                return match cv {
                    ConstVal::Int(_) => true,
                    ConstVal::UInt(u) => u <= i128::MAX as u128,
                    ConstVal::Float(_) => false,
                };
            }
            let min = -(1i128 << (bits - 1));
            let max = (1i128 << (bits - 1)) - 1;
            match cv {
                ConstVal::Int(i) => i >= min && i <= max,
                ConstVal::UInt(u) => u <= max as u128,
                ConstVal::Float(_) => false,
            }
        } else {
            let max = if bits >= 128 {
                u128::MAX
            } else {
                (1u128 << bits) - 1
            };
            match cv {
                ConstVal::Int(i) => i >= 0 && (i as u128) <= max,
                ConstVal::UInt(u) => u <= max,
                ConstVal::Float(_) => false,
            }
        }
    }

    fn eval_const_bits(&mut self, expr: &Expr, ty: TypeId) -> Option<u128> {
        if !(self.types.is_int(ty) || self.types.is_ptr(ty)) {
            return None;
        }
        let (cv, _) = self.eval_const_typed_quiet(expr)?;
        match self.cast_const_val(cv, ty) {
            ConstVal::Int(i) => Some(i as u128),
            ConstVal::UInt(u) => Some(u),
            ConstVal::Float(_) => None,
        }
    }

    fn record_const_local(&mut self, sym_id: SymbolId, expr: &Expr, ty: TypeId) {
        if self.addr_taken_locals.contains(&sym_id) {
            self.const_locals.remove(&sym_id);
            return;
        }
        if let Some(bits) = self.eval_const_bits(expr, ty) {
            self.const_locals.insert(sym_id, bits);
        } else {
            self.const_locals.remove(&sym_id);
        }
    }

    fn invalidate_const_local(&mut self, sym_id: SymbolId) {
        self.const_locals.remove(&sym_id);
        if let Some(edges) = &mut self.active_label_edges {
            for (_, consts) in edges.iter_mut() {
                consts.remove(&sym_id);
            }
        }
    }

    fn invalidate_const_expr_target(&mut self, expr: &Expr) {
        let mut inner = expr;
        while let ExprKind::Paren(e) = &inner.kind {
            inner = e;
        }
        if let ExprKind::Ident(name) = &inner.kind {
            if let Some(&sym_id) = self.sym_scopes.lookup(name) {
                self.invalidate_const_local(sym_id);
            }
        }
    }

    fn extract_eq_const_operand(&mut self, cand: &Expr, other: &Expr) -> Option<(SymbolId, u128)> {
        let mut inner = cand;
        while let ExprKind::Paren(e) = &inner.kind {
            inner = e;
        }
        let ExprKind::Ident(name) = &inner.kind else {
            return None;
        };
        let &sym_id = self.sym_scopes.lookup(name)?;
        if self.addr_taken_locals.contains(&sym_id) {
            return None;
        }
        let sym_ty = self.types.unqual(self.symbols[sym_id.0 as usize].ty);
        let (cv, other_raw_ty) = self.eval_const_typed_quiet(other)?;
        let other_ty = self.types.unqual(other_raw_ty);
        let cast_val = if self.types.is_ptr(sym_ty) {
            if !(self.types.is_ptr(other_ty)
                || (self.types.is_int(other_ty)
                    && matches!(cv, ConstVal::Int(0) | ConstVal::UInt(0))))
            {
                return None;
            }
            self.cast_const_val(cv, sym_ty)
        } else if self.types.is_int(sym_ty) {
            if !self.types.is_int(other_ty) || !self.value_fits_in_type(cv, sym_ty) {
                return None;
            }
            self.cast_const_val(cv, sym_ty)
        } else {
            return None;
        };
        let bits = match cast_val {
            ConstVal::Int(i) => i as u128,
            ConstVal::UInt(u) => u,
            ConstVal::Float(_) => return None,
        };
        Some((sym_id, bits))
    }

    fn branch_edge_filter(
        &mut self,
        cond: &Expr,
        branch_true: bool,
    ) -> Option<(SymbolId, u128, bool)> {
        let mut inner = cond;
        while let ExprKind::Paren(e) = &inner.kind {
            inner = e;
        }
        match &inner.kind {
            ExprKind::Binary(BinaryOp::Ne, lhs, rhs) => {
                let (sym, bits) = self
                    .extract_eq_const_operand(lhs, rhs)
                    .or_else(|| self.extract_eq_const_operand(rhs, lhs))?;
                Some((sym, bits, !branch_true))
            }
            ExprKind::Binary(BinaryOp::Eq, lhs, rhs) => {
                let (sym, bits) = self
                    .extract_eq_const_operand(lhs, rhs)
                    .or_else(|| self.extract_eq_const_operand(rhs, lhs))?;
                Some((sym, bits, branch_true))
            }
            ExprKind::Unary(UnaryOp::LogNot, sub) => self.branch_edge_filter(sub, !branch_true),
            _ => None,
        }
    }

    fn filter_feasible_edges(
        edges: &[EdgeState],
        sym: SymbolId,
        bits: u128,
        must_eq: bool,
    ) -> Vec<EdgeState> {
        edges
            .iter()
            .filter(|(_, consts)| match consts.get(&sym) {
                Some(&v) if must_eq => v == bits,
                Some(&v) => v != bits,
                None => true,
            })
            .cloned()
            .collect()
    }

    fn intersect_edge_inits(edges: &[EdgeState]) -> BTreeSet<SymbolId> {
        let Some((first, rest)) = edges.split_first() else {
            return BTreeSet::new();
        };
        let mut acc = first.0.clone();
        for (inits, _) in rest {
            acc = acc.intersection(inits).copied().collect();
        }
        acc
    }

    fn collect_assigned_syms_in_decl(&self, decl: &Declaration, out: &mut BTreeSet<SymbolId>) {
        for id_decl in &decl.declarators {
            if let Some(init) = &id_decl.init {
                self.collect_assigned_syms_in_init(init, out);
            }
        }
    }

    fn collect_assigned_syms_in_init(&self, init: &Initializer, out: &mut BTreeSet<SymbolId>) {
        match init {
            Initializer::Expr(e) => self.collect_assigned_syms_in_expr(e, out),
            Initializer::List(items, _) => {
                for item in items {
                    self.collect_assigned_syms_in_init(&item.init, out);
                }
            }
        }
    }

    fn collect_assigned_syms_in_stmt(&self, stmt: &Stmt, out: &mut BTreeSet<SymbolId>) {
        match stmt {
            Stmt::Compound(items, _) => {
                for item in items {
                    match item {
                        BlockItem::Stmt(s) => self.collect_assigned_syms_in_stmt(s, out),
                        BlockItem::Decl(d) => self.collect_assigned_syms_in_decl(d, out),
                        BlockItem::StaticAssert(_) | BlockItem::LocalLabels(..) => {}
                    }
                }
            }
            Stmt::Decl(d) => self.collect_assigned_syms_in_decl(d, out),
            Stmt::Expr(Some(e), _) | Stmt::Return(Some(e), _) | Stmt::GotoExpr(e, _) => {
                self.collect_assigned_syms_in_expr(e, out);
            }
            Stmt::If {
                cond,
                then_branch,
                else_branch,
                ..
            } => {
                self.collect_assigned_syms_in_expr(cond, out);
                self.collect_assigned_syms_in_stmt(then_branch, out);
                if let Some(el) = else_branch {
                    self.collect_assigned_syms_in_stmt(el, out);
                }
            }
            Stmt::Switch { cond, body, .. }
            | Stmt::While { cond, body, .. }
            | Stmt::DoWhile { body, cond, .. } => {
                self.collect_assigned_syms_in_expr(cond, out);
                self.collect_assigned_syms_in_stmt(body, out);
            }
            Stmt::For {
                init,
                cond,
                step,
                body,
                ..
            } => {
                match init.as_deref() {
                    Some(ForInit::Expr(e)) => self.collect_assigned_syms_in_expr(e, out),
                    Some(ForInit::Decl(d)) => self.collect_assigned_syms_in_decl(d, out),
                    None => {}
                }
                if let Some(c) = cond {
                    self.collect_assigned_syms_in_expr(c, out);
                }
                if let Some(s) = step {
                    self.collect_assigned_syms_in_expr(s, out);
                }
                self.collect_assigned_syms_in_stmt(body, out);
            }
            Stmt::Label(_, _, inner, _)
            | Stmt::Case { stmt: inner, .. }
            | Stmt::Default(inner, _) => {
                self.collect_assigned_syms_in_stmt(inner, out);
            }
            Stmt::Asm(asm) => {
                for op in &asm.outputs {
                    let mut inner = &op.expr;
                    while let ExprKind::Paren(e) = &inner.kind {
                        inner = e;
                    }
                    if let ExprKind::Ident(name) = &inner.kind {
                        if let Some(&sym_id) = self.sym_scopes.lookup(name) {
                            out.insert(sym_id);
                        }
                    }
                    self.collect_assigned_syms_in_expr(&op.expr, out);
                }
                for op in &asm.inputs {
                    self.collect_assigned_syms_in_expr(&op.expr, out);
                }
            }
            _ => {}
        }
    }

    fn collect_assigned_syms_in_expr(&self, expr: &Expr, out: &mut BTreeSet<SymbolId>) {
        match &expr.kind {
            ExprKind::Assign(_, lhs, rhs) => {
                let mut inner = lhs.as_ref();
                while let ExprKind::Paren(e) = &inner.kind {
                    inner = e;
                }
                if let ExprKind::Ident(name) = &inner.kind {
                    if let Some(&sym_id) = self.sym_scopes.lookup(name) {
                        out.insert(sym_id);
                    }
                }
                self.collect_assigned_syms_in_expr(lhs, out);
                self.collect_assigned_syms_in_expr(rhs, out);
            }
            ExprKind::Unary(op, sub) => {
                if matches!(op, UnaryOp::PreInc | UnaryOp::PreDec | UnaryOp::AddrOf) {
                    let mut inner = sub.as_ref();
                    while let ExprKind::Paren(e) = &inner.kind {
                        inner = e;
                    }
                    if let ExprKind::Ident(name) = &inner.kind {
                        if let Some(&sym_id) = self.sym_scopes.lookup(name) {
                            out.insert(sym_id);
                        }
                    }
                }
                self.collect_assigned_syms_in_expr(sub, out);
            }
            ExprKind::PostInc(sub) | ExprKind::PostDec(sub) => {
                let mut inner = sub.as_ref();
                while let ExprKind::Paren(e) = &inner.kind {
                    inner = e;
                }
                if let ExprKind::Ident(name) = &inner.kind {
                    if let Some(&sym_id) = self.sym_scopes.lookup(name) {
                        out.insert(sym_id);
                    }
                }
                self.collect_assigned_syms_in_expr(sub, out);
            }
            ExprKind::Paren(sub) | ExprKind::Cast(_, sub) => {
                self.collect_assigned_syms_in_expr(sub, out);
            }
            ExprKind::Binary(_, a, b) | ExprKind::Comma(a, b) | ExprKind::Index(a, b) => {
                self.collect_assigned_syms_in_expr(a, out);
                self.collect_assigned_syms_in_expr(b, out);
            }
            ExprKind::Conditional {
                cond,
                then_expr,
                else_expr,
            } => {
                self.collect_assigned_syms_in_expr(cond, out);
                if let Some(t) = then_expr {
                    self.collect_assigned_syms_in_expr(t, out);
                }
                self.collect_assigned_syms_in_expr(else_expr, out);
            }
            ExprKind::Call(callee, args) => {
                self.collect_assigned_syms_in_expr(callee, out);
                for a in args {
                    self.collect_assigned_syms_in_expr(a, out);
                }
            }
            ExprKind::Member(base, _) | ExprKind::PtrMember(base, _) => {
                self.collect_assigned_syms_in_expr(base, out);
            }
            ExprKind::Generic {
                controlling,
                assocs,
            } => {
                self.collect_assigned_syms_in_expr(controlling, out);
                for assoc in assocs {
                    self.collect_assigned_syms_in_expr(&assoc.expr, out);
                }
            }
            ExprKind::ChooseExpr(cond, a, b) => {
                self.collect_assigned_syms_in_expr(cond, out);
                self.collect_assigned_syms_in_expr(a, out);
                self.collect_assigned_syms_in_expr(b, out);
            }
            ExprKind::CompoundLiteral(_, init) => {
                self.collect_assigned_syms_in_init(init, out);
            }
            ExprKind::StmtExpr(items) => {
                for item in items {
                    match item {
                        BlockItem::Stmt(s) => self.collect_assigned_syms_in_stmt(s, out),
                        BlockItem::Decl(d) => self.collect_assigned_syms_in_decl(d, out),
                        BlockItem::StaticAssert(_) | BlockItem::LocalLabels(..) => {}
                    }
                }
            }
            _ => {}
        }
    }

    fn eval_const_expr(&mut self, expr: &Expr) -> Option<ConstVal> {
        self.eval_const_typed(expr).map(|(v, _)| v)
    }

    fn eval_const_typed(&mut self, expr: &Expr) -> Option<(ConstVal, TypeId)> {
        if !self.enter_depth(&expr.span) {
            return None;
        }
        let res = self.eval_const_inner(expr);
        self.leave_depth();
        if let Some((val, ty)) = res {
            self.const_values.insert(expr.expr_id as u32, val);
            self.set_expr_type(expr, ty);
        }
        res
    }

    fn eval_const_inner(&mut self, expr: &Expr) -> Option<(ConstVal, TypeId)> {
        match &expr.kind {
            ExprKind::Int(lit) => {
                let ty = self.int_lit_type(lit);
                let val = self.cast_const_val(ConstVal::UInt(lit.value), ty);
                Some((val, ty))
            }
            ExprKind::Char(ch) => Some(self.char_lit_val(ch)),
            ExprKind::Bool(b) => Some((ConstVal::Int(i128::from(*b)), CTypeArena::BOOL)),
            ExprKind::Nullptr => Some((ConstVal::Int(0), CTypeArena::VOID_PTR)),
            ExprKind::Float(f) => {
                let ty = match f.suffix {
                    crate::c_v2::FloatSuffix::Float | crate::c_v2::FloatSuffix::Float32 => {
                        CTypeArena::FLOAT
                    }
                    crate::c_v2::FloatSuffix::LongDouble => CTypeArena::LONG_DOUBLE,
                    crate::c_v2::FloatSuffix::Float128 => CTypeArena::FLOAT128,
                    _ => CTypeArena::DOUBLE,
                };
                Some((ConstVal::Float(f.value), ty))
            }
            ExprKind::Paren(inner) => self.eval_const_typed(inner),
            ExprKind::Ident(name) => {
                let sym_id = self.sym_scopes.lookup(name).copied()?;
                self.set_expr_symbol(expr, sym_id);
                let sym = &self.symbols[sym_id.0 as usize];
                if sym.kind == SymbolKind::EnumConst || self.constexpr_syms.contains(&sym_id) {
                    let ty = sym.ty;
                    let raw = sym.const_val?;
                    Some((self.cast_const_val(ConstVal::Int(raw), ty), ty))
                } else {
                    None
                }
            }
            ExprKind::Unary(op, inner) => {
                let (v, ty) = self.eval_const_typed(inner)?;
                match op {
                    UnaryOp::Plus => {
                        let pty = if self.types.is_int(ty) {
                            self.types.int_promote(ty)
                        } else {
                            ty
                        };
                        Some((self.cast_const_val(v, pty), pty))
                    }
                    UnaryOp::Minus => {
                        if self.types.is_float(ty) {
                            return Some((ConstVal::Float(-v.as_f64()), ty));
                        }
                        let pty = self.types.int_promote(ty);
                        let cv = self.cast_const_val(v, pty);
                        let neg = match cv {
                            ConstVal::Int(i) => ConstVal::Int(i.wrapping_neg()),
                            ConstVal::UInt(u) => ConstVal::UInt(u.wrapping_neg()),
                            ConstVal::Float(f) => ConstVal::Float(-f),
                        };
                        Some((self.cast_const_val(neg, pty), pty))
                    }
                    UnaryOp::BitNot => {
                        if !self.types.is_int(ty) {
                            return None;
                        }
                        let pty = self.types.int_promote(ty);
                        let cv = self.cast_const_val(v, pty);
                        let inv = match cv {
                            ConstVal::Int(i) => ConstVal::Int(!i),
                            ConstVal::UInt(u) => ConstVal::UInt(!u),
                            ConstVal::Float(_) => return None,
                        };
                        Some((self.cast_const_val(inv, pty), pty))
                    }
                    UnaryOp::LogNot => {
                        Some((ConstVal::Int(i128::from(!v.is_nonzero())), CTypeArena::INT))
                    }
                    _ => None,
                }
            }
            ExprKind::Binary(op, lhs, rhs) => self.eval_const_binary(*op, lhs, rhs),
            ExprKind::Conditional {
                cond,
                then_expr,
                else_expr,
            } => {
                let (c, ct) = self.eval_const_typed(cond)?;
                if c.is_nonzero() {
                    match then_expr {
                        Some(t) => self.eval_const_typed(t),
                        None => Some((c, self.types.decay(ct))),
                    }
                } else {
                    self.eval_const_typed(else_expr)
                }
            }
            ExprKind::Comma(_, b) => self.eval_const_typed(b),
            ExprKind::Cast(tn, inner) => {
                let (val, _) = self.eval_const_typed(inner)?;
                let raw_ty = self.resolve_type_name(tn);
                let ty = self.types.unqual(raw_ty);
                Some((self.cast_const_val(val, ty), ty))
            }
            ExprKind::SizeofType(tn) => {
                let ty = self.resolve_type_name(tn);
                let sz_ty = self.size_t_type();
                self.sizeof_for_expr(ty)
                    .map(|s| (ConstVal::UInt(u128::from(s)), sz_ty))
            }
            ExprKind::SizeofExpr(inner) => {
                let ty = self.with_unevaluated(|s| s.check_expr_raw(inner));
                let sz_ty = self.size_t_type();
                self.sizeof_for_expr(ty)
                    .map(|s| (ConstVal::UInt(u128::from(s)), sz_ty))
            }
            ExprKind::AlignofType(tn) => {
                let ty = self.resolve_type_name(tn);
                let sz_ty = self.size_t_type();
                self.alignof_for_expr(ty)
                    .map(|a| (ConstVal::UInt(u128::from(a)), sz_ty))
            }
            ExprKind::AlignofExpr(inner) => {
                let ty = self.with_unevaluated(|s| s.check_expr_raw(inner));
                let sz_ty = self.size_t_type();
                self.alignof_for_expr(ty)
                    .map(|a| (ConstVal::UInt(u128::from(a)), sz_ty))
            }
            ExprKind::Offsetof(tn, steps) => {
                let sz_ty = self.size_t_type();
                self.eval_offsetof(tn, steps, &expr.span)
                    .map(|v| (v, sz_ty))
            }
            ExprKind::TypesCompatibleP(t1, t2) => {
                let raw_a = self.resolve_type_name(t1);
                let raw_b = self.resolve_type_name(t2);
                let a = self.unqual_for_types_compat(raw_a);
                let b = self.unqual_for_types_compat(raw_b);
                Some((
                    ConstVal::Int(i128::from(self.types.types_compatible(a, b))),
                    CTypeArena::INT,
                ))
            }
            ExprKind::ChooseExpr(cond, a, b) => {
                let (c, _) = self.eval_const_typed(cond)?;
                if c.is_nonzero() {
                    self.eval_const_typed(a)
                } else {
                    self.eval_const_typed(b)
                }
            }
            ExprKind::Generic {
                controlling,
                assocs,
            } => {
                let ctrl_raw = self.with_unevaluated(|s| s.check_expr_decayed(controlling));
                let ctrl_ty = self.types.unqual(ctrl_raw);
                let mut matched: Option<usize> = None;
                let mut default_idx: Option<usize> = None;
                for (idx, assoc) in assocs.iter().enumerate() {
                    if let Some(tn) = &assoc.ty {
                        let raw_a = self.resolve_type_name(tn);
                        let aty = self.types.unqual(raw_a);
                        if matched.is_none() && self.types.types_compatible(ctrl_ty, aty) {
                            matched = Some(idx);
                        }
                    } else {
                        default_idx = Some(idx);
                    }
                }
                let win_idx = matched.or(default_idx)?;
                self.generic_selected.insert(expr.expr_id as u32, win_idx);
                self.eval_const_typed(&assocs[win_idx].expr)
            }
            ExprKind::Call(callee, args) => {
                if let ExprKind::Ident(name) = &callee.kind {
                    self.eval_builtin_const_call(name, args)
                } else {
                    None
                }
            }
            _ => None,
        }
    }

    fn eval_const_binary(
        &mut self,
        op: BinaryOp,
        lhs: &Expr,
        rhs: &Expr,
    ) -> Option<(ConstVal, TypeId)> {
        let (lv, lt) = self.eval_const_typed(lhs)?;
        // Short-circuit logical operators before evaluating rhs.
        if op == BinaryOp::LogAnd {
            return if !lv.is_nonzero() {
                Some((ConstVal::Int(0), CTypeArena::INT))
            } else {
                let (rv, _) = self.eval_const_typed(rhs)?;
                Some((ConstVal::Int(i128::from(rv.is_nonzero())), CTypeArena::INT))
            };
        }
        if op == BinaryOp::LogOr {
            return if lv.is_nonzero() {
                Some((ConstVal::Int(1), CTypeArena::INT))
            } else {
                let (rv, _) = self.eval_const_typed(rhs)?;
                Some((ConstVal::Int(i128::from(rv.is_nonzero())), CTypeArena::INT))
            };
        }
        let (rv, rt) = self.eval_const_typed(rhs)?;

        // Shifts use only the promoted left operand type (C11 §6.5.7p3).
        if matches!(op, BinaryOp::Shl | BinaryOp::Shr) {
            if !self.types.is_int(lt) || !self.types.is_int(rt) {
                return None;
            }
            let res_ty = self.types.int_promote(lt);
            let bits = self.types.int_bit_width(res_ty);
            let is_signed = self.types.is_signed_int(res_ty);
            let lv_c = self.cast_const_val(lv, res_ty);
            let ru = rv.as_u128()?;
            let val = match op {
                BinaryOp::Shl => {
                    if ru >= u128::from(bits) {
                        if is_signed {
                            ConstVal::Int(0)
                        } else {
                            ConstVal::UInt(0)
                        }
                    } else {
                        let sh = ru as u32;
                        let raw = lv_c.as_u128()?.wrapping_shl(sh);
                        self.cast_const_val(ConstVal::UInt(raw), res_ty)
                    }
                }
                BinaryOp::Shr => {
                    if ru >= u128::from(bits) {
                        if is_signed && lv_c.as_i128()? < 0 {
                            ConstVal::Int(-1)
                        } else if is_signed {
                            ConstVal::Int(0)
                        } else {
                            ConstVal::UInt(0)
                        }
                    } else {
                        let sh = ru as u32;
                        if is_signed {
                            let li = lv_c.as_i128()?;
                            self.cast_const_val(ConstVal::Int(li >> sh), res_ty)
                        } else {
                            let lu = lv_c.as_u128()?;
                            self.cast_const_val(ConstVal::UInt(lu >> sh), res_ty)
                        }
                    }
                }
                _ => unreachable!(),
            };
            return Some((val, res_ty));
        }

        let common_ty = self.types.usual_arith(lt, rt);
        if self.types.is_float(common_ty)
            || matches!(lv, ConstVal::Float(_))
            || matches!(rv, ConstVal::Float(_))
        {
            let a = lv.as_f64();
            let b = rv.as_f64();
            return Some(match op {
                BinaryOp::Add => (ConstVal::Float(a + b), common_ty),
                BinaryOp::Sub => (ConstVal::Float(a - b), common_ty),
                BinaryOp::Mul => (ConstVal::Float(a * b), common_ty),
                BinaryOp::Div => (ConstVal::Float(a / b), common_ty),
                BinaryOp::Lt => (ConstVal::Int(i128::from(a < b)), CTypeArena::INT),
                BinaryOp::Gt => (ConstVal::Int(i128::from(a > b)), CTypeArena::INT),
                BinaryOp::Le => (ConstVal::Int(i128::from(a <= b)), CTypeArena::INT),
                BinaryOp::Ge => (ConstVal::Int(i128::from(a >= b)), CTypeArena::INT),
                BinaryOp::Eq => (ConstVal::Int(i128::from(a == b)), CTypeArena::INT),
                BinaryOp::Ne => (ConstVal::Int(i128::from(a != b)), CTypeArena::INT),
                _ => return None,
            });
        }

        let bits = self.types.int_bit_width(common_ty);
        let is_signed = self.types.is_signed_int(common_ty);
        let lv_c = self.cast_const_val(lv, common_ty);
        let rv_c = self.cast_const_val(rv, common_ty);
        let li = lv_c.as_i128()?;
        let ri = rv_c.as_i128()?;
        let lu = lv_c.as_u128()?;
        let ru = rv_c.as_u128()?;
        let min_signed = if bits >= 128 {
            i128::MIN
        } else {
            -(1i128 << (bits - 1))
        };

        Some(match op {
            BinaryOp::Add => {
                let raw = lu.wrapping_add(ru);
                (
                    self.cast_const_val(ConstVal::UInt(raw), common_ty),
                    common_ty,
                )
            }
            BinaryOp::Sub => {
                let raw = lu.wrapping_sub(ru);
                (
                    self.cast_const_val(ConstVal::UInt(raw), common_ty),
                    common_ty,
                )
            }
            BinaryOp::Mul => {
                let raw = lu.wrapping_mul(ru);
                (
                    self.cast_const_val(ConstVal::UInt(raw), common_ty),
                    common_ty,
                )
            }
            BinaryOp::Div => {
                if ru == 0 {
                    return None;
                }
                if is_signed {
                    if li == min_signed && ri == -1 {
                        return None;
                    }
                    (
                        self.cast_const_val(ConstVal::Int(li / ri), common_ty),
                        common_ty,
                    )
                } else {
                    (
                        self.cast_const_val(ConstVal::UInt(lu / ru), common_ty),
                        common_ty,
                    )
                }
            }
            BinaryOp::Rem => {
                if ru == 0 {
                    return None;
                }
                if is_signed {
                    if li == min_signed && ri == -1 {
                        return Some((ConstVal::Int(0), common_ty));
                    }
                    (
                        self.cast_const_val(ConstVal::Int(li % ri), common_ty),
                        common_ty,
                    )
                } else {
                    (
                        self.cast_const_val(ConstVal::UInt(lu % ru), common_ty),
                        common_ty,
                    )
                }
            }
            BinaryOp::BitAnd => (
                self.cast_const_val(ConstVal::UInt(lu & ru), common_ty),
                common_ty,
            ),
            BinaryOp::BitXor => (
                self.cast_const_val(ConstVal::UInt(lu ^ ru), common_ty),
                common_ty,
            ),
            BinaryOp::BitOr => (
                self.cast_const_val(ConstVal::UInt(lu | ru), common_ty),
                common_ty,
            ),
            BinaryOp::Lt => (
                ConstVal::Int(i128::from(if is_signed { li < ri } else { lu < ru })),
                CTypeArena::INT,
            ),
            BinaryOp::Gt => (
                ConstVal::Int(i128::from(if is_signed { li > ri } else { lu > ru })),
                CTypeArena::INT,
            ),
            BinaryOp::Le => (
                ConstVal::Int(i128::from(if is_signed { li <= ri } else { lu <= ru })),
                CTypeArena::INT,
            ),
            BinaryOp::Ge => (
                ConstVal::Int(i128::from(if is_signed { li >= ri } else { lu >= ru })),
                CTypeArena::INT,
            ),
            BinaryOp::Eq => (
                ConstVal::Int(i128::from(if is_signed { li == ri } else { lu == ru })),
                CTypeArena::INT,
            ),
            BinaryOp::Ne => (
                ConstVal::Int(i128::from(if is_signed { li != ri } else { lu != ru })),
                CTypeArena::INT,
            ),
            BinaryOp::Shl | BinaryOp::Shr | BinaryOp::LogAnd | BinaryOp::LogOr => unreachable!(),
        })
    }

    fn cast_const_val(&self, val: ConstVal, ty: TypeId) -> ConstVal {
        let unq = self.types.get(ty);
        if matches!(unq.kind, CTypeKind::Bool) {
            return ConstVal::Int(i128::from(val.is_nonzero()));
        }
        if self.types.is_float(ty) {
            return ConstVal::Float(val.as_f64());
        }
        if self.types.is_int(ty) || self.types.is_ptr(ty) {
            let bits = self.types.int_bit_width(ty);
            let raw = match val {
                ConstVal::Int(i) => i as u128,
                ConstVal::UInt(u) => u,
                ConstVal::Float(f) => f as i128 as u128,
            };
            let mask = if bits >= 128 {
                u128::MAX
            } else {
                (1u128 << bits) - 1
            };
            let masked = raw & mask;
            if self.types.is_ptr(ty) || !self.types.is_signed_int(ty) {
                return ConstVal::UInt(masked);
            }
            let sign_bit = 1u128 << (bits - 1);
            let signed = if (masked & sign_bit) != 0 && bits < 128 {
                (masked | !mask) as i128
            } else {
                masked as i128
            };
            return ConstVal::Int(signed);
        }
        val
    }

    fn eval_offsetof(
        &mut self,
        tn: &TypeName,
        steps: &[OffsetofStep],
        span: &SourceSpan,
    ) -> Option<ConstVal> {
        let mut cur_ty = self.resolve_type_name(tn);
        let mut offset: u64 = 0;
        for step in steps {
            match step {
                OffsetofStep::Field(name) => {
                    let CTypeKind::Record(rid) = self.types.get(cur_ty).kind else {
                        return None;
                    };
                    let found = self.types.lookup_field(rid, name)?;
                    if found.bit_width.is_some() {
                        self.emit_type_error(
                            format!("cannot compute offset of bit-field `{name}`"),
                            span.clone(),
                            "`offsetof` cannot be applied to bit-field members",
                        );
                        return None;
                    }
                    offset = offset.checked_add(found.byte_offset)?;
                    cur_ty = found.ty;
                }
                OffsetofStep::Index(idx_expr) => {
                    let idx = self.eval_const_expr(idx_expr)?.as_u64()?;
                    let CTypeKind::Array { elem, .. } = self.types.get(cur_ty).kind else {
                        return None;
                    };
                    let elem_sz = self.types.sizeof(elem)?;
                    offset = offset.checked_add(elem_sz.checked_mul(idx)?)?;
                    cur_ty = elem;
                }
            }
        }
        Some(ConstVal::UInt(u128::from(offset)))
    }

    fn eval_builtin_const_call(&mut self, name: &str, args: &[Expr]) -> Option<(ConstVal, TypeId)> {
        let long_is_64 = self.config.target.pointer_width >= 8;
        match name {
            "__builtin_constant_p" => {
                let is_const = args
                    .first()
                    .is_some_and(|e| self.eval_const_expr(e).is_some());
                Some((ConstVal::Int(i128::from(is_const)), CTypeArena::INT))
            }
            "__builtin_expect" => self.eval_const_typed(args.first()?),
            "__builtin_clz" => {
                let v = self.eval_const_expr(args.first()?)?.as_u128()? as u32;
                (v != 0).then(|| {
                    (
                        ConstVal::Int(i128::from(v.leading_zeros())),
                        CTypeArena::INT,
                    )
                })
            }
            "__builtin_clzl" => {
                let raw = self.eval_const_expr(args.first()?)?.as_u128()?;
                if long_is_64 {
                    let v = raw as u64;
                    (v != 0).then(|| {
                        (
                            ConstVal::Int(i128::from(v.leading_zeros())),
                            CTypeArena::INT,
                        )
                    })
                } else {
                    let v = raw as u32;
                    (v != 0).then(|| {
                        (
                            ConstVal::Int(i128::from(v.leading_zeros())),
                            CTypeArena::INT,
                        )
                    })
                }
            }
            "__builtin_clzll" => {
                let v = self.eval_const_expr(args.first()?)?.as_u128()? as u64;
                (v != 0).then(|| {
                    (
                        ConstVal::Int(i128::from(v.leading_zeros())),
                        CTypeArena::INT,
                    )
                })
            }
            "__builtin_ctz" => {
                let v = self.eval_const_expr(args.first()?)?.as_u128()? as u32;
                (v != 0).then(|| {
                    (
                        ConstVal::Int(i128::from(v.trailing_zeros())),
                        CTypeArena::INT,
                    )
                })
            }
            "__builtin_ctzl" => {
                let raw = self.eval_const_expr(args.first()?)?.as_u128()?;
                if long_is_64 {
                    let v = raw as u64;
                    (v != 0).then(|| {
                        (
                            ConstVal::Int(i128::from(v.trailing_zeros())),
                            CTypeArena::INT,
                        )
                    })
                } else {
                    let v = raw as u32;
                    (v != 0).then(|| {
                        (
                            ConstVal::Int(i128::from(v.trailing_zeros())),
                            CTypeArena::INT,
                        )
                    })
                }
            }
            "__builtin_ctzll" => {
                let v = self.eval_const_expr(args.first()?)?.as_u128()? as u64;
                (v != 0).then(|| {
                    (
                        ConstVal::Int(i128::from(v.trailing_zeros())),
                        CTypeArena::INT,
                    )
                })
            }
            "__builtin_ffs" => {
                let v = self.eval_const_expr(args.first()?)?.as_u128()? as u32;
                let r = if v == 0 {
                    0
                } else {
                    i128::from(v.trailing_zeros() + 1)
                };
                Some((ConstVal::Int(r), CTypeArena::INT))
            }
            "__builtin_ffsl" => {
                let raw = self.eval_const_expr(args.first()?)?.as_u128()?;
                let r = if long_is_64 {
                    let v = raw as u64;
                    if v == 0 {
                        0
                    } else {
                        i128::from(v.trailing_zeros() + 1)
                    }
                } else {
                    let v = raw as u32;
                    if v == 0 {
                        0
                    } else {
                        i128::from(v.trailing_zeros() + 1)
                    }
                };
                Some((ConstVal::Int(r), CTypeArena::INT))
            }
            "__builtin_ffsll" => {
                let v = self.eval_const_expr(args.first()?)?.as_u128()? as u64;
                let r = if v == 0 {
                    0
                } else {
                    i128::from(v.trailing_zeros() + 1)
                };
                Some((ConstVal::Int(r), CTypeArena::INT))
            }
            "__builtin_popcount" => {
                let v = self.eval_const_expr(args.first()?)?.as_u128()? as u32;
                Some((ConstVal::Int(i128::from(v.count_ones())), CTypeArena::INT))
            }
            "__builtin_popcountl" => {
                let raw = self.eval_const_expr(args.first()?)?.as_u128()?;
                let c = if long_is_64 {
                    (raw as u64).count_ones()
                } else {
                    (raw as u32).count_ones()
                };
                Some((ConstVal::Int(i128::from(c)), CTypeArena::INT))
            }
            "__builtin_popcountll" => {
                let v = self.eval_const_expr(args.first()?)?.as_u128()? as u64;
                Some((ConstVal::Int(i128::from(v.count_ones())), CTypeArena::INT))
            }
            "__builtin_parity" => {
                let v = self.eval_const_expr(args.first()?)?.as_u128()? as u32;
                Some((
                    ConstVal::Int(i128::from(v.count_ones() & 1)),
                    CTypeArena::INT,
                ))
            }
            "__builtin_parityl" => {
                let raw = self.eval_const_expr(args.first()?)?.as_u128()?;
                let c = if long_is_64 {
                    (raw as u64).count_ones() & 1
                } else {
                    (raw as u32).count_ones() & 1
                };
                Some((ConstVal::Int(i128::from(c)), CTypeArena::INT))
            }
            "__builtin_parityll" => {
                let v = self.eval_const_expr(args.first()?)?.as_u128()? as u64;
                Some((
                    ConstVal::Int(i128::from(v.count_ones() & 1)),
                    CTypeArena::INT,
                ))
            }
            "__builtin_bswap16" => {
                let v = self.eval_const_expr(args.first()?)?.as_u128()? as u16;
                Some((
                    ConstVal::UInt(u128::from(v.swap_bytes())),
                    CTypeArena::USHORT,
                ))
            }
            "__builtin_bswap32" => {
                let v = self.eval_const_expr(args.first()?)?.as_u128()? as u32;
                Some((ConstVal::UInt(u128::from(v.swap_bytes())), CTypeArena::UINT))
            }
            "__builtin_bswap64" => {
                let v = self.eval_const_expr(args.first()?)?.as_u128()? as u64;
                Some((
                    ConstVal::UInt(u128::from(v.swap_bytes())),
                    CTypeArena::ULLONG,
                ))
            }
            _ => None,
        }
    }
}

fn string_code_unit_count(parts: &[crate::c_v2::StringLit]) -> u64 {
    let prefix = parts
        .iter()
        .find(|p| p.prefix != crate::c_v2::StringPrefix::None)
        .map(|p| p.prefix)
        .unwrap_or(crate::c_v2::StringPrefix::None);
    let mut total = 0u64;
    for part in parts {
        match prefix {
            crate::c_v2::StringPrefix::None | crate::c_v2::StringPrefix::U8 => {
                total += part.bytes.len() as u64;
            }
            crate::c_v2::StringPrefix::U16 => {
                let mut rest = part.bytes.as_slice();
                while !rest.is_empty() {
                    match std::str::from_utf8(rest) {
                        Ok(s) => {
                            total += s.chars().map(|c| c.len_utf16() as u64).sum::<u64>();
                            break;
                        }
                        Err(e) => {
                            let valid = e.valid_up_to();
                            if valid > 0 {
                                if let Ok(s) = std::str::from_utf8(&rest[..valid]) {
                                    total += s.chars().map(|c| c.len_utf16() as u64).sum::<u64>();
                                }
                            }
                            let skip = e.error_len().unwrap_or(1).max(1);
                            total += skip as u64;
                            rest = &rest[(valid + skip).min(rest.len())..];
                        }
                    }
                }
            }
            crate::c_v2::StringPrefix::L | crate::c_v2::StringPrefix::U32 => {
                let mut rest = part.bytes.as_slice();
                while !rest.is_empty() {
                    match std::str::from_utf8(rest) {
                        Ok(s) => {
                            total += s.chars().count() as u64;
                            break;
                        }
                        Err(e) => {
                            let valid = e.valid_up_to();
                            if valid > 0 {
                                if let Ok(s) = std::str::from_utf8(&rest[..valid]) {
                                    total += s.chars().count() as u64;
                                }
                            }
                            let skip = e.error_len().unwrap_or(1).max(1);
                            total += skip as u64;
                            rest = &rest[(valid + skip).min(rest.len())..];
                        }
                    }
                }
            }
        }
    }
    total
}

fn ts_bit_int(specs: &[TypeSpec]) -> Option<bool> {
    specs
        .iter()
        .any(|s| matches!(s, TypeSpec::BitInt(_)))
        .then_some(true)
}

impl<'a> Sema<'a> {
    fn call_is_noreturn(&self, expr: &Expr) -> bool {
        let mut e = expr;
        while let ExprKind::Paren(inner) = &e.kind {
            e = inner;
        }
        let ExprKind::Call(callee, _) = &e.kind else {
            return false;
        };
        let mut c = callee.as_ref();
        while let ExprKind::Paren(inner) = &c.kind {
            c = inner;
        }
        if let Some(sym_id) = self.expr_symbols.get(c.expr_id).copied().flatten() {
            return self.symbols[sym_id.0 as usize].is_noreturn;
        }
        let is_builtin_noreturn = matches!(
            &c.kind,
            ExprKind::Ident(n)
                if matches!(
                    n.as_str(),
                    "__builtin_unreachable"
                        | "__builtin_trap"
                        | "__builtin_abort"
                        | "abort"
                        | "exit"
                        | "_Exit"
                )
        );
        if is_builtin_noreturn {
            return true;
        }
        if let ExprKind::Ident(n) = &c.kind {
            if let Some(&sym_id) = self.sym_scopes.lookup(n) {
                return self.symbols[sym_id.0 as usize].is_noreturn;
            }
        }
        false
    }

    fn stmt_definitely_exits(&self, stmt: &Stmt) -> bool {
        match stmt {
            Stmt::Return(..) => true,
            Stmt::Expr(Some(e), _) => self.call_is_noreturn(e),
            Stmt::Compound(items, _) => items.iter().any(|item| match item {
                BlockItem::Stmt(s) => self.stmt_definitely_exits(s),
                _ => false,
            }),
            Stmt::If {
                cond,
                then_branch,
                else_branch,
                ..
            } => match self.eval_const_bool(cond) {
                Some(true) => self.stmt_definitely_exits(then_branch),
                Some(false) => else_branch
                    .as_deref()
                    .is_some_and(|el| self.stmt_definitely_exits(el)),
                None => {
                    self.stmt_definitely_exits(then_branch)
                        && else_branch
                            .as_deref()
                            .is_some_and(|el| self.stmt_definitely_exits(el))
                }
            },
            Stmt::While { cond, body, .. } => {
                self.eval_const_bool(cond) == Some(true) && !stmt_has_break(body)
            }
            Stmt::DoWhile { body, cond, .. } => {
                !stmt_has_break(body)
                    && (self.eval_const_bool(cond) == Some(true)
                        || (!stmt_has_continue(body)
                            && !stmt_has_goto(body)
                            && self.stmt_definitely_exits(body)))
            }
            Stmt::For { cond, body, .. } => {
                !stmt_has_break(body)
                    && cond
                        .as_ref()
                        .is_none_or(|c| self.eval_const_bool(c) == Some(true))
            }
            Stmt::Label(_, _, inner, _)
            | Stmt::Case { stmt: inner, .. }
            | Stmt::Default(inner, _) => self.stmt_definitely_exits(inner),
            Stmt::Switch { body, .. } => {
                switch_has_default(body)
                    && !stmt_has_break(body)
                    && match body.as_ref() {
                        Stmt::Compound(items, _) => {
                            items.iter().rev().find_map(|item| match item {
                                BlockItem::Stmt(s) => Some(self.stmt_definitely_exits(s)),
                                _ => None,
                            })
                        }
                        other => Some(self.stmt_definitely_exits(other)),
                    }
                    .unwrap_or(false)
            }
            _ => false,
        }
    }

    fn stmt_exits_or_jumps(&self, stmt: &Stmt) -> bool {
        if self.stmt_definitely_exits(stmt) {
            return true;
        }
        match stmt {
            Stmt::Goto(..) | Stmt::GotoExpr(..) | Stmt::Break(_) | Stmt::Continue(_) => true,
            Stmt::Compound(items, _) => items.iter().any(|item| match item {
                BlockItem::Stmt(s) => self.stmt_exits_or_jumps(s),
                _ => false,
            }),
            Stmt::If {
                cond,
                then_branch,
                else_branch,
                ..
            } => match self.eval_const_bool(cond) {
                Some(true) => self.stmt_exits_or_jumps(then_branch),
                Some(false) => else_branch
                    .as_deref()
                    .is_some_and(|el| self.stmt_exits_or_jumps(el)),
                None => {
                    self.stmt_exits_or_jumps(then_branch)
                        && else_branch
                            .as_deref()
                            .is_some_and(|el| self.stmt_exits_or_jumps(el))
                }
            },
            Stmt::DoWhile { body, .. } => {
                !stmt_has_break(body)
                    && !stmt_has_continue(body)
                    && !stmt_has_goto(body)
                    && self.stmt_exits_or_jumps(body)
            }
            Stmt::Label(_, _, inner, _)
            | Stmt::Case { stmt: inner, .. }
            | Stmt::Default(inner, _) => self.stmt_exits_or_jumps(inner),
            _ => false,
        }
    }

    fn stmt_ends_terminated(&self, stmt: &Stmt) -> bool {
        match stmt {
            Stmt::Compound(items, _) => items
                .iter()
                .rev()
                .find_map(|item| match item {
                    BlockItem::Stmt(s) => Some(self.stmt_ends_terminated(s)),
                    _ => None,
                })
                .unwrap_or(false),
            Stmt::Label(_, _, inner, _)
            | Stmt::Case { stmt: inner, .. }
            | Stmt::Default(inner, _) => self.stmt_ends_terminated(inner),
            other => {
                self.stmt_definitely_exits(other)
                    || matches!(other, Stmt::Break(_) | Stmt::Continue(_) | Stmt::Goto(..))
            }
        }
    }

    fn prescan_fn_uninit_info(&mut self, body: &Stmt) {
        let mut scopes: ScopeStack<(u32, usize)> = ScopeStack::new();
        scopes.push();
        let mut pure_written = BTreeSet::new();
        let mut has_goto = false;
        self.prescan_uninit_stmt(body, &mut scopes, &mut pure_written, &mut has_goto, 0);
        self.fn_pure_written_decls = pure_written;
        self.fn_has_goto = has_goto;
        let (reachable, has_addr_label) = self.compute_reachable_labels(body);
        self.reachable_labels = reachable;
        self.fn_has_addr_label = has_addr_label;
    }

    fn compute_reachable_labels(&self, body: &Stmt) -> (BTreeSet<String>, bool) {
        let mut labels = BTreeSet::new();
        let mut has_addr_label = false;
        loop {
            let prev_len = labels.len();
            let prev_addr = has_addr_label;
            let mut active = true;
            self.walk_reachability_stmt(
                body,
                &mut active,
                false,
                &mut labels,
                &mut has_addr_label,
                0,
            );
            if labels.len() == prev_len && has_addr_label == prev_addr {
                break;
            }
        }
        (labels, has_addr_label)
    }

    fn walk_reachability_stmt(
        &self,
        stmt: &Stmt,
        active: &mut bool,
        in_live_switch: bool,
        labels: &mut BTreeSet<String>,
        has_addr_label: &mut bool,
        depth: usize,
    ) {
        if depth > MAX_SEMA_DEPTH {
            return;
        }
        let next = depth + 1;
        match stmt {
            Stmt::Compound(items, _) => {
                for item in items {
                    match item {
                        BlockItem::Decl(d) => {
                            if *active {
                                self.walk_reachability_decl(d, labels, has_addr_label, next);
                            }
                        }
                        BlockItem::Stmt(s) => {
                            self.walk_reachability_stmt(
                                s,
                                active,
                                in_live_switch,
                                labels,
                                has_addr_label,
                                next,
                            );
                        }
                        BlockItem::StaticAssert(_) | BlockItem::LocalLabels(..) => {}
                    }
                }
            }
            Stmt::Decl(d) => {
                if *active {
                    self.walk_reachability_decl(d, labels, has_addr_label, next);
                }
            }
            Stmt::Expr(Some(e), _) => {
                if *active {
                    self.walk_reachability_expr(e, labels, has_addr_label, next);
                    if self.call_is_noreturn(e) {
                        *active = false;
                    }
                }
            }
            Stmt::Return(opt, _) => {
                if *active {
                    if let Some(e) = opt {
                        self.walk_reachability_expr(e, labels, has_addr_label, next);
                    }
                    *active = false;
                }
            }
            Stmt::Break(_) | Stmt::Continue(_) => {
                *active = false;
            }
            Stmt::Goto(lbl, _) => {
                if *active {
                    labels.insert(lbl.clone());
                    *active = false;
                }
            }
            Stmt::GotoExpr(e, _) => {
                if *active {
                    self.walk_reachability_expr(e, labels, has_addr_label, next);
                    *has_addr_label = true;
                    *active = false;
                }
            }
            Stmt::Asm(asm) => {
                if *active {
                    for op in asm.outputs.iter().chain(asm.inputs.iter()) {
                        self.walk_reachability_expr(&op.expr, labels, has_addr_label, next);
                    }
                    if asm.is_goto {
                        for lbl in &asm.goto_labels {
                            labels.insert(lbl.clone());
                        }
                    }
                }
            }
            Stmt::Label(name, _, inner, _) => {
                if *active || *has_addr_label || labels.contains(name) {
                    *active = true;
                }
                self.walk_reachability_stmt(
                    inner,
                    active,
                    in_live_switch,
                    labels,
                    has_addr_label,
                    next,
                );
            }
            Stmt::Case { stmt: inner, .. } | Stmt::Default(inner, _) => {
                if in_live_switch {
                    *active = true;
                }
                self.walk_reachability_stmt(
                    inner,
                    active,
                    in_live_switch,
                    labels,
                    has_addr_label,
                    next,
                );
            }
            Stmt::If {
                cond,
                then_branch,
                else_branch,
                ..
            } => {
                if *active {
                    self.walk_reachability_expr(cond, labels, has_addr_label, next);
                }
                let mut then_active = *active;
                let mut else_active = *active;
                match self.eval_const_bool(cond) {
                    Some(true) => else_active = false,
                    Some(false) => then_active = false,
                    None => {}
                }
                self.walk_reachability_stmt(
                    then_branch,
                    &mut then_active,
                    in_live_switch,
                    labels,
                    has_addr_label,
                    next,
                );
                if let Some(el) = else_branch {
                    self.walk_reachability_stmt(
                        el,
                        &mut else_active,
                        in_live_switch,
                        labels,
                        has_addr_label,
                        next,
                    );
                }
                *active = then_active || else_active;
            }
            Stmt::Switch { cond, body, .. } => {
                let switch_live = *active;
                if switch_live {
                    self.walk_reachability_expr(cond, labels, has_addr_label, next);
                }
                let mut body_active = switch_live;
                self.walk_reachability_stmt(
                    body,
                    &mut body_active,
                    switch_live,
                    labels,
                    has_addr_label,
                    next,
                );
                *active = switch_live
                    && (!switch_has_default(body) || body_active || stmt_has_break(body));
            }
            Stmt::While { cond, body, .. } => {
                if *active {
                    self.walk_reachability_expr(cond, labels, has_addr_label, next);
                }
                let cv = self.eval_const_bool(cond);
                let mut body_active = *active && cv != Some(false);
                self.walk_reachability_stmt(
                    body,
                    &mut body_active,
                    in_live_switch,
                    labels,
                    has_addr_label,
                    next,
                );
                if cv == Some(true) && !stmt_has_break(body) {
                    *active = false;
                }
            }
            Stmt::DoWhile { body, cond, .. } => {
                let entered = *active;
                self.walk_reachability_stmt(
                    body,
                    active,
                    in_live_switch,
                    labels,
                    has_addr_label,
                    next,
                );
                let cond_active = *active || (entered && stmt_has_continue(body));
                if cond_active {
                    self.walk_reachability_expr(cond, labels, has_addr_label, next);
                }
                let cv = self.eval_const_bool(cond);
                if cv == Some(true) && !stmt_has_break(body) {
                    *active = false;
                } else if entered && stmt_has_break(body) {
                    *active = true;
                }
            }
            Stmt::For {
                init,
                cond,
                step,
                body,
                ..
            } => {
                if *active {
                    if let Some(fi) = init {
                        match &**fi {
                            ForInit::Decl(d) => {
                                self.walk_reachability_decl(d, labels, has_addr_label, next);
                            }
                            ForInit::Expr(e) => {
                                self.walk_reachability_expr(e, labels, has_addr_label, next);
                            }
                        }
                    }
                    if let Some(c) = cond {
                        self.walk_reachability_expr(c, labels, has_addr_label, next);
                    }
                }
                let cv = cond.as_ref().and_then(|c| self.eval_const_bool(c));
                let entered_body = *active && cv != Some(false);
                let mut body_active = entered_body;
                self.walk_reachability_stmt(
                    body,
                    &mut body_active,
                    in_live_switch,
                    labels,
                    has_addr_label,
                    next,
                );
                if let Some(st) = step
                    && (body_active || (entered_body && stmt_has_continue(body)))
                {
                    self.walk_reachability_expr(st, labels, has_addr_label, next);
                }
                if cond.as_ref().is_none_or(|_| cv == Some(true)) && !stmt_has_break(body) {
                    *active = false;
                }
            }
            Stmt::Expr(None, _) | Stmt::Error(_) => {}
        }
    }

    fn walk_reachability_decl(
        &self,
        decl: &Declaration,
        labels: &mut BTreeSet<String>,
        has_addr_label: &mut bool,
        depth: usize,
    ) {
        if depth > MAX_SEMA_DEPTH {
            return;
        }
        for id_decl in &decl.declarators {
            if let Some(init) = &id_decl.init {
                self.walk_reachability_init(init, labels, has_addr_label, depth + 1);
            }
        }
    }

    fn walk_reachability_init(
        &self,
        init: &Initializer,
        labels: &mut BTreeSet<String>,
        has_addr_label: &mut bool,
        depth: usize,
    ) {
        if depth > MAX_SEMA_DEPTH {
            return;
        }
        match init {
            Initializer::Expr(e) => {
                self.walk_reachability_expr(e, labels, has_addr_label, depth + 1)
            }
            Initializer::List(items, _) => {
                for item in items {
                    self.walk_reachability_init(&item.init, labels, has_addr_label, depth + 1);
                }
            }
        }
    }

    fn walk_reachability_expr(
        &self,
        expr: &Expr,
        labels: &mut BTreeSet<String>,
        has_addr_label: &mut bool,
        depth: usize,
    ) {
        if depth > MAX_SEMA_DEPTH {
            return;
        }
        let next = depth + 1;
        match &expr.kind {
            ExprKind::LabelAddr(lbl) => {
                *has_addr_label = true;
                labels.insert(lbl.clone());
            }
            ExprKind::Paren(e)
            | ExprKind::Unary(_, e)
            | ExprKind::PostInc(e)
            | ExprKind::PostDec(e)
            | ExprKind::Cast(_, e)
            | ExprKind::Member(e, _)
            | ExprKind::PtrMember(e, _)
            | ExprKind::VaArg(e, _) => {
                self.walk_reachability_expr(e, labels, has_addr_label, next);
            }
            ExprKind::Binary(_, l, r)
            | ExprKind::Assign(_, l, r)
            | ExprKind::Comma(l, r)
            | ExprKind::Index(l, r) => {
                self.walk_reachability_expr(l, labels, has_addr_label, next);
                self.walk_reachability_expr(r, labels, has_addr_label, next);
            }
            ExprKind::Conditional {
                cond,
                then_expr,
                else_expr,
            } => {
                self.walk_reachability_expr(cond, labels, has_addr_label, next);
                let cv = self.eval_const_bool(cond);
                if cv != Some(false)
                    && let Some(t) = then_expr
                {
                    self.walk_reachability_expr(t, labels, has_addr_label, next);
                }
                if cv != Some(true) {
                    self.walk_reachability_expr(else_expr, labels, has_addr_label, next);
                }
            }
            ExprKind::ChooseExpr(cond, t, e) => match self.eval_const_bool(cond) {
                Some(true) => self.walk_reachability_expr(t, labels, has_addr_label, next),
                Some(false) => self.walk_reachability_expr(e, labels, has_addr_label, next),
                None => {
                    self.walk_reachability_expr(t, labels, has_addr_label, next);
                    self.walk_reachability_expr(e, labels, has_addr_label, next);
                }
            },
            ExprKind::CompoundLiteral(_, init) => {
                self.walk_reachability_init(init, labels, has_addr_label, next);
            }
            ExprKind::Call(callee, args) => {
                self.walk_reachability_expr(callee, labels, has_addr_label, next);
                for a in args {
                    self.walk_reachability_expr(a, labels, has_addr_label, next);
                }
            }
            ExprKind::Generic {
                controlling,
                assocs,
            } => {
                self.walk_reachability_expr(controlling, labels, has_addr_label, next);
                for a in assocs {
                    self.walk_reachability_expr(&a.expr, labels, has_addr_label, next);
                }
            }
            ExprKind::StmtExpr(items) => {
                let mut active = true;
                for item in items {
                    match item {
                        BlockItem::Decl(d) => {
                            if active {
                                self.walk_reachability_decl(d, labels, has_addr_label, next);
                            }
                        }
                        BlockItem::Stmt(s) => {
                            self.walk_reachability_stmt(
                                s,
                                &mut active,
                                false,
                                labels,
                                has_addr_label,
                                next,
                            );
                        }
                        BlockItem::StaticAssert(_) | BlockItem::LocalLabels(..) => {}
                    }
                }
            }
            ExprKind::Ident(_)
            | ExprKind::Int(_)
            | ExprKind::Float(_)
            | ExprKind::Char(_)
            | ExprKind::Str(_)
            | ExprKind::Bool(_)
            | ExprKind::Nullptr
            | ExprKind::SizeofExpr(_)
            | ExprKind::SizeofType(_)
            | ExprKind::AlignofExpr(_)
            | ExprKind::AlignofType(_)
            | ExprKind::TypesCompatibleP(..)
            | ExprKind::Error => {}
            ExprKind::Offsetof(_, steps) => {
                for step in steps {
                    if let OffsetofStep::Index(e) = step {
                        self.walk_reachability_expr(e, labels, has_addr_label, next);
                    }
                }
            }
        }
    }

    fn collect_pure_written_syms_in_stmt(
        &self,
        stmt: &Stmt,
        shadowed: &mut Vec<BTreeSet<String>>,
        out: &mut BTreeSet<SymbolId>,
        depth: usize,
    ) {
        if depth > MAX_SEMA_DEPTH {
            return;
        }
        let next = depth + 1;
        match stmt {
            Stmt::Compound(items, _) => {
                shadowed.push(BTreeSet::new());
                let mut dead = false;
                for item in items {
                    match item {
                        BlockItem::Decl(d) => {
                            if !dead {
                                self.collect_pure_written_syms_in_decl(d, shadowed, out, next);
                            } else {
                                self.record_shadowed_decl(d, shadowed);
                            }
                        }
                        BlockItem::Stmt(s) => {
                            if dead {
                                if stmt_has_label_or_case(s) {
                                    dead = false;
                                } else {
                                    continue;
                                }
                            }
                            self.collect_pure_written_syms_in_stmt(s, shadowed, out, next);
                            if self.stmt_ends_terminated(s) {
                                dead = true;
                            }
                        }
                        BlockItem::StaticAssert(_) | BlockItem::LocalLabels(..) => {}
                    }
                }
                shadowed.pop();
            }
            Stmt::Decl(d) => self.collect_pure_written_syms_in_decl(d, shadowed, out, next),
            Stmt::Expr(Some(e), _) | Stmt::Return(Some(e), _) | Stmt::GotoExpr(e, _) => {
                self.collect_pure_written_syms_in_expr(e, shadowed, out, next);
            }
            Stmt::If {
                cond,
                then_branch,
                else_branch,
                ..
            } => {
                self.collect_pure_written_syms_in_expr(cond, shadowed, out, next);
                match self.eval_const_bool(cond) {
                    Some(true) => {
                        self.collect_pure_written_syms_in_stmt(then_branch, shadowed, out, next);
                        if let Some(el) = else_branch
                            && stmt_has_label_or_case(el)
                        {
                            self.collect_pure_written_syms_in_stmt(el, shadowed, out, next);
                        }
                    }
                    Some(false) => {
                        if stmt_has_label_or_case(then_branch) {
                            self.collect_pure_written_syms_in_stmt(
                                then_branch,
                                shadowed,
                                out,
                                next,
                            );
                        }
                        if let Some(el) = else_branch {
                            self.collect_pure_written_syms_in_stmt(el, shadowed, out, next);
                        }
                    }
                    None => {
                        self.collect_pure_written_syms_in_stmt(then_branch, shadowed, out, next);
                        if let Some(el) = else_branch {
                            self.collect_pure_written_syms_in_stmt(el, shadowed, out, next);
                        }
                    }
                }
            }
            Stmt::Switch { cond, body, .. } => {
                self.collect_pure_written_syms_in_expr(cond, shadowed, out, next);
                self.collect_pure_written_syms_in_stmt(body, shadowed, out, next);
            }
            Stmt::While { cond, body, .. } => {
                self.collect_pure_written_syms_in_expr(cond, shadowed, out, next);
                if self.eval_const_bool(cond) != Some(false) || stmt_has_label_or_case(body) {
                    self.collect_pure_written_syms_in_stmt(body, shadowed, out, next);
                }
            }
            Stmt::DoWhile { body, cond, .. } => {
                self.collect_pure_written_syms_in_stmt(body, shadowed, out, next);
                self.collect_pure_written_syms_in_expr(cond, shadowed, out, next);
            }
            Stmt::For {
                init,
                cond,
                step,
                body,
                ..
            } => {
                shadowed.push(BTreeSet::new());
                if let Some(fi) = init {
                    match &**fi {
                        ForInit::Decl(d) => {
                            self.collect_pure_written_syms_in_decl(d, shadowed, out, next);
                        }
                        ForInit::Expr(e) => {
                            self.collect_pure_written_syms_in_expr(e, shadowed, out, next);
                        }
                    }
                }
                if let Some(c) = cond {
                    self.collect_pure_written_syms_in_expr(c, shadowed, out, next);
                }
                let cond_false = cond
                    .as_ref()
                    .is_some_and(|c| self.eval_const_bool(c) == Some(false));
                if !cond_false || stmt_has_label_or_case(body) {
                    self.collect_pure_written_syms_in_stmt(body, shadowed, out, next);
                    if let Some(st) = step {
                        self.collect_pure_written_syms_in_expr(st, shadowed, out, next);
                    }
                }
                shadowed.pop();
            }
            Stmt::Label(_, _, inner, _)
            | Stmt::Case { stmt: inner, .. }
            | Stmt::Default(inner, _) => {
                self.collect_pure_written_syms_in_stmt(inner, shadowed, out, next);
            }
            Stmt::Asm(asm) => {
                for op in &asm.outputs {
                    if op.constraint.trim_start().starts_with('=') {
                        self.record_pure_write_ident(&op.expr, shadowed, out);
                    }
                    self.collect_pure_written_syms_in_expr(&op.expr, shadowed, out, next);
                }
                for op in &asm.inputs {
                    self.collect_pure_written_syms_in_expr(&op.expr, shadowed, out, next);
                }
            }
            _ => {}
        }
    }

    fn record_shadowed_decl(&self, decl: &Declaration, shadowed: &mut [BTreeSet<String>]) {
        let skip = decl
            .specs
            .storage
            .iter()
            .any(|sc| matches!(sc, StorageClass::Typedef | StorageClass::Extern));
        if skip {
            return;
        }
        if let Some(top) = shadowed.last_mut() {
            for id_decl in &decl.declarators {
                if let Some(name) = &id_decl.declarator.name {
                    top.insert(name.clone());
                }
            }
        }
    }

    fn collect_pure_written_syms_in_decl(
        &self,
        decl: &Declaration,
        shadowed: &mut Vec<BTreeSet<String>>,
        out: &mut BTreeSet<SymbolId>,
        depth: usize,
    ) {
        if depth > MAX_SEMA_DEPTH {
            return;
        }
        let skip = decl
            .specs
            .storage
            .iter()
            .any(|sc| matches!(sc, StorageClass::Typedef | StorageClass::Extern));
        for id_decl in &decl.declarators {
            if !skip
                && let Some(name) = &id_decl.declarator.name
                && let Some(top) = shadowed.last_mut()
            {
                top.insert(name.clone());
            }
            if let Some(init) = &id_decl.init {
                self.collect_pure_written_syms_in_init(init, shadowed, out, depth + 1);
            }
        }
    }

    fn collect_pure_written_syms_in_init(
        &self,
        init: &Initializer,
        shadowed: &mut Vec<BTreeSet<String>>,
        out: &mut BTreeSet<SymbolId>,
        depth: usize,
    ) {
        if depth > MAX_SEMA_DEPTH {
            return;
        }
        match init {
            Initializer::Expr(e) => {
                self.collect_pure_written_syms_in_expr(e, shadowed, out, depth + 1);
            }
            Initializer::List(items, _) => {
                for item in items {
                    self.collect_pure_written_syms_in_init(&item.init, shadowed, out, depth + 1);
                }
            }
        }
    }

    fn record_pure_write_ident(
        &self,
        expr: &Expr,
        shadowed: &[BTreeSet<String>],
        out: &mut BTreeSet<SymbolId>,
    ) {
        let mut inner = expr;
        while let ExprKind::Paren(e) = &inner.kind {
            inner = e;
        }
        if let ExprKind::Ident(name) = &inner.kind
            && !shadowed.iter().any(|s| s.contains(name))
            && let Some(&sid) = self.sym_scopes.lookup(name)
        {
            out.insert(sid);
        }
    }

    fn collect_pure_written_syms_in_expr(
        &self,
        expr: &Expr,
        shadowed: &mut Vec<BTreeSet<String>>,
        out: &mut BTreeSet<SymbolId>,
        depth: usize,
    ) {
        if depth > MAX_SEMA_DEPTH {
            return;
        }
        let next = depth + 1;
        match &expr.kind {
            ExprKind::SizeofExpr(_)
            | ExprKind::SizeofType(_)
            | ExprKind::AlignofExpr(_)
            | ExprKind::AlignofType(_)
            | ExprKind::TypesCompatibleP(_, _) => {}
            ExprKind::Assign(AssignOp::Assign, lhs, rhs) => {
                self.record_pure_write_ident(lhs, shadowed, out);
                self.collect_pure_written_syms_in_expr(lhs, shadowed, out, next);
                self.collect_pure_written_syms_in_expr(rhs, shadowed, out, next);
            }
            ExprKind::Unary(UnaryOp::AddrOf, sub) => {
                let mut inner = sub.as_ref();
                while let ExprKind::Paren(e) | ExprKind::Member(e, _) = &inner.kind {
                    inner = e;
                }
                self.record_pure_write_ident(inner, shadowed, out);
                self.collect_pure_written_syms_in_expr(sub, shadowed, out, next);
            }
            ExprKind::Assign(_, lhs, rhs)
            | ExprKind::Binary(_, lhs, rhs)
            | ExprKind::Comma(lhs, rhs)
            | ExprKind::Index(lhs, rhs) => {
                self.collect_pure_written_syms_in_expr(lhs, shadowed, out, next);
                self.collect_pure_written_syms_in_expr(rhs, shadowed, out, next);
            }
            ExprKind::Unary(_, sub)
            | ExprKind::PostInc(sub)
            | ExprKind::PostDec(sub)
            | ExprKind::Paren(sub)
            | ExprKind::Cast(_, sub)
            | ExprKind::Member(sub, _)
            | ExprKind::PtrMember(sub, _)
            | ExprKind::VaArg(sub, _) => {
                self.collect_pure_written_syms_in_expr(sub, shadowed, out, next);
            }
            ExprKind::Conditional {
                cond,
                then_expr,
                else_expr,
            } => {
                self.collect_pure_written_syms_in_expr(cond, shadowed, out, next);
                if let Some(t) = then_expr {
                    self.collect_pure_written_syms_in_expr(t, shadowed, out, next);
                }
                self.collect_pure_written_syms_in_expr(else_expr, shadowed, out, next);
            }
            ExprKind::Call(callee, args) => {
                self.collect_pure_written_syms_in_expr(callee, shadowed, out, next);
                for a in args {
                    self.collect_pure_written_syms_in_expr(a, shadowed, out, next);
                }
            }
            ExprKind::Generic { assocs, .. } => {
                for assoc in assocs {
                    self.collect_pure_written_syms_in_expr(&assoc.expr, shadowed, out, next);
                }
            }
            ExprKind::ChooseExpr(cond, a, b) => {
                self.collect_pure_written_syms_in_expr(cond, shadowed, out, next);
                self.collect_pure_written_syms_in_expr(a, shadowed, out, next);
                self.collect_pure_written_syms_in_expr(b, shadowed, out, next);
            }
            ExprKind::CompoundLiteral(_, init) => {
                self.collect_pure_written_syms_in_init(init, shadowed, out, next);
            }
            ExprKind::StmtExpr(items) => {
                shadowed.push(BTreeSet::new());
                for item in items {
                    match item {
                        BlockItem::Decl(d) => {
                            self.collect_pure_written_syms_in_decl(d, shadowed, out, next);
                        }
                        BlockItem::Stmt(s) => {
                            self.collect_pure_written_syms_in_stmt(s, shadowed, out, next);
                        }
                        BlockItem::StaticAssert(_) | BlockItem::LocalLabels(..) => {}
                    }
                }
                shadowed.pop();
            }
            _ => {}
        }
    }

    fn prescan_uninit_decl(
        &self,
        decl: &Declaration,
        scopes: &mut ScopeStack<(u32, usize)>,
        out: &mut BTreeSet<(u32, usize)>,
        has_goto: &mut bool,
        depth: usize,
    ) {
        if depth > MAX_SEMA_DEPTH {
            return;
        }
        let skip_scope = decl
            .specs
            .storage
            .iter()
            .any(|sc| matches!(sc, StorageClass::Typedef | StorageClass::Extern));
        for (idx, id_decl) in decl.declarators.iter().enumerate() {
            if !skip_scope {
                if let Some(name) = &id_decl.declarator.name {
                    scopes.define(name.clone(), (decl.decl_id as u32, idx));
                }
            }
            if let Some(init) = &id_decl.init {
                self.prescan_uninit_init(init, scopes, out, has_goto, depth + 1);
            }
        }
    }

    fn prescan_uninit_init(
        &self,
        init: &Initializer,
        scopes: &mut ScopeStack<(u32, usize)>,
        out: &mut BTreeSet<(u32, usize)>,
        has_goto: &mut bool,
        depth: usize,
    ) {
        if depth > MAX_SEMA_DEPTH {
            return;
        }
        match init {
            Initializer::Expr(e) => self.prescan_uninit_expr(e, scopes, out, has_goto, depth + 1),
            Initializer::List(items, _) => {
                for item in items {
                    self.prescan_uninit_init(&item.init, scopes, out, has_goto, depth + 1);
                }
            }
        }
    }

    fn prescan_uninit_stmt(
        &self,
        stmt: &Stmt,
        scopes: &mut ScopeStack<(u32, usize)>,
        out: &mut BTreeSet<(u32, usize)>,
        has_goto: &mut bool,
        depth: usize,
    ) {
        if depth > MAX_SEMA_DEPTH {
            return;
        }
        let next = depth + 1;
        match stmt {
            Stmt::Compound(items, _) => {
                scopes.push();
                let mut dead = false;
                for item in items {
                    match item {
                        BlockItem::Decl(d) => {
                            if !dead {
                                self.prescan_uninit_decl(d, scopes, out, has_goto, next);
                            } else {
                                let skip_scope = d.specs.storage.iter().any(|sc| {
                                    matches!(sc, StorageClass::Typedef | StorageClass::Extern)
                                });
                                if !skip_scope {
                                    for (idx, id_decl) in d.declarators.iter().enumerate() {
                                        if let Some(name) = &id_decl.declarator.name {
                                            scopes.define(name.clone(), (d.decl_id as u32, idx));
                                        }
                                    }
                                }
                            }
                        }
                        BlockItem::Stmt(s) => {
                            if dead {
                                if stmt_has_label_or_case(s) {
                                    dead = false;
                                } else {
                                    continue;
                                }
                            }
                            self.prescan_uninit_stmt(s, scopes, out, has_goto, next);
                            if self.stmt_ends_terminated(s) {
                                dead = true;
                            }
                        }
                        BlockItem::StaticAssert(_) | BlockItem::LocalLabels(..) => {}
                    }
                }
                scopes.pop();
            }
            Stmt::Decl(d) => self.prescan_uninit_decl(d, scopes, out, has_goto, next),
            Stmt::Expr(Some(e), _) | Stmt::Return(Some(e), _) => {
                self.prescan_uninit_expr(e, scopes, out, has_goto, next);
            }
            Stmt::If {
                cond,
                then_branch,
                else_branch,
                ..
            } => {
                self.prescan_uninit_expr(cond, scopes, out, has_goto, next);
                match self.eval_const_bool(cond) {
                    Some(true) => {
                        self.prescan_uninit_stmt(then_branch, scopes, out, has_goto, next);
                        if let Some(el) = else_branch
                            && stmt_has_label_or_case(el)
                        {
                            self.prescan_uninit_stmt(el, scopes, out, has_goto, next);
                        }
                    }
                    Some(false) => {
                        if stmt_has_label_or_case(then_branch) {
                            self.prescan_uninit_stmt(then_branch, scopes, out, has_goto, next);
                        }
                        if let Some(el) = else_branch {
                            self.prescan_uninit_stmt(el, scopes, out, has_goto, next);
                        }
                    }
                    None => {
                        self.prescan_uninit_stmt(then_branch, scopes, out, has_goto, next);
                        if let Some(el) = else_branch {
                            self.prescan_uninit_stmt(el, scopes, out, has_goto, next);
                        }
                    }
                }
            }
            Stmt::Switch { cond, body, .. } => {
                self.prescan_uninit_expr(cond, scopes, out, has_goto, next);
                self.prescan_uninit_stmt(body, scopes, out, has_goto, next);
            }
            Stmt::While { cond, body, .. } => {
                self.prescan_uninit_expr(cond, scopes, out, has_goto, next);
                if self.eval_const_bool(cond) != Some(false) || stmt_has_label_or_case(body) {
                    self.prescan_uninit_stmt(body, scopes, out, has_goto, next);
                }
            }
            Stmt::DoWhile { body, cond, .. } => {
                self.prescan_uninit_stmt(body, scopes, out, has_goto, next);
                self.prescan_uninit_expr(cond, scopes, out, has_goto, next);
            }
            Stmt::For {
                init,
                cond,
                step,
                body,
                ..
            } => {
                scopes.push();
                if let Some(fi) = init {
                    match &**fi {
                        ForInit::Decl(d) => {
                            self.prescan_uninit_decl(d, scopes, out, has_goto, next);
                        }
                        ForInit::Expr(e) => {
                            self.prescan_uninit_expr(e, scopes, out, has_goto, next);
                        }
                    }
                }
                if let Some(c) = cond {
                    self.prescan_uninit_expr(c, scopes, out, has_goto, next);
                }
                let cond_false = cond
                    .as_ref()
                    .is_some_and(|c| self.eval_const_bool(c) == Some(false));
                if !cond_false || stmt_has_label_or_case(body) {
                    if let Some(st) = step {
                        self.prescan_uninit_expr(st, scopes, out, has_goto, next);
                    }
                    self.prescan_uninit_stmt(body, scopes, out, has_goto, next);
                }
                scopes.pop();
            }
            Stmt::Label(_, _, inner, _) => {
                self.prescan_uninit_stmt(inner, scopes, out, has_goto, next);
            }
            Stmt::Goto(..) | Stmt::GotoExpr(..) => {
                *has_goto = true;
            }
            Stmt::Case { stmt: inner, .. } | Stmt::Default(inner, _) => {
                self.prescan_uninit_stmt(inner, scopes, out, has_goto, next);
            }
            Stmt::Asm(asm) => {
                if asm.is_goto {
                    *has_goto = true;
                }
                for op in &asm.outputs {
                    if op.constraint.trim_start().starts_with('=') {
                        let mut inner = &op.expr;
                        while let ExprKind::Paren(e) = &inner.kind {
                            inner = e;
                        }
                        if let ExprKind::Ident(name) = &inner.kind {
                            if let Some(&key) = scopes.lookup(name) {
                                out.insert(key);
                            }
                        }
                    }
                    self.prescan_uninit_expr(&op.expr, scopes, out, has_goto, next);
                }
                for op in &asm.inputs {
                    self.prescan_uninit_expr(&op.expr, scopes, out, has_goto, next);
                }
            }
            _ => {}
        }
    }

    fn prescan_uninit_expr(
        &self,
        expr: &Expr,
        scopes: &mut ScopeStack<(u32, usize)>,
        out: &mut BTreeSet<(u32, usize)>,
        has_goto: &mut bool,
        depth: usize,
    ) {
        if depth > MAX_SEMA_DEPTH {
            return;
        }
        let next = depth + 1;
        match &expr.kind {
            ExprKind::SizeofExpr(_)
            | ExprKind::SizeofType(_)
            | ExprKind::AlignofExpr(_)
            | ExprKind::AlignofType(_)
            | ExprKind::TypesCompatibleP(_, _) => {}
            ExprKind::Assign(AssignOp::Assign, lhs, rhs) => {
                let mut inner = lhs.as_ref();
                while let ExprKind::Paren(e) = &inner.kind {
                    inner = e;
                }
                if let ExprKind::Ident(name) = &inner.kind {
                    if let Some(&key) = scopes.lookup(name) {
                        out.insert(key);
                    }
                }
                self.prescan_uninit_expr(lhs, scopes, out, has_goto, next);
                self.prescan_uninit_expr(rhs, scopes, out, has_goto, next);
            }
            ExprKind::Assign(_, lhs, rhs)
            | ExprKind::Binary(_, lhs, rhs)
            | ExprKind::Comma(lhs, rhs)
            | ExprKind::Index(lhs, rhs) => {
                self.prescan_uninit_expr(lhs, scopes, out, has_goto, next);
                self.prescan_uninit_expr(rhs, scopes, out, has_goto, next);
            }
            ExprKind::Unary(UnaryOp::AddrOf, sub) => {
                let mut inner = sub.as_ref();
                while let ExprKind::Paren(e) | ExprKind::Member(e, _) = &inner.kind {
                    inner = e;
                }
                if let ExprKind::Ident(name) = &inner.kind {
                    if let Some(&key) = scopes.lookup(name) {
                        out.insert(key);
                    }
                }
                self.prescan_uninit_expr(sub, scopes, out, has_goto, next);
            }
            ExprKind::Unary(_, sub)
            | ExprKind::PostInc(sub)
            | ExprKind::PostDec(sub)
            | ExprKind::Paren(sub)
            | ExprKind::Cast(_, sub)
            | ExprKind::Member(sub, _)
            | ExprKind::PtrMember(sub, _)
            | ExprKind::VaArg(sub, _) => {
                self.prescan_uninit_expr(sub, scopes, out, has_goto, next);
            }
            ExprKind::Conditional {
                cond,
                then_expr,
                else_expr,
            } => {
                self.prescan_uninit_expr(cond, scopes, out, has_goto, next);
                if let Some(t) = then_expr {
                    self.prescan_uninit_expr(t, scopes, out, has_goto, next);
                }
                self.prescan_uninit_expr(else_expr, scopes, out, has_goto, next);
            }
            ExprKind::Call(callee, args) => {
                self.prescan_uninit_expr(callee, scopes, out, has_goto, next);
                for a in args {
                    self.prescan_uninit_expr(a, scopes, out, has_goto, next);
                }
            }
            ExprKind::Generic { assocs, .. } => {
                for assoc in assocs {
                    self.prescan_uninit_expr(&assoc.expr, scopes, out, has_goto, next);
                }
            }
            ExprKind::ChooseExpr(cond, a, b) => {
                self.prescan_uninit_expr(cond, scopes, out, has_goto, next);
                self.prescan_uninit_expr(a, scopes, out, has_goto, next);
                self.prescan_uninit_expr(b, scopes, out, has_goto, next);
            }
            ExprKind::CompoundLiteral(_, init) => {
                self.prescan_uninit_init(init, scopes, out, has_goto, next);
            }
            ExprKind::StmtExpr(items) => {
                scopes.push();
                for item in items {
                    match item {
                        BlockItem::Decl(d) => {
                            self.prescan_uninit_decl(d, scopes, out, has_goto, next);
                        }
                        BlockItem::Stmt(s) => {
                            self.prescan_uninit_stmt(s, scopes, out, has_goto, next);
                        }
                        BlockItem::StaticAssert(_) | BlockItem::LocalLabels(..) => {}
                    }
                }
                scopes.pop();
            }
            _ => {}
        }
    }

    fn can_reach_func_exit(&self, body: &Stmt) -> bool {
        struct CfgBuilder<'a, 'b> {
            sema: &'a Sema<'b>,
            adj: Vec<Vec<usize>>,
            labels: BTreeMap<String, usize>,
            block_scopes: BTreeMap<usize, BTreeMap<String, usize>>,
            local_scopes: Vec<BTreeMap<String, usize>>,
            all_labels: Vec<usize>,
        }
        impl CfgBuilder<'_, '_> {
            fn new_node(&mut self) -> usize {
                let id = self.adj.len();
                self.adj.push(Vec::new());
                id
            }

            fn edge(&mut self, from: usize, to: usize) {
                self.adj[from].push(to);
            }

            fn lookup_label(&self, name: &str) -> Option<usize> {
                for scope in self.local_scopes.iter().rev() {
                    if let Some(&id) = scope.get(name) {
                        return Some(id);
                    }
                }
                self.labels.get(name).copied()
            }

            fn collect_labels(&mut self, stmt: &Stmt, depth: usize) {
                if depth > MAX_SEMA_DEPTH {
                    return;
                }
                let next = depth + 1;
                match stmt {
                    Stmt::Label(name, _, inner, _) => {
                        if let Some(id) = self
                            .local_scopes
                            .iter()
                            .rev()
                            .find_map(|s| s.get(name).copied())
                        {
                            let _ = id;
                        } else if !self.labels.contains_key(name) {
                            let id = self.new_node();
                            self.labels.insert(name.clone(), id);
                            self.all_labels.push(id);
                        }
                        self.collect_labels(inner, next);
                    }
                    Stmt::Compound(items, _) => {
                        let mut scope = BTreeMap::new();
                        for item in items {
                            if let BlockItem::LocalLabels(names, _) = item {
                                for n in names {
                                    let id = self.new_node();
                                    self.all_labels.push(id);
                                    scope.insert(n.clone(), id);
                                }
                            }
                        }
                        let pushed = !scope.is_empty();
                        if pushed {
                            self.block_scopes
                                .insert(items.as_ptr() as usize, scope.clone());
                            self.local_scopes.push(scope);
                        }
                        for item in items {
                            if let BlockItem::Stmt(s) = item {
                                self.collect_labels(s, next);
                            }
                        }
                        if pushed {
                            self.local_scopes.pop();
                        }
                    }
                    Stmt::If {
                        then_branch,
                        else_branch,
                        ..
                    } => {
                        self.collect_labels(then_branch, next);
                        if let Some(el) = else_branch {
                            self.collect_labels(el, next);
                        }
                    }
                    Stmt::Switch { body, .. }
                    | Stmt::While { body, .. }
                    | Stmt::DoWhile { body, .. }
                    | Stmt::For { body, .. } => self.collect_labels(body, next),
                    Stmt::Case { stmt: inner, .. } | Stmt::Default(inner, _) => {
                        self.collect_labels(inner, next);
                    }
                    _ => {}
                }
            }

            fn build(
                &mut self,
                stmt: &Stmt,
                fall: usize,
                brk: Option<usize>,
                cont: Option<usize>,
                sw_cases: &mut Option<(Vec<usize>, bool)>,
                depth: usize,
            ) -> usize {
                let entry = self.new_node();
                if depth > MAX_SEMA_DEPTH {
                    self.edge(entry, fall);
                    return entry;
                }
                let next = depth + 1;
                match stmt {
                    Stmt::Return(..) => {}
                    Stmt::Expr(Some(e), _) if self.sema.call_is_noreturn(e) => {}
                    Stmt::Break(_) => {
                        if let Some(t) = brk {
                            self.edge(entry, t);
                        }
                    }
                    Stmt::Continue(_) => {
                        if let Some(t) = cont {
                            self.edge(entry, t);
                        }
                    }
                    Stmt::Goto(name, _) => {
                        if let Some(lid) = self.lookup_label(name) {
                            self.edge(entry, lid);
                        }
                    }
                    Stmt::GotoExpr(..) => {
                        let targets = self.all_labels.clone();
                        for lid in targets {
                            self.edge(entry, lid);
                        }
                    }
                    Stmt::Asm(asm) => {
                        self.edge(entry, fall);
                        if asm.is_goto {
                            for lbl in &asm.goto_labels {
                                if let Some(lid) = self.lookup_label(lbl) {
                                    self.edge(entry, lid);
                                }
                            }
                        }
                    }
                    Stmt::Label(name, _, inner, _) => {
                        let inner_entry = self.build(inner, fall, brk, cont, sw_cases, next);
                        if let Some(lid) = self.lookup_label(name) {
                            self.edge(entry, lid);
                            self.edge(lid, inner_entry);
                        } else {
                            self.edge(entry, inner_entry);
                        }
                    }
                    Stmt::Case { stmt: inner, .. } => {
                        let cnode = self.new_node();
                        if let Some((cases, _)) = sw_cases.as_mut() {
                            cases.push(cnode);
                        }
                        let inner_entry = self.build(inner, fall, brk, cont, sw_cases, next);
                        self.edge(entry, cnode);
                        self.edge(cnode, inner_entry);
                    }
                    Stmt::Default(inner, _) => {
                        let cnode = self.new_node();
                        if let Some((cases, has_def)) = sw_cases.as_mut() {
                            cases.push(cnode);
                            *has_def = true;
                        }
                        let inner_entry = self.build(inner, fall, brk, cont, sw_cases, next);
                        self.edge(entry, cnode);
                        self.edge(cnode, inner_entry);
                    }
                    Stmt::Compound(items, _) => {
                        let pushed = if let Some(scope) =
                            self.block_scopes.get(&(items.as_ptr() as usize)).cloned()
                        {
                            self.local_scopes.push(scope);
                            true
                        } else {
                            false
                        };
                        let mut cur = fall;
                        for item in items.iter().rev() {
                            if let BlockItem::Stmt(s) = item {
                                cur = self.build(s, cur, brk, cont, sw_cases, next);
                            }
                        }
                        if pushed {
                            self.local_scopes.pop();
                        }
                        self.edge(entry, cur);
                    }
                    Stmt::If {
                        cond,
                        then_branch,
                        else_branch,
                        ..
                    } => {
                        let cc = self.sema.eval_const_bool(cond);
                        let then_entry = self.build(then_branch, fall, brk, cont, sw_cases, next);
                        let else_entry = else_branch
                            .as_deref()
                            .map(|el| self.build(el, fall, brk, cont, sw_cases, next));
                        match cc {
                            Some(true) => self.edge(entry, then_entry),
                            Some(false) => self.edge(entry, else_entry.unwrap_or(fall)),
                            None => {
                                self.edge(entry, then_entry);
                                self.edge(entry, else_entry.unwrap_or(fall));
                            }
                        }
                    }
                    Stmt::While { cond, body, .. } => {
                        let cond_node = self.new_node();
                        let cc = self.sema.eval_const_bool(cond);
                        let body_entry = self.build(
                            body,
                            cond_node,
                            Some(fall),
                            Some(cond_node),
                            sw_cases,
                            next,
                        );
                        self.edge(entry, cond_node);
                        if cc != Some(true) {
                            self.edge(cond_node, fall);
                        }
                        if cc != Some(false) {
                            self.edge(cond_node, body_entry);
                        }
                    }
                    Stmt::DoWhile { body, cond, .. } => {
                        let cond_node = self.new_node();
                        let cc = self.sema.eval_const_bool(cond);
                        let body_entry = self.build(
                            body,
                            cond_node,
                            Some(fall),
                            Some(cond_node),
                            sw_cases,
                            next,
                        );
                        self.edge(entry, body_entry);
                        if cc != Some(true) {
                            self.edge(cond_node, fall);
                        }
                        if cc != Some(false) {
                            self.edge(cond_node, body_entry);
                        }
                    }
                    Stmt::For { cond, body, .. } => {
                        let cond_node = self.new_node();
                        let cc = cond.as_ref().and_then(|c| self.sema.eval_const_bool(c));
                        let body_entry = self.build(
                            body,
                            cond_node,
                            Some(fall),
                            Some(cond_node),
                            sw_cases,
                            next,
                        );
                        self.edge(entry, cond_node);
                        if cond.is_some() && cc != Some(true) {
                            self.edge(cond_node, fall);
                        }
                        if cc != Some(false) {
                            self.edge(cond_node, body_entry);
                        }
                    }
                    Stmt::Switch { body, .. } => {
                        let mut inner_cases = Some((Vec::new(), false));
                        let _body_entry =
                            self.build(body, fall, Some(fall), cont, &mut inner_cases, next);
                        if let Some((cases, has_def)) = inner_cases {
                            for cnode in cases {
                                self.edge(entry, cnode);
                            }
                            if !has_def {
                                self.edge(entry, fall);
                            }
                        }
                    }
                    _ => self.edge(entry, fall),
                }
                entry
            }
        }

        const EXIT: usize = 0;
        let mut cfg = CfgBuilder {
            sema: self,
            adj: vec![Vec::new()],
            labels: BTreeMap::new(),
            block_scopes: BTreeMap::new(),
            local_scopes: Vec::new(),
            all_labels: Vec::new(),
        };
        cfg.collect_labels(body, 0);
        let mut sw = None;
        let root = cfg.build(body, EXIT, None, None, &mut sw, 0);
        let mut visited = vec![false; cfg.adj.len()];
        let mut stack = vec![root];
        while let Some(u) = stack.pop() {
            if u == EXIT {
                return true;
            }
            if visited[u] {
                continue;
            }
            visited[u] = true;
            for &v in &cfg.adj[u] {
                if !visited[v] {
                    stack.push(v);
                }
            }
        }
        false
    }
}

fn stmt_has_label(stmt: &Stmt) -> bool {
    fn inner(stmt: &Stmt, depth: usize) -> bool {
        if depth > MAX_SEMA_DEPTH {
            return false;
        }
        let next = depth + 1;
        match stmt {
            Stmt::Label(..) => true,
            Stmt::Compound(items, _) => items.iter().any(|item| match item {
                BlockItem::Stmt(s) => inner(s, next),
                _ => false,
            }),
            Stmt::If {
                then_branch,
                else_branch,
                ..
            } => inner(then_branch, next) || else_branch.as_deref().is_some_and(|e| inner(e, next)),
            Stmt::Switch { body, .. }
            | Stmt::While { body, .. }
            | Stmt::DoWhile { body, .. }
            | Stmt::For { body, .. } => inner(body, next),
            Stmt::Case { stmt: s, .. } | Stmt::Default(s, _) => inner(s, next),
            _ => false,
        }
    }
    inner(stmt, 0)
}

fn switch_has_default(stmt: &Stmt) -> bool {
    match stmt {
        Stmt::Default(..) => true,
        Stmt::Case { stmt: inner, .. } | Stmt::Label(_, _, inner, _) => switch_has_default(inner),
        Stmt::Compound(items, _) => items.iter().any(|item| match item {
            BlockItem::Stmt(s) => switch_has_default(s),
            _ => false,
        }),
        Stmt::If {
            then_branch,
            else_branch,
            ..
        } => {
            switch_has_default(then_branch)
                || else_branch.as_deref().is_some_and(switch_has_default)
        }
        _ => false,
    }
}

fn stmt_has_break(stmt: &Stmt) -> bool {
    match stmt {
        Stmt::Break(_) => true,
        Stmt::Compound(items, _) => items.iter().any(|item| match item {
            BlockItem::Stmt(s) => stmt_has_break(s),
            _ => false,
        }),
        Stmt::If {
            then_branch,
            else_branch,
            ..
        } => stmt_has_break(then_branch) || else_branch.as_deref().is_some_and(stmt_has_break),
        Stmt::Label(_, _, inner, _) | Stmt::Case { stmt: inner, .. } | Stmt::Default(inner, _) => {
            stmt_has_break(inner)
        }
        // Inner loops/switches consume their own `break`.
        Stmt::While { .. } | Stmt::DoWhile { .. } | Stmt::For { .. } | Stmt::Switch { .. } => false,
        _ => false,
    }
}

fn stmt_has_continue(stmt: &Stmt) -> bool {
    match stmt {
        Stmt::Continue(_) => true,
        Stmt::Compound(items, _) => items.iter().any(|item| match item {
            BlockItem::Stmt(s) => stmt_has_continue(s),
            _ => false,
        }),
        Stmt::If {
            then_branch,
            else_branch,
            ..
        } => {
            stmt_has_continue(then_branch) || else_branch.as_deref().is_some_and(stmt_has_continue)
        }
        // `continue` escapes a `switch` to the enclosing loop.
        Stmt::Switch { body, .. } => stmt_has_continue(body),
        Stmt::Label(_, _, inner, _) | Stmt::Case { stmt: inner, .. } | Stmt::Default(inner, _) => {
            stmt_has_continue(inner)
        }
        // Inner loops consume their own `continue`.
        Stmt::While { .. } | Stmt::DoWhile { .. } | Stmt::For { .. } => false,
        _ => false,
    }
}

fn stmt_has_label_or_case(stmt: &Stmt) -> bool {
    fn inner(stmt: &Stmt, depth: usize) -> bool {
        if depth > MAX_SEMA_DEPTH {
            return false;
        }
        let next = depth + 1;
        match stmt {
            Stmt::Label(..) | Stmt::Case { .. } | Stmt::Default(..) => true,
            Stmt::Compound(items, _) => items.iter().any(|item| match item {
                BlockItem::Stmt(s) => inner(s, next),
                _ => false,
            }),
            Stmt::If {
                then_branch,
                else_branch,
                ..
            } => inner(then_branch, next) || else_branch.as_deref().is_some_and(|e| inner(e, next)),
            Stmt::Switch { body, .. }
            | Stmt::While { body, .. }
            | Stmt::DoWhile { body, .. }
            | Stmt::For { body, .. } => inner(body, next),
            _ => false,
        }
    }
    inner(stmt, 0)
}

fn stmt_has_case_or_reachable_label(
    stmt: &Stmt,
    reachable_labels: &BTreeSet<String>,
    has_addr_label: bool,
) -> bool {
    fn inner(
        stmt: &Stmt,
        reachable_labels: &BTreeSet<String>,
        has_addr_label: bool,
        depth: usize,
    ) -> bool {
        if depth > MAX_SEMA_DEPTH {
            return false;
        }
        let next = depth + 1;
        match stmt {
            Stmt::Case { .. } | Stmt::Default(..) => true,
            Stmt::Label(name, _, inner_stmt, _) => {
                has_addr_label
                    || reachable_labels.contains(name)
                    || inner(inner_stmt, reachable_labels, has_addr_label, next)
            }
            Stmt::Compound(items, _) => items.iter().any(|item| match item {
                BlockItem::Stmt(s) => inner(s, reachable_labels, has_addr_label, next),
                _ => false,
            }),
            Stmt::If {
                then_branch,
                else_branch,
                ..
            } => {
                inner(then_branch, reachable_labels, has_addr_label, next)
                    || else_branch
                        .as_deref()
                        .is_some_and(|e| inner(e, reachable_labels, has_addr_label, next))
            }
            Stmt::Switch { body, .. }
            | Stmt::While { body, .. }
            | Stmt::DoWhile { body, .. }
            | Stmt::For { body, .. } => inner(body, reachable_labels, has_addr_label, next),
            _ => false,
        }
    }
    inner(stmt, reachable_labels, has_addr_label, 0)
}

fn stmt_has_goto(stmt: &Stmt) -> bool {
    match stmt {
        Stmt::Goto(..) | Stmt::GotoExpr(..) => true,
        Stmt::Asm(asm) if asm.is_goto => true,
        Stmt::Compound(items, _) => items.iter().any(|item| match item {
            BlockItem::Stmt(s) => stmt_has_goto(s),
            _ => false,
        }),
        Stmt::If {
            then_branch,
            else_branch,
            ..
        } => stmt_has_goto(then_branch) || else_branch.as_deref().is_some_and(stmt_has_goto),
        Stmt::Switch { body, .. }
        | Stmt::While { body, .. }
        | Stmt::DoWhile { body, .. }
        | Stmt::For { body, .. } => stmt_has_goto(body),
        Stmt::Label(_, _, inner, _) | Stmt::Case { stmt: inner, .. } | Stmt::Default(inner, _) => {
            stmt_has_goto(inner)
        }
        _ => false,
    }
}
