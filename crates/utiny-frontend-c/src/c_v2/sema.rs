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
    RecordItem, StaticAssert, Stmt, StorageClass, TranslationUnit, TypeName, TypeQualifiers,
    TypeSpec, TypeofArg, UnaryOp, attach_macro_origins,
};
use crate::preproc::{CStandard, PackAction, PragmaPackEvent, VisibilityKind};

const MAX_SEMA_DEPTH: usize = 256;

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
        }
    }
}

/// Output produced by [`check_parsed`].
#[derive(Debug, Clone)]
pub struct CheckedUnit {
    pub types: CTypeArena,
    pub symbols: Vec<SymbolInfo>,
    pub expr_types: Vec<TypeId>,
    pub decl_symbols: Vec<Option<SymbolId>>,
    pub type_name_types: Vec<TypeId>,
    pub record_ids: Vec<Option<RecordId>>,
    pub enum_ids: Vec<Option<EnumId>>,
    pub const_values: BTreeMap<u32, ConstVal>,
    pub generic_selected: BTreeMap<u32, usize>,
    pub diagnostics: DiagnosticBag,
}

impl CheckedUnit {
    /// Looks up the first file-scope symbol with `name` (falling back to any matching symbol).
    pub fn lookup_symbol(&self, name: &str) -> Option<&SymbolInfo> {
        self.symbols
            .iter()
            .find(|s| s.is_file_scope && s.name == name)
            .or_else(|| self.symbols.iter().find(|s| s.name == name))
    }

    pub fn expr_type(&self, expr_id: usize) -> TypeId {
        self.expr_types
            .get(expr_id)
            .copied()
            .unwrap_or(CTypeArena::ERROR)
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TagId {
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
    decl_symbols: Vec<Option<SymbolId>>,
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
    current_ret_type: Option<TypeId>,
    current_fn_is_main: bool,
    current_fn_params: Vec<SymbolId>,
    current_fn_locals: Vec<SymbolId>,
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
    CheckedUnit {
        types: sema.types,
        symbols: sema.symbols,
        expr_types: sema.expr_types,
        decl_symbols: sema.decl_symbols,
        type_name_types: sema.type_name_types,
        record_ids: sema.record_ids,
        enum_ids: sema.enum_ids,
        const_values: sema.const_values,
        generic_selected: sema.generic_selected,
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
        // Ensure `types` stays untouched until needed.
        let _ = &mut types;

        Self {
            config,
            record_pp_indices: &tu.record_pp_indices,
            types,
            symbols,
            expr_types: vec![CTypeArena::ERROR; tu.expr_count],
            decl_symbols: vec![None; tu.decl_count],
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
            current_ret_type: None,
            current_fn_is_main: false,
            current_fn_params: Vec::new(),
            current_fn_locals: Vec::new(),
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
            self.emit_sema_error(
                format!("semantic nesting depth exceeded maximum ({MAX_SEMA_DEPTH})"),
                span.clone(),
                "simplify deeply nested types or expressions",
            );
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
                self.emit_type_error(
                    "`restrict` requires a pointer type",
                    span.clone(),
                    "remove `restrict` or declare a pointer type",
                );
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
                self.emit_type_error(
                    "`_Atomic` cannot qualify an array or function type",
                    span.clone(),
                    "apply `_Atomic` to a scalar, struct, union, or pointer type",
                );
            } else if !matches!(kind, CTypeKind::Error) {
                let mut ct = self.types.get(ty).clone();
                ct.is_atomic = true;
                ty = self.types.intern(ct);
            }
        }
        ty
    }

    fn resolve_decl_specs(&mut self, specs: &DeclSpecs, allow_auto_type: bool) -> (TypeId, bool) {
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
                        TypeofArg::Expr(e) => self.check_expr_raw(e),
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
            return base;
        };
        // `derived` is ordered inside-out (first applies directly to identifier).
        // Apply from outermost to innermost to construct the C type.
        let mut ty = base;
        for step in d.derived.iter().rev() {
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
                    ty = self.resolve_func_type(ty, plist);
                }
                DerivedDecl::IdentList(names) => {
                    let params = vec![CTypeArena::INT; names.len()];
                    ty = self.types.func_type(ty, params, false);
                }
            }
        }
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

    fn resolve_func_type(&mut self, ret: TypeId, plist: &ParamList) -> TypeId {
        if plist.params.is_empty() {
            return self.types.func_type(ret, Vec::new(), plist.variadic);
        }
        // `(void)` denotes zero parameters in C.
        if plist.params.len() == 1
            && plist.params[0].declarator.is_none()
            && plist.params[0].specs.type_specs == [TypeSpec::Void]
        {
            return self.types.func_type(ret, Vec::new(), false);
        }
        let mut param_tys = Vec::with_capacity(plist.params.len());
        for p in &plist.params {
            let (pbase, _) = self.resolve_decl_specs(&p.specs, false);
            let pty = self.resolve_declarator_type(pbase, p.declarator.as_ref(), true);
            param_tys.push(pty);
        }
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
                self.emit_type_error(
                    "empty struct/union is not permitted in strict ISO C",
                    rec.span.clone(),
                    "add at least one member or compile in GNU mode",
                );
            }

            self.types.set_record_body_with_pack(
                rid,
                field_inputs,
                attr_info.packed,
                attr_info.min_align,
                attr_info.transparent_union,
                pack_align,
            );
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
            // Anonymous struct/union member or pure tag declaration inside record.
            if matches!(self.types.get(base_ty).kind, CTypeKind::Record(_)) {
                out.push(FieldLayoutInput {
                    name: None,
                    ty: base_ty,
                    bit_width: None,
                    min_align: spec_attrs.min_align,
                });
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
            });
        }
    }

    fn check_enum_def(&mut self, en: &EnumDef) -> EnumId {
        let is_def = en.variants.is_some();
        let eid = if let Some(tag) = &en.tag {
            let existing = if is_def {
                self.tag_scopes.lookup_in_current(tag).copied()
            } else {
                self.tag_scopes.lookup(tag).copied()
            };
            match existing {
                Some(TagId::Enum(existing_eid)) => existing_eid,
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
            let attr_info = self.parse_attrs(&en.attrs);
            let mut next_val: i128 = 0;
            let mut min_v: i128 = 0;
            let mut max_v: i128 = 0;
            let mut first = true;
            let mut entries: Vec<(String, i128, SourceSpan)> = Vec::with_capacity(variants.len());
            let mut map = BTreeMap::new();

            for v in variants {
                let val = if let Some(expr) = &v.value {
                    match self.eval_const_expr(expr) {
                        Some(cv) => cv.as_i128().unwrap_or(next_val),
                        None => {
                            self.emit_sema_error(
                                format!(
                                    "enumerator value for `{}` is not an integer constant",
                                    v.name
                                ),
                                expr.span.clone(),
                                "use an integer constant expression",
                            );
                            next_val
                        }
                    }
                } else {
                    next_val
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
                entries.push((v.name.clone(), val, v.span.clone()));
                next_val = val.saturating_add(1);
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

            // Define enumerator constants in the ordinary namespace.
            // ISO C11 §6.7.2.2p3: enumerators whose value fits in `int` retain type `int`
            // even when the enum itself is `__attribute__((packed))`.
            for (name, val, span) in entries {
                let const_ty = if let Some(u) = explicit_underlying {
                    u
                } else if val >= i128::from(i32::MIN) && val <= i128::from(i32::MAX) {
                    CTypeArena::INT
                } else {
                    self.pick_default_enum_type(val, val)
                };
                let sym_id = self.alloc_symbol(SymbolInfo {
                    id: SymbolId(0),
                    name: name.clone(),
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
                    span,
                });
                self.sym_scopes.define(name, sym_id);
            }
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
        for id_decl in &decl.declarators {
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
            if first_sym.is_none() {
                first_sym = sym_id;
            }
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
                let (completed, ok) =
                    self.check_initializer(ty, init, &id_decl.declarator.span, &name);
                ty = completed;
                if !ok {
                    init_failed = true;
                }
            }
        }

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

        let sym_id = self.define_or_merge_symbol(SymbolInfo {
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
            const_val: None,
            referenced: false,
            span: id_decl.declarator.span.clone(),
        });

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
        if !is_file_scope && kind == SymbolKind::Var && self.in_function {
            self.current_fn_locals.push(sym_id);
        }

        Some(sym_id)
    }

    fn define_or_merge_symbol(&mut self, incoming: SymbolInfo) -> SymbolId {
        let name = incoming.name.clone();
        let existing_id = if incoming.is_file_scope {
            self.sym_scopes.lookup_in_current(&name).copied()
        } else if incoming.storage == SymbolStorage::Extern {
            self.sym_scopes.root().and_then(|r| r.get(&name).copied())
        } else {
            None
        };

        if let Some(eid) = existing_id {
            let ex = self.symbols[eid.0 as usize].clone();
            // Allow matching typedef redeclarations (C11 §6.7p3).
            if ex.kind == SymbolKind::Typedef && incoming.kind == SymbolKind::Typedef {
                return eid;
            }
            if ex.kind == incoming.kind
                && matches!(ex.kind, SymbolKind::Var | SymbolKind::Func)
                && incoming.is_file_scope
            {
                let merged_ty = self.merge_types(ex.ty, incoming.ty, &incoming.span, &name);
                let sym = &mut self.symbols[eid.0 as usize];
                sym.ty = merged_ty;
                // ISO C11 §6.2.2p4: retain `static` if prior declaration had internal linkage.
                if ex.storage != SymbolStorage::Static && incoming.storage == SymbolStorage::Static
                {
                    sym.storage = SymbolStorage::Static;
                }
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
        self.sym_scopes.define(name, id);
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
                    b
                }
            }
        }
    }

    fn check_initializer(
        &mut self,
        target_ty: TypeId,
        init: &Initializer,
        span: &SourceSpan,
        _name: &str,
    ) -> (TypeId, bool) {
        match init {
            Initializer::Expr(expr) => {
                if let (CTypeKind::Array { elem, len: None }, ExprKind::Str(parts)) =
                    (self.types.get(target_ty).kind.clone(), &expr.kind)
                {
                    let total_bytes: u64 = parts.iter().map(|s| s.bytes.len() as u64).sum();
                    let ty = self.types.array_of(elem, Some(total_bytes + 1));
                    let _ = self.check_expr_raw(expr);
                    return (ty, true);
                }
                let rhs_ty = self.check_expr_decayed(expr);
                let ok = self.check_assignable(target_ty, rhs_ty, expr, span);
                (target_ty, ok)
            }
            Initializer::List(items, _) => {
                let mut max_idx = 0u64;
                let mut cur_idx = 0u64;
                for item in items {
                    if let Some(crate::c_v2::Designator::Index(idx_e, _)) = item.designators.first()
                    {
                        if let Some(v) = self.eval_const_expr(idx_e).and_then(|v| v.as_u64()) {
                            cur_idx = v;
                        }
                    }
                    let elem_ty = match self.types.get(target_ty).kind.clone() {
                        CTypeKind::Array { elem, .. } => elem,
                        _ => CTypeArena::INT,
                    };
                    match &item.init {
                        Initializer::Expr(e) => {
                            let _ = self.check_expr_decayed(e);
                        }
                        Initializer::List(..) => {
                            let _ = self.check_initializer(elem_ty, &item.init, &item.span, "");
                        }
                    }
                    cur_idx += 1;
                    max_idx = max_idx.max(cur_idx);
                }
                if let CTypeKind::Array { elem, len: None } = self.types.get(target_ty).kind.clone()
                {
                    (self.types.array_of(elem, Some(max_idx.max(1))), true)
                } else {
                    (target_ty, true)
                }
            }
        }
    }

    fn is_null_ptr_const(&mut self, expr: &Expr) -> bool {
        match &expr.kind {
            ExprKind::Nullptr => true,
            ExprKind::Int(i) => i.value == 0,
            ExprKind::Paren(inner) => self.is_null_ptr_const(inner),
            ExprKind::Cast(tn, inner) => {
                let raw_t = self.resolve_type_name(tn);
                let t = self.types.unqual(raw_t);
                matches!(self.types.get(t).kind, CTypeKind::Ptr(p) if matches!(self.types.get(p).kind, CTypeKind::Void))
                    && self.is_null_ptr_const(inner)
            }
            _ => false,
        }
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
        match (&lk, &rk) {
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
            _ => true,
        }
    }

    // ========================================================================
    // Function definitions & statements
    // ========================================================================

    fn check_func_def(&mut self, fdef: &FuncDef) {
        let (base_ret, _) = self.resolve_decl_specs(&fdef.specs, false);
        let func_ty = self.resolve_declarator_type(base_ret, Some(&fdef.declarator), false);
        let mut attrs = AttrInfo::default();
        Self::merge_attr_info(&mut attrs, self.parse_attrs(&fdef.specs.attrs));
        Self::merge_attr_info(&mut attrs, self.parse_attrs(&fdef.declarator.attrs));
        let name = fdef
            .declarator
            .name
            .clone()
            .unwrap_or_else(|| "<anon>".to_owned());
        let (storage, is_tls) = Self::extract_storage(&fdef.specs, true);
        let visibility = attrs
            .visibility
            .unwrap_or_else(|| self.current_visibility());

        let sym_id = self.define_or_merge_symbol(SymbolInfo {
            id: SymbolId(0),
            name: name.clone(),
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
        if let Some(slot) = self.decl_symbols.get_mut(fdef.decl_id) {
            *slot = Some(sym_id);
        }

        let ret_ty = match self.types.get(func_ty).kind.clone() {
            CTypeKind::Func { ret, .. } => ret,
            _ => CTypeArena::INT,
        };

        let prev_ret = self.current_ret_type.replace(ret_ty);
        let prev_main = self.current_fn_is_main;
        let prev_params = std::mem::take(&mut self.current_fn_params);
        let prev_locals = std::mem::take(&mut self.current_fn_locals);
        let prev_in_fn = self.in_function;
        self.current_fn_is_main = name == "main";
        self.in_function = true;

        self.sym_scopes.push();
        self.tag_scopes.push();

        // Bind ANSI parameters (if present).
        if let Some(DerivedDecl::Func(plist)) = fdef
            .declarator
            .derived
            .iter()
            .find(|d| matches!(d, DerivedDecl::Func(_)))
        {
            for p in &plist.params {
                let (pb, _) = self.resolve_decl_specs(&p.specs, false);
                let pty = self.resolve_declarator_type(pb, p.declarator.as_ref(), true);
                let mut pattrs = AttrInfo::default();
                Self::merge_attr_info(&mut pattrs, self.parse_attrs(&p.specs.attrs));
                Self::merge_attr_info(&mut pattrs, self.parse_attrs(&p.attrs));
                if let Some(d) = &p.declarator {
                    Self::merge_attr_info(&mut pattrs, self.parse_attrs(&d.attrs));
                    if let Some(pname) = &d.name {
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
                            is_unused: pattrs.unused,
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
                            span: d.span.clone(),
                        });
                        self.sym_scopes.define(pname.clone(), pid);
                        self.current_fn_params.push(pid);
                    }
                }
            }
        }
        // Bind K&R parameter declarations if any.
        for kr in &fdef.kr_decls {
            self.check_declaration(kr, false);
        }

        let errs_before = self.diags.error_count();
        self.check_stmt(&fdef.body, false);
        let errs_after = self.diags.error_count();

        if errs_after == errs_before {
            self.emit_unused_warnings();
        }

        self.tag_scopes.pop();
        self.sym_scopes.pop();

        self.current_ret_type = prev_ret;
        self.current_fn_is_main = prev_main;
        self.current_fn_params = prev_params;
        self.current_fn_locals = prev_locals;
        self.in_function = prev_in_fn;
    }

    fn emit_unused_warnings(&mut self) {
        if !self.current_fn_is_main {
            let params = self.current_fn_params.clone();
            for pid in params {
                let sym = &self.symbols[pid.0 as usize];
                if !sym.referenced && !sym.is_unused && !sym.name.starts_with('_') {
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
            if !sym.referenced
                && !sym.is_unused
                && sym.cleanup_fn.is_none()
                && !sym.name.starts_with('_')
            {
                let msg = format!("unused local variable `{}`", sym.name);
                let span = sym.span.clone();
                self.emit_warning(
                    "W-UNUSED-LOCAL",
                    msg,
                    span,
                    "remove the variable, prefix with `_`, or mark with `[[maybe_unused]]`",
                );
            }
        }
    }

    fn check_stmt(&mut self, stmt: &Stmt, open_scope: bool) {
        match stmt {
            Stmt::Compound(items, span) => {
                if !self.enter_depth(span) {
                    return;
                }
                if open_scope {
                    self.sym_scopes.push();
                    self.tag_scopes.push();
                }
                for item in items {
                    match item {
                        BlockItem::Decl(d) => self.check_declaration(d, false),
                        BlockItem::StaticAssert(sa) => self.check_static_assert(sa),
                        BlockItem::Stmt(s) => self.check_stmt(s, true),
                    }
                }
                if open_scope {
                    self.tag_scopes.pop();
                    self.sym_scopes.pop();
                }
                self.leave_depth();
            }
            Stmt::Decl(d) => self.check_declaration(d, false),
            Stmt::Expr(opt, _) => {
                if let Some(e) = opt {
                    let _ = self.check_expr_raw(e);
                }
            }
            Stmt::If {
                cond,
                then_branch,
                else_branch,
                ..
            } => {
                let _ = self.check_expr_decayed(cond);
                self.check_stmt(then_branch, true);
                if let Some(el) = else_branch {
                    self.check_stmt(el, true);
                }
            }
            Stmt::Switch { cond, body, .. } => {
                let _ = self.check_expr_decayed(cond);
                self.check_stmt(body, true);
            }
            Stmt::While { cond, body, .. } => {
                let _ = self.check_expr_decayed(cond);
                self.check_stmt(body, true);
            }
            Stmt::DoWhile { body, cond, .. } => {
                self.check_stmt(body, true);
                let _ = self.check_expr_decayed(cond);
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
                if let Some(c) = cond {
                    let _ = self.check_expr_decayed(c);
                }
                if let Some(s) = step {
                    let _ = self.check_expr_raw(s);
                }
                self.check_stmt(body, true);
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
                            if !matches!(self.types.get(et).kind, CTypeKind::Error) {
                                self.emit_type_error(
                                    "void function must not return a value",
                                    span.clone(),
                                    "use bare `return;` instead",
                                );
                            }
                        } else {
                            let _ = self.check_assignable(ret_ty, et, e, &e.span);
                        }
                    }
                }
            }
            Stmt::GotoExpr(e, _) => {
                let _ = self.check_expr_decayed(e);
            }
            Stmt::Label(_, _, inner, _) => self.check_stmt(inner, true),
            Stmt::Case {
                low, high, stmt, ..
            } => {
                let _ = self.eval_const_expr(low);
                if let Some(h) = high {
                    let _ = self.eval_const_expr(h);
                }
                self.check_stmt(stmt, true);
            }
            Stmt::Default(inner, _) => self.check_stmt(inner, true),
            Stmt::Asm(asm) => self.check_asm_stmt(asm),
            Stmt::Goto(..) | Stmt::Continue(_) | Stmt::Break(_) | Stmt::Error(_) => {}
        }
    }

    fn check_asm_stmt(&mut self, asm: &AsmStmt) {
        for op in &asm.outputs {
            let _ = self.check_expr_raw(&op.expr);
        }
        for op in &asm.inputs {
            let _ = self.check_expr_raw(&op.expr);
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
            ExprKind::Ident(name) => self.resolve_ident_expr(name, &expr.span),
            ExprKind::Int(lit) => {
                if lit.unsigned {
                    if lit.long_count >= 2 {
                        CTypeArena::ULLONG
                    } else if lit.long_count == 1 {
                        CTypeArena::ULONG
                    } else {
                        CTypeArena::UINT
                    }
                } else if lit.long_count >= 2 {
                    CTypeArena::LLONG
                } else if lit.long_count == 1 {
                    CTypeArena::LONG
                } else if lit.value <= i32::MAX as u128 {
                    CTypeArena::INT
                } else if lit.value <= u32::MAX as u128 {
                    CTypeArena::UINT
                } else if lit.value <= i64::MAX as u128 {
                    CTypeArena::LLONG
                } else {
                    CTypeArena::ULLONG
                }
            }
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
                let len: u64 = parts.iter().map(|s| s.bytes.len() as u64).sum::<u64>() + 1;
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
                let lt = match then_expr {
                    Some(t) => self.check_expr_decayed(t),
                    None => self.expr_type_or_check(cond),
                };
                let rt = self.check_expr_decayed(else_expr);
                self.merge_cond_types(lt, rt)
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
                let bt = self.check_expr_decayed(base);
                let it = self.check_expr_decayed(idx);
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
                if let CTypeKind::Ptr(pointee) = self.types.get(bt).kind {
                    self.check_member_access(pointee, field, &expr.span)
                } else {
                    CTypeArena::ERROR
                }
            }
            ExprKind::SizeofExpr(inner) => {
                let _ = self.check_expr_raw(inner);
                if let Some(v) = self.eval_const_expr(expr) {
                    self.const_values.insert(expr.expr_id as u32, v);
                }
                self.size_t_type()
            }
            ExprKind::SizeofType(tn) => {
                let _ = self.resolve_type_name(tn);
                if let Some(v) = self.eval_const_expr(expr) {
                    self.const_values.insert(expr.expr_id as u32, v);
                }
                self.size_t_type()
            }
            ExprKind::AlignofExpr(inner) => {
                let _ = self.check_expr_raw(inner);
                if let Some(v) = self.eval_const_expr(expr) {
                    self.const_values.insert(expr.expr_id as u32, v);
                }
                self.size_t_type()
            }
            ExprKind::AlignofType(tn) => {
                let _ = self.resolve_type_name(tn);
                if let Some(v) = self.eval_const_expr(expr) {
                    self.const_values.insert(expr.expr_id as u32, v);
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
                let mut last_ty = CTypeArena::VOID;
                for item in items {
                    match item {
                        BlockItem::Decl(d) => self.check_declaration(d, false),
                        BlockItem::StaticAssert(sa) => self.check_static_assert(sa),
                        BlockItem::Stmt(s) => {
                            if let Stmt::Expr(Some(e), _) = s {
                                last_ty = self.check_expr_raw(e);
                            } else {
                                self.check_stmt(s, true);
                                last_ty = CTypeArena::VOID;
                            }
                        }
                    }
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
                let _ = self.resolve_type_name(tn);
                for st in steps {
                    if let OffsetofStep::Index(ie) = st {
                        let _ = self.check_expr_raw(ie);
                    }
                }
                if let Some(v) = self.eval_const_expr(expr) {
                    self.const_values.insert(expr.expr_id as u32, v);
                }
                self.size_t_type()
            }
            ExprKind::TypesCompatibleP(t1, t2) => {
                let raw_a = self.resolve_type_name(t1);
                let raw_b = self.resolve_type_name(t2);
                let a = self.types.unqual(raw_a);
                let b = self.types.unqual(raw_b);
                let res = i128::from(self.types.types_compatible(a, b));
                self.const_values
                    .insert(expr.expr_id as u32, ConstVal::Int(res));
                CTypeArena::INT
            }
            ExprKind::ChooseExpr(cond, a, b) => {
                let cv = self.eval_const_expr(cond);
                if cv.is_some_and(|v| v.is_nonzero()) {
                    self.check_expr_decayed(a)
                } else {
                    self.check_expr_decayed(b)
                }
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

    fn expr_type_or_check(&mut self, expr: &Expr) -> TypeId {
        self.expr_types
            .get(expr.expr_id)
            .copied()
            .filter(|&t| t != CTypeArena::ERROR)
            .unwrap_or_else(|| self.check_expr_decayed(expr))
    }

    fn resolve_ident_expr(&mut self, name: &str, span: &SourceSpan) -> TypeId {
        if self.in_function && matches!(name, "__func__" | "__FUNCTION__" | "__PRETTY_FUNCTION__") {
            let cc = self.types.qualify(CTypeArena::CHAR, true, false, false);
            return self.types.ptr_to(cc);
        }
        if let Some(&sym_id) = self.sym_scopes.lookup(name) {
            self.symbols[sym_id.0 as usize].referenced = true;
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
        let help = if suffix.is_empty() {
            "declare the identifier before referencing it".to_owned()
        } else {
            suffix
        };
        self.diags
            .push_boxed(bind_error("E-C-UNDEF", msg, span.clone(), help));
        CTypeArena::ERROR
    }

    fn check_modifiable(&mut self, ty: TypeId, span: &SourceSpan) {
        if matches!(self.types.get(ty).kind, CTypeKind::Error) {
            return;
        }
        if self.types.get(ty).is_const {
            self.emit_type_error(
                "cannot assign to const-qualified object",
                span.clone(),
                "remove `const` or assign to a non-const object",
            );
        }
    }

    fn check_unary(&mut self, op: UnaryOp, operand: &Expr, span: &SourceSpan) -> TypeId {
        match op {
            UnaryOp::PreInc | UnaryOp::PreDec => {
                let ty = self.check_expr_raw(operand);
                self.check_modifiable(ty, &operand.span);
                self.types.unqual(ty)
            }
            UnaryOp::AddrOf => {
                let ty = self.check_expr_raw(operand);
                if matches!(self.types.get(ty).kind, CTypeKind::Error) {
                    CTypeArena::ERROR
                } else {
                    self.types.ptr_to(ty)
                }
            }
            UnaryOp::Deref => {
                let ty = self.check_expr_decayed(operand);
                match self.types.get(ty).kind {
                    CTypeKind::Ptr(pointee) => pointee,
                    CTypeKind::Error => CTypeArena::ERROR,
                    _ => {
                        self.emit_type_error(
                            "indirection requires pointer operand",
                            span.clone(),
                            "dereference a pointer expression",
                        );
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
        let rt = self.check_expr_decayed(rhs);
        if matches!(self.types.get(lt).kind, CTypeKind::Error)
            || matches!(self.types.get(rt).kind, CTypeKind::Error)
        {
            return CTypeArena::ERROR;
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
                if self.types.is_ptr(lt) {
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
        let lt = self.check_expr_raw(lhs);
        let rt = self.check_expr_decayed(rhs);
        if matches!(self.types.get(lt).kind, CTypeKind::Error) {
            return CTypeArena::ERROR;
        }
        self.check_modifiable(lt, &lhs.span);
        if op == AssignOp::Assign {
            let _ = self.check_assignable(lt, rt, rhs, span);
        }
        self.types.unqual(lt)
    }

    fn merge_cond_types(&mut self, lt: TypeId, rt: TypeId) -> TypeId {
        if matches!(self.types.get(lt).kind, CTypeKind::Error) {
            return rt;
        }
        if matches!(self.types.get(rt).kind, CTypeKind::Error) {
            return lt;
        }
        if self.types.is_arithmetic(lt) && self.types.is_arithmetic(rt) {
            self.types.usual_arith(lt, rt)
        } else if self.types.is_ptr(lt) {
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
            | "__builtin_parityll" => {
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
                self.emit_type_error(
                    format!("record has no member named `{field}`"),
                    span.clone(),
                    "check the field name on the struct/union definition",
                );
            }
            return CTypeArena::ERROR;
        }
        self.emit_type_error(
            format!("member access `.{field}` requires a struct or union"),
            span.clone(),
            "use a record expression or `->` on a pointer to record",
        );
        CTypeArena::ERROR
    }

    fn check_generic(
        &mut self,
        expr_id: usize,
        controlling: &Expr,
        assocs: &[crate::c_v2::GenericAssoc],
        span: &SourceSpan,
    ) -> TypeId {
        let ctrl_raw = self.check_expr_decayed(controlling);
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
            self.check_expr_decayed(&assocs[idx].expr)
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

    fn eval_const_expr(&mut self, expr: &Expr) -> Option<ConstVal> {
        if !self.enter_depth(&expr.span) {
            return None;
        }
        let res = self.eval_const_inner(expr);
        self.leave_depth();
        if let Some(val) = res {
            self.const_values.insert(expr.expr_id as u32, val);
        }
        res
    }

    fn eval_const_inner(&mut self, expr: &Expr) -> Option<ConstVal> {
        match &expr.kind {
            ExprKind::Int(lit) => {
                if lit.unsigned {
                    Some(ConstVal::UInt(lit.value))
                } else {
                    Some(ConstVal::Int(lit.value as i128))
                }
            }
            ExprKind::Char(ch) => Some(ConstVal::Int(i128::from(ch.value as i32))),
            ExprKind::Bool(b) => Some(ConstVal::Int(i128::from(*b))),
            ExprKind::Nullptr => Some(ConstVal::Int(0)),
            ExprKind::Float(f) => Some(ConstVal::Float(f.value)),
            ExprKind::Paren(inner) => self.eval_const_expr(inner),
            ExprKind::Ident(name) => {
                let sym_id = self.sym_scopes.lookup(name).copied()?;
                let sym = &self.symbols[sym_id.0 as usize];
                if sym.kind == SymbolKind::EnumConst {
                    sym.const_val.map(ConstVal::Int)
                } else {
                    None
                }
            }
            ExprKind::Unary(op, inner) => {
                let v = self.eval_const_expr(inner)?;
                match op {
                    UnaryOp::Plus => Some(v),
                    UnaryOp::Minus => match v {
                        ConstVal::Int(i) => Some(ConstVal::Int(i.wrapping_neg())),
                        ConstVal::UInt(u) => Some(ConstVal::UInt(u.wrapping_neg())),
                        ConstVal::Float(f) => Some(ConstVal::Float(-f)),
                    },
                    UnaryOp::BitNot => Some(match v {
                        ConstVal::Int(i) => ConstVal::Int(!i),
                        ConstVal::UInt(u) => ConstVal::UInt(!u),
                        ConstVal::Float(_) => return None,
                    }),
                    UnaryOp::LogNot => Some(ConstVal::Int(i128::from(!v.is_nonzero()))),
                    _ => None,
                }
            }
            ExprKind::Binary(op, lhs, rhs) => self.eval_const_binary(*op, lhs, rhs),
            ExprKind::Conditional {
                cond,
                then_expr,
                else_expr,
            } => {
                let c = self.eval_const_expr(cond)?;
                if c.is_nonzero() {
                    match then_expr {
                        Some(t) => self.eval_const_expr(t),
                        None => Some(c),
                    }
                } else {
                    self.eval_const_expr(else_expr)
                }
            }
            ExprKind::Comma(_, b) => self.eval_const_expr(b),
            ExprKind::Cast(tn, inner) => {
                let val = self.eval_const_expr(inner)?;
                let ty = self.resolve_type_name(tn);
                Some(self.cast_const_val(val, ty))
            }
            ExprKind::SizeofType(tn) => {
                let ty = self.resolve_type_name(tn);
                self.types.sizeof(ty).map(|s| ConstVal::UInt(u128::from(s)))
            }
            ExprKind::SizeofExpr(inner) => {
                let ty = self.check_expr_raw(inner);
                self.types.sizeof(ty).map(|s| ConstVal::UInt(u128::from(s)))
            }
            ExprKind::AlignofType(tn) => {
                let ty = self.resolve_type_name(tn);
                self.types
                    .alignof(ty)
                    .map(|a| ConstVal::UInt(u128::from(a)))
            }
            ExprKind::AlignofExpr(inner) => {
                let ty = self.check_expr_raw(inner);
                self.types
                    .alignof(ty)
                    .map(|a| ConstVal::UInt(u128::from(a)))
            }
            ExprKind::Offsetof(tn, steps) => self.eval_offsetof(tn, steps),
            ExprKind::TypesCompatibleP(t1, t2) => {
                let raw_a = self.resolve_type_name(t1);
                let raw_b = self.resolve_type_name(t2);
                let a = self.types.unqual(raw_a);
                let b = self.types.unqual(raw_b);
                Some(ConstVal::Int(i128::from(self.types.types_compatible(a, b))))
            }
            ExprKind::ChooseExpr(cond, a, b) => {
                let c = self.eval_const_expr(cond)?;
                if c.is_nonzero() {
                    self.eval_const_expr(a)
                } else {
                    self.eval_const_expr(b)
                }
            }
            ExprKind::Generic {
                controlling,
                assocs,
            } => {
                let ctrl_raw = self.check_expr_decayed(controlling);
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
                self.eval_const_expr(&assocs[win_idx].expr)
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

    fn eval_const_binary(&mut self, op: BinaryOp, lhs: &Expr, rhs: &Expr) -> Option<ConstVal> {
        let lv = self.eval_const_expr(lhs)?;
        // Short-circuit logical operators before evaluating rhs.
        if op == BinaryOp::LogAnd {
            return if !lv.is_nonzero() {
                Some(ConstVal::Int(0))
            } else {
                let rv = self.eval_const_expr(rhs)?;
                Some(ConstVal::Int(i128::from(rv.is_nonzero())))
            };
        }
        if op == BinaryOp::LogOr {
            return if lv.is_nonzero() {
                Some(ConstVal::Int(1))
            } else {
                let rv = self.eval_const_expr(rhs)?;
                Some(ConstVal::Int(i128::from(rv.is_nonzero())))
            };
        }
        let rv = self.eval_const_expr(rhs)?;

        if matches!(lv, ConstVal::Float(_)) || matches!(rv, ConstVal::Float(_)) {
            let a = lv.as_f64();
            let b = rv.as_f64();
            return Some(match op {
                BinaryOp::Add => ConstVal::Float(a + b),
                BinaryOp::Sub => ConstVal::Float(a - b),
                BinaryOp::Mul => ConstVal::Float(a * b),
                BinaryOp::Div => ConstVal::Float(a / b),
                BinaryOp::Lt => ConstVal::Int(i128::from(a < b)),
                BinaryOp::Gt => ConstVal::Int(i128::from(a > b)),
                BinaryOp::Le => ConstVal::Int(i128::from(a <= b)),
                BinaryOp::Ge => ConstVal::Int(i128::from(a >= b)),
                BinaryOp::Eq => ConstVal::Int(i128::from(a == b)),
                BinaryOp::Ne => ConstVal::Int(i128::from(a != b)),
                _ => return None,
            });
        }

        let is_unsigned = matches!(lv, ConstVal::UInt(_)) || matches!(rv, ConstVal::UInt(_));
        let li = lv.as_i128()?;
        let ri = rv.as_i128()?;
        let lu = lv.as_u128()?;
        let ru = rv.as_u128()?;

        Some(match op {
            BinaryOp::Add => {
                if is_unsigned {
                    ConstVal::UInt(lu.wrapping_add(ru))
                } else {
                    ConstVal::Int(li.wrapping_add(ri))
                }
            }
            BinaryOp::Sub => {
                if is_unsigned {
                    ConstVal::UInt(lu.wrapping_sub(ru))
                } else {
                    ConstVal::Int(li.wrapping_sub(ri))
                }
            }
            BinaryOp::Mul => {
                if is_unsigned {
                    ConstVal::UInt(lu.wrapping_mul(ru))
                } else {
                    ConstVal::Int(li.wrapping_mul(ri))
                }
            }
            BinaryOp::Div => {
                if ru == 0 {
                    return None;
                }
                if is_unsigned {
                    ConstVal::UInt(lu / ru)
                } else {
                    ConstVal::Int(li.wrapping_div(ri))
                }
            }
            BinaryOp::Rem => {
                if ru == 0 {
                    return None;
                }
                if is_unsigned {
                    ConstVal::UInt(lu % ru)
                } else {
                    ConstVal::Int(li.wrapping_rem(ri))
                }
            }
            BinaryOp::Shl => {
                let sh = (ru & 127) as u32;
                if is_unsigned {
                    ConstVal::UInt(lu.wrapping_shl(sh))
                } else {
                    ConstVal::Int(li.wrapping_shl(sh))
                }
            }
            BinaryOp::Shr => {
                let sh = (ru & 127) as u32;
                if is_unsigned {
                    ConstVal::UInt(lu.wrapping_shr(sh))
                } else {
                    ConstVal::Int(li.wrapping_shr(sh))
                }
            }
            BinaryOp::BitAnd => {
                if is_unsigned {
                    ConstVal::UInt(lu & ru)
                } else {
                    ConstVal::Int(li & ri)
                }
            }
            BinaryOp::BitXor => {
                if is_unsigned {
                    ConstVal::UInt(lu ^ ru)
                } else {
                    ConstVal::Int(li ^ ri)
                }
            }
            BinaryOp::BitOr => {
                if is_unsigned {
                    ConstVal::UInt(lu | ru)
                } else {
                    ConstVal::Int(li | ri)
                }
            }
            BinaryOp::Lt => ConstVal::Int(i128::from(if is_unsigned { lu < ru } else { li < ri })),
            BinaryOp::Gt => ConstVal::Int(i128::from(if is_unsigned { lu > ru } else { li > ri })),
            BinaryOp::Le => {
                ConstVal::Int(i128::from(if is_unsigned { lu <= ru } else { li <= ri }))
            }
            BinaryOp::Ge => {
                ConstVal::Int(i128::from(if is_unsigned { lu >= ru } else { li >= ri }))
            }
            BinaryOp::Eq => {
                ConstVal::Int(i128::from(if is_unsigned { lu == ru } else { li == ri }))
            }
            BinaryOp::Ne => {
                ConstVal::Int(i128::from(if is_unsigned { lu != ru } else { li != ri }))
            }
            BinaryOp::LogAnd | BinaryOp::LogOr => unreachable!(),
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
            let bits = self.types.sizeof(ty).unwrap_or(8).min(16) * 8;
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
            let sign_bit = if bits >= 128 {
                1u128 << 127
            } else {
                1u128 << (bits - 1)
            };
            let signed = if (masked & sign_bit) != 0 && bits < 128 {
                (masked | !mask) as i128
            } else {
                masked as i128
            };
            return ConstVal::Int(signed);
        }
        val
    }

    fn eval_offsetof(&mut self, tn: &TypeName, steps: &[OffsetofStep]) -> Option<ConstVal> {
        let mut cur_ty = self.resolve_type_name(tn);
        let mut offset: u64 = 0;
        for step in steps {
            match step {
                OffsetofStep::Field(name) => {
                    let CTypeKind::Record(rid) = self.types.get(cur_ty).kind else {
                        return None;
                    };
                    let found = self.types.lookup_field(rid, name)?;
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

    fn eval_builtin_const_call(&mut self, name: &str, args: &[Expr]) -> Option<ConstVal> {
        match name {
            "__builtin_constant_p" => {
                let is_const = args
                    .first()
                    .is_some_and(|e| self.eval_const_expr(e).is_some());
                Some(ConstVal::Int(i128::from(is_const)))
            }
            "__builtin_expect" => self.eval_const_expr(args.first()?),
            "__builtin_clz" => {
                let v = self.eval_const_expr(args.first()?)?.as_u128()? as u32;
                (v != 0).then(|| ConstVal::Int(i128::from(v.leading_zeros())))
            }
            "__builtin_clzl" | "__builtin_clzll" => {
                let v = self.eval_const_expr(args.first()?)?.as_u128()? as u64;
                (v != 0).then(|| ConstVal::Int(i128::from(v.leading_zeros())))
            }
            "__builtin_ctz" => {
                let v = self.eval_const_expr(args.first()?)?.as_u128()? as u32;
                (v != 0).then(|| ConstVal::Int(i128::from(v.trailing_zeros())))
            }
            "__builtin_ctzl" | "__builtin_ctzll" => {
                let v = self.eval_const_expr(args.first()?)?.as_u128()? as u64;
                (v != 0).then(|| ConstVal::Int(i128::from(v.trailing_zeros())))
            }
            "__builtin_ffs" => {
                let v = self.eval_const_expr(args.first()?)?.as_u128()? as u32;
                Some(ConstVal::Int(if v == 0 {
                    0
                } else {
                    i128::from(v.trailing_zeros() + 1)
                }))
            }
            "__builtin_ffsl" | "__builtin_ffsll" => {
                let v = self.eval_const_expr(args.first()?)?.as_u128()? as u64;
                Some(ConstVal::Int(if v == 0 {
                    0
                } else {
                    i128::from(v.trailing_zeros() + 1)
                }))
            }
            "__builtin_popcount" => {
                let v = self.eval_const_expr(args.first()?)?.as_u128()? as u32;
                Some(ConstVal::Int(i128::from(v.count_ones())))
            }
            "__builtin_popcountl" | "__builtin_popcountll" => {
                let v = self.eval_const_expr(args.first()?)?.as_u128()? as u64;
                Some(ConstVal::Int(i128::from(v.count_ones())))
            }
            "__builtin_parity" => {
                let v = self.eval_const_expr(args.first()?)?.as_u128()? as u32;
                Some(ConstVal::Int(i128::from(v.count_ones() & 1)))
            }
            "__builtin_parityl" | "__builtin_parityll" => {
                let v = self.eval_const_expr(args.first()?)?.as_u128()? as u64;
                Some(ConstVal::Int(i128::from(v.count_ones() & 1)))
            }
            "__builtin_bswap16" => {
                let v = self.eval_const_expr(args.first()?)?.as_u128()? as u16;
                Some(ConstVal::UInt(u128::from(v.swap_bytes())))
            }
            "__builtin_bswap32" => {
                let v = self.eval_const_expr(args.first()?)?.as_u128()? as u32;
                Some(ConstVal::UInt(u128::from(v.swap_bytes())))
            }
            "__builtin_bswap64" => {
                let v = self.eval_const_expr(args.first()?)?.as_u128()? as u64;
                Some(ConstVal::UInt(u128::from(v.swap_bytes())))
            }
            _ => None,
        }
    }
}

fn ts_bit_int(specs: &[TypeSpec]) -> Option<bool> {
    specs
        .iter()
        .any(|s| matches!(s, TypeSpec::BitInt(_)))
        .then_some(true)
}
