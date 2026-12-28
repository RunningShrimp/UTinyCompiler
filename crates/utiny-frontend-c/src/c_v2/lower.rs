//! C11/C23/GNU11 to orthogonal SSA IR v3 (`SsaModule<Verified>`) lowering.
//!
//! Purely `TargetSpec`-driven, deterministic (`BTreeMap`/`BTreeSet` only),
//! safe Rust only, explicit imports, and zero host-target conditional code.
//! Every emitted module is verified through [`verify_ssa`] before returning
//! `Some(SsaModule<Verified>)`.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use utiny_base::diagnostic::{DiagnosticLimits, SourceSpan};
use utiny_base::diagnostic_bag::DiagnosticBag;
use utiny_frontend_kit::TargetSpec;
use utiny_frontend_kit::diag::type_error;
use utiny_ir::ssa::{
    AsmDialect, AtomicOrdering, AtomicRmwOp, BinOp, CallingConv, DebugLoc, DebugSubprogram,
    FCmpPred, FpCastOp, FuncBuilder, FuncId, GepIndex, GlobalData, GlobalId, GlobalInit, ICmpPred,
    InlineAsmPayload, Inst, Linkage, SsaModule, SsaModuleBuilder, SsaType, SsaTypeTable, SymbolRef,
    SymbolVisibility, Term, TrapCode, TypeId as SsaTypeId, UnaryOp as SsaUnaryOp, VaOp, ValueId,
    ValueKind, Verified, verify_ssa,
};

use crate::c_v2::sema::{CheckedUnit, ConstVal, SymbolId, SymbolKind, SymbolStorage, Visibility};
use crate::c_v2::types::{CTypeArena, CTypeKind, FieldLookup, RecordId, TypeId as CTypeId};
use crate::c_v2::{
    AsmStmt, AssignOp, BinaryOp, BlockItem, Declaration, Designator, Expr, ExprKind, ExternalDecl,
    FloatSuffix, ForInit, FuncDef, InitItem, Initializer, OffsetofStep, RecordKind, Stmt,
    StorageClass, StringLit, StringPrefix, TranslationUnit, UnaryOp,
};
use crate::preproc::CStandard;

/// Configuration for [`lower_checked_unit`].
#[derive(Debug, Clone)]
pub struct CLowerConfig {
    pub module_id: String,
    pub source_file: Option<String>,
    pub target: TargetSpec,
    pub standard: CStandard,
    pub freestanding: bool,
}

/// Lowers a semantically checked C translation unit into a verified SSA IR v3 module.
///
/// Any SSA verifier diagnostics are merged into `diagnostics`, and `None` is
/// returned if verification fails.
pub fn lower_checked_unit(
    unit: &TranslationUnit,
    checked: &CheckedUnit,
    config: &CLowerConfig,
    diagnostics: &mut DiagnosticBag,
) -> Option<SsaModule<Verified>> {
    let lowerer = ModuleLowerer::new(unit, checked, config);
    let (unverified, lower_diags) = lowerer.finish_module();
    let had_errors = lower_diags.has_errors();
    diagnostics.merge(lower_diags);
    if had_errors {
        return None;
    }
    match verify_ssa(unverified) {
        Ok(verified) => Some(verified),
        Err(bag) => {
            diagnostics.merge(bag);
            None
        }
    }
}

/// Internal representation of an addressable C location.
#[derive(Debug, Clone)]
struct LValue {
    ptr: ValueId,
    c_ty: CTypeId,
    align: u32,
    is_volatile: bool,
    is_atomic: bool,
    bitfield: Option<BitfieldAccess>,
}

#[derive(Debug, Clone, Copy)]
struct BitfieldAccess {
    bit_offset: u32,
    bit_width: u32,
    storage_unit_bytes: u64,
    signed: bool,
}

/// Typed expression value paired with its C type.
#[derive(Debug, Clone, Copy)]
struct RValue {
    val: ValueId,
    c_ty: CTypeId,
    ssa_ty: SsaTypeId,
}

#[derive(Debug, Clone)]
struct LocalVar {
    ptr: ValueId,
    c_ty: CTypeId,
    align: u32,
    is_volatile: bool,
    is_atomic: bool,
}

#[derive(Debug, Clone)]
struct CleanupScope {
    is_loop: bool,
    is_switch: bool,
    /// `(ptr_to_var, cleanup_fn_name)` executed in LIFO order.
    items: Vec<(ValueId, String)>,
}

#[derive(Debug, Clone)]
struct LoopTargets {
    continue_bb: BlockIdAlias,
    break_bb: BlockIdAlias,
}

type BlockIdAlias = utiny_ir::ssa::BlockId;

#[derive(Debug, Clone)]
struct SwitchCtx {
    break_bb: BlockIdAlias,
    default_bb: Option<BlockIdAlias>,
    cases: Vec<(u128, BlockIdAlias)>,
    seen_values: BTreeSet<u128>,
    scrutinee_bits: u16,
    scrutinee_signed: bool,
}

fn lower_visibility(v: Visibility) -> SymbolVisibility {
    match v {
        Visibility::Default => SymbolVisibility::Default,
        Visibility::Hidden => SymbolVisibility::Hidden,
        Visibility::Protected => SymbolVisibility::Protected,
    }
}

struct PendingGlobal<'a> {
    name: String,
    sym_id: Option<SymbolId>,
    c_ty: CTypeId,
    linkage: Linkage,
    visibility: SymbolVisibility,
    is_const: bool,
    is_used: bool,
    align: u32,
    section: Option<String>,
    init: Option<&'a Initializer>,
    span: SourceSpan,
}

#[derive(Clone)]
struct PendingFunc<'a> {
    name: String,
    sym_id: Option<SymbolId>,
    orig_name: String,
    func_ty: CTypeId,
    linkage: Linkage,
    visibility: SymbolVisibility,
    section: Option<String>,
    is_used: bool,
    is_noreturn: bool,
    is_constructor: bool,
    is_destructor: bool,
    is_elidable_inline: bool,
    def: Option<&'a FuncDef>,
    span: SourceSpan,
}

struct ModuleLowerer<'a> {
    unit: &'a TranslationUnit,
    checked: &'a CheckedUnit,
    config: &'a CLowerConfig,
    mb: SsaModuleBuilder,
    /// Interned mirror of `mb`'s type table for queries during lowering.
    type_cache: SsaTypeTable,
    ptr_int_ty: SsaTypeId,
    /// File-scope functions by C linkage name.
    file_funcs: BTreeMap<String, FuncId>,
    /// Signature metadata for registered functions (`(param_ssa_tys, param_c_tys, ret_ssa_ty, variadic)`).
    func_sigs: BTreeMap<FuncId, (Vec<SsaTypeId>, Vec<CTypeId>, SsaTypeId, bool)>,
    /// File-scope globals by C linkage name.
    file_globals: BTreeMap<String, GlobalId>,
    /// File-scope global register variables (`SymbolId -> (reg_name, c_ty)`).
    global_reg_vars: BTreeMap<SymbolId, (String, CTypeId)>,
    /// File-scope global register variables by C variable name (`name -> (reg_name, c_ty)`).
    file_global_regs: BTreeMap<String, (String, CTypeId)>,
    /// Deferred `static inline` / `extern gnu_inline` function definitions lowered on demand.
    deferred_inlines: BTreeMap<String, PendingFunc<'a>>,
    /// File-scope `SymbolId` -> IR linkage name in `deferred_inlines`.
    sym_to_deferred_inline: BTreeMap<SymbolId, String>,
    /// Deferred inline functions already queued or lowered.
    queued_inlines: BTreeSet<String>,
    /// FIFO worklist of demand-driven inline function names to lower.
    inline_worklist: VecDeque<String>,
    /// Global SSA types keyed by `GlobalId`.
    global_types: BTreeMap<GlobalId, SsaTypeId>,
    /// SymbolId -> FuncId (file-scope).
    sym_funcs: BTreeMap<SymbolId, FuncId>,
    /// SymbolId -> GlobalId (file-scope and static locals).
    sym_globals: BTreeMap<SymbolId, GlobalId>,
    /// String literal dedup table `(bytes, prefix_tag) -> GlobalId`.
    str_literals: BTreeMap<(Vec<u8>, u8), GlobalId>,
    /// Deferred global initializers written after all file-scope symbols exist.
    deferred_globals: Vec<(GlobalId, CTypeId, Option<&'a Initializer>, SourceSpan)>,
    next_str_id: u32,
    next_static_id: u32,
    record_ssa_types: BTreeMap<RecordId, SsaTypeId>,
    /// Pending `GlobalData` updates collected before finishing module.
    pending_global_inits: Vec<(GlobalId, SsaTypeId, GlobalInit)>,
    /// Diagnostics emitted during lowering (e.g. non-static global initializer offsets).
    diagnostics: DiagnosticBag,
}

impl<'a> ModuleLowerer<'a> {
    fn new(unit: &'a TranslationUnit, checked: &'a CheckedUnit, config: &'a CLowerConfig) -> Self {
        let mut mb = SsaModuleBuilder::new(&config.module_id, config.target.triple);
        if let Some(src) = &config.source_file {
            mb.set_source_file(src);
        }
        let ptr_bits = u16::from(config.target.pointer_width) * 8;
        let ptr_int_ty = if ptr_bits >= 64 {
            SsaTypeTable::I64
        } else {
            SsaTypeTable::I32
        };
        Self {
            unit,
            checked,
            config,
            mb,
            type_cache: SsaTypeTable::new(),
            ptr_int_ty,
            file_funcs: BTreeMap::new(),
            func_sigs: BTreeMap::new(),
            file_globals: BTreeMap::new(),
            global_reg_vars: BTreeMap::new(),
            file_global_regs: BTreeMap::new(),
            deferred_inlines: BTreeMap::new(),
            sym_to_deferred_inline: BTreeMap::new(),
            queued_inlines: BTreeSet::new(),
            inline_worklist: VecDeque::new(),
            global_types: BTreeMap::new(),
            sym_funcs: BTreeMap::new(),
            sym_globals: BTreeMap::new(),
            str_literals: BTreeMap::new(),
            deferred_globals: Vec::new(),
            next_str_id: 0,
            next_static_id: 0,
            record_ssa_types: BTreeMap::new(),
            pending_global_inits: Vec::new(),
            diagnostics: DiagnosticBag::new(DiagnosticLimits::default()),
        }
    }

    fn intern_type(&mut self, ty: SsaType) -> SsaTypeId {
        let id = self.mb.intern_type(ty.clone());
        let cached = self.type_cache.intern(ty);
        debug_assert_eq!(id, cached);
        id
    }

    fn c_is_signed(&self, c_ty: CTypeId) -> bool {
        let t = &self.checked.types;
        match &t.get(c_ty).kind {
            CTypeKind::Bool => false,
            _ => t.is_signed_int(c_ty),
        }
    }

    fn c_is_complex(&self, c_ty: CTypeId) -> bool {
        matches!(
            self.checked.types.get(c_ty).kind,
            CTypeKind::ComplexFloat | CTypeKind::ComplexDouble | CTypeKind::ComplexLongDouble
        )
    }

    fn complex_elem_c_ty(&self, c_ty: CTypeId) -> CTypeId {
        match self.checked.types.get(c_ty).kind {
            CTypeKind::ComplexFloat => CTypeArena::FLOAT,
            CTypeKind::ComplexDouble => CTypeArena::DOUBLE,
            CTypeKind::ComplexLongDouble => CTypeArena::LONG_DOUBLE,
            _ => CTypeArena::DOUBLE,
        }
    }

    fn c_is_record(&self, c_ty: CTypeId) -> Option<RecordId> {
        match self.checked.types.get(c_ty).kind {
            CTypeKind::Record(rid) => Some(rid),
            _ => None,
        }
    }

    fn c_sizeof(&self, c_ty: CTypeId) -> u64 {
        if self.config.standard.is_gnu()
            && matches!(
                self.checked.types.get(c_ty).kind,
                CTypeKind::Void | CTypeKind::Func { .. }
            )
        {
            1
        } else {
            self.checked.types.sizeof(c_ty).unwrap_or(0)
        }
    }

    fn c_alignof(&self, c_ty: CTypeId) -> u32 {
        let a = self.checked.types.alignof(c_ty).unwrap_or(1);
        let a_u32 = a.min(u32::MAX as u64) as u32;
        if a_u32 == 0 {
            1
        } else if a_u32.is_power_of_two() {
            a_u32
        } else {
            a_u32.next_power_of_two()
        }
    }

    fn int_ssa_ty(&mut self, bits: u16) -> SsaTypeId {
        match bits {
            1 => SsaTypeTable::I1,
            8 => SsaTypeTable::I8,
            16 => SsaTypeTable::I16,
            32 => SsaTypeTable::I32,
            64 => SsaTypeTable::I64,
            b => self.intern_type(SsaType::Int {
                bits: b.clamp(1, 128),
            }),
        }
    }

    fn uses_f80(&self) -> bool {
        self.config.target.arch == "x86_64" && !self.config.target.is_apple()
    }

    fn lower_type(&mut self, c_ty: CTypeId) -> SsaTypeId {
        let kind = self.checked.types.get(c_ty).kind.clone();
        match kind {
            CTypeKind::Void => SsaTypeTable::VOID,
            CTypeKind::Bool => SsaTypeTable::I8,
            CTypeKind::Char | CTypeKind::SChar | CTypeKind::UChar => SsaTypeTable::I8,
            CTypeKind::Short | CTypeKind::UShort => SsaTypeTable::I16,
            CTypeKind::Int | CTypeKind::UInt => SsaTypeTable::I32,
            CTypeKind::Long | CTypeKind::ULong => {
                if self.config.target.pointer_width >= 8 {
                    SsaTypeTable::I64
                } else {
                    SsaTypeTable::I32
                }
            }
            CTypeKind::LLong | CTypeKind::ULLong => SsaTypeTable::I64,
            CTypeKind::Int128 | CTypeKind::UInt128 => self.intern_type(SsaType::Int { bits: 128 }),
            CTypeKind::BitInt { bits, .. } => self.int_ssa_ty(bits.clamp(1, 128) as u16),
            CTypeKind::Float => SsaTypeTable::F32,
            CTypeKind::Double | CTypeKind::Float128 => SsaTypeTable::F64,
            CTypeKind::LongDouble => {
                if self.uses_f80() {
                    self.intern_type(SsaType::Float(utiny_ir::ssa::FloatKind::F80))
                } else {
                    SsaTypeTable::F64
                }
            }
            CTypeKind::ComplexFloat => self.intern_type(SsaType::Struct {
                name: Some("_Complex.f32".to_owned()),
                fields: vec![SsaTypeTable::F32, SsaTypeTable::F32],
                packed: false,
            }),
            CTypeKind::ComplexDouble => self.intern_type(SsaType::Struct {
                name: Some("_Complex.f64".to_owned()),
                fields: vec![SsaTypeTable::F64, SsaTypeTable::F64],
                packed: false,
            }),
            CTypeKind::ComplexLongDouble => {
                let elem = if self.uses_f80() {
                    self.intern_type(SsaType::Float(utiny_ir::ssa::FloatKind::F80))
                } else {
                    SsaTypeTable::F64
                };
                self.intern_type(SsaType::Struct {
                    name: Some("_Complex.ld".to_owned()),
                    fields: vec![elem, elem],
                    packed: false,
                })
            }
            CTypeKind::VaList => {
                let sz = self.c_sizeof(c_ty).max(1);
                self.intern_type(SsaType::Array {
                    elem: SsaTypeTable::I8,
                    len: sz,
                })
            }
            CTypeKind::Ptr(_) | CTypeKind::Func { .. } => SsaTypeTable::PTR,
            CTypeKind::Array { elem, len } => {
                let elem_ty = self.lower_value_type(elem);
                let n = len.unwrap_or(0);
                self.intern_type(SsaType::Array {
                    elem: elem_ty,
                    len: n,
                })
            }
            CTypeKind::Record(rid) => self.lower_record_type(rid),
            CTypeKind::Enum(eid) => {
                let u = self.checked.types.enum_info(eid).underlying;
                self.lower_type(u)
            }
            CTypeKind::Error => SsaTypeTable::I32,
        }
    }

    /// Lowers a type for a value/storage position (never `Void` or `Func`).
    fn lower_value_type(&mut self, c_ty: CTypeId) -> SsaTypeId {
        let t = self.lower_type(c_ty);
        if t == SsaTypeTable::VOID {
            SsaTypeTable::I8
        } else {
            t
        }
    }

    fn lower_record_type(&mut self, rid: RecordId) -> SsaTypeId {
        if let Some(&cached) = self.record_ssa_types.get(&rid) {
            return cached;
        }
        // Insert opaque placeholder first to break any unexpected recursion.
        let placeholder = self.intern_type(SsaType::Array {
            elem: SsaTypeTable::I8,
            len: 0,
        });
        self.record_ssa_types.insert(rid, placeholder);

        let rec = self.checked.types.record(rid).clone();
        let res = if !rec.complete || rec.size == 0 {
            self.intern_type(SsaType::Array {
                elem: SsaTypeTable::I8,
                len: rec.size,
            })
        } else if rec.kind == RecordKind::Struct
            && !rec.has_flexible_array
            && rec.min_align == 0
            && rec.fields.iter().all(|f| f.bit_width.is_none())
            && self.can_lower_natural_struct(&rec.fields, rec.size, rec.packed)
        {
            let mut fields = Vec::with_capacity(rec.fields.len());
            for f in &rec.fields {
                fields.push(self.lower_value_type(f.ty));
            }
            let ty = SsaType::Struct {
                name: rec.tag.clone(),
                fields,
                packed: rec.packed,
            };
            self.intern_type(ty)
        } else {
            self.intern_type(SsaType::Array {
                elem: SsaTypeTable::I8,
                len: rec.size,
            })
        };
        self.record_ssa_types.insert(rid, res);
        res
    }

    fn can_lower_natural_struct(
        &mut self,
        fields: &[crate::c_v2::types::FieldInfo],
        c_size: u64,
        packed: bool,
    ) -> bool {
        if fields.is_empty() {
            return false;
        }
        let mut ssa_fields = Vec::with_capacity(fields.len());
        for f in fields {
            let fkind = &self.checked.types.get(f.ty).kind;
            if matches!(fkind, CTypeKind::Float128)
                || (!self.uses_f80()
                    && matches!(fkind, CTypeKind::LongDouble | CTypeKind::ComplexLongDouble))
            {
                return false;
            }
            let ft = self.lower_value_type(f.ty);
            if !self.type_cache.is_sized(ft) {
                return false;
            }
            ssa_fields.push(ft);
        }
        let probe = SsaType::Struct {
            name: None,
            fields: ssa_fields,
            packed,
        };
        let mut tmp = self.type_cache.clone();
        let tid = tmp.intern(probe);
        if tmp.size_of(&self.config.target, tid) != Some(c_size) {
            return false;
        }
        for (idx, f) in fields.iter().enumerate() {
            if tmp.field_offset(&self.config.target, tid, idx) != Some(f.byte_offset) {
                return false;
            }
        }
        true
    }

    fn lower_func_sig(&mut self, func_ty: CTypeId) -> (Vec<SsaTypeId>, SsaTypeId, bool) {
        let (ssa, _, ret, var) = self.lower_func_sig_with_c(func_ty);
        (ssa, ret, var)
    }

    fn va_list_decays_to_ptr(&self) -> bool {
        self.config.target.cc_id.as_str() == "sysv64"
    }

    fn lower_func_sig_with_c(
        &mut self,
        func_ty: CTypeId,
    ) -> (Vec<SsaTypeId>, Vec<CTypeId>, SsaTypeId, bool) {
        let kind = self.checked.types.get(func_ty).kind.clone();
        match kind {
            CTypeKind::Ptr(inner) => self.lower_func_sig_with_c(inner),
            CTypeKind::Func {
                ret,
                params,
                variadic,
            } => {
                let ssa_ret = if matches!(self.checked.types.get(ret).kind, CTypeKind::Void) {
                    SsaTypeTable::VOID
                } else {
                    self.lower_value_type(ret)
                };
                let mut ssa_params = Vec::with_capacity(params.len());
                let mut c_params = Vec::with_capacity(params.len());
                let decay_va = self.va_list_decays_to_ptr();
                for p in params {
                    if matches!(self.checked.types.get(p).kind, CTypeKind::Void) {
                        continue;
                    }
                    let (adjusted_ssa, adjusted_c) = match self.checked.types.get(p).kind {
                        CTypeKind::Array { .. } | CTypeKind::Func { .. } => {
                            (SsaTypeTable::PTR, CTypeArena::VOID_PTR)
                        }
                        CTypeKind::VaList if decay_va => (SsaTypeTable::PTR, CTypeArena::VOID_PTR),
                        _ => (self.lower_value_type(p), p),
                    };
                    ssa_params.push(adjusted_ssa);
                    c_params.push(adjusted_c);
                }
                (ssa_params, c_params, ssa_ret, variadic)
            }
            _ => (Vec::new(), Vec::new(), SsaTypeTable::I32, false),
        }
    }

    fn resolve_debug_loc(&self, span: &SourceSpan) -> Option<DebugLoc> {
        let file = if span.file.is_empty() {
            self.config.source_file.as_deref()?
        } else {
            span.file.as_str()
        };
        let (line, col) = self.lookup_line_col(file, span.start);
        Some(DebugLoc {
            file: file.to_owned(),
            line,
            column: col,
        })
    }

    fn lookup_line_col(&self, file: &str, byte: usize) -> (u32, u32) {
        if let Some(entries) = self.unit.line_map.get(file) {
            if !entries.is_empty() {
                let idx = match entries.binary_search_by_key(&byte, |&(b, _, _)| b) {
                    Ok(i) => i,
                    Err(i) => i.saturating_sub(1),
                };
                let (eb, line, col) = entries[idx];
                let adj_col = col.saturating_add(byte.saturating_sub(eb) as u32);
                return (line.max(1), adj_col.max(1));
            }
        }
        (1, 1)
    }

    fn intern_string_literal(&mut self, bytes: &[u8], prefix: StringPrefix) -> GlobalId {
        let big_endian = self.config.target.endianness == "big";
        let encoded = encode_c_string_bytes(bytes, prefix, &self.checked.types, big_endian);
        let tag = prefix as u8;
        if let Some(&gid) = self.str_literals.get(&(encoded.clone(), tag)) {
            return gid;
        }
        let name = format!(".str.{}", self.next_str_id);
        self.next_str_id += 1;
        let ty = self.intern_type(SsaType::Array {
            elem: SsaTypeTable::I8,
            len: encoded.len() as u64,
        });
        let gid = self.mb.add_global(GlobalData {
            name,
            ty,
            linkage: Linkage::Internal,
            is_const: true,
            align: 1,
            section: None,
            init: GlobalInit::Bytes(encoded.clone()),
            span: None,
        });
        self.global_types.insert(gid, ty);
        self.str_literals.insert((encoded, tag), gid);
        gid
    }

    fn get_or_declare_func(
        &mut self,
        name: &str,
        params: Vec<SsaTypeId>,
        ret: SsaTypeId,
        variadic: bool,
    ) -> FuncId {
        if let Some(&fid) = self.file_funcs.get(name) {
            return fid;
        }
        let fid = self
            .mb
            .declare_function(name, CallingConv::C, params.clone(), ret, variadic);
        self.file_funcs.insert(name.to_owned(), fid);
        let c_params = vec![CTypeArena::VOID_PTR; params.len()];
        self.func_sigs
            .insert(fid, (params, c_params, ret, variadic));
        fid
    }

    fn register_func_slot(&mut self, pf: &PendingFunc<'a>) -> FuncId {
        if let Some(&fid) = self.file_funcs.get(&pf.name) {
            if let Some(sid) = pf.sym_id {
                self.sym_funcs.entry(sid).or_insert(fid);
            }
            return fid;
        }
        let (params, c_params, ret, variadic) = self.lower_func_sig_with_c(pf.func_ty);
        let fid = self
            .mb
            .declare_function(&pf.name, CallingConv::C, params.clone(), ret, variadic);
        if pf.is_noreturn {
            self.mb.set_func_noreturn(fid, true);
        }
        if pf.linkage != Linkage::Internal && pf.visibility != SymbolVisibility::Default {
            self.mb
                .set_symbol_visibility(SymbolRef::Func(fid), pf.visibility);
        }
        if pf.def.is_some() && pf.is_used {
            self.mb.mark_used(SymbolRef::Func(fid));
        }
        self.file_funcs.insert(pf.name.clone(), fid);
        self.func_sigs
            .insert(fid, (params, c_params, ret, variadic));
        if let Some(sid) = pf.sym_id {
            self.sym_funcs.insert(sid, fid);
        }
        fid
    }

    fn ensure_func_id_by_sym(&mut self, sid: SymbolId) -> Option<FuncId> {
        if let Some(&fid) = self.sym_funcs.get(&sid) {
            return Some(fid);
        }
        let name = self.sym_to_deferred_inline.get(&sid)?.clone();
        let fid = self.ensure_func_id_by_name(&name)?;
        self.sym_funcs.insert(sid, fid);
        Some(fid)
    }

    fn ensure_func_id_by_name(&mut self, name: &str) -> Option<FuncId> {
        if let Some(&fid) = self.file_funcs.get(name) {
            return Some(fid);
        }
        let pf = self.deferred_inlines.get(name)?.clone();
        let fid = self.register_func_slot(&pf);
        if self.queued_inlines.insert(pf.name.clone()) {
            self.inline_worklist.push_back(pf.name);
        }
        Some(fid)
    }

    fn finish_module(mut self) -> (SsaModule<utiny_ir::ssa::Unverified>, DiagnosticBag) {
        struct PendingAlias {
            name: String,
            target: String,
            linkage: Linkage,
            visibility: SymbolVisibility,
            is_func: bool,
            span: SourceSpan,
        }

        let mut pending_globals: BTreeMap<String, PendingGlobal<'a>> = BTreeMap::new();
        let mut pending_funcs: BTreeMap<String, PendingFunc<'a>> = BTreeMap::new();
        let mut pending_aliases: BTreeMap<String, PendingAlias> = BTreeMap::new();
        let mut alias_order: Vec<String> = Vec::new();
        let mut sym_to_ir_name: BTreeMap<String, String> = BTreeMap::new();
        let mut func_order: Vec<String> = Vec::new();
        let mut global_order: Vec<String> = Vec::new();
        let mut module_asm_tokens: BTreeSet<String> = BTreeSet::new();

        for ext in &self.unit.decls {
            match ext {
                ExternalDecl::FuncDef(fdef) => {
                    let sym_id = self
                        .checked
                        .decl_symbols
                        .get(fdef.decl_id)
                        .copied()
                        .flatten();
                    let Some(sym) = sym_id.and_then(|s| self.checked.symbols.get(s.0 as usize))
                    else {
                        continue;
                    };
                    let name = sym.asm_label.clone().unwrap_or_else(|| sym.name.clone());
                    sym_to_ir_name.insert(sym.name.clone(), name.clone());
                    if let Some(lbl) = &sym.asm_label {
                        sym_to_ir_name.insert(lbl.clone(), name.clone());
                    }
                    let is_extern_gnu_inline = sym.is_inline
                        && sym.is_gnu_inline
                        && fdef.specs.storage.contains(&StorageClass::Extern);
                    let linkage = if sym.storage == SymbolStorage::Static || is_extern_gnu_inline {
                        Linkage::Internal
                    } else if sym.is_weak {
                        Linkage::Weak
                    } else {
                        Linkage::External
                    };
                    let is_elidable_inline = (sym.storage == SymbolStorage::Static
                        || is_extern_gnu_inline)
                        && sym.is_inline
                        && !sym.is_used
                        && !sym.is_constructor
                        && !sym.is_destructor;
                    let sym_vis = lower_visibility(sym.visibility);
                    let (prev_vis, prev_used, prev_noreturn, prev_ctor, prev_dtor) = pending_funcs
                        .get(&name)
                        .map(|p| {
                            (
                                p.visibility,
                                p.is_used,
                                p.is_noreturn,
                                p.is_constructor,
                                p.is_destructor,
                            )
                        })
                        .unwrap_or((SymbolVisibility::Default, false, false, false, false));
                    if !pending_funcs.contains_key(&name) {
                        func_order.push(name.clone());
                    }
                    let prev_alias_vis = pending_aliases
                        .remove(&name)
                        .map(|a| a.visibility)
                        .unwrap_or(SymbolVisibility::Default);
                    pending_funcs.insert(
                        name.clone(),
                        PendingFunc {
                            name,
                            sym_id,
                            orig_name: sym.name.clone(),
                            func_ty: sym.ty,
                            linkage,
                            visibility: prev_vis.merge(prev_alias_vis).merge(sym_vis),
                            section: sym.section.clone(),
                            is_used: prev_used || sym.is_used,
                            is_noreturn: prev_noreturn || sym.is_noreturn,
                            is_constructor: prev_ctor || sym.is_constructor,
                            is_destructor: prev_dtor || sym.is_destructor,
                            is_elidable_inline,
                            def: Some(fdef.as_ref()),
                            span: fdef.declarator.span.clone(),
                        },
                    );
                }
                ExternalDecl::Decl(decl) => {
                    for (idx, init_decl) in decl.declarators.iter().enumerate() {
                        let sym_id = self.checked.init_decl_symbol(decl.decl_id as u32, idx);
                        let Some(sym) = sym_id.and_then(|s| self.checked.symbols.get(s.0 as usize))
                        else {
                            continue;
                        };
                        match sym.kind {
                            SymbolKind::Func => {
                                let name =
                                    sym.asm_label.clone().unwrap_or_else(|| sym.name.clone());
                                let sym_vis = lower_visibility(sym.visibility);
                                sym_to_ir_name.insert(sym.name.clone(), name.clone());
                                if let Some(lbl) = &sym.asm_label {
                                    sym_to_ir_name.insert(lbl.clone(), name.clone());
                                }
                                if let Some(existing) = pending_funcs.get_mut(&name) {
                                    if existing.def.is_some() {
                                        existing.visibility = existing.visibility.merge(sym_vis);
                                        existing.is_used |= sym.is_used;
                                        existing.is_noreturn |= sym.is_noreturn;
                                        existing.is_constructor |= sym.is_constructor;
                                        existing.is_destructor |= sym.is_destructor;
                                        continue;
                                    }
                                }
                                if let Some(target) = &sym.alias_target {
                                    let alias_linkage = if sym.storage == SymbolStorage::Static {
                                        Linkage::Internal
                                    } else if sym.is_weak {
                                        Linkage::Weak
                                    } else {
                                        Linkage::External
                                    };
                                    let prev_alias_vis = pending_aliases
                                        .get(&name)
                                        .map(|a| a.visibility)
                                        .unwrap_or(SymbolVisibility::Default);
                                    if !pending_aliases.contains_key(&name) {
                                        alias_order.push(name.clone());
                                    }
                                    pending_aliases.insert(
                                        name.clone(),
                                        PendingAlias {
                                            name: name.clone(),
                                            target: target.clone(),
                                            linkage: alias_linkage,
                                            visibility: prev_alias_vis.merge(sym_vis),
                                            is_func: true,
                                            span: init_decl.span.clone(),
                                        },
                                    );
                                    let decl_linkage = if sym.is_weak {
                                        Linkage::ExternWeak
                                    } else {
                                        Linkage::ExternDecl
                                    };
                                    if let Some(existing) = pending_funcs.get_mut(&name) {
                                        if decl_linkage == Linkage::ExternWeak {
                                            existing.linkage = Linkage::ExternWeak;
                                        }
                                        existing.visibility = existing.visibility.merge(sym_vis);
                                        existing.is_used |= sym.is_used;
                                        existing.is_noreturn |= sym.is_noreturn;
                                        existing.is_constructor |= sym.is_constructor;
                                        existing.is_destructor |= sym.is_destructor;
                                    } else {
                                        func_order.push(name.clone());
                                        pending_funcs.insert(
                                            name.clone(),
                                            PendingFunc {
                                                name,
                                                sym_id,
                                                orig_name: sym.name.clone(),
                                                func_ty: sym.ty,
                                                linkage: decl_linkage,
                                                visibility: sym_vis,
                                                section: sym.section.clone(),
                                                is_used: sym.is_used,
                                                is_noreturn: sym.is_noreturn,
                                                is_constructor: sym.is_constructor,
                                                is_destructor: sym.is_destructor,
                                                is_elidable_inline: false,
                                                def: None,
                                                span: init_decl.span.clone(),
                                            },
                                        );
                                    }
                                    continue;
                                }
                                let decl_linkage = if sym.is_weak {
                                    Linkage::ExternWeak
                                } else {
                                    Linkage::ExternDecl
                                };
                                if let Some(existing) = pending_funcs.get_mut(&name) {
                                    if decl_linkage == Linkage::ExternWeak {
                                        existing.linkage = Linkage::ExternWeak;
                                    }
                                    existing.visibility = existing.visibility.merge(sym_vis);
                                    existing.is_used |= sym.is_used;
                                    existing.is_noreturn |= sym.is_noreturn;
                                    existing.is_constructor |= sym.is_constructor;
                                    existing.is_destructor |= sym.is_destructor;
                                } else {
                                    func_order.push(name.clone());
                                    pending_funcs.insert(
                                        name.clone(),
                                        PendingFunc {
                                            name,
                                            sym_id,
                                            orig_name: sym.name.clone(),
                                            func_ty: sym.ty,
                                            linkage: decl_linkage,
                                            visibility: sym_vis,
                                            section: sym.section.clone(),
                                            is_used: sym.is_used,
                                            is_noreturn: sym.is_noreturn,
                                            is_constructor: sym.is_constructor,
                                            is_destructor: sym.is_destructor,
                                            is_elidable_inline: false,
                                            def: None,
                                            span: init_decl.span.clone(),
                                        },
                                    );
                                }
                            }
                            SymbolKind::Var => {
                                if sym.is_file_scope && sym.storage == SymbolStorage::Register {
                                    if let Some(lbl) = &sym.asm_label {
                                        let reg = lbl.trim_start_matches('%').to_owned();
                                        if !reg.is_empty() {
                                            if let Some(sid) = sym_id {
                                                self.global_reg_vars
                                                    .insert(sid, (reg.clone(), sym.ty));
                                            }
                                            self.file_global_regs
                                                .insert(sym.name.clone(), (reg, sym.ty));
                                            continue;
                                        }
                                    }
                                }
                                let name =
                                    sym.asm_label.clone().unwrap_or_else(|| sym.name.clone());
                                let sym_vis = lower_visibility(sym.visibility);
                                sym_to_ir_name.insert(sym.name.clone(), name.clone());
                                if let Some(lbl) = &sym.asm_label {
                                    sym_to_ir_name.insert(lbl.clone(), name.clone());
                                }
                                let has_init = init_decl.init.is_some();
                                let is_extern = sym.storage == SymbolStorage::Extern && !has_init;
                                let is_static = sym.storage == SymbolStorage::Static;
                                let is_const = self.checked.types.get(sym.ty).is_const;
                                let natural_align = self.c_alignof(sym.ty);
                                let align = (sym.min_align as u32)
                                    .max(natural_align)
                                    .next_power_of_two();
                                if let Some(target) = &sym.alias_target {
                                    let alias_linkage = if is_static {
                                        Linkage::Internal
                                    } else if sym.is_weak {
                                        Linkage::Weak
                                    } else {
                                        Linkage::External
                                    };
                                    let prev_alias_vis = pending_aliases
                                        .get(&name)
                                        .map(|a| a.visibility)
                                        .unwrap_or(SymbolVisibility::Default);
                                    if !pending_aliases.contains_key(&name) {
                                        alias_order.push(name.clone());
                                    }
                                    pending_aliases.insert(
                                        name.clone(),
                                        PendingAlias {
                                            name: name.clone(),
                                            target: target.clone(),
                                            linkage: alias_linkage,
                                            visibility: prev_alias_vis.merge(sym_vis),
                                            is_func: false,
                                            span: init_decl.span.clone(),
                                        },
                                    );
                                    let decl_linkage = if sym.is_weak {
                                        Linkage::ExternWeak
                                    } else {
                                        Linkage::ExternDecl
                                    };
                                    if !pending_globals.contains_key(&name) {
                                        global_order.push(name.clone());
                                    }
                                    let existing_is_concrete = pending_globals
                                        .get(&name)
                                        .is_some_and(|g| g.init.is_some());
                                    let prev_vis = pending_globals
                                        .get(&name)
                                        .map(|g| g.visibility)
                                        .unwrap_or(SymbolVisibility::Default);
                                    let prev_used =
                                        pending_globals.get(&name).is_some_and(|g| g.is_used);
                                    if !existing_is_concrete {
                                        pending_globals.insert(
                                            name.clone(),
                                            PendingGlobal {
                                                name,
                                                sym_id,
                                                c_ty: sym.ty,
                                                linkage: decl_linkage,
                                                visibility: prev_vis.merge(sym_vis),
                                                is_const,
                                                is_used: prev_used || sym.is_used,
                                                align,
                                                section: sym.section.clone(),
                                                init: None,
                                                span: init_decl.span.clone(),
                                            },
                                        );
                                    } else if let Some(existing) = pending_globals.get_mut(&name) {
                                        existing.visibility = existing.visibility.merge(sym_vis);
                                        existing.is_used |= sym.is_used;
                                    }
                                    continue;
                                }
                                let is_extern_decl =
                                    is_extern && !sym.is_defined && !sym.is_tentative;
                                let linkage = if is_static {
                                    Linkage::Internal
                                } else if is_extern_decl {
                                    if sym.is_weak {
                                        Linkage::ExternWeak
                                    } else {
                                        Linkage::ExternDecl
                                    }
                                } else if sym.is_weak {
                                    Linkage::Weak
                                } else {
                                    Linkage::External
                                };
                                if !pending_globals.contains_key(&name) {
                                    global_order.push(name.clone());
                                }
                                let existing_has_init =
                                    pending_globals.get(&name).is_some_and(|g| g.init.is_some());
                                let existing_linkage =
                                    pending_globals.get(&name).map(|g| g.linkage);
                                let prev_vis = pending_globals
                                    .get(&name)
                                    .map(|g| g.visibility)
                                    .unwrap_or(SymbolVisibility::Default);
                                let prev_used =
                                    pending_globals.get(&name).is_some_and(|g| g.is_used);
                                let existing_is_extern = matches!(
                                    existing_linkage,
                                    Some(Linkage::ExternDecl | Linkage::ExternWeak)
                                );
                                let is_cur_extern =
                                    matches!(linkage, Linkage::ExternDecl | Linkage::ExternWeak);
                                let is_alias_placeholder = pending_aliases.contains_key(&name);
                                let upgrade_to_extern_weak = existing_linkage
                                    == Some(Linkage::ExternDecl)
                                    && linkage == Linkage::ExternWeak;
                                let should_update = !pending_globals.contains_key(&name)
                                    || has_init
                                    || (!is_alias_placeholder
                                        && !existing_has_init
                                        && !is_cur_extern
                                        && existing_is_extern)
                                    || upgrade_to_extern_weak;
                                if should_update {
                                    let prev_alias_vis = if has_init {
                                        pending_aliases
                                            .remove(&name)
                                            .map(|a| a.visibility)
                                            .unwrap_or(SymbolVisibility::Default)
                                    } else {
                                        SymbolVisibility::Default
                                    };
                                    pending_globals.insert(
                                        name.clone(),
                                        PendingGlobal {
                                            name,
                                            sym_id,
                                            c_ty: sym.ty,
                                            linkage,
                                            visibility: prev_vis
                                                .merge(prev_alias_vis)
                                                .merge(sym_vis),
                                            is_const,
                                            is_used: prev_used || sym.is_used,
                                            align,
                                            section: sym.section.clone(),
                                            init: init_decl.init.as_ref(),
                                            span: init_decl.span.clone(),
                                        },
                                    );
                                } else if let Some(existing) = pending_globals.get_mut(&name) {
                                    existing.visibility = existing.visibility.merge(sym_vis);
                                    existing.is_used |= sym.is_used;
                                }
                            }
                            _ => {}
                        }
                    }
                }
                ExternalDecl::Asm(asm) => {
                    if !asm.template.trim().is_empty() {
                        for tok in asm
                            .template
                            .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                        {
                            if !tok.is_empty() {
                                module_asm_tokens.insert(tok.to_owned());
                            }
                        }
                        self.mb.push_module_asm(asm.template.clone());
                    }
                }
                ExternalDecl::StaticAssert(_)
                | ExternalDecl::PragmaVisibility(_)
                | ExternalDecl::Empty(_) => {}
            }
        }

        // Collect all symbol names targeted by module-level aliases (including chains).
        let mut alias_targets: BTreeSet<String> = BTreeSet::new();
        for pa in pending_aliases.values() {
            let mut visited = BTreeSet::new();
            visited.insert(pa.name.clone());
            let mut cur = sym_to_ir_name
                .get(&pa.target)
                .cloned()
                .unwrap_or_else(|| pa.target.clone());
            loop {
                alias_targets.insert(cur.clone());
                if !visited.insert(cur.clone()) {
                    break;
                }
                if let Some(next_pa) = pending_aliases.get(&cur) {
                    cur = sym_to_ir_name
                        .get(&next_pa.target)
                        .cloned()
                        .unwrap_or_else(|| next_pa.target.clone());
                    continue;
                }
                break;
            }
        }

        // Pre-allocate globals.
        for name in &global_order {
            let Some(pg) = pending_globals.get(name) else {
                continue;
            };
            let ssa_ty = self.lower_value_type(pg.c_ty);
            let is_extern_link = matches!(pg.linkage, Linkage::ExternDecl | Linkage::ExternWeak);
            let placeholder_init = if is_extern_link {
                GlobalInit::Extern
            } else {
                GlobalInit::ZeroInit
            };
            let gid = self.mb.add_global(GlobalData {
                name: pg.name.clone(),
                ty: ssa_ty,
                linkage: pg.linkage,
                is_const: pg.is_const,
                align: pg.align,
                section: pg.section.clone(),
                init: placeholder_init,
                span: Some(pg.span.clone()),
            });
            if pg.linkage != Linkage::Internal && pg.visibility != SymbolVisibility::Default {
                self.mb
                    .set_symbol_visibility(SymbolRef::Global(gid), pg.visibility);
            }
            if !is_extern_link && pg.is_used {
                self.mb.mark_used(SymbolRef::Global(gid));
            }
            self.file_globals.insert(pg.name.clone(), gid);
            self.global_types.insert(gid, ssa_ty);
            if let Some(sid) = pg.sym_id {
                self.sym_globals.insert(sid, gid);
            }
            if !is_extern_link {
                self.deferred_globals
                    .push((gid, pg.c_ty, pg.init, pg.span.clone()));
            }
        }

        // Pre-allocate non-elidable function slots; defer unused static/gnu_inline bodies.
        for name in &func_order {
            let Some(pf) = pending_funcs.get(name) else {
                continue;
            };
            let is_elidable = pf.def.is_some()
                && pf.is_elidable_inline
                && !pf.is_used
                && !pf.is_constructor
                && !pf.is_destructor
                && !alias_targets.contains(&pf.name)
                && !module_asm_tokens.contains(&pf.name)
                && !module_asm_tokens.contains(&pf.orig_name);
            if is_elidable {
                self.deferred_inlines.insert(pf.name.clone(), pf.clone());
                if let Some(sid) = pf.sym_id {
                    self.sym_to_deferred_inline.insert(sid, pf.name.clone());
                }
                continue;
            }
            self.register_func_slot(pf);
        }

        for sym in &self.checked.symbols {
            if !sym.is_file_scope {
                continue;
            }
            let name = sym.asm_label.as_deref().unwrap_or(sym.name.as_str());
            match sym.kind {
                SymbolKind::Func => {
                    if let Some(&fid) = self.file_funcs.get(name) {
                        self.sym_funcs.entry(sym.id).or_insert(fid);
                    } else if self.deferred_inlines.contains_key(name) {
                        self.sym_to_deferred_inline
                            .entry(sym.id)
                            .or_insert_with(|| name.to_owned());
                    }
                }
                SymbolKind::Var => {
                    if sym.storage == SymbolStorage::Register {
                        if let Some(info) = self.file_global_regs.get(sym.name.as_str()).cloned() {
                            self.global_reg_vars.entry(sym.id).or_insert(info);
                            continue;
                        }
                    }
                    if let Some(&gid) = self.file_globals.get(name) {
                        self.sym_globals.entry(sym.id).or_insert(gid);
                    }
                }
                _ => {}
            }
        }

        // Materialize global initializers (may reference deferred inlines).
        let deferred = std::mem::take(&mut self.deferred_globals);
        for (gid, c_ty, init_opt, _span) in deferred {
            if let Some(init) = init_opt {
                let ssa_ty = self.global_types[&gid];
                let (eff_ty, ginit) = self.lower_global_init(c_ty, ssa_ty, init);
                self.pending_global_inits.push((gid, eff_ty, ginit));
            }
        }

        // Lower all non-elidable function bodies, then drain referenced deferred inlines transitively.
        let mut built_funcs: Vec<(FuncId, utiny_ir::ssa::SsaFunction)> = Vec::new();
        for name in &func_order {
            if self.deferred_inlines.contains_key(name) {
                continue;
            }
            let Some(pf) = pending_funcs.get(name) else {
                continue;
            };
            let Some(fdef) = pf.def else {
                continue;
            };
            let fid = self.file_funcs[&pf.name];
            let ssa_func = self.lower_func_def(pf, fdef);
            built_funcs.push((fid, ssa_func));
        }
        while let Some(name) = self.inline_worklist.pop_front() {
            let Some(pf) = self.deferred_inlines.get(&name).cloned() else {
                continue;
            };
            let Some(fdef) = pf.def else {
                continue;
            };
            let fid = self.file_funcs[&pf.name];
            let ssa_func = self.lower_func_def(&pf, fdef);
            built_funcs.push((fid, ssa_func));
        }

        // Commit into SsaModule<Unverified> and patch pre-allocated slots in-place.
        let mut module = self.mb.finish();
        for (gid, ty, init) in self.pending_global_inits {
            if let Some(g) = module.globals_mut().get_mut(gid.0) {
                g.ty = ty;
                g.init = init;
            }
        }
        for (fid, func) in built_funcs {
            if let Some(slot) = module.functions_mut().get_mut(fid.0) {
                *slot = func;
            }
        }
        for name in &func_order {
            let Some(pf) = pending_funcs.get(name) else {
                continue;
            };
            if pf.def.is_none() && pf.linkage == Linkage::ExternWeak {
                if let Some(&fid) = self.file_funcs.get(name) {
                    if let Some(slot) = module.functions_mut().get_mut(fid.0) {
                        slot.linkage = Linkage::ExternWeak;
                    }
                }
            }
        }

        // Resolve symbol alias chains to concrete defined FuncId / GlobalId targets.
        for name in &alias_order {
            let Some(pa) = pending_aliases.get(name) else {
                continue;
            };
            let mut visited = BTreeSet::new();
            visited.insert(pa.name.clone());
            let mut cur = sym_to_ir_name
                .get(&pa.target)
                .cloned()
                .unwrap_or_else(|| pa.target.clone());
            let mut cycled = false;
            loop {
                if !visited.insert(cur.clone()) {
                    cycled = true;
                    break;
                }
                if let Some(next_pa) = pending_aliases.get(&cur) {
                    cur = sym_to_ir_name
                        .get(&next_pa.target)
                        .cloned()
                        .unwrap_or_else(|| next_pa.target.clone());
                    continue;
                }
                break;
            }
            if cycled {
                continue;
            }
            let lookup_func = |n: &str| {
                self.file_funcs.get(n).copied().filter(|fid| {
                    module
                        .functions()
                        .get(fid.0)
                        .is_some_and(|f| !f.is_declaration)
                })
            };
            let lookup_global = |n: &str| {
                self.file_globals.get(n).copied().filter(|gid| {
                    module.globals().get(gid.0).is_some_and(|g| {
                        !matches!(g.linkage, Linkage::ExternDecl | Linkage::ExternWeak)
                    })
                })
            };
            let target_ref = if pa.is_func {
                lookup_func(&cur)
                    .map(SymbolRef::Func)
                    .or_else(|| lookup_global(&cur).map(SymbolRef::Global))
            } else {
                lookup_global(&cur)
                    .map(SymbolRef::Global)
                    .or_else(|| lookup_func(&cur).map(SymbolRef::Func))
            };
            if let Some(target) = target_ref {
                module.aliases_mut().push(utiny_ir::ssa::SymbolAlias {
                    name: pa.name.clone(),
                    target,
                    linkage: pa.linkage,
                    span: Some(pa.span.clone()),
                });
                if pa.linkage != Linkage::Internal && pa.visibility != SymbolVisibility::Default {
                    module.set_alias_visibility(pa.name.clone(), pa.visibility);
                }
            }
        }
        (module, self.diagnostics)
    }

    fn try_unwrap_global_str_init(init: &Initializer) -> Option<&Expr> {
        match init {
            Initializer::Expr(e) => {
                let inner = unwrap_paren(e);
                matches!(inner.kind, ExprKind::Str(_)).then_some(inner)
            }
            Initializer::List(items, _) if items.len() == 1 && items[0].designators.is_empty() => {
                Self::try_unwrap_global_str_init(&items[0].init)
            }
            _ => None,
        }
    }

    fn compute_global_array_len(&self, items: &[InitItem], elem: CTypeId) -> usize {
        let mut cursor = 0usize;
        let mut max_len = 0usize;
        let mut i = 0usize;
        while i < items.len() {
            let item = &items[i];
            if !item.designators.is_empty() {
                let (_start, end) = match item.designators.first() {
                    Some(Designator::Index(e, _)) => {
                        let idx = self
                            .eval_const_expr(e)
                            .and_then(|v| v.as_u64())
                            .unwrap_or(cursor as u64) as usize;
                        (idx, idx)
                    }
                    Some(Designator::IndexRange(lo, hi, _)) => {
                        let l = self
                            .eval_const_expr(lo)
                            .and_then(|v| v.as_u64())
                            .unwrap_or(0) as usize;
                        let h = self
                            .eval_const_expr(hi)
                            .and_then(|v| v.as_u64())
                            .unwrap_or(l as u64) as usize;
                        (l, h.max(l))
                    }
                    _ => (cursor, cursor),
                };
                max_len = max_len.max(end.saturating_add(1));
                cursor = end.saturating_add(1);
                i += 1;
            } else {
                max_len = max_len.max(cursor.saturating_add(1));
                let elem_is_agg = matches!(
                    self.checked.types.get(elem).kind,
                    CTypeKind::Array { .. } | CTypeKind::Record(_)
                );
                if elem_is_agg
                    && matches!(&item.init, Initializer::Expr(_))
                    && !Self::is_compound_literal_init(&item.init)
                {
                    let consume = self.count_flat_scalars(elem).max(1);
                    i += consume;
                } else {
                    i += 1;
                }
                cursor += 1;
            }
        }
        max_len
    }

    fn is_compound_literal_init(init: &Initializer) -> bool {
        matches!(
            init,
            Initializer::Expr(e) if matches!(unwrap_paren(e).kind, ExprKind::CompoundLiteral(..))
        )
    }

    fn count_flat_scalars(&self, c_ty: CTypeId) -> usize {
        match self.checked.types.get(c_ty).kind.clone() {
            CTypeKind::Array { elem, len } => {
                len.unwrap_or(1) as usize * self.count_flat_scalars(elem)
            }
            CTypeKind::Record(rid) => {
                let rec = self.checked.types.record(rid);
                if rec.kind == RecordKind::Union {
                    rec.fields
                        .first()
                        .map(|f| self.count_flat_scalars(f.ty))
                        .unwrap_or(1)
                } else {
                    rec.fields
                        .iter()
                        .map(|f| self.count_flat_scalars(f.ty))
                        .sum()
                }
            }
            _ => 1,
        }
    }

    fn lower_global_string_init(
        &mut self,
        elem: CTypeId,
        len: Option<u64>,
        str_expr: &Expr,
    ) -> (SsaTypeId, GlobalInit) {
        let ExprKind::Str(parts) = &str_expr.kind else {
            return (SsaTypeTable::I8, GlobalInit::ZeroInit);
        };
        let (bytes, prefix) = concat_string_lits(parts);
        let big_endian = self.config.target.endianness == "big";
        let encoded = encode_c_string_bytes(&bytes, prefix, &self.checked.types, big_endian);
        let elem_sz = self.c_sizeof(elem).max(1) as usize;
        if elem_sz == 1 {
            let target_len = len.unwrap_or(encoded.len() as u64) as usize;
            let mut buf = encoded;
            buf.resize(target_len, 0);
            let arr_ty = self.intern_type(SsaType::Array {
                elem: SsaTypeTable::I8,
                len: buf.len() as u64,
            });
            return (arr_ty, GlobalInit::Bytes(buf));
        }
        // P1 #13: wide string array global uses exact code-unit element type (I16/I32).
        let unit_count = encoded.len() / elem_sz;
        let target_len = len.unwrap_or(unit_count as u64) as usize;
        let elem_ssa = self.int_ssa_ty((elem_sz * 8).clamp(8, 64) as u16);
        let mut units = Vec::with_capacity(target_len);
        for k in 0..target_len {
            let val = if k < unit_count {
                let start = k * elem_sz;
                let slice = &encoded[start..start + elem_sz];
                let mut v = 0u128;
                if big_endian {
                    for &b in slice {
                        v = (v << 8) | u128::from(b);
                    }
                } else {
                    for (idx, &b) in slice.iter().enumerate() {
                        v |= u128::from(b) << (idx * 8);
                    }
                }
                v
            } else {
                0
            };
            units.push(GlobalInit::Int {
                ty: elem_ssa,
                value: val,
            });
        }
        let arr_ty = self.intern_type(SsaType::Array {
            elem: elem_ssa,
            len: target_len as u64,
        });
        (arr_ty, GlobalInit::Aggregate(units))
    }

    fn zero_global_init_for(&mut self, c_ty: CTypeId, ssa_ty: SsaTypeId) -> GlobalInit {
        match self.checked.types.get(c_ty).kind.clone() {
            CTypeKind::Int128
            | CTypeKind::UInt128
            | CTypeKind::BitInt { .. }
            | CTypeKind::Char
            | CTypeKind::SChar
            | CTypeKind::UChar
            | CTypeKind::Short
            | CTypeKind::UShort
            | CTypeKind::Int
            | CTypeKind::UInt
            | CTypeKind::Long
            | CTypeKind::ULong
            | CTypeKind::LLong
            | CTypeKind::ULLong
            | CTypeKind::Bool
            | CTypeKind::Enum(_) => GlobalInit::Int {
                ty: ssa_ty,
                value: 0,
            },
            CTypeKind::Float | CTypeKind::Double | CTypeKind::LongDouble | CTypeKind::Float128 => {
                GlobalInit::Float {
                    ty: ssa_ty,
                    bits: 0,
                }
            }
            _ => GlobalInit::ZeroInit,
        }
    }

    fn lower_global_init(
        &mut self,
        c_ty: CTypeId,
        ssa_ty: SsaTypeId,
        init: &Initializer,
    ) -> (SsaTypeId, GlobalInit) {
        let kind = self.checked.types.get(c_ty).kind.clone();
        if matches!(kind, CTypeKind::Record(_) | CTypeKind::Array { .. })
            && let Initializer::Expr(e) = init
            && let ExprKind::CompoundLiteral(_, inner_init) = &unwrap_paren(e).kind
        {
            return self.lower_global_init(c_ty, ssa_ty, inner_init);
        }
        // P0 #12 + P1 #13: bare or braced string literal initializing char/wide array.
        if let CTypeKind::Array { elem, len } = kind {
            let elem_kind = self.checked.types.get(elem).kind.clone();
            if matches!(
                elem_kind,
                CTypeKind::Char
                    | CTypeKind::SChar
                    | CTypeKind::UChar
                    | CTypeKind::Short
                    | CTypeKind::UShort
                    | CTypeKind::Int
                    | CTypeKind::UInt
            ) {
                if let Some(str_e) = Self::try_unwrap_global_str_init(init) {
                    return self.lower_global_string_init(elem, len, str_e);
                }
            }
        }
        match (kind, init) {
            (CTypeKind::Array { elem, len }, Initializer::List(items, _)) => {
                let n = match len {
                    Some(l) if l > 0 => l as usize,
                    _ => self.compute_global_array_len(items, elem),
                };
                let elem_ssa = self.lower_value_type(elem);
                let mut slots: Vec<GlobalInit> = vec![GlobalInit::ZeroInit; n];
                let mut slot_tys: Vec<SsaTypeId> = vec![elem_ssa; n];
                let mut cursor = 0usize;
                let mut i = 0usize;
                let mut structured_ok = true;
                while i < items.len() {
                    let item = &items[i];
                    if !item.designators.is_empty() {
                        let (start, end) = self.eval_array_designator_range(item, cursor, n);
                        let end_excl = end.saturating_add(1).min(n);
                        if !item.designators[1..].is_empty()
                            && (start..end_excl).any(|k| slot_tys[k] != elem_ssa)
                        {
                            structured_ok = false;
                            break;
                        }
                        for k in start..end_excl {
                            match self.apply_global_designators(
                                &mut slots[k],
                                elem,
                                elem_ssa,
                                &item.designators[1..],
                                &item.init,
                            ) {
                                Ok(Some(updated_ty)) => slot_tys[k] = updated_ty,
                                Ok(None) => {}
                                Err(()) => {
                                    structured_ok = false;
                                    break;
                                }
                            }
                        }
                        if !structured_ok {
                            break;
                        }
                        cursor = end.saturating_add(1);
                        i += 1;
                    } else if cursor < n {
                        let elem_is_agg = matches!(
                            self.checked.types.get(elem).kind,
                            CTypeKind::Array { .. } | CTypeKind::Record(_)
                        );
                        let (st, si) = if elem_is_agg
                            && matches!(&item.init, Initializer::Expr(_))
                            && !Self::is_compound_literal_init(&item.init)
                        {
                            self.lower_global_init_from_slice(elem, elem_ssa, items, &mut i)
                        } else {
                            let res = self.lower_global_init(elem, elem_ssa, &item.init);
                            i += 1;
                            res
                        };
                        slot_tys[cursor] = st;
                        slots[cursor] = si;
                        cursor += 1;
                    } else {
                        i += 1;
                    }
                }
                let structured = if structured_ok {
                    self.finalize_global_array_slots(elem, elem_ssa, slot_tys, slots)
                } else {
                    None
                };
                match structured {
                    Some(res) => res,
                    None => {
                        let total = n.saturating_mul(self.c_sizeof(elem) as usize);
                        let mut buf = vec![0u8; total];
                        let mut relocs: BTreeMap<usize, GlobalInit> = BTreeMap::new();
                        self.fill_global_array_bytes(
                            elem,
                            Some(n as u64),
                            0,
                            init,
                            &mut buf,
                            &mut relocs,
                        );
                        self.finalize_global_bytes_with_relocs(buf, relocs)
                    }
                }
            }
            (CTypeKind::Record(rid), Initializer::List(items, _)) => {
                let rec = self.checked.types.record(rid).clone();
                if let Some(SsaType::Struct { fields, .. }) = self.type_cache.get(ssa_ty).cloned() {
                    if fields.len() == rec.fields.len()
                        && rec.kind != RecordKind::Union
                        && !rec.fields.iter().any(|f| f.bit_width.is_some())
                    {
                        let mut slot_inits: Vec<GlobalInit> =
                            vec![GlobalInit::ZeroInit; fields.len()];
                        let mut slot_tys: Vec<SsaTypeId> = fields.clone();
                        let mut cursor = 0usize;
                        let mut i = 0usize;
                        let mut structured_ok = true;
                        while i < items.len() {
                            let item = &items[i];
                            if let Some(Designator::Field(fname, _)) = item.designators.first() {
                                if let Some(pos) = rec
                                    .fields
                                    .iter()
                                    .position(|f| f.name.as_deref() == Some(fname.as_str()))
                                {
                                    let fc_ty = rec.fields[pos].ty;
                                    let fs_ty = fields[pos];
                                    if !item.designators[1..].is_empty() && slot_tys[pos] != fs_ty {
                                        structured_ok = false;
                                        break;
                                    }
                                    match self.apply_global_designators(
                                        &mut slot_inits[pos],
                                        fc_ty,
                                        fs_ty,
                                        &item.designators[1..],
                                        &item.init,
                                    ) {
                                        Ok(Some(updated_ty)) => slot_tys[pos] = updated_ty,
                                        Ok(None) => {}
                                        Err(()) => {
                                            structured_ok = false;
                                            break;
                                        }
                                    }
                                    cursor = pos + 1;
                                    i += 1;
                                    continue;
                                } else {
                                    structured_ok = false;
                                    break;
                                }
                            }
                            if cursor < fields.len() {
                                let fc_ty = rec.fields[cursor].ty;
                                let fs_ty = fields[cursor];
                                let f_is_agg = matches!(
                                    self.checked.types.get(fc_ty).kind,
                                    CTypeKind::Array { .. } | CTypeKind::Record(_)
                                );
                                let (ft, fi) = if f_is_agg
                                    && matches!(&item.init, Initializer::Expr(_))
                                    && !Self::is_compound_literal_init(&item.init)
                                {
                                    self.lower_global_init_from_slice(fc_ty, fs_ty, items, &mut i)
                                } else {
                                    let res = self.lower_global_init(fc_ty, fs_ty, &item.init);
                                    i += 1;
                                    res
                                };
                                slot_tys[cursor] = ft;
                                slot_inits[cursor] = fi;
                            } else {
                                i += 1;
                            }
                            cursor += 1;
                        }
                        if structured_ok {
                            if let Some(res) = self.finalize_global_record_slots(
                                &rec, ssa_ty, &fields, slot_tys, slot_inits,
                            ) {
                                return res;
                            }
                        }
                    }
                }
                // Fallback byte buffer for unions/bitfields/packed/overlapping records WITH pointer reloc tracking.
                let mut buf = vec![0u8; rec.size as usize];
                let mut relocs: BTreeMap<usize, GlobalInit> = BTreeMap::new();
                self.fill_global_record_bytes(rid, 0, items, &mut buf, &mut relocs);
                self.finalize_global_bytes_with_relocs(buf, relocs)
            }
            (CTypeKind::Ptr(_), Initializer::Expr(e)) => (ssa_ty, self.lower_global_ptr_init(e)),
            (_, Initializer::Expr(e)) => {
                if matches!(self.checked.types.get(c_ty).kind, CTypeKind::Bool)
                    && ssa_ty == SsaTypeTable::I8
                {
                    // P1 #9: normalize global _Bool initializer (e.g. `_Bool g = 5;` -> 1).
                    let val = self
                        .eval_global_const_for_type(e, c_ty)
                        .map(|cv| u128::from(cv.is_nonzero()))
                        .unwrap_or(0);
                    return (
                        ssa_ty,
                        GlobalInit::Int {
                            ty: ssa_ty,
                            value: val,
                        },
                    );
                }
                if self.type_cache.is_int(ssa_ty) {
                    if let Some(bits) = self.type_cache.int_bits(ssa_ty) {
                        if let Some(cv) = self.eval_global_const_for_type(e, c_ty) {
                            let val = mask_to_bits(bits, cv.as_u128().unwrap_or(0));
                            return (
                                ssa_ty,
                                GlobalInit::Int {
                                    ty: ssa_ty,
                                    value: val,
                                },
                            );
                        }
                        if bits == u16::from(self.config.target.pointer_width) * 8
                            && let Some((sym, off)) = self.try_resolve_global_sym_offset(e)
                        {
                            return (ssa_ty, Self::symbol_addr_or_offset(sym, off));
                        }
                    }
                    (ssa_ty, GlobalInit::ZeroInit)
                } else if self.type_cache.is_float(ssa_ty) {
                    if self.type_cache.float_bits(ssa_ty) == Some(80) {
                        if let Some(bits) = self.eval_f80_bits(e) {
                            return (ssa_ty, GlobalInit::Float { ty: ssa_ty, bits });
                        }
                    } else if let Some(cv) = self.eval_global_const_for_type(e, c_ty) {
                        let f = cv.as_f64();
                        let bits = if ssa_ty == SsaTypeTable::F32 {
                            u128::from((f as f32).to_bits())
                        } else {
                            u128::from(f.to_bits())
                        };
                        return (ssa_ty, GlobalInit::Float { ty: ssa_ty, bits });
                    }
                    (ssa_ty, GlobalInit::ZeroInit)
                } else {
                    (ssa_ty, GlobalInit::ZeroInit)
                }
            }
            (_, Initializer::List(items, _)) => {
                if let Some(first) = items.first() {
                    self.lower_global_init(c_ty, ssa_ty, &first.init)
                } else {
                    (ssa_ty, GlobalInit::ZeroInit)
                }
            }
        }
    }

    fn finalize_global_array_slots(
        &mut self,
        elem: CTypeId,
        elem_ssa: SsaTypeId,
        mut slot_tys: Vec<SsaTypeId>,
        mut slots: Vec<GlobalInit>,
    ) -> Option<(SsaTypeId, GlobalInit)> {
        if elem_ssa == SsaTypeTable::I8
            && slot_tys.iter().all(|&t| t == elem_ssa)
            && slots.iter().all(|s| {
                matches!(s, GlobalInit::ZeroInit)
                    || matches!(s, GlobalInit::Int { ty, .. } if *ty == SsaTypeTable::I8)
            })
        {
            let bytes: Vec<u8> = slots
                .into_iter()
                .map(|s| match s {
                    GlobalInit::Int { value, .. } => (value & 0xff) as u8,
                    _ => 0,
                })
                .collect();
            let ty = self.intern_type(SsaType::Array {
                elem: SsaTypeTable::I8,
                len: bytes.len() as u64,
            });
            return Some((ty, GlobalInit::Bytes(bytes)));
        }
        if slot_tys.iter().all(|&t| t == elem_ssa) {
            let ty = self.intern_type(SsaType::Array {
                elem: elem_ssa,
                len: slots.len() as u64,
            });
            return Some((ty, GlobalInit::Aggregate(slots)));
        }
        let elem_sz = self.c_sizeof(elem);
        let mut non_zero_ty: Option<SsaTypeId> = None;
        let mut uniform_non_zero = true;
        for (&st, si) in slot_tys.iter().zip(slots.iter()) {
            if !matches!(si, GlobalInit::ZeroInit) {
                if let Some(sz) = self.type_cache.size_of(&self.config.target, st)
                    && sz > elem_sz
                {
                    return None;
                }
                match non_zero_ty {
                    None => non_zero_ty = Some(st),
                    Some(prev) if prev != st => {
                        uniform_non_zero = false;
                        break;
                    }
                    Some(_) => {}
                }
            }
        }
        if uniform_non_zero {
            if let Some(eff_ty) = non_zero_ty {
                if self.type_cache.size_of(&self.config.target, eff_ty) == Some(elem_sz) {
                    let ty = self.intern_type(SsaType::Array {
                        elem: eff_ty,
                        len: slots.len() as u64,
                    });
                    return Some((ty, GlobalInit::Aggregate(slots)));
                }
            }
        }
        for (st, si) in slot_tys.iter_mut().zip(slots.iter_mut()) {
            if matches!(si, GlobalInit::ZeroInit) {
                *st = self.intern_type(SsaType::Array {
                    elem: SsaTypeTable::I8,
                    len: elem_sz,
                });
            } else if let Some(sz) = self.type_cache.size_of(&self.config.target, *st) {
                if sz > elem_sz {
                    return None;
                }
                if sz < elem_sz {
                    let pad_ty = self.intern_type(SsaType::Array {
                        elem: SsaTypeTable::I8,
                        len: elem_sz - sz,
                    });
                    let orig_ty = *st;
                    let orig_init = std::mem::replace(si, GlobalInit::ZeroInit);
                    *st = self.intern_type(SsaType::Struct {
                        name: None,
                        fields: vec![orig_ty, pad_ty],
                        packed: true,
                    });
                    *si = GlobalInit::Aggregate(vec![orig_init, GlobalInit::ZeroInit]);
                }
            }
        }
        let ty = self.intern_type(SsaType::Struct {
            name: None,
            fields: slot_tys,
            packed: true,
        });
        Some((ty, GlobalInit::Aggregate(slots)))
    }

    fn finalize_global_record_slots(
        &mut self,
        rec: &crate::c_v2::types::RecordInfo,
        ssa_ty: SsaTypeId,
        orig_fields: &[SsaTypeId],
        slot_tys: Vec<SsaTypeId>,
        slot_inits: Vec<GlobalInit>,
    ) -> Option<(SsaTypeId, GlobalInit)> {
        if slot_tys == orig_fields {
            return Some((ssa_ty, GlobalInit::Aggregate(slot_inits)));
        }
        let total_sz = rec.size as usize;
        let mut packed_fields = Vec::new();
        let mut packed_inits = Vec::new();
        let mut cur_off = 0usize;
        for (pos, (ft, fi)) in slot_tys.into_iter().zip(slot_inits).enumerate() {
            let foff = rec.fields[pos].byte_offset as usize;
            if foff < cur_off {
                return None;
            }
            if foff > cur_off {
                let pad_ty = self.intern_type(SsaType::Array {
                    elem: SsaTypeTable::I8,
                    len: (foff - cur_off) as u64,
                });
                packed_fields.push(pad_ty);
                packed_inits.push(GlobalInit::ZeroInit);
                cur_off = foff;
            }
            let expected_sz = self.c_sizeof(rec.fields[pos].ty);
            let is_fam = pos + 1 == rec.fields.len()
                && matches!(
                    self.checked.types.get(rec.fields[pos].ty).kind,
                    CTypeKind::Array {
                        len: None | Some(0),
                        ..
                    }
                );
            if !is_fam && foff.saturating_add(expected_sz as usize) > total_sz {
                return None;
            }
            let lowered_sz = self.type_cache.size_of(&self.config.target, ft);
            if !is_fam
                && let Some(lsz) = lowered_sz
                && lsz > expected_sz
            {
                return None;
            }
            if matches!(fi, GlobalInit::ZeroInit) {
                let zsz = if is_fam {
                    lowered_sz.unwrap_or(expected_sz)
                } else {
                    expected_sz
                };
                if zsz > 0 {
                    let zero_ty = self.intern_type(SsaType::Array {
                        elem: SsaTypeTable::I8,
                        len: zsz,
                    });
                    packed_fields.push(zero_ty);
                    packed_inits.push(GlobalInit::ZeroInit);
                    cur_off += zsz as usize;
                }
            } else {
                let actual_sz = lowered_sz.unwrap_or(expected_sz);
                packed_fields.push(ft);
                packed_inits.push(fi);
                cur_off += actual_sz as usize;
                if actual_sz < expected_sz {
                    let pad_ty = self.intern_type(SsaType::Array {
                        elem: SsaTypeTable::I8,
                        len: expected_sz - actual_sz,
                    });
                    packed_fields.push(pad_ty);
                    packed_inits.push(GlobalInit::ZeroInit);
                    cur_off += (expected_sz - actual_sz) as usize;
                }
            }
        }
        if cur_off < total_sz {
            let pad_ty = self.intern_type(SsaType::Array {
                elem: SsaTypeTable::I8,
                len: (total_sz - cur_off) as u64,
            });
            packed_fields.push(pad_ty);
            packed_inits.push(GlobalInit::ZeroInit);
        }
        let packed_ty = self.intern_type(SsaType::Struct {
            name: None,
            fields: packed_fields,
            packed: true,
        });
        Some((packed_ty, GlobalInit::Aggregate(packed_inits)))
    }

    fn apply_global_designators(
        &mut self,
        slot: &mut GlobalInit,
        c_ty: CTypeId,
        ssa_ty: SsaTypeId,
        desigs: &[Designator],
        init: &Initializer,
    ) -> Result<Option<SsaTypeId>, ()> {
        let Some((first, rest)) = desigs.split_first() else {
            let (eff_ty, gi) = self.lower_global_init(c_ty, ssa_ty, init);
            *slot = gi;
            return Ok(Some(eff_ty));
        };
        match (self.checked.types.get(c_ty).kind.clone(), first) {
            (CTypeKind::Array { elem, len }, Designator::Index(idx_e, _)) => {
                let idx = self
                    .eval_const_expr(idx_e)
                    .and_then(|v| v.as_u64())
                    .unwrap_or(0) as usize;
                let n = len.unwrap_or(idx as u64 + 1) as usize;
                let elem_ssa = self.lower_value_type(elem);
                if !matches!(slot, GlobalInit::Aggregate(_)) {
                    *slot = GlobalInit::Aggregate(vec![GlobalInit::ZeroInit; n]);
                }
                if let GlobalInit::Aggregate(items) = slot {
                    if idx >= items.len() {
                        items.resize(idx + 1, GlobalInit::ZeroInit);
                    }
                    if let Some(t) =
                        self.apply_global_designators(&mut items[idx], elem, elem_ssa, rest, init)?
                    {
                        if t != elem_ssa {
                            return Err(());
                        }
                    }
                }
                Ok(None)
            }
            (CTypeKind::Array { elem, len }, Designator::IndexRange(lo_e, hi_e, _)) => {
                let lo = self
                    .eval_const_expr(lo_e)
                    .and_then(|v| v.as_u64())
                    .unwrap_or(0) as usize;
                let hi = self
                    .eval_const_expr(hi_e)
                    .and_then(|v| v.as_u64())
                    .unwrap_or(lo as u64) as usize;
                let n = len.unwrap_or(hi as u64 + 1) as usize;
                let elem_ssa = self.lower_value_type(elem);
                if !matches!(slot, GlobalInit::Aggregate(_)) {
                    *slot = GlobalInit::Aggregate(vec![GlobalInit::ZeroInit; n]);
                }
                if let GlobalInit::Aggregate(items) = slot {
                    let end = hi.min(items.len().saturating_sub(1));
                    if lo <= end {
                        for item in &mut items[lo..=end] {
                            if let Some(t) =
                                self.apply_global_designators(item, elem, elem_ssa, rest, init)?
                            {
                                if t != elem_ssa {
                                    return Err(());
                                }
                            }
                        }
                    }
                }
                Ok(None)
            }
            (CTypeKind::Record(rid), Designator::Field(fname, _)) => {
                let rec = self.checked.types.record(rid).clone();
                if let Some(SsaType::Struct { fields, .. }) = self.type_cache.get(ssa_ty).cloned() {
                    if fields.len() == rec.fields.len()
                        && rec.kind != RecordKind::Union
                        && !rec.fields.iter().any(|f| f.bit_width.is_some())
                    {
                        if let Some(pos) = rec
                            .fields
                            .iter()
                            .position(|f| f.name.as_deref() == Some(fname.as_str()))
                        {
                            if !matches!(slot, GlobalInit::Aggregate(_)) {
                                let zeros: Vec<GlobalInit> = fields
                                    .iter()
                                    .zip(rec.fields.iter())
                                    .map(|(&fs, f)| self.zero_global_init_for(f.ty, fs))
                                    .collect();
                                *slot = GlobalInit::Aggregate(zeros);
                            }
                            if let GlobalInit::Aggregate(items) = slot {
                                let fc_ty = rec.fields[pos].ty;
                                let fs_ty = fields[pos];
                                if let Some(t) = self.apply_global_designators(
                                    &mut items[pos],
                                    fc_ty,
                                    fs_ty,
                                    rest,
                                    init,
                                )? {
                                    if t != fs_ty {
                                        return Err(());
                                    }
                                }
                            }
                            return Ok(None);
                        }
                    }
                }
                Err(())
            }
            _ => Err(()),
        }
    }

    fn lower_global_init_from_slice(
        &mut self,
        c_ty: CTypeId,
        ssa_ty: SsaTypeId,
        items: &[InitItem],
        idx: &mut usize,
    ) -> (SsaTypeId, GlobalInit) {
        if *idx >= items.len() {
            return (ssa_ty, GlobalInit::ZeroInit);
        }
        let kind = self.checked.types.get(c_ty).kind.clone();
        match kind {
            CTypeKind::Array { elem, len } => {
                if let Some(str_e) = Self::try_unwrap_global_str_init(&items[*idx].init) {
                    let elem_kind = self.checked.types.get(elem).kind.clone();
                    if matches!(
                        elem_kind,
                        CTypeKind::Char
                            | CTypeKind::SChar
                            | CTypeKind::UChar
                            | CTypeKind::Short
                            | CTypeKind::UShort
                            | CTypeKind::Int
                            | CTypeKind::UInt
                    ) {
                        let res = self.lower_global_string_init(elem, len, str_e);
                        *idx += 1;
                        return res;
                    }
                }
                let n = len.unwrap_or(0) as usize;
                let elem_ssa = self.lower_value_type(elem);
                let elem_is_agg = matches!(
                    self.checked.types.get(elem).kind,
                    CTypeKind::Array { .. } | CTypeKind::Record(_)
                );
                let start_idx = *idx;
                let mut slots = vec![GlobalInit::ZeroInit; n];
                let mut slot_tys = vec![elem_ssa; n];
                for k in 0..n {
                    if *idx >= items.len() || !items[*idx].designators.is_empty() {
                        break;
                    }
                    let (st, si) = if elem_is_agg
                        && matches!(&items[*idx].init, Initializer::Expr(_))
                        && !Self::is_compound_literal_init(&items[*idx].init)
                    {
                        self.lower_global_init_from_slice(elem, elem_ssa, items, idx)
                    } else {
                        let res = self.lower_global_init(elem, elem_ssa, &items[*idx].init);
                        *idx += 1;
                        res
                    };
                    slot_tys[k] = st;
                    slots[k] = si;
                }
                match self.finalize_global_array_slots(elem, elem_ssa, slot_tys, slots) {
                    Some(res) => res,
                    None => {
                        let total = n.saturating_mul(self.c_sizeof(elem) as usize);
                        let mut buf = vec![0u8; total];
                        let mut relocs: BTreeMap<usize, GlobalInit> = BTreeMap::new();
                        if start_idx < *idx {
                            let list = Initializer::List(
                                items[start_idx..*idx].to_vec(),
                                items[start_idx].span.clone(),
                            );
                            self.fill_global_array_bytes(
                                elem,
                                Some(n as u64),
                                0,
                                &list,
                                &mut buf,
                                &mut relocs,
                            );
                        }
                        self.finalize_global_bytes_with_relocs(buf, relocs)
                    }
                }
            }
            CTypeKind::Record(rid) => {
                let rec = self.checked.types.record(rid).clone();
                if let Some(SsaType::Struct { fields, .. }) = self.type_cache.get(ssa_ty).cloned() {
                    if fields.len() == rec.fields.len()
                        && rec.kind != RecordKind::Union
                        && !rec.fields.iter().any(|f| f.bit_width.is_some())
                    {
                        let start_idx = *idx;
                        let mut slots = vec![GlobalInit::ZeroInit; fields.len()];
                        let mut slot_tys = fields.clone();
                        for (pos, f) in rec.fields.iter().enumerate() {
                            if *idx >= items.len() || !items[*idx].designators.is_empty() {
                                break;
                            }
                            let fs_ty = fields[pos];
                            let f_is_agg = matches!(
                                self.checked.types.get(f.ty).kind,
                                CTypeKind::Array { .. } | CTypeKind::Record(_)
                            );
                            let (ft, fi) = if f_is_agg
                                && matches!(&items[*idx].init, Initializer::Expr(_))
                                && !Self::is_compound_literal_init(&items[*idx].init)
                            {
                                self.lower_global_init_from_slice(f.ty, fs_ty, items, idx)
                            } else {
                                let res = self.lower_global_init(f.ty, fs_ty, &items[*idx].init);
                                *idx += 1;
                                res
                            };
                            slot_tys[pos] = ft;
                            slots[pos] = fi;
                        }
                        if let Some(res) = self
                            .finalize_global_record_slots(&rec, ssa_ty, &fields, slot_tys, slots)
                        {
                            return res;
                        }
                        let mut buf = vec![0u8; rec.size as usize];
                        let mut relocs: BTreeMap<usize, GlobalInit> = BTreeMap::new();
                        self.fill_global_record_bytes(
                            rid,
                            0,
                            &items[start_idx..*idx],
                            &mut buf,
                            &mut relocs,
                        );
                        return self.finalize_global_bytes_with_relocs(buf, relocs);
                    }
                }
                let res = self.lower_global_init(c_ty, ssa_ty, &items[*idx].init);
                *idx += 1;
                res
            }
            _ => {
                let res = self.lower_global_init(c_ty, ssa_ty, &items[*idx].init);
                *idx += 1;
                res
            }
        }
    }

    fn fill_global_designator_bytes(
        &mut self,
        c_ty: CTypeId,
        off: usize,
        desigs: &[Designator],
        init: &Initializer,
        buf: &mut Vec<u8>,
        relocs: &mut BTreeMap<usize, GlobalInit>,
    ) {
        let Some((first, rest)) = desigs.split_first() else {
            self.fill_global_value_bytes(c_ty, off, init, buf, relocs);
            return;
        };
        match (self.checked.types.get(c_ty).kind.clone(), first) {
            (CTypeKind::Record(rid), Designator::Field(fname, _)) => {
                let rec = self.checked.types.record(rid).clone();
                let found = rec
                    .fields
                    .iter()
                    .find(|f| f.name.as_deref() == Some(fname.as_str()))
                    .cloned()
                    .or_else(|| {
                        self.checked.types.lookup_field(rid, fname).map(|fl| {
                            crate::c_v2::types::FieldInfo {
                                name: None,
                                ty: fl.ty,
                                byte_offset: fl.byte_offset,
                                bit_offset: fl.bit_offset,
                                bit_width: fl.bit_width,
                                storage_unit_bytes: fl.storage_unit_bytes,
                            }
                        })
                    });
                if let Some(f) = found {
                    let foff = off + f.byte_offset as usize;
                    if rest.is_empty() {
                        self.fill_global_field_bytes(&f, foff, init, buf, relocs);
                    } else {
                        self.fill_global_designator_bytes(f.ty, foff, rest, init, buf, relocs);
                    }
                }
            }
            (CTypeKind::Array { elem, len }, Designator::Index(idx_e, _)) => {
                let elem_sz = self.c_sizeof(elem) as usize;
                let idx = self
                    .eval_const_expr(idx_e)
                    .and_then(|v| v.as_u64())
                    .unwrap_or(0) as usize;
                let is_fam = len.is_none() || len == Some(0);
                if elem_sz > 0 && (is_fam || len.is_none_or(|l| (idx as u64) < l)) {
                    let eoff = off + idx.saturating_mul(elem_sz);
                    let needed = eoff.saturating_add(elem_sz);
                    if is_fam
                        && needed > buf.len()
                        && !self.try_resize_global_buf(buf, needed, &idx_e.span)
                    {
                        return;
                    }
                    if eoff < buf.len() {
                        self.fill_global_designator_bytes(elem, eoff, rest, init, buf, relocs);
                    }
                }
            }
            (CTypeKind::Array { elem, len }, Designator::IndexRange(lo_e, hi_e, _)) => {
                let elem_sz = self.c_sizeof(elem) as usize;
                let lo = self
                    .eval_const_expr(lo_e)
                    .and_then(|v| v.as_u64())
                    .unwrap_or(0) as usize;
                let hi = self
                    .eval_const_expr(hi_e)
                    .and_then(|v| v.as_u64())
                    .unwrap_or(lo as u64) as usize;
                let is_fam = len.is_none() || len == Some(0);
                let max_k = match len {
                    Some(l) if l > 0 => l as usize,
                    _ => hi.saturating_add(1),
                };
                if elem_sz > 0 {
                    for k in lo..=hi.min(max_k.saturating_sub(1)) {
                        let eoff = off + k.saturating_mul(elem_sz);
                        let needed = eoff.saturating_add(elem_sz);
                        if is_fam
                            && needed > buf.len()
                            && !self.try_resize_global_buf(buf, needed, &hi_e.span)
                        {
                            break;
                        }
                        if eoff >= buf.len() {
                            break;
                        }
                        self.fill_global_designator_bytes(elem, eoff, rest, init, buf, relocs);
                    }
                }
            }
            _ => self.fill_global_value_bytes(c_ty, off, init, buf, relocs),
        }
    }

    fn fill_global_field_bytes(
        &mut self,
        f: &crate::c_v2::types::FieldInfo,
        off: usize,
        init: &Initializer,
        buf: &mut Vec<u8>,
        relocs: &mut BTreeMap<usize, GlobalInit>,
    ) {
        let big_endian = self.config.target.endianness == "big";
        let ptr_w = usize::from(self.config.target.pointer_width).max(4);
        if let Some(bw) = f.bit_width {
            if let Initializer::Expr(e) = init {
                if let Some(cv) = self.eval_global_const_for_type(e, f.ty) {
                    let bit_off = f.bit_offset.unwrap_or(0) as usize;
                    let byte_start = off + bit_off / 8;
                    let byte_end = off + (bit_off + bw as usize).div_ceil(8);
                    relocs.retain(|&roff, _| roff + ptr_w <= byte_start || byte_end <= roff);
                    write_bitfield_const(
                        buf,
                        off,
                        f.bit_offset.unwrap_or(0),
                        bw,
                        cv.as_u128().unwrap_or(0),
                        big_endian,
                    );
                }
            }
        } else {
            self.fill_global_value_bytes(f.ty, off, init, buf, relocs);
        }
    }

    fn fill_global_value_bytes(
        &mut self,
        c_ty: CTypeId,
        off: usize,
        init: &Initializer,
        buf: &mut Vec<u8>,
        relocs: &mut BTreeMap<usize, GlobalInit>,
    ) {
        let big_endian = self.config.target.endianness == "big";
        let ptr_w = usize::from(self.config.target.pointer_width).max(4);
        let kind = self.checked.types.get(c_ty).kind.clone();
        if matches!(kind, CTypeKind::Record(_) | CTypeKind::Array { .. })
            && let Initializer::Expr(e) = init
            && let ExprKind::CompoundLiteral(_, inner_init) = &unwrap_paren(e).kind
        {
            return self.fill_global_value_bytes(c_ty, off, inner_init, buf, relocs);
        }
        match (kind, init) {
            (CTypeKind::Ptr(_), Initializer::Expr(e)) => {
                let gi = self.lower_global_ptr_init(e);
                // Clear overlapping relocs (e.g. union overwriting another pointer).
                relocs.retain(|&roff, _| roff + ptr_w <= off || off + ptr_w <= roff);
                if matches!(
                    gi,
                    GlobalInit::SymbolAddr(_) | GlobalInit::SymbolOffset { .. }
                ) {
                    relocs.insert(off, gi);
                } else if let GlobalInit::Int { value, .. } = gi {
                    let mask = if ptr_w >= 16 {
                        u128::MAX
                    } else {
                        (1u128 << (ptr_w * 8)) - 1
                    };
                    let v = value & mask;
                    if off < buf.len() {
                        let n = ptr_w.min(buf.len() - off);
                        let bytes = if big_endian {
                            v.to_be_bytes()
                        } else {
                            v.to_le_bytes()
                        };
                        if big_endian {
                            buf[off..off + n].copy_from_slice(&bytes[16 - n..]);
                        } else {
                            buf[off..off + n].copy_from_slice(&bytes[..n]);
                        }
                    }
                } else if let Some(cv) = self.eval_const_expr(e) {
                    write_scalar_const_bytes(
                        buf,
                        off,
                        ptr_w,
                        c_ty,
                        cv,
                        &self.checked.types,
                        big_endian,
                    );
                }
            }
            (CTypeKind::Record(sub_rid), Initializer::List(sub_items, _)) => {
                self.fill_global_record_bytes(sub_rid, off, sub_items, buf, relocs);
            }
            (CTypeKind::Array { elem, len }, sub_init) => {
                self.fill_global_array_bytes(elem, len, off, sub_init, buf, relocs);
            }
            (CTypeKind::LongDouble, Initializer::Expr(e)) if self.uses_f80() => {
                let sz = self.c_sizeof(c_ty) as usize;
                let end = (off + sz).min(buf.len());
                relocs.retain(|&roff, _| roff + ptr_w <= off || end <= roff);
                if off < end {
                    buf[off..end].fill(0);
                }
                if let Some(bits) = self.eval_f80_bits(e) {
                    let copy = sz.min(10).min(end.saturating_sub(off));
                    if copy > 0 {
                        let le = bits.to_le_bytes();
                        if big_endian {
                            for i in 0..copy {
                                buf[off + i] = le[9 - i];
                            }
                        } else {
                            buf[off..off + copy].copy_from_slice(&le[..copy]);
                        }
                    }
                }
            }
            (_, Initializer::Expr(e)) => {
                if let Some(cv) = self.eval_global_const_for_type(e, c_ty) {
                    let sz = self.c_sizeof(c_ty) as usize;
                    relocs.retain(|&roff, _| roff + ptr_w <= off || off + sz <= roff);
                    write_scalar_const_bytes(
                        buf,
                        off,
                        sz,
                        c_ty,
                        cv,
                        &self.checked.types,
                        big_endian,
                    );
                } else if self.checked.types.is_int(c_ty)
                    && self.c_sizeof(c_ty) as usize == ptr_w
                    && let Some((sym, sym_off)) = self.try_resolve_global_sym_offset(e)
                {
                    relocs.retain(|&roff, _| roff + ptr_w <= off || off + ptr_w <= roff);
                    relocs.insert(off, Self::symbol_addr_or_offset(sym, sym_off));
                }
            }
            _ => {}
        }
    }

    fn fill_global_record_bytes(
        &mut self,
        rid: RecordId,
        base_off: usize,
        items: &[InitItem],
        buf: &mut Vec<u8>,
        relocs: &mut BTreeMap<usize, GlobalInit>,
    ) {
        let rec = self.checked.types.record(rid).clone();
        let mut cursor = 0usize;
        for item in items {
            if let Some(Designator::Field(fname, _)) = item.designators.first() {
                if let Some(pos) = rec
                    .fields
                    .iter()
                    .position(|f| f.name.as_deref() == Some(fname.as_str()))
                {
                    cursor = pos;
                } else if let Some(fl) = self.checked.types.lookup_field(rid, fname) {
                    let off = base_off + fl.byte_offset as usize;
                    if item.designators.len() > 1 {
                        self.fill_global_designator_bytes(
                            fl.ty,
                            off,
                            &item.designators[1..],
                            &item.init,
                            buf,
                            relocs,
                        );
                    } else {
                        let fi = crate::c_v2::types::FieldInfo {
                            name: None,
                            ty: fl.ty,
                            byte_offset: fl.byte_offset,
                            bit_offset: fl.bit_offset,
                            bit_width: fl.bit_width,
                            storage_unit_bytes: fl.storage_unit_bytes,
                        };
                        self.fill_global_field_bytes(&fi, off, &item.init, buf, relocs);
                    }
                    if let Some(&first_idx) = fl.path.first() {
                        cursor = first_idx + 1;
                    }
                    continue;
                }
            }
            if let Some(f) = rec.fields.get(cursor) {
                let off = base_off + f.byte_offset as usize;
                if item.designators.len() > 1 {
                    self.fill_global_designator_bytes(
                        f.ty,
                        off,
                        &item.designators[1..],
                        &item.init,
                        buf,
                        relocs,
                    );
                } else {
                    self.fill_global_field_bytes(f, off, &item.init, buf, relocs);
                }
            }
            cursor += 1;
        }
    }

    fn fill_global_array_bytes(
        &mut self,
        elem: CTypeId,
        len: Option<u64>,
        base_off: usize,
        init: &Initializer,
        buf: &mut Vec<u8>,
        relocs: &mut BTreeMap<usize, GlobalInit>,
    ) {
        let big_endian = self.config.target.endianness == "big";
        let ptr_w = usize::from(self.config.target.pointer_width).max(4);
        let elem_sz = self.c_sizeof(elem) as usize;
        if elem_sz == 0 {
            return;
        }
        let is_fam = len.is_none() || len == Some(0);
        let elem_kind = self.checked.types.get(elem).kind.clone();
        if matches!(
            elem_kind,
            CTypeKind::Char
                | CTypeKind::SChar
                | CTypeKind::UChar
                | CTypeKind::Short
                | CTypeKind::UShort
                | CTypeKind::Int
                | CTypeKind::UInt
        ) {
            if let Some(str_e) = Self::try_unwrap_global_str_init(init) {
                if let ExprKind::Str(parts) = &str_e.kind {
                    let (bytes, prefix) = concat_string_lits(parts);
                    let encoded =
                        encode_c_string_bytes(&bytes, prefix, &self.checked.types, big_endian);
                    if is_fam {
                        let needed = base_off.saturating_add(encoded.len());
                        if needed > buf.len()
                            && !self.try_resize_global_buf(buf, needed, &str_e.span)
                        {
                            return;
                        }
                    }
                    let max_bytes = match len {
                        Some(l) if l > 0 => (l as usize).saturating_mul(elem_sz),
                        _ => buf.len().saturating_sub(base_off),
                    };
                    let end = (base_off + max_bytes).min(buf.len());
                    relocs.retain(|&roff, _| roff + ptr_w <= base_off || end <= roff);
                    let copy_len = encoded.len().min(end.saturating_sub(base_off));
                    buf[base_off..base_off + copy_len].copy_from_slice(&encoded[..copy_len]);
                    return;
                }
            }
        }
        let Initializer::List(items, list_span) = init else {
            return;
        };
        let n = match len {
            Some(l) if l > 0 => l as usize,
            _ => self.compute_global_array_len(items, elem),
        };
        if is_fam {
            let needed = base_off.saturating_add(n.saturating_mul(elem_sz));
            if needed > buf.len() && !self.try_resize_global_buf(buf, needed, list_span) {
                return;
            }
        }
        let mut cursor = 0usize;
        for item in items {
            let (start, end) = if !item.designators.is_empty() {
                self.eval_array_designator_range(item, cursor, n)
            } else {
                (cursor, cursor)
            };
            let end_excl = end.saturating_add(1).min(n);
            for k in start..end_excl {
                let off = base_off + k * elem_sz;
                if off >= buf.len() {
                    break;
                }
                if item.designators.len() > 1 {
                    self.fill_global_designator_bytes(
                        elem,
                        off,
                        &item.designators[1..],
                        &item.init,
                        buf,
                        relocs,
                    );
                } else {
                    self.fill_global_value_bytes(elem, off, &item.init, buf, relocs);
                }
            }
            cursor = end.saturating_add(1);
        }
    }

    fn finalize_global_bytes_with_relocs(
        &mut self,
        buf: Vec<u8>,
        relocs: BTreeMap<usize, GlobalInit>,
    ) -> (SsaTypeId, GlobalInit) {
        if relocs.is_empty() {
            let ty = self.intern_type(SsaType::Array {
                elem: SsaTypeTable::I8,
                len: buf.len() as u64,
            });
            return (ty, GlobalInit::Bytes(buf));
        }
        let ptr_w = usize::from(self.config.target.pointer_width).max(4);
        let mut fields = Vec::new();
        let mut inits = Vec::new();
        let mut pos = 0usize;
        for (roff, rinit) in relocs {
            if roff < pos || roff + ptr_w > buf.len() {
                continue;
            }
            if roff > pos {
                let slice = buf[pos..roff].to_vec();
                let gap_ty = self.intern_type(SsaType::Array {
                    elem: SsaTypeTable::I8,
                    len: slice.len() as u64,
                });
                fields.push(gap_ty);
                inits.push(GlobalInit::Bytes(slice));
            }
            fields.push(SsaTypeTable::PTR);
            inits.push(rinit);
            pos = roff + ptr_w;
        }
        if pos < buf.len() {
            let tail = buf[pos..].to_vec();
            let tail_ty = self.intern_type(SsaType::Array {
                elem: SsaTypeTable::I8,
                len: tail.len() as u64,
            });
            fields.push(tail_ty);
            inits.push(GlobalInit::Bytes(tail));
        }
        let ty = self.intern_type(SsaType::Struct {
            name: None,
            fields,
            packed: true,
        });
        (ty, GlobalInit::Aggregate(inits))
    }

    fn symbol_addr_or_offset(sym: SymbolRef, offset: i64) -> GlobalInit {
        if offset == 0 {
            GlobalInit::SymbolAddr(sym)
        } else {
            GlobalInit::SymbolOffset { sym, offset }
        }
    }

    fn emit_global_init_error(&mut self, msg: impl Into<String>, span: &SourceSpan) {
        self.diagnostics.push_boxed(type_error(
            "E-C-INIT",
            msg,
            span.clone(),
            "use a constant address expression with a statically computable byte offset",
        ));
    }

    fn try_resize_global_buf(
        &mut self,
        buf: &mut Vec<u8>,
        needed: usize,
        span: &SourceSpan,
    ) -> bool {
        const MAX_GLOBAL_FAM_INIT_BYTES: usize = 64 * 1024 * 1024;
        if needed > MAX_GLOBAL_FAM_INIT_BYTES {
            self.emit_global_init_error(
                format!(
                    "global flexible-array initializer exceeds {MAX_GLOBAL_FAM_INIT_BYTES}-byte limit ({needed} bytes)"
                ),
                span,
            );
            return false;
        }
        if needed > buf.len() {
            buf.resize(needed, 0);
        }
        true
    }

    fn intern_compound_literal_global(&mut self, e: &Expr) -> Option<GlobalId> {
        let ExprKind::CompoundLiteral(_tn, init) = &e.kind else {
            return None;
        };
        let c_ty = self.checked.expr_type(e.expr_id);
        let ssa_ty = self.lower_value_type(c_ty);
        let align = self.c_alignof(c_ty);
        let is_const = self.checked.types.get(c_ty).is_const;
        let (eff_ty, ginit) = self.lower_global_init(c_ty, ssa_ty, init);
        let name = format!(".compound.{}", self.next_static_id);
        self.next_static_id += 1;
        let gid = self.mb.add_global(GlobalData {
            name,
            ty: eff_ty,
            linkage: Linkage::Internal,
            is_const,
            align,
            section: None,
            init: ginit,
            span: Some(e.span.clone()),
        });
        self.global_types.insert(gid, eff_ty);
        Some(gid)
    }

    fn ptr_or_array_elem_ty(&self, ty: CTypeId) -> Option<(CTypeId, bool)> {
        match self.checked.types.get(ty).kind {
            CTypeKind::Ptr(elem) => Some((elem, false)),
            CTypeKind::Array { elem, .. } => Some((elem, true)),
            _ => None,
        }
    }

    fn global_elem_stride(&self, elem_ty: CTypeId) -> u64 {
        if matches!(
            self.checked.types.get(elem_ty).kind,
            CTypeKind::Void | CTypeKind::Func { .. }
        ) {
            1
        } else {
            self.c_sizeof(elem_ty)
        }
    }

    fn checked_offset_add(&mut self, base: i64, delta: i128, span: &SourceSpan) -> Result<i64, ()> {
        let total = i128::from(base).checked_add(delta);
        if let Some(off) = total.and_then(|v| i64::try_from(v).ok()) {
            Ok(off)
        } else {
            self.emit_global_init_error("global initializer byte offset overflows i64", span);
            Err(())
        }
    }

    fn resolve_global_field_offset(
        &mut self,
        sym: SymbolRef,
        base_off: i64,
        rec_ty: CTypeId,
        field: &str,
        span: &SourceSpan,
    ) -> Result<(SymbolRef, i64), ()> {
        let Some(rid) = self.c_is_record(rec_ty) else {
            self.emit_global_init_error(
                format!(
                    "cannot resolve member `.{field}` on non-record type in global initializer"
                ),
                span,
            );
            return Err(());
        };
        let Some(found) = self.checked.types.lookup_field(rid, field) else {
            self.emit_global_init_error(
                format!("unknown field `.{field}` in global initializer"),
                span,
            );
            return Err(());
        };
        let off = self.checked_offset_add(base_off, i128::from(found.byte_offset), span)?;
        Ok((sym, off))
    }

    fn resolve_global_addr(&mut self, e: &Expr) -> Result<(SymbolRef, i64), ()> {
        match &e.kind {
            ExprKind::Paren(inner) => self.resolve_global_addr(inner),
            ExprKind::CompoundLiteral(..) => {
                let Some(gid) = self.intern_compound_literal_global(e) else {
                    self.emit_global_init_error(
                        "failed to materialize compound literal in global initializer",
                        &e.span,
                    );
                    return Err(());
                };
                Ok((SymbolRef::Global(gid), 0))
            }
            ExprKind::Ident(_) => {
                if let Some(sym_ref) = self.resolve_expr_sym_ref(e) {
                    Ok((sym_ref, 0))
                } else {
                    self.emit_global_init_error(
                        "unresolved symbol in global address initializer",
                        &e.span,
                    );
                    Err(())
                }
            }
            ExprKind::Member(obj, field) => {
                let (sym, base_off) = self.resolve_global_addr(obj)?;
                let obj_ty = self.checked.expr_type(obj.expr_id);
                self.resolve_global_field_offset(sym, base_off, obj_ty, field, &e.span)
            }
            ExprKind::PtrMember(obj, field) => {
                let (sym, base_off) = self.resolve_global_ptr_offset(obj)?;
                let ptr_ty = self.checked.expr_type(obj.expr_id);
                let Some((elem_ty, _)) = self.ptr_or_array_elem_ty(ptr_ty) else {
                    self.emit_global_init_error(
                        format!("cannot resolve `->{field}` on non-pointer in global initializer"),
                        &e.span,
                    );
                    return Err(());
                };
                self.resolve_global_field_offset(sym, base_off, elem_ty, field, &e.span)
            }
            ExprKind::Index(obj, idx) => {
                let obj_ty = self.checked.expr_type(obj.expr_id);
                let idx_ty = self.checked.expr_type(idx.expr_id);
                let (base_expr, idx_expr, elem_ty, is_array) =
                    if let Some((elem, is_arr)) = self.ptr_or_array_elem_ty(obj_ty) {
                        (obj.as_ref(), idx.as_ref(), elem, is_arr)
                    } else if let Some((elem, is_arr)) = self.ptr_or_array_elem_ty(idx_ty) {
                        (idx.as_ref(), obj.as_ref(), elem, is_arr)
                    } else {
                        self.emit_global_init_error(
                            "subscript base is neither array nor pointer in global initializer",
                            &e.span,
                        );
                        return Err(());
                    };
                let (sym, base_off) = if is_array {
                    self.resolve_global_addr(base_expr)?
                } else {
                    self.resolve_global_ptr_offset(base_expr)?
                };
                let Some(idx_val) = self.eval_const_expr(idx_expr).and_then(|v| v.as_i128()) else {
                    self.emit_global_init_error(
                        "non-constant subscript index in global initializer",
                        &idx_expr.span,
                    );
                    return Err(());
                };
                let stride = self.global_elem_stride(elem_ty);
                if stride == 0 {
                    self.emit_global_init_error(
                        "cannot compute element stride for subscript in global initializer",
                        &e.span,
                    );
                    return Err(());
                }
                let Some(delta) = idx_val.checked_mul(i128::from(stride)) else {
                    self.emit_global_init_error(
                        "subscript byte offset overflows in global initializer",
                        &e.span,
                    );
                    return Err(());
                };
                let off = self.checked_offset_add(base_off, delta, &e.span)?;
                Ok((sym, off))
            }
            ExprKind::Unary(UnaryOp::Deref, ptr) => self.resolve_global_ptr_offset(ptr),
            _ => {
                self.emit_global_init_error(
                    "cannot statically compute address offset in global initializer",
                    &e.span,
                );
                Err(())
            }
        }
    }

    fn try_resolve_global_addr(&mut self, e: &Expr) -> Option<(SymbolRef, i64)> {
        match &e.kind {
            ExprKind::Paren(inner) => self.try_resolve_global_addr(inner),
            ExprKind::Ident(_) => self.resolve_expr_sym_ref(e).map(|sym| (sym, 0)),
            ExprKind::Member(obj, field) => {
                let (sym, base_off) = self.try_resolve_global_addr(obj)?;
                let rid = self.c_is_record(self.checked.expr_type(obj.expr_id))?;
                let found = self.checked.types.lookup_field(rid, field)?;
                let off = i128::from(base_off)
                    .checked_add(i128::from(found.byte_offset))
                    .and_then(|v| i64::try_from(v).ok())?;
                Some((sym, off))
            }
            ExprKind::PtrMember(obj, field) => {
                let (sym, base_off) = self.try_resolve_global_sym_offset(obj)?;
                let (elem_ty, _) =
                    self.ptr_or_array_elem_ty(self.checked.expr_type(obj.expr_id))?;
                let rid = self.c_is_record(elem_ty)?;
                let found = self.checked.types.lookup_field(rid, field)?;
                let off = i128::from(base_off)
                    .checked_add(i128::from(found.byte_offset))
                    .and_then(|v| i64::try_from(v).ok())?;
                Some((sym, off))
            }
            ExprKind::Index(obj, idx) => {
                let obj_ty = self.checked.expr_type(obj.expr_id);
                let idx_ty = self.checked.expr_type(idx.expr_id);
                let (base_expr, idx_expr, elem_ty, is_array) =
                    if let Some((elem, is_arr)) = self.ptr_or_array_elem_ty(obj_ty) {
                        (obj.as_ref(), idx.as_ref(), elem, is_arr)
                    } else if let Some((elem, is_arr)) = self.ptr_or_array_elem_ty(idx_ty) {
                        (idx.as_ref(), obj.as_ref(), elem, is_arr)
                    } else {
                        return None;
                    };
                let (sym, base_off) = if is_array {
                    self.try_resolve_global_addr(base_expr)?
                } else {
                    self.try_resolve_global_sym_offset(base_expr)?
                };
                let idx_val = self.eval_const_expr(idx_expr).and_then(|v| v.as_i128())?;
                let stride = self.global_elem_stride(elem_ty);
                if stride == 0 {
                    return None;
                }
                let delta = idx_val.checked_mul(i128::from(stride))?;
                let off = i128::from(base_off)
                    .checked_add(delta)
                    .and_then(|v| i64::try_from(v).ok())?;
                Some((sym, off))
            }
            ExprKind::Unary(UnaryOp::Deref, ptr) => self.try_resolve_global_sym_offset(ptr),
            _ => None,
        }
    }

    fn try_resolve_global_sym_offset(&mut self, e: &Expr) -> Option<(SymbolRef, i64)> {
        match &e.kind {
            ExprKind::Paren(inner) => self.try_resolve_global_sym_offset(inner),
            ExprKind::Cast(tn, inner) => {
                let dst_c_ty = self.checked.type_name_type(tn.type_name_id);
                if self.checked.types.is_int(dst_c_ty)
                    && self.c_sizeof(dst_c_ty) < u64::from(self.config.target.pointer_width)
                {
                    return None;
                }
                self.try_resolve_global_sym_offset(inner)
            }
            ExprKind::Str(parts) => {
                let (bytes, prefix) = concat_string_lits(parts);
                let gid = self.intern_string_literal(&bytes, prefix);
                Some((SymbolRef::Global(gid), 0))
            }
            ExprKind::Unary(UnaryOp::AddrOf, inner) => self.try_resolve_global_addr(inner),
            ExprKind::Ident(_) => {
                let ty = self.checked.expr_type(e.expr_id);
                if matches!(
                    self.checked.types.get(ty).kind,
                    CTypeKind::Array { .. } | CTypeKind::Func { .. }
                ) {
                    self.resolve_expr_sym_ref(e).map(|sym| (sym, 0))
                } else {
                    None
                }
            }
            ExprKind::Member(..) | ExprKind::PtrMember(..) | ExprKind::Index(..) => {
                let ty = self.checked.expr_type(e.expr_id);
                if matches!(self.checked.types.get(ty).kind, CTypeKind::Array { .. }) {
                    self.try_resolve_global_addr(e)
                } else {
                    None
                }
            }
            ExprKind::Binary(op @ (BinaryOp::Add | BinaryOp::Sub), lhs, rhs) => {
                let lhs_ty = self.checked.expr_type(lhs.expr_id);
                let rhs_ty = self.checked.expr_type(rhs.expr_id);
                // Case 1 & 2: pointer/array arithmetic scaled by element stride.
                let ptr_case = if let Some((elem, _)) = self.ptr_or_array_elem_ty(lhs_ty) {
                    Some((lhs.as_ref(), rhs.as_ref(), elem, *op == BinaryOp::Sub))
                } else if *op == BinaryOp::Add
                    && let Some((elem, _)) = self.ptr_or_array_elem_ty(rhs_ty)
                {
                    Some((rhs.as_ref(), lhs.as_ref(), elem, false))
                } else {
                    None
                };
                if let Some((ptr_expr, int_expr, elem_ty, is_sub)) = ptr_case {
                    let raw_idx = self.eval_const_expr(int_expr).and_then(|v| v.as_i128())?;
                    let (sym, base_off) = self.try_resolve_global_sym_offset(ptr_expr)?;
                    let signed_idx = if is_sub {
                        raw_idx.checked_neg()?
                    } else {
                        raw_idx
                    };
                    let stride = self.global_elem_stride(elem_ty);
                    if stride == 0 {
                        return None;
                    }
                    let delta = signed_idx.checked_mul(i128::from(stride))?;
                    let off = i128::from(base_off)
                        .checked_add(delta)
                        .and_then(|v| i64::try_from(v).ok())?;
                    return Some((sym, off));
                }
                // Case 3: byte-level integer arithmetic on a cast symbol address (stride = 1).
                if let Some(raw_rhs) = self.eval_const_expr(rhs).and_then(|v| v.as_i128())
                    && let Some((sym, base_off)) = self.try_resolve_global_sym_offset(lhs)
                {
                    let delta = if *op == BinaryOp::Sub {
                        raw_rhs.checked_neg()?
                    } else {
                        raw_rhs
                    };
                    let off = i128::from(base_off)
                        .checked_add(delta)
                        .and_then(|v| i64::try_from(v).ok())?;
                    return Some((sym, off));
                }
                if *op == BinaryOp::Add
                    && let Some(raw_lhs) = self.eval_const_expr(lhs).and_then(|v| v.as_i128())
                    && let Some((sym, base_off)) = self.try_resolve_global_sym_offset(rhs)
                {
                    let off = i128::from(base_off)
                        .checked_add(raw_lhs)
                        .and_then(|v| i64::try_from(v).ok())?;
                    return Some((sym, off));
                }
                None
            }
            _ => None,
        }
    }

    fn resolve_global_ptr_offset(&mut self, e: &Expr) -> Result<(SymbolRef, i64), ()> {
        match &e.kind {
            ExprKind::Paren(inner) | ExprKind::Cast(_, inner) => {
                self.resolve_global_ptr_offset(inner)
            }
            ExprKind::Str(parts) => {
                let (bytes, prefix) = concat_string_lits(parts);
                let gid = self.intern_string_literal(&bytes, prefix);
                Ok((SymbolRef::Global(gid), 0))
            }
            ExprKind::CompoundLiteral(..) => {
                let Some(gid) = self.intern_compound_literal_global(e) else {
                    self.emit_global_init_error(
                        "failed to materialize compound literal in global initializer",
                        &e.span,
                    );
                    return Err(());
                };
                Ok((SymbolRef::Global(gid), 0))
            }
            ExprKind::Unary(UnaryOp::AddrOf, inner) => self.resolve_global_addr(inner),
            ExprKind::Ident(_) => {
                if let Some(sym_ref) = self.resolve_expr_sym_ref(e) {
                    Ok((sym_ref, 0))
                } else {
                    self.emit_global_init_error(
                        "unresolved symbol in global pointer initializer",
                        &e.span,
                    );
                    Err(())
                }
            }
            ExprKind::Member(..) | ExprKind::PtrMember(..) | ExprKind::Index(..) => {
                self.resolve_global_addr(e)
            }
            ExprKind::Binary(op @ (BinaryOp::Add | BinaryOp::Sub), lhs, rhs) => {
                let lhs_ty = self.checked.expr_type(lhs.expr_id);
                let rhs_ty = self.checked.expr_type(rhs.expr_id);
                let (ptr_expr, int_expr, elem_ty, is_sub) =
                    if let Some((elem, _)) = self.ptr_or_array_elem_ty(lhs_ty) {
                        (lhs.as_ref(), rhs.as_ref(), elem, *op == BinaryOp::Sub)
                    } else if *op == BinaryOp::Add
                        && let Some((elem, _)) = self.ptr_or_array_elem_ty(rhs_ty)
                    {
                        (rhs.as_ref(), lhs.as_ref(), elem, false)
                    } else {
                        if let Some((sym, off)) = self.try_resolve_global_sym_offset(e) {
                            return Ok((sym, off));
                        }
                        self.emit_global_init_error(
                            "unsupported pointer arithmetic in global initializer",
                            &e.span,
                        );
                        return Err(());
                    };
                let (sym, base_off) = self.resolve_global_ptr_offset(ptr_expr)?;
                let Some(raw_idx) = self.eval_const_expr(int_expr).and_then(|v| v.as_i128()) else {
                    self.emit_global_init_error(
                        "non-constant offset in global pointer initializer",
                        &int_expr.span,
                    );
                    return Err(());
                };
                let signed_idx = if is_sub {
                    raw_idx.checked_neg().ok_or_else(|| {
                        self.emit_global_init_error(
                            "pointer offset negation overflows in global initializer",
                            &e.span,
                        );
                    })?
                } else {
                    raw_idx
                };
                let stride = self.global_elem_stride(elem_ty);
                if stride == 0 {
                    self.emit_global_init_error(
                        "cannot compute element stride in global pointer arithmetic",
                        &e.span,
                    );
                    return Err(());
                }
                let Some(delta) = signed_idx.checked_mul(i128::from(stride)) else {
                    self.emit_global_init_error(
                        "pointer arithmetic byte offset overflows in global initializer",
                        &e.span,
                    );
                    return Err(());
                };
                let off = self.checked_offset_add(base_off, delta, &e.span)?;
                Ok((sym, off))
            }
            _ => {
                self.emit_global_init_error(
                    "cannot statically compute pointer offset in global initializer",
                    &e.span,
                );
                Err(())
            }
        }
    }

    fn const_ptr_global_init(&self, raw: u128) -> GlobalInit {
        let ptr_bits = u32::from(self.config.target.pointer_width) * 8;
        let mask = if ptr_bits >= 128 {
            u128::MAX
        } else {
            (1u128 << ptr_bits) - 1
        };
        let masked = raw & mask;
        if masked == 0 {
            GlobalInit::ZeroInit
        } else {
            GlobalInit::Int {
                ty: SsaTypeTable::PTR,
                value: masked,
            }
        }
    }

    fn lower_global_ptr_init(&mut self, e: &Expr) -> GlobalInit {
        match &e.kind {
            ExprKind::Paren(inner) | ExprKind::Cast(_, inner) => self.lower_global_ptr_init(inner),
            ExprKind::Nullptr => GlobalInit::ZeroInit,
            ExprKind::Int(lit) => self.const_ptr_global_init(lit.value),
            ExprKind::Str(parts) => {
                let (bytes, prefix) = concat_string_lits(parts);
                let gid = self.intern_string_literal(&bytes, prefix);
                GlobalInit::SymbolAddr(SymbolRef::Global(gid))
            }
            ExprKind::CompoundLiteral(..) => match self.intern_compound_literal_global(e) {
                Some(gid) => GlobalInit::SymbolAddr(SymbolRef::Global(gid)),
                None => GlobalInit::ZeroInit,
            },
            ExprKind::Unary(UnaryOp::AddrOf, inner) => match self.resolve_global_addr(inner) {
                Ok((sym, offset)) => Self::symbol_addr_or_offset(sym, offset),
                Err(()) => GlobalInit::ZeroInit,
            },
            ExprKind::Ident(_) => {
                if let Some(sym_ref) = self.resolve_expr_sym_ref(e) {
                    GlobalInit::SymbolAddr(sym_ref)
                } else {
                    GlobalInit::ZeroInit
                }
            }
            ExprKind::Member(..) | ExprKind::PtrMember(..) | ExprKind::Index(..) => {
                match self.resolve_global_addr(e) {
                    Ok((sym, offset)) => Self::symbol_addr_or_offset(sym, offset),
                    Err(()) => GlobalInit::ZeroInit,
                }
            }
            ExprKind::Binary(BinaryOp::Add | BinaryOp::Sub, _, _) => {
                if let Some(cv) = self.eval_const_expr(e)
                    && let Some(raw) = cv.as_u128()
                {
                    return self.const_ptr_global_init(raw);
                }
                match self.resolve_global_ptr_offset(e) {
                    Ok((sym, offset)) => Self::symbol_addr_or_offset(sym, offset),
                    Err(()) => GlobalInit::ZeroInit,
                }
            }
            _ => {
                if let Some(cv) = self.eval_const_expr(e)
                    && let Some(raw) = cv.as_u128()
                {
                    return self.const_ptr_global_init(raw);
                }
                GlobalInit::ZeroInit
            }
        }
    }

    fn resolve_expr_sym_ref(&mut self, e: &Expr) -> Option<SymbolRef> {
        let inner = unwrap_paren(e);
        if let Some(sid) = self.checked.expr_symbol(inner.expr_id) {
            if let Some(&gid) = self.sym_globals.get(&sid) {
                return Some(SymbolRef::Global(gid));
            }
            if let Some(fid) = self.ensure_func_id_by_sym(sid) {
                return Some(SymbolRef::Func(fid));
            }
        }
        if let ExprKind::Ident(name) = &inner.kind {
            if let Some(&gid) = self.file_globals.get(name) {
                return Some(SymbolRef::Global(gid));
            }
            if let Some(fid) = self.ensure_func_id_by_name(name) {
                return Some(SymbolRef::Func(fid));
            }
        }
        None
    }

    fn eval_f80_bits(&self, e: &Expr) -> Option<u128> {
        self.eval_f80_bits_depth(e, 0)
    }

    fn eval_f64_for_f80_depth(&self, e: &Expr, depth: usize) -> Option<f64> {
        if depth > 128 {
            return None;
        }
        match &e.kind {
            ExprKind::Paren(inner) => self.eval_f64_for_f80_depth(inner, depth + 1),
            ExprKind::Cast(tn, inner) => {
                let dst = self.checked.type_name_type(tn.type_name_id);
                let src = self.checked.expr_type(inner.expr_id);
                if matches!(self.checked.types.get(dst).kind, CTypeKind::Double) {
                    if matches!(self.checked.types.get(src).kind, CTypeKind::LongDouble) {
                        return self
                            .eval_f80_bits_depth(inner, depth + 1)
                            .map(crate::c_v2::f80_to_f64);
                    }
                    if matches!(self.checked.types.get(src).kind, CTypeKind::Float) {
                        return self.eval_f32_for_f80_depth(inner, depth + 1).map(f64::from);
                    }
                }
                self.eval_const_expr_depth(e, depth).map(|v| v.as_f64())
            }
            _ => self.eval_const_expr_depth(e, depth).map(|v| v.as_f64()),
        }
    }

    fn eval_f32_for_f80_depth(&self, e: &Expr, depth: usize) -> Option<f32> {
        if depth > 128 {
            return None;
        }
        match &e.kind {
            ExprKind::Paren(inner) => self.eval_f32_for_f80_depth(inner, depth + 1),
            ExprKind::Cast(tn, inner) => {
                let dst = self.checked.type_name_type(tn.type_name_id);
                let src = self.checked.expr_type(inner.expr_id);
                if matches!(self.checked.types.get(dst).kind, CTypeKind::Float)
                    && matches!(self.checked.types.get(src).kind, CTypeKind::LongDouble)
                {
                    return self
                        .eval_f80_bits_depth(inner, depth + 1)
                        .map(crate::c_v2::f80_to_f32);
                }
                self.eval_const_expr_depth(e, depth)
                    .map(|v| v.as_f64() as f32)
            }
            _ => self
                .eval_const_expr_depth(e, depth)
                .map(|v| v.as_f64() as f32),
        }
    }

    fn const_val_to_f80_bits(cv: ConstVal) -> u128 {
        match cv {
            ConstVal::UInt(u) => crate::c_v2::u128_to_f80_bits(u),
            ConstVal::Int(i) => crate::c_v2::i128_to_f80_bits(i),
            ConstVal::Float(f) => crate::c_v2::f64_to_f80_bits(f),
        }
    }

    fn eval_f80_bits_depth(&self, e: &Expr, depth: usize) -> Option<u128> {
        if depth > 128 {
            return None;
        }
        match &e.kind {
            ExprKind::Paren(inner) => self.eval_f80_bits_depth(inner, depth + 1),
            ExprKind::Float(f) => Some(if f.suffix == FloatSuffix::LongDouble {
                f.f80_bits
            } else if matches!(f.suffix, FloatSuffix::Float | FloatSuffix::Float32) {
                crate::c_v2::f64_to_f80_bits(f64::from(f.value as f32))
            } else {
                crate::c_v2::f64_to_f80_bits(f.value)
            }),
            ExprKind::Int(lit) => Some(if lit.unsigned {
                crate::c_v2::u128_to_f80_bits(lit.value)
            } else {
                crate::c_v2::i128_to_f80_bits(lit.value as i128)
            }),
            ExprKind::Unary(UnaryOp::Plus, inner) => {
                if self
                    .checked
                    .types
                    .is_float(self.checked.expr_type(inner.expr_id))
                {
                    self.eval_f80_bits_depth(inner, depth + 1)
                } else {
                    self.eval_const_expr_depth(e, depth)
                        .map(Self::const_val_to_f80_bits)
                }
            }
            ExprKind::Unary(UnaryOp::Minus, inner) => {
                if self
                    .checked
                    .types
                    .is_float(self.checked.expr_type(inner.expr_id))
                {
                    Some(self.eval_f80_bits_depth(inner, depth + 1)? ^ (1u128 << 79))
                } else {
                    self.eval_const_expr_depth(e, depth)
                        .map(Self::const_val_to_f80_bits)
                }
            }
            ExprKind::Cast(tn, inner) => {
                let dst = self.checked.type_name_type(tn.type_name_id);
                let src = self.checked.expr_type(inner.expr_id);
                match self.checked.types.get(dst).kind {
                    CTypeKind::LongDouble => match self.checked.types.get(src).kind {
                        CTypeKind::LongDouble => self.eval_f80_bits_depth(inner, depth + 1),
                        CTypeKind::Double => self
                            .eval_f64_for_f80_depth(inner, depth + 1)
                            .map(crate::c_v2::f64_to_f80_bits),
                        CTypeKind::Float => self
                            .eval_f32_for_f80_depth(inner, depth + 1)
                            .map(|f| crate::c_v2::f64_to_f80_bits(f64::from(f))),
                        _ => self
                            .eval_const_expr_depth(inner, depth + 1)
                            .map(Self::const_val_to_f80_bits),
                    },
                    CTypeKind::Double => self
                        .eval_f64_for_f80_depth(e, depth)
                        .map(crate::c_v2::f64_to_f80_bits),
                    CTypeKind::Float => self
                        .eval_f32_for_f80_depth(e, depth)
                        .map(|f| crate::c_v2::f64_to_f80_bits(f64::from(f))),
                    _ => self
                        .eval_const_expr_depth(e, depth)
                        .map(Self::const_val_to_f80_bits),
                }
            }
            ExprKind::Binary(
                op @ (BinaryOp::Add | BinaryOp::Sub | BinaryOp::Mul | BinaryOp::Div),
                l,
                r,
            ) if matches!(
                self.checked
                    .types
                    .get(self.checked.expr_type(e.expr_id))
                    .kind,
                CTypeKind::LongDouble
            ) || matches!(
                self.checked
                    .types
                    .get(self.checked.expr_type(l.expr_id))
                    .kind,
                CTypeKind::LongDouble
            ) || matches!(
                self.checked
                    .types
                    .get(self.checked.expr_type(r.expr_id))
                    .kind,
                CTypeKind::LongDouble
            ) =>
            {
                let lv = self.eval_f80_bits_depth(l, depth + 1)?;
                let rv = self.eval_f80_bits_depth(r, depth + 1)?;
                Some(match op {
                    BinaryOp::Add => crate::c_v2::f80_add(lv, rv),
                    BinaryOp::Sub => crate::c_v2::f80_sub(lv, rv),
                    BinaryOp::Mul => crate::c_v2::f80_mul(lv, rv),
                    BinaryOp::Div => crate::c_v2::f80_div(lv, rv),
                    _ => unreachable!(),
                })
            }
            ExprKind::Conditional {
                cond,
                then_expr,
                else_expr,
            } => {
                if self.eval_const_bool_depth(cond, depth + 1)? {
                    self.eval_f80_bits_depth(then_expr.as_deref().unwrap_or(cond), depth + 1)
                } else {
                    self.eval_f80_bits_depth(else_expr, depth + 1)
                }
            }
            _ => self
                .eval_const_expr_depth(e, depth)
                .map(Self::const_val_to_f80_bits),
        }
    }

    fn eval_const_expr(&self, e: &Expr) -> Option<ConstVal> {
        self.eval_const_expr_depth(e, 0)
    }

    fn eval_const_bool(&self, e: &Expr) -> Option<bool> {
        self.eval_const_bool_depth(e, 0)
    }

    fn eval_const_bool_depth(&self, e: &Expr, depth: usize) -> Option<bool> {
        if depth > 128 {
            return None;
        }
        match &e.kind {
            ExprKind::Paren(inner) => self.eval_const_bool_depth(inner, depth + 1),
            ExprKind::Float(f) if self.uses_f80() && f.suffix == FloatSuffix::LongDouble => {
                Some((f.f80_bits & ((1u128 << 79) - 1)) != 0)
            }
            ExprKind::Unary(UnaryOp::LogNot, inner) => {
                self.eval_const_bool_depth(inner, depth + 1).map(|b| !b)
            }
            ExprKind::Binary(BinaryOp::LogAnd, l, r) => {
                match self.eval_const_bool_depth(l, depth + 1) {
                    Some(false) => Some(false),
                    Some(true) => self.eval_const_bool_depth(r, depth + 1),
                    None => None,
                }
            }
            ExprKind::Binary(BinaryOp::LogOr, l, r) => {
                match self.eval_const_bool_depth(l, depth + 1) {
                    Some(true) => Some(true),
                    Some(false) => self.eval_const_bool_depth(r, depth + 1),
                    None => None,
                }
            }
            _ => self.eval_const_expr_depth(e, depth).map(|v| v.is_nonzero()),
        }
    }

    fn wrap_const_int(bits: u32, signed: bool, raw: u128) -> ConstVal {
        let w = bits.clamp(1, 128);
        let mask = if w >= 128 {
            u128::MAX
        } else {
            (1_u128 << w) - 1
        };
        let trunc = raw & mask;
        if signed {
            if w < 128 && (trunc & (1_u128 << (w - 1))) != 0 {
                ConstVal::Int((trunc | !mask) as i128)
            } else {
                ConstVal::Int(trunc as i128)
            }
        } else {
            ConstVal::UInt(trunc)
        }
    }

    fn cast_const_val(&self, v: ConstVal, dst_c_ty: CTypeId) -> Option<ConstVal> {
        let kind = &self.checked.types.get(dst_c_ty).kind;
        match kind {
            CTypeKind::Bool => Some(ConstVal::Int(i128::from(v.is_nonzero()))),
            CTypeKind::Float => Some(ConstVal::Float(f64::from(v.as_f64() as f32))),
            CTypeKind::Double | CTypeKind::LongDouble => Some(ConstVal::Float(v.as_f64())),
            CTypeKind::Ptr(_) => {
                let ptr_bits = u32::from(self.config.target.pointer_width) * 8;
                let raw = match v {
                    ConstVal::Int(i) => i as u128,
                    ConstVal::UInt(u) => u,
                    ConstVal::Float(_) => return None,
                };
                Some(Self::wrap_const_int(ptr_bits, false, raw))
            }
            _ if self.checked.types.is_int(dst_c_ty) => {
                let bits = self.checked.types.int_bit_width(dst_c_ty);
                let signed = self.c_is_signed(dst_c_ty);
                let raw = match v {
                    ConstVal::Int(i) => i as u128,
                    ConstVal::UInt(u) => u,
                    ConstVal::Float(f) => {
                        if !f.is_finite() {
                            return None;
                        }
                        if signed {
                            (f as i128) as u128
                        } else {
                            f as u128
                        }
                    }
                };
                Some(Self::wrap_const_int(bits, signed, raw))
            }
            _ => None,
        }
    }

    fn promoted_const_int_info(&self, c_ty: CTypeId, v: ConstVal) -> (u32, bool) {
        if self.checked.types.is_int(c_ty) {
            let b = self.checked.types.int_bit_width(c_ty);
            if b < 32 {
                (32, true)
            } else {
                (b, self.c_is_signed(c_ty))
            }
        } else {
            match v {
                ConstVal::UInt(_) => (64, false),
                _ => (64, true),
            }
        }
    }

    fn f80_bits_to_const_val(&self, bits: u128, dst_c_ty: CTypeId) -> Option<ConstVal> {
        match &self.checked.types.get(dst_c_ty).kind {
            CTypeKind::Bool => Some(ConstVal::Int(i128::from(crate::c_v2::f80_is_nonzero(bits)))),
            CTypeKind::Float => Some(ConstVal::Float(f64::from(crate::c_v2::f80_to_f32(bits)))),
            CTypeKind::Double => Some(ConstVal::Float(crate::c_v2::f80_to_f64(bits))),
            _ if self.checked.types.is_int(dst_c_ty) => {
                let w = self.checked.types.int_bit_width(dst_c_ty);
                let signed = self.c_is_signed(dst_c_ty);
                let raw = if signed {
                    crate::c_v2::f80_to_i128(bits)? as u128
                } else {
                    crate::c_v2::f80_to_u128(bits)?
                };
                Some(Self::wrap_const_int(w, signed, raw))
            }
            _ => None,
        }
    }

    fn eval_global_const_for_type(&self, e: &Expr, dst_c_ty: CTypeId) -> Option<ConstVal> {
        if let Some(cv) = self.eval_const_expr(e) {
            return Some(cv);
        }
        if self.uses_f80()
            && matches!(
                self.checked
                    .types
                    .get(self.checked.expr_type(e.expr_id))
                    .kind,
                CTypeKind::LongDouble
            )
        {
            let bits = self.eval_f80_bits(e)?;
            return self.f80_bits_to_const_val(bits, dst_c_ty);
        }
        None
    }

    fn eval_const_expr_depth(&self, e: &Expr, depth: usize) -> Option<ConstVal> {
        if depth > 128 {
            return None;
        }
        if self.uses_f80()
            && matches!(
                self.checked
                    .types
                    .get(self.checked.expr_type(e.expr_id))
                    .kind,
                CTypeKind::LongDouble
            )
        {
            return None;
        }
        let next = depth + 1;
        match &e.kind {
            ExprKind::Paren(inner) => self.eval_const_expr_depth(inner, next),
            ExprKind::Int(lit) => Some(if lit.unsigned {
                ConstVal::UInt(lit.value)
            } else {
                ConstVal::Int(lit.value as i128)
            }),
            ExprKind::Char(ch) => Some(ConstVal::Int(i128::from(ch.value))),
            ExprKind::Bool(b) => Some(ConstVal::Int(i128::from(*b))),
            ExprKind::Nullptr => Some(ConstVal::UInt(0)),
            ExprKind::Float(f) => {
                if self.uses_f80() && f.suffix == FloatSuffix::LongDouble {
                    None
                } else {
                    Some(ConstVal::Float(f.value))
                }
            }
            ExprKind::SizeofType(tn) => {
                let ty = self.checked.type_name_type(tn.type_name_id);
                let sz = if self.config.standard.is_gnu()
                    && matches!(
                        self.checked.types.get(ty).kind,
                        CTypeKind::Void | CTypeKind::Func { .. }
                    ) {
                    1
                } else {
                    self.checked.types.sizeof(ty)?
                };
                Some(ConstVal::UInt(u128::from(sz)))
            }
            ExprKind::SizeofExpr(inner) => {
                let ty = self.checked.expr_type(inner.expr_id);
                let sz = if self.config.standard.is_gnu()
                    && matches!(
                        self.checked.types.get(ty).kind,
                        CTypeKind::Void | CTypeKind::Func { .. }
                    ) {
                    1
                } else {
                    self.checked.types.sizeof(ty)?
                };
                Some(ConstVal::UInt(u128::from(sz)))
            }
            ExprKind::AlignofType(tn) => {
                let ty = self.checked.type_name_type(tn.type_name_id);
                let al = self.checked.types.alignof(ty)?;
                Some(ConstVal::UInt(u128::from(al)))
            }
            ExprKind::AlignofExpr(inner) => {
                let ty = self.checked.expr_type(inner.expr_id);
                let al = self.checked.types.alignof(ty)?;
                Some(ConstVal::UInt(u128::from(al)))
            }
            ExprKind::Unary(UnaryOp::Plus, inner) => {
                let v = self.eval_const_expr_depth(inner, next)?;
                if matches!(v, ConstVal::Float(_)) {
                    return Some(v);
                }
                let (bits, signed) =
                    self.promoted_const_int_info(self.checked.expr_type(inner.expr_id), v);
                Some(Self::wrap_const_int(bits, signed, v.as_u128()?))
            }
            ExprKind::Unary(UnaryOp::Minus, inner) => {
                match self.eval_const_expr_depth(inner, next)? {
                    ConstVal::Float(f) => Some(ConstVal::Float(-f)),
                    v => {
                        let (bits, signed) =
                            self.promoted_const_int_info(self.checked.expr_type(inner.expr_id), v);
                        Some(Self::wrap_const_int(
                            bits,
                            signed,
                            v.as_u128()?.wrapping_neg(),
                        ))
                    }
                }
            }
            ExprKind::Unary(UnaryOp::BitNot, inner) => {
                let v = self.eval_const_expr_depth(inner, next)?;
                let (bits, signed) =
                    self.promoted_const_int_info(self.checked.expr_type(inner.expr_id), v);
                Some(Self::wrap_const_int(bits, signed, !v.as_u128()?))
            }
            ExprKind::Unary(UnaryOp::LogNot, inner) => self
                .eval_const_bool_depth(inner, next)
                .map(|b| ConstVal::Int(i128::from(!b))),
            ExprKind::Cast(tn, inner) => {
                let dst_c_ty = self.checked.type_name_type(tn.type_name_id);
                if self.uses_f80()
                    && !matches!(self.checked.types.get(dst_c_ty).kind, CTypeKind::LongDouble)
                    && matches!(
                        self.checked
                            .types
                            .get(self.checked.expr_type(inner.expr_id))
                            .kind,
                        CTypeKind::LongDouble
                    )
                {
                    let bits = self.eval_f80_bits_depth(inner, next)?;
                    return self.f80_bits_to_const_val(bits, dst_c_ty);
                }
                let v = self.eval_const_expr_depth(inner, next)?;
                self.cast_const_val(v, dst_c_ty)
            }
            ExprKind::Conditional {
                cond,
                then_expr,
                else_expr,
            } => {
                if self.eval_const_bool_depth(cond, next)? {
                    self.eval_const_expr_depth(then_expr.as_deref().unwrap_or(cond), next)
                } else {
                    self.eval_const_expr_depth(else_expr, next)
                }
            }
            ExprKind::Binary(BinaryOp::LogAnd | BinaryOp::LogOr, _, _) => self
                .eval_const_bool_depth(e, depth)
                .map(|b| ConstVal::Int(i128::from(b))),
            ExprKind::Binary(op, l, r) => {
                let lv = self.eval_const_expr_depth(l, next)?;
                let rv = self.eval_const_expr_depth(r, next)?;
                if matches!(op, BinaryOp::Add | BinaryOp::Sub) {
                    let l_kind = self
                        .checked
                        .types
                        .get(self.checked.expr_type(l.expr_id))
                        .kind
                        .clone();
                    let r_kind = self
                        .checked
                        .types
                        .get(self.checked.expr_type(r.expr_id))
                        .kind
                        .clone();
                    let ptr_bits = u32::from(self.config.target.pointer_width) * 8;
                    match (op, l_kind, r_kind) {
                        (BinaryOp::Add, CTypeKind::Ptr(elem), rk)
                            if !matches!(rk, CTypeKind::Ptr(_)) =>
                        {
                            let stride = u128::from(self.global_elem_stride(elem));
                            let delta = rv.as_u128()?.wrapping_mul(stride);
                            return Some(Self::wrap_const_int(
                                ptr_bits,
                                false,
                                lv.as_u128()?.wrapping_add(delta),
                            ));
                        }
                        (BinaryOp::Add, lk, CTypeKind::Ptr(elem))
                            if !matches!(lk, CTypeKind::Ptr(_)) =>
                        {
                            let stride = u128::from(self.global_elem_stride(elem));
                            let delta = lv.as_u128()?.wrapping_mul(stride);
                            return Some(Self::wrap_const_int(
                                ptr_bits,
                                false,
                                rv.as_u128()?.wrapping_add(delta),
                            ));
                        }
                        (BinaryOp::Sub, CTypeKind::Ptr(elem), rk)
                            if !matches!(rk, CTypeKind::Ptr(_)) =>
                        {
                            let stride = u128::from(self.global_elem_stride(elem));
                            let delta = rv.as_u128()?.wrapping_mul(stride);
                            return Some(Self::wrap_const_int(
                                ptr_bits,
                                false,
                                lv.as_u128()?.wrapping_sub(delta),
                            ));
                        }
                        (BinaryOp::Sub, CTypeKind::Ptr(elem), CTypeKind::Ptr(_)) => {
                            let stride = i128::from(self.global_elem_stride(elem));
                            if stride == 0 {
                                return None;
                            }
                            let diff = Self::wrap_const_int(
                                ptr_bits,
                                true,
                                lv.as_u128()?.wrapping_sub(rv.as_u128()?),
                            )
                            .as_i128()?;
                            return Some(Self::wrap_const_int(
                                ptr_bits,
                                true,
                                (diff / stride) as u128,
                            ));
                        }
                        _ => {}
                    }
                }
                if matches!(lv, ConstVal::Float(_)) || matches!(rv, ConstVal::Float(_)) {
                    let lf = lv.as_f64();
                    let rf = rv.as_f64();
                    return match op {
                        BinaryOp::Add => Some(ConstVal::Float(lf + rf)),
                        BinaryOp::Sub => Some(ConstVal::Float(lf - rf)),
                        BinaryOp::Mul => Some(ConstVal::Float(lf * rf)),
                        BinaryOp::Div => (rf != 0.0).then_some(ConstVal::Float(lf / rf)),
                        BinaryOp::Eq => Some(ConstVal::Int(i128::from(lf == rf))),
                        BinaryOp::Ne => Some(ConstVal::Int(i128::from(lf != rf))),
                        BinaryOp::Lt => Some(ConstVal::Int(i128::from(lf < rf))),
                        BinaryOp::Le => Some(ConstVal::Int(i128::from(lf <= rf))),
                        BinaryOp::Gt => Some(ConstVal::Int(i128::from(lf > rf))),
                        BinaryOp::Ge => Some(ConstVal::Int(i128::from(lf >= rf))),
                        _ => None,
                    };
                }
                let (lb, ls) = self.promoted_const_int_info(self.checked.expr_type(l.expr_id), lv);
                let (rb, rs) = self.promoted_const_int_info(self.checked.expr_type(r.expr_id), rv);
                if matches!(op, BinaryOp::Shl | BinaryOp::Shr) {
                    let sh = rv.as_i128()?;
                    if sh < 0 || sh >= i128::from(lb) {
                        return None;
                    }
                    let lw = Self::wrap_const_int(lb, ls, lv.as_u128()?);
                    let raw = if matches!(op, BinaryOp::Shl) {
                        lw.as_u128()?.wrapping_shl(sh as u32)
                    } else if ls {
                        lw.as_i128()?.wrapping_shr(sh as u32) as u128
                    } else {
                        lw.as_u128()?.wrapping_shr(sh as u32)
                    };
                    return Some(Self::wrap_const_int(lb, ls, raw));
                }
                let common_bits = lb.max(rb);
                let common_signed = if lb == rb {
                    ls && rs
                } else if lb > rb {
                    ls
                } else {
                    rs
                };
                let ln = Self::wrap_const_int(common_bits, common_signed, lv.as_u128()?);
                let rn = Self::wrap_const_int(common_bits, common_signed, rv.as_u128()?);
                let (lu, ru) = (ln.as_u128()?, rn.as_u128()?);
                let (li, ri) = (ln.as_i128()?, rn.as_i128()?);
                match op {
                    BinaryOp::Add => Some(Self::wrap_const_int(
                        common_bits,
                        common_signed,
                        lu.wrapping_add(ru),
                    )),
                    BinaryOp::Sub => Some(Self::wrap_const_int(
                        common_bits,
                        common_signed,
                        lu.wrapping_sub(ru),
                    )),
                    BinaryOp::Mul => Some(Self::wrap_const_int(
                        common_bits,
                        common_signed,
                        lu.wrapping_mul(ru),
                    )),
                    BinaryOp::Div => {
                        if ru == 0 {
                            return None;
                        }
                        let raw = if common_signed {
                            li.checked_div(ri)? as u128
                        } else {
                            lu / ru
                        };
                        Some(Self::wrap_const_int(common_bits, common_signed, raw))
                    }
                    BinaryOp::Rem => {
                        if ru == 0 {
                            return None;
                        }
                        let raw = if common_signed {
                            li.checked_rem(ri)? as u128
                        } else {
                            lu % ru
                        };
                        Some(Self::wrap_const_int(common_bits, common_signed, raw))
                    }
                    BinaryOp::BitAnd => {
                        Some(Self::wrap_const_int(common_bits, common_signed, lu & ru))
                    }
                    BinaryOp::BitOr => {
                        Some(Self::wrap_const_int(common_bits, common_signed, lu | ru))
                    }
                    BinaryOp::BitXor => {
                        Some(Self::wrap_const_int(common_bits, common_signed, lu ^ ru))
                    }
                    BinaryOp::Eq => Some(ConstVal::Int(i128::from(lu == ru))),
                    BinaryOp::Ne => Some(ConstVal::Int(i128::from(lu != ru))),
                    BinaryOp::Lt => Some(ConstVal::Int(i128::from(if common_signed {
                        li < ri
                    } else {
                        lu < ru
                    }))),
                    BinaryOp::Le => Some(ConstVal::Int(i128::from(if common_signed {
                        li <= ri
                    } else {
                        lu <= ru
                    }))),
                    BinaryOp::Gt => Some(ConstVal::Int(i128::from(if common_signed {
                        li > ri
                    } else {
                        lu > ru
                    }))),
                    BinaryOp::Ge => Some(ConstVal::Int(i128::from(if common_signed {
                        li >= ri
                    } else {
                        lu >= ru
                    }))),
                    BinaryOp::Shl | BinaryOp::Shr | BinaryOp::LogAnd | BinaryOp::LogOr => None,
                }
            }
            ExprKind::Ident(_) => {
                if let Some(&v) = self.checked.const_values.get(&(e.expr_id as u32)) {
                    return Some(v);
                }
                let sid = self.checked.expr_symbol(e.expr_id)?;
                let sym = self.checked.symbols.get(sid.0 as usize)?;
                sym.const_val.map(ConstVal::Int)
            }
            _ => self.checked.const_values.get(&(e.expr_id as u32)).copied(),
        }
    }

    fn eval_array_designator_range(
        &self,
        item: &InitItem,
        cursor: usize,
        limit: usize,
    ) -> (usize, usize) {
        match item.designators.first() {
            Some(Designator::Index(e, _)) => {
                let i = self
                    .eval_const_expr(e)
                    .and_then(|v| v.as_u64())
                    .unwrap_or(cursor as u64) as usize;
                (i, i)
            }
            Some(Designator::IndexRange(lo, hi, _)) => {
                let l = self
                    .eval_const_expr(lo)
                    .and_then(|v| v.as_u64())
                    .unwrap_or(0) as usize;
                let h = self
                    .eval_const_expr(hi)
                    .and_then(|v| v.as_u64())
                    .unwrap_or(l as u64) as usize;
                (l, h.min(limit.saturating_sub(1)))
            }
            _ => (cursor, cursor),
        }
    }

    fn lower_func_def(
        &mut self,
        pf: &PendingFunc<'a>,
        fdef: &FuncDef,
    ) -> utiny_ir::ssa::SsaFunction {
        let (param_tys, ret_ty, variadic) = self.lower_func_sig(pf.func_ty);
        let param_syms = self.checked.func_params(fdef.decl_id as u32);
        let mut owned_param_names: Vec<String> = Vec::with_capacity(param_tys.len());
        for i in 0..param_tys.len() {
            let pname = param_syms
                .get(i)
                .and_then(|sid| self.checked.symbols.get(sid.0 as usize))
                .map(|s| s.name.as_str())
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .unwrap_or_else(|| format!("arg{i}"));
            owned_param_names.push(pname);
        }
        let param_pairs: Vec<(&str, SsaTypeId)> = owned_param_names
            .iter()
            .zip(param_tys.iter().copied())
            .map(|(n, t)| (n.as_str(), t))
            .collect();

        // Build into a throwaway SsaModuleBuilder so we get an owned SsaFunction without changing
        // `SsaModuleBuilder`'s public API.
        let mut tmp_mb = SsaModuleBuilder::new("_tmp", self.config.target.triple);
        let mut fb = tmp_mb.begin_function(
            &pf.name,
            pf.linkage,
            CallingConv::C,
            param_pairs,
            ret_ty,
            variadic,
        );
        if let Some(sec) = &pf.section {
            fb.set_section(sec);
        }
        if pf.is_noreturn {
            fb.set_noreturn(true);
        }
        let dbg_file = if pf.span.file.is_empty() {
            self.config
                .source_file
                .clone()
                .unwrap_or_else(|| "<input>".to_owned())
        } else {
            pf.span.file.clone()
        };
        let (dbg_line, _) = self.lookup_line_col(&dbg_file, pf.span.start);
        fb.set_debug_subprogram(DebugSubprogram {
            name: pf.name.clone(),
            file: dbg_file,
            line: dbg_line,
        });

        let entry_bb = fb.new_block("entry");
        let body_bb = fb.new_block("body");
        fb.set_entry(entry_bb);

        let ret_c_ty = match self.checked.types.get(pf.func_ty).kind.clone() {
            CTypeKind::Func { ret, .. } => ret,
            _ => CTypeArena::INT,
        };
        let mut fl = FuncLower {
            ml: self,
            fb,
            fn_name: pf.name.clone(),
            ret_ty,
            ret_c_ty,
            entry_bb,
            cur_bb: body_bb,
            terminated: false,
            locals: BTreeMap::new(),
            labels: BTreeMap::new(),
            label_ids: BTreeMap::new(),
            label_tag_by_bb: BTreeMap::new(),
            label_scope_depths: BTreeMap::new(),
            local_label_scopes: Vec::new(),
            local_label_prescan_scopes: Vec::new(),
            next_local_label_id: 0,
            addr_taken_labels: Vec::new(),
            cleanup_stack: Vec::new(),
            loop_stack: Vec::new(),
            switch_stack: Vec::new(),
            decayed_va_list_params: BTreeSet::new(),
            next_bb_id: 0,
            next_label_tag: 1,
        };

        // Pre-scan labels so forward `goto` and `asm goto` have valid BlockIds immediately.
        fl.prescan_labels(&fdef.body);

        let decay_va = fl.ml.va_list_decays_to_ptr();
        // Allocate entry-block slots for all parameters and store incoming values.
        for (i, &sid) in param_syms.iter().enumerate() {
            if i >= param_tys.len() {
                break;
            }
            let sym = fl.ml.checked.symbols[sid.0 as usize].clone();
            let is_decayed_va =
                decay_va && matches!(fl.ml.checked.types.get(sym.ty).kind, CTypeKind::VaList);
            let ssa_ty = if is_decayed_va {
                SsaTypeTable::PTR
            } else {
                param_tys[i]
            };
            let align = if is_decayed_va {
                fl.ml.c_alignof(CTypeArena::VOID_PTR)
            } else {
                fl.ml.c_alignof(sym.ty)
            };
            let slot = fl.emit_entry_alloca(ssa_ty, align);
            let pval = fl.fb.param_value(i);
            let loc = fl.ml.resolve_debug_loc(&sym.span);
            fl.fb.emit_with_loc(
                fl.entry_bb,
                SsaTypeTable::VOID,
                Inst::Store {
                    ptr: slot,
                    val: pval,
                    align,
                    volatile: false,
                    atomic: None,
                },
                Some(sym.span.clone()),
                loc,
            );
            let param_c_ty = if is_decayed_va {
                fl.decayed_va_list_params.insert(sid);
                CTypeArena::VOID_PTR
            } else {
                match fl.ml.checked.types.get(sym.ty).kind.clone() {
                    CTypeKind::Array { elem, .. } => {
                        // Already adjusted to ptr by C ABI; treat slot as holding a Ptr.
                        let _ = elem;
                        CTypeArena::VOID_PTR
                    }
                    _ => sym.ty,
                }
            };
            fl.locals.insert(
                sid,
                LocalVar {
                    ptr: slot,
                    c_ty: param_c_ty,
                    align,
                    is_volatile: fl.ml.checked.types.get(sym.ty).is_volatile,
                    is_atomic: fl.ml.checked.types.get(sym.ty).is_atomic,
                },
            );
        }

        // Lower the body statement.
        fl.lower_stmt(&fdef.body);

        // Ensure current block is terminated.
        if !fl.terminated {
            if fl.ret_ty == SsaTypeTable::VOID {
                fl.terminate(Term::Ret(None));
            } else {
                let z = fl.emit_zero_val(fl.ret_ty, None);
                fl.terminate(Term::Ret(Some(z)));
            }
        }

        // Connect entry block (all static allocas + param stores) to body entry.
        fl.fb.terminate(fl.entry_bb, Term::Br(body_bb));

        let fid = tmp_mb.finish_function(fl.fb);
        let mut tmp_mod = tmp_mb.finish();
        tmp_mod
            .functions_mut()
            .get(fid.0)
            .expect("built function present")
            .clone()
    }
}

struct FuncLower<'a, 'b> {
    ml: &'b mut ModuleLowerer<'a>,
    fb: FuncBuilder,
    fn_name: String,
    ret_ty: SsaTypeId,
    ret_c_ty: CTypeId,
    entry_bb: BlockIdAlias,
    cur_bb: BlockIdAlias,
    terminated: bool,
    locals: BTreeMap<SymbolId, LocalVar>,
    labels: BTreeMap<String, BlockIdAlias>,
    label_ids: BTreeMap<String, u64>,
    label_tag_by_bb: BTreeMap<BlockIdAlias, u64>,
    label_scope_depths: BTreeMap<String, usize>,
    local_label_scopes: Vec<BTreeMap<String, (BlockIdAlias, usize)>>,
    local_label_prescan_scopes: Vec<BTreeSet<String>>,
    next_local_label_id: u32,
    addr_taken_labels: Vec<(u64, BlockIdAlias)>,
    cleanup_stack: Vec<CleanupScope>,
    loop_stack: Vec<LoopTargets>,
    switch_stack: Vec<SwitchCtx>,
    decayed_va_list_params: BTreeSet<SymbolId>,
    next_bb_id: u32,
    next_label_tag: u64,
}

impl<'a, 'b> FuncLower<'a, 'b> {
    fn new_block(&mut self, prefix: &str) -> BlockIdAlias {
        let id = self.next_bb_id;
        self.next_bb_id += 1;
        self.fb.new_block(format!("{prefix}.{id}"))
    }

    fn ensure_open_block(&mut self) {
        if self.terminated {
            let dead = self.new_block("unreachable");
            self.cur_bb = dead;
            self.terminated = false;
        }
    }

    fn emit(&mut self, ty: SsaTypeId, inst: Inst, span: Option<&SourceSpan>) -> ValueId {
        self.ensure_open_block();
        let debug_loc = span.and_then(|s| self.ml.resolve_debug_loc(s));
        self.fb
            .emit_with_loc(self.cur_bb, ty, inst, span.cloned(), debug_loc)
    }

    fn emit_entry_alloca(&mut self, ty: SsaTypeId, align: u32) -> ValueId {
        let safe_ty = if ty == SsaTypeTable::VOID {
            SsaTypeTable::I8
        } else {
            ty
        };
        let safe_align = if align == 0 || align.is_power_of_two() {
            align
        } else {
            align.next_power_of_two()
        };
        self.fb.emit(
            self.entry_bb,
            SsaTypeTable::PTR,
            Inst::Alloca {
                ty: safe_ty,
                align: safe_align,
                count: None,
            },
        )
    }

    fn terminate(&mut self, term: Term) {
        if !self.terminated {
            self.fb.terminate(self.cur_bb, term);
            self.terminated = true;
        }
    }

    fn switch_to_block(&mut self, bb: BlockIdAlias) {
        self.cur_bb = bb;
        self.terminated = false;
    }

    fn emit_const_int(&mut self, ty: SsaTypeId, value: u128, span: Option<&SourceSpan>) -> ValueId {
        let bits = self.ml.type_cache.int_bits(ty).unwrap_or(32);
        let masked = mask_to_bits(bits, value);
        self.emit(ty, Inst::ConstInt { ty, value: masked }, span)
    }

    fn emit_zero_val(&mut self, ty: SsaTypeId, span: Option<&SourceSpan>) -> ValueId {
        if self.ml.type_cache.is_int(ty) {
            self.emit_const_int(ty, 0, span)
        } else if self.ml.type_cache.is_float(ty) {
            self.emit(ty, Inst::ConstFloat { ty, bits: 0 }, span)
        } else if ty == SsaTypeTable::PTR {
            self.emit(ty, Inst::ConstNull, span)
        } else {
            let slot = self.emit_entry_alloca(ty, 8);
            let sz = self
                .ml
                .type_cache
                .size_of(&self.ml.config.target, ty)
                .unwrap_or(0);
            if sz > 0 {
                let z8 = self.emit_const_int(SsaTypeTable::I8, 0, span);
                let len_v = self.emit_const_int(SsaTypeTable::I64, u128::from(sz), span);
                self.emit(
                    SsaTypeTable::VOID,
                    Inst::Memset {
                        dst: slot,
                        val: z8,
                        len: len_v,
                        volatile: false,
                    },
                    span,
                );
            }
            self.emit(
                ty,
                Inst::Load {
                    ptr: slot,
                    ty,
                    align: 1,
                    volatile: false,
                    atomic: None,
                },
                span,
            )
        }
    }

    fn prescan_labels(&mut self, stmt: &Stmt) {
        self.prescan_labels_at_depth(stmt, 0);
    }

    fn prescan_labels_at_depth(&mut self, stmt: &Stmt, depth: usize) {
        match stmt {
            Stmt::Label(name, _, inner, _) => {
                let is_local = self
                    .local_label_prescan_scopes
                    .iter()
                    .any(|s| s.contains(name));
                if !is_local {
                    if !self.labels.contains_key(name) {
                        let bb = self.fb.new_block(format!("lbl.{name}"));
                        self.labels.insert(name.clone(), bb);
                    }
                    self.label_scope_depths.entry(name.clone()).or_insert(depth);
                }
                self.prescan_labels_at_depth(inner, depth);
            }
            Stmt::Compound(items, _) => {
                let d = depth + 1;
                let mut locals = BTreeSet::new();
                for item in items {
                    if let BlockItem::LocalLabels(names, _) = item {
                        for n in names {
                            locals.insert(n.clone());
                        }
                    }
                }
                let pushed = !locals.is_empty();
                if pushed {
                    self.local_label_prescan_scopes.push(locals);
                }
                for item in items {
                    match item {
                        BlockItem::Stmt(s) => self.prescan_labels_at_depth(s, d),
                        BlockItem::Decl(decl) => {
                            for id in &decl.declarators {
                                if let Some(init) = &id.init {
                                    self.prescan_labels_in_init(init, d);
                                }
                            }
                        }
                        BlockItem::StaticAssert(_) | BlockItem::LocalLabels(..) => {}
                    }
                }
                if pushed {
                    self.local_label_prescan_scopes.pop();
                }
            }
            Stmt::Expr(Some(e), _) => self.prescan_labels_in_expr(e, depth),
            Stmt::If {
                cond,
                then_branch,
                else_branch,
                ..
            } => {
                self.prescan_labels_in_expr(cond, depth);
                self.prescan_labels_at_depth(then_branch, depth);
                if let Some(el) = else_branch {
                    self.prescan_labels_at_depth(el, depth);
                }
            }
            Stmt::Switch { cond, body, .. } => {
                self.prescan_labels_in_expr(cond, depth);
                self.prescan_labels_at_depth(body, depth + 1);
            }
            Stmt::While { cond, body, .. } => {
                self.prescan_labels_in_expr(cond, depth);
                self.prescan_labels_at_depth(body, depth + 1);
            }
            Stmt::DoWhile { body, cond, .. } => {
                self.prescan_labels_at_depth(body, depth + 1);
                self.prescan_labels_in_expr(cond, depth);
            }
            Stmt::For {
                init,
                cond,
                step,
                body,
                ..
            } => {
                let init_d = depth + 1;
                if let Some(fi) = init {
                    match fi.as_ref() {
                        ForInit::Decl(decl) => {
                            for id in &decl.declarators {
                                if let Some(i) = &id.init {
                                    self.prescan_labels_in_init(i, init_d);
                                }
                            }
                        }
                        ForInit::Expr(e) => self.prescan_labels_in_expr(e, init_d),
                    }
                }
                if let Some(c) = cond {
                    self.prescan_labels_in_expr(c, init_d);
                }
                if let Some(st) = step {
                    self.prescan_labels_in_expr(st, init_d);
                }
                self.prescan_labels_at_depth(body, init_d + 1);
            }
            Stmt::Case { stmt: body, .. } | Stmt::Default(body, _) => {
                self.prescan_labels_at_depth(body, depth);
            }
            Stmt::Return(Some(e), _) | Stmt::GotoExpr(e, _) => {
                self.prescan_labels_in_expr(e, depth);
            }
            _ => {}
        }
    }

    fn prescan_labels_in_init(&mut self, init: &Initializer, depth: usize) {
        match init {
            Initializer::Expr(e) => self.prescan_labels_in_expr(e, depth),
            Initializer::List(items, _) => {
                for item in items {
                    self.prescan_labels_in_init(&item.init, depth);
                }
            }
        }
    }

    fn prescan_labels_in_expr(&mut self, expr: &Expr, depth: usize) {
        match &expr.kind {
            ExprKind::StmtExpr(items) => {
                let d = depth + 1;
                let mut locals = BTreeSet::new();
                for item in items {
                    if let BlockItem::LocalLabels(names, _) = item {
                        for n in names {
                            locals.insert(n.clone());
                        }
                    }
                }
                let pushed = !locals.is_empty();
                if pushed {
                    self.local_label_prescan_scopes.push(locals);
                }
                for item in items {
                    if let BlockItem::Stmt(s) = item {
                        self.prescan_labels_at_depth(s, d);
                    }
                }
                if pushed {
                    self.local_label_prescan_scopes.pop();
                }
            }
            ExprKind::Paren(e)
            | ExprKind::Unary(_, e)
            | ExprKind::PostInc(e)
            | ExprKind::PostDec(e)
            | ExprKind::Cast(_, e)
            | ExprKind::VaArg(e, _) => self.prescan_labels_in_expr(e, depth),
            ExprKind::Binary(_, a, b)
            | ExprKind::Assign(_, a, b)
            | ExprKind::Comma(a, b)
            | ExprKind::Index(a, b) => {
                self.prescan_labels_in_expr(a, depth);
                self.prescan_labels_in_expr(b, depth);
            }
            ExprKind::Conditional {
                cond,
                then_expr,
                else_expr,
            } => {
                self.prescan_labels_in_expr(cond, depth);
                if let Some(t) = then_expr {
                    self.prescan_labels_in_expr(t, depth);
                }
                self.prescan_labels_in_expr(else_expr, depth);
            }
            ExprKind::Call(callee, args) => {
                self.prescan_labels_in_expr(callee, depth);
                for a in args {
                    self.prescan_labels_in_expr(a, depth);
                }
            }
            ExprKind::Member(e, _) | ExprKind::PtrMember(e, _) => {
                self.prescan_labels_in_expr(e, depth);
            }
            ExprKind::CompoundLiteral(_, init) => self.prescan_labels_in_init(init, depth),
            _ => {}
        }
    }

    fn push_local_labels(&mut self, items: &[BlockItem]) -> bool {
        let mut scope = BTreeMap::new();
        let depth = self.cleanup_stack.len();
        for item in items {
            if let BlockItem::LocalLabels(names, _) = item {
                for name in names {
                    let id = self.next_local_label_id;
                    self.next_local_label_id += 1;
                    let bb = self.fb.new_block(format!("llbl.{name}.{id}"));
                    scope.insert(name.clone(), (bb, depth));
                }
            }
        }
        if scope.is_empty() {
            false
        } else {
            self.local_label_scopes.push(scope);
            true
        }
    }

    fn resolve_label_with_depth(&mut self, name: &str) -> (BlockIdAlias, usize) {
        for scope in self.local_label_scopes.iter().rev() {
            if let Some(&entry) = scope.get(name) {
                return entry;
            }
        }
        let bb = self.get_or_create_label(name);
        let depth = self.label_scope_depths.get(name).copied().unwrap_or(0);
        (bb, depth)
    }

    fn lower_stmt_expr_tail(&mut self, stmt: &Stmt) -> Option<RValue> {
        match stmt {
            Stmt::Expr(Some(e), _) => Some(self.lower_expr_rvalue(e)),
            Stmt::Label(name, _, inner, _) => {
                let (lbl_bb, _) = self.resolve_label_with_depth(name);
                if !self.terminated {
                    self.terminate(Term::Br(lbl_bb));
                }
                self.switch_to_block(lbl_bb);
                self.lower_stmt_expr_tail(inner)
            }
            Stmt::Default(inner, _) => {
                let def_bb = self.new_block("switch.default");
                if !self.terminated {
                    self.terminate(Term::Br(def_bb));
                }
                if let Some(ctx) = self.switch_stack.last_mut() {
                    if ctx.default_bb.is_none() {
                        ctx.default_bb = Some(def_bb);
                    }
                }
                self.switch_to_block(def_bb);
                self.lower_stmt_expr_tail(inner)
            }
            other => {
                self.lower_stmt(other);
                None
            }
        }
    }

    fn get_or_create_label(&mut self, name: &str) -> BlockIdAlias {
        if let Some(&bb) = self.labels.get(name) {
            return bb;
        }
        let bb = self.fb.new_block(format!("lbl.{name}"));
        self.labels.insert(name.to_owned(), bb);
        bb
    }

    fn get_or_create_label_tag(&mut self, name: &str) -> u64 {
        let (bb, _) = self.resolve_label_with_depth(name);
        if let Some(&tag) = self.label_tag_by_bb.get(&bb) {
            return tag;
        }
        let tag = self.next_label_tag;
        self.next_label_tag += 1;
        self.label_ids.entry(name.to_owned()).or_insert(tag);
        self.label_tag_by_bb.insert(bb, tag);
        self.addr_taken_labels.push((tag, bb));
        tag
    }

    fn emit_cleanup_call(&mut self, var_ptr: ValueId, fn_name: &str, span: Option<&SourceSpan>) {
        let fid = if let Some(f) = self.ml.ensure_func_id_by_name(fn_name) {
            f
        } else {
            self.ml
                .get_or_declare_func(fn_name, vec![SsaTypeTable::PTR], SsaTypeTable::VOID, false)
        };
        let (param_tys, _, ret_ty, _) = self.ml.func_sigs.get(&fid).cloned().unwrap_or_else(|| {
            (
                vec![SsaTypeTable::PTR],
                vec![CTypeArena::VOID_PTR],
                SsaTypeTable::VOID,
                false,
            )
        });
        let mut args = Vec::new();
        if !param_tys.is_empty() {
            args.push(var_ptr);
        }
        self.emit(ret_ty, Inst::Call { callee: fid, args }, span);
    }

    fn emit_cleanups_in_scope(&mut self, items: &[(ValueId, String)], span: Option<&SourceSpan>) {
        for (ptr, fn_name) in items.iter().rev() {
            self.emit_cleanup_call(*ptr, fn_name, span);
        }
    }

    fn emit_all_cleanups(&mut self, span: Option<&SourceSpan>) {
        let scopes = self.cleanup_stack.clone();
        for scope in scopes.iter().rev() {
            self.emit_cleanups_in_scope(&scope.items, span);
        }
    }

    fn emit_cleanups_down_to(&mut self, target_depth: usize, span: Option<&SourceSpan>) {
        if self.cleanup_stack.len() <= target_depth {
            return;
        }
        let scopes: Vec<CleanupScope> = self.cleanup_stack[target_depth..].to_vec();
        for scope in scopes.iter().rev() {
            self.emit_cleanups_in_scope(&scope.items, span);
        }
    }

    fn emit_cleanups_for_break(&mut self, span: Option<&SourceSpan>) {
        let scopes = self.cleanup_stack.clone();
        for scope in scopes.iter().rev() {
            self.emit_cleanups_in_scope(&scope.items, span);
            if scope.is_loop || scope.is_switch {
                break;
            }
        }
    }

    fn emit_cleanups_for_continue(&mut self, span: Option<&SourceSpan>) {
        let scopes = self.cleanup_stack.clone();
        for scope in scopes.iter().rev() {
            self.emit_cleanups_in_scope(&scope.items, span);
            if scope.is_loop {
                break;
            }
        }
    }

    fn lower_local_static_decl(
        &mut self,
        sym_id: SymbolId,
        sym: &crate::c_v2::SymbolInfo,
        init_decl: &crate::c_v2::InitDeclarator,
    ) {
        if self.ml.sym_globals.contains_key(&sym_id) {
            return;
        }
        let mangled = format!("{}.{}.{}", self.fn_name, sym.name, self.ml.next_static_id);
        self.ml.next_static_id += 1;
        let ssa_ty = self.ml.lower_value_type(sym.ty);
        let align = (sym.min_align as u32)
            .max(self.ml.c_alignof(sym.ty))
            .next_power_of_two();
        let is_const = self.ml.checked.types.get(sym.ty).is_const;
        let gid = self.ml.mb.add_global(GlobalData {
            name: mangled,
            ty: ssa_ty,
            linkage: Linkage::Internal,
            is_const,
            align,
            section: sym.section.clone(),
            init: GlobalInit::ZeroInit,
            span: Some(init_decl.span.clone()),
        });
        self.ml.global_types.insert(gid, ssa_ty);
        self.ml.sym_globals.insert(sym_id, gid);
        if sym.is_used {
            self.ml.mb.mark_used(SymbolRef::Global(gid));
        }
        if let Some(init) = &init_decl.init {
            let (eff_ty, ginit) = self.ml.lower_global_init(sym.ty, ssa_ty, init);
            self.ml.mb.set_global_init(gid, eff_ty, ginit);
            self.ml.global_types.insert(gid, eff_ty);
        }
    }

    fn alloc_dead_decl_slots(&mut self, decl: &Declaration) {
        for (idx, init_decl) in decl.declarators.iter().enumerate() {
            let Some(sym_id) = self.ml.checked.init_decl_symbol(decl.decl_id as u32, idx) else {
                continue;
            };
            let sym = self.ml.checked.symbols[sym_id.0 as usize].clone();
            match sym.kind {
                SymbolKind::Typedef | SymbolKind::EnumConst | SymbolKind::Func => continue,
                SymbolKind::Var | SymbolKind::Param => {}
            }
            if sym.storage == SymbolStorage::Extern {
                continue;
            }
            if sym.storage == SymbolStorage::Static {
                self.lower_local_static_decl(sym_id, &sym, init_decl);
                continue;
            }
            if matches!(
                self.ml.checked.types.get(sym.ty).kind,
                CTypeKind::Array { len: None, .. }
            ) {
                continue;
            }
            let ssa_ty = self.ml.lower_value_type(sym.ty);
            let align = (sym.min_align as u32)
                .max(self.ml.c_alignof(sym.ty))
                .next_power_of_two();
            let slot = self.emit_entry_alloca(ssa_ty, align);
            self.locals.insert(
                sym_id,
                LocalVar {
                    ptr: slot,
                    c_ty: sym.ty,
                    align,
                    is_volatile: self.ml.checked.types.get(sym.ty).is_volatile,
                    is_atomic: self.ml.checked.types.get(sym.ty).is_atomic,
                },
            );
        }
    }

    fn lower_stmt(&mut self, stmt: &Stmt) {
        match stmt {
            Stmt::Compound(items, span) => {
                self.cleanup_stack.push(CleanupScope {
                    is_loop: false,
                    is_switch: false,
                    items: Vec::new(),
                });
                let pushed_lbls = self.push_local_labels(items);
                for (idx, item) in items.iter().enumerate() {
                    if matches!(item, BlockItem::LocalLabels(..)) {
                        continue;
                    }
                    if self.terminated {
                        if !items[idx..].iter().any(block_item_has_target_label) {
                            break;
                        }
                        if !block_item_has_target_label(item) {
                            if let BlockItem::Decl(d) = item {
                                self.alloc_dead_decl_slots(d);
                            }
                            continue;
                        }
                    }
                    match item {
                        BlockItem::Decl(d) => self.lower_local_decl(d),
                        BlockItem::Stmt(s) => self.lower_stmt(s),
                        BlockItem::StaticAssert(_) | BlockItem::LocalLabels(..) => {}
                    }
                }
                if pushed_lbls {
                    self.local_label_scopes.pop();
                }
                if let Some(scope) = self.cleanup_stack.pop() {
                    if !self.terminated {
                        self.emit_cleanups_in_scope(&scope.items, Some(span));
                    }
                }
            }
            Stmt::Decl(d) => self.lower_local_decl(d),
            Stmt::Expr(Some(e), _) => {
                let _ = self.lower_expr_rvalue(e);
            }
            Stmt::Expr(None, _) | Stmt::Error(_) => {}
            Stmt::If {
                cond,
                then_branch,
                else_branch,
                span,
            } => {
                let _ = span;
                if let Some(cv) = self.ml.eval_const_bool(cond) {
                    let then_lbl = stmt_has_target_label(then_branch);
                    let else_lbl = else_branch.as_deref().is_some_and(stmt_has_target_label);
                    if cv {
                        if !else_lbl {
                            self.lower_stmt(then_branch);
                            return;
                        }
                        let end_bb = self.new_block("if.end");
                        self.lower_stmt(then_branch);
                        if !self.terminated {
                            self.terminate(Term::Br(end_bb));
                        }
                        self.terminated = true;
                        if let Some(el) = else_branch {
                            self.lower_stmt(el);
                            if !self.terminated {
                                self.terminate(Term::Br(end_bb));
                            }
                        }
                        self.switch_to_block(end_bb);
                        return;
                    } else {
                        if !then_lbl {
                            if let Some(el) = else_branch {
                                self.lower_stmt(el);
                            }
                            return;
                        }
                        let else_bb = if else_branch.is_some() {
                            self.new_block("if.else")
                        } else {
                            self.new_block("if.end")
                        };
                        let end_bb = if else_branch.is_some() {
                            self.new_block("if.end")
                        } else {
                            else_bb
                        };
                        if !self.terminated {
                            self.terminate(Term::Br(else_bb));
                        }
                        self.terminated = true;
                        self.lower_stmt(then_branch);
                        if !self.terminated {
                            self.terminate(Term::Br(end_bb));
                        }
                        if let Some(el) = else_branch {
                            self.switch_to_block(else_bb);
                            self.lower_stmt(el);
                            if !self.terminated {
                                self.terminate(Term::Br(end_bb));
                            }
                        }
                        self.switch_to_block(end_bb);
                        return;
                    }
                }
                let c = self.lower_cond_i1(cond);
                let then_bb = self.new_block("if.then");
                let else_bb = if else_branch.is_some() {
                    self.new_block("if.else")
                } else {
                    self.new_block("if.end")
                };
                let end_bb = if else_branch.is_some() {
                    self.new_block("if.end")
                } else {
                    else_bb
                };
                self.terminate(Term::CondBr {
                    cond: c,
                    then_bb,
                    else_bb,
                });
                self.switch_to_block(then_bb);
                self.lower_stmt(then_branch);
                if !self.terminated {
                    self.terminate(Term::Br(end_bb));
                }
                if let Some(el) = else_branch {
                    self.switch_to_block(else_bb);
                    self.lower_stmt(el);
                    if !self.terminated {
                        self.terminate(Term::Br(end_bb));
                    }
                }
                self.switch_to_block(end_bb);
            }
            Stmt::While { cond, body, .. } => {
                if self.ml.eval_const_bool(cond) == Some(false) && !stmt_has_target_label(body) {
                    return;
                }
                let cond_bb = self.new_block("while.cond");
                let body_bb = self.new_block("while.body");
                let end_bb = self.new_block("while.end");
                if !self.terminated {
                    self.terminate(Term::Br(cond_bb));
                }
                self.switch_to_block(cond_bb);
                let c = self.lower_cond_i1(cond);
                self.terminate(Term::CondBr {
                    cond: c,
                    then_bb: body_bb,
                    else_bb: end_bb,
                });
                self.loop_stack.push(LoopTargets {
                    continue_bb: cond_bb,
                    break_bb: end_bb,
                });
                self.cleanup_stack.push(CleanupScope {
                    is_loop: true,
                    is_switch: false,
                    items: Vec::new(),
                });
                self.switch_to_block(body_bb);
                self.lower_stmt(body);
                if let Some(scope) = self.cleanup_stack.pop() {
                    if !self.terminated {
                        self.emit_cleanups_in_scope(&scope.items, None);
                    }
                }
                if !self.terminated {
                    self.terminate(Term::Br(cond_bb));
                }
                self.loop_stack.pop();
                self.switch_to_block(end_bb);
            }
            Stmt::DoWhile { body, cond, .. } => {
                let body_bb = self.new_block("do.body");
                let cond_bb = self.new_block("do.cond");
                let end_bb = self.new_block("do.end");
                if !self.terminated {
                    self.terminate(Term::Br(body_bb));
                }
                self.loop_stack.push(LoopTargets {
                    continue_bb: cond_bb,
                    break_bb: end_bb,
                });
                self.cleanup_stack.push(CleanupScope {
                    is_loop: true,
                    is_switch: false,
                    items: Vec::new(),
                });
                self.switch_to_block(body_bb);
                self.lower_stmt(body);
                if let Some(scope) = self.cleanup_stack.pop() {
                    if !self.terminated {
                        self.emit_cleanups_in_scope(&scope.items, None);
                    }
                }
                if !self.terminated {
                    self.terminate(Term::Br(cond_bb));
                }
                self.loop_stack.pop();
                self.switch_to_block(cond_bb);
                let c = self.lower_cond_i1(cond);
                self.terminate(Term::CondBr {
                    cond: c,
                    then_bb: body_bb,
                    else_bb: end_bb,
                });
                self.switch_to_block(end_bb);
            }
            Stmt::For {
                init,
                cond,
                step,
                body,
                ..
            } => {
                // Separate `for`-init scope (`is_loop: false`) from loop-body scope (`is_loop: true`)
                // so `continue` does NOT run cleanups on `for`-init variables (P1 #4).
                self.cleanup_stack.push(CleanupScope {
                    is_loop: false,
                    is_switch: false,
                    items: Vec::new(),
                });
                if let Some(fi) = init {
                    match fi.as_ref() {
                        ForInit::Decl(d) => self.lower_local_decl(d),
                        ForInit::Expr(e) => {
                            let _ = self.lower_expr_rvalue(e);
                        }
                    }
                }
                if cond.as_ref().and_then(|c| self.ml.eval_const_bool(c)) == Some(false)
                    && !stmt_has_target_label(body)
                {
                    if let Some(init_scope) = self.cleanup_stack.pop() {
                        if !self.terminated {
                            self.emit_cleanups_in_scope(&init_scope.items, None);
                        }
                    }
                    return;
                }
                let cond_bb = self.new_block("for.cond");
                let body_bb = self.new_block("for.body");
                let step_bb = self.new_block("for.step");
                let end_bb = self.new_block("for.end");
                if !self.terminated {
                    self.terminate(Term::Br(cond_bb));
                }
                self.switch_to_block(cond_bb);
                if let Some(c_expr) = cond {
                    let c = self.lower_cond_i1(c_expr);
                    self.terminate(Term::CondBr {
                        cond: c,
                        then_bb: body_bb,
                        else_bb: end_bb,
                    });
                } else {
                    self.terminate(Term::Br(body_bb));
                }
                self.loop_stack.push(LoopTargets {
                    continue_bb: step_bb,
                    break_bb: end_bb,
                });
                self.cleanup_stack.push(CleanupScope {
                    is_loop: true,
                    is_switch: false,
                    items: Vec::new(),
                });
                self.switch_to_block(body_bb);
                self.lower_stmt(body);
                if let Some(body_scope) = self.cleanup_stack.pop() {
                    if !self.terminated {
                        self.emit_cleanups_in_scope(&body_scope.items, None);
                    }
                }
                if !self.terminated {
                    self.terminate(Term::Br(step_bb));
                }
                self.loop_stack.pop();
                self.switch_to_block(step_bb);
                if let Some(st) = step {
                    let _ = self.lower_expr_rvalue(st);
                }
                if !self.terminated {
                    self.terminate(Term::Br(cond_bb));
                }
                self.switch_to_block(end_bb);
                if let Some(init_scope) = self.cleanup_stack.pop() {
                    self.emit_cleanups_in_scope(&init_scope.items, None);
                }
            }
            Stmt::Switch { cond, body, span } => {
                let raw_rv = self.lower_expr_rvalue(cond);
                // P1 #14: promote switch scrutinee to `int` (or wider) per C integer promotions.
                let promoted_c = if self.ml.type_cache.is_int(raw_rv.ssa_ty) {
                    self.ml.checked.types.int_promote(raw_rv.c_ty)
                } else {
                    CTypeArena::INT
                };
                let promoted_ssa = self.ml.lower_value_type(promoted_c);
                let scrut_ty = if self.ml.type_cache.is_int(promoted_ssa) {
                    promoted_ssa
                } else {
                    SsaTypeTable::I32
                };
                let scrut = self.cast_to_ssa(raw_rv, promoted_c, scrut_ty, Some(&cond.span));
                let scrut_bits = self.ml.type_cache.int_bits(scrut_ty).unwrap_or(32);
                let scrut_signed = self.ml.c_is_signed(promoted_c);

                let switch_bb = self.cur_bb;
                let end_bb = self.new_block("switch.end");
                self.terminated = true;

                self.switch_stack.push(SwitchCtx {
                    break_bb: end_bb,
                    default_bb: None,
                    cases: Vec::new(),
                    seen_values: BTreeSet::new(),
                    scrutinee_bits: scrut_bits,
                    scrutinee_signed: scrut_signed,
                });
                self.cleanup_stack.push(CleanupScope {
                    is_loop: false,
                    is_switch: true,
                    items: Vec::new(),
                });

                let body_dead = self.new_block("switch.body");
                self.switch_to_block(body_dead);
                self.lower_stmt(body);
                if let Some(scope) = self.cleanup_stack.pop() {
                    if !self.terminated {
                        self.emit_cleanups_in_scope(&scope.items, Some(span));
                    }
                }
                if !self.terminated {
                    self.terminate(Term::Br(end_bb));
                }
                let ctx = self.switch_stack.pop().expect("switch ctx");
                let default_bb = ctx.default_bb.unwrap_or(end_bb);
                self.fb.terminate(
                    switch_bb,
                    Term::Switch {
                        scrutinee: scrut,
                        default_bb,
                        cases: ctx.cases,
                    },
                );
                self.switch_to_block(end_bb);
            }
            Stmt::Case {
                low, high, stmt, ..
            } => {
                let case_bb = self.new_block("case");
                if !self.terminated {
                    self.terminate(Term::Br(case_bb));
                }
                if let Some(ctx) = self.switch_stack.last_mut() {
                    let lo_cv = self.ml.eval_const_expr(low);
                    let hi_cv = high.as_ref().and_then(|h| self.ml.eval_const_expr(h));
                    let valid_range = match (lo_cv, hi_cv) {
                        (Some(lo), Some(hi)) => {
                            if ctx.scrutinee_signed {
                                lo.as_i128().unwrap_or(0) <= hi.as_i128().unwrap_or(0)
                            } else {
                                lo.as_u128().unwrap_or(0) <= hi.as_u128().unwrap_or(0)
                            }
                        }
                        _ => true,
                    };
                    if valid_range {
                        let lo_val = lo_cv
                            .and_then(|v| {
                                if ctx.scrutinee_signed {
                                    v.as_i128().map(|x| x as u128)
                                } else {
                                    v.as_u128()
                                }
                            })
                            .unwrap_or(0);
                        let hi_val = hi_cv
                            .and_then(|v| {
                                if ctx.scrutinee_signed {
                                    v.as_i128().map(|x| x as u128)
                                } else {
                                    v.as_u128()
                                }
                            })
                            .unwrap_or(lo_val);
                        // Guard against huge GCC case ranges exhausting memory.
                        let count = hi_val.wrapping_sub(lo_val).min(4096);
                        for offset in 0..=count {
                            let raw = lo_val.wrapping_add(offset);
                            let masked = mask_to_bits(ctx.scrutinee_bits, raw);
                            if ctx.seen_values.insert(masked) {
                                ctx.cases.push((masked, case_bb));
                            }
                        }
                    }
                }
                self.switch_to_block(case_bb);
                self.lower_stmt(stmt);
            }
            Stmt::Default(inner, _) => {
                let def_bb = self.new_block("default");
                if !self.terminated {
                    self.terminate(Term::Br(def_bb));
                }
                if let Some(ctx) = self.switch_stack.last_mut() {
                    if ctx.default_bb.is_none() {
                        ctx.default_bb = Some(def_bb);
                    }
                }
                self.switch_to_block(def_bb);
                self.lower_stmt(inner);
            }
            Stmt::Label(name, _, inner, _) => {
                let (lbl_bb, _) = self.resolve_label_with_depth(name);
                if !self.terminated {
                    self.terminate(Term::Br(lbl_bb));
                }
                self.switch_to_block(lbl_bb);
                self.lower_stmt(inner);
            }
            Stmt::Goto(name, span) => {
                let (target, target_depth) = self.resolve_label_with_depth(name);
                self.emit_cleanups_down_to(target_depth, Some(span));
                self.terminate(Term::Br(target));
            }
            Stmt::GotoExpr(expr, span) => {
                let rv = self.lower_expr_rvalue(expr);
                let tag_val = if rv.ssa_ty == SsaTypeTable::PTR {
                    self.emit(
                        SsaTypeTable::I64,
                        Inst::PtrToInt {
                            val: rv.val,
                            to: SsaTypeTable::I64,
                        },
                        Some(span),
                    )
                } else {
                    self.cast_int(rv.val, rv.ssa_ty, SsaTypeTable::I64, false, Some(span))
                };
                if let Some(min_depth) = self
                    .label_ids
                    .keys()
                    .filter_map(|k| self.label_scope_depths.get(k).copied())
                    .min()
                {
                    self.emit_cleanups_down_to(min_depth, Some(span));
                }
                let mut seen = BTreeSet::new();
                let mut cases = Vec::new();
                for &(tag, bb) in &self.addr_taken_labels {
                    if seen.insert(tag) {
                        cases.push((u128::from(tag), bb));
                    }
                }
                if cases.is_empty() {
                    self.terminate(Term::Trap(TrapCode::Unreachable));
                } else {
                    let default_bb = cases[0].1;
                    self.terminate(Term::Switch {
                        scrutinee: tag_val,
                        default_bb,
                        cases,
                    });
                }
            }
            Stmt::Break(span) => {
                self.emit_cleanups_for_break(Some(span));
                let target = self.cleanup_stack.iter().rev().find_map(|s| {
                    if s.is_loop {
                        self.loop_stack.last().map(|l| l.break_bb)
                    } else if s.is_switch {
                        self.switch_stack.last().map(|sw| sw.break_bb)
                    } else {
                        None
                    }
                });
                if let Some(bb) = target {
                    self.terminate(Term::Br(bb));
                }
            }
            Stmt::Continue(span) => {
                self.emit_cleanups_for_continue(Some(span));
                if let Some(l) = self.loop_stack.last() {
                    let bb = l.continue_bb;
                    self.terminate(Term::Br(bb));
                }
            }
            Stmt::Return(expr_opt, span) => {
                let ret_val = expr_opt.as_ref().map(|e| self.lower_expr_rvalue(e));
                self.emit_all_cleanups(Some(span));
                if self.ret_ty == SsaTypeTable::VOID {
                    self.terminate(Term::Ret(None));
                } else if let Some(rv) = ret_val {
                    let cast = self.cast_to_ssa(rv, self.ret_c_ty, self.ret_ty, Some(span));
                    self.terminate(Term::Ret(Some(cast)));
                } else {
                    let z = self.emit_zero_val(self.ret_ty, Some(span));
                    self.terminate(Term::Ret(Some(z)));
                }
            }
            Stmt::Asm(asm) => self.lower_asm_stmt(asm),
        }
    }

    fn lower_local_decl(&mut self, decl: &Declaration) {
        for (idx, init_decl) in decl.declarators.iter().enumerate() {
            let Some(sym_id) = self.ml.checked.init_decl_symbol(decl.decl_id as u32, idx) else {
                continue;
            };
            let sym = self.ml.checked.symbols[sym_id.0 as usize].clone();
            match sym.kind {
                SymbolKind::Typedef | SymbolKind::EnumConst | SymbolKind::Func => continue,
                SymbolKind::Var | SymbolKind::Param => {}
            }
            if sym.storage == SymbolStorage::Extern {
                continue;
            }
            if sym.storage == SymbolStorage::Static {
                self.lower_local_static_decl(sym_id, &sym, init_decl);
                continue;
            }

            // Check if this is a VLA (array with non-constant runtime size expression(s)).
            let c_kind = self.ml.checked.types.get(sym.ty).kind.clone();
            if let CTypeKind::Array { elem, len: None } = c_kind {
                if init_decl.init.is_none() {
                    let mut cur_elem = elem;
                    let mut dim_exprs: Vec<&Expr> = Vec::new();
                    for step in &init_decl.declarator.derived {
                        if let crate::c_v2::DerivedDecl::Array(arr) = step {
                            if let Some(sz_expr) = &arr.size {
                                dim_exprs.push(sz_expr.as_ref());
                            }
                            if let CTypeKind::Array { elem: next_e, .. } =
                                self.ml.checked.types.get(cur_elem).kind
                            {
                                cur_elem = next_e;
                            }
                        } else {
                            break;
                        }
                    }
                    // Innermost element type for 1D `int a[n];` is `elem` (`int`).
                    let alloc_elem = if dim_exprs.len() <= 1 { elem } else { cur_elem };
                    let count_val = if dim_exprs.is_empty() {
                        self.emit_const_int(SsaTypeTable::I64, 0, Some(&init_decl.span))
                    } else {
                        let mut prod: Option<ValueId> = None;
                        for de in dim_exprs {
                            let rv = self.lower_expr_rvalue(de);
                            let d64 = self.cast_int(
                                rv.val,
                                rv.ssa_ty,
                                SsaTypeTable::I64,
                                self.ml.c_is_signed(rv.c_ty),
                                Some(&de.span),
                            );
                            prod = Some(match prod {
                                None => d64,
                                Some(acc) => self.emit(
                                    SsaTypeTable::I64,
                                    Inst::BinOp {
                                        op: BinOp::Mul,
                                        lhs: acc,
                                        rhs: d64,
                                    },
                                    Some(&de.span),
                                ),
                            });
                        }
                        prod.unwrap()
                    };
                    let elem_ty = self.ml.lower_value_type(alloc_elem);
                    let align = self.ml.c_alignof(alloc_elem);
                    let vla_ptr = self.emit(
                        SsaTypeTable::PTR,
                        Inst::Alloca {
                            ty: elem_ty,
                            align,
                            count: Some(count_val),
                        },
                        Some(&init_decl.span),
                    );
                    self.locals.insert(
                        sym_id,
                        LocalVar {
                            ptr: vla_ptr,
                            c_ty: sym.ty,
                            align,
                            is_volatile: false,
                            is_atomic: false,
                        },
                    );
                    continue;
                }
            }

            let ssa_ty = self.ml.lower_value_type(sym.ty);
            let align = (sym.min_align as u32)
                .max(self.ml.c_alignof(sym.ty))
                .next_power_of_two();
            let slot = self.emit_entry_alloca(ssa_ty, align);
            let lv = LocalVar {
                ptr: slot,
                c_ty: sym.ty,
                align,
                is_volatile: self.ml.checked.types.get(sym.ty).is_volatile,
                is_atomic: self.ml.checked.types.get(sym.ty).is_atomic,
            };
            self.locals.insert(sym_id, lv);

            if let Some(init) = &init_decl.init {
                self.lower_local_init(slot, sym.ty, align, init);
            }

            if let Some(cleanup_fn) = sym.cleanup_fn {
                if let Some(scope) = self.cleanup_stack.last_mut() {
                    scope.items.push((slot, cleanup_fn));
                }
            }
        }
    }

    fn lower_local_init(&mut self, slot: ValueId, c_ty: CTypeId, align: u32, init: &Initializer) {
        let kind = self.ml.checked.types.get(c_ty).kind.clone();
        // Zero-fill top-level aggregates ONCE so nested designated initializers never wipe siblings.
        if let Initializer::List(_, span) = init {
            if matches!(kind, CTypeKind::Array { .. } | CTypeKind::Record(_)) {
                let total_sz = self.ml.c_sizeof(c_ty);
                if total_sz > 0 {
                    let z8 = self.emit_const_int(SsaTypeTable::I8, 0, Some(span));
                    let len_v =
                        self.emit_const_int(SsaTypeTable::I64, u128::from(total_sz), Some(span));
                    self.emit(
                        SsaTypeTable::VOID,
                        Inst::Memset {
                            dst: slot,
                            val: z8,
                            len: len_v,
                            volatile: false,
                        },
                        Some(span),
                    );
                }
            }
        }
        self.lower_local_init_inner(slot, c_ty, align, init);
    }

    fn try_unwrap_str_init(init: &Initializer) -> Option<&Expr> {
        match init {
            Initializer::Expr(e) => {
                let inner = unwrap_paren(e);
                matches!(inner.kind, ExprKind::Str(_)).then_some(inner)
            }
            Initializer::List(items, _) if items.len() == 1 && items[0].designators.is_empty() => {
                Self::try_unwrap_str_init(&items[0].init)
            }
            _ => None,
        }
    }

    fn emit_local_string_init(
        &mut self,
        slot: ValueId,
        c_ty: CTypeId,
        elem: CTypeId,
        len: Option<u64>,
        str_expr: &Expr,
    ) -> bool {
        let ExprKind::Str(parts) = &str_expr.kind else {
            return false;
        };
        let (bytes, prefix) = concat_string_lits(parts);
        let big_endian = self.ml.config.target.endianness == "big";
        let encoded = encode_c_string_bytes(&bytes, prefix, &self.ml.checked.types, big_endian);
        let elem_sz = self.ml.c_sizeof(elem).max(1);
        let unit_count = encoded.len() as u64 / elem_sz.max(1);
        let arr_len = len.unwrap_or(unit_count);
        let total_sz = self.ml.c_sizeof(c_ty).max(arr_len.saturating_mul(elem_sz));
        // Caller may have already zero-filled list inits, but for bare Expr string init zero tail.
        let gid = self.ml.intern_string_literal(&bytes, prefix);
        let src = self.emit(
            SsaTypeTable::PTR,
            Inst::ConstAddr {
                sym: SymbolRef::Global(gid),
            },
            Some(&str_expr.span),
        );
        let copy_n = (encoded.len() as u64).min(total_sz);
        if total_sz > copy_n {
            let z8 = self.emit_const_int(SsaTypeTable::I8, 0, Some(&str_expr.span));
            let len_v = self.emit_const_int(
                SsaTypeTable::I64,
                u128::from(total_sz),
                Some(&str_expr.span),
            );
            self.emit(
                SsaTypeTable::VOID,
                Inst::Memset {
                    dst: slot,
                    val: z8,
                    len: len_v,
                    volatile: false,
                },
                Some(&str_expr.span),
            );
        }
        let cn_v = self.emit_const_int(SsaTypeTable::I64, u128::from(copy_n), Some(&str_expr.span));
        self.emit(
            SsaTypeTable::VOID,
            Inst::Memcpy {
                dst: slot,
                src,
                len: cn_v,
                volatile: false,
                allow_overlap: false,
            },
            Some(&str_expr.span),
        );
        true
    }

    fn lower_local_init_inner(
        &mut self,
        slot: ValueId,
        c_ty: CTypeId,
        align: u32,
        init: &Initializer,
    ) {
        let kind = self.ml.checked.types.get(c_ty).kind.clone();
        // P0 #12 + P1 #13: string literal (bare or braced `{"hi"}`) initializing char/wide array.
        if let CTypeKind::Array { elem, len } = kind {
            let elem_kind = self.ml.checked.types.get(elem).kind.clone();
            if matches!(
                elem_kind,
                CTypeKind::Char
                    | CTypeKind::SChar
                    | CTypeKind::UChar
                    | CTypeKind::Short
                    | CTypeKind::UShort
                    | CTypeKind::Int
                    | CTypeKind::UInt
            ) {
                if let Some(str_e) = Self::try_unwrap_str_init(init) {
                    let _ = self.emit_local_string_init(slot, c_ty, elem, len, str_e);
                    return;
                }
            }
        }
        match (kind, init) {
            (CTypeKind::Array { elem, len }, Initializer::List(items, _)) => {
                let n = len.unwrap_or(items.len() as u64) as usize;
                let elem_sz = self.ml.c_sizeof(elem);
                let elem_align = self.ml.c_alignof(elem);
                let mut cursor = 0usize;
                let mut i = 0usize;
                while i < items.len() {
                    let item = &items[i];
                    if !item.designators.is_empty() {
                        let (start, end) = self.ml.eval_array_designator_range(item, cursor, n);
                        for idx in start..=end {
                            let off = (idx as u64).saturating_mul(elem_sz);
                            let elem_ptr = self.emit_byte_gep(slot, off, Some(&item.span));
                            self.apply_local_designators(
                                elem_ptr,
                                elem,
                                elem_align,
                                &item.designators[1..],
                                &item.init,
                                &item.span,
                            );
                        }
                        cursor = end.saturating_add(1);
                        i += 1;
                    } else if cursor < n {
                        let off = (cursor as u64).saturating_mul(elem_sz);
                        let elem_ptr = self.emit_byte_gep(slot, off, Some(&item.span));
                        let elem_is_agg = matches!(
                            self.ml.checked.types.get(elem).kind,
                            CTypeKind::Array { .. } | CTypeKind::Record(_)
                        );
                        if elem_is_agg && matches!(&item.init, Initializer::Expr(_)) {
                            self.lower_local_init_from_slice(
                                elem_ptr, elem, elem_align, items, &mut i,
                            );
                        } else {
                            self.lower_local_init_inner(elem_ptr, elem, elem_align, &item.init);
                            i += 1;
                        }
                        cursor += 1;
                    } else {
                        i += 1;
                    }
                }
            }
            (CTypeKind::Record(rid), Initializer::List(items, _)) => {
                let rec = self.ml.checked.types.record(rid).clone();
                let mut cursor = 0usize;
                let mut i = 0usize;
                while i < items.len() {
                    let item = &items[i];
                    if let Some(Designator::Field(fname, _)) = item.designators.first() {
                        if let Some(found) = self.ml.checked.types.lookup_field(rid, fname) {
                            let fptr =
                                self.emit_byte_gep(slot, found.byte_offset, Some(&item.span));
                            if let Some(bw) = found.bit_width {
                                if item.designators.len() == 1 {
                                    if let Initializer::Expr(e) = &item.init {
                                        let rv = self.lower_expr_rvalue(e);
                                        let bf = BitfieldAccess {
                                            bit_offset: found.bit_offset.unwrap_or(0),
                                            bit_width: bw,
                                            storage_unit_bytes: found
                                                .storage_unit_bytes
                                                .unwrap_or(4),
                                            signed: self.ml.c_is_signed(found.ty),
                                        };
                                        self.store_bitfield(
                                            fptr, bf, found.ty, false, rv, &item.span,
                                        );
                                    }
                                }
                            } else {
                                let fa = self.ml.c_alignof(found.ty);
                                self.apply_local_designators(
                                    fptr,
                                    found.ty,
                                    fa,
                                    &item.designators[1..],
                                    &item.init,
                                    &item.span,
                                );
                            }
                            if let Some(p) = rec
                                .fields
                                .iter()
                                .position(|f| f.name.as_deref() == Some(fname.as_str()))
                            {
                                cursor = p + 1;
                            }
                            i += 1;
                            continue;
                        }
                    }
                    if let Some(f) = rec.fields.get(cursor) {
                        let fptr = self.emit_byte_gep(slot, f.byte_offset, Some(&item.span));
                        if let Some(bw) = f.bit_width {
                            if let Initializer::Expr(e) = &item.init {
                                let rv = self.lower_expr_rvalue(e);
                                let bf = BitfieldAccess {
                                    bit_offset: f.bit_offset.unwrap_or(0),
                                    bit_width: bw,
                                    storage_unit_bytes: f.storage_unit_bytes.unwrap_or(4),
                                    signed: self.ml.c_is_signed(f.ty),
                                };
                                self.store_bitfield(fptr, bf, f.ty, false, rv, &item.span);
                            }
                            i += 1;
                        } else {
                            let fa = self.ml.c_alignof(f.ty);
                            let f_is_agg = matches!(
                                self.ml.checked.types.get(f.ty).kind,
                                CTypeKind::Array { .. } | CTypeKind::Record(_)
                            );
                            if f_is_agg && matches!(&item.init, Initializer::Expr(_)) {
                                self.lower_local_init_from_slice(fptr, f.ty, fa, items, &mut i);
                            } else {
                                self.lower_local_init_inner(fptr, f.ty, fa, &item.init);
                                i += 1;
                            }
                        }
                    } else {
                        i += 1;
                    }
                    cursor += 1;
                }
            }
            (_, Initializer::Expr(e)) => {
                if self.ml.c_is_record(c_ty).is_some() {
                    if let Some(src_lv) = self.try_lower_lvalue(e) {
                        let sz = self.ml.c_sizeof(c_ty);
                        if sz > 0 {
                            let len_v = self.emit_const_int(
                                SsaTypeTable::I64,
                                u128::from(sz),
                                Some(&e.span),
                            );
                            self.emit(
                                SsaTypeTable::VOID,
                                Inst::Memcpy {
                                    dst: slot,
                                    src: src_lv.ptr,
                                    len: len_v,
                                    volatile: src_lv.is_volatile,
                                    allow_overlap: false,
                                },
                                Some(&e.span),
                            );
                        }
                        return;
                    }
                }
                let rv = self.lower_expr_rvalue(e);
                self.store_to_ptr(slot, c_ty, align, false, false, rv, &e.span);
            }
            (_, Initializer::List(items, span)) => {
                if let Some(first) = items.first() {
                    self.lower_local_init_inner(slot, c_ty, align, &first.init);
                } else {
                    // C23 empty initializer on scalar: `int x = {};`.
                    let ssa_ty = self.ml.lower_value_type(c_ty);
                    let z = self.emit_zero_val(ssa_ty, Some(span));
                    self.emit(
                        SsaTypeTable::VOID,
                        Inst::Store {
                            ptr: slot,
                            val: z,
                            align,
                            volatile: false,
                            atomic: None,
                        },
                        Some(span),
                    );
                }
            }
        }
    }

    fn apply_local_designators(
        &mut self,
        slot: ValueId,
        c_ty: CTypeId,
        align: u32,
        desigs: &[Designator],
        init: &Initializer,
        span: &SourceSpan,
    ) {
        let Some((first, rest)) = desigs.split_first() else {
            self.lower_local_init_inner(slot, c_ty, align, init);
            return;
        };
        match (self.ml.checked.types.get(c_ty).kind.clone(), first) {
            (CTypeKind::Array { elem, len }, Designator::Index(idx_e, _)) => {
                let idx = self
                    .ml
                    .eval_const_expr(idx_e)
                    .and_then(|v| v.as_u64())
                    .unwrap_or(0) as usize;
                let n = len.unwrap_or(idx as u64 + 1) as usize;
                if idx < n {
                    let off = (idx as u64).saturating_mul(self.ml.c_sizeof(elem));
                    let ep = self.emit_byte_gep(slot, off, Some(span));
                    self.apply_local_designators(
                        ep,
                        elem,
                        self.ml.c_alignof(elem),
                        rest,
                        init,
                        span,
                    );
                }
            }
            (CTypeKind::Array { elem, len }, Designator::IndexRange(lo_e, hi_e, _)) => {
                let lo = self
                    .ml
                    .eval_const_expr(lo_e)
                    .and_then(|v| v.as_u64())
                    .unwrap_or(0) as usize;
                let hi = self
                    .ml
                    .eval_const_expr(hi_e)
                    .and_then(|v| v.as_u64())
                    .unwrap_or(lo as u64) as usize;
                let n = len.unwrap_or(hi as u64 + 1) as usize;
                if lo <= hi {
                    let esz = self.ml.c_sizeof(elem);
                    let ea = self.ml.c_alignof(elem);
                    for idx in lo..=hi.min(n.saturating_sub(1)) {
                        let ep =
                            self.emit_byte_gep(slot, (idx as u64).saturating_mul(esz), Some(span));
                        self.apply_local_designators(ep, elem, ea, rest, init, span);
                    }
                }
            }
            (CTypeKind::Record(rid), Designator::Field(fname, _)) => {
                if let Some(found) = self.ml.checked.types.lookup_field(rid, fname) {
                    let fptr = self.emit_byte_gep(slot, found.byte_offset, Some(span));
                    if let Some(bw) = found.bit_width {
                        if rest.is_empty() {
                            if let Initializer::Expr(e) = init {
                                let rv = self.lower_expr_rvalue(e);
                                let bf = BitfieldAccess {
                                    bit_offset: found.bit_offset.unwrap_or(0),
                                    bit_width: bw,
                                    storage_unit_bytes: found.storage_unit_bytes.unwrap_or(4),
                                    signed: self.ml.c_is_signed(found.ty),
                                };
                                self.store_bitfield(fptr, bf, found.ty, false, rv, span);
                            }
                        }
                    } else {
                        self.apply_local_designators(
                            fptr,
                            found.ty,
                            self.ml.c_alignof(found.ty),
                            rest,
                            init,
                            span,
                        );
                    }
                }
            }
            _ => self.lower_local_init_inner(slot, c_ty, align, init),
        }
    }

    fn lower_local_init_from_slice(
        &mut self,
        slot: ValueId,
        c_ty: CTypeId,
        align: u32,
        items: &[InitItem],
        idx: &mut usize,
    ) {
        if *idx >= items.len() {
            return;
        }
        let kind = self.ml.checked.types.get(c_ty).kind.clone();
        match kind {
            CTypeKind::Array { elem, len } => {
                if let Some(str_e) = Self::try_unwrap_str_init(&items[*idx].init) {
                    let elem_kind = self.ml.checked.types.get(elem).kind.clone();
                    if matches!(
                        elem_kind,
                        CTypeKind::Char
                            | CTypeKind::SChar
                            | CTypeKind::UChar
                            | CTypeKind::Short
                            | CTypeKind::UShort
                            | CTypeKind::Int
                            | CTypeKind::UInt
                    ) {
                        let _ = self.emit_local_string_init(slot, c_ty, elem, len, str_e);
                        *idx += 1;
                        return;
                    }
                }
                let n = len.unwrap_or(0) as usize;
                let esz = self.ml.c_sizeof(elem);
                let ea = self.ml.c_alignof(elem);
                let elem_is_agg = matches!(
                    self.ml.checked.types.get(elem).kind,
                    CTypeKind::Array { .. } | CTypeKind::Record(_)
                );
                for k in 0..n {
                    if *idx >= items.len() || !items[*idx].designators.is_empty() {
                        break;
                    }
                    let ep = self.emit_byte_gep(
                        slot,
                        (k as u64).saturating_mul(esz),
                        Some(&items[*idx].span),
                    );
                    if elem_is_agg && matches!(&items[*idx].init, Initializer::Expr(_)) {
                        self.lower_local_init_from_slice(ep, elem, ea, items, idx);
                    } else {
                        self.lower_local_init_inner(ep, elem, ea, &items[*idx].init);
                        *idx += 1;
                    }
                }
            }
            CTypeKind::Record(rid) => {
                let rec = self.ml.checked.types.record(rid).clone();
                for f in &rec.fields {
                    if *idx >= items.len() || !items[*idx].designators.is_empty() {
                        break;
                    }
                    let fp = self.emit_byte_gep(slot, f.byte_offset, Some(&items[*idx].span));
                    if let Some(bw) = f.bit_width {
                        if let Initializer::Expr(e) = &items[*idx].init {
                            let rv = self.lower_expr_rvalue(e);
                            let bf = BitfieldAccess {
                                bit_offset: f.bit_offset.unwrap_or(0),
                                bit_width: bw,
                                storage_unit_bytes: f.storage_unit_bytes.unwrap_or(4),
                                signed: self.ml.c_is_signed(f.ty),
                            };
                            self.store_bitfield(fp, bf, f.ty, false, rv, &items[*idx].span);
                        }
                        *idx += 1;
                    } else {
                        let fa = self.ml.c_alignof(f.ty);
                        let f_is_agg = matches!(
                            self.ml.checked.types.get(f.ty).kind,
                            CTypeKind::Array { .. } | CTypeKind::Record(_)
                        );
                        if f_is_agg && matches!(&items[*idx].init, Initializer::Expr(_)) {
                            self.lower_local_init_from_slice(fp, f.ty, fa, items, idx);
                        } else {
                            self.lower_local_init_inner(fp, f.ty, fa, &items[*idx].init);
                            *idx += 1;
                        }
                    }
                }
            }
            _ => {
                self.lower_local_init_inner(slot, c_ty, align, &items[*idx].init);
                *idx += 1;
            }
        }
    }

    fn emit_byte_gep(
        &mut self,
        base: ValueId,
        byte_offset: u64,
        span: Option<&SourceSpan>,
    ) -> ValueId {
        if byte_offset == 0 {
            return base;
        }
        let off = self.emit_const_int(SsaTypeTable::I64, u128::from(byte_offset), span);
        self.emit(
            SsaTypeTable::PTR,
            Inst::Gep {
                base,
                base_ty: SsaTypeTable::I8,
                indices: vec![GepIndex::Elem(off)],
            },
            span,
        )
    }

    fn load_from_lvalue(&mut self, lv: &LValue, span: &SourceSpan) -> RValue {
        if let Some(bf) = lv.bitfield {
            return self.load_bitfield(lv.ptr, bf, lv.c_ty, lv.is_volatile, span);
        }
        let kind = self.ml.checked.types.get(lv.c_ty).kind.clone();
        if matches!(kind, CTypeKind::Array { .. } | CTypeKind::Func { .. }) {
            return RValue {
                val: lv.ptr,
                c_ty: lv.c_ty,
                ssa_ty: SsaTypeTable::PTR,
            };
        }
        let ssa_ty = self.ml.lower_value_type(lv.c_ty);
        let atomic = if lv.is_atomic {
            Some(AtomicOrdering::SeqCst)
        } else {
            None
        };
        let val = self.emit(
            ssa_ty,
            Inst::Load {
                ptr: lv.ptr,
                ty: ssa_ty,
                align: lv.align,
                volatile: lv.is_volatile,
                atomic,
            },
            Some(span),
        );
        RValue {
            val,
            c_ty: lv.c_ty,
            ssa_ty,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn store_to_ptr(
        &mut self,
        ptr: ValueId,
        dst_c_ty: CTypeId,
        align: u32,
        volatile: bool,
        is_atomic: bool,
        rv: RValue,
        span: &SourceSpan,
    ) -> RValue {
        let dst_ssa_ty = self.ml.lower_value_type(dst_c_ty);
        let coerced = self.cast_to_ssa(rv, dst_c_ty, dst_ssa_ty, Some(span));
        let atomic = if is_atomic {
            Some(AtomicOrdering::SeqCst)
        } else {
            None
        };
        self.emit(
            SsaTypeTable::VOID,
            Inst::Store {
                ptr,
                val: coerced,
                align,
                volatile,
                atomic,
            },
            Some(span),
        );
        RValue {
            val: coerced,
            c_ty: dst_c_ty,
            ssa_ty: dst_ssa_ty,
        }
    }

    fn load_bitfield(
        &mut self,
        unit_ptr: ValueId,
        bf: BitfieldAccess,
        field_c_ty: CTypeId,
        volatile: bool,
        span: &SourceSpan,
    ) -> RValue {
        let wide_bits = bf_wide_bits(bf.storage_unit_bytes);
        let wide_ty = self.ml.int_ssa_ty(wide_bits);
        let raw = self.load_bf_unit(unit_ptr, bf.storage_unit_bytes, wide_ty, volatile, span);
        let shifted = if bf.bit_offset > 0 {
            let sh = self.emit_const_int(wide_ty, u128::from(bf.bit_offset), Some(span));
            self.emit(
                wide_ty,
                Inst::BinOp {
                    op: BinOp::LShr,
                    lhs: raw,
                    rhs: sh,
                },
                Some(span),
            )
        } else {
            raw
        };
        let bw = bf.bit_width.min(u32::from(wide_bits));
        let extracted = if bf.signed && bw > 0 && bw < u32::from(wide_bits) {
            let amt = u128::from(wide_bits) - u128::from(bw);
            let amt_v = self.emit_const_int(wide_ty, amt, Some(span));
            let up = self.emit(
                wide_ty,
                Inst::BinOp {
                    op: BinOp::Shl,
                    lhs: shifted,
                    rhs: amt_v,
                },
                Some(span),
            );
            self.emit(
                wide_ty,
                Inst::BinOp {
                    op: BinOp::AShr,
                    lhs: up,
                    rhs: amt_v,
                },
                Some(span),
            )
        } else if !bf.signed && bw < u32::from(wide_bits) {
            let mask = if bw >= 128 {
                u128::MAX
            } else {
                (1u128 << bw) - 1
            };
            let mask_v = self.emit_const_int(wide_ty, mask, Some(span));
            self.emit(
                wide_ty,
                Inst::BinOp {
                    op: BinOp::And,
                    lhs: shifted,
                    rhs: mask_v,
                },
                Some(span),
            )
        } else {
            shifted
        };
        let dst_ssa = self.ml.lower_value_type(field_c_ty);
        let res = self.cast_int(extracted, wide_ty, dst_ssa, bf.signed, Some(span));
        RValue {
            val: res,
            c_ty: field_c_ty,
            ssa_ty: dst_ssa,
        }
    }

    fn store_bitfield(
        &mut self,
        unit_ptr: ValueId,
        bf: BitfieldAccess,
        field_c_ty: CTypeId,
        volatile: bool,
        rv: RValue,
        span: &SourceSpan,
    ) -> RValue {
        let wide_bits = bf_wide_bits(bf.storage_unit_bytes);
        let wide_ty = self.ml.int_ssa_ty(wide_bits);
        let old = self.load_bf_unit(unit_ptr, bf.storage_unit_bytes, wide_ty, volatile, span);
        let bw = bf.bit_width.min(u32::from(wide_bits));
        let val_wide = self.cast_to_ssa(rv, field_c_ty, wide_ty, Some(span));
        let field_mask = if bw >= 128 {
            u128::MAX
        } else {
            (1u128 << bw) - 1
        };
        let fmask_v = self.emit_const_int(wide_ty, field_mask, Some(span));
        let masked_new = self.emit(
            wide_ty,
            Inst::BinOp {
                op: BinOp::And,
                lhs: val_wide,
                rhs: fmask_v,
            },
            Some(span),
        );
        let shifted_new = if bf.bit_offset > 0 {
            let sh = self.emit_const_int(wide_ty, u128::from(bf.bit_offset), Some(span));
            self.emit(
                wide_ty,
                Inst::BinOp {
                    op: BinOp::Shl,
                    lhs: masked_new,
                    rhs: sh,
                },
                Some(span),
            )
        } else {
            masked_new
        };
        let shifted_mask = if bw >= 128 {
            u128::MAX
        } else {
            mask_to_bits(wide_bits, field_mask.wrapping_shl(bf.bit_offset))
        };
        let clear_mask = mask_to_bits(wide_bits, !shifted_mask);
        let cm_v = self.emit_const_int(wide_ty, clear_mask, Some(span));
        let cleared = self.emit(
            wide_ty,
            Inst::BinOp {
                op: BinOp::And,
                lhs: old,
                rhs: cm_v,
            },
            Some(span),
        );
        let combined = self.emit(
            wide_ty,
            Inst::BinOp {
                op: BinOp::Or,
                lhs: cleared,
                rhs: shifted_new,
            },
            Some(span),
        );
        self.store_bf_unit(
            unit_ptr,
            bf.storage_unit_bytes,
            wide_ty,
            combined,
            volatile,
            span,
        );
        // P0 #6: sign-extend signed bitfield store result (`s.x = -1` evaluates to `-1`, not `7`).
        let returned_wide = if bf.signed && bw > 0 && bw < u32::from(wide_bits) {
            let amt = u128::from(wide_bits) - u128::from(bw);
            let amt_v = self.emit_const_int(wide_ty, amt, Some(span));
            let up = self.emit(
                wide_ty,
                Inst::BinOp {
                    op: BinOp::Shl,
                    lhs: masked_new,
                    rhs: amt_v,
                },
                Some(span),
            );
            self.emit(
                wide_ty,
                Inst::BinOp {
                    op: BinOp::AShr,
                    lhs: up,
                    rhs: amt_v,
                },
                Some(span),
            )
        } else {
            masked_new
        };
        let dst_ssa = self.ml.lower_value_type(field_c_ty);
        let out = self.cast_int(returned_wide, wide_ty, dst_ssa, bf.signed, Some(span));
        RValue {
            val: out,
            c_ty: field_c_ty,
            ssa_ty: dst_ssa,
        }
    }

    fn load_bf_unit(
        &mut self,
        unit_ptr: ValueId,
        storage_unit_bytes: u64,
        wide_ty: SsaTypeId,
        volatile: bool,
        span: &SourceSpan,
    ) -> ValueId {
        if matches!(storage_unit_bytes, 1 | 2 | 4 | 8) {
            return self.emit(
                wide_ty,
                Inst::Load {
                    ptr: unit_ptr,
                    ty: wide_ty,
                    align: 1,
                    volatile,
                    atomic: None,
                },
                Some(span),
            );
        }
        // Multi-byte load honoring target endianness for non-power-of-two or >8-byte straddling bitfields.
        let big_endian = self.ml.config.target.endianness == "big";
        let n = storage_unit_bytes.clamp(1, 16);
        let mut acc = self.emit_const_int(wide_ty, 0, Some(span));
        for k in 0..n {
            let bp = self.emit_byte_gep(unit_ptr, k, Some(span));
            let b = self.emit(
                SsaTypeTable::I8,
                Inst::Load {
                    ptr: bp,
                    ty: SsaTypeTable::I8,
                    align: 1,
                    volatile,
                    atomic: None,
                },
                Some(span),
            );
            let z = self.cast_int(b, SsaTypeTable::I8, wide_ty, false, Some(span));
            let shift_bytes = if big_endian { n - 1 - k } else { k };
            let part = if shift_bytes > 0 {
                let sh = self.emit_const_int(wide_ty, u128::from(shift_bytes * 8), Some(span));
                self.emit(
                    wide_ty,
                    Inst::BinOp {
                        op: BinOp::Shl,
                        lhs: z,
                        rhs: sh,
                    },
                    Some(span),
                )
            } else {
                z
            };
            acc = self.emit(
                wide_ty,
                Inst::BinOp {
                    op: BinOp::Or,
                    lhs: acc,
                    rhs: part,
                },
                Some(span),
            );
        }
        acc
    }

    fn store_bf_unit(
        &mut self,
        unit_ptr: ValueId,
        storage_unit_bytes: u64,
        wide_ty: SsaTypeId,
        val: ValueId,
        volatile: bool,
        span: &SourceSpan,
    ) {
        if matches!(storage_unit_bytes, 1 | 2 | 4 | 8) {
            self.emit(
                SsaTypeTable::VOID,
                Inst::Store {
                    ptr: unit_ptr,
                    val,
                    align: 1,
                    volatile,
                    atomic: None,
                },
                Some(span),
            );
            return;
        }
        let big_endian = self.ml.config.target.endianness == "big";
        let n = storage_unit_bytes.clamp(1, 16);
        for k in 0..n {
            let shift_bytes = if big_endian { n - 1 - k } else { k };
            let shifted = if shift_bytes > 0 {
                let sh = self.emit_const_int(wide_ty, u128::from(shift_bytes * 8), Some(span));
                self.emit(
                    wide_ty,
                    Inst::BinOp {
                        op: BinOp::LShr,
                        lhs: val,
                        rhs: sh,
                    },
                    Some(span),
                )
            } else {
                val
            };
            let b = self.cast_int(shifted, wide_ty, SsaTypeTable::I8, false, Some(span));
            let bp = self.emit_byte_gep(unit_ptr, k, Some(span));
            self.emit(
                SsaTypeTable::VOID,
                Inst::Store {
                    ptr: bp,
                    val: b,
                    align: 1,
                    volatile,
                    atomic: None,
                },
                Some(span),
            );
        }
    }

    fn try_lower_lvalue(&mut self, expr: &Expr) -> Option<LValue> {
        match &expr.kind {
            ExprKind::Paren(inner) => self.try_lower_lvalue(inner),
            ExprKind::Ident(name) => {
                if let Some(sid) = self.ml.checked.expr_symbol(expr.expr_id) {
                    if let Some(lv) = self.locals.get(&sid).cloned() {
                        return Some(LValue {
                            ptr: lv.ptr,
                            c_ty: lv.c_ty,
                            align: lv.align,
                            is_volatile: lv.is_volatile,
                            is_atomic: lv.is_atomic,
                            bitfield: None,
                        });
                    }
                    if let Some(&gid) = self.ml.sym_globals.get(&sid) {
                        let sym = &self.ml.checked.symbols[sid.0 as usize];
                        let ptr = self.emit(
                            SsaTypeTable::PTR,
                            Inst::ConstAddr {
                                sym: SymbolRef::Global(gid),
                            },
                            Some(&expr.span),
                        );
                        return Some(LValue {
                            ptr,
                            c_ty: sym.ty,
                            align: self.ml.c_alignof(sym.ty),
                            is_volatile: self.ml.checked.types.get(sym.ty).is_volatile,
                            is_atomic: self.ml.checked.types.get(sym.ty).is_atomic,
                            bitfield: None,
                        });
                    }
                    if let Some(fid) = self.ml.ensure_func_id_by_sym(sid) {
                        let sym = &self.ml.checked.symbols[sid.0 as usize];
                        let ptr = self.emit(
                            SsaTypeTable::PTR,
                            Inst::ConstAddr {
                                sym: SymbolRef::Func(fid),
                            },
                            Some(&expr.span),
                        );
                        return Some(LValue {
                            ptr,
                            c_ty: sym.ty,
                            align: 1,
                            is_volatile: false,
                            is_atomic: false,
                            bitfield: None,
                        });
                    }
                }
                if let Some(&gid) = self.ml.file_globals.get(name) {
                    let c_ty = self.ml.checked.expr_type(expr.expr_id);
                    let ptr = self.emit(
                        SsaTypeTable::PTR,
                        Inst::ConstAddr {
                            sym: SymbolRef::Global(gid),
                        },
                        Some(&expr.span),
                    );
                    return Some(LValue {
                        ptr,
                        c_ty,
                        align: self.ml.c_alignof(c_ty),
                        is_volatile: self.ml.checked.types.get(c_ty).is_volatile,
                        is_atomic: self.ml.checked.types.get(c_ty).is_atomic,
                        bitfield: None,
                    });
                }
                if let Some(fid) = self.ml.ensure_func_id_by_name(name) {
                    let c_ty = self.ml.checked.expr_type(expr.expr_id);
                    let ptr = self.emit(
                        SsaTypeTable::PTR,
                        Inst::ConstAddr {
                            sym: SymbolRef::Func(fid),
                        },
                        Some(&expr.span),
                    );
                    return Some(LValue {
                        ptr,
                        c_ty,
                        align: 1,
                        is_volatile: false,
                        is_atomic: false,
                        bitfield: None,
                    });
                }
                None
            }
            ExprKind::Str(parts) => {
                let (bytes, prefix) = concat_string_lits(parts);
                let gid = self.ml.intern_string_literal(&bytes, prefix);
                let ptr = self.emit(
                    SsaTypeTable::PTR,
                    Inst::ConstAddr {
                        sym: SymbolRef::Global(gid),
                    },
                    Some(&expr.span),
                );
                Some(LValue {
                    ptr,
                    c_ty: self.ml.checked.expr_type(expr.expr_id),
                    align: 1,
                    is_volatile: false,
                    is_atomic: false,
                    bitfield: None,
                })
            }
            ExprKind::Unary(UnaryOp::Deref, inner) => {
                let rv = self.lower_expr_rvalue(inner);
                let ptr = self.ensure_ptr(rv, &inner.span);
                let pointee = match self.ml.checked.types.get(rv.c_ty).kind {
                    CTypeKind::Ptr(p) => p,
                    CTypeKind::Array { elem, .. } => elem,
                    _ => self.ml.checked.expr_type(expr.expr_id),
                };
                Some(LValue {
                    ptr,
                    c_ty: pointee,
                    align: self.ml.c_alignof(pointee),
                    is_volatile: self.ml.checked.types.get(pointee).is_volatile,
                    is_atomic: self.ml.checked.types.get(pointee).is_atomic,
                    bitfield: None,
                })
            }
            ExprKind::Index(base, idx) => {
                let base_rv = self.lower_expr_rvalue(base);
                let idx_rv = self.lower_expr_rvalue(idx);
                let elem_c_ty = match self.ml.checked.types.get(base_rv.c_ty).kind {
                    CTypeKind::Ptr(p) => p,
                    CTypeKind::Array { elem, .. } => elem,
                    _ => self.ml.checked.expr_type(expr.expr_id),
                };
                let elem_ssa = self.ml.lower_value_type(elem_c_ty);
                let base_ptr = self.ensure_ptr(base_rv, &base.span);
                let idx_i64 = self.cast_int(
                    idx_rv.val,
                    idx_rv.ssa_ty,
                    SsaTypeTable::I64,
                    self.ml.c_is_signed(idx_rv.c_ty),
                    Some(&idx.span),
                );
                let elem_ptr = self.emit(
                    SsaTypeTable::PTR,
                    Inst::Gep {
                        base: base_ptr,
                        base_ty: elem_ssa,
                        indices: vec![GepIndex::Elem(idx_i64)],
                    },
                    Some(&expr.span),
                );
                Some(LValue {
                    ptr: elem_ptr,
                    c_ty: elem_c_ty,
                    align: self.ml.c_alignof(elem_c_ty),
                    is_volatile: self.ml.checked.types.get(elem_c_ty).is_volatile,
                    is_atomic: self.ml.checked.types.get(elem_c_ty).is_atomic,
                    bitfield: None,
                })
            }
            ExprKind::Member(base, field) => {
                let base_lv = if let Some(lv) = self.try_lower_lvalue(base) {
                    lv
                } else {
                    let rv = self.lower_expr_rvalue(base);
                    let slot = self.emit_entry_alloca(rv.ssa_ty, self.ml.c_alignof(rv.c_ty));
                    self.emit(
                        SsaTypeTable::VOID,
                        Inst::Store {
                            ptr: slot,
                            val: rv.val,
                            align: self.ml.c_alignof(rv.c_ty),
                            volatile: false,
                            atomic: None,
                        },
                        Some(&base.span),
                    );
                    LValue {
                        ptr: slot,
                        c_ty: rv.c_ty,
                        align: self.ml.c_alignof(rv.c_ty),
                        is_volatile: false,
                        is_atomic: false,
                        bitfield: None,
                    }
                };
                self.lower_member_from_ptr(&base_lv, base_lv.c_ty, field, &expr.span)
            }
            ExprKind::PtrMember(base, field) => {
                let base_rv = self.lower_expr_rvalue(base);
                let ptr = self.ensure_ptr(base_rv, &base.span);
                let pointee = match self.ml.checked.types.get(base_rv.c_ty).kind {
                    CTypeKind::Ptr(p) => p,
                    CTypeKind::Array { elem, .. } => elem,
                    _ => base_rv.c_ty,
                };
                let fake_lv = LValue {
                    ptr,
                    c_ty: pointee,
                    align: self.ml.c_alignof(pointee),
                    is_volatile: self.ml.checked.types.get(pointee).is_volatile,
                    is_atomic: self.ml.checked.types.get(pointee).is_atomic,
                    bitfield: None,
                };
                self.lower_member_from_ptr(&fake_lv, pointee, field, &expr.span)
            }
            ExprKind::CompoundLiteral(_tn, init) => {
                let c_ty = self.ml.checked.expr_type(expr.expr_id);
                let ssa_ty = self.ml.lower_value_type(c_ty);
                let align = self.ml.c_alignof(c_ty);
                let slot = self.emit_entry_alloca(ssa_ty, align);
                self.lower_local_init(slot, c_ty, align, init);
                Some(LValue {
                    ptr: slot,
                    c_ty,
                    align,
                    is_volatile: false,
                    is_atomic: false,
                    bitfield: None,
                })
            }
            ExprKind::Generic { assocs, .. } => {
                let idx = self
                    .ml
                    .checked
                    .generic_selected
                    .get(&(expr.expr_id as u32))
                    .copied()?;
                self.try_lower_lvalue(&assocs.get(idx)?.expr)
            }
            ExprKind::ChooseExpr(cond, a, b) => {
                let use_a = self
                    .ml
                    .eval_const_expr(cond)
                    .is_some_and(|v| v.is_nonzero());
                if use_a {
                    self.try_lower_lvalue(a)
                } else {
                    self.try_lower_lvalue(b)
                }
            }
            _ => None,
        }
    }

    fn lower_member_from_ptr(
        &mut self,
        base_lv: &LValue,
        rec_c_ty: CTypeId,
        field_name: &str,
        span: &SourceSpan,
    ) -> Option<LValue> {
        let rid = self.ml.c_is_record(rec_c_ty)?;
        let found: FieldLookup = self.ml.checked.types.lookup_field(rid, field_name)?;
        let fptr = self.emit_byte_gep(base_lv.ptr, found.byte_offset, Some(span));
        let bitfield = found.bit_width.map(|bw| BitfieldAccess {
            bit_offset: found.bit_offset.unwrap_or(0),
            bit_width: bw,
            storage_unit_bytes: found.storage_unit_bytes.unwrap_or(4),
            signed: self.ml.c_is_signed(found.ty),
        });
        Some(LValue {
            ptr: fptr,
            c_ty: found.ty,
            align: if bitfield.is_some() {
                1
            } else {
                self.ml.c_alignof(found.ty)
            },
            is_volatile: base_lv.is_volatile || self.ml.checked.types.get(found.ty).is_volatile,
            is_atomic: self.ml.checked.types.get(found.ty).is_atomic,
            bitfield,
        })
    }

    fn lower_expr_rvalue(&mut self, expr: &Expr) -> RValue {
        let expr_c_ty = self.ml.checked.expr_type(expr.expr_id);
        if self.ml.va_list_decays_to_ptr()
            && matches!(self.ml.checked.types.get(expr_c_ty).kind, CTypeKind::VaList)
        {
            let inner = unwrap_paren(expr);
            if let ExprKind::Ident(_) = &inner.kind {
                if let Some(sid) = self.ml.checked.expr_symbol(inner.expr_id) {
                    if self.decayed_va_list_params.contains(&sid) {
                        if let Some(lv) = self.locals.get(&sid).cloned() {
                            let val = self.emit(
                                SsaTypeTable::PTR,
                                Inst::Load {
                                    ptr: lv.ptr,
                                    ty: SsaTypeTable::PTR,
                                    align: lv.align,
                                    volatile: lv.is_volatile,
                                    atomic: None,
                                },
                                Some(&expr.span),
                            );
                            return RValue {
                                val,
                                c_ty: CTypeArena::VOID_PTR,
                                ssa_ty: SsaTypeTable::PTR,
                            };
                        }
                    }
                }
            }
            if let Some(lv) = self.try_lower_lvalue(expr) {
                return RValue {
                    val: lv.ptr,
                    c_ty: CTypeArena::VOID_PTR,
                    ssa_ty: SsaTypeTable::PTR,
                };
            }
        }
        match &expr.kind {
            ExprKind::Paren(inner) => self.lower_expr_rvalue(inner),
            ExprKind::Int(lit) => {
                let c_ty = if matches!(self.ml.checked.types.get(expr_c_ty).kind, CTypeKind::Error)
                {
                    if lit.unsigned {
                        CTypeArena::UINT
                    } else {
                        CTypeArena::INT
                    }
                } else {
                    expr_c_ty
                };
                let ssa_ty = self.ml.lower_value_type(c_ty);
                let val = if self.ml.type_cache.is_int(ssa_ty) {
                    self.emit_const_int(ssa_ty, lit.value, Some(&expr.span))
                } else {
                    self.emit_const_int(SsaTypeTable::I32, lit.value, Some(&expr.span))
                };
                RValue {
                    val,
                    c_ty,
                    ssa_ty: if self.ml.type_cache.is_int(ssa_ty) {
                        ssa_ty
                    } else {
                        SsaTypeTable::I32
                    },
                }
            }
            ExprKind::Char(ch) => {
                let val =
                    self.emit_const_int(SsaTypeTable::I32, u128::from(ch.value), Some(&expr.span));
                RValue {
                    val,
                    c_ty: CTypeArena::INT,
                    ssa_ty: SsaTypeTable::I32,
                }
            }
            ExprKind::Bool(b) => {
                let val = self.emit_const_int(SsaTypeTable::I8, u128::from(*b), Some(&expr.span));
                RValue {
                    val,
                    c_ty: CTypeArena::BOOL,
                    ssa_ty: SsaTypeTable::I8,
                }
            }
            ExprKind::Nullptr => {
                let val = self.emit(SsaTypeTable::PTR, Inst::ConstNull, Some(&expr.span));
                RValue {
                    val,
                    c_ty: CTypeArena::VOID_PTR,
                    ssa_ty: SsaTypeTable::PTR,
                }
            }
            ExprKind::Float(f) => {
                let is_imag = is_imaginary_raw(&f.raw);
                if is_imag {
                    let elem_c = match f.suffix {
                        FloatSuffix::Float | FloatSuffix::Float32 => CTypeArena::FLOAT,
                        FloatSuffix::LongDouble => CTypeArena::LONG_DOUBLE,
                        _ => CTypeArena::DOUBLE,
                    };
                    let comp_c = match elem_c {
                        CTypeArena::FLOAT => CTypeArena::COMPLEX_FLOAT,
                        CTypeArena::LONG_DOUBLE => CTypeArena::COMPLEX_LONG_DOUBLE,
                        _ => CTypeArena::COMPLEX_DOUBLE,
                    };
                    let elem_ssa = self.ml.lower_value_type(elem_c);
                    let comp_ssa = self.ml.lower_value_type(comp_c);
                    let zero = self.emit(
                        elem_ssa,
                        Inst::ConstFloat {
                            ty: elem_ssa,
                            bits: 0,
                        },
                        Some(&expr.span),
                    );
                    let bits = match self.ml.type_cache.float_bits(elem_ssa) {
                        Some(32) => u128::from((f.value as f32).to_bits()),
                        Some(80) => {
                            if f.suffix == FloatSuffix::LongDouble {
                                f.f80_bits
                            } else {
                                crate::c_v2::f64_to_f80_bits(f.value)
                            }
                        }
                        _ => u128::from(f.value.to_bits()),
                    };
                    let im = self.emit(
                        elem_ssa,
                        Inst::ConstFloat { ty: elem_ssa, bits },
                        Some(&expr.span),
                    );
                    let val = self.make_complex(comp_ssa, zero, im, &expr.span);
                    return RValue {
                        val,
                        c_ty: comp_c,
                        ssa_ty: comp_ssa,
                    };
                }
                let c_ty = match f.suffix {
                    FloatSuffix::Float | FloatSuffix::Float32 => CTypeArena::FLOAT,
                    FloatSuffix::LongDouble => CTypeArena::LONG_DOUBLE,
                    _ => CTypeArena::DOUBLE,
                };
                let ssa_ty = self.ml.lower_value_type(c_ty);
                let bits = match self.ml.type_cache.float_bits(ssa_ty) {
                    Some(32) => u128::from((f.value as f32).to_bits()),
                    Some(80) => {
                        if f.suffix == FloatSuffix::LongDouble {
                            f.f80_bits
                        } else {
                            crate::c_v2::f64_to_f80_bits(f.value)
                        }
                    }
                    _ => u128::from(f.value.to_bits()),
                };
                let val = self.emit(
                    ssa_ty,
                    Inst::ConstFloat { ty: ssa_ty, bits },
                    Some(&expr.span),
                );
                RValue { val, c_ty, ssa_ty }
            }
            ExprKind::Str(parts) => {
                let (bytes, prefix) = concat_string_lits(parts);
                let gid = self.ml.intern_string_literal(&bytes, prefix);
                let ptr = self.emit(
                    SsaTypeTable::PTR,
                    Inst::ConstAddr {
                        sym: SymbolRef::Global(gid),
                    },
                    Some(&expr.span),
                );
                RValue {
                    val: ptr,
                    c_ty: CTypeArena::CONST_CHAR_PTR,
                    ssa_ty: SsaTypeTable::PTR,
                }
            }
            ExprKind::LabelAddr(name) => {
                let tag = self.get_or_create_label_tag(name);
                let iv = self.emit_const_int(self.ml.ptr_int_ty, u128::from(tag), Some(&expr.span));
                let ptr = self.emit(
                    SsaTypeTable::PTR,
                    Inst::IntToPtr {
                        val: iv,
                        to: SsaTypeTable::PTR,
                    },
                    Some(&expr.span),
                );
                RValue {
                    val: ptr,
                    c_ty: CTypeArena::VOID_PTR,
                    ssa_ty: SsaTypeTable::PTR,
                }
            }
            ExprKind::Ident(name) => {
                if matches!(
                    name.as_str(),
                    "__func__" | "__FUNCTION__" | "__PRETTY_FUNCTION__"
                ) {
                    let bytes = self.fn_name.clone().into_bytes();
                    let gid = self.ml.intern_string_literal(&bytes, StringPrefix::None);
                    let ptr = self.emit(
                        SsaTypeTable::PTR,
                        Inst::ConstAddr {
                            sym: SymbolRef::Global(gid),
                        },
                        Some(&expr.span),
                    );
                    return RValue {
                        val: ptr,
                        c_ty: CTypeArena::CONST_CHAR_PTR,
                        ssa_ty: SsaTypeTable::PTR,
                    };
                }
                if let Some(sid) = self.ml.checked.expr_symbol(expr.expr_id) {
                    let sym = &self.ml.checked.symbols[sid.0 as usize];
                    if sym.kind == SymbolKind::EnumConst {
                        let val_i = sym.const_val.unwrap_or(0) as u128;
                        let ssa_ty = self.ml.lower_value_type(sym.ty);
                        let ty = if self.ml.type_cache.is_int(ssa_ty) {
                            ssa_ty
                        } else {
                            SsaTypeTable::I32
                        };
                        let v = self.emit_const_int(ty, val_i, Some(&expr.span));
                        return RValue {
                            val: v,
                            c_ty: sym.ty,
                            ssa_ty: ty,
                        };
                    }
                }
                if let Some((reg, g_c_ty)) = self.lookup_global_reg(expr) {
                    return self.lower_global_reg_read(&reg, g_c_ty, &expr.span);
                }
                if let Some(lv) = self.try_lower_lvalue(expr) {
                    self.load_from_lvalue(&lv, &expr.span)
                } else {
                    let ssa_ty = self.ml.lower_value_type(expr_c_ty);
                    let v = self.emit_zero_val(ssa_ty, Some(&expr.span));
                    RValue {
                        val: v,
                        c_ty: expr_c_ty,
                        ssa_ty,
                    }
                }
            }
            ExprKind::Member(..)
            | ExprKind::PtrMember(..)
            | ExprKind::Index(..)
            | ExprKind::CompoundLiteral(..) => {
                if let Some(lv) = self.try_lower_lvalue(expr) {
                    self.load_from_lvalue(&lv, &expr.span)
                } else {
                    let ssa_ty = self.ml.lower_value_type(expr_c_ty);
                    let v = self.emit_zero_val(ssa_ty, Some(&expr.span));
                    RValue {
                        val: v,
                        c_ty: expr_c_ty,
                        ssa_ty,
                    }
                }
            }
            ExprKind::Unary(op, inner) => self.lower_unary(*op, inner, expr_c_ty, &expr.span),
            ExprKind::PostInc(inner) => self.lower_inc_dec(inner, true, false, &expr.span),
            ExprKind::PostDec(inner) => self.lower_inc_dec(inner, false, false, &expr.span),
            ExprKind::Binary(op, lhs, rhs) => {
                self.lower_binary(*op, lhs, rhs, expr_c_ty, &expr.span)
            }
            ExprKind::Assign(op, lhs, rhs) => self.lower_assign(*op, lhs, rhs, &expr.span),
            ExprKind::Conditional {
                cond,
                then_expr,
                else_expr,
            } => {
                self.lower_conditional(cond, then_expr.as_deref(), else_expr, expr_c_ty, &expr.span)
            }
            ExprKind::Comma(a, b) => {
                let _ = self.lower_expr_rvalue(a);
                self.lower_expr_rvalue(b)
            }
            ExprKind::Cast(tn, inner) => {
                let dst_c_ty = self.ml.checked.type_name_type(tn.type_name_id);
                let rv = self.lower_expr_rvalue(inner);
                if matches!(self.ml.checked.types.get(dst_c_ty).kind, CTypeKind::Void) {
                    let z = self.emit_const_int(SsaTypeTable::I8, 0, Some(&expr.span));
                    return RValue {
                        val: z,
                        c_ty: CTypeArena::VOID,
                        ssa_ty: SsaTypeTable::I8,
                    };
                }
                self.cast_value(rv, dst_c_ty, &expr.span)
            }
            ExprKind::Call(callee, args) => self.lower_call(callee, args, expr_c_ty, &expr.span),
            ExprKind::SizeofType(tn) => {
                let ty = self.ml.checked.type_name_type(tn.type_name_id);
                let sz = self.ml.c_sizeof(ty);
                let v = self.emit_const_int(self.ml.ptr_int_ty, u128::from(sz), Some(&expr.span));
                RValue {
                    val: v,
                    c_ty: expr_c_ty,
                    ssa_ty: self.ml.ptr_int_ty,
                }
            }
            ExprKind::SizeofExpr(inner) => {
                let ty = self.ml.checked.expr_type(inner.expr_id);
                let sz = self.ml.c_sizeof(ty);
                let v = self.emit_const_int(self.ml.ptr_int_ty, u128::from(sz), Some(&expr.span));
                RValue {
                    val: v,
                    c_ty: expr_c_ty,
                    ssa_ty: self.ml.ptr_int_ty,
                }
            }
            ExprKind::AlignofType(tn) => {
                let ty = self.ml.checked.type_name_type(tn.type_name_id);
                let al = u64::from(self.ml.c_alignof(ty));
                let v = self.emit_const_int(self.ml.ptr_int_ty, u128::from(al), Some(&expr.span));
                RValue {
                    val: v,
                    c_ty: expr_c_ty,
                    ssa_ty: self.ml.ptr_int_ty,
                }
            }
            ExprKind::AlignofExpr(inner) => {
                let ty = self.ml.checked.expr_type(inner.expr_id);
                let al = u64::from(self.ml.c_alignof(ty));
                let v = self.emit_const_int(self.ml.ptr_int_ty, u128::from(al), Some(&expr.span));
                RValue {
                    val: v,
                    c_ty: expr_c_ty,
                    ssa_ty: self.ml.ptr_int_ty,
                }
            }
            ExprKind::Offsetof(tn, steps) => {
                let ssa_ty = self.ml.lower_value_type(expr_c_ty);
                let ty = if self.ml.type_cache.is_int(ssa_ty) {
                    ssa_ty
                } else {
                    self.ml.ptr_int_ty
                };
                if let Some(cv) = self.ml.checked.const_values.get(&(expr.expr_id as u32)) {
                    let v = self.emit_const_int(ty, cv.as_u128().unwrap_or(0), Some(&expr.span));
                    return RValue {
                        val: v,
                        c_ty: expr_c_ty,
                        ssa_ty: ty,
                    };
                }
                let mut cur_ty = self.ml.checked.type_name_type(tn.type_name_id);
                let mut const_off: u64 = 0;
                let mut dyn_acc: Option<ValueId> = None;
                for step in steps {
                    match step {
                        OffsetofStep::Field(name) => {
                            let CTypeKind::Record(rid) = self.ml.checked.types.get(cur_ty).kind
                            else {
                                break;
                            };
                            let Some(found) = self.ml.checked.types.lookup_field(rid, name) else {
                                break;
                            };
                            const_off = const_off.wrapping_add(found.byte_offset);
                            cur_ty = found.ty;
                        }
                        OffsetofStep::Index(idx_expr) => {
                            let CTypeKind::Array { elem, .. } =
                                self.ml.checked.types.get(cur_ty).kind
                            else {
                                break;
                            };
                            let elem_sz = self.ml.c_sizeof(elem);
                            if let Some(cv) =
                                self.ml.eval_const_expr(idx_expr).and_then(|v| v.as_i128())
                            {
                                const_off = const_off
                                    .wrapping_add((cv as i64).wrapping_mul(elem_sz as i64) as u64);
                            } else {
                                let rv = self.lower_expr_rvalue(idx_expr);
                                let idx_val = self.cast_int(
                                    rv.val,
                                    rv.ssa_ty,
                                    ty,
                                    self.ml.c_is_signed(rv.c_ty),
                                    Some(&idx_expr.span),
                                );
                                if elem_sz != 0 {
                                    let scaled = if elem_sz == 1 {
                                        idx_val
                                    } else {
                                        let sz_val = self.emit_const_int(
                                            ty,
                                            u128::from(elem_sz),
                                            Some(&idx_expr.span),
                                        );
                                        self.emit(
                                            ty,
                                            Inst::BinOp {
                                                op: BinOp::Mul,
                                                lhs: idx_val,
                                                rhs: sz_val,
                                            },
                                            Some(&idx_expr.span),
                                        )
                                    };
                                    dyn_acc = Some(match dyn_acc {
                                        None => scaled,
                                        Some(acc) => self.emit(
                                            ty,
                                            Inst::BinOp {
                                                op: BinOp::Add,
                                                lhs: acc,
                                                rhs: scaled,
                                            },
                                            Some(&expr.span),
                                        ),
                                    });
                                }
                            }
                            cur_ty = elem;
                        }
                    }
                }
                let val = match dyn_acc {
                    None => self.emit_const_int(ty, u128::from(const_off), Some(&expr.span)),
                    Some(acc) if const_off == 0 => acc,
                    Some(acc) => {
                        let off_val =
                            self.emit_const_int(ty, u128::from(const_off), Some(&expr.span));
                        self.emit(
                            ty,
                            Inst::BinOp {
                                op: BinOp::Add,
                                lhs: acc,
                                rhs: off_val,
                            },
                            Some(&expr.span),
                        )
                    }
                };
                RValue {
                    val,
                    c_ty: expr_c_ty,
                    ssa_ty: ty,
                }
            }
            ExprKind::TypesCompatibleP(..) => {
                let cv = self
                    .ml
                    .checked
                    .const_values
                    .get(&(expr.expr_id as u32))
                    .and_then(|v| v.as_u128())
                    .unwrap_or(0);
                let ssa_ty = self.ml.lower_value_type(expr_c_ty);
                let ty = if self.ml.type_cache.is_int(ssa_ty) {
                    ssa_ty
                } else {
                    self.ml.ptr_int_ty
                };
                let v = self.emit_const_int(ty, cv, Some(&expr.span));
                RValue {
                    val: v,
                    c_ty: expr_c_ty,
                    ssa_ty: ty,
                }
            }
            ExprKind::Generic { assocs, .. } => {
                if let Some(&idx) = self.ml.checked.generic_selected.get(&(expr.expr_id as u32)) {
                    if let Some(a) = assocs.get(idx) {
                        return self.lower_expr_rvalue(&a.expr);
                    }
                }
                let ssa_ty = self.ml.lower_value_type(expr_c_ty);
                let v = self.emit_zero_val(ssa_ty, Some(&expr.span));
                RValue {
                    val: v,
                    c_ty: expr_c_ty,
                    ssa_ty,
                }
            }
            ExprKind::ChooseExpr(cond, a, b) => {
                let use_a = self
                    .ml
                    .eval_const_expr(cond)
                    .is_some_and(|v| v.is_nonzero());
                if use_a {
                    self.lower_expr_rvalue(a)
                } else {
                    self.lower_expr_rvalue(b)
                }
            }
            ExprKind::StmtExpr(items) => {
                self.cleanup_stack.push(CleanupScope {
                    is_loop: false,
                    is_switch: false,
                    items: Vec::new(),
                });
                let pushed_lbls = self.push_local_labels(items);
                let mut last: Option<RValue> = None;
                for (i, item) in items.iter().enumerate() {
                    let is_last = i + 1 == items.len();
                    match item {
                        BlockItem::Decl(d) => {
                            self.lower_local_decl(d);
                            if is_last {
                                last = None;
                            }
                        }
                        BlockItem::Stmt(s) if is_last => {
                            last = self.lower_stmt_expr_tail(s);
                        }
                        BlockItem::Stmt(s) => {
                            self.lower_stmt(s);
                        }
                        BlockItem::StaticAssert(_) | BlockItem::LocalLabels(..) => {}
                    }
                }
                if pushed_lbls {
                    self.local_label_scopes.pop();
                }
                if let Some(scope) = self.cleanup_stack.pop() {
                    if !self.terminated {
                        self.emit_cleanups_in_scope(&scope.items, Some(&expr.span));
                    }
                }
                last.unwrap_or_else(|| {
                    let ssa_ty = self.ml.lower_value_type(expr_c_ty);
                    let v = self.emit_zero_val(ssa_ty, Some(&expr.span));
                    RValue {
                        val: v,
                        c_ty: expr_c_ty,
                        ssa_ty,
                    }
                })
            }
            ExprKind::VaArg(ap, tn) => {
                let ap_ptr = self.lower_va_list_ptr(ap);
                let dst_c_ty = self.ml.checked.type_name_type(tn.type_name_id);
                let dst_ssa = self.ml.lower_value_type(dst_c_ty);
                let v = self.emit(
                    dst_ssa,
                    Inst::VaArg {
                        ap: ap_ptr,
                        ty: dst_ssa,
                    },
                    Some(&expr.span),
                );
                RValue {
                    val: v,
                    c_ty: dst_c_ty,
                    ssa_ty: dst_ssa,
                }
            }
            ExprKind::Error => {
                let v = self.emit_const_int(SsaTypeTable::I32, 0, Some(&expr.span));
                RValue {
                    val: v,
                    c_ty: CTypeArena::INT,
                    ssa_ty: SsaTypeTable::I32,
                }
            }
        }
    }

    fn lower_unary(
        &mut self,
        op: UnaryOp,
        inner: &Expr,
        res_c_ty: CTypeId,
        span: &SourceSpan,
    ) -> RValue {
        match op {
            UnaryOp::AddrOf => {
                let ptr = if let Some(lv) = self.try_lower_lvalue(inner) {
                    lv.ptr
                } else {
                    let rv = self.lower_expr_rvalue(inner);
                    let slot = self.emit_entry_alloca(rv.ssa_ty, self.ml.c_alignof(rv.c_ty));
                    self.emit(
                        SsaTypeTable::VOID,
                        Inst::Store {
                            ptr: slot,
                            val: rv.val,
                            align: self.ml.c_alignof(rv.c_ty),
                            volatile: false,
                            atomic: None,
                        },
                        Some(span),
                    );
                    slot
                };
                RValue {
                    val: ptr,
                    c_ty: res_c_ty,
                    ssa_ty: SsaTypeTable::PTR,
                }
            }
            UnaryOp::Deref => {
                let rv = self.lower_expr_rvalue(inner);
                let ptr = self.ensure_ptr(rv, &inner.span);
                let pointee = match self.ml.checked.types.get(rv.c_ty).kind {
                    CTypeKind::Ptr(p) => p,
                    CTypeKind::Array { elem, .. } => elem,
                    _ => res_c_ty,
                };
                let lv = LValue {
                    ptr,
                    c_ty: pointee,
                    align: self.ml.c_alignof(pointee),
                    is_volatile: self.ml.checked.types.get(pointee).is_volatile,
                    is_atomic: self.ml.checked.types.get(pointee).is_atomic,
                    bitfield: None,
                };
                self.load_from_lvalue(&lv, span)
            }
            UnaryOp::PreInc => self.lower_inc_dec(inner, true, true, span),
            UnaryOp::PreDec => self.lower_inc_dec(inner, false, true, span),
            UnaryOp::Plus => self.lower_expr_rvalue(inner),
            UnaryOp::RealPart => {
                let rv = self.lower_expr_rvalue(inner);
                if self.ml.c_is_complex(rv.c_ty) {
                    let (re, _im, elem_ssa) = self.extract_complex(rv.val, rv.ssa_ty, span);
                    RValue {
                        val: re,
                        c_ty: self.ml.complex_elem_c_ty(rv.c_ty),
                        ssa_ty: elem_ssa,
                    }
                } else {
                    rv
                }
            }
            UnaryOp::ImagPart => {
                let rv = self.lower_expr_rvalue(inner);
                if self.ml.c_is_complex(rv.c_ty) {
                    let (_re, im, elem_ssa) = self.extract_complex(rv.val, rv.ssa_ty, span);
                    RValue {
                        val: im,
                        c_ty: self.ml.complex_elem_c_ty(rv.c_ty),
                        ssa_ty: elem_ssa,
                    }
                } else {
                    let val = if self.ml.type_cache.is_float(rv.ssa_ty) {
                        self.emit(
                            rv.ssa_ty,
                            Inst::ConstFloat {
                                ty: rv.ssa_ty,
                                bits: 0,
                            },
                            Some(span),
                        )
                    } else {
                        self.emit_const_int(rv.ssa_ty, 0, Some(span))
                    };
                    RValue {
                        val,
                        c_ty: rv.c_ty,
                        ssa_ty: rv.ssa_ty,
                    }
                }
            }
            UnaryOp::Minus => {
                let rv = self.lower_expr_rvalue(inner);
                if self.ml.c_is_complex(rv.c_ty) {
                    let (re, im, elem_ssa) = self.extract_complex(rv.val, rv.ssa_ty, span);
                    let nre = self.emit(
                        elem_ssa,
                        Inst::UnaryOp {
                            op: SsaUnaryOp::FNeg,
                            operand: re,
                        },
                        Some(span),
                    );
                    let nim = self.emit(
                        elem_ssa,
                        Inst::UnaryOp {
                            op: SsaUnaryOp::FNeg,
                            operand: im,
                        },
                        Some(span),
                    );
                    let val = self.make_complex(rv.ssa_ty, nre, nim, span);
                    return RValue {
                        val,
                        c_ty: rv.c_ty,
                        ssa_ty: rv.ssa_ty,
                    };
                }
                if self.ml.type_cache.is_float(rv.ssa_ty) {
                    let val = self.emit(
                        rv.ssa_ty,
                        Inst::UnaryOp {
                            op: SsaUnaryOp::FNeg,
                            operand: rv.val,
                        },
                        Some(span),
                    );
                    RValue {
                        val,
                        c_ty: rv.c_ty,
                        ssa_ty: rv.ssa_ty,
                    }
                } else {
                    let dst_ssa = self.ml.lower_value_type(res_c_ty);
                    let ty = if self.ml.type_cache.is_int(dst_ssa) {
                        dst_ssa
                    } else {
                        rv.ssa_ty
                    };
                    let v = self.cast_int(
                        rv.val,
                        rv.ssa_ty,
                        ty,
                        self.ml.c_is_signed(rv.c_ty),
                        Some(span),
                    );
                    let z = self.emit_const_int(ty, 0, Some(span));
                    let val = self.emit(
                        ty,
                        Inst::BinOp {
                            op: BinOp::Sub,
                            lhs: z,
                            rhs: v,
                        },
                        Some(span),
                    );
                    RValue {
                        val,
                        c_ty: res_c_ty,
                        ssa_ty: ty,
                    }
                }
            }
            UnaryOp::BitNot => {
                let rv = self.lower_expr_rvalue(inner);
                let dst_ssa = self.ml.lower_value_type(res_c_ty);
                let ty = if self.ml.type_cache.is_int(dst_ssa) {
                    dst_ssa
                } else {
                    rv.ssa_ty
                };
                let v = self.cast_int(
                    rv.val,
                    rv.ssa_ty,
                    ty,
                    self.ml.c_is_signed(rv.c_ty),
                    Some(span),
                );
                let val = self.emit(
                    ty,
                    Inst::UnaryOp {
                        op: SsaUnaryOp::BitNot,
                        operand: v,
                    },
                    Some(span),
                );
                RValue {
                    val,
                    c_ty: res_c_ty,
                    ssa_ty: ty,
                }
            }
            UnaryOp::LogNot => {
                let cond = self.lower_cond_i1(inner);
                let one = self.emit_const_int(SsaTypeTable::I1, 1, Some(span));
                let inv = self.emit(
                    SsaTypeTable::I1,
                    Inst::BinOp {
                        op: BinOp::Xor,
                        lhs: cond,
                        rhs: one,
                    },
                    Some(span),
                );
                let val = self.emit(
                    SsaTypeTable::I32,
                    Inst::ZExt {
                        val: inv,
                        to: SsaTypeTable::I32,
                    },
                    Some(span),
                );
                RValue {
                    val,
                    c_ty: CTypeArena::INT,
                    ssa_ty: SsaTypeTable::I32,
                }
            }
        }
    }

    fn assign_to_binary_op(op: AssignOp) -> BinaryOp {
        match op {
            AssignOp::Mul => BinaryOp::Mul,
            AssignOp::Div => BinaryOp::Div,
            AssignOp::Rem => BinaryOp::Rem,
            AssignOp::Add => BinaryOp::Add,
            AssignOp::Sub => BinaryOp::Sub,
            AssignOp::Shl => BinaryOp::Shl,
            AssignOp::Shr => BinaryOp::Shr,
            AssignOp::BitAnd => BinaryOp::BitAnd,
            AssignOp::BitXor => BinaryOp::BitXor,
            AssignOp::BitOr => BinaryOp::BitOr,
            AssignOp::Assign => unreachable!(),
        }
    }

    fn lower_inc_dec(
        &mut self,
        inner: &Expr,
        is_inc: bool,
        is_pre: bool,
        span: &SourceSpan,
    ) -> RValue {
        let greg = self.lookup_global_reg(inner);
        let (lv_opt, old) = if let Some((ref reg, g_c_ty)) = greg {
            (None, self.lower_global_reg_read(reg, g_c_ty, span))
        } else {
            let Some(lv) = self.try_lower_lvalue(inner) else {
                return self.lower_expr_rvalue(inner);
            };
            let old = self.load_from_lvalue(&lv, span);
            (Some(lv), old)
        };
        let next = if old.ssa_ty == SsaTypeTable::PTR {
            let elem_c = match self.ml.checked.types.get(old.c_ty).kind {
                CTypeKind::Ptr(p) => p,
                _ => CTypeArena::CHAR,
            };
            let elem_ssa = self.ml.lower_value_type(elem_c);
            let step = if is_inc { 1u128 } else { (-1i128) as u128 };
            let step_v = self.emit_const_int(SsaTypeTable::I64, step, Some(span));
            let ptr = self.emit(
                SsaTypeTable::PTR,
                Inst::Gep {
                    base: old.val,
                    base_ty: elem_ssa,
                    indices: vec![GepIndex::Elem(step_v)],
                },
                Some(span),
            );
            RValue {
                val: ptr,
                c_ty: old.c_ty,
                ssa_ty: SsaTypeTable::PTR,
            }
        } else if self.ml.type_cache.is_float(old.ssa_ty) {
            let one_bits = match self.ml.type_cache.float_bits(old.ssa_ty) {
                Some(32) => u128::from(1.0f32.to_bits()),
                Some(80) => 0x3FFF_8000_0000_0000_0000u128,
                _ => u128::from(1.0f64.to_bits()),
            };
            let one = self.emit(
                old.ssa_ty,
                Inst::ConstFloat {
                    ty: old.ssa_ty,
                    bits: one_bits,
                },
                Some(span),
            );
            let val = self.emit(
                old.ssa_ty,
                Inst::BinOp {
                    op: if is_inc { BinOp::FAdd } else { BinOp::FSub },
                    lhs: old.val,
                    rhs: one,
                },
                Some(span),
            );
            RValue {
                val,
                c_ty: old.c_ty,
                ssa_ty: old.ssa_ty,
            }
        } else if matches!(self.ml.checked.types.get(old.c_ty).kind, CTypeKind::Bool)
            && old.ssa_ty == SsaTypeTable::I8
        {
            // ISO C11 §6.3.1.2: bool + 1 is always 1; bool - 1 normalizes to old ^ 1 (0->1, 1->0).
            let one = self.emit_const_int(SsaTypeTable::I8, 1, Some(span));
            let val = if is_inc {
                one
            } else {
                self.emit(
                    SsaTypeTable::I8,
                    Inst::BinOp {
                        op: BinOp::Xor,
                        lhs: old.val,
                        rhs: one,
                    },
                    Some(span),
                )
            };
            RValue {
                val,
                c_ty: CTypeArena::BOOL,
                ssa_ty: SsaTypeTable::I8,
            }
        } else {
            let one = self.emit_const_int(old.ssa_ty, 1, Some(span));
            let val = self.emit(
                old.ssa_ty,
                Inst::BinOp {
                    op: if is_inc { BinOp::Add } else { BinOp::Sub },
                    lhs: old.val,
                    rhs: one,
                },
                Some(span),
            );
            RValue {
                val,
                c_ty: old.c_ty,
                ssa_ty: old.ssa_ty,
            }
        };
        let stored = if let Some((reg, g_c_ty)) = greg {
            self.lower_global_reg_write(&reg, g_c_ty, next, span)
        } else {
            let lv = lv_opt.expect("non-register inc/dec has lvalue");
            if let Some(bf) = lv.bitfield {
                self.store_bitfield(lv.ptr, bf, lv.c_ty, lv.is_volatile, next, span)
            } else {
                self.store_to_ptr(
                    lv.ptr,
                    lv.c_ty,
                    lv.align,
                    lv.is_volatile,
                    lv.is_atomic,
                    next,
                    span,
                )
            }
        };
        if is_pre { stored } else { old }
    }

    fn lower_assign(&mut self, op: AssignOp, lhs: &Expr, rhs: &Expr, span: &SourceSpan) -> RValue {
        if let Some((reg, g_c_ty)) = self.lookup_global_reg(lhs) {
            if op == AssignOp::Assign {
                let rv = self.lower_expr_rvalue(rhs);
                return self.lower_global_reg_write(&reg, g_c_ty, rv, span);
            }
            let bin_op = Self::assign_to_binary_op(op);
            let old = self.lower_global_reg_read(&reg, g_c_ty, span);
            let rhs_rv = self.lower_expr_rvalue(rhs);
            let res = self.lower_binary_values(bin_op, old, rhs_rv, g_c_ty, span);
            return self.lower_global_reg_write(&reg, g_c_ty, res, span);
        }
        let Some(lv) = self.try_lower_lvalue(lhs) else {
            return self.lower_expr_rvalue(rhs);
        };
        if op == AssignOp::Assign {
            // Struct/union copy via Memcpy when rhs is an lvalue record.
            if self.ml.c_is_record(lv.c_ty).is_some() {
                if let Some(src_lv) = self.try_lower_lvalue(rhs) {
                    let sz = self.ml.c_sizeof(lv.c_ty);
                    if sz > 0 {
                        let len_v =
                            self.emit_const_int(SsaTypeTable::I64, u128::from(sz), Some(span));
                        self.emit(
                            SsaTypeTable::VOID,
                            Inst::Memcpy {
                                dst: lv.ptr,
                                src: src_lv.ptr,
                                len: len_v,
                                volatile: lv.is_volatile || src_lv.is_volatile,
                                allow_overlap: false,
                            },
                            Some(span),
                        );
                    }
                    return self.load_from_lvalue(&lv, span);
                }
            }
            let rv = self.lower_expr_rvalue(rhs);
            if let Some(bf) = lv.bitfield {
                return self.store_bitfield(lv.ptr, bf, lv.c_ty, lv.is_volatile, rv, span);
            }
            return self.store_to_ptr(
                lv.ptr,
                lv.c_ty,
                lv.align,
                lv.is_volatile,
                lv.is_atomic,
                rv,
                span,
            );
        }

        let bin_op = Self::assign_to_binary_op(op);
        let old = self.load_from_lvalue(&lv, span);
        let rhs_rv = self.lower_expr_rvalue(rhs);
        let res = self.lower_binary_values(bin_op, old, rhs_rv, lv.c_ty, span);
        if let Some(bf) = lv.bitfield {
            self.store_bitfield(lv.ptr, bf, lv.c_ty, lv.is_volatile, res, span)
        } else {
            self.store_to_ptr(
                lv.ptr,
                lv.c_ty,
                lv.align,
                lv.is_volatile,
                lv.is_atomic,
                res,
                span,
            )
        }
    }

    fn lower_binary(
        &mut self,
        op: BinaryOp,
        lhs: &Expr,
        rhs: &Expr,
        res_c_ty: CTypeId,
        span: &SourceSpan,
    ) -> RValue {
        if matches!(op, BinaryOp::LogAnd | BinaryOp::LogOr) {
            return self.lower_short_circuit(op == BinaryOp::LogAnd, lhs, rhs, span);
        }
        let l = self.lower_expr_rvalue(lhs);
        let r = self.lower_expr_rvalue(rhs);
        self.lower_binary_values(op, l, r, res_c_ty, span)
    }

    fn lower_short_circuit(
        &mut self,
        is_and: bool,
        lhs: &Expr,
        rhs: &Expr,
        span: &SourceSpan,
    ) -> RValue {
        if let Some(lv) = self.ml.eval_const_bool(lhs) {
            if !expr_has_target_label(rhs) {
                if is_and && !lv {
                    let v = self.emit_const_int(SsaTypeTable::I32, 0, Some(span));
                    return RValue {
                        val: v,
                        c_ty: CTypeArena::INT,
                        ssa_ty: SsaTypeTable::I32,
                    };
                }
                if !is_and && lv {
                    let v = self.emit_const_int(SsaTypeTable::I32, 1, Some(span));
                    return RValue {
                        val: v,
                        c_ty: CTypeArena::INT,
                        ssa_ty: SsaTypeTable::I32,
                    };
                }
                let rcond = self.lower_cond_i1(rhs);
                let rval = self.emit(
                    SsaTypeTable::I32,
                    Inst::ZExt {
                        val: rcond,
                        to: SsaTypeTable::I32,
                    },
                    Some(span),
                );
                return RValue {
                    val: rval,
                    c_ty: CTypeArena::INT,
                    ssa_ty: SsaTypeTable::I32,
                };
            }
        }
        let slot = self.emit_entry_alloca(SsaTypeTable::I32, 4);
        let lcond = self.lower_cond_i1(lhs);
        let rhs_bb = self.new_block(if is_and { "and.rhs" } else { "or.rhs" });
        let short_bb = self.new_block(if is_and { "and.false" } else { "or.true" });
        let end_bb = self.new_block(if is_and { "and.end" } else { "or.end" });

        if is_and {
            self.terminate(Term::CondBr {
                cond: lcond,
                then_bb: rhs_bb,
                else_bb: short_bb,
            });
        } else {
            self.terminate(Term::CondBr {
                cond: lcond,
                then_bb: short_bb,
                else_bb: rhs_bb,
            });
        }

        self.switch_to_block(short_bb);
        let short_val = self.emit_const_int(SsaTypeTable::I32, u128::from(!is_and), Some(span));
        self.emit(
            SsaTypeTable::VOID,
            Inst::Store {
                ptr: slot,
                val: short_val,
                align: 4,
                volatile: false,
                atomic: None,
            },
            Some(span),
        );
        self.terminate(Term::Br(end_bb));

        self.switch_to_block(rhs_bb);
        let rcond = self.lower_cond_i1(rhs);
        let rval = self.emit(
            SsaTypeTable::I32,
            Inst::ZExt {
                val: rcond,
                to: SsaTypeTable::I32,
            },
            Some(span),
        );
        self.emit(
            SsaTypeTable::VOID,
            Inst::Store {
                ptr: slot,
                val: rval,
                align: 4,
                volatile: false,
                atomic: None,
            },
            Some(span),
        );
        self.terminate(Term::Br(end_bb));

        self.switch_to_block(end_bb);
        let out = self.emit(
            SsaTypeTable::I32,
            Inst::Load {
                ptr: slot,
                ty: SsaTypeTable::I32,
                align: 4,
                volatile: false,
                atomic: None,
            },
            Some(span),
        );
        RValue {
            val: out,
            c_ty: CTypeArena::INT,
            ssa_ty: SsaTypeTable::I32,
        }
    }

    fn lower_conditional(
        &mut self,
        cond: &Expr,
        then_expr: Option<&Expr>,
        else_expr: &Expr,
        res_c_ty: CTypeId,
        span: &SourceSpan,
    ) -> RValue {
        let is_void = matches!(self.ml.checked.types.get(res_c_ty).kind, CTypeKind::Void);
        let res_ssa = self.ml.lower_value_type(res_c_ty);
        if let Some(cv) = self.ml.eval_const_bool(cond) {
            if cv && !expr_has_target_label(else_expr) {
                let tv = if let Some(te) = then_expr {
                    self.lower_expr_rvalue(te)
                } else {
                    self.lower_expr_rvalue(cond)
                };
                return if is_void {
                    let z = self.emit_const_int(SsaTypeTable::I8, 0, Some(span));
                    RValue {
                        val: z,
                        c_ty: CTypeArena::VOID,
                        ssa_ty: SsaTypeTable::I8,
                    }
                } else {
                    let coerced = self.cast_to_ssa(tv, res_c_ty, res_ssa, Some(span));
                    RValue {
                        val: coerced,
                        c_ty: res_c_ty,
                        ssa_ty: res_ssa,
                    }
                };
            }
            if !cv && !then_expr.is_some_and(expr_has_target_label) {
                let ev = self.lower_expr_rvalue(else_expr);
                return if is_void {
                    let z = self.emit_const_int(SsaTypeTable::I8, 0, Some(span));
                    RValue {
                        val: z,
                        c_ty: CTypeArena::VOID,
                        ssa_ty: SsaTypeTable::I8,
                    }
                } else {
                    let coerced = self.cast_to_ssa(ev, res_c_ty, res_ssa, Some(span));
                    RValue {
                        val: coerced,
                        c_ty: res_c_ty,
                        ssa_ty: res_ssa,
                    }
                };
            }
        }
        let slot = if is_void {
            None
        } else {
            Some(self.emit_entry_alloca(res_ssa, self.ml.c_alignof(res_c_ty)))
        };

        // For GNU omitted middle operand `a ?: b`, evaluate `a` exactly once.
        let (cond_i1, saved_cond) = if then_expr.is_none() {
            let cv = self.lower_expr_rvalue(cond);
            let c = self.value_to_i1(cv, &cond.span);
            (c, Some(cv))
        } else {
            (self.lower_cond_i1(cond), None)
        };

        let then_bb = self.new_block("cond.then");
        let else_bb = self.new_block("cond.else");
        let end_bb = self.new_block("cond.end");
        self.terminate(Term::CondBr {
            cond: cond_i1,
            then_bb,
            else_bb,
        });

        self.switch_to_block(then_bb);
        let tv = if let Some(te) = then_expr {
            self.lower_expr_rvalue(te)
        } else {
            saved_cond.expect("saved cond for ?: ")
        };
        if let Some(s) = slot {
            let coerced = self.cast_to_ssa(tv, res_c_ty, res_ssa, Some(span));
            self.emit(
                SsaTypeTable::VOID,
                Inst::Store {
                    ptr: s,
                    val: coerced,
                    align: self.ml.c_alignof(res_c_ty),
                    volatile: false,
                    atomic: None,
                },
                Some(span),
            );
        }
        if !self.terminated {
            self.terminate(Term::Br(end_bb));
        }

        self.switch_to_block(else_bb);
        let ev = self.lower_expr_rvalue(else_expr);
        if let Some(s) = slot {
            let coerced = self.cast_to_ssa(ev, res_c_ty, res_ssa, Some(span));
            self.emit(
                SsaTypeTable::VOID,
                Inst::Store {
                    ptr: s,
                    val: coerced,
                    align: self.ml.c_alignof(res_c_ty),
                    volatile: false,
                    atomic: None,
                },
                Some(span),
            );
        }
        if !self.terminated {
            self.terminate(Term::Br(end_bb));
        }

        self.switch_to_block(end_bb);
        if let Some(s) = slot {
            let val = self.emit(
                res_ssa,
                Inst::Load {
                    ptr: s,
                    ty: res_ssa,
                    align: self.ml.c_alignof(res_c_ty),
                    volatile: false,
                    atomic: None,
                },
                Some(span),
            );
            RValue {
                val,
                c_ty: res_c_ty,
                ssa_ty: res_ssa,
            }
        } else {
            let z = self.emit_const_int(SsaTypeTable::I8, 0, Some(span));
            RValue {
                val: z,
                c_ty: CTypeArena::VOID,
                ssa_ty: SsaTypeTable::I8,
            }
        }
    }

    fn lower_binary_values(
        &mut self,
        op: BinaryOp,
        l: RValue,
        r: RValue,
        res_c_ty: CTypeId,
        span: &SourceSpan,
    ) -> RValue {
        // Pointer arithmetic: ptr + int, int + ptr, ptr - int, ptr - ptr.
        let l_is_ptr = l.ssa_ty == SsaTypeTable::PTR;
        let r_is_ptr = r.ssa_ty == SsaTypeTable::PTR;
        if (l_is_ptr || r_is_ptr) && matches!(op, BinaryOp::Add | BinaryOp::Sub) {
            if op == BinaryOp::Add {
                let (ptr_rv, idx_rv) = if l_is_ptr { (l, r) } else { (r, l) };
                let elem_c = match self.ml.checked.types.get(ptr_rv.c_ty).kind {
                    CTypeKind::Ptr(p) => p,
                    CTypeKind::Array { elem, .. } => elem,
                    _ => CTypeArena::CHAR,
                };
                let elem_ssa = self.ml.lower_value_type(elem_c);
                let idx_i64 = self.cast_int(
                    idx_rv.val,
                    idx_rv.ssa_ty,
                    SsaTypeTable::I64,
                    self.ml.c_is_signed(idx_rv.c_ty),
                    Some(span),
                );
                let val = self.emit(
                    SsaTypeTable::PTR,
                    Inst::Gep {
                        base: ptr_rv.val,
                        base_ty: elem_ssa,
                        indices: vec![GepIndex::Elem(idx_i64)],
                    },
                    Some(span),
                );
                return RValue {
                    val,
                    c_ty: ptr_rv.c_ty,
                    ssa_ty: SsaTypeTable::PTR,
                };
            }
            if l_is_ptr && r_is_ptr {
                let elem_c = match self.ml.checked.types.get(l.c_ty).kind {
                    CTypeKind::Ptr(p) => p,
                    CTypeKind::Array { elem, .. } => elem,
                    _ => CTypeArena::CHAR,
                };
                let elem_sz = self.ml.c_sizeof(elem_c).max(1);
                let diff_ty = self.ml.ptr_int_ty;
                let li = self.emit(
                    diff_ty,
                    Inst::PtrToInt {
                        val: l.val,
                        to: diff_ty,
                    },
                    Some(span),
                );
                let ri = self.emit(
                    diff_ty,
                    Inst::PtrToInt {
                        val: r.val,
                        to: diff_ty,
                    },
                    Some(span),
                );
                let diff = self.emit(
                    diff_ty,
                    Inst::BinOp {
                        op: BinOp::Sub,
                        lhs: li,
                        rhs: ri,
                    },
                    Some(span),
                );
                let out = if elem_sz > 1 {
                    let sz_v = self.emit_const_int(diff_ty, u128::from(elem_sz), Some(span));
                    self.emit(
                        diff_ty,
                        Inst::BinOp {
                            op: BinOp::SDiv,
                            lhs: diff,
                            rhs: sz_v,
                        },
                        Some(span),
                    )
                } else {
                    diff
                };
                return RValue {
                    val: out,
                    c_ty: res_c_ty,
                    ssa_ty: diff_ty,
                };
            }
            if l_is_ptr {
                let elem_c = match self.ml.checked.types.get(l.c_ty).kind {
                    CTypeKind::Ptr(p) => p,
                    CTypeKind::Array { elem, .. } => elem,
                    _ => CTypeArena::CHAR,
                };
                let elem_ssa = self.ml.lower_value_type(elem_c);
                let idx_i64 = self.cast_int(
                    r.val,
                    r.ssa_ty,
                    SsaTypeTable::I64,
                    self.ml.c_is_signed(r.c_ty),
                    Some(span),
                );
                let z = self.emit_const_int(SsaTypeTable::I64, 0, Some(span));
                let neg = self.emit(
                    SsaTypeTable::I64,
                    Inst::BinOp {
                        op: BinOp::Sub,
                        lhs: z,
                        rhs: idx_i64,
                    },
                    Some(span),
                );
                let val = self.emit(
                    SsaTypeTable::PTR,
                    Inst::Gep {
                        base: l.val,
                        base_ty: elem_ssa,
                        indices: vec![GepIndex::Elem(neg)],
                    },
                    Some(span),
                );
                return RValue {
                    val,
                    c_ty: l.c_ty,
                    ssa_ty: SsaTypeTable::PTR,
                };
            }
        }

        // Pointer comparisons.
        if (l_is_ptr || r_is_ptr)
            && matches!(
                op,
                BinaryOp::Eq
                    | BinaryOp::Ne
                    | BinaryOp::Lt
                    | BinaryOp::Le
                    | BinaryOp::Gt
                    | BinaryOp::Ge
            )
        {
            let lv = self.ensure_ptr(l, span);
            let rv = self.ensure_ptr(r, span);
            let pred = match op {
                BinaryOp::Eq => ICmpPred::Eq,
                BinaryOp::Ne => ICmpPred::Ne,
                BinaryOp::Lt => ICmpPred::Ult,
                BinaryOp::Le => ICmpPred::Ule,
                BinaryOp::Gt => ICmpPred::Ugt,
                BinaryOp::Ge => ICmpPred::Uge,
                _ => unreachable!(),
            };
            let cmp = self.emit(
                SsaTypeTable::I1,
                Inst::ICmp {
                    pred,
                    lhs: lv,
                    rhs: rv,
                },
                Some(span),
            );
            let val = self.emit(
                SsaTypeTable::I32,
                Inst::ZExt {
                    val: cmp,
                    to: SsaTypeTable::I32,
                },
                Some(span),
            );
            return RValue {
                val,
                c_ty: CTypeArena::INT,
                ssa_ty: SsaTypeTable::I32,
            };
        }

        // Complex arithmetic.
        if self.ml.c_is_complex(l.c_ty) || self.ml.c_is_complex(r.c_ty) {
            let common_c = self.ml.checked.types.usual_arith(l.c_ty, r.c_ty);
            let common_ssa = self.ml.lower_value_type(common_c);
            let lc = self.cast_to_ssa(l, common_c, common_ssa, Some(span));
            let rc = self.cast_to_ssa(r, common_c, common_ssa, Some(span));
            let (ar, ai, et) = self.extract_complex(lc, common_ssa, span);
            let (br, bi, _) = self.extract_complex(rc, common_ssa, span);
            let (cr, ci) = match op {
                BinaryOp::Add => (
                    self.emit(
                        et,
                        Inst::BinOp {
                            op: BinOp::FAdd,
                            lhs: ar,
                            rhs: br,
                        },
                        Some(span),
                    ),
                    self.emit(
                        et,
                        Inst::BinOp {
                            op: BinOp::FAdd,
                            lhs: ai,
                            rhs: bi,
                        },
                        Some(span),
                    ),
                ),
                BinaryOp::Sub => (
                    self.emit(
                        et,
                        Inst::BinOp {
                            op: BinOp::FSub,
                            lhs: ar,
                            rhs: br,
                        },
                        Some(span),
                    ),
                    self.emit(
                        et,
                        Inst::BinOp {
                            op: BinOp::FSub,
                            lhs: ai,
                            rhs: bi,
                        },
                        Some(span),
                    ),
                ),
                BinaryOp::Mul => {
                    let arbr = self.emit(
                        et,
                        Inst::BinOp {
                            op: BinOp::FMul,
                            lhs: ar,
                            rhs: br,
                        },
                        Some(span),
                    );
                    let aibi = self.emit(
                        et,
                        Inst::BinOp {
                            op: BinOp::FMul,
                            lhs: ai,
                            rhs: bi,
                        },
                        Some(span),
                    );
                    let arbi = self.emit(
                        et,
                        Inst::BinOp {
                            op: BinOp::FMul,
                            lhs: ar,
                            rhs: bi,
                        },
                        Some(span),
                    );
                    let aibr = self.emit(
                        et,
                        Inst::BinOp {
                            op: BinOp::FMul,
                            lhs: ai,
                            rhs: br,
                        },
                        Some(span),
                    );
                    (
                        self.emit(
                            et,
                            Inst::BinOp {
                                op: BinOp::FSub,
                                lhs: arbr,
                                rhs: aibi,
                            },
                            Some(span),
                        ),
                        self.emit(
                            et,
                            Inst::BinOp {
                                op: BinOp::FAdd,
                                lhs: arbi,
                                rhs: aibr,
                            },
                            Some(span),
                        ),
                    )
                }
                BinaryOp::Div => {
                    let br2 = self.emit(
                        et,
                        Inst::BinOp {
                            op: BinOp::FMul,
                            lhs: br,
                            rhs: br,
                        },
                        Some(span),
                    );
                    let bi2 = self.emit(
                        et,
                        Inst::BinOp {
                            op: BinOp::FMul,
                            lhs: bi,
                            rhs: bi,
                        },
                        Some(span),
                    );
                    let den = self.emit(
                        et,
                        Inst::BinOp {
                            op: BinOp::FAdd,
                            lhs: br2,
                            rhs: bi2,
                        },
                        Some(span),
                    );
                    let arbr = self.emit(
                        et,
                        Inst::BinOp {
                            op: BinOp::FMul,
                            lhs: ar,
                            rhs: br,
                        },
                        Some(span),
                    );
                    let aibi = self.emit(
                        et,
                        Inst::BinOp {
                            op: BinOp::FMul,
                            lhs: ai,
                            rhs: bi,
                        },
                        Some(span),
                    );
                    let aibr = self.emit(
                        et,
                        Inst::BinOp {
                            op: BinOp::FMul,
                            lhs: ai,
                            rhs: br,
                        },
                        Some(span),
                    );
                    let arbi = self.emit(
                        et,
                        Inst::BinOp {
                            op: BinOp::FMul,
                            lhs: ar,
                            rhs: bi,
                        },
                        Some(span),
                    );
                    let nr = self.emit(
                        et,
                        Inst::BinOp {
                            op: BinOp::FAdd,
                            lhs: arbr,
                            rhs: aibi,
                        },
                        Some(span),
                    );
                    let ni = self.emit(
                        et,
                        Inst::BinOp {
                            op: BinOp::FSub,
                            lhs: aibr,
                            rhs: arbi,
                        },
                        Some(span),
                    );
                    (
                        self.emit(
                            et,
                            Inst::BinOp {
                                op: BinOp::FDiv,
                                lhs: nr,
                                rhs: den,
                            },
                            Some(span),
                        ),
                        self.emit(
                            et,
                            Inst::BinOp {
                                op: BinOp::FDiv,
                                lhs: ni,
                                rhs: den,
                            },
                            Some(span),
                        ),
                    )
                }
                BinaryOp::Eq | BinaryOp::Ne => {
                    let eq_r = self.emit(
                        SsaTypeTable::I1,
                        Inst::FCmp {
                            pred: FCmpPred::Oeq,
                            lhs: ar,
                            rhs: br,
                        },
                        Some(span),
                    );
                    let eq_i = self.emit(
                        SsaTypeTable::I1,
                        Inst::FCmp {
                            pred: FCmpPred::Oeq,
                            lhs: ai,
                            rhs: bi,
                        },
                        Some(span),
                    );
                    let both = self.emit(
                        SsaTypeTable::I1,
                        Inst::BinOp {
                            op: BinOp::And,
                            lhs: eq_r,
                            rhs: eq_i,
                        },
                        Some(span),
                    );
                    let b = if op == BinaryOp::Ne {
                        let one = self.emit_const_int(SsaTypeTable::I1, 1, Some(span));
                        self.emit(
                            SsaTypeTable::I1,
                            Inst::BinOp {
                                op: BinOp::Xor,
                                lhs: both,
                                rhs: one,
                            },
                            Some(span),
                        )
                    } else {
                        both
                    };
                    let out = self.emit(
                        SsaTypeTable::I32,
                        Inst::ZExt {
                            val: b,
                            to: SsaTypeTable::I32,
                        },
                        Some(span),
                    );
                    return RValue {
                        val: out,
                        c_ty: CTypeArena::INT,
                        ssa_ty: SsaTypeTable::I32,
                    };
                }
                _ => (ar, ai),
            };
            let val = self.make_complex(common_ssa, cr, ci, span);
            return RValue {
                val,
                c_ty: common_c,
                ssa_ty: common_ssa,
            };
        }

        let common_c = if matches!(op, BinaryOp::Shl | BinaryOp::Shr) {
            self.ml.checked.types.int_promote(l.c_ty)
        } else {
            self.ml.checked.types.usual_arith(l.c_ty, r.c_ty)
        };
        let common_ssa = self.ml.lower_value_type(common_c);

        if self.ml.type_cache.is_float(common_ssa) {
            let lv = self.cast_to_ssa(l, common_c, common_ssa, Some(span));
            let rv = self.cast_to_ssa(r, common_c, common_ssa, Some(span));
            if matches!(
                op,
                BinaryOp::Eq
                    | BinaryOp::Ne
                    | BinaryOp::Lt
                    | BinaryOp::Le
                    | BinaryOp::Gt
                    | BinaryOp::Ge
            ) {
                let pred = match op {
                    BinaryOp::Eq => FCmpPred::Oeq,
                    BinaryOp::Ne => FCmpPred::Une,
                    BinaryOp::Lt => FCmpPred::Olt,
                    BinaryOp::Le => FCmpPred::Ole,
                    BinaryOp::Gt => FCmpPred::Ogt,
                    BinaryOp::Ge => FCmpPred::Oge,
                    _ => unreachable!(),
                };
                let cmp = self.emit(
                    SsaTypeTable::I1,
                    Inst::FCmp {
                        pred,
                        lhs: lv,
                        rhs: rv,
                    },
                    Some(span),
                );
                let val = self.emit(
                    SsaTypeTable::I32,
                    Inst::ZExt {
                        val: cmp,
                        to: SsaTypeTable::I32,
                    },
                    Some(span),
                );
                return RValue {
                    val,
                    c_ty: CTypeArena::INT,
                    ssa_ty: SsaTypeTable::I32,
                };
            }
            let fop = match op {
                BinaryOp::Add => BinOp::FAdd,
                BinaryOp::Sub => BinOp::FSub,
                BinaryOp::Mul => BinOp::FMul,
                BinaryOp::Div => BinOp::FDiv,
                BinaryOp::Rem => BinOp::FRem,
                _ => BinOp::FAdd,
            };
            let val = self.emit(
                common_ssa,
                Inst::BinOp {
                    op: fop,
                    lhs: lv,
                    rhs: rv,
                },
                Some(span),
            );
            return RValue {
                val,
                c_ty: common_c,
                ssa_ty: common_ssa,
            };
        }

        // Integer ops.
        let int_ssa = if self.ml.type_cache.is_int(common_ssa) {
            common_ssa
        } else {
            SsaTypeTable::I32
        };
        let signed = self.ml.c_is_signed(common_c);
        let lv = self.cast_to_ssa(l, common_c, int_ssa, Some(span));
        let rv = self.cast_to_ssa(r, common_c, int_ssa, Some(span));

        if matches!(
            op,
            BinaryOp::Eq | BinaryOp::Ne | BinaryOp::Lt | BinaryOp::Le | BinaryOp::Gt | BinaryOp::Ge
        ) {
            let pred = match (op, signed) {
                (BinaryOp::Eq, _) => ICmpPred::Eq,
                (BinaryOp::Ne, _) => ICmpPred::Ne,
                (BinaryOp::Lt, true) => ICmpPred::Slt,
                (BinaryOp::Lt, false) => ICmpPred::Ult,
                (BinaryOp::Le, true) => ICmpPred::Sle,
                (BinaryOp::Le, false) => ICmpPred::Ule,
                (BinaryOp::Gt, true) => ICmpPred::Sgt,
                (BinaryOp::Gt, false) => ICmpPred::Ugt,
                (BinaryOp::Ge, true) => ICmpPred::Sge,
                (BinaryOp::Ge, false) => ICmpPred::Uge,
                _ => unreachable!(),
            };
            let cmp = self.emit(
                SsaTypeTable::I1,
                Inst::ICmp {
                    pred,
                    lhs: lv,
                    rhs: rv,
                },
                Some(span),
            );
            let val = self.emit(
                SsaTypeTable::I32,
                Inst::ZExt {
                    val: cmp,
                    to: SsaTypeTable::I32,
                },
                Some(span),
            );
            return RValue {
                val,
                c_ty: CTypeArena::INT,
                ssa_ty: SsaTypeTable::I32,
            };
        }

        let iop = match (op, signed) {
            (BinaryOp::Add, _) => BinOp::Add,
            (BinaryOp::Sub, _) => BinOp::Sub,
            (BinaryOp::Mul, _) => BinOp::Mul,
            (BinaryOp::Div, true) => BinOp::SDiv,
            (BinaryOp::Div, false) => BinOp::UDiv,
            (BinaryOp::Rem, true) => BinOp::SRem,
            (BinaryOp::Rem, false) => BinOp::URem,
            (BinaryOp::Shl, _) => BinOp::Shl,
            (BinaryOp::Shr, true) => BinOp::AShr,
            (BinaryOp::Shr, false) => BinOp::LShr,
            (BinaryOp::BitAnd, _) => BinOp::And,
            (BinaryOp::BitXor, _) => BinOp::Xor,
            (BinaryOp::BitOr, _) => BinOp::Or,
            _ => BinOp::Add,
        };
        let val = self.emit(
            int_ssa,
            Inst::BinOp {
                op: iop,
                lhs: lv,
                rhs: rv,
            },
            Some(span),
        );
        RValue {
            val,
            c_ty: common_c,
            ssa_ty: int_ssa,
        }
    }

    fn promote_variadic_arg(&mut self, rv: RValue, span: &SourceSpan) -> ValueId {
        if rv.ssa_ty == SsaTypeTable::F32 {
            self.emit(
                SsaTypeTable::F64,
                Inst::FpCast {
                    op: FpCastOp::FpExt,
                    val: rv.val,
                    to: SsaTypeTable::F64,
                },
                Some(span),
            )
        } else if self
            .ml
            .type_cache
            .int_bits(rv.ssa_ty)
            .is_some_and(|b| b < 32)
        {
            self.cast_int(
                rv.val,
                rv.ssa_ty,
                SsaTypeTable::I32,
                self.ml.c_is_signed(rv.c_ty),
                Some(span),
            )
        } else {
            rv.val
        }
    }

    fn lower_va_list_ptr(&mut self, expr: &Expr) -> ValueId {
        let c_ty = self.ml.checked.expr_type(expr.expr_id);
        if matches!(self.ml.checked.types.get(c_ty).kind, CTypeKind::Ptr(_)) {
            let rv = self.lower_expr_rvalue(expr);
            return self.ensure_ptr(rv, &expr.span);
        }
        if self.ml.va_list_decays_to_ptr() {
            let inner = unwrap_paren(expr);
            if let ExprKind::Ident(_) = &inner.kind {
                if let Some(sid) = self.ml.checked.expr_symbol(inner.expr_id) {
                    if self.decayed_va_list_params.contains(&sid) {
                        if let Some(lv) = self.locals.get(&sid).cloned() {
                            return self.emit(
                                SsaTypeTable::PTR,
                                Inst::Load {
                                    ptr: lv.ptr,
                                    ty: SsaTypeTable::PTR,
                                    align: lv.align,
                                    volatile: lv.is_volatile,
                                    atomic: None,
                                },
                                Some(&expr.span),
                            );
                        }
                    }
                }
            }
        }
        if let Some(lv) = self.try_lower_lvalue(expr) {
            lv.ptr
        } else {
            let rv = self.lower_expr_rvalue(expr);
            self.ensure_ptr(rv, &expr.span)
        }
    }

    fn lower_call(
        &mut self,
        callee: &Expr,
        args: &[Expr],
        res_c_ty: CTypeId,
        span: &SourceSpan,
    ) -> RValue {
        if let ExprKind::Ident(name) = &callee.kind {
            if let Some(rv) = self.try_lower_builtin(name, args, res_c_ty, span) {
                return rv;
            }
        }

        // Resolve direct call if callee is a known or deferred inline function symbol.
        let direct_fid = {
            let inner = unwrap_paren(callee);
            if let Some(sid) = self.ml.checked.expr_symbol(inner.expr_id) {
                self.ml.ensure_func_id_by_sym(sid)
            } else if let ExprKind::Ident(name) = &inner.kind {
                self.ml.ensure_func_id_by_name(name)
            } else {
                None
            }
        };

        if let Some(fid) = direct_fid {
            let (param_tys, param_c_tys, ret_ty, variadic) =
                self.ml.func_sigs.get(&fid).cloned().unwrap_or_else(|| {
                    (Vec::new(), Vec::new(), self.ml.lower_type(res_c_ty), false)
                });
            let mut ssa_args = Vec::with_capacity(args.len());
            for (i, a) in args.iter().enumerate() {
                let rv = self.lower_expr_rvalue(a);
                let val = if let Some(&expected_ty) = param_tys.get(i) {
                    let expected_c = param_c_tys.get(i).copied().unwrap_or(rv.c_ty);
                    self.cast_to_ssa(rv, expected_c, expected_ty, Some(&a.span))
                } else {
                    self.promote_variadic_arg(rv, &a.span)
                };
                ssa_args.push(val);
            }
            // Pad missing args if C prototype mismatch occurred.
            while ssa_args.len() < param_tys.len() {
                let expected = param_tys[ssa_args.len()];
                ssa_args.push(self.emit_zero_val(expected, Some(span)));
            }
            if !variadic && ssa_args.len() > param_tys.len() {
                ssa_args.truncate(param_tys.len());
            }
            let call_val = self.emit(
                ret_ty,
                Inst::Call {
                    callee: fid,
                    args: ssa_args,
                },
                Some(span),
            );
            return if ret_ty == SsaTypeTable::VOID {
                let z = self.emit_const_int(SsaTypeTable::I8, 0, Some(span));
                RValue {
                    val: z,
                    c_ty: CTypeArena::VOID,
                    ssa_ty: SsaTypeTable::I8,
                }
            } else {
                RValue {
                    val: call_val,
                    c_ty: res_c_ty,
                    ssa_ty: ret_ty,
                }
            };
        }

        // Indirect call via function pointer.
        let callee_rv = self.lower_expr_rvalue(callee);
        let callee_ptr = self.ensure_ptr(callee_rv, &callee.span);
        let (param_tys, param_c_tys, ret_ty, variadic) =
            self.ml.lower_func_sig_with_c(callee_rv.c_ty);
        let sig_ty = self.ml.intern_type(SsaType::Func {
            params: param_tys.clone(),
            ret: ret_ty,
            variadic,
        });
        let mut ssa_args = Vec::with_capacity(args.len());
        for (i, a) in args.iter().enumerate() {
            let rv = self.lower_expr_rvalue(a);
            let val = if let Some(&expected_ty) = param_tys.get(i) {
                let expected_c = param_c_tys.get(i).copied().unwrap_or(rv.c_ty);
                self.cast_to_ssa(rv, expected_c, expected_ty, Some(&a.span))
            } else {
                self.promote_variadic_arg(rv, &a.span)
            };
            ssa_args.push(val);
        }
        while ssa_args.len() < param_tys.len() {
            let expected = param_tys[ssa_args.len()];
            ssa_args.push(self.emit_zero_val(expected, Some(span)));
        }
        if !variadic && ssa_args.len() > param_tys.len() {
            ssa_args.truncate(param_tys.len());
        }
        let call_val = self.emit(
            ret_ty,
            Inst::CallIndirect {
                callee: callee_ptr,
                sig: sig_ty,
                args: ssa_args,
            },
            Some(span),
        );
        if ret_ty == SsaTypeTable::VOID {
            let z = self.emit_const_int(SsaTypeTable::I8, 0, Some(span));
            RValue {
                val: z,
                c_ty: CTypeArena::VOID,
                ssa_ty: SsaTypeTable::I8,
            }
        } else {
            RValue {
                val: call_val,
                c_ty: res_c_ty,
                ssa_ty: ret_ty,
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn lower_cmpxchg_common(
        &mut self,
        ptr_expr: &Expr,
        exp_expr: &Expr,
        desired_expr: &Expr,
        desired_is_ptr: bool,
        succ_expr: Option<&Expr>,
        fail_expr: Option<&Expr>,
        span: &SourceSpan,
    ) -> RValue {
        let ptr_rv = self.lower_expr_rvalue(ptr_expr);
        let ptr = self.ensure_ptr(ptr_rv, &ptr_expr.span);
        let exp_ptr_rv = self.lower_expr_rvalue(exp_expr);
        let exp_ptr = self.ensure_ptr(exp_ptr_rv, &exp_expr.span);
        let val_c_ty = match self.ml.checked.types.get(ptr_rv.c_ty).kind {
            CTypeKind::Ptr(p) => p,
            _ => CTypeArena::INT,
        };
        let val_ssa = self.ml.lower_value_type(val_c_ty);
        let align = self.ml.c_alignof(val_c_ty);
        let desired = if desired_is_ptr {
            let des_ptr_rv = self.lower_expr_rvalue(desired_expr);
            let des_ptr = self.ensure_ptr(des_ptr_rv, &desired_expr.span);
            self.emit(
                val_ssa,
                Inst::Load {
                    ptr: des_ptr,
                    ty: val_ssa,
                    align,
                    volatile: false,
                    atomic: None,
                },
                Some(&desired_expr.span),
            )
        } else {
            let desired_rv = self.lower_expr_rvalue(desired_expr);
            self.cast_to_ssa(desired_rv, val_c_ty, val_ssa, Some(&desired_expr.span))
        };
        let expected = self.emit(
            val_ssa,
            Inst::Load {
                ptr: exp_ptr,
                ty: val_ssa,
                align,
                volatile: false,
                atomic: None,
            },
            Some(span),
        );
        let succ = self.eval_ordering(succ_expr);
        let fail = clamp_cmpxchg_failure(succ, self.eval_ordering(fail_expr));
        let pair_ty = self.ml.intern_type(SsaType::Struct {
            name: None,
            fields: vec![val_ssa, SsaTypeTable::I1],
            packed: false,
        });
        let pair = self.emit(
            pair_ty,
            Inst::CmpXchg {
                ptr,
                expected,
                new_val: desired,
                success: succ,
                failure: fail,
            },
            Some(span),
        );
        let old_val = self.emit(
            val_ssa,
            Inst::ExtractValue {
                agg: pair,
                agg_ty: pair_ty,
                indices: vec![0],
            },
            Some(span),
        );
        let ok_i1 = self.emit(
            SsaTypeTable::I1,
            Inst::ExtractValue {
                agg: pair,
                agg_ty: pair_ty,
                indices: vec![1],
            },
            Some(span),
        );
        // C11/GCC semantics (P0 #7): update *expected ONLY on failure.
        let fail_bb = self.new_block("cmpxchg.fail");
        let done_bb = self.new_block("cmpxchg.done");
        self.terminate(Term::CondBr {
            cond: ok_i1,
            then_bb: done_bb,
            else_bb: fail_bb,
        });
        self.switch_to_block(fail_bb);
        self.emit(
            SsaTypeTable::VOID,
            Inst::Store {
                ptr: exp_ptr,
                val: old_val,
                align,
                volatile: false,
                atomic: None,
            },
            Some(span),
        );
        self.terminate(Term::Br(done_bb));
        self.switch_to_block(done_bb);
        let out = self.emit(
            SsaTypeTable::I8,
            Inst::ZExt {
                val: ok_i1,
                to: SsaTypeTable::I8,
            },
            Some(span),
        );
        RValue {
            val: out,
            c_ty: CTypeArena::BOOL,
            ssa_ty: SsaTypeTable::I8,
        }
    }

    fn lower_overflow_builtin(
        &mut self,
        bop: BinOp,
        a_expr: &Expr,
        b_expr: &Expr,
        out_c: CTypeId,
        out_ptr_expr: Option<&Expr>,
        span: &SourceSpan,
    ) -> RValue {
        let a = self.lower_expr_rvalue(a_expr);
        let b = self.lower_expr_rvalue(b_expr);
        let out_ptr = out_ptr_expr.map(|ep| {
            let rp = self.lower_expr_rvalue(ep);
            self.ensure_ptr(rp, &ep.span)
        });
        let eff_out_c = if let Some(ep) = out_ptr_expr {
            match self
                .ml
                .checked
                .types
                .get(self.ml.checked.expr_type(ep.expr_id))
                .kind
            {
                CTypeKind::Ptr(p) => p,
                _ => out_c,
            }
        } else {
            out_c
        };
        let out_ssa = self.ml.lower_value_type(eff_out_c);
        let out_bits = self.ml.type_cache.int_bits(out_ssa).unwrap_or(32);
        let r_signed = self.ml.c_is_signed(eff_out_c);
        let a_bits = self.ml.type_cache.int_bits(a.ssa_ty).unwrap_or(32);
        let b_bits = self.ml.type_cache.int_bits(b.ssa_ty).unwrap_or(32);
        let a_signed = self.ml.c_is_signed(a.c_ty);
        let b_signed = self.ml.c_is_signed(b.c_ty);

        let same_domain = a_bits == out_bits
            && b_bits == out_bits
            && a_signed == r_signed
            && b_signed == r_signed;

        let (res, ovf_i1) = if same_domain {
            let av = self.cast_to_ssa(a, eff_out_c, out_ssa, Some(&a_expr.span));
            let bv = self.cast_to_ssa(b, eff_out_c, out_ssa, Some(&b_expr.span));
            let res = self.emit(
                out_ssa,
                Inst::BinOp {
                    op: bop,
                    lhs: av,
                    rhs: bv,
                },
                Some(span),
            );
            let zero = self.emit_const_int(out_ssa, 0, Some(span));
            let ovf = if bop == BinOp::Add && r_signed {
                // P0 #1: b_neg ^ r_lt_a directly (NO trailing xor 1!).
                let b_neg = self.emit(
                    SsaTypeTable::I1,
                    Inst::ICmp {
                        pred: ICmpPred::Slt,
                        lhs: bv,
                        rhs: zero,
                    },
                    Some(span),
                );
                let r_lt_a = self.emit(
                    SsaTypeTable::I1,
                    Inst::ICmp {
                        pred: ICmpPred::Slt,
                        lhs: res,
                        rhs: av,
                    },
                    Some(span),
                );
                self.emit(
                    SsaTypeTable::I1,
                    Inst::BinOp {
                        op: BinOp::Xor,
                        lhs: b_neg,
                        rhs: r_lt_a,
                    },
                    Some(span),
                )
            } else if bop == BinOp::Add {
                self.emit(
                    SsaTypeTable::I1,
                    Inst::ICmp {
                        pred: ICmpPred::Ult,
                        lhs: res,
                        rhs: av,
                    },
                    Some(span),
                )
            } else if bop == BinOp::Sub && r_signed {
                let b_neg = self.emit(
                    SsaTypeTable::I1,
                    Inst::ICmp {
                        pred: ICmpPred::Slt,
                        lhs: bv,
                        rhs: zero,
                    },
                    Some(span),
                );
                let r_gt_a = self.emit(
                    SsaTypeTable::I1,
                    Inst::ICmp {
                        pred: ICmpPred::Sgt,
                        lhs: res,
                        rhs: av,
                    },
                    Some(span),
                );
                self.emit(
                    SsaTypeTable::I1,
                    Inst::BinOp {
                        op: BinOp::Xor,
                        lhs: b_neg,
                        rhs: r_gt_a,
                    },
                    Some(span),
                )
            } else if bop == BinOp::Sub {
                self.emit(
                    SsaTypeTable::I1,
                    Inst::ICmp {
                        pred: ICmpPred::Ult,
                        lhs: av,
                        rhs: bv,
                    },
                    Some(span),
                )
            } else if r_signed {
                // P0 #2: explicitly guard `a == -1 && b == INT_MIN` so SDiv(INT_MIN, -1) never traps!
                let a_nz = self.emit(
                    SsaTypeTable::I1,
                    Inst::ICmp {
                        pred: ICmpPred::Ne,
                        lhs: av,
                        rhs: zero,
                    },
                    Some(span),
                );
                let neg1_bits = mask_to_bits(out_bits, u128::MAX);
                let int_min_bits = if out_bits >= 128 {
                    1u128 << 127
                } else {
                    1u128 << (out_bits - 1)
                };
                let neg1_v = self.emit_const_int(out_ssa, neg1_bits, Some(span));
                let min_v = self.emit_const_int(out_ssa, int_min_bits, Some(span));
                let a_is_neg1 = self.emit(
                    SsaTypeTable::I1,
                    Inst::ICmp {
                        pred: ICmpPred::Eq,
                        lhs: av,
                        rhs: neg1_v,
                    },
                    Some(span),
                );
                let b_is_min = self.emit(
                    SsaTypeTable::I1,
                    Inst::ICmp {
                        pred: ICmpPred::Eq,
                        lhs: bv,
                        rhs: min_v,
                    },
                    Some(span),
                );
                let is_neg1_min = self.emit(
                    SsaTypeTable::I1,
                    Inst::BinOp {
                        op: BinOp::And,
                        lhs: a_is_neg1,
                        rhs: b_is_min,
                    },
                    Some(span),
                );
                let one_i1 = self.emit_const_int(SsaTypeTable::I1, 1, Some(span));
                let not_neg1_min = self.emit(
                    SsaTypeTable::I1,
                    Inst::BinOp {
                        op: BinOp::Xor,
                        lhs: is_neg1_min,
                        rhs: one_i1,
                    },
                    Some(span),
                );
                let safe_cond = self.emit(
                    SsaTypeTable::I1,
                    Inst::BinOp {
                        op: BinOp::And,
                        lhs: a_nz,
                        rhs: not_neg1_min,
                    },
                    Some(span),
                );
                let one_val = self.emit_const_int(out_ssa, 1, Some(span));
                let safe_a = self.emit(
                    out_ssa,
                    Inst::Select {
                        cond: safe_cond,
                        then_val: av,
                        else_val: one_val,
                    },
                    Some(span),
                );
                let q = self.emit(
                    out_ssa,
                    Inst::BinOp {
                        op: BinOp::SDiv,
                        lhs: res,
                        rhs: safe_a,
                    },
                    Some(span),
                );
                let mismatch = self.emit(
                    SsaTypeTable::I1,
                    Inst::ICmp {
                        pred: ICmpPred::Ne,
                        lhs: q,
                        rhs: bv,
                    },
                    Some(span),
                );
                let div_ovf = self.emit(
                    SsaTypeTable::I1,
                    Inst::BinOp {
                        op: BinOp::And,
                        lhs: a_nz,
                        rhs: mismatch,
                    },
                    Some(span),
                );
                self.emit(
                    SsaTypeTable::I1,
                    Inst::BinOp {
                        op: BinOp::Or,
                        lhs: is_neg1_min,
                        rhs: div_ovf,
                    },
                    Some(span),
                )
            } else {
                let a_nz = self.emit(
                    SsaTypeTable::I1,
                    Inst::ICmp {
                        pred: ICmpPred::Ne,
                        lhs: av,
                        rhs: zero,
                    },
                    Some(span),
                );
                let one_val = self.emit_const_int(out_ssa, 1, Some(span));
                let safe_a = self.emit(
                    out_ssa,
                    Inst::Select {
                        cond: a_nz,
                        then_val: av,
                        else_val: one_val,
                    },
                    Some(span),
                );
                let q = self.emit(
                    out_ssa,
                    Inst::BinOp {
                        op: BinOp::UDiv,
                        lhs: res,
                        rhs: safe_a,
                    },
                    Some(span),
                );
                let mismatch = self.emit(
                    SsaTypeTable::I1,
                    Inst::ICmp {
                        pred: ICmpPred::Ne,
                        lhs: q,
                        rhs: bv,
                    },
                    Some(span),
                );
                self.emit(
                    SsaTypeTable::I1,
                    Inst::BinOp {
                        op: BinOp::And,
                        lhs: a_nz,
                        rhs: mismatch,
                    },
                    Some(span),
                )
            };
            (res, ovf)
        } else {
            // P1 #2: mixed-width or mixed-signedness — compute on wider common domain
            // without prematurely truncating operands to the result type.
            let need_bits = if bop == BinOp::Mul {
                a_bits
                    .saturating_add(b_bits)
                    .saturating_add(2)
                    .max(out_bits + 1)
            } else {
                a_bits.max(b_bits).max(out_bits).saturating_add(2)
            };
            let work_bits = need_bits.clamp(32, 128);
            let work_ty = self.ml.int_ssa_ty(work_bits);
            let av_w = self.cast_int(a.val, a.ssa_ty, work_ty, a_signed, Some(&a_expr.span));
            let bv_w = self.cast_int(b.val, b.ssa_ty, work_ty, b_signed, Some(&b_expr.span));
            let res_w = self.emit(
                work_ty,
                Inst::BinOp {
                    op: bop,
                    lhs: av_w,
                    rhs: bv_w,
                },
                Some(span),
            );
            let res = self.cast_int(res_w, work_ty, out_ssa, r_signed, Some(span));
            let roundtrip = self.cast_int(res, out_ssa, work_ty, r_signed, Some(span));
            let ovf = self.emit(
                SsaTypeTable::I1,
                Inst::ICmp {
                    pred: ICmpPred::Ne,
                    lhs: res_w,
                    rhs: roundtrip,
                },
                Some(span),
            );
            (res, ovf)
        };

        if let Some(ptr) = out_ptr {
            self.emit(
                SsaTypeTable::VOID,
                Inst::Store {
                    ptr,
                    val: res,
                    align: self.ml.c_alignof(eff_out_c),
                    volatile: false,
                    atomic: None,
                },
                Some(span),
            );
        }
        let out = self.emit(
            SsaTypeTable::I8,
            Inst::ZExt {
                val: ovf_i1,
                to: SsaTypeTable::I8,
            },
            Some(span),
        );
        RValue {
            val: out,
            c_ty: CTypeArena::BOOL,
            ssa_ty: SsaTypeTable::I8,
        }
    }

    fn try_lower_builtin(
        &mut self,
        name: &str,
        args: &[Expr],
        res_c_ty: CTypeId,
        span: &SourceSpan,
    ) -> Option<RValue> {
        let void_rv = |fl: &mut Self| {
            let z = fl.emit_const_int(SsaTypeTable::I8, 0, Some(span));
            RValue {
                val: z,
                c_ty: CTypeArena::VOID,
                ssa_ty: SsaTypeTable::I8,
            }
        };

        match name {
            "__atomic_load_n" | "__c11_atomic_load" if !args.is_empty() => {
                let ptr_rv = self.lower_expr_rvalue(&args[0]);
                let ptr = self.ensure_ptr(ptr_rv, &args[0].span);
                let val_c_ty = match self.ml.checked.types.get(ptr_rv.c_ty).kind {
                    CTypeKind::Ptr(p) => p,
                    _ => res_c_ty,
                };
                let val_ssa = self.ml.lower_value_type(val_c_ty);
                let ord = clamp_load_ordering(self.eval_ordering(args.get(1)));
                let v = self.emit(
                    val_ssa,
                    Inst::Load {
                        ptr,
                        ty: val_ssa,
                        align: self.ml.c_alignof(val_c_ty),
                        volatile: false,
                        atomic: Some(ord),
                    },
                    Some(span),
                );
                Some(RValue {
                    val: v,
                    c_ty: val_c_ty,
                    ssa_ty: val_ssa,
                })
            }
            "__atomic_load" if args.len() >= 2 => {
                let ptr_rv = self.lower_expr_rvalue(&args[0]);
                let ptr = self.ensure_ptr(ptr_rv, &args[0].span);
                let ret_rv = self.lower_expr_rvalue(&args[1]);
                let ret_ptr = self.ensure_ptr(ret_rv, &args[1].span);
                let val_c_ty = match self.ml.checked.types.get(ptr_rv.c_ty).kind {
                    CTypeKind::Ptr(p) => p,
                    _ => CTypeArena::INT,
                };
                let val_ssa = self.ml.lower_value_type(val_c_ty);
                let align = self.ml.c_alignof(val_c_ty);
                let ord = clamp_load_ordering(self.eval_ordering(args.get(2)));
                let v = self.emit(
                    val_ssa,
                    Inst::Load {
                        ptr,
                        ty: val_ssa,
                        align,
                        volatile: false,
                        atomic: Some(ord),
                    },
                    Some(span),
                );
                self.emit(
                    SsaTypeTable::VOID,
                    Inst::Store {
                        ptr: ret_ptr,
                        val: v,
                        align,
                        volatile: false,
                        atomic: None,
                    },
                    Some(span),
                );
                Some(void_rv(self))
            }
            "__c11_atomic_init" if args.len() >= 2 => {
                let ptr_rv = self.lower_expr_rvalue(&args[0]);
                let ptr = self.ensure_ptr(ptr_rv, &args[0].span);
                let val_c_ty = match self.ml.checked.types.get(ptr_rv.c_ty).kind {
                    CTypeKind::Ptr(p) => p,
                    _ => CTypeArena::INT,
                };
                let val_ssa = self.ml.lower_value_type(val_c_ty);
                let v_rv = self.lower_expr_rvalue(&args[1]);
                let v = self.cast_to_ssa(v_rv, val_c_ty, val_ssa, Some(&args[1].span));
                self.emit(
                    SsaTypeTable::VOID,
                    Inst::Store {
                        ptr,
                        val: v,
                        align: self.ml.c_alignof(val_c_ty),
                        volatile: false,
                        atomic: None,
                    },
                    Some(span),
                );
                Some(void_rv(self))
            }
            "__atomic_store_n" | "__c11_atomic_store" if args.len() >= 2 => {
                let ptr_rv = self.lower_expr_rvalue(&args[0]);
                let ptr = self.ensure_ptr(ptr_rv, &args[0].span);
                let val_c_ty = match self.ml.checked.types.get(ptr_rv.c_ty).kind {
                    CTypeKind::Ptr(p) => p,
                    _ => CTypeArena::INT,
                };
                let val_ssa = self.ml.lower_value_type(val_c_ty);
                let v_rv = self.lower_expr_rvalue(&args[1]);
                let v = self.cast_to_ssa(v_rv, val_c_ty, val_ssa, Some(&args[1].span));
                let ord = clamp_store_ordering(self.eval_ordering(args.get(2)));
                self.emit(
                    SsaTypeTable::VOID,
                    Inst::Store {
                        ptr,
                        val: v,
                        align: self.ml.c_alignof(val_c_ty),
                        volatile: false,
                        atomic: Some(ord),
                    },
                    Some(span),
                );
                Some(void_rv(self))
            }
            "__atomic_store" if args.len() >= 2 => {
                let ptr_rv = self.lower_expr_rvalue(&args[0]);
                let ptr = self.ensure_ptr(ptr_rv, &args[0].span);
                let val_ptr_rv = self.lower_expr_rvalue(&args[1]);
                let val_ptr = self.ensure_ptr(val_ptr_rv, &args[1].span);
                let val_c_ty = match self.ml.checked.types.get(ptr_rv.c_ty).kind {
                    CTypeKind::Ptr(p) => p,
                    _ => CTypeArena::INT,
                };
                let val_ssa = self.ml.lower_value_type(val_c_ty);
                let align = self.ml.c_alignof(val_c_ty);
                let v = self.emit(
                    val_ssa,
                    Inst::Load {
                        ptr: val_ptr,
                        ty: val_ssa,
                        align,
                        volatile: false,
                        atomic: None,
                    },
                    Some(span),
                );
                let ord = clamp_store_ordering(self.eval_ordering(args.get(2)));
                self.emit(
                    SsaTypeTable::VOID,
                    Inst::Store {
                        ptr,
                        val: v,
                        align,
                        volatile: false,
                        atomic: Some(ord),
                    },
                    Some(span),
                );
                Some(void_rv(self))
            }
            "__sync_lock_release" if !args.is_empty() => {
                let ptr_rv = self.lower_expr_rvalue(&args[0]);
                let ptr = self.ensure_ptr(ptr_rv, &args[0].span);
                let val_c_ty = match self.ml.checked.types.get(ptr_rv.c_ty).kind {
                    CTypeKind::Ptr(p) => p,
                    _ => CTypeArena::INT,
                };
                let val_ssa = self.ml.lower_value_type(val_c_ty);
                let z = self.emit_zero_val(val_ssa, Some(span));
                self.emit(
                    SsaTypeTable::VOID,
                    Inst::Store {
                        ptr,
                        val: z,
                        align: self.ml.c_alignof(val_c_ty),
                        volatile: false,
                        atomic: Some(AtomicOrdering::Release),
                    },
                    Some(span),
                );
                Some(void_rv(self))
            }
            "__atomic_exchange_n" | "__c11_atomic_exchange" | "__sync_lock_test_and_set"
                if args.len() >= 2 =>
            {
                Some(self.lower_atomic_rmw(AtomicRmwOp::Xchg, args, res_c_ty, false, false, span))
            }
            "__atomic_fetch_add" => {
                Some(self.lower_atomic_rmw(AtomicRmwOp::Add, args, res_c_ty, false, false, span))
            }
            "__atomic_fetch_sub" => {
                Some(self.lower_atomic_rmw(AtomicRmwOp::Sub, args, res_c_ty, false, false, span))
            }
            "__c11_atomic_fetch_add" => {
                Some(self.lower_atomic_rmw(AtomicRmwOp::Add, args, res_c_ty, false, true, span))
            }
            "__c11_atomic_fetch_sub" => {
                Some(self.lower_atomic_rmw(AtomicRmwOp::Sub, args, res_c_ty, false, true, span))
            }
            "__atomic_fetch_and" | "__c11_atomic_fetch_and" => {
                Some(self.lower_atomic_rmw(AtomicRmwOp::And, args, res_c_ty, false, false, span))
            }
            "__atomic_fetch_or" | "__c11_atomic_fetch_or" => {
                Some(self.lower_atomic_rmw(AtomicRmwOp::Or, args, res_c_ty, false, false, span))
            }
            "__atomic_fetch_xor" | "__c11_atomic_fetch_xor" => {
                Some(self.lower_atomic_rmw(AtomicRmwOp::Xor, args, res_c_ty, false, false, span))
            }
            "__atomic_fetch_nand" | "__sync_fetch_and_nand" => {
                Some(self.lower_atomic_nand(args, res_c_ty, false, span))
            }
            "__atomic_add_fetch" => {
                Some(self.lower_atomic_rmw(AtomicRmwOp::Add, args, res_c_ty, true, false, span))
            }
            "__atomic_sub_fetch" => {
                Some(self.lower_atomic_rmw(AtomicRmwOp::Sub, args, res_c_ty, true, false, span))
            }
            "__atomic_and_fetch" => {
                Some(self.lower_atomic_rmw(AtomicRmwOp::And, args, res_c_ty, true, false, span))
            }
            "__atomic_or_fetch" => {
                Some(self.lower_atomic_rmw(AtomicRmwOp::Or, args, res_c_ty, true, false, span))
            }
            "__atomic_xor_fetch" => {
                Some(self.lower_atomic_rmw(AtomicRmwOp::Xor, args, res_c_ty, true, false, span))
            }
            "__atomic_nand_fetch" | "__sync_nand_and_fetch" => {
                Some(self.lower_atomic_nand(args, res_c_ty, true, span))
            }
            "__sync_fetch_and_add" => {
                Some(self.lower_atomic_rmw(AtomicRmwOp::Add, args, res_c_ty, false, false, span))
            }
            "__sync_fetch_and_sub" => {
                Some(self.lower_atomic_rmw(AtomicRmwOp::Sub, args, res_c_ty, false, false, span))
            }
            "__sync_fetch_and_and" => {
                Some(self.lower_atomic_rmw(AtomicRmwOp::And, args, res_c_ty, false, false, span))
            }
            "__sync_fetch_and_or" => {
                Some(self.lower_atomic_rmw(AtomicRmwOp::Or, args, res_c_ty, false, false, span))
            }
            "__sync_fetch_and_xor" => {
                Some(self.lower_atomic_rmw(AtomicRmwOp::Xor, args, res_c_ty, false, false, span))
            }
            "__sync_add_and_fetch" => {
                Some(self.lower_atomic_rmw(AtomicRmwOp::Add, args, res_c_ty, true, false, span))
            }
            "__sync_sub_and_fetch" => {
                Some(self.lower_atomic_rmw(AtomicRmwOp::Sub, args, res_c_ty, true, false, span))
            }
            "__sync_and_and_fetch" => {
                Some(self.lower_atomic_rmw(AtomicRmwOp::And, args, res_c_ty, true, false, span))
            }
            "__sync_or_and_fetch" => {
                Some(self.lower_atomic_rmw(AtomicRmwOp::Or, args, res_c_ty, true, false, span))
            }
            "__sync_xor_and_fetch" => {
                Some(self.lower_atomic_rmw(AtomicRmwOp::Xor, args, res_c_ty, true, false, span))
            }
            "__atomic_compare_exchange_n" if args.len() >= 3 => Some(self.lower_cmpxchg_common(
                &args[0],
                &args[1],
                &args[2],
                false,
                args.get(4),
                args.get(5),
                span,
            )),
            "__c11_atomic_compare_exchange_strong" | "__c11_atomic_compare_exchange_weak"
                if args.len() >= 3 =>
            {
                Some(self.lower_cmpxchg_common(
                    &args[0],
                    &args[1],
                    &args[2],
                    false,
                    args.get(3),
                    args.get(4),
                    span,
                ))
            }
            "__atomic_compare_exchange" if args.len() >= 3 => Some(self.lower_cmpxchg_common(
                &args[0],
                &args[1],
                &args[2],
                true,
                args.get(4),
                args.get(5),
                span,
            )),
            "__sync_bool_compare_and_swap" | "__sync_val_compare_and_swap" if args.len() >= 3 => {
                let is_bool = name == "__sync_bool_compare_and_swap";
                let ptr_rv = self.lower_expr_rvalue(&args[0]);
                let ptr = self.ensure_ptr(ptr_rv, &args[0].span);
                let val_c_ty = match self.ml.checked.types.get(ptr_rv.c_ty).kind {
                    CTypeKind::Ptr(p) => p,
                    _ => CTypeArena::INT,
                };
                let val_ssa = self.ml.lower_value_type(val_c_ty);
                let old_rv = self.lower_expr_rvalue(&args[1]);
                let new_rv = self.lower_expr_rvalue(&args[2]);
                let expected = self.cast_to_ssa(old_rv, val_c_ty, val_ssa, Some(&args[1].span));
                let new_val = self.cast_to_ssa(new_rv, val_c_ty, val_ssa, Some(&args[2].span));
                let pair_ty = self.ml.intern_type(SsaType::Struct {
                    name: None,
                    fields: vec![val_ssa, SsaTypeTable::I1],
                    packed: false,
                });
                let pair = self.emit(
                    pair_ty,
                    Inst::CmpXchg {
                        ptr,
                        expected,
                        new_val,
                        success: AtomicOrdering::SeqCst,
                        failure: AtomicOrdering::SeqCst,
                    },
                    Some(span),
                );
                if is_bool {
                    let ok_i1 = self.emit(
                        SsaTypeTable::I1,
                        Inst::ExtractValue {
                            agg: pair,
                            agg_ty: pair_ty,
                            indices: vec![1],
                        },
                        Some(span),
                    );
                    let out = self.emit(
                        SsaTypeTable::I8,
                        Inst::ZExt {
                            val: ok_i1,
                            to: SsaTypeTable::I8,
                        },
                        Some(span),
                    );
                    Some(RValue {
                        val: out,
                        c_ty: CTypeArena::BOOL,
                        ssa_ty: SsaTypeTable::I8,
                    })
                } else {
                    let old_val = self.emit(
                        val_ssa,
                        Inst::ExtractValue {
                            agg: pair,
                            agg_ty: pair_ty,
                            indices: vec![0],
                        },
                        Some(span),
                    );
                    Some(RValue {
                        val: old_val,
                        c_ty: val_c_ty,
                        ssa_ty: val_ssa,
                    })
                }
            }
            "__atomic_thread_fence"
            | "__atomic_signal_fence"
            | "__c11_atomic_thread_fence"
            | "__c11_atomic_signal_fence"
            | "__sync_synchronize" => {
                let ord = if name == "__sync_synchronize" {
                    AtomicOrdering::SeqCst
                } else {
                    clamp_fence_ordering(self.eval_ordering(args.first()))
                };
                self.emit(
                    SsaTypeTable::VOID,
                    Inst::Fence { ordering: ord },
                    Some(span),
                );
                Some(void_rv(self))
            }
            "__c11_atomic_is_lock_free" if !args.is_empty() => {
                let max_w = if self.ml.config.target.arch == "wasm32" {
                    8
                } else {
                    u64::from(self.ml.config.target.pointer_width)
                };
                let out = if let Some(cv) = self.ml.eval_const_expr(&args[0]) {
                    let sz = cv.as_u128().unwrap_or(0);
                    let ok = sz >= 1 && sz <= u128::from(max_w) && sz.is_power_of_two();
                    self.emit_const_int(SsaTypeTable::I8, u128::from(ok), Some(span))
                } else {
                    let rv = self.lower_expr_rvalue(&args[0]);
                    let cmp_ty = match self.ml.type_cache.get(rv.ssa_ty) {
                        Some(SsaType::Int { bits }) if *bits > 64 => {
                            self.ml.intern_type(SsaType::Int { bits: *bits })
                        }
                        _ => SsaTypeTable::I64,
                    };
                    let sz = self.cast_int(rv.val, rv.ssa_ty, cmp_ty, false, Some(&args[0].span));
                    let zero = self.emit_const_int(cmp_ty, 0, Some(span));
                    let one = self.emit_const_int(cmp_ty, 1, Some(span));
                    let max_val = self.emit_const_int(cmp_ty, u128::from(max_w), Some(span));
                    let ge_one = self.emit(
                        SsaTypeTable::I1,
                        Inst::ICmp {
                            pred: ICmpPred::Uge,
                            lhs: sz,
                            rhs: one,
                        },
                        Some(span),
                    );
                    let le_max = self.emit(
                        SsaTypeTable::I1,
                        Inst::ICmp {
                            pred: ICmpPred::Ule,
                            lhs: sz,
                            rhs: max_val,
                        },
                        Some(span),
                    );
                    let sz_m1 = self.emit(
                        cmp_ty,
                        Inst::BinOp {
                            op: BinOp::Sub,
                            lhs: sz,
                            rhs: one,
                        },
                        Some(span),
                    );
                    let masked = self.emit(
                        cmp_ty,
                        Inst::BinOp {
                            op: BinOp::And,
                            lhs: sz,
                            rhs: sz_m1,
                        },
                        Some(span),
                    );
                    let is_pow2 = self.emit(
                        SsaTypeTable::I1,
                        Inst::ICmp {
                            pred: ICmpPred::Eq,
                            lhs: masked,
                            rhs: zero,
                        },
                        Some(span),
                    );
                    let ok1 = self.emit(
                        SsaTypeTable::I1,
                        Inst::BinOp {
                            op: BinOp::And,
                            lhs: ge_one,
                            rhs: le_max,
                        },
                        Some(span),
                    );
                    let ok = self.emit(
                        SsaTypeTable::I1,
                        Inst::BinOp {
                            op: BinOp::And,
                            lhs: ok1,
                            rhs: is_pow2,
                        },
                        Some(span),
                    );
                    self.emit(
                        SsaTypeTable::I8,
                        Inst::ZExt {
                            val: ok,
                            to: SsaTypeTable::I8,
                        },
                        Some(span),
                    )
                };
                Some(RValue {
                    val: out,
                    c_ty: CTypeArena::BOOL,
                    ssa_ty: SsaTypeTable::I8,
                })
            }
            "__builtin_expect" if !args.is_empty() => {
                let v = self.lower_expr_rvalue(&args[0]);
                if let Some(exp) = args.get(1) {
                    let _ = self.lower_expr_rvalue(exp);
                }
                Some(v)
            }
            "__builtin_isnan" if !args.is_empty() => {
                let v = self.lower_expr_rvalue(&args[0]);
                let cmp = self.emit(
                    SsaTypeTable::I1,
                    Inst::FCmp {
                        pred: FCmpPred::Uno,
                        lhs: v.val,
                        rhs: v.val,
                    },
                    Some(span),
                );
                let out = self.emit(
                    SsaTypeTable::I32,
                    Inst::ZExt {
                        val: cmp,
                        to: SsaTypeTable::I32,
                    },
                    Some(span),
                );
                Some(RValue {
                    val: out,
                    c_ty: CTypeArena::INT,
                    ssa_ty: SsaTypeTable::I32,
                })
            }
            "__builtin_isinf"
            | "__builtin_isinf_sign"
            | "__builtin_isfinite"
            | "__builtin_signbit"
                if !args.is_empty() =>
            {
                let v = self.lower_expr_rvalue(&args[0]);
                if self.ml.type_cache.float_bits(v.ssa_ty) == Some(80) {
                    let slot = self.emit_entry_alloca(v.ssa_ty, 16);
                    self.emit(
                        SsaTypeTable::VOID,
                        Inst::Store {
                            ptr: slot,
                            val: v.val,
                            align: 16,
                            volatile: false,
                            atomic: None,
                        },
                        Some(span),
                    );
                    let off8 = self.emit_const_int(SsaTypeTable::I64, 8, Some(span));
                    let se_ptr = self.emit(
                        SsaTypeTable::PTR,
                        Inst::Gep {
                            base: slot,
                            base_ty: SsaTypeTable::I8,
                            indices: vec![GepIndex::Elem(off8)],
                        },
                        Some(span),
                    );
                    let se = self.emit(
                        SsaTypeTable::I16,
                        Inst::Load {
                            ptr: se_ptr,
                            ty: SsaTypeTable::I16,
                            align: 8,
                            volatile: false,
                            atomic: None,
                        },
                        Some(span),
                    );
                    let out = if name == "__builtin_signbit" {
                        let sh15 = self.emit_const_int(SsaTypeTable::I16, 15, Some(span));
                        let sb = self.emit(
                            SsaTypeTable::I16,
                            Inst::BinOp {
                                op: BinOp::LShr,
                                lhs: se,
                                rhs: sh15,
                            },
                            Some(span),
                        );
                        self.cast_int(sb, SsaTypeTable::I16, SsaTypeTable::I32, false, Some(span))
                    } else {
                        let exp_mask = self.emit_const_int(SsaTypeTable::I16, 0x7fff, Some(span));
                        let exp = self.emit(
                            SsaTypeTable::I16,
                            Inst::BinOp {
                                op: BinOp::And,
                                lhs: se,
                                rhs: exp_mask,
                            },
                            Some(span),
                        );
                        if name == "__builtin_isfinite" {
                            let fin = self.emit(
                                SsaTypeTable::I1,
                                Inst::ICmp {
                                    pred: ICmpPred::Ult,
                                    lhs: exp,
                                    rhs: exp_mask,
                                },
                                Some(span),
                            );
                            self.emit(
                                SsaTypeTable::I32,
                                Inst::ZExt {
                                    val: fin,
                                    to: SsaTypeTable::I32,
                                },
                                Some(span),
                            )
                        } else {
                            let exp_eq = self.emit(
                                SsaTypeTable::I1,
                                Inst::ICmp {
                                    pred: ICmpPred::Eq,
                                    lhs: exp,
                                    rhs: exp_mask,
                                },
                                Some(span),
                            );
                            let m = self.emit(
                                SsaTypeTable::I64,
                                Inst::Load {
                                    ptr: slot,
                                    ty: SsaTypeTable::I64,
                                    align: 16,
                                    volatile: false,
                                    atomic: None,
                                },
                                Some(span),
                            );
                            let frac_mask = self.emit_const_int(
                                SsaTypeTable::I64,
                                0x7fff_ffff_ffff_ffff,
                                Some(span),
                            );
                            let frac = self.emit(
                                SsaTypeTable::I64,
                                Inst::BinOp {
                                    op: BinOp::And,
                                    lhs: m,
                                    rhs: frac_mask,
                                },
                                Some(span),
                            );
                            let zero64 = self.emit_const_int(SsaTypeTable::I64, 0, Some(span));
                            let frac_z = self.emit(
                                SsaTypeTable::I1,
                                Inst::ICmp {
                                    pred: ICmpPred::Eq,
                                    lhs: frac,
                                    rhs: zero64,
                                },
                                Some(span),
                            );
                            let is_inf = self.emit(
                                SsaTypeTable::I1,
                                Inst::BinOp {
                                    op: BinOp::And,
                                    lhs: exp_eq,
                                    rhs: frac_z,
                                },
                                Some(span),
                            );
                            if name == "__builtin_isinf" {
                                self.emit(
                                    SsaTypeTable::I32,
                                    Inst::ZExt {
                                        val: is_inf,
                                        to: SsaTypeTable::I32,
                                    },
                                    Some(span),
                                )
                            } else {
                                let sbit =
                                    self.emit_const_int(SsaTypeTable::I16, 0x8000, Some(span));
                                let masked_s = self.emit(
                                    SsaTypeTable::I16,
                                    Inst::BinOp {
                                        op: BinOp::And,
                                        lhs: se,
                                        rhs: sbit,
                                    },
                                    Some(span),
                                );
                                let z16 = self.emit_const_int(SsaTypeTable::I16, 0, Some(span));
                                let is_neg = self.emit(
                                    SsaTypeTable::I1,
                                    Inst::ICmp {
                                        pred: ICmpPred::Ne,
                                        lhs: masked_s,
                                        rhs: z16,
                                    },
                                    Some(span),
                                );
                                let neg1 = self.emit_const_int(
                                    SsaTypeTable::I32,
                                    (-1i32) as u128,
                                    Some(span),
                                );
                                let pos1 = self.emit_const_int(SsaTypeTable::I32, 1, Some(span));
                                let zero32 = self.emit_const_int(SsaTypeTable::I32, 0, Some(span));
                                let signed_inf = self.emit(
                                    SsaTypeTable::I32,
                                    Inst::Select {
                                        cond: is_neg,
                                        then_val: neg1,
                                        else_val: pos1,
                                    },
                                    Some(span),
                                );
                                self.emit(
                                    SsaTypeTable::I32,
                                    Inst::Select {
                                        cond: is_inf,
                                        then_val: signed_inf,
                                        else_val: zero32,
                                    },
                                    Some(span),
                                )
                            }
                        }
                    };
                    return Some(RValue {
                        val: out,
                        c_ty: CTypeArena::INT,
                        ssa_ty: SsaTypeTable::I32,
                    });
                }
                let (fp_val, int_ty, abs_mask, exp_mask, sign_shift) =
                    if v.ssa_ty == SsaTypeTable::F32 {
                        (
                            v.val,
                            SsaTypeTable::I32,
                            0x7fff_ffffu128,
                            0x7f80_0000u128,
                            31u128,
                        )
                    } else if v.ssa_ty == SsaTypeTable::F64 {
                        (
                            v.val,
                            SsaTypeTable::I64,
                            0x7fff_ffff_ffff_ffffu128,
                            0x7ff0_0000_0000_0000u128,
                            63u128,
                        )
                    } else {
                        let f64_v = self.emit(
                            SsaTypeTable::F64,
                            Inst::FpCast {
                                op: FpCastOp::FpTrunc,
                                val: v.val,
                                to: SsaTypeTable::F64,
                            },
                            Some(span),
                        );
                        (
                            f64_v,
                            SsaTypeTable::I64,
                            0x7fff_ffff_ffff_ffffu128,
                            0x7ff0_0000_0000_0000u128,
                            63u128,
                        )
                    };
                let bits = self.emit(
                    int_ty,
                    Inst::BitCast {
                        val: fp_val,
                        to: int_ty,
                    },
                    Some(span),
                );
                let out = if name == "__builtin_signbit" {
                    let sh = self.emit_const_int(int_ty, sign_shift, Some(span));
                    let s = self.emit(
                        int_ty,
                        Inst::BinOp {
                            op: BinOp::LShr,
                            lhs: bits,
                            rhs: sh,
                        },
                        Some(span),
                    );
                    self.cast_int(s, int_ty, SsaTypeTable::I32, false, Some(span))
                } else {
                    let mask_v = self.emit_const_int(int_ty, abs_mask, Some(span));
                    let abs_v = self.emit(
                        int_ty,
                        Inst::BinOp {
                            op: BinOp::And,
                            lhs: bits,
                            rhs: mask_v,
                        },
                        Some(span),
                    );
                    let exp_v = self.emit_const_int(int_ty, exp_mask, Some(span));
                    if name == "__builtin_isfinite" {
                        let fin = self.emit(
                            SsaTypeTable::I1,
                            Inst::ICmp {
                                pred: ICmpPred::Ult,
                                lhs: abs_v,
                                rhs: exp_v,
                            },
                            Some(span),
                        );
                        self.emit(
                            SsaTypeTable::I32,
                            Inst::ZExt {
                                val: fin,
                                to: SsaTypeTable::I32,
                            },
                            Some(span),
                        )
                    } else {
                        let is_inf = self.emit(
                            SsaTypeTable::I1,
                            Inst::ICmp {
                                pred: ICmpPred::Eq,
                                lhs: abs_v,
                                rhs: exp_v,
                            },
                            Some(span),
                        );
                        if name == "__builtin_isinf" {
                            self.emit(
                                SsaTypeTable::I32,
                                Inst::ZExt {
                                    val: is_inf,
                                    to: SsaTypeTable::I32,
                                },
                                Some(span),
                            )
                        } else {
                            let sh = self.emit_const_int(int_ty, sign_shift, Some(span));
                            let s = self.emit(
                                int_ty,
                                Inst::BinOp {
                                    op: BinOp::LShr,
                                    lhs: bits,
                                    rhs: sh,
                                },
                                Some(span),
                            );
                            let zero_i = self.emit_const_int(int_ty, 0, Some(span));
                            let is_neg = self.emit(
                                SsaTypeTable::I1,
                                Inst::ICmp {
                                    pred: ICmpPred::Ne,
                                    lhs: s,
                                    rhs: zero_i,
                                },
                                Some(span),
                            );
                            let neg1 =
                                self.emit_const_int(SsaTypeTable::I32, (-1i32) as u128, Some(span));
                            let pos1 = self.emit_const_int(SsaTypeTable::I32, 1, Some(span));
                            let zero32 = self.emit_const_int(SsaTypeTable::I32, 0, Some(span));
                            let signed_inf = self.emit(
                                SsaTypeTable::I32,
                                Inst::Select {
                                    cond: is_neg,
                                    then_val: neg1,
                                    else_val: pos1,
                                },
                                Some(span),
                            );
                            self.emit(
                                SsaTypeTable::I32,
                                Inst::Select {
                                    cond: is_inf,
                                    then_val: signed_inf,
                                    else_val: zero32,
                                },
                                Some(span),
                            )
                        }
                    }
                };
                Some(RValue {
                    val: out,
                    c_ty: CTypeArena::INT,
                    ssa_ty: SsaTypeTable::I32,
                })
            }
            "__builtin_constant_p" if !args.is_empty() => {
                let is_const = self
                    .ml
                    .checked
                    .const_values
                    .contains_key(&(args[0].expr_id as u32))
                    || self.ml.eval_const_expr(&args[0]).is_some();
                let v = self.emit_const_int(SsaTypeTable::I32, u128::from(is_const), Some(span));
                Some(RValue {
                    val: v,
                    c_ty: CTypeArena::INT,
                    ssa_ty: SsaTypeTable::I32,
                })
            }
            "__builtin_unreachable" => {
                self.terminate(Term::Trap(TrapCode::Unreachable));
                Some(void_rv(self))
            }
            "__builtin_trap" | "__builtin_abort" => {
                self.terminate(Term::Trap(TrapCode::ExplicitTrap));
                Some(void_rv(self))
            }
            "__builtin_alloca" | "__builtin_alloca_uninitialized" => {
                let count = if let Some(a) = args.first() {
                    let rv = self.lower_expr_rvalue(a);
                    self.cast_int(rv.val, rv.ssa_ty, SsaTypeTable::I64, false, Some(&a.span))
                } else {
                    self.emit_const_int(SsaTypeTable::I64, 0, Some(span))
                };
                let ptr = self.emit(
                    SsaTypeTable::PTR,
                    Inst::Alloca {
                        ty: SsaTypeTable::I8,
                        align: 16,
                        count: Some(count),
                    },
                    Some(span),
                );
                Some(RValue {
                    val: ptr,
                    c_ty: CTypeArena::VOID_PTR,
                    ssa_ty: SsaTypeTable::PTR,
                })
            }
            "__builtin_memcpy" | "__builtin_memmove" if args.len() >= 3 => {
                let allow_overlap = name == "__builtin_memmove";
                let dst_rv = self.lower_expr_rvalue(&args[0]);
                let src_rv = self.lower_expr_rvalue(&args[1]);
                let len_rv = self.lower_expr_rvalue(&args[2]);
                let dst = self.ensure_ptr(dst_rv, &args[0].span);
                let src = self.ensure_ptr(src_rv, &args[1].span);
                let len = self.cast_int(
                    len_rv.val,
                    len_rv.ssa_ty,
                    SsaTypeTable::I64,
                    false,
                    Some(&args[2].span),
                );
                self.emit(
                    SsaTypeTable::VOID,
                    Inst::Memcpy {
                        dst,
                        src,
                        len,
                        volatile: false,
                        allow_overlap,
                    },
                    Some(span),
                );
                Some(RValue {
                    val: dst,
                    c_ty: CTypeArena::VOID_PTR,
                    ssa_ty: SsaTypeTable::PTR,
                })
            }
            "__builtin_memset" if args.len() >= 3 => {
                let dst_rv = self.lower_expr_rvalue(&args[0]);
                let val_rv = self.lower_expr_rvalue(&args[1]);
                let len_rv = self.lower_expr_rvalue(&args[2]);
                let dst = self.ensure_ptr(dst_rv, &args[0].span);
                let val = self.cast_int(
                    val_rv.val,
                    val_rv.ssa_ty,
                    SsaTypeTable::I8,
                    false,
                    Some(&args[1].span),
                );
                let len = self.cast_int(
                    len_rv.val,
                    len_rv.ssa_ty,
                    SsaTypeTable::I64,
                    false,
                    Some(&args[2].span),
                );
                self.emit(
                    SsaTypeTable::VOID,
                    Inst::Memset {
                        dst,
                        val,
                        len,
                        volatile: false,
                    },
                    Some(span),
                );
                Some(RValue {
                    val: dst,
                    c_ty: CTypeArena::VOID_PTR,
                    ssa_ty: SsaTypeTable::PTR,
                })
            }
            "__builtin_strlen" if !args.is_empty() => {
                let s_rv = self.lower_expr_rvalue(&args[0]);
                let s_ptr = self.ensure_ptr(s_rv, &args[0].span);
                let ret_ty = self.ml.ptr_int_ty;
                let fid =
                    self.ml
                        .get_or_declare_func("strlen", vec![SsaTypeTable::PTR], ret_ty, false);
                let v = self.emit(
                    ret_ty,
                    Inst::Call {
                        callee: fid,
                        args: vec![s_ptr],
                    },
                    Some(span),
                );
                Some(RValue {
                    val: v,
                    c_ty: res_c_ty,
                    ssa_ty: ret_ty,
                })
            }
            "__builtin_strcmp" if args.len() >= 2 => {
                let a_rv = self.lower_expr_rvalue(&args[0]);
                let b_rv = self.lower_expr_rvalue(&args[1]);
                let a_ptr = self.ensure_ptr(a_rv, &args[0].span);
                let b_ptr = self.ensure_ptr(b_rv, &args[1].span);
                let fid = self.ml.get_or_declare_func(
                    "strcmp",
                    vec![SsaTypeTable::PTR, SsaTypeTable::PTR],
                    SsaTypeTable::I32,
                    false,
                );
                let v = self.emit(
                    SsaTypeTable::I32,
                    Inst::Call {
                        callee: fid,
                        args: vec![a_ptr, b_ptr],
                    },
                    Some(span),
                );
                Some(RValue {
                    val: v,
                    c_ty: CTypeArena::INT,
                    ssa_ty: SsaTypeTable::I32,
                })
            }
            "__builtin_strncmp" | "__builtin_memcmp" if args.len() >= 3 => {
                let lib_name = if name == "__builtin_strncmp" {
                    "strncmp"
                } else {
                    "memcmp"
                };
                let a_rv = self.lower_expr_rvalue(&args[0]);
                let b_rv = self.lower_expr_rvalue(&args[1]);
                let n_rv = self.lower_expr_rvalue(&args[2]);
                let a_ptr = self.ensure_ptr(a_rv, &args[0].span);
                let b_ptr = self.ensure_ptr(b_rv, &args[1].span);
                let size_ty = self.ml.ptr_int_ty;
                let n_val =
                    self.cast_int(n_rv.val, n_rv.ssa_ty, size_ty, false, Some(&args[2].span));
                let fid = self.ml.get_or_declare_func(
                    lib_name,
                    vec![SsaTypeTable::PTR, SsaTypeTable::PTR, size_ty],
                    SsaTypeTable::I32,
                    false,
                );
                let v = self.emit(
                    SsaTypeTable::I32,
                    Inst::Call {
                        callee: fid,
                        args: vec![a_ptr, b_ptr, n_val],
                    },
                    Some(span),
                );
                Some(RValue {
                    val: v,
                    c_ty: CTypeArena::INT,
                    ssa_ty: SsaTypeTable::I32,
                })
            }
            "__builtin_return_address" | "__builtin_frame_address" => {
                let level = args
                    .first()
                    .and_then(|e| self.ml.eval_const_expr(e))
                    .and_then(|v| v.as_u64())
                    .unwrap_or(0) as u32;
                let intr_name = if name == "__builtin_return_address" {
                    "llvm.returnaddress"
                } else {
                    "llvm.frameaddress.p0"
                };
                let fid = self.ml.get_or_declare_func(
                    intr_name,
                    vec![SsaTypeTable::I32],
                    SsaTypeTable::PTR,
                    false,
                );
                let lvl = self.emit_const_int(SsaTypeTable::I32, u128::from(level), Some(span));
                let v = self.emit(
                    SsaTypeTable::PTR,
                    Inst::Call {
                        callee: fid,
                        args: vec![lvl],
                    },
                    Some(span),
                );
                Some(RValue {
                    val: v,
                    c_ty: CTypeArena::VOID_PTR,
                    ssa_ty: SsaTypeTable::PTR,
                })
            }
            "__builtin_extract_return_addr" if !args.is_empty() => {
                let rv = self.lower_expr_rvalue(&args[0]);
                let val = self.ensure_ptr(rv, &args[0].span);
                Some(RValue {
                    val,
                    c_ty: CTypeArena::VOID_PTR,
                    ssa_ty: SsaTypeTable::PTR,
                })
            }
            "__builtin_memchr" if args.len() >= 3 => {
                let s_rv = self.lower_expr_rvalue(&args[0]);
                let c_rv = self.lower_expr_rvalue(&args[1]);
                let n_rv = self.lower_expr_rvalue(&args[2]);
                let s_ptr = self.ensure_ptr(s_rv, &args[0].span);
                let c_val = self.cast_int(
                    c_rv.val,
                    c_rv.ssa_ty,
                    SsaTypeTable::I32,
                    true,
                    Some(&args[1].span),
                );
                let size_ty = self.ml.ptr_int_ty;
                let n_val =
                    self.cast_int(n_rv.val, n_rv.ssa_ty, size_ty, false, Some(&args[2].span));
                let fid = self.ml.get_or_declare_func(
                    "memchr",
                    vec![SsaTypeTable::PTR, SsaTypeTable::I32, size_ty],
                    SsaTypeTable::PTR,
                    false,
                );
                let v = self.emit(
                    SsaTypeTable::PTR,
                    Inst::Call {
                        callee: fid,
                        args: vec![s_ptr, c_val, n_val],
                    },
                    Some(span),
                );
                Some(RValue {
                    val: v,
                    c_ty: CTypeArena::VOID_PTR,
                    ssa_ty: SsaTypeTable::PTR,
                })
            }
            "__builtin_strcpy" | "__builtin_strcat" if args.len() >= 2 => {
                let lib_name = if name == "__builtin_strcpy" {
                    "strcpy"
                } else {
                    "strcat"
                };
                let dst_rv = self.lower_expr_rvalue(&args[0]);
                let src_rv = self.lower_expr_rvalue(&args[1]);
                let dst_ptr = self.ensure_ptr(dst_rv, &args[0].span);
                let src_ptr = self.ensure_ptr(src_rv, &args[1].span);
                let fid = self.ml.get_or_declare_func(
                    lib_name,
                    vec![SsaTypeTable::PTR, SsaTypeTable::PTR],
                    SsaTypeTable::PTR,
                    false,
                );
                let v = self.emit(
                    SsaTypeTable::PTR,
                    Inst::Call {
                        callee: fid,
                        args: vec![dst_ptr, src_ptr],
                    },
                    Some(span),
                );
                Some(RValue {
                    val: v,
                    c_ty: res_c_ty,
                    ssa_ty: SsaTypeTable::PTR,
                })
            }
            "__builtin_strncpy" | "__builtin_strncat" if args.len() >= 3 => {
                let lib_name = if name == "__builtin_strncpy" {
                    "strncpy"
                } else {
                    "strncat"
                };
                let dst_rv = self.lower_expr_rvalue(&args[0]);
                let src_rv = self.lower_expr_rvalue(&args[1]);
                let n_rv = self.lower_expr_rvalue(&args[2]);
                let dst_ptr = self.ensure_ptr(dst_rv, &args[0].span);
                let src_ptr = self.ensure_ptr(src_rv, &args[1].span);
                let size_ty = self.ml.ptr_int_ty;
                let n_val =
                    self.cast_int(n_rv.val, n_rv.ssa_ty, size_ty, false, Some(&args[2].span));
                let fid = self.ml.get_or_declare_func(
                    lib_name,
                    vec![SsaTypeTable::PTR, SsaTypeTable::PTR, size_ty],
                    SsaTypeTable::PTR,
                    false,
                );
                let v = self.emit(
                    SsaTypeTable::PTR,
                    Inst::Call {
                        callee: fid,
                        args: vec![dst_ptr, src_ptr, n_val],
                    },
                    Some(span),
                );
                Some(RValue {
                    val: v,
                    c_ty: res_c_ty,
                    ssa_ty: SsaTypeTable::PTR,
                })
            }
            "__builtin_object_size" | "__builtin_dynamic_object_size" if !args.is_empty() => {
                let kind = args
                    .get(1)
                    .and_then(|e| self.ml.eval_const_expr(e))
                    .and_then(|v| v.as_u64())
                    .unwrap_or(0);
                let size_ty = self.ml.ptr_int_ty;
                let bits = self.ml.type_cache.int_bits(size_ty).unwrap_or(64);
                let unknown = if (kind & 2) != 0 {
                    0u128
                } else {
                    mask_to_bits(bits, u128::MAX)
                };
                let v = self.emit_const_int(size_ty, unknown, Some(span));
                Some(RValue {
                    val: v,
                    c_ty: res_c_ty,
                    ssa_ty: size_ty,
                })
            }
            "__builtin_va_start" if !args.is_empty() => {
                let ap = self.lower_va_list_ptr(&args[0]);
                self.emit(
                    SsaTypeTable::VOID,
                    Inst::VaCtl {
                        op: VaOp::Start,
                        ap,
                        src: None,
                    },
                    Some(span),
                );
                Some(void_rv(self))
            }
            "__builtin_va_end" if !args.is_empty() => {
                let ap = self.lower_va_list_ptr(&args[0]);
                self.emit(
                    SsaTypeTable::VOID,
                    Inst::VaCtl {
                        op: VaOp::End,
                        ap,
                        src: None,
                    },
                    Some(span),
                );
                Some(void_rv(self))
            }
            "__builtin_va_copy" if args.len() >= 2 => {
                let ap = self.lower_va_list_ptr(&args[0]);
                let src = self.lower_va_list_ptr(&args[1]);
                self.emit(
                    SsaTypeTable::VOID,
                    Inst::VaCtl {
                        op: VaOp::Copy,
                        ap,
                        src: Some(src),
                    },
                    Some(span),
                );
                Some(void_rv(self))
            }
            "__builtin_prefetch" | "__builtin_assume" => {
                for a in args {
                    let _ = self.lower_expr_rvalue(a);
                }
                Some(void_rv(self))
            }
            "__builtin_add_overflow" | "__builtin_sub_overflow" | "__builtin_mul_overflow"
                if args.len() >= 3 =>
            {
                let bop = match name {
                    "__builtin_add_overflow" => BinOp::Add,
                    "__builtin_sub_overflow" => BinOp::Sub,
                    _ => BinOp::Mul,
                };
                Some(self.lower_overflow_builtin(
                    bop,
                    &args[0],
                    &args[1],
                    CTypeArena::INT,
                    Some(&args[2]),
                    span,
                ))
            }
            "__builtin_add_overflow_p"
            | "__builtin_sub_overflow_p"
            | "__builtin_mul_overflow_p"
                if args.len() >= 3 =>
            {
                let bop = match name {
                    "__builtin_add_overflow_p" => BinOp::Add,
                    "__builtin_sub_overflow_p" => BinOp::Sub,
                    _ => BinOp::Mul,
                };
                let out_c = self.ml.checked.expr_type(args[2].expr_id);
                Some(self.lower_overflow_builtin(bop, &args[0], &args[1], out_c, None, span))
            }
            "__builtin_bswap16" if !args.is_empty() => {
                let rv = self.lower_expr_rvalue(&args[0]);
                let v = self.cast_int(rv.val, rv.ssa_ty, SsaTypeTable::I16, false, Some(span));
                let sh8 = self.emit_const_int(SsaTypeTable::I16, 8, Some(span));
                let hi = self.emit(
                    SsaTypeTable::I16,
                    Inst::BinOp {
                        op: BinOp::Shl,
                        lhs: v,
                        rhs: sh8,
                    },
                    Some(span),
                );
                let lo = self.emit(
                    SsaTypeTable::I16,
                    Inst::BinOp {
                        op: BinOp::LShr,
                        lhs: v,
                        rhs: sh8,
                    },
                    Some(span),
                );
                let out = self.emit(
                    SsaTypeTable::I16,
                    Inst::BinOp {
                        op: BinOp::Or,
                        lhs: hi,
                        rhs: lo,
                    },
                    Some(span),
                );
                Some(RValue {
                    val: out,
                    c_ty: CTypeArena::USHORT,
                    ssa_ty: SsaTypeTable::I16,
                })
            }
            "__builtin_bswap32" if !args.is_empty() => {
                let rv = self.lower_expr_rvalue(&args[0]);
                let v = self.cast_int(rv.val, rv.ssa_ty, SsaTypeTable::I32, false, Some(span));
                let out = self.emit_bswap32(v, span);
                Some(RValue {
                    val: out,
                    c_ty: CTypeArena::UINT,
                    ssa_ty: SsaTypeTable::I32,
                })
            }
            "__builtin_bswap64" if !args.is_empty() => {
                let rv = self.lower_expr_rvalue(&args[0]);
                let v = self.cast_int(rv.val, rv.ssa_ty, SsaTypeTable::I64, false, Some(span));
                let out = self.emit_bswap64(v, span);
                Some(RValue {
                    val: out,
                    c_ty: CTypeArena::ULLONG,
                    ssa_ty: SsaTypeTable::I64,
                })
            }
            "__builtin_popcount"
            | "__builtin_popcountl"
            | "__builtin_popcountll"
            | "__builtin_parity"
            | "__builtin_parityl"
            | "__builtin_parityll"
            | "__builtin_clz"
            | "__builtin_clzl"
            | "__builtin_clzll"
            | "__builtin_ctz"
            | "__builtin_ctzl"
            | "__builtin_ctzll"
            | "__builtin_ffs"
            | "__builtin_ffsl"
            | "__builtin_ffsll"
                if !args.is_empty() =>
            {
                let rv = self.lower_expr_rvalue(&args[0]);
                let is_64 = name.ends_with("ll")
                    || (name.ends_with('l') && self.ml.config.target.pointer_width >= 8);
                let ty = if is_64 {
                    SsaTypeTable::I64
                } else {
                    SsaTypeTable::I32
                };
                let bits = if is_64 { 64u16 } else { 32u16 };
                let v = self.cast_int(
                    rv.val,
                    rv.ssa_ty,
                    ty,
                    self.ml.c_is_signed(rv.c_ty),
                    Some(span),
                );
                let out = if name.starts_with("__builtin_popcount") {
                    self.emit_popcount(v, ty, bits, span)
                } else if name.starts_with("__builtin_parity") {
                    let pc = self.emit_popcount(v, ty, bits, span);
                    let one = self.emit_const_int(SsaTypeTable::I32, 1, Some(span));
                    self.emit(
                        SsaTypeTable::I32,
                        Inst::BinOp {
                            op: BinOp::And,
                            lhs: pc,
                            rhs: one,
                        },
                        Some(span),
                    )
                } else if name.starts_with("__builtin_clz") {
                    self.emit_clz(v, ty, bits, span)
                } else if name.starts_with("__builtin_ctz") {
                    self.emit_ctz(v, ty, bits, span)
                } else {
                    // ffs(x): 0 if x == 0 else ctz(x) + 1
                    let zero = self.emit_const_int(ty, 0, Some(span));
                    let is_z = self.emit(
                        SsaTypeTable::I1,
                        Inst::ICmp {
                            pred: ICmpPred::Eq,
                            lhs: v,
                            rhs: zero,
                        },
                        Some(span),
                    );
                    let ctz = self.emit_ctz(v, ty, bits, span);
                    let one = self.emit_const_int(SsaTypeTable::I32, 1, Some(span));
                    let plus1 = self.emit(
                        SsaTypeTable::I32,
                        Inst::BinOp {
                            op: BinOp::Add,
                            lhs: ctz,
                            rhs: one,
                        },
                        Some(span),
                    );
                    let z32 = self.emit_const_int(SsaTypeTable::I32, 0, Some(span));
                    self.emit(
                        SsaTypeTable::I32,
                        Inst::Select {
                            cond: is_z,
                            then_val: z32,
                            else_val: plus1,
                        },
                        Some(span),
                    )
                };
                Some(RValue {
                    val: out,
                    c_ty: CTypeArena::INT,
                    ssa_ty: SsaTypeTable::I32,
                })
            }
            _ => None,
        }
    }

    fn lower_atomic_rmw(
        &mut self,
        op: AtomicRmwOp,
        args: &[Expr],
        res_c_ty: CTypeId,
        return_new: bool,
        scale_ptr: bool,
        span: &SourceSpan,
    ) -> RValue {
        if args.len() < 2 {
            let z = self.emit_const_int(SsaTypeTable::I32, 0, Some(span));
            return RValue {
                val: z,
                c_ty: CTypeArena::INT,
                ssa_ty: SsaTypeTable::I32,
            };
        }
        let ptr_rv = self.lower_expr_rvalue(&args[0]);
        let ptr = self.ensure_ptr(ptr_rv, &args[0].span);
        let val_c_ty = match self.ml.checked.types.get(ptr_rv.c_ty).kind {
            CTypeKind::Ptr(p) => p,
            _ => res_c_ty,
        };
        let val_ssa = self.ml.lower_value_type(val_c_ty);
        let is_ptr_val = val_ssa == SsaTypeTable::PTR;
        let rmw_ssa = if is_ptr_val {
            self.ml.ptr_int_ty
        } else {
            val_ssa
        };
        let rhs_rv = self.lower_expr_rvalue(&args[1]);
        let mut rhs = if is_ptr_val {
            if rhs_rv.ssa_ty == SsaTypeTable::PTR {
                self.emit(
                    rmw_ssa,
                    Inst::PtrToInt {
                        val: rhs_rv.val,
                        to: rmw_ssa,
                    },
                    Some(&args[1].span),
                )
            } else {
                self.cast_int(
                    rhs_rv.val,
                    rhs_rv.ssa_ty,
                    rmw_ssa,
                    self.ml.c_is_signed(rhs_rv.c_ty),
                    Some(&args[1].span),
                )
            }
        } else {
            self.cast_to_ssa(rhs_rv, val_c_ty, rmw_ssa, Some(&args[1].span))
        };
        if scale_ptr
            && matches!(op, AtomicRmwOp::Add | AtomicRmwOp::Sub)
            && rhs_rv.ssa_ty != SsaTypeTable::PTR
        {
            if let CTypeKind::Ptr(elem) = self.ml.checked.types.get(val_c_ty).kind {
                let sz = self.ml.c_sizeof(elem);
                if sz > 1 {
                    let sz_val = self.emit_const_int(rmw_ssa, u128::from(sz), Some(span));
                    rhs = self.emit(
                        rmw_ssa,
                        Inst::BinOp {
                            op: BinOp::Mul,
                            lhs: rhs,
                            rhs: sz_val,
                        },
                        Some(span),
                    );
                }
            }
        }
        let ord = self.eval_ordering(args.get(2));
        let old = self.emit(
            rmw_ssa,
            Inst::AtomicRmw {
                op,
                ptr,
                val: rhs,
                ordering: ord,
            },
            Some(span),
        );
        let out_int = if return_new {
            let bop = match op {
                AtomicRmwOp::Add => Some(BinOp::Add),
                AtomicRmwOp::Sub => Some(BinOp::Sub),
                AtomicRmwOp::And => Some(BinOp::And),
                AtomicRmwOp::Or => Some(BinOp::Or),
                AtomicRmwOp::Xor => Some(BinOp::Xor),
                _ => None,
            };
            if let Some(op_bin) = bop {
                self.emit(
                    rmw_ssa,
                    Inst::BinOp {
                        op: op_bin,
                        lhs: old,
                        rhs,
                    },
                    Some(span),
                )
            } else {
                rhs
            }
        } else {
            old
        };
        let out = if is_ptr_val {
            self.emit(
                SsaTypeTable::PTR,
                Inst::IntToPtr {
                    val: out_int,
                    to: SsaTypeTable::PTR,
                },
                Some(span),
            )
        } else {
            out_int
        };
        RValue {
            val: out,
            c_ty: val_c_ty,
            ssa_ty: val_ssa,
        }
    }

    fn lower_atomic_nand(
        &mut self,
        args: &[Expr],
        res_c_ty: CTypeId,
        return_new: bool,
        span: &SourceSpan,
    ) -> RValue {
        if args.len() < 2 {
            let z = self.emit_const_int(SsaTypeTable::I32, 0, Some(span));
            return RValue {
                val: z,
                c_ty: CTypeArena::INT,
                ssa_ty: SsaTypeTable::I32,
            };
        }
        let ptr_rv = self.lower_expr_rvalue(&args[0]);
        let ptr = self.ensure_ptr(ptr_rv, &args[0].span);
        let val_c_ty = match self.ml.checked.types.get(ptr_rv.c_ty).kind {
            CTypeKind::Ptr(p) => p,
            _ => res_c_ty,
        };
        let val_ssa = self.ml.lower_value_type(val_c_ty);
        let rmw_ssa = if self.ml.type_cache.is_int(val_ssa) {
            val_ssa
        } else {
            self.ml.ptr_int_ty
        };
        let rhs_rv = self.lower_expr_rvalue(&args[1]);
        let rhs = self.cast_to_ssa(rhs_rv, val_c_ty, rmw_ssa, Some(&args[1].span));
        let succ = self.eval_ordering(args.get(2));
        let fail = clamp_cmpxchg_failure(succ, succ);
        let align = self.ml.c_alignof(val_c_ty);

        let cur_slot = self.emit_entry_alloca(rmw_ssa, align);
        let new_slot = self.emit_entry_alloca(rmw_ssa, align);
        let init_val = self.emit(
            rmw_ssa,
            Inst::Load {
                ptr,
                ty: rmw_ssa,
                align,
                volatile: false,
                atomic: Some(AtomicOrdering::Relaxed),
            },
            Some(span),
        );
        self.emit(
            SsaTypeTable::VOID,
            Inst::Store {
                ptr: cur_slot,
                val: init_val,
                align,
                volatile: false,
                atomic: None,
            },
            Some(span),
        );
        let loop_bb = self.new_block("atomic.nand.loop");
        let done_bb = self.new_block("atomic.nand.done");
        self.terminate(Term::Br(loop_bb));
        self.switch_to_block(loop_bb);
        let exp = self.emit(
            rmw_ssa,
            Inst::Load {
                ptr: cur_slot,
                ty: rmw_ssa,
                align,
                volatile: false,
                atomic: None,
            },
            Some(span),
        );
        let and_v = self.emit(
            rmw_ssa,
            Inst::BinOp {
                op: BinOp::And,
                lhs: exp,
                rhs,
            },
            Some(span),
        );
        let nand_v = self.emit(
            rmw_ssa,
            Inst::UnaryOp {
                op: SsaUnaryOp::BitNot,
                operand: and_v,
            },
            Some(span),
        );
        self.emit(
            SsaTypeTable::VOID,
            Inst::Store {
                ptr: new_slot,
                val: nand_v,
                align,
                volatile: false,
                atomic: None,
            },
            Some(span),
        );
        let pair_ty = self.ml.intern_type(SsaType::Struct {
            name: None,
            fields: vec![rmw_ssa, SsaTypeTable::I1],
            packed: false,
        });
        let pair = self.emit(
            pair_ty,
            Inst::CmpXchg {
                ptr,
                expected: exp,
                new_val: nand_v,
                success: succ,
                failure: fail,
            },
            Some(span),
        );
        let old_val = self.emit(
            rmw_ssa,
            Inst::ExtractValue {
                agg: pair,
                agg_ty: pair_ty,
                indices: vec![0],
            },
            Some(span),
        );
        let ok_i1 = self.emit(
            SsaTypeTable::I1,
            Inst::ExtractValue {
                agg: pair,
                agg_ty: pair_ty,
                indices: vec![1],
            },
            Some(span),
        );
        self.emit(
            SsaTypeTable::VOID,
            Inst::Store {
                ptr: cur_slot,
                val: old_val,
                align,
                volatile: false,
                atomic: None,
            },
            Some(span),
        );
        self.terminate(Term::CondBr {
            cond: ok_i1,
            then_bb: done_bb,
            else_bb: loop_bb,
        });
        self.switch_to_block(done_bb);
        let out_slot = if return_new { new_slot } else { cur_slot };
        let res = self.emit(
            rmw_ssa,
            Inst::Load {
                ptr: out_slot,
                ty: rmw_ssa,
                align,
                volatile: false,
                atomic: None,
            },
            Some(span),
        );
        RValue {
            val: res,
            c_ty: val_c_ty,
            ssa_ty: rmw_ssa,
        }
    }

    fn emit_bswap32(&mut self, v: ValueId, span: &SourceSpan) -> ValueId {
        let m1 = self.emit_const_int(SsaTypeTable::I32, 0x00FF_00FF, Some(span));
        let s8 = self.emit_const_int(SsaTypeTable::I32, 8, Some(span));
        let s16 = self.emit_const_int(SsaTypeTable::I32, 16, Some(span));
        let a = self.emit(
            SsaTypeTable::I32,
            Inst::BinOp {
                op: BinOp::LShr,
                lhs: v,
                rhs: s8,
            },
            Some(span),
        );
        let a = self.emit(
            SsaTypeTable::I32,
            Inst::BinOp {
                op: BinOp::And,
                lhs: a,
                rhs: m1,
            },
            Some(span),
        );
        let b = self.emit(
            SsaTypeTable::I32,
            Inst::BinOp {
                op: BinOp::And,
                lhs: v,
                rhs: m1,
            },
            Some(span),
        );
        let b = self.emit(
            SsaTypeTable::I32,
            Inst::BinOp {
                op: BinOp::Shl,
                lhs: b,
                rhs: s8,
            },
            Some(span),
        );
        let sw = self.emit(
            SsaTypeTable::I32,
            Inst::BinOp {
                op: BinOp::Or,
                lhs: a,
                rhs: b,
            },
            Some(span),
        );
        let hi = self.emit(
            SsaTypeTable::I32,
            Inst::BinOp {
                op: BinOp::Shl,
                lhs: sw,
                rhs: s16,
            },
            Some(span),
        );
        let lo = self.emit(
            SsaTypeTable::I32,
            Inst::BinOp {
                op: BinOp::LShr,
                lhs: sw,
                rhs: s16,
            },
            Some(span),
        );
        self.emit(
            SsaTypeTable::I32,
            Inst::BinOp {
                op: BinOp::Or,
                lhs: hi,
                rhs: lo,
            },
            Some(span),
        )
    }

    fn emit_bswap64(&mut self, v: ValueId, span: &SourceSpan) -> ValueId {
        let s32 = self.emit_const_int(SsaTypeTable::I64, 32, Some(span));
        let lo32 = self.emit(
            SsaTypeTable::I32,
            Inst::Trunc {
                val: v,
                to: SsaTypeTable::I32,
            },
            Some(span),
        );
        let hi_sh = self.emit(
            SsaTypeTable::I64,
            Inst::BinOp {
                op: BinOp::LShr,
                lhs: v,
                rhs: s32,
            },
            Some(span),
        );
        let hi32 = self.emit(
            SsaTypeTable::I32,
            Inst::Trunc {
                val: hi_sh,
                to: SsaTypeTable::I32,
            },
            Some(span),
        );
        let r_lo = self.emit_bswap32(lo32, span);
        let r_hi = self.emit_bswap32(hi32, span);
        let z_lo = self.emit(
            SsaTypeTable::I64,
            Inst::ZExt {
                val: r_lo,
                to: SsaTypeTable::I64,
            },
            Some(span),
        );
        let z_hi = self.emit(
            SsaTypeTable::I64,
            Inst::ZExt {
                val: r_hi,
                to: SsaTypeTable::I64,
            },
            Some(span),
        );
        let placed = self.emit(
            SsaTypeTable::I64,
            Inst::BinOp {
                op: BinOp::Shl,
                lhs: z_lo,
                rhs: s32,
            },
            Some(span),
        );
        self.emit(
            SsaTypeTable::I64,
            Inst::BinOp {
                op: BinOp::Or,
                lhs: placed,
                rhs: z_hi,
            },
            Some(span),
        )
    }

    fn emit_popcount(
        &mut self,
        mut x: ValueId,
        ty: SsaTypeId,
        bits: u16,
        span: &SourceSpan,
    ) -> ValueId {
        let (m1, m2, m4) = if bits == 64 {
            (
                0x5555_5555_5555_5555u128,
                0x3333_3333_3333_3333u128,
                0x0F0F_0F0F_0F0F_0F0Fu128,
            )
        } else {
            (0x5555_5555u128, 0x3333_3333u128, 0x0F0F_0F0Fu128)
        };
        let s1 = self.emit_const_int(ty, 1, Some(span));
        let s2 = self.emit_const_int(ty, 2, Some(span));
        let s4 = self.emit_const_int(ty, 4, Some(span));
        let s8 = self.emit_const_int(ty, 8, Some(span));
        let s16 = self.emit_const_int(ty, 16, Some(span));
        let c1 = self.emit_const_int(ty, m1, Some(span));
        let c2 = self.emit_const_int(ty, m2, Some(span));
        let c4 = self.emit_const_int(ty, m4, Some(span));
        let t = self.emit(
            ty,
            Inst::BinOp {
                op: BinOp::LShr,
                lhs: x,
                rhs: s1,
            },
            Some(span),
        );
        let t = self.emit(
            ty,
            Inst::BinOp {
                op: BinOp::And,
                lhs: t,
                rhs: c1,
            },
            Some(span),
        );
        x = self.emit(
            ty,
            Inst::BinOp {
                op: BinOp::Sub,
                lhs: x,
                rhs: t,
            },
            Some(span),
        );
        let a = self.emit(
            ty,
            Inst::BinOp {
                op: BinOp::And,
                lhs: x,
                rhs: c2,
            },
            Some(span),
        );
        let b = self.emit(
            ty,
            Inst::BinOp {
                op: BinOp::LShr,
                lhs: x,
                rhs: s2,
            },
            Some(span),
        );
        let b = self.emit(
            ty,
            Inst::BinOp {
                op: BinOp::And,
                lhs: b,
                rhs: c2,
            },
            Some(span),
        );
        x = self.emit(
            ty,
            Inst::BinOp {
                op: BinOp::Add,
                lhs: a,
                rhs: b,
            },
            Some(span),
        );
        let t = self.emit(
            ty,
            Inst::BinOp {
                op: BinOp::LShr,
                lhs: x,
                rhs: s4,
            },
            Some(span),
        );
        x = self.emit(
            ty,
            Inst::BinOp {
                op: BinOp::Add,
                lhs: x,
                rhs: t,
            },
            Some(span),
        );
        x = self.emit(
            ty,
            Inst::BinOp {
                op: BinOp::And,
                lhs: x,
                rhs: c4,
            },
            Some(span),
        );
        let t = self.emit(
            ty,
            Inst::BinOp {
                op: BinOp::LShr,
                lhs: x,
                rhs: s8,
            },
            Some(span),
        );
        x = self.emit(
            ty,
            Inst::BinOp {
                op: BinOp::Add,
                lhs: x,
                rhs: t,
            },
            Some(span),
        );
        let t = self.emit(
            ty,
            Inst::BinOp {
                op: BinOp::LShr,
                lhs: x,
                rhs: s16,
            },
            Some(span),
        );
        x = self.emit(
            ty,
            Inst::BinOp {
                op: BinOp::Add,
                lhs: x,
                rhs: t,
            },
            Some(span),
        );
        if bits == 64 {
            let s32 = self.emit_const_int(ty, 32, Some(span));
            let t = self.emit(
                ty,
                Inst::BinOp {
                    op: BinOp::LShr,
                    lhs: x,
                    rhs: s32,
                },
                Some(span),
            );
            x = self.emit(
                ty,
                Inst::BinOp {
                    op: BinOp::Add,
                    lhs: x,
                    rhs: t,
                },
                Some(span),
            );
        }
        let mask = self.emit_const_int(ty, 0x7f, Some(span));
        x = self.emit(
            ty,
            Inst::BinOp {
                op: BinOp::And,
                lhs: x,
                rhs: mask,
            },
            Some(span),
        );
        self.cast_int(x, ty, SsaTypeTable::I32, false, Some(span))
    }

    fn emit_clz(&mut self, mut x: ValueId, ty: SsaTypeId, bits: u16, span: &SourceSpan) -> ValueId {
        let mut s = 1u128;
        while s < u128::from(bits) {
            let sv = self.emit_const_int(ty, s, Some(span));
            let sh = self.emit(
                ty,
                Inst::BinOp {
                    op: BinOp::LShr,
                    lhs: x,
                    rhs: sv,
                },
                Some(span),
            );
            x = self.emit(
                ty,
                Inst::BinOp {
                    op: BinOp::Or,
                    lhs: x,
                    rhs: sh,
                },
                Some(span),
            );
            s *= 2;
        }
        let pc = self.emit_popcount(x, ty, bits, span);
        let bw = self.emit_const_int(SsaTypeTable::I32, u128::from(bits), Some(span));
        self.emit(
            SsaTypeTable::I32,
            Inst::BinOp {
                op: BinOp::Sub,
                lhs: bw,
                rhs: pc,
            },
            Some(span),
        )
    }

    fn emit_ctz(&mut self, x: ValueId, ty: SsaTypeId, bits: u16, span: &SourceSpan) -> ValueId {
        let one = self.emit_const_int(ty, 1, Some(span));
        let neg_x = {
            let z = self.emit_const_int(ty, 0, Some(span));
            self.emit(
                ty,
                Inst::BinOp {
                    op: BinOp::Sub,
                    lhs: z,
                    rhs: x,
                },
                Some(span),
            )
        };
        let lsb = self.emit(
            ty,
            Inst::BinOp {
                op: BinOp::And,
                lhs: x,
                rhs: neg_x,
            },
            Some(span),
        );
        let below = self.emit(
            ty,
            Inst::BinOp {
                op: BinOp::Sub,
                lhs: lsb,
                rhs: one,
            },
            Some(span),
        );
        self.emit_popcount(below, ty, bits, span)
    }

    fn eval_ordering(&self, expr: Option<&Expr>) -> AtomicOrdering {
        let code = expr
            .and_then(|e| self.ml.eval_const_expr(e))
            .and_then(|v| v.as_i128())
            .unwrap_or(5);
        match code {
            0 => AtomicOrdering::Relaxed,
            1 | 2 => AtomicOrdering::Acquire,
            3 => AtomicOrdering::Release,
            4 => AtomicOrdering::AcqRel,
            _ => AtomicOrdering::SeqCst,
        }
    }

    fn lookup_global_reg(&self, expr: &Expr) -> Option<(String, CTypeId)> {
        let inner = unwrap_paren(expr);
        let ExprKind::Ident(name) = &inner.kind else {
            return None;
        };
        if let Some(sid) = self.ml.checked.expr_symbol(inner.expr_id) {
            return self.ml.global_reg_vars.get(&sid).cloned();
        }
        self.ml.file_global_regs.get(name).cloned()
    }

    fn is_asm_int_or_ptr(&self, ty: SsaTypeId) -> bool {
        ty == SsaTypeTable::PTR || self.ml.type_cache.is_int(ty)
    }

    fn lower_global_reg_read(&mut self, reg: &str, c_ty: CTypeId, span: &SourceSpan) -> RValue {
        let ssa_ty = self.ml.lower_value_type(c_ty);
        let payload = InlineAsmPayload {
            template: "/* empty */".to_owned(),
            constraints: format!("={{{reg}}}"),
            args: Vec::new(),
            arg_types: Vec::new(),
            arg_elem_types: Vec::new(),
            side_effects: false,
            align_stack: false,
            dialect: AsmDialect::Att,
        };
        let val = self.emit(ssa_ty, Inst::InlineAsm(payload), Some(span));
        RValue { val, c_ty, ssa_ty }
    }

    fn lower_global_reg_write(
        &mut self,
        reg: &str,
        c_ty: CTypeId,
        val: RValue,
        span: &SourceSpan,
    ) -> RValue {
        let ssa_ty = self.ml.lower_value_type(c_ty);
        let cast_val = self.cast_to_ssa(val, c_ty, ssa_ty, Some(span));
        let payload = InlineAsmPayload {
            template: "/* empty */".to_owned(),
            constraints: format!("{{{reg}}}"),
            args: vec![cast_val],
            arg_types: vec![ssa_ty],
            arg_elem_types: vec![None],
            side_effects: true,
            align_stack: false,
            dialect: AsmDialect::Att,
        };
        self.emit(SsaTypeTable::VOID, Inst::InlineAsm(payload), Some(span));
        RValue {
            val: cast_val,
            c_ty,
            ssa_ty,
        }
    }

    fn local_asm_reg(&self, expr: &Expr) -> Option<&str> {
        let inner = unwrap_paren(expr);
        if !matches!(inner.kind, ExprKind::Ident(_)) {
            return None;
        }
        let sid = self.ml.checked.expr_symbol(inner.expr_id)?;
        let sym = self.ml.checked.symbols.get(sid.0 as usize)?;
        if sym.is_file_scope && sym.storage != SymbolStorage::Register {
            return None;
        }
        sym.asm_label
            .as_deref()
            .map(|r| r.trim_start_matches('%'))
            .filter(|r| !r.is_empty())
    }

    fn lower_asm_stmt(&mut self, asm: &AsmStmt) {
        enum TiedRwInput {
            LValue {
                target_llvm: usize,
                lv: LValue,
                span: SourceSpan,
            },
            GlobalReg {
                target_llvm: usize,
                reg: String,
                c_ty: CTypeId,
                span: SourceSpan,
            },
        }

        if asm.template.trim().is_empty()
            && !asm.is_goto
            && asm.outputs.is_empty()
            && asm.inputs.is_empty()
        {
            // Pure compiler barrier like `asm volatile("" ::: "memory")`.
            self.emit(
                SsaTypeTable::VOID,
                Inst::Fence {
                    ordering: AtomicOrdering::AcqRel,
                },
                Some(&asm.span),
            );
            return;
        }
        let raw_template = if asm.template.trim().is_empty() {
            "/* empty */"
        } else {
            asm.template.as_str()
        };

        let num_out = asm.outputs.len();
        let num_in = asm.inputs.len();
        let num_lbl = asm.goto_labels.len();
        let mut gcc_to_llvm: Vec<usize> = vec![0; num_out + num_in + num_lbl];
        let mut name_to_llvm: BTreeMap<String, usize> = BTreeMap::new();

        let mut ret_constraints: Vec<String> = Vec::new();
        let mut out_lvs: Vec<Option<LValue>> = Vec::new();
        let mut out_global_regs: Vec<Option<(String, CTypeId, bool)>> = Vec::new();
        let mut out_tys: Vec<SsaTypeId> = Vec::new();

        // Collect synthesized tied inputs from `+` read-write outputs.
        let mut tied_rw_inputs: Vec<TiedRwInput> = Vec::new();
        let mut out_value_tys: BTreeMap<usize, SsaTypeId> = BTreeMap::new();

        // Pass 1: register-only return outputs get LLVM indices 0..ret_out_count.
        // Bound register variables (local or file-scope global) also stay in Pass 1
        // unless the constraint is pure memory.
        let arch = self.ml.config.target.arch;
        let mut is_indirect_out = vec![false; num_out];
        let mut out_llvm_idx = vec![0usize; num_out];
        for (i, out) in asm.outputs.iter().enumerate() {
            let trimmed = out.constraint.trim();
            let bound_reg = self.local_asm_reg(&out.expr).map(str::to_owned);
            let route_indirect = output_allows_mem_constraint(trimmed)
                && (bound_reg.is_none() || is_pure_mem_constraint(trimmed));
            if route_indirect {
                is_indirect_out[i] = true;
            } else {
                let llvm_idx = ret_constraints.len();
                out_llvm_idx[i] = llvm_idx;
                gcc_to_llvm[i] = llvm_idx;
                if let Some(n) = &out.name {
                    name_to_llvm.insert(n.clone(), llvm_idx);
                }
                let is_rw = trimmed.starts_with('+');
                let rewritten = if let Some(rest) = trimmed.strip_prefix('+') {
                    format!("={rest}")
                } else if trimmed.starts_with('=') {
                    trimmed.to_owned()
                } else {
                    format!("={trimmed}")
                };
                let bound = apply_local_asm_reg(&rewritten, bound_reg.as_deref());
                let translated = translate_asm_constraint(&bound, arch);
                let global_reg = self.lookup_global_reg(&out.expr);
                let already_bound = global_reg
                    .as_ref()
                    .is_some_and(|(reg, _)| translated.contains(&format!("{{{reg}}}")));
                ret_constraints.push(translated);
                let lv = self.try_lower_lvalue(&out.expr);
                let c_ty = self.ml.checked.expr_type(out.expr.expr_id);
                let ty = self.ml.lower_value_type(c_ty);
                out_tys.push(ty);
                out_value_tys.insert(llvm_idx, ty);
                if is_rw {
                    if let Some(lv_ref) = lv.clone() {
                        tied_rw_inputs.push(TiedRwInput::LValue {
                            target_llvm: llvm_idx,
                            lv: lv_ref,
                            span: out.span.clone(),
                        });
                    } else if let Some((reg, g_c_ty)) = global_reg.clone() {
                        tied_rw_inputs.push(TiedRwInput::GlobalReg {
                            target_llvm: llvm_idx,
                            reg,
                            c_ty: g_c_ty,
                            span: out.span.clone(),
                        });
                    }
                }
                out_lvs.push(lv);
                out_global_regs.push(global_reg.map(|(reg, g_c_ty)| (reg, g_c_ty, already_bound)));
            }
        }

        let ret_out_count = ret_constraints.len();
        let mut arg_constraints: Vec<String> = Vec::new();
        let mut args: Vec<ValueId> = Vec::new();
        let mut arg_types: Vec<SsaTypeId> = Vec::new();
        let mut arg_elem_types: Vec<Option<SsaTypeId>> = Vec::new();

        // Pass 2: indirect memory and mixed register+memory outputs become leading pointer args (`=*...`).
        for (i, out) in asm.outputs.iter().enumerate() {
            if !is_indirect_out[i] {
                continue;
            }
            let trimmed = out.constraint.trim();
            let is_rw = trimmed.starts_with('+');
            let is_pure_mem = is_pure_mem_constraint(trimmed);
            let llvm_idx = ret_out_count + args.len();
            out_llvm_idx[i] = llvm_idx;
            gcc_to_llvm[i] = llvm_idx;
            if let Some(n) = &out.name {
                name_to_llvm.insert(n.clone(), llvm_idx);
            }
            let (ptr, elem_c_ty, lv_opt) = if let Some(lv) = self.try_lower_lvalue(&out.expr) {
                (lv.ptr, lv.c_ty, Some(lv))
            } else {
                let c_ty = self.ml.checked.expr_type(out.expr.expr_id);
                let ssa_ty = self.ml.lower_value_type(c_ty);
                (
                    self.emit_entry_alloca(ssa_ty, self.ml.c_alignof(c_ty)),
                    c_ty,
                    None,
                )
            };
            let elem_ssa_ty = self.ml.lower_value_type(elem_c_ty);
            let elem_opt = self
                .ml
                .type_cache
                .is_sized(elem_ssa_ty)
                .then_some(elem_ssa_ty);
            out_value_tys.insert(llvm_idx, elem_ssa_ty);
            let rewritten = if let Some(rest) = trimmed.strip_prefix('+') {
                format!("={rest}")
            } else if trimmed.starts_with('=') {
                trimmed.to_owned()
            } else {
                format!("={trimmed}")
            };
            let bound = if is_pure_mem {
                rewritten
            } else {
                apply_local_asm_reg(&rewritten, self.local_asm_reg(&out.expr))
            };
            let translated = translate_asm_constraint(&bound, arch);
            let llvm_constraint = if let Some(rest) = translated.strip_prefix('=') {
                if rest.starts_with('*') {
                    translated
                } else {
                    format!("=*{rest}")
                }
            } else {
                format!("=*{translated}")
            };
            arg_constraints.push(llvm_constraint);
            args.push(ptr);
            arg_types.push(SsaTypeTable::PTR);
            arg_elem_types.push(elem_opt);
            if is_rw && !is_pure_mem {
                if let Some(lv_ref) = lv_opt {
                    tied_rw_inputs.push(TiedRwInput::LValue {
                        target_llvm: llvm_idx,
                        lv: lv_ref,
                        span: out.span.clone(),
                    });
                }
            }
        }

        // Pre-scan explicit tied inputs so all tied operands (Pass 3 & Pass 4) and the
        // return slot share the widest integer/pointer type.
        for inp in &asm.inputs {
            let trimmed = inp.constraint.trim();
            if is_pure_mem_constraint(trimmed) {
                continue;
            }
            if let Some(tied) = parse_tied_constraint_ref(trimmed) {
                let target_llvm = match tied {
                    TiedRef::Index(gi) => out_llvm_idx.get(gi).copied().unwrap_or(gi),
                    TiedRef::Name(ref n) => match name_to_llvm.get(n).copied() {
                        Some(idx) => idx,
                        None => continue,
                    },
                };
                if target_llvm < ret_out_count {
                    let inp_ssa_ty = self
                        .ml
                        .lower_value_type(self.ml.checked.expr_type(inp.expr.expr_id));
                    let cur_out_ty = out_tys[target_llvm];
                    if self.is_asm_int_or_ptr(inp_ssa_ty) && self.is_asm_int_or_ptr(cur_out_ty) {
                        let inp_sz = self
                            .ml
                            .type_cache
                            .size_of(&self.ml.config.target, inp_ssa_ty);
                        let out_sz = self
                            .ml
                            .type_cache
                            .size_of(&self.ml.config.target, cur_out_ty);
                        if inp_sz.is_some() && out_sz.is_some() && inp_sz > out_sz {
                            out_tys[target_llvm] = inp_ssa_ty;
                            out_value_tys.insert(target_llvm, inp_ssa_ty);
                        }
                    }
                }
            }
        }

        // Pass 3: explicit inputs.
        for (i, inp) in asm.inputs.iter().enumerate() {
            let g_idx = num_out + i;
            let llvm_idx = ret_out_count + args.len();
            gcc_to_llvm[g_idx] = llvm_idx;
            if let Some(n) = &inp.name {
                name_to_llvm.insert(n.clone(), llvm_idx);
            }
            let trimmed = inp.constraint.trim();
            if is_pure_mem_constraint(trimmed) {
                let (ptr, elem_c_ty) = if let Some(lv) = self.try_lower_lvalue(&inp.expr) {
                    (lv.ptr, lv.c_ty)
                } else {
                    let rv = self.lower_expr_rvalue(&inp.expr);
                    let slot = self.emit_entry_alloca(rv.ssa_ty, self.ml.c_alignof(rv.c_ty));
                    self.emit(
                        SsaTypeTable::VOID,
                        Inst::Store {
                            ptr: slot,
                            val: rv.val,
                            align: self.ml.c_alignof(rv.c_ty),
                            volatile: false,
                            atomic: None,
                        },
                        Some(&inp.span),
                    );
                    (slot, rv.c_ty)
                };
                let elem_ssa_ty = self.ml.lower_value_type(elem_c_ty);
                let elem_opt = self
                    .ml
                    .type_cache
                    .is_sized(elem_ssa_ty)
                    .then_some(elem_ssa_ty);
                arg_constraints.push("*m".to_owned());
                args.push(ptr);
                arg_types.push(SsaTypeTable::PTR);
                arg_elem_types.push(elem_opt);
            } else if let Some(tied) = parse_tied_constraint_ref(trimmed) {
                let target_llvm = match tied {
                    TiedRef::Index(gi) => out_llvm_idx
                        .get(gi)
                        .copied()
                        .or_else(|| gcc_to_llvm.get(gi).copied())
                        .unwrap_or(gi),
                    TiedRef::Name(ref n) => name_to_llvm.get(n).copied().unwrap_or(0),
                };
                let rv = self.lower_expr_rvalue(&inp.expr);
                let (val, val_ty) = if let Some(&target_ty) = out_value_tys.get(&target_llvm) {
                    let cast_val = self.cast_to_ssa(
                        rv,
                        self.ml.checked.expr_type(inp.expr.expr_id),
                        target_ty,
                        Some(&inp.span),
                    );
                    (cast_val, target_ty)
                } else {
                    (rv.val, rv.ssa_ty)
                };
                arg_constraints.push(target_llvm.to_string());
                args.push(val);
                arg_types.push(val_ty);
                arg_elem_types.push(None);
            } else {
                let rv = self.lower_expr_rvalue(&inp.expr);
                let bound = apply_local_asm_reg(trimmed, self.local_asm_reg(&inp.expr));
                arg_constraints.push(translate_asm_constraint(&bound, arch));
                args.push(rv.val);
                arg_types.push(rv.ssa_ty);
                arg_elem_types.push(None);
            }
        }

        // Pass 4: synthesized tied inputs for `+r` read-write outputs (appended after explicit inputs
        // so explicit GCC operand indices never shift).
        for tied in tied_rw_inputs {
            let (target_llvm, rv, span) = match tied {
                TiedRwInput::LValue {
                    target_llvm,
                    lv,
                    span,
                } => {
                    let rv = self.load_from_lvalue(&lv, &span);
                    (target_llvm, rv, span)
                }
                TiedRwInput::GlobalReg {
                    target_llvm,
                    reg,
                    c_ty,
                    span,
                } => {
                    let rv = self.lower_global_reg_read(&reg, c_ty, &span);
                    (target_llvm, rv, span)
                }
            };
            let (val, val_ty) = if target_llvm < ret_out_count
                && let Some(&target_ty) = out_value_tys.get(&target_llvm)
                && rv.ssa_ty != target_ty
            {
                let cast_val = self.cast_to_ssa(rv, rv.c_ty, target_ty, Some(&span));
                (cast_val, target_ty)
            } else {
                (rv.val, rv.ssa_ty)
            };
            arg_constraints.push(target_llvm.to_string());
            args.push(val);
            arg_types.push(val_ty);
            arg_elem_types.push(None);
        }

        // Pass 5: `asm goto` labels get indices right after outputs and all args.
        for (i, lbl) in asm.goto_labels.iter().enumerate() {
            let g_idx = num_out + num_in + i;
            let llvm_idx = ret_out_count + args.len() + i;
            gcc_to_llvm[g_idx] = llvm_idx;
            name_to_llvm.insert(lbl.clone(), llvm_idx);
        }

        let mut constraints: Vec<String> = ret_constraints;
        constraints.extend(arg_constraints);
        if asm.is_goto {
            for _ in &asm.goto_labels {
                constraints.push("!i".to_owned());
            }
        }
        for clob in &asm.clobbers {
            constraints.push(format!("~{{{clob}}}"));
        }

        let is_basic_asm = asm.outputs.is_empty()
            && asm.inputs.is_empty()
            && asm.clobbers.is_empty()
            && !asm.is_goto
            && asm.goto_labels.is_empty();
        let template = if is_basic_asm {
            raw_template.replace('$', "$$")
        } else {
            translate_gcc_asm_template(raw_template, &gcc_to_llvm, &name_to_llvm)
        };

        let payload = InlineAsmPayload {
            template,
            constraints: constraints.join(","),
            args,
            arg_types,
            arg_elem_types,
            side_effects: asm.is_volatile || asm.outputs.is_empty() || asm.is_goto,
            align_stack: false,
            dialect: AsmDialect::Att,
        };

        let ret_ty = match out_tys.len() {
            0 => SsaTypeTable::VOID,
            1 => out_tys[0],
            _ => self.ml.intern_type(SsaType::Struct {
                name: None,
                fields: out_tys.clone(),
                packed: false,
            }),
        };

        if asm.is_goto {
            let indirect: Vec<BlockIdAlias> = asm
                .goto_labels
                .iter()
                .map(|lbl| self.resolve_label_with_depth(lbl).0)
                .collect();
            let normal = self.new_block("asm.normal");
            self.ensure_open_block();
            let call_bb = self.cur_bb;
            let result = self
                .fb
                .alloc_value(ret_ty, ValueKind::CallBrResult { block: call_bb });
            self.terminate(Term::CallBr {
                asm: payload,
                ret_ty,
                result,
                normal,
                indirect,
            });
            self.switch_to_block(normal);
            self.store_asm_outputs(
                result,
                ret_ty,
                &out_lvs,
                &out_global_regs,
                &out_tys,
                &asm.span,
            );
            return;
        }

        let res = self.emit(ret_ty, Inst::InlineAsm(payload), Some(&asm.span));
        self.store_asm_outputs(res, ret_ty, &out_lvs, &out_global_regs, &out_tys, &asm.span);
    }

    fn convert_asm_output_val(
        &mut self,
        val: ValueId,
        src_ty: SsaTypeId,
        dst_ty: SsaTypeId,
        span: &SourceSpan,
    ) -> ValueId {
        if src_ty == dst_ty {
            return val;
        }
        if src_ty == SsaTypeTable::PTR && self.ml.type_cache.is_int(dst_ty) {
            let as_int = self.emit(
                self.ml.ptr_int_ty,
                Inst::PtrToInt {
                    val,
                    to: self.ml.ptr_int_ty,
                },
                Some(span),
            );
            return if dst_ty != self.ml.ptr_int_ty {
                self.cast_int(as_int, self.ml.ptr_int_ty, dst_ty, false, Some(span))
            } else {
                as_int
            };
        }
        if self.ml.type_cache.is_int(src_ty) && self.ml.type_cache.is_int(dst_ty) {
            return self.cast_int(val, src_ty, dst_ty, false, Some(span));
        }
        if self.ml.type_cache.is_int(src_ty) && dst_ty == SsaTypeTable::PTR {
            let as_ptr_int = if src_ty != self.ml.ptr_int_ty {
                self.cast_int(val, src_ty, self.ml.ptr_int_ty, false, Some(span))
            } else {
                val
            };
            return self.emit(
                SsaTypeTable::PTR,
                Inst::IntToPtr {
                    val: as_ptr_int,
                    to: SsaTypeTable::PTR,
                },
                Some(span),
            );
        }
        val
    }

    fn store_asm_outputs(
        &mut self,
        res: ValueId,
        ret_ty: SsaTypeId,
        out_lvs: &[Option<LValue>],
        out_global_regs: &[Option<(String, CTypeId, bool)>],
        out_tys: &[SsaTypeId],
        span: &SourceSpan,
    ) {
        if out_lvs.len() == 1 {
            if let Some(lv) = &out_lvs[0] {
                let dst_ssa_ty = self.ml.lower_value_type(lv.c_ty);
                let store_val = self.convert_asm_output_val(res, out_tys[0], dst_ssa_ty, span);
                self.emit(
                    SsaTypeTable::VOID,
                    Inst::Store {
                        ptr: lv.ptr,
                        val: store_val,
                        align: lv.align,
                        volatile: lv.is_volatile,
                        atomic: None,
                    },
                    Some(span),
                );
            } else if let Some((reg, g_c_ty, false)) = &out_global_regs[0] {
                let dst_ssa_ty = self.ml.lower_value_type(*g_c_ty);
                let store_val = self.convert_asm_output_val(res, out_tys[0], dst_ssa_ty, span);
                self.lower_global_reg_write(
                    reg,
                    *g_c_ty,
                    RValue {
                        val: store_val,
                        c_ty: *g_c_ty,
                        ssa_ty: dst_ssa_ty,
                    },
                    span,
                );
            }
        } else if out_lvs.len() > 1 {
            for (i, lv_opt) in out_lvs.iter().enumerate() {
                if let Some(lv) = lv_opt {
                    let ev = self.emit(
                        out_tys[i],
                        Inst::ExtractValue {
                            agg: res,
                            agg_ty: ret_ty,
                            indices: vec![i as u32],
                        },
                        Some(span),
                    );
                    let dst_ssa_ty = self.ml.lower_value_type(lv.c_ty);
                    let store_val = self.convert_asm_output_val(ev, out_tys[i], dst_ssa_ty, span);
                    self.emit(
                        SsaTypeTable::VOID,
                        Inst::Store {
                            ptr: lv.ptr,
                            val: store_val,
                            align: lv.align,
                            volatile: lv.is_volatile,
                            atomic: None,
                        },
                        Some(span),
                    );
                } else if let Some((reg, g_c_ty, false)) = &out_global_regs[i] {
                    let ev = self.emit(
                        out_tys[i],
                        Inst::ExtractValue {
                            agg: res,
                            agg_ty: ret_ty,
                            indices: vec![i as u32],
                        },
                        Some(span),
                    );
                    let dst_ssa_ty = self.ml.lower_value_type(*g_c_ty);
                    let store_val = self.convert_asm_output_val(ev, out_tys[i], dst_ssa_ty, span);
                    self.lower_global_reg_write(
                        reg,
                        *g_c_ty,
                        RValue {
                            val: store_val,
                            c_ty: *g_c_ty,
                            ssa_ty: dst_ssa_ty,
                        },
                        span,
                    );
                }
            }
        }
    }

    fn make_complex(
        &mut self,
        comp_ssa: SsaTypeId,
        re: ValueId,
        im: ValueId,
        span: &SourceSpan,
    ) -> ValueId {
        let elem_ssa = match self.ml.type_cache.get(comp_ssa) {
            Some(SsaType::Struct { fields, .. }) => fields[0],
            _ => SsaTypeTable::F64,
        };
        let elem_align = self
            .ml
            .type_cache
            .align_of(&self.ml.config.target, elem_ssa)
            .unwrap_or(8) as u32;
        let slot = self.emit_entry_alloca(comp_ssa, elem_align);
        let zero_idx = self.emit_const_int(SsaTypeTable::I64, 0, Some(span));
        let re_ptr = self.emit(
            SsaTypeTable::PTR,
            Inst::Gep {
                base: slot,
                base_ty: comp_ssa,
                indices: vec![GepIndex::Elem(zero_idx), GepIndex::Field(0)],
            },
            Some(span),
        );
        self.emit(
            SsaTypeTable::VOID,
            Inst::Store {
                ptr: re_ptr,
                val: re,
                align: elem_align,
                volatile: false,
                atomic: None,
            },
            Some(span),
        );
        let im_ptr = self.emit(
            SsaTypeTable::PTR,
            Inst::Gep {
                base: slot,
                base_ty: comp_ssa,
                indices: vec![GepIndex::Elem(zero_idx), GepIndex::Field(1)],
            },
            Some(span),
        );
        self.emit(
            SsaTypeTable::VOID,
            Inst::Store {
                ptr: im_ptr,
                val: im,
                align: elem_align,
                volatile: false,
                atomic: None,
            },
            Some(span),
        );
        self.emit(
            comp_ssa,
            Inst::Load {
                ptr: slot,
                ty: comp_ssa,
                align: elem_align,
                volatile: false,
                atomic: None,
            },
            Some(span),
        )
    }

    fn extract_complex(
        &mut self,
        val: ValueId,
        comp_ssa: SsaTypeId,
        span: &SourceSpan,
    ) -> (ValueId, ValueId, SsaTypeId) {
        let elem_ssa = match self.ml.type_cache.get(comp_ssa) {
            Some(SsaType::Struct { fields, .. }) => fields[0],
            _ => SsaTypeTable::F64,
        };
        let re = self.emit(
            elem_ssa,
            Inst::ExtractValue {
                agg: val,
                agg_ty: comp_ssa,
                indices: vec![0],
            },
            Some(span),
        );
        let im = self.emit(
            elem_ssa,
            Inst::ExtractValue {
                agg: val,
                agg_ty: comp_ssa,
                indices: vec![1],
            },
            Some(span),
        );
        (re, im, elem_ssa)
    }

    fn ensure_ptr(&mut self, rv: RValue, span: &SourceSpan) -> ValueId {
        if rv.ssa_ty == SsaTypeTable::PTR {
            rv.val
        } else if self.ml.type_cache.is_int(rv.ssa_ty) {
            self.emit(
                SsaTypeTable::PTR,
                Inst::IntToPtr {
                    val: rv.val,
                    to: SsaTypeTable::PTR,
                },
                Some(span),
            )
        } else {
            self.emit(SsaTypeTable::PTR, Inst::ConstNull, Some(span))
        }
    }

    fn lower_cond_i1(&mut self, expr: &Expr) -> ValueId {
        let rv = self.lower_expr_rvalue(expr);
        self.value_to_i1(rv, &expr.span)
    }

    fn value_to_i1(&mut self, rv: RValue, span: &SourceSpan) -> ValueId {
        if rv.ssa_ty == SsaTypeTable::I1 {
            rv.val
        } else if self.ml.type_cache.is_int(rv.ssa_ty) {
            let z = self.emit_const_int(rv.ssa_ty, 0, Some(span));
            self.emit(
                SsaTypeTable::I1,
                Inst::ICmp {
                    pred: ICmpPred::Ne,
                    lhs: rv.val,
                    rhs: z,
                },
                Some(span),
            )
        } else if self.ml.type_cache.is_float(rv.ssa_ty) {
            let z = self.emit(
                rv.ssa_ty,
                Inst::ConstFloat {
                    ty: rv.ssa_ty,
                    bits: 0,
                },
                Some(span),
            );
            self.emit(
                SsaTypeTable::I1,
                Inst::FCmp {
                    pred: FCmpPred::Une,
                    lhs: rv.val,
                    rhs: z,
                },
                Some(span),
            )
        } else if rv.ssa_ty == SsaTypeTable::PTR {
            let z = self.emit(SsaTypeTable::PTR, Inst::ConstNull, Some(span));
            self.emit(
                SsaTypeTable::I1,
                Inst::ICmp {
                    pred: ICmpPred::Ne,
                    lhs: rv.val,
                    rhs: z,
                },
                Some(span),
            )
        } else if self.ml.c_is_complex(rv.c_ty) {
            let (re, im, et) = self.extract_complex(rv.val, rv.ssa_ty, span);
            let z = self.emit(et, Inst::ConstFloat { ty: et, bits: 0 }, Some(span));
            let rnz = self.emit(
                SsaTypeTable::I1,
                Inst::FCmp {
                    pred: FCmpPred::Une,
                    lhs: re,
                    rhs: z,
                },
                Some(span),
            );
            let inz = self.emit(
                SsaTypeTable::I1,
                Inst::FCmp {
                    pred: FCmpPred::Une,
                    lhs: im,
                    rhs: z,
                },
                Some(span),
            );
            self.emit(
                SsaTypeTable::I1,
                Inst::BinOp {
                    op: BinOp::Or,
                    lhs: rnz,
                    rhs: inz,
                },
                Some(span),
            )
        } else {
            self.emit_const_int(SsaTypeTable::I1, 1, Some(span))
        }
    }

    fn cast_value(&mut self, rv: RValue, dst_c_ty: CTypeId, span: &SourceSpan) -> RValue {
        let dst_ssa = self.ml.lower_value_type(dst_c_ty);
        let val = self.cast_to_ssa(rv, dst_c_ty, dst_ssa, Some(span));
        RValue {
            val,
            c_ty: dst_c_ty,
            ssa_ty: dst_ssa,
        }
    }

    fn cast_to_ssa(
        &mut self,
        rv: RValue,
        dst_c_ty: CTypeId,
        dst_ssa: SsaTypeId,
        span: Option<&SourceSpan>,
    ) -> ValueId {
        let dummy_span = SourceSpan {
            file: String::new(),
            start: 0,
            end: 0,
        };
        let sp = span.unwrap_or(&dummy_span);

        // _Bool normalization (non-zero -> 1, zero -> 0).
        // Must run BEFORE both the same-SSA-type fast path (P0 #3: char/u8 -> _Bool)
        // and the complex-to-real extraction (P0 #5: _Complex -> _Bool must check im too).
        if matches!(self.ml.checked.types.get(dst_c_ty).kind, CTypeKind::Bool)
            && dst_ssa == SsaTypeTable::I8
            && !matches!(self.ml.checked.types.get(rv.c_ty).kind, CTypeKind::Bool)
        {
            let b = self.value_to_i1(rv, sp);
            return self.emit(
                SsaTypeTable::I8,
                Inst::ZExt {
                    val: b,
                    to: SsaTypeTable::I8,
                },
                Some(sp),
            );
        }

        if rv.ssa_ty == dst_ssa {
            return rv.val;
        }

        // Complex <-> real / int / complex conversions.
        if self.ml.c_is_complex(dst_c_ty)
            && matches!(self.ml.type_cache.get(dst_ssa), Some(SsaType::Struct { fields, .. }) if fields.len() == 2)
        {
            let elem_c = self.ml.complex_elem_c_ty(dst_c_ty);
            let elem_ssa = self.ml.lower_value_type(elem_c);
            if self.ml.c_is_complex(rv.c_ty) {
                let (re, im, src_et) = self.extract_complex(rv.val, rv.ssa_ty, sp);
                let cre = self.cast_float_or_int(re, src_et, elem_ssa, false, true, sp);
                let cim = self.cast_float_or_int(im, src_et, elem_ssa, false, true, sp);
                return self.make_complex(dst_ssa, cre, cim, sp);
            }
            let re = self.cast_float_or_int(
                rv.val,
                rv.ssa_ty,
                elem_ssa,
                self.ml.c_is_signed(rv.c_ty),
                true,
                sp,
            );
            let zero = self.emit(
                elem_ssa,
                Inst::ConstFloat {
                    ty: elem_ssa,
                    bits: 0,
                },
                Some(sp),
            );
            return self.make_complex(dst_ssa, re, zero, sp);
        }
        if self.ml.c_is_complex(rv.c_ty) {
            let (re, _, src_et) = self.extract_complex(rv.val, rv.ssa_ty, sp);
            return self.cast_float_or_int(
                re,
                src_et,
                dst_ssa,
                self.ml.c_is_signed(rv.c_ty),
                self.ml.c_is_signed(dst_c_ty),
                sp,
            );
        }

        let src_is_int = self.ml.type_cache.is_int(rv.ssa_ty);
        let dst_is_int = self.ml.type_cache.is_int(dst_ssa);
        let src_is_float = self.ml.type_cache.is_float(rv.ssa_ty);
        let dst_is_float = self.ml.type_cache.is_float(dst_ssa);
        let src_is_ptr = rv.ssa_ty == SsaTypeTable::PTR;
        let dst_is_ptr = dst_ssa == SsaTypeTable::PTR;

        if src_is_int && dst_is_int {
            return self.cast_int(
                rv.val,
                rv.ssa_ty,
                dst_ssa,
                self.ml.c_is_signed(rv.c_ty),
                span,
            );
        }
        if src_is_float && dst_is_float {
            let src_w = self.ml.type_cache.float_bits(rv.ssa_ty).unwrap_or(64);
            let dst_w = self.ml.type_cache.float_bits(dst_ssa).unwrap_or(64);
            if src_w == dst_w {
                return rv.val;
            }
            let op = if dst_w > src_w {
                FpCastOp::FpExt
            } else {
                FpCastOp::FpTrunc
            };
            return self.emit(
                dst_ssa,
                Inst::FpCast {
                    op,
                    val: rv.val,
                    to: dst_ssa,
                },
                span,
            );
        }
        if src_is_int && dst_is_float {
            let op = if self.ml.c_is_signed(rv.c_ty) {
                FpCastOp::SIToFp
            } else {
                FpCastOp::UIToFp
            };
            return self.emit(
                dst_ssa,
                Inst::FpCast {
                    op,
                    val: rv.val,
                    to: dst_ssa,
                },
                span,
            );
        }
        if src_is_float && dst_is_int {
            let op = if self.ml.c_is_signed(dst_c_ty) {
                FpCastOp::FpToSI
            } else {
                FpCastOp::FpToUI
            };
            return self.emit(
                dst_ssa,
                Inst::FpCast {
                    op,
                    val: rv.val,
                    to: dst_ssa,
                },
                span,
            );
        }
        if src_is_ptr && dst_is_int {
            return self.emit(
                dst_ssa,
                Inst::PtrToInt {
                    val: rv.val,
                    to: dst_ssa,
                },
                span,
            );
        }
        if src_is_int && dst_is_ptr {
            return self.emit(
                dst_ssa,
                Inst::IntToPtr {
                    val: rv.val,
                    to: dst_ssa,
                },
                span,
            );
        }
        if dst_is_ptr && src_is_float {
            let iv = self.emit(
                self.ml.ptr_int_ty,
                Inst::FpCast {
                    op: FpCastOp::FpToUI,
                    val: rv.val,
                    to: self.ml.ptr_int_ty,
                },
                span,
            );
            return self.emit(
                dst_ssa,
                Inst::IntToPtr {
                    val: iv,
                    to: dst_ssa,
                },
                span,
            );
        }

        // Aggregate size-mismatched fallback: store to entry alloca and reload as `dst_ssa`
        // (or zero if void).
        if dst_ssa == SsaTypeTable::VOID {
            return self.emit_const_int(SsaTypeTable::I8, 0, span);
        }
        let s_sz = self
            .ml
            .type_cache
            .size_of(&self.ml.config.target, rv.ssa_ty)
            .unwrap_or(0);
        let d_sz = self
            .ml
            .type_cache
            .size_of(&self.ml.config.target, dst_ssa)
            .unwrap_or(0);
        if s_sz > 0 && d_sz > 0 {
            let slot = self.emit_entry_alloca(if d_sz >= s_sz { dst_ssa } else { rv.ssa_ty }, 8);
            self.emit(
                SsaTypeTable::VOID,
                Inst::Store {
                    ptr: slot,
                    val: rv.val,
                    align: 1,
                    volatile: false,
                    atomic: None,
                },
                span,
            );
            return self.emit(
                dst_ssa,
                Inst::Load {
                    ptr: slot,
                    ty: dst_ssa,
                    align: 1,
                    volatile: false,
                    atomic: None,
                },
                span,
            );
        }
        self.emit_zero_val(dst_ssa, span)
    }

    fn cast_float_or_int(
        &mut self,
        val: ValueId,
        src_ssa: SsaTypeId,
        dst_ssa: SsaTypeId,
        src_signed: bool,
        dst_signed: bool,
        span: &SourceSpan,
    ) -> ValueId {
        if src_ssa == dst_ssa {
            return val;
        }
        let src_f = self.ml.type_cache.is_float(src_ssa);
        let dst_f = self.ml.type_cache.is_float(dst_ssa);
        if src_f && dst_f {
            let src_w = self.ml.type_cache.float_bits(src_ssa).unwrap_or(64);
            let dst_w = self.ml.type_cache.float_bits(dst_ssa).unwrap_or(64);
            if src_w == dst_w {
                return val;
            }
            let op = if dst_w > src_w {
                FpCastOp::FpExt
            } else {
                FpCastOp::FpTrunc
            };
            self.emit(
                dst_ssa,
                Inst::FpCast {
                    op,
                    val,
                    to: dst_ssa,
                },
                Some(span),
            )
        } else if !src_f && dst_f {
            let op = if src_signed {
                FpCastOp::SIToFp
            } else {
                FpCastOp::UIToFp
            };
            self.emit(
                dst_ssa,
                Inst::FpCast {
                    op,
                    val,
                    to: dst_ssa,
                },
                Some(span),
            )
        } else if src_f && !dst_f {
            let op = if dst_signed {
                FpCastOp::FpToSI
            } else {
                FpCastOp::FpToUI
            };
            self.emit(
                dst_ssa,
                Inst::FpCast {
                    op,
                    val,
                    to: dst_ssa,
                },
                Some(span),
            )
        } else {
            self.cast_int(val, src_ssa, dst_ssa, src_signed, Some(span))
        }
    }

    fn cast_int(
        &mut self,
        val: ValueId,
        src_ssa: SsaTypeId,
        dst_ssa: SsaTypeId,
        src_signed: bool,
        span: Option<&SourceSpan>,
    ) -> ValueId {
        if src_ssa == dst_ssa {
            return val;
        }
        let Some(src_bits) = self.ml.type_cache.int_bits(src_ssa) else {
            if src_ssa == SsaTypeTable::PTR && self.ml.type_cache.is_int(dst_ssa) {
                return self.emit(dst_ssa, Inst::PtrToInt { val, to: dst_ssa }, span);
            }
            return self.emit_zero_val(dst_ssa, span);
        };
        let Some(dst_bits) = self.ml.type_cache.int_bits(dst_ssa) else {
            if dst_ssa == SsaTypeTable::PTR {
                return self.emit(dst_ssa, Inst::IntToPtr { val, to: dst_ssa }, span);
            }
            return self.emit_zero_val(dst_ssa, span);
        };
        if dst_bits < src_bits {
            self.emit(dst_ssa, Inst::Trunc { val, to: dst_ssa }, span)
        } else if src_signed {
            self.emit(dst_ssa, Inst::SExt { val, to: dst_ssa }, span)
        } else {
            self.emit(dst_ssa, Inst::ZExt { val, to: dst_ssa }, span)
        }
    }
}

fn unwrap_paren(mut e: &Expr) -> &Expr {
    while let ExprKind::Paren(inner) = &e.kind {
        e = inner;
    }
    e
}

fn mask_to_bits(bits: u16, value: u128) -> u128 {
    if bits >= 128 {
        value
    } else if bits == 0 {
        0
    } else {
        value & ((1u128 << bits) - 1)
    }
}

fn bf_wide_bits(storage_unit_bytes: u64) -> u16 {
    if storage_unit_bytes <= 1 {
        8
    } else if storage_unit_bytes <= 2 {
        16
    } else if storage_unit_bytes <= 4 {
        32
    } else if storage_unit_bytes <= 8 {
        64
    } else {
        128
    }
}

fn clamp_load_ordering(ord: AtomicOrdering) -> AtomicOrdering {
    match ord {
        AtomicOrdering::Release => AtomicOrdering::Acquire,
        AtomicOrdering::AcqRel => AtomicOrdering::Acquire,
        other => other,
    }
}

fn clamp_store_ordering(ord: AtomicOrdering) -> AtomicOrdering {
    match ord {
        AtomicOrdering::Acquire => AtomicOrdering::Release,
        AtomicOrdering::AcqRel => AtomicOrdering::Release,
        other => other,
    }
}

fn clamp_fence_ordering(ord: AtomicOrdering) -> AtomicOrdering {
    match ord {
        AtomicOrdering::Relaxed => AtomicOrdering::Acquire,
        other => other,
    }
}

fn clamp_cmpxchg_failure(succ: AtomicOrdering, fail: AtomicOrdering) -> AtomicOrdering {
    let base = match fail {
        AtomicOrdering::Release | AtomicOrdering::AcqRel => AtomicOrdering::Acquire,
        other => other,
    };
    match (succ, base) {
        (
            AtomicOrdering::Relaxed | AtomicOrdering::Release,
            AtomicOrdering::Acquire | AtomicOrdering::SeqCst,
        ) => AtomicOrdering::Relaxed,
        (AtomicOrdering::Acquire | AtomicOrdering::AcqRel, AtomicOrdering::SeqCst) => {
            AtomicOrdering::Acquire
        }
        _ => base,
    }
}

fn is_imaginary_raw(raw: &str) -> bool {
    let lower = raw.to_ascii_lowercase();
    lower.ends_with(['i', 'j'])
        || lower.ends_with("if")
        || lower.ends_with("il")
        || lower.ends_with("jf")
        || lower.ends_with("jl")
}

fn concat_string_lits(parts: &[StringLit]) -> (Vec<u8>, StringPrefix) {
    let mut bytes = Vec::new();
    let mut prefix = StringPrefix::None;
    for p in parts {
        if prefix == StringPrefix::None && p.prefix != StringPrefix::None {
            prefix = p.prefix;
        }
        bytes.extend_from_slice(&p.bytes);
    }
    (bytes, prefix)
}

fn encode_c_string_bytes(
    bytes: &[u8],
    prefix: StringPrefix,
    types: &CTypeArena,
    big_endian: bool,
) -> Vec<u8> {
    let push_u16 = |out: &mut Vec<u8>, v: u16| {
        if big_endian {
            out.extend_from_slice(&v.to_be_bytes());
        } else {
            out.extend_from_slice(&v.to_le_bytes());
        }
    };
    let push_u32 = |out: &mut Vec<u8>, v: u32| {
        if big_endian {
            out.extend_from_slice(&v.to_be_bytes());
        } else {
            out.extend_from_slice(&v.to_le_bytes());
        }
    };
    match prefix {
        StringPrefix::None | StringPrefix::U8 => {
            let mut out = bytes.to_vec();
            out.push(0);
            out
        }
        StringPrefix::U16 => {
            let mut out = Vec::with_capacity((bytes.len() + 1) * 2);
            for &b in bytes {
                push_u16(&mut out, u16::from(b));
            }
            push_u16(&mut out, 0);
            out
        }
        StringPrefix::U32 => {
            let mut out = Vec::with_capacity((bytes.len() + 1) * 4);
            for &b in bytes {
                push_u32(&mut out, u32::from(b));
            }
            push_u32(&mut out, 0);
            out
        }
        StringPrefix::L => {
            if types.short_wchar {
                let mut out = Vec::with_capacity((bytes.len() + 1) * 2);
                for &b in bytes {
                    push_u16(&mut out, u16::from(b));
                }
                push_u16(&mut out, 0);
                out
            } else {
                let mut out = Vec::with_capacity((bytes.len() + 1) * 4);
                for &b in bytes {
                    push_u32(&mut out, u32::from(b));
                }
                push_u32(&mut out, 0);
                out
            }
        }
    }
}

fn write_bitfield_const(
    buf: &mut [u8],
    byte_off: usize,
    bit_off: u32,
    width: u32,
    val: u128,
    big_endian: bool,
) {
    let w = width.min(64) as usize;
    let mask = if w >= 64 { u64::MAX } else { (1u64 << w) - 1 };
    let v = (val as u64) & mask;
    for i in 0..w {
        let bit_pos = bit_off as usize + i;
        let b_idx = byte_off + bit_pos / 8;
        let b_bit = if big_endian {
            7 - (bit_pos % 8)
        } else {
            bit_pos % 8
        };
        if b_idx >= buf.len() {
            break;
        }
        if (v >> i) & 1 != 0 {
            buf[b_idx] |= 1 << b_bit;
        } else {
            buf[b_idx] &= !(1 << b_bit);
        }
    }
}

fn write_scalar_const_bytes(
    buf: &mut [u8],
    byte_off: usize,
    size: usize,
    c_ty: CTypeId,
    cv: ConstVal,
    types: &CTypeArena,
    big_endian: bool,
) {
    if byte_off >= buf.len() {
        return;
    }
    let avail = buf.len() - byte_off;
    let n = size.min(avail);
    let val_bytes: Vec<u8> = if types.is_float(c_ty) {
        let f = cv.as_f64();
        if n == 4 {
            let b = if big_endian {
                (f as f32).to_be_bytes()
            } else {
                (f as f32).to_le_bytes()
            };
            b.to_vec()
        } else if n >= 10 && matches!(types.get(c_ty).kind, CTypeKind::LongDouble) {
            let bits = crate::c_v2::f64_to_f80_bits(f);
            let mut out = vec![0u8; n];
            let le = bits.to_le_bytes();
            let copy = n.min(10);
            if big_endian {
                let mut rev = [0u8; 10];
                for i in 0..10 {
                    rev[i] = le[9 - i];
                }
                out[..copy].copy_from_slice(&rev[..copy]);
            } else {
                out[..copy].copy_from_slice(&le[..copy]);
            }
            out
        } else {
            let b = if big_endian {
                f.to_be_bytes()
            } else {
                f.to_le_bytes()
            };
            b.to_vec()
        }
    } else {
        let raw = if matches!(types.get(c_ty).kind, CTypeKind::Bool) {
            u128::from(cv.is_nonzero())
        } else {
            cv.as_u128().unwrap_or(0)
        };
        if big_endian {
            let full = raw.to_be_bytes();
            let start = full.len().saturating_sub(n);
            full[start..].to_vec()
        } else {
            raw.to_le_bytes().to_vec()
        }
    };
    let copy_n = n.min(val_bytes.len());
    buf[byte_off..byte_off + copy_n].copy_from_slice(&val_bytes[..copy_n]);
}

/// Returns `true` when a GCC constraint string describes a pure indirect memory operand
/// (e.g. `"m"`, `"=m"`, `"+m"`, `"=o"`, `"Q"`, `"V"` without register alternatives).
fn is_pure_mem_constraint(constraint: &str) -> bool {
    let mut saw_mem = false;
    let mut saw_other = false;
    let mut chars = constraint.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '=' | '+' | '&' | '%' | '#' | '*' => {}
            '{' => {
                // Register name constraint like `{rax}`.
                saw_other = true;
                for ch in chars.by_ref() {
                    if ch == '}' {
                        break;
                    }
                }
            }
            'm' | 'o' | 'V' | 'Q' => saw_mem = true,
            ',' => {}
            _ => saw_other = true,
        }
    }
    saw_mem && !saw_other
}

/// Returns `true` when a GCC output constraint allows a memory operand (pure memory
/// constraints, mixed register+memory such as `"=rm"`/`"+rm"`/`"=qm"`/`"=&rm"`, or `"=g"`),
/// skipping `=@cc*` flag outputs, `{...}` register names, and 2-char `Y*`/`W*` specs.
fn output_allows_mem_constraint(constraint: &str) -> bool {
    if is_pure_mem_constraint(constraint) {
        return true;
    }
    for alt in constraint.split(',') {
        let trimmed = alt.trim();
        let prefix_len = trimmed
            .bytes()
            .take_while(|b| matches!(b, b'=' | b'+' | b'&' | b'%' | b'*' | b'#' | b'?' | b'!'))
            .count();
        let body = &trimmed[prefix_len..];
        if let Some(cc_cond) = body.strip_prefix("@cc")
            && !cc_cond.is_empty()
            && cc_cond.bytes().all(|b| b.is_ascii_alphabetic())
        {
            continue;
        }
        let mut chars = body.chars().peekable();
        while let Some(ch) = chars.next() {
            match ch {
                '{' => {
                    for inner in chars.by_ref() {
                        if inner == '}' {
                            break;
                        }
                    }
                }
                'Y' | 'W' => {
                    let _ = chars.next();
                }
                'm' | 'o' | 'V' | '<' | '>' | 'g' => return true,
                _ => {}
            }
        }
    }
    false
}

fn apply_local_asm_reg(constraint: &str, reg: Option<&str>) -> String {
    let Some(r) = reg else {
        return constraint.to_owned();
    };
    let trimmed = constraint.trim();
    let prefix_len = trimmed
        .bytes()
        .take_while(|b| matches!(b, b'=' | b'+' | b'&' | b'%' | b'*' | b'#' | b'?' | b'!'))
        .count();
    let (prefix, body) = trimmed.split_at(prefix_len);
    if body.is_empty()
        || body.starts_with('{')
        || body.starts_with("@cc")
        || is_pure_mem_constraint(body)
        || parse_tied_constraint_ref(body).is_some()
        || body.chars().all(|c| {
            matches!(
                c,
                'i' | 'I' | 'n' | 'N' | 'e' | 'E' | 's' | 'X' | 'p' | 'K' | 'M' | 'O' | 'J' | 'L'
            )
        })
        || !body
            .chars()
            .any(|c| matches!(c, 'r' | 'q' | 'Q' | 'R' | 'l' | 'g'))
    {
        return constraint.to_owned();
    }
    format!("{prefix}{{{r}}}")
}

/// Translates GCC constraints to LLVM syntax across all targets (`'g'` -> `"imr"`
/// uniformly for inputs and indirect outputs), joins comma-separated multi-alternative
/// constraints with `"|"`, and maps x86_64 fixed register constraints to `{reg}`,
/// while preserving prefix modifiers (`=`, `+`, `&`, `%`, `*`, `#`, `?`, `!`),
/// `{...}` register specs, `=@cc*` flag-output constraints, and 2-char `Y*`/`W*` x86 constraints.
fn translate_asm_constraint(constraint: &str, arch: &str) -> String {
    let is_x86 = arch == "x86_64";
    let is_output_first = {
        let t = constraint.trim_start();
        t.starts_with('=') || t.starts_with('+')
    };
    let mut parts = Vec::new();
    for (idx, alt) in constraint.split(',').enumerate() {
        let mut trimmed = alt.trim();
        if idx > 0 && is_output_first {
            trimmed = trimmed.trim_start_matches(['=', '+']);
        }
        let prefix_len = trimmed
            .bytes()
            .take_while(|b| matches!(b, b'=' | b'+' | b'&' | b'%' | b'*' | b'#' | b'?' | b'!'))
            .count();
        let (prefix, body) = trimmed.split_at(prefix_len);
        if is_x86
            && let Some(cc_cond) = body.strip_prefix("@cc")
            && !cc_cond.is_empty()
            && cc_cond.bytes().all(|b| b.is_ascii_alphabetic())
        {
            parts.push(format!("{prefix}{{{body}}}"));
            continue;
        }
        let mut out = String::with_capacity(trimmed.len() + 8);
        out.push_str(prefix);
        let mut chars = body.chars().peekable();
        while let Some(ch) = chars.next() {
            match ch {
                '{' => {
                    out.push('{');
                    for inner in chars.by_ref() {
                        out.push(inner);
                        if inner == '}' {
                            break;
                        }
                    }
                }
                'Y' | 'W' => {
                    out.push(ch);
                    if let Some(next) = chars.next() {
                        out.push(next);
                    }
                }
                'g' => out.push_str("imr"),
                'a' if is_x86 => out.push_str("{ax}"),
                'b' if is_x86 => out.push_str("{bx}"),
                'c' if is_x86 => out.push_str("{cx}"),
                'd' if is_x86 => out.push_str("{dx}"),
                'S' if is_x86 => out.push_str("{si}"),
                'D' if is_x86 => out.push_str("{di}"),
                't' if is_x86 => out.push_str("{st}"),
                'u' if is_x86 => out.push_str("{st(1)}"),
                other => out.push(other),
            }
        }
        parts.push(out);
    }
    parts.join("|")
}

/// Parses a pure numeric or `[name]` tied-operand constraint reference.
fn parse_tied_constraint_ref(constraint: &str) -> Option<TiedRef> {
    let s = constraint.trim();
    if let Some(inner) = s.strip_prefix('[').and_then(|t| t.strip_suffix(']')) {
        if !inner.is_empty() {
            return Some(TiedRef::Name(inner.to_owned()));
        }
    }
    if !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()) {
        return s.parse::<usize>().ok().map(TiedRef::Index);
    }
    None
}

enum TiedRef {
    Index(usize),
    Name(String),
}

/// Translates GCC inline asm template escapes to LLVM inline asm syntax.
///
/// Escapes literal `$` -> `$$`, handles `%%reg` -> `%reg`, `%=` -> `${:uid}`,
/// `%{` / `%}` / `%|` -> literal `{` / `}` / `|`, dialect `{a|b}` -> `$(a$|b$)`,
/// `%[name]` -> `$<idx>`, `%lN` / `%l[name]` -> `${<idx>:l}`,
/// `%<mod>N` / `%<mod>[name]` -> `${<idx>:<mod>}`, and `%N` -> `$<idx>`.
fn translate_gcc_asm_template(
    template: &str,
    gcc_to_llvm: &[usize],
    name_to_llvm: &BTreeMap<String, usize>,
) -> String {
    let bytes = template.as_bytes();
    let mut out = String::with_capacity(template.len() + 16);
    let mut dialect_depth = 0usize;
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'$' {
            out.push_str("$$");
            i += 1;
            continue;
        }
        if bytes[i] == b'{' {
            dialect_depth += 1;
            out.push_str("$(");
            i += 1;
            continue;
        }
        if bytes[i] == b'|' && dialect_depth > 0 {
            out.push_str("$|");
            i += 1;
            continue;
        }
        if bytes[i] == b'}' && dialect_depth > 0 {
            dialect_depth -= 1;
            out.push_str("$)");
            i += 1;
            continue;
        }
        if bytes[i] != b'%' || i + 1 >= bytes.len() {
            out.push(bytes[i] as char);
            i += 1;
            continue;
        }
        let next = bytes[i + 1];
        if next == b'%' {
            out.push('%');
            i += 2;
            continue;
        }
        if next == b'=' {
            out.push_str("${:uid}");
            i += 2;
            continue;
        }
        if matches!(next, b'{' | b'}' | b'|') {
            out.push(next as char);
            i += 2;
            continue;
        }
        if next == b'[' {
            if let Some(end) = template[i + 2..].find(']') {
                let name = &template[i + 2..i + 2 + end];
                if let Some(&idx) = name_to_llvm.get(name) {
                    out.push('$');
                    out.push_str(&idx.to_string());
                    i += 2 + end + 1;
                    continue;
                }
            }
            out.push('%');
            i += 1;
            continue;
        }
        if next.is_ascii_digit() {
            let mut j = i + 1;
            while j < bytes.len() && bytes[j].is_ascii_digit() {
                j += 1;
            }
            if let Ok(g_idx) = template[i + 1..j].parse::<usize>() {
                let l_idx = gcc_to_llvm.get(g_idx).copied().unwrap_or(g_idx);
                out.push('$');
                out.push_str(&l_idx.to_string());
                i = j;
                continue;
            }
        }
        // Modifier letter followed by `[name]` or digits (e.g. `%l1`, `%l[lbl]`, `%w0`, `%b0`, `%k0`, `%q0`, `%c0`).
        if next.is_ascii_alphabetic() && i + 2 < bytes.len() {
            let mod_ch = next as char;
            let after = bytes[i + 2];
            if after == b'[' {
                if let Some(end) = template[i + 3..].find(']') {
                    let name = &template[i + 3..i + 3 + end];
                    if let Some(&idx) = name_to_llvm.get(name) {
                        out.push_str(&format!("${{{idx}:{mod_ch}}}"));
                        i += 3 + end + 1;
                        continue;
                    }
                }
            } else if after.is_ascii_digit() {
                let mut j = i + 2;
                while j < bytes.len() && bytes[j].is_ascii_digit() {
                    j += 1;
                }
                if let Ok(g_idx) = template[i + 2..j].parse::<usize>() {
                    let l_idx = gcc_to_llvm.get(g_idx).copied().unwrap_or(g_idx);
                    out.push_str(&format!("${{{l_idx}:{mod_ch}}}"));
                    i = j;
                    continue;
                }
            }
        }
        out.push('%');
        i += 1;
    }
    out
}

const MAX_LABEL_SCAN_DEPTH: usize = 256;

fn stmt_has_target_label(stmt: &Stmt) -> bool {
    stmt_has_target_label_depth(stmt, 0)
}

fn stmt_has_target_label_depth(stmt: &Stmt, depth: usize) -> bool {
    if depth > MAX_LABEL_SCAN_DEPTH {
        return true;
    }
    let next = depth + 1;
    match stmt {
        Stmt::Label(..) | Stmt::Case { .. } | Stmt::Default(..) => true,
        Stmt::Compound(items, _) => items
            .iter()
            .any(|it| block_item_has_target_label_depth(it, next)),
        Stmt::Decl(d) => d.declarators.iter().any(|id| {
            id.init
                .as_ref()
                .is_some_and(|i| init_has_target_label_depth(i, next))
        }),
        Stmt::Expr(Some(e), _) | Stmt::Return(Some(e), _) | Stmt::GotoExpr(e, _) => {
            expr_has_target_label_depth(e, next)
        }
        Stmt::If {
            cond,
            then_branch,
            else_branch,
            ..
        } => {
            expr_has_target_label_depth(cond, next)
                || stmt_has_target_label_depth(then_branch, next)
                || else_branch
                    .as_deref()
                    .is_some_and(|el| stmt_has_target_label_depth(el, next))
        }
        Stmt::Switch { cond, body, .. }
        | Stmt::While { cond, body, .. }
        | Stmt::DoWhile { body, cond, .. } => {
            expr_has_target_label_depth(cond, next) || stmt_has_target_label_depth(body, next)
        }
        Stmt::For {
            init,
            cond,
            step,
            body,
            ..
        } => {
            let init_has = init.as_deref().is_some_and(|fi| match fi {
                ForInit::Decl(d) => d.declarators.iter().any(|id| {
                    id.init
                        .as_ref()
                        .is_some_and(|i| init_has_target_label_depth(i, next))
                }),
                ForInit::Expr(e) => expr_has_target_label_depth(e, next),
            });
            init_has
                || cond
                    .as_ref()
                    .is_some_and(|c| expr_has_target_label_depth(c, next))
                || step
                    .as_ref()
                    .is_some_and(|s| expr_has_target_label_depth(s, next))
                || stmt_has_target_label_depth(body, next)
        }
        Stmt::Expr(None, _)
        | Stmt::Goto(..)
        | Stmt::Break(_)
        | Stmt::Continue(_)
        | Stmt::Return(None, _)
        | Stmt::Asm(_)
        | Stmt::Error(_) => false,
    }
}

fn block_item_has_target_label(item: &BlockItem) -> bool {
    block_item_has_target_label_depth(item, 0)
}

fn block_item_has_target_label_depth(item: &BlockItem, depth: usize) -> bool {
    if depth > MAX_LABEL_SCAN_DEPTH {
        return true;
    }
    let next = depth + 1;
    match item {
        BlockItem::Stmt(s) => stmt_has_target_label_depth(s, next),
        BlockItem::Decl(d) => d.declarators.iter().any(|id| {
            id.init
                .as_ref()
                .is_some_and(|i| init_has_target_label_depth(i, next))
        }),
        BlockItem::StaticAssert(_) | BlockItem::LocalLabels(..) => false,
    }
}

fn init_has_target_label_depth(init: &Initializer, depth: usize) -> bool {
    if depth > MAX_LABEL_SCAN_DEPTH {
        return true;
    }
    let next = depth + 1;
    match init {
        Initializer::Expr(e) => expr_has_target_label_depth(e, next),
        Initializer::List(items, _) => items
            .iter()
            .any(|it| init_has_target_label_depth(&it.init, next)),
    }
}

fn expr_has_target_label(expr: &Expr) -> bool {
    expr_has_target_label_depth(expr, 0)
}

fn expr_has_target_label_depth(expr: &Expr, depth: usize) -> bool {
    if depth > MAX_LABEL_SCAN_DEPTH {
        return true;
    }
    let next = depth + 1;
    match &expr.kind {
        ExprKind::StmtExpr(items) => items
            .iter()
            .any(|it| block_item_has_target_label_depth(it, next)),
        ExprKind::Paren(e)
        | ExprKind::Unary(_, e)
        | ExprKind::PostInc(e)
        | ExprKind::PostDec(e)
        | ExprKind::Cast(_, e)
        | ExprKind::VaArg(e, _)
        | ExprKind::Member(e, _)
        | ExprKind::PtrMember(e, _) => expr_has_target_label_depth(e, next),
        ExprKind::Binary(_, a, b)
        | ExprKind::Assign(_, a, b)
        | ExprKind::Comma(a, b)
        | ExprKind::Index(a, b) => {
            expr_has_target_label_depth(a, next) || expr_has_target_label_depth(b, next)
        }
        ExprKind::Conditional {
            cond,
            then_expr,
            else_expr,
        } => {
            expr_has_target_label_depth(cond, next)
                || then_expr
                    .as_deref()
                    .is_some_and(|t| expr_has_target_label_depth(t, next))
                || expr_has_target_label_depth(else_expr, next)
        }
        ExprKind::Call(callee, args) => {
            expr_has_target_label_depth(callee, next)
                || args.iter().any(|a| expr_has_target_label_depth(a, next))
        }
        ExprKind::CompoundLiteral(_, init) => init_has_target_label_depth(init, next),
        ExprKind::Generic {
            controlling,
            assocs,
        } => {
            expr_has_target_label_depth(controlling, next)
                || assocs
                    .iter()
                    .any(|a| expr_has_target_label_depth(&a.expr, next))
        }
        ExprKind::ChooseExpr(cond, a, b) => {
            expr_has_target_label_depth(cond, next)
                || expr_has_target_label_depth(a, next)
                || expr_has_target_label_depth(b, next)
        }
        _ => false,
    }
}
