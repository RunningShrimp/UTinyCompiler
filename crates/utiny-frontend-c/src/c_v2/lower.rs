//! C11/C23/GNU11 to orthogonal SSA IR v3 (`SsaModule<Verified>`) lowering.
//!
//! Purely `TargetSpec`-driven, deterministic (`BTreeMap`/`BTreeSet` only),
//! safe Rust only, explicit imports, and zero host-target conditional code.
//! Every emitted module is verified through [`verify_ssa`] before returning
//! `Some(SsaModule<Verified>)`.

use std::collections::{BTreeMap, BTreeSet};

use utiny_base::diagnostic::SourceSpan;
use utiny_base::diagnostic_bag::DiagnosticBag;
use utiny_frontend_kit::TargetSpec;
use utiny_ir::ssa::{
    AsmDialect, AtomicOrdering, AtomicRmwOp, BinOp, CallingConv, DebugLoc, DebugSubprogram,
    FCmpPred, FpCastOp, FuncBuilder, FuncId, GepIndex, GlobalData, GlobalId, GlobalInit, ICmpPred,
    InlineAsmPayload, Inst, Linkage, SsaModule, SsaModuleBuilder, SsaType, SsaTypeTable, SymbolRef,
    Term, TrapCode, TypeId as SsaTypeId, UnaryOp as SsaUnaryOp, ValueId, ValueKind, Verified,
    verify_ssa,
};

use crate::c_v2::sema::{CheckedUnit, ConstVal, SymbolId, SymbolKind, SymbolStorage};
use crate::c_v2::types::{CTypeArena, CTypeKind, FieldLookup, RecordId, TypeId as CTypeId};
use crate::c_v2::{
    AsmStmt, AssignOp, BinaryOp, BlockItem, Declaration, Designator, Expr, ExprKind, ExternalDecl,
    FloatSuffix, ForInit, FuncDef, InitItem, Initializer, RecordKind, Stmt, StringLit,
    StringPrefix, TranslationUnit, UnaryOp,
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
    let unverified = lowerer.finish_module();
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

struct PendingGlobal<'a> {
    name: String,
    sym_id: Option<SymbolId>,
    c_ty: CTypeId,
    linkage: Linkage,
    is_const: bool,
    align: u32,
    section: Option<String>,
    init: Option<&'a Initializer>,
    span: SourceSpan,
}

struct PendingFunc<'a> {
    name: String,
    sym_id: Option<SymbolId>,
    func_ty: CTypeId,
    linkage: Linkage,
    section: Option<String>,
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
    /// Signature metadata for registered functions (`(param_ssa_tys, ret_ssa_ty, variadic)`).
    func_sigs: BTreeMap<FuncId, (Vec<SsaTypeId>, SsaTypeId, bool)>,
    /// File-scope globals by C linkage name.
    file_globals: BTreeMap<String, GlobalId>,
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
            global_types: BTreeMap::new(),
            sym_funcs: BTreeMap::new(),
            sym_globals: BTreeMap::new(),
            str_literals: BTreeMap::new(),
            deferred_globals: Vec::new(),
            next_str_id: 0,
            next_static_id: 0,
            record_ssa_types: BTreeMap::new(),
            pending_global_inits: Vec::new(),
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
        self.checked.types.sizeof(c_ty).unwrap_or(0)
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
            CTypeKind::Double | CTypeKind::LongDouble | CTypeKind::Float128 => SsaTypeTable::F64,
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
            CTypeKind::ComplexLongDouble => self.intern_type(SsaType::Struct {
                name: Some("_Complex.ld".to_owned()),
                fields: vec![SsaTypeTable::F64, SsaTypeTable::F64],
                packed: false,
            }),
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
            if matches!(
                self.checked.types.get(f.ty).kind,
                CTypeKind::LongDouble | CTypeKind::Float128 | CTypeKind::ComplexLongDouble
            ) {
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
        let kind = self.checked.types.get(func_ty).kind.clone();
        match kind {
            CTypeKind::Ptr(inner) => self.lower_func_sig(inner),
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
                for p in params {
                    if matches!(self.checked.types.get(p).kind, CTypeKind::Void) {
                        continue;
                    }
                    let adjusted = match self.checked.types.get(p).kind {
                        CTypeKind::Array { .. } | CTypeKind::Func { .. } => SsaTypeTable::PTR,
                        _ => self.lower_value_type(p),
                    };
                    ssa_params.push(adjusted);
                }
                (ssa_params, ssa_ret, variadic)
            }
            _ => (Vec::new(), SsaTypeTable::I32, false),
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
        let encoded = encode_c_string_bytes(bytes, prefix, &self.checked.types);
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
        self.func_sigs.insert(fid, (params, ret, variadic));
        fid
    }

    fn finish_module(mut self) -> SsaModule<utiny_ir::ssa::Unverified> {
        let mut pending_globals: BTreeMap<String, PendingGlobal<'a>> = BTreeMap::new();
        let mut pending_funcs: BTreeMap<String, PendingFunc<'a>> = BTreeMap::new();
        let mut func_order: Vec<String> = Vec::new();
        let mut global_order: Vec<String> = Vec::new();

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
                    let linkage = if sym.storage == SymbolStorage::Static
                        || (sym.is_inline && sym.is_gnu_inline)
                    {
                        Linkage::Internal
                    } else if sym.is_weak {
                        Linkage::Weak
                    } else {
                        Linkage::External
                    };
                    if !pending_funcs.contains_key(&name) {
                        func_order.push(name.clone());
                    }
                    pending_funcs.insert(
                        name.clone(),
                        PendingFunc {
                            name,
                            sym_id,
                            func_ty: sym.ty,
                            linkage,
                            section: sym.section.clone(),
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
                                if pending_funcs.get(&name).is_some_and(|p| p.def.is_some()) {
                                    continue;
                                }
                                if !pending_funcs.contains_key(&name) {
                                    func_order.push(name.clone());
                                    pending_funcs.insert(
                                        name.clone(),
                                        PendingFunc {
                                            name,
                                            sym_id,
                                            func_ty: sym.ty,
                                            linkage: Linkage::ExternDecl,
                                            section: sym.section.clone(),
                                            def: None,
                                            span: init_decl.span.clone(),
                                        },
                                    );
                                }
                            }
                            SymbolKind::Var => {
                                let name =
                                    sym.asm_label.clone().unwrap_or_else(|| sym.name.clone());
                                let has_init = init_decl.init.is_some();
                                let is_extern = sym.storage == SymbolStorage::Extern && !has_init;
                                let is_static = sym.storage == SymbolStorage::Static;
                                let is_const = self.checked.types.get(sym.ty).is_const;
                                let natural_align = self.c_alignof(sym.ty);
                                let align = (sym.min_align as u32)
                                    .max(natural_align)
                                    .next_power_of_two();
                                let linkage = if is_static {
                                    Linkage::Internal
                                } else if is_extern && !sym.is_defined && !sym.is_tentative {
                                    Linkage::ExternDecl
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
                                let should_update = !pending_globals.contains_key(&name)
                                    || has_init
                                    || (!existing_has_init
                                        && linkage != Linkage::ExternDecl
                                        && pending_globals
                                            .get(&name)
                                            .is_some_and(|g| g.linkage == Linkage::ExternDecl));
                                if should_update {
                                    pending_globals.insert(
                                        name.clone(),
                                        PendingGlobal {
                                            name,
                                            sym_id,
                                            c_ty: sym.ty,
                                            linkage,
                                            is_const,
                                            align,
                                            section: sym.section.clone(),
                                            init: init_decl.init.as_ref(),
                                            span: init_decl.span.clone(),
                                        },
                                    );
                                }
                            }
                            _ => {}
                        }
                    }
                }
                ExternalDecl::StaticAssert(_)
                | ExternalDecl::Asm(_)
                | ExternalDecl::PragmaVisibility(_)
                | ExternalDecl::Empty(_) => {}
            }
        }

        // Pre-allocate globals.
        for name in &global_order {
            let Some(pg) = pending_globals.get(name) else {
                continue;
            };
            let ssa_ty = self.lower_value_type(pg.c_ty);
            let placeholder_init = if pg.linkage == Linkage::ExternDecl {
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
            self.file_globals.insert(pg.name.clone(), gid);
            self.global_types.insert(gid, ssa_ty);
            if let Some(sid) = pg.sym_id {
                self.sym_globals.insert(sid, gid);
            }
            if pg.linkage != Linkage::ExternDecl {
                self.deferred_globals
                    .push((gid, pg.c_ty, pg.init, pg.span.clone()));
            }
        }

        // Pre-allocate function slots so forward/mutual references share final FuncIds.
        for name in &func_order {
            let Some(pf) = pending_funcs.get(name) else {
                continue;
            };
            let (params, ret, variadic) = self.lower_func_sig(pf.func_ty);
            let fid =
                self.mb
                    .declare_function(&pf.name, CallingConv::C, params.clone(), ret, variadic);
            self.file_funcs.insert(pf.name.clone(), fid);
            self.func_sigs.insert(fid, (params, ret, variadic));
            if let Some(sid) = pf.sym_id {
                self.sym_funcs.insert(sid, fid);
            }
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
                    }
                }
                SymbolKind::Var => {
                    if let Some(&gid) = self.file_globals.get(name) {
                        self.sym_globals.entry(sym.id).or_insert(gid);
                    }
                }
                _ => {}
            }
        }

        // Materialize global initializers.
        let deferred = std::mem::take(&mut self.deferred_globals);
        for (gid, c_ty, init_opt, _span) in deferred {
            if let Some(init) = init_opt {
                let ssa_ty = self.global_types[&gid];
                let (eff_ty, ginit) = self.lower_global_init(c_ty, ssa_ty, init);
                self.pending_global_inits.push((gid, eff_ty, ginit));
            }
        }

        // Lower all function bodies into standalone `SsaFunction` values.
        let mut built_funcs: Vec<(FuncId, utiny_ir::ssa::SsaFunction)> = Vec::new();
        for name in &func_order {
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
        module
    }

    fn lower_global_init(
        &mut self,
        c_ty: CTypeId,
        ssa_ty: SsaTypeId,
        init: &Initializer,
    ) -> (SsaTypeId, GlobalInit) {
        let kind = self.checked.types.get(c_ty).kind.clone();
        match (kind, init) {
            // String literal initializing char/i8 array.
            (CTypeKind::Array { elem, len }, Initializer::Expr(e)) => {
                let inner = unwrap_paren(e);
                if let ExprKind::Str(parts) = &inner.kind {
                    let combined = concat_string_lits(parts);
                    let encoded =
                        encode_c_string_bytes(&combined.0, combined.1, &self.checked.types);
                    let target_len = len.unwrap_or(encoded.len() as u64) as usize;
                    let elem_sz = self.c_sizeof(elem).max(1) as usize;
                    if elem_sz == 1 {
                        let mut buf = encoded;
                        buf.resize(target_len, 0);
                        let arr_ty = self.intern_type(SsaType::Array {
                            elem: SsaTypeTable::I8,
                            len: buf.len() as u64,
                        });
                        return (arr_ty, GlobalInit::Bytes(buf));
                    }
                }
                (ssa_ty, GlobalInit::ZeroInit)
            }
            (CTypeKind::Array { elem, len }, Initializer::List(items, _)) => {
                let n = len.unwrap_or(items.len() as u64) as usize;
                let elem_ssa = self.lower_value_type(elem);
                let mut slots: Vec<Option<GlobalInit>> = vec![None; n];
                let mut cursor = 0usize;
                for item in items {
                    let (start, end) = self.eval_array_designator_range(item, cursor, n);
                    let end_excl = end.saturating_add(1).min(n);
                    if start < end_excl {
                        let gi = if item.designators.len() > 1 {
                            let sub = Initializer::List(
                                vec![InitItem {
                                    designators: item.designators[1..].to_vec(),
                                    init: item.init.clone(),
                                    span: item.span.clone(),
                                }],
                                item.span.clone(),
                            );
                            self.lower_global_init(elem, elem_ssa, &sub).1
                        } else {
                            self.lower_global_init(elem, elem_ssa, &item.init).1
                        };
                        for slot in &mut slots[start..end_excl] {
                            *slot = Some(gi.clone());
                        }
                    }
                    cursor = end.saturating_add(1);
                }
                // Check if Bytes is possible for `[N x i8]`.
                if elem_ssa == SsaTypeTable::I8
                    && slots.iter().all(|s| {
                        matches!(
                            s,
                            None | Some(GlobalInit::ZeroInit) | Some(GlobalInit::Int { .. })
                        )
                    })
                {
                    let bytes: Vec<u8> = slots
                        .into_iter()
                        .map(|s| match s {
                            Some(GlobalInit::Int { value, .. }) => (value & 0xff) as u8,
                            _ => 0,
                        })
                        .collect();
                    let ty = self.intern_type(SsaType::Array {
                        elem: SsaTypeTable::I8,
                        len: bytes.len() as u64,
                    });
                    return (ty, GlobalInit::Bytes(bytes));
                }
                let final_items: Vec<GlobalInit> = slots
                    .into_iter()
                    .map(|s| s.unwrap_or(GlobalInit::ZeroInit))
                    .collect();
                let ty = self.intern_type(SsaType::Array {
                    elem: elem_ssa,
                    len: final_items.len() as u64,
                });
                (ty, GlobalInit::Aggregate(final_items))
            }
            (CTypeKind::Record(rid), Initializer::List(items, _)) => {
                let rec = self.checked.types.record(rid).clone();
                if let Some(SsaType::Struct { fields, .. }) = self.type_cache.get(ssa_ty).cloned() {
                    if fields.len() == rec.fields.len() {
                        let mut slot_inits: Vec<Option<GlobalInit>> = vec![None; fields.len()];
                        let mut cursor = 0usize;
                        for item in items {
                            if let Some(Designator::Field(fname, _)) = item.designators.first() {
                                if let Some(pos) = rec
                                    .fields
                                    .iter()
                                    .position(|f| f.name.as_deref() == Some(fname.as_str()))
                                {
                                    cursor = pos;
                                }
                            }
                            if cursor < fields.len() {
                                let fc_ty = rec.fields[cursor].ty;
                                let fs_ty = fields[cursor];
                                let gi = if item.designators.len() > 1 {
                                    let sub = Initializer::List(
                                        vec![InitItem {
                                            designators: item.designators[1..].to_vec(),
                                            init: item.init.clone(),
                                            span: item.span.clone(),
                                        }],
                                        item.span.clone(),
                                    );
                                    self.lower_global_init(fc_ty, fs_ty, &sub).1
                                } else {
                                    self.lower_global_init(fc_ty, fs_ty, &item.init).1
                                };
                                slot_inits[cursor] = Some(gi);
                            }
                            cursor += 1;
                        }
                        let vals: Vec<GlobalInit> = slot_inits
                            .into_iter()
                            .map(|s| s.unwrap_or(GlobalInit::ZeroInit))
                            .collect();
                        return (ssa_ty, GlobalInit::Aggregate(vals));
                    }
                }
                // Fallback byte buffer for unions/bitfields/packed records.
                let mut buf = vec![0u8; rec.size as usize];
                let mut cursor = 0usize;
                for item in items {
                    if let Some(Designator::Field(fname, _)) = item.designators.first() {
                        if let Some(pos) = rec
                            .fields
                            .iter()
                            .position(|f| f.name.as_deref() == Some(fname.as_str()))
                        {
                            cursor = pos;
                        }
                    }
                    if let Some(f) = rec.fields.get(cursor) {
                        if let Initializer::Expr(e) = &item.init {
                            if let Some(cv) = self.eval_const_expr(e) {
                                let off = f.byte_offset as usize;
                                if let Some(bw) = f.bit_width {
                                    write_bitfield_const(
                                        &mut buf,
                                        off,
                                        f.bit_offset.unwrap_or(0),
                                        bw,
                                        cv.as_u128().unwrap_or(0),
                                    );
                                } else {
                                    let sz = self.c_sizeof(f.ty) as usize;
                                    write_scalar_const_bytes(
                                        &mut buf,
                                        off,
                                        sz,
                                        f.ty,
                                        cv,
                                        &self.checked.types,
                                    );
                                }
                            }
                        }
                    }
                    cursor += 1;
                }
                let ty = self.intern_type(SsaType::Array {
                    elem: SsaTypeTable::I8,
                    len: buf.len() as u64,
                });
                (ty, GlobalInit::Bytes(buf))
            }
            (CTypeKind::Ptr(_), Initializer::Expr(e)) => (ssa_ty, self.lower_global_ptr_init(e)),
            (_, Initializer::Expr(e)) => {
                if self.type_cache.is_int(ssa_ty) {
                    if let Some(bits) = self.type_cache.int_bits(ssa_ty) {
                        if let Some(cv) = self.eval_const_expr(e) {
                            let val = mask_to_bits(bits, cv.as_u128().unwrap_or(0));
                            return (
                                ssa_ty,
                                GlobalInit::Int {
                                    ty: ssa_ty,
                                    value: val,
                                },
                            );
                        }
                    }
                    (ssa_ty, GlobalInit::ZeroInit)
                } else if self.type_cache.is_float(ssa_ty) {
                    if let Some(cv) = self.eval_const_expr(e) {
                        let f = cv.as_f64();
                        let bits = if ssa_ty == SsaTypeTable::F32 {
                            u64::from((f as f32).to_bits())
                        } else {
                            f.to_bits()
                        };
                        return (ssa_ty, GlobalInit::Float { ty: ssa_ty, bits });
                    }
                    (ssa_ty, GlobalInit::ZeroInit)
                } else {
                    (ssa_ty, GlobalInit::ZeroInit)
                }
            }
            _ => (ssa_ty, GlobalInit::ZeroInit),
        }
    }

    fn lower_global_ptr_init(&mut self, e: &Expr) -> GlobalInit {
        match &e.kind {
            ExprKind::Paren(inner) | ExprKind::Cast(_, inner) => self.lower_global_ptr_init(inner),
            ExprKind::Nullptr => GlobalInit::ZeroInit,
            ExprKind::Int(lit) if lit.value == 0 => GlobalInit::ZeroInit,
            ExprKind::Str(parts) => {
                let (bytes, prefix) = concat_string_lits(parts);
                let gid = self.intern_string_literal(&bytes, prefix);
                GlobalInit::SymbolAddr(SymbolRef::Global(gid))
            }
            ExprKind::Unary(UnaryOp::AddrOf, inner) => {
                if let Some(sym_ref) = self.resolve_expr_sym_ref(inner) {
                    GlobalInit::SymbolAddr(sym_ref)
                } else {
                    GlobalInit::ZeroInit
                }
            }
            ExprKind::Ident(_) => {
                if let Some(sym_ref) = self.resolve_expr_sym_ref(e) {
                    GlobalInit::SymbolAddr(sym_ref)
                } else {
                    GlobalInit::ZeroInit
                }
            }
            _ => {
                if let Some(cv) = self.eval_const_expr(e) {
                    if cv.as_u128() == Some(0) {
                        return GlobalInit::ZeroInit;
                    }
                }
                GlobalInit::ZeroInit
            }
        }
    }

    fn resolve_expr_sym_ref(&self, e: &Expr) -> Option<SymbolRef> {
        let inner = unwrap_paren(e);
        if let Some(sid) = self.checked.expr_symbol(inner.expr_id) {
            if let Some(&gid) = self.sym_globals.get(&sid) {
                return Some(SymbolRef::Global(gid));
            }
            if let Some(&fid) = self.sym_funcs.get(&sid) {
                return Some(SymbolRef::Func(fid));
            }
        }
        if let ExprKind::Ident(name) = &inner.kind {
            if let Some(&gid) = self.file_globals.get(name) {
                return Some(SymbolRef::Global(gid));
            }
            if let Some(&fid) = self.file_funcs.get(name) {
                return Some(SymbolRef::Func(fid));
            }
        }
        None
    }

    fn eval_const_expr(&self, e: &Expr) -> Option<ConstVal> {
        if let Some(&v) = self.checked.const_values.get(&(e.expr_id as u32)) {
            return Some(v);
        }
        match &e.kind {
            ExprKind::Paren(inner) => self.eval_const_expr(inner),
            ExprKind::Int(lit) => Some(if lit.unsigned {
                ConstVal::UInt(lit.value)
            } else {
                ConstVal::Int(lit.value as i128)
            }),
            ExprKind::Char(ch) => Some(ConstVal::Int(i128::from(ch.value))),
            ExprKind::Bool(b) => Some(ConstVal::Int(i128::from(*b))),
            ExprKind::Nullptr => Some(ConstVal::UInt(0)),
            ExprKind::Float(f) => Some(ConstVal::Float(f.value)),
            ExprKind::Unary(UnaryOp::Minus, inner) => match self.eval_const_expr(inner)? {
                ConstVal::Int(i) => Some(ConstVal::Int(i.wrapping_neg())),
                ConstVal::UInt(u) => Some(ConstVal::UInt(u.wrapping_neg())),
                ConstVal::Float(f) => Some(ConstVal::Float(-f)),
            },
            ExprKind::Unary(UnaryOp::Plus, inner) => self.eval_const_expr(inner),
            ExprKind::Unary(UnaryOp::BitNot, inner) => match self.eval_const_expr(inner)? {
                ConstVal::Int(i) => Some(ConstVal::Int(!i)),
                ConstVal::UInt(u) => Some(ConstVal::UInt(!u)),
                ConstVal::Float(_) => None,
            },
            ExprKind::Cast(_, inner) => self.eval_const_expr(inner),
            ExprKind::Ident(_) => {
                let sid = self.checked.expr_symbol(e.expr_id)?;
                let sym = self.checked.symbols.get(sid.0 as usize)?;
                sym.const_val.map(ConstVal::Int)
            }
            _ => None,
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
            addr_taken_labels: Vec::new(),
            cleanup_stack: Vec::new(),
            loop_stack: Vec::new(),
            switch_stack: Vec::new(),
            next_bb_id: 0,
            next_label_tag: 1,
        };

        // Pre-scan labels so forward `goto` and `asm goto` have valid BlockIds immediately.
        fl.prescan_labels(&fdef.body);

        // Allocate entry-block slots for all parameters and store incoming values.
        for (i, &sid) in param_syms.iter().enumerate() {
            if i >= param_tys.len() {
                break;
            }
            let sym = fl.ml.checked.symbols[sid.0 as usize].clone();
            let ssa_ty = param_tys[i];
            let align = fl.ml.c_alignof(sym.ty);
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
            let param_c_ty = match fl.ml.checked.types.get(sym.ty).kind.clone() {
                CTypeKind::Array { elem, .. } => {
                    // Already adjusted to ptr by C ABI; treat slot as holding a Ptr.
                    let _ = elem;
                    CTypeArena::VOID_PTR
                }
                _ => sym.ty,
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
    addr_taken_labels: Vec<(u64, BlockIdAlias)>,
    cleanup_stack: Vec<CleanupScope>,
    loop_stack: Vec<LoopTargets>,
    switch_stack: Vec<SwitchCtx>,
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
        } else if ty == SsaTypeTable::F32 || ty == SsaTypeTable::F64 {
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
        match stmt {
            Stmt::Label(name, _, inner, _) => {
                if !self.labels.contains_key(name) {
                    let bb = self.fb.new_block(format!("lbl.{name}"));
                    self.labels.insert(name.clone(), bb);
                }
                self.prescan_labels(inner);
            }
            Stmt::Compound(items, _) => {
                for item in items {
                    if let BlockItem::Stmt(s) = item {
                        self.prescan_labels(s);
                    }
                }
            }
            Stmt::If {
                then_branch,
                else_branch,
                ..
            } => {
                self.prescan_labels(then_branch);
                if let Some(el) = else_branch {
                    self.prescan_labels(el);
                }
            }
            Stmt::Switch { body, .. }
            | Stmt::While { body, .. }
            | Stmt::DoWhile { body, .. }
            | Stmt::For { body, .. }
            | Stmt::Case { stmt: body, .. }
            | Stmt::Default(body, _) => self.prescan_labels(body),
            _ => {}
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
        if let Some(&tag) = self.label_ids.get(name) {
            return tag;
        }
        let bb = self.get_or_create_label(name);
        let tag = self.next_label_tag;
        self.next_label_tag += 1;
        self.label_ids.insert(name.to_owned(), tag);
        self.addr_taken_labels.push((tag, bb));
        tag
    }

    fn emit_cleanup_call(&mut self, var_ptr: ValueId, fn_name: &str, span: Option<&SourceSpan>) {
        let fid = if let Some(&f) = self.ml.file_funcs.get(fn_name) {
            f
        } else {
            self.ml
                .get_or_declare_func(fn_name, vec![SsaTypeTable::PTR], SsaTypeTable::VOID, false)
        };
        let (param_tys, ret_ty, _) = self
            .ml
            .func_sigs
            .get(&fid)
            .cloned()
            .unwrap_or_else(|| (vec![SsaTypeTable::PTR], SsaTypeTable::VOID, false));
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

    fn lower_stmt(&mut self, stmt: &Stmt) {
        match stmt {
            Stmt::Compound(items, span) => {
                self.cleanup_stack.push(CleanupScope {
                    is_loop: false,
                    is_switch: false,
                    items: Vec::new(),
                });
                for item in items {
                    match item {
                        BlockItem::Decl(d) => self.lower_local_decl(d),
                        BlockItem::Stmt(s) => self.lower_stmt(s),
                        BlockItem::StaticAssert(_) => {}
                    }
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
                let _ = span;
                self.switch_to_block(end_bb);
            }
            Stmt::While { cond, body, .. } => {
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
                self.cleanup_stack.push(CleanupScope {
                    is_loop: true,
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
                self.switch_to_block(body_bb);
                self.lower_stmt(body);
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
                if let Some(scope) = self.cleanup_stack.pop() {
                    self.emit_cleanups_in_scope(&scope.items, None);
                }
            }
            Stmt::Switch { cond, body, .. } => {
                let rv = self.lower_expr_rvalue(cond);
                let mut scrut = rv.val;
                if !self.ml.type_cache.is_int(rv.ssa_ty) {
                    scrut = self.cast_value(rv, CTypeArena::INT, &cond.span).val;
                }
                let scrut_ty = if self.ml.type_cache.is_int(rv.ssa_ty) {
                    rv.ssa_ty
                } else {
                    SsaTypeTable::I32
                };
                let scrut_bits = self.ml.type_cache.int_bits(scrut_ty).unwrap_or(32);
                let scrut_signed = self.ml.c_is_signed(rv.c_ty);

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
                if !self.terminated {
                    self.terminate(Term::Br(end_bb));
                }
                if let Some(scope) = self.cleanup_stack.pop() {
                    let _ = scope;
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
                    let lo_val = self
                        .ml
                        .eval_const_expr(low)
                        .and_then(|v| {
                            if ctx.scrutinee_signed {
                                v.as_i128().map(|x| x as u128)
                            } else {
                                v.as_u128()
                            }
                        })
                        .unwrap_or(0);
                    let hi_val = high
                        .as_ref()
                        .and_then(|h| self.ml.eval_const_expr(h))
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
                let lbl_bb = self.get_or_create_label(name);
                if !self.terminated {
                    self.terminate(Term::Br(lbl_bb));
                }
                self.switch_to_block(lbl_bb);
                self.lower_stmt(inner);
            }
            Stmt::Goto(name, _) => {
                let target = self.get_or_create_label(name);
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
                let target = self
                    .switch_stack
                    .last()
                    .map(|s| s.break_bb)
                    .or_else(|| self.loop_stack.last().map(|l| l.break_bb));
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
                let mangled = format!("{}.{}.{}", self.fn_name, sym.name, self.ml.next_static_id);
                self.ml.next_static_id += 1;
                let ssa_ty = self.ml.lower_value_type(sym.ty);
                let align = (sym.min_align as u32)
                    .max(self.ml.c_alignof(sym.ty))
                    .next_power_of_two();
                let is_const = self.ml.checked.types.get(sym.ty).is_const;
                let (eff_ty, ginit) = match &init_decl.init {
                    Some(init) => self.ml.lower_global_init(sym.ty, ssa_ty, init),
                    None => (ssa_ty, GlobalInit::ZeroInit),
                };
                let gid = self.ml.mb.add_global(GlobalData {
                    name: mangled,
                    ty: eff_ty,
                    linkage: Linkage::Internal,
                    is_const,
                    align,
                    section: sym.section.clone(),
                    init: ginit,
                    span: Some(init_decl.span.clone()),
                });
                self.ml.global_types.insert(gid, eff_ty);
                self.ml.sym_globals.insert(sym_id, gid);
                continue;
            }

            // Check if this is a VLA (array with non-constant runtime size).
            let c_kind = self.ml.checked.types.get(sym.ty).kind.clone();
            if let CTypeKind::Array { elem, len: None } = c_kind {
                if init_decl.init.is_none() {
                    let elem_ty = self.ml.lower_value_type(elem);
                    let align = self.ml.c_alignof(elem);
                    let vla_ptr = self.emit(
                        SsaTypeTable::PTR,
                        Inst::Alloca {
                            ty: elem_ty,
                            align,
                            count: None,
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
        match (kind, init) {
            (CTypeKind::Array { elem, len }, Initializer::Expr(e)) => {
                let inner = unwrap_paren(e);
                if let ExprKind::Str(parts) = &inner.kind {
                    let (bytes, prefix) = concat_string_lits(parts);
                    let encoded = encode_c_string_bytes(&bytes, prefix, &self.ml.checked.types);
                    let arr_len = len.unwrap_or(encoded.len() as u64) as usize;
                    let sz = self.ml.c_sizeof(c_ty).max(arr_len as u64);
                    // Zero-fill first, then copy literal bytes.
                    let z8 = self.emit_const_int(SsaTypeTable::I8, 0, Some(&e.span));
                    let len_v =
                        self.emit_const_int(SsaTypeTable::I64, u128::from(sz), Some(&e.span));
                    self.emit(
                        SsaTypeTable::VOID,
                        Inst::Memset {
                            dst: slot,
                            val: z8,
                            len: len_v,
                            volatile: false,
                        },
                        Some(&e.span),
                    );
                    let gid = self.ml.intern_string_literal(&bytes, prefix);
                    let src = self.emit(
                        SsaTypeTable::PTR,
                        Inst::ConstAddr {
                            sym: SymbolRef::Global(gid),
                        },
                        Some(&e.span),
                    );
                    let copy_n = (encoded.len() as u64).min(sz);
                    let cn_v =
                        self.emit_const_int(SsaTypeTable::I64, u128::from(copy_n), Some(&e.span));
                    self.emit(
                        SsaTypeTable::VOID,
                        Inst::Memcpy {
                            dst: slot,
                            src,
                            len: cn_v,
                            volatile: false,
                            allow_overlap: false,
                        },
                        Some(&e.span),
                    );
                    let _ = elem;
                    return;
                }
                let rv = self.lower_expr_rvalue(e);
                self.store_to_ptr(slot, c_ty, align, false, false, rv, &e.span);
            }
            (CTypeKind::Array { elem, len }, Initializer::List(items, span)) => {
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
                let n = len.unwrap_or(items.len() as u64) as usize;
                let elem_sz = self.ml.c_sizeof(elem);
                let elem_align = self.ml.c_alignof(elem);
                let mut cursor = 0usize;
                for item in items {
                    let (start, end) = self.ml.eval_array_designator_range(item, cursor, n);
                    for idx in start..=end {
                        let off = (idx as u64).saturating_mul(elem_sz);
                        let elem_ptr = self.emit_byte_gep(slot, off, Some(&item.span));
                        if item.designators.len() > 1 {
                            let sub = Initializer::List(
                                vec![InitItem {
                                    designators: item.designators[1..].to_vec(),
                                    init: item.init.clone(),
                                    span: item.span.clone(),
                                }],
                                item.span.clone(),
                            );
                            self.lower_local_init(elem_ptr, elem, elem_align, &sub);
                        } else {
                            self.lower_local_init(elem_ptr, elem, elem_align, &item.init);
                        }
                    }
                    cursor = end.saturating_add(1);
                }
            }
            (CTypeKind::Record(rid), Initializer::List(items, span)) => {
                let rec = self.ml.checked.types.record(rid).clone();
                if rec.size > 0 {
                    let z8 = self.emit_const_int(SsaTypeTable::I8, 0, Some(span));
                    let len_v =
                        self.emit_const_int(SsaTypeTable::I64, u128::from(rec.size), Some(span));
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
                let mut cursor = 0usize;
                for item in items {
                    if let Some(Designator::Field(fname, _)) = item.designators.first() {
                        if let Some(found) = self.ml.checked.types.lookup_field(rid, fname) {
                            let fptr =
                                self.emit_byte_gep(slot, found.byte_offset, Some(&item.span));
                            if let Some(bw) = found.bit_width {
                                if let Initializer::Expr(e) = &item.init {
                                    let rv = self.lower_expr_rvalue(e);
                                    let bf = BitfieldAccess {
                                        bit_offset: found.bit_offset.unwrap_or(0),
                                        bit_width: bw,
                                        storage_unit_bytes: found.storage_unit_bytes.unwrap_or(4),
                                        signed: self.ml.c_is_signed(found.ty),
                                    };
                                    self.store_bitfield(fptr, bf, found.ty, rv, &item.span);
                                }
                            } else if item.designators.len() > 1 {
                                let sub = Initializer::List(
                                    vec![InitItem {
                                        designators: item.designators[1..].to_vec(),
                                        init: item.init.clone(),
                                        span: item.span.clone(),
                                    }],
                                    item.span.clone(),
                                );
                                let fa = self.ml.c_alignof(found.ty);
                                self.lower_local_init(fptr, found.ty, fa, &sub);
                            } else {
                                let fa = self.ml.c_alignof(found.ty);
                                self.lower_local_init(fptr, found.ty, fa, &item.init);
                            }
                            if let Some(p) = rec
                                .fields
                                .iter()
                                .position(|f| f.name.as_deref() == Some(fname.as_str()))
                            {
                                cursor = p + 1;
                            }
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
                                self.store_bitfield(fptr, bf, f.ty, rv, &item.span);
                            }
                        } else {
                            let fa = self.ml.c_alignof(f.ty);
                            self.lower_local_init(fptr, f.ty, fa, &item.init);
                        }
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
            (_, Initializer::List(items, _)) => {
                if let Some(first) = items.first() {
                    self.lower_local_init(slot, c_ty, align, &first.init);
                }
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
            return self.load_bitfield(lv.ptr, bf, lv.c_ty, span);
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
        span: &SourceSpan,
    ) -> RValue {
        let wide_bits = bf_wide_bits(bf.storage_unit_bytes);
        let wide_ty = self.ml.int_ssa_ty(wide_bits);
        let raw = self.load_bf_unit(unit_ptr, bf.storage_unit_bytes, wide_ty, span);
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
        rv: RValue,
        span: &SourceSpan,
    ) -> RValue {
        let wide_bits = bf_wide_bits(bf.storage_unit_bytes);
        let wide_ty = self.ml.int_ssa_ty(wide_bits);
        let old = self.load_bf_unit(unit_ptr, bf.storage_unit_bytes, wide_ty, span);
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
        self.store_bf_unit(unit_ptr, bf.storage_unit_bytes, wide_ty, combined, span);
        let dst_ssa = self.ml.lower_value_type(field_c_ty);
        let out = self.cast_int(masked_new, wide_ty, dst_ssa, bf.signed, Some(span));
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
        span: &SourceSpan,
    ) -> ValueId {
        if matches!(storage_unit_bytes, 1 | 2 | 4 | 8) {
            return self.emit(
                wide_ty,
                Inst::Load {
                    ptr: unit_ptr,
                    ty: wide_ty,
                    align: 1,
                    volatile: false,
                    atomic: None,
                },
                Some(span),
            );
        }
        // Multi-byte little-endian load for non-power-of-two or >8-byte straddling bitfields.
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
                    volatile: false,
                    atomic: None,
                },
                Some(span),
            );
            let z = self.cast_int(b, SsaTypeTable::I8, wide_ty, false, Some(span));
            let part = if k > 0 {
                let sh = self.emit_const_int(wide_ty, u128::from(k * 8), Some(span));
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
        span: &SourceSpan,
    ) {
        if matches!(storage_unit_bytes, 1 | 2 | 4 | 8) {
            self.emit(
                SsaTypeTable::VOID,
                Inst::Store {
                    ptr: unit_ptr,
                    val,
                    align: 1,
                    volatile: false,
                    atomic: None,
                },
                Some(span),
            );
            return;
        }
        let n = storage_unit_bytes.clamp(1, 16);
        for k in 0..n {
            let shifted = if k > 0 {
                let sh = self.emit_const_int(wide_ty, u128::from(k * 8), Some(span));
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
                    volatile: false,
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
                    if let Some(&fid) = self.ml.sym_funcs.get(&sid) {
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
                if let Some(&fid) = self.ml.file_funcs.get(name) {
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
            ExprKind::CompoundLiteral(tn, init) => {
                let c_ty = self.ml.checked.type_name_type(tn.type_name_id);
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
                    let bits = if elem_ssa == SsaTypeTable::F32 {
                        u64::from((f.value as f32).to_bits())
                    } else {
                        f.value.to_bits()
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
                let ssa_ty = if c_ty == CTypeArena::FLOAT {
                    SsaTypeTable::F32
                } else {
                    SsaTypeTable::F64
                };
                let bits = if ssa_ty == SsaTypeTable::F32 {
                    u64::from((f.value as f32).to_bits())
                } else {
                    f.value.to_bits()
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
            ExprKind::Offsetof(..) | ExprKind::TypesCompatibleP(..) => {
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
                        BlockItem::Stmt(Stmt::Expr(Some(e), _)) if is_last => {
                            last = Some(self.lower_expr_rvalue(e));
                        }
                        BlockItem::Stmt(s) => {
                            self.lower_stmt(s);
                            if is_last {
                                last = None;
                            }
                        }
                        BlockItem::StaticAssert(_) => {}
                    }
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
                // SSA IR v3 `Inst` has no `VaArg` variant; evaluate `ap` and return a typed zero
                // placeholder (documented as a residual caveat for M3).
                let _ = self.lower_expr_rvalue(ap);
                let dst_c_ty = self.ml.checked.type_name_type(tn.type_name_id);
                let dst_ssa = self.ml.lower_value_type(dst_c_ty);
                let v = self.emit_zero_val(dst_ssa, Some(&expr.span));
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
                if let Some(lv) = self.try_lower_lvalue(&Expr {
                    expr_id: usize::MAX,
                    kind: ExprKind::Unary(UnaryOp::Deref, Box::new(inner.clone())),
                    span: span.clone(),
                }) {
                    self.load_from_lvalue(&lv, span)
                } else {
                    let rv = self.lower_expr_rvalue(inner);
                    let ptr = self.ensure_ptr(rv, &inner.span);
                    let ssa_ty = self.ml.lower_value_type(res_c_ty);
                    let v = self.emit(
                        ssa_ty,
                        Inst::Load {
                            ptr,
                            ty: ssa_ty,
                            align: self.ml.c_alignof(res_c_ty),
                            volatile: false,
                            atomic: None,
                        },
                        Some(span),
                    );
                    RValue {
                        val: v,
                        c_ty: res_c_ty,
                        ssa_ty,
                    }
                }
            }
            UnaryOp::PreInc => self.lower_inc_dec(inner, true, true, span),
            UnaryOp::PreDec => self.lower_inc_dec(inner, false, true, span),
            UnaryOp::Plus => self.lower_expr_rvalue(inner),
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

    fn lower_inc_dec(
        &mut self,
        inner: &Expr,
        is_inc: bool,
        is_pre: bool,
        span: &SourceSpan,
    ) -> RValue {
        let Some(lv) = self.try_lower_lvalue(inner) else {
            return self.lower_expr_rvalue(inner);
        };
        let old = self.load_from_lvalue(&lv, span);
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
            let one_bits = if old.ssa_ty == SsaTypeTable::F32 {
                u64::from(1.0f32.to_bits())
            } else {
                1.0f64.to_bits()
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
        let stored = if let Some(bf) = lv.bitfield {
            self.store_bitfield(lv.ptr, bf, lv.c_ty, next, span)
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
        };
        if is_pre { stored } else { old }
    }

    fn lower_assign(&mut self, op: AssignOp, lhs: &Expr, rhs: &Expr, span: &SourceSpan) -> RValue {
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
                return self.store_bitfield(lv.ptr, bf, lv.c_ty, rv, span);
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

        let bin_op = match op {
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
        };
        let old = self.load_from_lvalue(&lv, span);
        let rhs_rv = self.lower_expr_rvalue(rhs);
        let res = self.lower_binary_values(bin_op, old, rhs_rv, lv.c_ty, span);
        if let Some(bf) = lv.bitfield {
            self.store_bitfield(lv.ptr, bf, lv.c_ty, res, span)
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
                let li = self.emit(
                    SsaTypeTable::I64,
                    Inst::PtrToInt {
                        val: l.val,
                        to: SsaTypeTable::I64,
                    },
                    Some(span),
                );
                let ri = self.emit(
                    SsaTypeTable::I64,
                    Inst::PtrToInt {
                        val: r.val,
                        to: SsaTypeTable::I64,
                    },
                    Some(span),
                );
                let diff = self.emit(
                    SsaTypeTable::I64,
                    Inst::BinOp {
                        op: BinOp::Sub,
                        lhs: li,
                        rhs: ri,
                    },
                    Some(span),
                );
                let out = if elem_sz > 1 {
                    let sz_v =
                        self.emit_const_int(SsaTypeTable::I64, u128::from(elem_sz), Some(span));
                    self.emit(
                        SsaTypeTable::I64,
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
                    ssa_ty: SsaTypeTable::I64,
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

        // Resolve direct call if callee is a known function symbol.
        let direct_fid = {
            let inner = unwrap_paren(callee);
            if let Some(sid) = self.ml.checked.expr_symbol(inner.expr_id) {
                self.ml.sym_funcs.get(&sid).copied()
            } else if let ExprKind::Ident(name) = &inner.kind {
                self.ml.file_funcs.get(name).copied()
            } else {
                None
            }
        };

        if let Some(fid) = direct_fid {
            let (param_tys, ret_ty, variadic) = self
                .ml
                .func_sigs
                .get(&fid)
                .cloned()
                .unwrap_or_else(|| (Vec::new(), self.ml.lower_type(res_c_ty), false));
            let mut ssa_args = Vec::with_capacity(args.len());
            for (i, a) in args.iter().enumerate() {
                let rv = self.lower_expr_rvalue(a);
                let val = if let Some(&expected_ty) = param_tys.get(i) {
                    self.cast_to_ssa(rv, rv.c_ty, expected_ty, Some(&a.span))
                } else {
                    // Default argument promotion for variadic args.
                    if rv.ssa_ty == SsaTypeTable::F32 {
                        self.emit(
                            SsaTypeTable::F64,
                            Inst::FpCast {
                                op: FpCastOp::FpExt,
                                val: rv.val,
                                to: SsaTypeTable::F64,
                            },
                            Some(&a.span),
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
                            Some(&a.span),
                        )
                    } else {
                        rv.val
                    }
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
        let (param_tys, ret_ty, variadic) = self.ml.lower_func_sig(callee_rv.c_ty);
        let sig_ty = self.ml.intern_type(SsaType::Func {
            params: param_tys.clone(),
            ret: ret_ty,
            variadic,
        });
        let mut ssa_args = Vec::with_capacity(args.len());
        for (i, a) in args.iter().enumerate() {
            let rv = self.lower_expr_rvalue(a);
            let val = if let Some(&expected_ty) = param_tys.get(i) {
                self.cast_to_ssa(rv, rv.c_ty, expected_ty, Some(&a.span))
            } else {
                rv.val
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
            "__atomic_load_n" if !args.is_empty() => {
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
            "__atomic_store_n" if args.len() >= 2 => {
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
            "__atomic_exchange_n" | "__sync_lock_test_and_set" if args.len() >= 2 => {
                Some(self.lower_atomic_rmw(AtomicRmwOp::Xchg, args, res_c_ty, false, span))
            }
            "__atomic_fetch_add" => {
                Some(self.lower_atomic_rmw(AtomicRmwOp::Add, args, res_c_ty, false, span))
            }
            "__atomic_fetch_sub" => {
                Some(self.lower_atomic_rmw(AtomicRmwOp::Sub, args, res_c_ty, false, span))
            }
            "__atomic_fetch_and" => {
                Some(self.lower_atomic_rmw(AtomicRmwOp::And, args, res_c_ty, false, span))
            }
            "__atomic_fetch_or" => {
                Some(self.lower_atomic_rmw(AtomicRmwOp::Or, args, res_c_ty, false, span))
            }
            "__atomic_fetch_xor" => {
                Some(self.lower_atomic_rmw(AtomicRmwOp::Xor, args, res_c_ty, false, span))
            }
            "__atomic_add_fetch" => {
                Some(self.lower_atomic_rmw(AtomicRmwOp::Add, args, res_c_ty, true, span))
            }
            "__atomic_sub_fetch" => {
                Some(self.lower_atomic_rmw(AtomicRmwOp::Sub, args, res_c_ty, true, span))
            }
            "__atomic_and_fetch" => {
                Some(self.lower_atomic_rmw(AtomicRmwOp::And, args, res_c_ty, true, span))
            }
            "__atomic_or_fetch" => {
                Some(self.lower_atomic_rmw(AtomicRmwOp::Or, args, res_c_ty, true, span))
            }
            "__atomic_xor_fetch" => {
                Some(self.lower_atomic_rmw(AtomicRmwOp::Xor, args, res_c_ty, true, span))
            }
            "__sync_fetch_and_add" => {
                Some(self.lower_atomic_rmw(AtomicRmwOp::Add, args, res_c_ty, false, span))
            }
            "__sync_fetch_and_sub" => {
                Some(self.lower_atomic_rmw(AtomicRmwOp::Sub, args, res_c_ty, false, span))
            }
            "__sync_fetch_and_and" => {
                Some(self.lower_atomic_rmw(AtomicRmwOp::And, args, res_c_ty, false, span))
            }
            "__sync_fetch_and_or" => {
                Some(self.lower_atomic_rmw(AtomicRmwOp::Or, args, res_c_ty, false, span))
            }
            "__sync_fetch_and_xor" => {
                Some(self.lower_atomic_rmw(AtomicRmwOp::Xor, args, res_c_ty, false, span))
            }
            "__sync_add_and_fetch" => {
                Some(self.lower_atomic_rmw(AtomicRmwOp::Add, args, res_c_ty, true, span))
            }
            "__sync_sub_and_fetch" => {
                Some(self.lower_atomic_rmw(AtomicRmwOp::Sub, args, res_c_ty, true, span))
            }
            "__sync_and_and_fetch" => {
                Some(self.lower_atomic_rmw(AtomicRmwOp::And, args, res_c_ty, true, span))
            }
            "__sync_or_and_fetch" => {
                Some(self.lower_atomic_rmw(AtomicRmwOp::Or, args, res_c_ty, true, span))
            }
            "__sync_xor_and_fetch" => {
                Some(self.lower_atomic_rmw(AtomicRmwOp::Xor, args, res_c_ty, true, span))
            }
            "__atomic_compare_exchange_n" if args.len() >= 3 => {
                let ptr_rv = self.lower_expr_rvalue(&args[0]);
                let ptr = self.ensure_ptr(ptr_rv, &args[0].span);
                let exp_ptr_rv = self.lower_expr_rvalue(&args[1]);
                let exp_ptr = self.ensure_ptr(exp_ptr_rv, &args[1].span);
                let val_c_ty = match self.ml.checked.types.get(ptr_rv.c_ty).kind {
                    CTypeKind::Ptr(p) => p,
                    _ => CTypeArena::INT,
                };
                let val_ssa = self.ml.lower_value_type(val_c_ty);
                let desired_rv = self.lower_expr_rvalue(&args[2]);
                let desired = self.cast_to_ssa(desired_rv, val_c_ty, val_ssa, Some(&args[2].span));
                let expected = self.emit(
                    val_ssa,
                    Inst::Load {
                        ptr: exp_ptr,
                        ty: val_ssa,
                        align: self.ml.c_alignof(val_c_ty),
                        volatile: false,
                        atomic: None,
                    },
                    Some(span),
                );
                let succ = self.eval_ordering(args.get(4));
                let fail = clamp_cmpxchg_failure(succ, self.eval_ordering(args.get(5)));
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
                self.emit(
                    SsaTypeTable::VOID,
                    Inst::Store {
                        ptr: exp_ptr,
                        val: old_val,
                        align: self.ml.c_alignof(val_c_ty),
                        volatile: false,
                        atomic: None,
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
            }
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
            "__atomic_thread_fence" | "__atomic_signal_fence" | "__sync_synchronize" => {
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
            "__builtin_expect" if !args.is_empty() => {
                let v = self.lower_expr_rvalue(&args[0]);
                if let Some(exp) = args.get(1) {
                    let _ = self.lower_expr_rvalue(exp);
                }
                Some(v)
            }
            "__builtin_constant_p" if !args.is_empty() => {
                let is_const = self
                    .ml
                    .checked
                    .const_values
                    .contains_key(&(args[0].expr_id as u32));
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
            "__builtin_alloca" => {
                if let Some(a) = args.first() {
                    let _ = self.lower_expr_rvalue(a);
                }
                let ptr = self.emit(
                    SsaTypeTable::PTR,
                    Inst::Alloca {
                        ty: SsaTypeTable::I8,
                        align: 16,
                        count: None,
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
                        allow_overlap: false,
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
            "__builtin_va_start" | "__builtin_va_end" | "__builtin_prefetch"
            | "__builtin_assume" => {
                for a in args {
                    let _ = self.lower_expr_rvalue(a);
                }
                Some(void_rv(self))
            }
            "__builtin_va_copy" if args.len() >= 2 => {
                let dst_lv = self.try_lower_lvalue(&args[0]);
                let src_lv = self.try_lower_lvalue(&args[1]);
                if let (Some(dl), Some(sl)) = (dst_lv, src_lv) {
                    let sz = self.ml.c_sizeof(CTypeArena::VA_LIST).max(8);
                    let len_v = self.emit_const_int(SsaTypeTable::I64, u128::from(sz), Some(span));
                    self.emit(
                        SsaTypeTable::VOID,
                        Inst::Memcpy {
                            dst: dl.ptr,
                            src: sl.ptr,
                            len: len_v,
                            volatile: false,
                            allow_overlap: false,
                        },
                        Some(span),
                    );
                }
                Some(void_rv(self))
            }
            "__builtin_add_overflow" | "__builtin_sub_overflow" | "__builtin_mul_overflow"
                if args.len() >= 3 =>
            {
                let a = self.lower_expr_rvalue(&args[0]);
                let b = self.lower_expr_rvalue(&args[1]);
                let rp = self.lower_expr_rvalue(&args[2]);
                let out_ptr = self.ensure_ptr(rp, &args[2].span);
                let out_c = match self.ml.checked.types.get(rp.c_ty).kind {
                    CTypeKind::Ptr(p) => p,
                    _ => CTypeArena::INT,
                };
                let out_ssa = self.ml.lower_value_type(out_c);
                let signed = self.ml.c_is_signed(out_c);
                let av = self.cast_to_ssa(a, out_c, out_ssa, Some(&args[0].span));
                let bv = self.cast_to_ssa(b, out_c, out_ssa, Some(&args[1].span));
                let bop = match name {
                    "__builtin_add_overflow" => BinOp::Add,
                    "__builtin_sub_overflow" => BinOp::Sub,
                    _ => BinOp::Mul,
                };
                let res = self.emit(
                    out_ssa,
                    Inst::BinOp {
                        op: bop,
                        lhs: av,
                        rhs: bv,
                    },
                    Some(span),
                );
                self.emit(
                    SsaTypeTable::VOID,
                    Inst::Store {
                        ptr: out_ptr,
                        val: res,
                        align: self.ml.c_alignof(out_c),
                        volatile: false,
                        atomic: None,
                    },
                    Some(span),
                );
                // Compute overflow flag in I1.
                let zero = self.emit_const_int(out_ssa, 0, Some(span));
                let ovf_i1 = if bop == BinOp::Add && signed {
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
                    let one = self.emit_const_int(SsaTypeTable::I1, 1, Some(span));
                    let eq_flag = self.emit(
                        SsaTypeTable::I1,
                        Inst::BinOp {
                            op: BinOp::Xor,
                            lhs: b_neg,
                            rhs: r_lt_a,
                        },
                        Some(span),
                    );
                    self.emit(
                        SsaTypeTable::I1,
                        Inst::BinOp {
                            op: BinOp::Xor,
                            lhs: eq_flag,
                            rhs: one,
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
                } else if bop == BinOp::Sub && signed {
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
                            op: if signed { BinOp::SDiv } else { BinOp::UDiv },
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
                let out = self.emit(
                    SsaTypeTable::I8,
                    Inst::ZExt {
                        val: ovf_i1,
                        to: SsaTypeTable::I8,
                    },
                    Some(span),
                );
                Some(RValue {
                    val: out,
                    c_ty: CTypeArena::BOOL,
                    ssa_ty: SsaTypeTable::I8,
                })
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
                let v = self.cast_int(rv.val, rv.ssa_ty, ty, false, Some(span));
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
        let rhs_rv = self.lower_expr_rvalue(&args[1]);
        let rhs = self.cast_to_ssa(rhs_rv, val_c_ty, val_ssa, Some(&args[1].span));
        let ord = self.eval_ordering(args.get(2));
        let old = self.emit(
            val_ssa,
            Inst::AtomicRmw {
                op,
                ptr,
                val: rhs,
                ordering: ord,
            },
            Some(span),
        );
        let out = if return_new {
            let bop = match op {
                AtomicRmwOp::Add => BinOp::Add,
                AtomicRmwOp::Sub => BinOp::Sub,
                AtomicRmwOp::And => BinOp::And,
                AtomicRmwOp::Or => BinOp::Or,
                AtomicRmwOp::Xor => BinOp::Xor,
                _ => {
                    return RValue {
                        val: rhs,
                        c_ty: val_c_ty,
                        ssa_ty: val_ssa,
                    };
                }
            };
            self.emit(
                val_ssa,
                Inst::BinOp {
                    op: bop,
                    lhs: old,
                    rhs,
                },
                Some(span),
            )
        } else {
            old
        };
        RValue {
            val: out,
            c_ty: val_c_ty,
            ssa_ty: val_ssa,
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

    fn lower_asm_stmt(&mut self, asm: &AsmStmt) {
        if asm.template.trim().is_empty() && !asm.is_goto {
            // Empty compiler barrier like `asm volatile("" ::: "memory")`.
            self.emit(
                SsaTypeTable::VOID,
                Inst::Fence {
                    ordering: AtomicOrdering::AcqRel,
                },
                Some(&asm.span),
            );
            return;
        }
        let template = if asm.template.trim().is_empty() {
            "nop".to_owned()
        } else {
            asm.template.clone()
        };

        let mut constraints: Vec<String> = Vec::new();
        let mut out_lvs: Vec<Option<LValue>> = Vec::new();
        let mut out_tys: Vec<SsaTypeId> = Vec::new();
        for out in &asm.outputs {
            constraints.push(out.constraint.clone());
            let lv = self.try_lower_lvalue(&out.expr);
            let ty = self
                .ml
                .lower_value_type(self.ml.checked.expr_type(out.expr.expr_id));
            out_tys.push(ty);
            out_lvs.push(lv);
        }

        let mut args = Vec::new();
        let mut arg_types = Vec::new();
        for inp in &asm.inputs {
            constraints.push(inp.constraint.clone());
            let rv = self.lower_expr_rvalue(&inp.expr);
            args.push(rv.val);
            arg_types.push(rv.ssa_ty);
        }
        for clob in &asm.clobbers {
            constraints.push(format!("~{{{clob}}}"));
        }

        let payload = InlineAsmPayload {
            template,
            constraints: constraints.join(","),
            args,
            arg_types,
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
                .map(|lbl| self.get_or_create_label(lbl))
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
            return;
        }

        let res = self.emit(ret_ty, Inst::InlineAsm(payload), Some(&asm.span));
        if out_lvs.len() == 1 {
            if let Some(lv) = &out_lvs[0] {
                self.emit(
                    SsaTypeTable::VOID,
                    Inst::Store {
                        ptr: lv.ptr,
                        val: res,
                        align: lv.align,
                        volatile: lv.is_volatile,
                        atomic: None,
                    },
                    Some(&asm.span),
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
                        Some(&asm.span),
                    );
                    self.emit(
                        SsaTypeTable::VOID,
                        Inst::Store {
                            ptr: lv.ptr,
                            val: ev,
                            align: lv.align,
                            volatile: lv.is_volatile,
                            atomic: None,
                        },
                        Some(&asm.span),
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
        let slot = self.emit_entry_alloca(comp_ssa, 8);
        let elem_ssa = match self.ml.type_cache.get(comp_ssa) {
            Some(SsaType::Struct { fields, .. }) => fields[0],
            _ => SsaTypeTable::F64,
        };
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
                align: if elem_ssa == SsaTypeTable::F32 { 4 } else { 8 },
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
                align: if elem_ssa == SsaTypeTable::F32 { 4 } else { 8 },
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
                align: if elem_ssa == SsaTypeTable::F32 { 4 } else { 8 },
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
        if rv.ssa_ty == dst_ssa {
            return rv.val;
        }
        let dummy_span = SourceSpan {
            file: String::new(),
            start: 0,
            end: 0,
        };
        let sp = span.unwrap_or(&dummy_span);

        // Complex <-> real / int / complex conversions.
        if self.ml.c_is_complex(dst_c_ty)
            && matches!(self.ml.type_cache.get(dst_ssa), Some(SsaType::Struct { fields, .. }) if fields.len() == 2)
        {
            let elem_c = self.ml.complex_elem_c_ty(dst_c_ty);
            let elem_ssa = self.ml.lower_value_type(elem_c);
            if self.ml.c_is_complex(rv.c_ty) {
                let (re, im, src_et) = self.extract_complex(rv.val, rv.ssa_ty, sp);
                let cre = self.cast_float_or_int(re, src_et, elem_ssa, false, sp);
                let cim = self.cast_float_or_int(im, src_et, elem_ssa, false, sp);
                return self.make_complex(dst_ssa, cre, cim, sp);
            }
            let re = self.cast_float_or_int(
                rv.val,
                rv.ssa_ty,
                elem_ssa,
                self.ml.c_is_signed(rv.c_ty),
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
            return self.cast_float_or_int(re, src_et, dst_ssa, self.ml.c_is_signed(dst_c_ty), sp);
        }

        // _Bool normalization (non-zero -> 1, zero -> 0).
        if matches!(self.ml.checked.types.get(dst_c_ty).kind, CTypeKind::Bool)
            && dst_ssa == SsaTypeTable::I8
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
            let src_w = if rv.ssa_ty == SsaTypeTable::F32 {
                32
            } else {
                64
            };
            let dst_w = if dst_ssa == SsaTypeTable::F32 { 32 } else { 64 };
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
        span: &SourceSpan,
    ) -> ValueId {
        if src_ssa == dst_ssa {
            return val;
        }
        let src_f = self.ml.type_cache.is_float(src_ssa);
        let dst_f = self.ml.type_cache.is_float(dst_ssa);
        if src_f && dst_f {
            let op = if dst_ssa == SsaTypeTable::F64 {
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
            self.emit(
                dst_ssa,
                Inst::FpCast {
                    op: FpCastOp::FpToSI,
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

fn encode_c_string_bytes(bytes: &[u8], prefix: StringPrefix, types: &CTypeArena) -> Vec<u8> {
    match prefix {
        StringPrefix::None | StringPrefix::U8 => {
            let mut out = bytes.to_vec();
            out.push(0);
            out
        }
        StringPrefix::U16 => {
            let mut out = Vec::with_capacity((bytes.len() + 1) * 2);
            for &b in bytes {
                out.extend_from_slice(&u16::from(b).to_le_bytes());
            }
            out.extend_from_slice(&0u16.to_le_bytes());
            out
        }
        StringPrefix::U32 => {
            let mut out = Vec::with_capacity((bytes.len() + 1) * 4);
            for &b in bytes {
                out.extend_from_slice(&u32::from(b).to_le_bytes());
            }
            out.extend_from_slice(&0u32.to_le_bytes());
            out
        }
        StringPrefix::L => {
            if types.short_wchar {
                let mut out = Vec::with_capacity((bytes.len() + 1) * 2);
                for &b in bytes {
                    out.extend_from_slice(&u16::from(b).to_le_bytes());
                }
                out.extend_from_slice(&0u16.to_le_bytes());
                out
            } else {
                let mut out = Vec::with_capacity((bytes.len() + 1) * 4);
                for &b in bytes {
                    out.extend_from_slice(&u32::from(b).to_le_bytes());
                }
                out.extend_from_slice(&0u32.to_le_bytes());
                out
            }
        }
    }
}

fn write_bitfield_const(buf: &mut [u8], byte_off: usize, bit_off: u32, width: u32, val: u128) {
    let w = width.min(64) as usize;
    let mask = if w >= 64 { u64::MAX } else { (1u64 << w) - 1 };
    let v = (val as u64) & mask;
    for i in 0..w {
        let bit_pos = bit_off as usize + i;
        let b_idx = byte_off + bit_pos / 8;
        let b_bit = bit_pos % 8;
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
) {
    if byte_off >= buf.len() {
        return;
    }
    let avail = buf.len() - byte_off;
    let n = size.min(avail);
    if types.is_float(c_ty) {
        let f = cv.as_f64();
        let bytes: Vec<u8> = if n == 4 {
            (f as f32).to_le_bytes().to_vec()
        } else {
            f.to_le_bytes().to_vec()
        };
        let copy_n = n.min(bytes.len());
        buf[byte_off..byte_off + copy_n].copy_from_slice(&bytes[..copy_n]);
    } else {
        let v = cv.as_u128().unwrap_or(0);
        let bytes = v.to_le_bytes();
        let copy_n = n.min(bytes.len());
        buf[byte_off..byte_off + copy_n].copy_from_slice(&bytes[..copy_n]);
    }
}
