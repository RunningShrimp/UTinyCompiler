//! C11/C23/GNU11 semantic analyzer and constant expression evaluator.
//!
//! Consumes a [`ParsedUnit`] and produces a [`CheckedUnit`] with flat side tables
//! indexed by monotonic AST IDs (`expr_types`, `decl_symbols`, `type_name_types`,
//! `record_ids`, `enum_ids`, `const_values`, `generic_selected`).
//!
//! Pure `TargetSpec`-driven, deterministic (`BTreeMap`/`BTreeSet` only), with
//! explicit imports, safe Rust only, and zero host-target conditional code.

mod const_eval;
mod decls;
mod exprs;
mod init_check;
mod stmts;

pub(crate) use const_eval::{classify_c_type, nan_tag_from_expr, parse_nan_payload_tag};
pub(crate) use exprs::canonical_c11_atomic_name;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use utiny_base::diagnostic::{Diagnostic, DiagnosticLimits, SourceSpan};
use utiny_base::diagnostic_bag::DiagnosticBag;
use utiny_frontend_kit::diag::{bind_error, type_error};
use utiny_frontend_kit::{DepthGuard, TargetSpec};

use crate::c_v2::span::{CSpan, FastScopeStack, FileTable};
use crate::c_v2::types::{CTypeArena, CTypeKind, EnumId, RecordId, TypeId};
use crate::c_v2::{
    Expr, ExternalDecl, MacroOriginEntry, ParsedUnit, TranslationUnit, attach_macro_origins,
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
    pub is_noinline: bool,
    pub is_always_inline: bool,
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
    pub source_text: Option<Arc<str>>,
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
    noinline: bool,
    always_inline: bool,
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
    cleanup_fn: Option<(String, CSpan)>,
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
    span: CSpan,
}

struct Sema<'a> {
    config: &'a CSemaConfig,
    files: &'a FileTable,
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
    sym_scopes: FastScopeStack<SymbolId>,
    tag_scopes: FastScopeStack<TagId>,
    pragma_vis_stack: Vec<Visibility>,
    pack_stack: Vec<(Option<String>, Option<u32>)>,
    pack_current: Option<u32>,
    pack_cursor: usize,
    pending_tentative: Vec<TentativeEntry>,
    tentative_spans: BTreeMap<SymbolId, CSpan>,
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
    current_fn_ret_span: Option<CSpan>,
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
    let file_symbols = sema.sym_scopes.to_root_btree();
    let file_tags = sema.tag_scopes.to_root_btree();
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
        let mut sym_scopes = FastScopeStack::new();
        sym_scopes.push();
        let mut tag_scopes = FastScopeStack::new();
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
            is_noinline: false,
            is_always_inline: false,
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
        let mut builtin_typedefs = Vec::new();
        if config.target.pointer_width == 8 {
            builtin_typedefs.extend([
                ("__int128_t", CTypeArena::INT128),
                ("__uint128_t", CTypeArena::UINT128),
            ]);
        }
        if config.target.arch == "aarch64" {
            for name in [
                "__Float32x4_t",
                "__Float64x2_t",
                "__SVFloat32_t",
                "__SVFloat64_t",
                "__SVBool_t",
            ] {
                builtin_typedefs.push((name, types.opaque_builtin(name)));
            }
        }
        for (name, ty) in builtin_typedefs {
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
                is_noinline: false,
                is_always_inline: false,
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
        // Ensure `types` stays untouched until needed.
        let _ = &mut types;

        Self {
            config,
            files: &tu.files,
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

    #[inline]
    fn to_source_span(&self, span: CSpan) -> SourceSpan {
        self.files.to_source_span(span)
    }

    fn emit_type_error(&mut self, msg: impl Into<String>, span: CSpan, help: &str) {
        let ssp = self.to_source_span(span);
        self.diags
            .push_boxed(type_error("E-C-TYPE", msg, ssp, help));
    }

    fn reject_opaque_builtin(&mut self, ty: TypeId, context: &str, span: &CSpan) -> bool {
        if let Some(name) = self.types.opaque_builtin_name(ty).map(str::to_owned) {
            self.emit_type_error(
                format!("{context} uses unsupported opaque builtin type `{name}`"),
                *span,
                "use AArch64 NEON/SVE builtin types only in typedefs or unused prototypes",
            );
            return true;
        }
        false
    }

    fn emit_sema_error(&mut self, msg: impl Into<String>, span: CSpan, help: &str) {
        let ssp = self.to_source_span(span);
        self.diags
            .push_boxed(bind_error("E-C-SEMA", msg, ssp, help));
    }

    fn emit_warning(&mut self, code: &str, msg: impl Into<String>, span: CSpan, help: &str) {
        let ssp = self.to_source_span(span);
        self.diags.push_boxed(Diagnostic::warning_with_span(
            code,
            "type_check",
            msg,
            ssp,
            help,
        ));
    }

    fn emit_type_error_src(&mut self, msg: impl Into<String>, span: SourceSpan, help: &str) {
        self.diags
            .push_boxed(type_error("E-C-TYPE", msg, span, help));
    }

    fn emit_warning_src(
        &mut self,
        code: &str,
        msg: impl Into<String>,
        span: SourceSpan,
        help: &str,
    ) {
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

    fn enter_depth(&mut self, span: &CSpan) -> bool {
        if !self.depth.enter() {
            let ssp = self.to_source_span(*span);
            self.diags.push_boxed(bind_error(
                "E-C-DEPTH-01",
                format!("semantic nesting depth exceeded maximum ({MAX_SEMA_DEPTH})"),
                ssp,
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
}
