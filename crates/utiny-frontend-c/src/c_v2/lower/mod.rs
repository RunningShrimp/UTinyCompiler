//! C11/C23/GNU11 to orthogonal SSA IR v3 (`SsaModule<Verified>`) lowering.
//!
//! Purely `TargetSpec`-driven, deterministic (`BTreeMap`/`BTreeSet` only),
//! safe Rust only, explicit imports, and zero host-target conditional code.
//! Every emitted module is verified through [`verify_ssa`] before returning
//! `Some(SsaModule<Verified>)`.

mod const_eval;
mod expr;
pub(crate) mod global_init;
mod stmt;
mod ubsan;

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use utiny_base::diagnostic::{DiagnosticLimits, SourceSpan};
use utiny_base::diagnostic_bag::DiagnosticBag;
use utiny_frontend_kit::TargetSpec;
use utiny_frontend_kit::diag::type_error;
use utiny_ir::ssa::{
    CallingConv, DebugLoc, DebugSubprogram, FieldLayout, FuncBuilder, FuncId, GlobalData, GlobalId,
    GlobalInit, InlineHint, Inst, Linkage, ScalarAbiKind, SsaModule, SsaModuleBuilder, SsaType,
    SsaTypeTable, SymbolRef, SymbolVisibility, Term, TypeId as SsaTypeId, TypeLayout, ValueId,
    Verified, verify_ssa,
};

use crate::c_v2::sema::{CheckedUnit, SymbolId, SymbolKind, SymbolStorage, Visibility};
use crate::c_v2::span::{CSpan, FileId};
use crate::c_v2::types::{CTypeArena, CTypeKind, RecordId, TypeId as CTypeId};
use crate::c_v2::{
    Expr, ExprKind, ExternalDecl, FuncDef, Initializer, RecordKind, StorageClass, StringLit,
    StringPrefix, TranslationUnit,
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
    pub ubsan: bool,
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
    /// Base `(ptr, record_c_ty, align)` pointers traversed via `.`/`->`, checked
    /// only on actual load/store (never on `&p->f` or `sizeof(*p)`).
    member_bases: Vec<(ValueId, CTypeId, u32)>,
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
pub(super) enum TypedefVlaInfo {
    NonVla,
    ArrayDims(Vec<ValueId>),
    PointeeDims(Vec<ValueId>),
}

#[derive(Debug, Clone)]
struct CleanupScope {
    is_loop: bool,
    is_switch: bool,
    /// `(ptr_to_var, cleanup_fn_name)` executed in LIFO order.
    items: Vec<(ValueId, String)>,
    /// Per-VLA entry-block `ptr` slots holding `@llvm.stacksave.p0()`, restored in LIFO order.
    vla_save_slots: Vec<ValueId>,
    /// Pre-scanned direct runtime-VLA declaration symbol -> index in `vla_save_slots`.
    vla_slot_by_sym: BTreeMap<SymbolId, usize>,
    /// Runtime dimensions evaluated at `typedef` declaration sites in this scope (with `NonVla` tombstones).
    typedef_vla_dims: BTreeMap<String, TypedefVlaInfo>,
}

impl CleanupScope {
    pub(super) fn new(is_loop: bool, is_switch: bool) -> Self {
        Self {
            is_loop,
            is_switch,
            items: Vec::new(),
            vla_save_slots: Vec::new(),
            vla_slot_by_sym: BTreeMap::new(),
            typedef_vla_dims: BTreeMap::new(),
        }
    }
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
    span: CSpan,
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
    inline_hint: InlineHint,
    is_constructor: bool,
    is_destructor: bool,
    is_elidable_inline: bool,
    def: Option<&'a FuncDef>,
    span: CSpan,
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
    deferred_globals: Vec<(GlobalId, CTypeId, Option<&'a Initializer>, CSpan)>,
    next_str_id: u32,
    next_static_id: u32,
    record_ssa_types: BTreeMap<RecordId, SsaTypeId>,
    abi_layouts: BTreeMap<SsaTypeId, TypeLayout>,
    /// Pending `GlobalData` updates collected before finishing module.
    pending_global_inits: Vec<(GlobalId, SsaTypeId, GlobalInit)>,
    /// Diagnostics emitted during lowering (e.g. non-static global initializer offsets).
    diagnostics: DiagnosticBag,
    /// Per-module UBSan metadata deduplication state.
    ubsan: ubsan::UbsanState,
    /// Label-address tags active while lowering a function-local `static` initializer.
    active_label_tags: Option<BTreeMap<String, u64>>,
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
            abi_layouts: BTreeMap::new(),
            pending_global_inits: Vec::new(),
            diagnostics: DiagnosticBag::new(DiagnosticLimits::default()),
            ubsan: ubsan::UbsanState::new(),
            active_label_tags: None,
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

    /// True only when an array type itself (without crossing a pointer) has a runtime VLA bound.
    fn array_has_runtime_dim(&self, mut c_ty: CTypeId) -> bool {
        loop {
            match self.checked.types.get(c_ty).kind {
                CTypeKind::Array { elem, len } => {
                    if len.is_none() {
                        return true;
                    }
                    c_ty = elem;
                }
                _ => return false,
            }
        }
    }

    /// True when a pointer (or array of pointers) points to a runtime VLA array type.
    fn ptr_pointee_has_runtime_dim(&self, mut c_ty: CTypeId) -> bool {
        let mut crossed_ptr = false;
        loop {
            match self.checked.types.get(c_ty).kind {
                CTypeKind::Array { elem, len } => {
                    if crossed_ptr && len.is_none() {
                        return true;
                    }
                    c_ty = elem;
                }
                CTypeKind::Ptr(p) => {
                    crossed_ptr = true;
                    c_ty = p;
                }
                _ => return false,
            }
        }
    }

    fn innermost_array_elem_ty(&self, mut c_ty: CTypeId) -> CTypeId {
        loop {
            match self.checked.types.get(c_ty).kind {
                CTypeKind::Array { elem, .. } => c_ty = elem,
                _ => return c_ty,
            }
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
            CTypeKind::OpaqueBuiltin(name) => {
                self.diagnostics.push_boxed(type_error(
                    "E-C-TYPE",
                    format!("cannot lower opaque builtin type `{name}` to native SSA IR"),
                    SourceSpan {
                        file: self
                            .config
                            .source_file
                            .clone()
                            .unwrap_or_else(|| "<builtin>".to_owned()),
                        start: 0,
                        end: 0,
                    },
                    "use AArch64 NEON/SVE builtin types only in typedefs or unused prototypes",
                ));
                SsaTypeTable::VOID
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
            let mut fields = Vec::new();
            if rec.size <= 32 && !self.flatten_record_layout(rid, 0, &mut fields) {
                fields.clear();
            }
            let layout = TypeLayout {
                size: rec.size,
                align: rec.align.max(1),
                fields,
            };
            let byte_arr = self.intern_type(SsaType::Array {
                elem: SsaTypeTable::I8,
                len: rec.size,
            });
            let ssa_ty = self.intern_type(SsaType::Struct {
                name: Some(canonical_abi_rec_name(&layout)),
                fields: vec![byte_arr],
                packed: true,
            });
            self.abi_layouts.insert(ssa_ty, layout);
            ssa_ty
        };
        self.record_ssa_types.insert(rid, res);
        res
    }

    fn contains_abi_layout(&self, ty: SsaTypeId) -> bool {
        if self.abi_layouts.contains_key(&ty) {
            return true;
        }
        match self.type_cache.get(ty) {
            Some(SsaType::Array { elem, .. }) => self.contains_abi_layout(*elem),
            Some(SsaType::Struct { fields, .. }) => {
                fields.iter().any(|&f| self.contains_abi_layout(f))
            }
            _ => false,
        }
    }

    fn flatten_c_type_layout(
        &self,
        c_ty: CTypeId,
        base_offset: u64,
        out: &mut Vec<FieldLayout>,
    ) -> bool {
        if out.len() > 128 {
            return false;
        }
        let kind = self.checked.types.get(c_ty).kind.clone();
        match kind {
            CTypeKind::Void | CTypeKind::Func { .. } | CTypeKind::Error => true,
            CTypeKind::Bool | CTypeKind::Char | CTypeKind::SChar | CTypeKind::UChar => {
                push_unique_field(
                    out,
                    FieldLayout {
                        offset: base_offset,
                        size: 1,
                        kind: ScalarAbiKind::Int(8),
                    },
                );
                true
            }
            CTypeKind::Short | CTypeKind::UShort => {
                push_unique_field(
                    out,
                    FieldLayout {
                        offset: base_offset,
                        size: 2,
                        kind: ScalarAbiKind::Int(16),
                    },
                );
                true
            }
            CTypeKind::Int | CTypeKind::UInt => {
                push_unique_field(
                    out,
                    FieldLayout {
                        offset: base_offset,
                        size: 4,
                        kind: ScalarAbiKind::Int(32),
                    },
                );
                true
            }
            CTypeKind::Long | CTypeKind::ULong => {
                let sz = u64::from(self.config.target.pointer_width).clamp(4, 8);
                push_unique_field(
                    out,
                    FieldLayout {
                        offset: base_offset,
                        size: sz,
                        kind: ScalarAbiKind::Int((sz * 8) as u16),
                    },
                );
                true
            }
            CTypeKind::LLong | CTypeKind::ULLong => {
                push_unique_field(
                    out,
                    FieldLayout {
                        offset: base_offset,
                        size: 8,
                        kind: ScalarAbiKind::Int(64),
                    },
                );
                true
            }
            CTypeKind::Int128 | CTypeKind::UInt128 => {
                push_unique_field(
                    out,
                    FieldLayout {
                        offset: base_offset,
                        size: 16,
                        kind: ScalarAbiKind::Int(128),
                    },
                );
                true
            }
            CTypeKind::BitInt { bits, .. } => {
                let sz = self.c_sizeof(c_ty).max(1);
                push_unique_field(
                    out,
                    FieldLayout {
                        offset: base_offset,
                        size: sz,
                        kind: ScalarAbiKind::Int(bits.clamp(1, 128) as u16),
                    },
                );
                true
            }
            CTypeKind::Float => {
                push_unique_field(
                    out,
                    FieldLayout {
                        offset: base_offset,
                        size: 4,
                        kind: ScalarAbiKind::Float(32),
                    },
                );
                true
            }
            CTypeKind::Double => {
                push_unique_field(
                    out,
                    FieldLayout {
                        offset: base_offset,
                        size: 8,
                        kind: ScalarAbiKind::Float(64),
                    },
                );
                true
            }
            CTypeKind::LongDouble => {
                let sz = self.c_sizeof(c_ty);
                let bits = if self.uses_f80() {
                    80
                } else if sz >= 16 {
                    128
                } else {
                    64
                };
                push_unique_field(
                    out,
                    FieldLayout {
                        offset: base_offset,
                        size: sz.max(8),
                        kind: ScalarAbiKind::Float(bits),
                    },
                );
                true
            }
            CTypeKind::Float128 => {
                push_unique_field(
                    out,
                    FieldLayout {
                        offset: base_offset,
                        size: 16,
                        kind: ScalarAbiKind::Float(128),
                    },
                );
                true
            }
            CTypeKind::ComplexFloat => {
                push_unique_field(
                    out,
                    FieldLayout {
                        offset: base_offset,
                        size: 4,
                        kind: ScalarAbiKind::Float(32),
                    },
                );
                push_unique_field(
                    out,
                    FieldLayout {
                        offset: base_offset + 4,
                        size: 4,
                        kind: ScalarAbiKind::Float(32),
                    },
                );
                true
            }
            CTypeKind::ComplexDouble => {
                push_unique_field(
                    out,
                    FieldLayout {
                        offset: base_offset,
                        size: 8,
                        kind: ScalarAbiKind::Float(64),
                    },
                );
                push_unique_field(
                    out,
                    FieldLayout {
                        offset: base_offset + 8,
                        size: 8,
                        kind: ScalarAbiKind::Float(64),
                    },
                );
                true
            }
            CTypeKind::ComplexLongDouble => {
                let elem_sz = self.c_sizeof(CTypeArena::LONG_DOUBLE).max(8);
                let bits = if self.uses_f80() {
                    80
                } else if elem_sz >= 16 {
                    128
                } else {
                    64
                };
                push_unique_field(
                    out,
                    FieldLayout {
                        offset: base_offset,
                        size: elem_sz,
                        kind: ScalarAbiKind::Float(bits),
                    },
                );
                push_unique_field(
                    out,
                    FieldLayout {
                        offset: base_offset + elem_sz,
                        size: elem_sz,
                        kind: ScalarAbiKind::Float(bits),
                    },
                );
                true
            }
            CTypeKind::Ptr(_) => {
                push_unique_field(
                    out,
                    FieldLayout {
                        offset: base_offset,
                        size: u64::from(self.config.target.pointer_width),
                        kind: ScalarAbiKind::Pointer,
                    },
                );
                true
            }
            CTypeKind::Enum(eid) => {
                let u = self.checked.types.enum_info(eid).underlying;
                self.flatten_c_type_layout(u, base_offset, out)
            }
            CTypeKind::VaList | CTypeKind::OpaqueBuiltin(_) => false,
            CTypeKind::Array { elem, len } => {
                let Some(n) = len else {
                    return false;
                };
                if n == 0 {
                    return true;
                }
                let stride = self.c_sizeof(elem);
                if stride == 0 {
                    return true;
                }
                if n > 64 {
                    return false;
                }
                for i in 0..n {
                    if !self.flatten_c_type_layout(elem, base_offset + i * stride, out) {
                        return false;
                    }
                }
                true
            }
            CTypeKind::Record(rid) => self.flatten_record_layout(rid, base_offset, out),
        }
    }

    fn flatten_record_layout(
        &self,
        rid: RecordId,
        base_offset: u64,
        out: &mut Vec<FieldLayout>,
    ) -> bool {
        let rec = self.checked.types.record(rid);
        if !rec.complete || rec.size == 0 {
            return true;
        }
        for f in &rec.fields {
            let f_off = if rec.kind == RecordKind::Union {
                base_offset
            } else {
                base_offset + f.byte_offset
            };
            if let Some(bw) = f.bit_width {
                // SysV64 treats unnamed bitfields (both zero and non-zero width) as NO_CLASS.
                if bw == 0 || f.name.is_none() {
                    continue;
                }
                // Emit byte-level INTEGER leaves for bitfields so packed bitfields never trigger
                // misaligned-scalar MEMORY fallback or exceed record byte bounds.
                let bit_off = u64::from(f.bit_offset.unwrap_or(0));
                let start_byte = f_off + bit_off / 8;
                let end_byte = f_off + (bit_off + u64::from(bw)).div_ceil(8);
                for byte_off in start_byte..end_byte {
                    push_unique_field(
                        out,
                        FieldLayout {
                            offset: byte_off,
                            size: 1,
                            kind: ScalarAbiKind::Int(8),
                        },
                    );
                }
            } else if !self.flatten_c_type_layout(f.ty, f_off, out) {
                return false;
            }
        }
        true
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
            if !self.type_cache.is_sized(ft) || self.contains_abi_layout(ft) {
                return false;
            }
            ssa_fields.push(ft);
        }
        let expected_offsets: Vec<u64> = fields.iter().map(|f| f.byte_offset).collect();
        self.type_cache.natural_struct_matches(
            &self.config.target,
            &ssa_fields,
            packed,
            &expected_offsets,
            c_size,
        )
    }

    fn func_sig_has_opaque_builtin(&self, c_ty: CTypeId) -> bool {
        match &self.checked.types.get(c_ty).kind {
            CTypeKind::Ptr(inner) => self.func_sig_has_opaque_builtin(*inner),
            CTypeKind::Func { ret, params, .. } => {
                self.checked.types.opaque_builtin_name(*ret).is_some()
                    || params
                        .iter()
                        .any(|p| self.checked.types.opaque_builtin_name(*p).is_some())
            }
            _ => false,
        }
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

    fn resolve_debug_loc(&self, span: &CSpan) -> Option<DebugLoc> {
        let raw_file = self.unit.files.path(span.file);
        let file = if raw_file.is_empty() {
            self.config.source_file.as_deref()?
        } else {
            raw_file
        };
        let (line, col) = self.lookup_line_col(span.file, span.start);
        Some(DebugLoc {
            file: file.to_owned(),
            line,
            column: col,
        })
    }

    fn resolve_debug_loc_source_span(&self, span: &SourceSpan) -> Option<DebugLoc> {
        let file = if span.file.is_empty() {
            self.config.source_file.as_deref()?
        } else {
            span.file.as_str()
        };
        let byte = u32::try_from(span.start).unwrap_or(u32::MAX);
        let (line, col) = self
            .unit
            .files
            .get(file)
            .map(|fid| self.lookup_line_col(fid, byte))
            .unwrap_or((1, 1));
        Some(DebugLoc {
            file: file.to_owned(),
            line,
            column: col,
        })
    }

    fn lookup_line_col(&self, file: FileId, byte: u32) -> (u32, u32) {
        if let Some(entries) = self.unit.line_map.get(file.0 as usize) {
            if !entries.is_empty() {
                let idx = match entries.binary_search_by_key(&byte, |&(b, _, _)| b) {
                    Ok(i) => i,
                    Err(i) => i.saturating_sub(1),
                };
                let (eb, line, col) = entries[idx];
                let adj_col = col.saturating_add(byte.saturating_sub(eb));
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
        if pf.inline_hint != InlineHint::None {
            self.mb.set_func_inline_hint(fid, pf.inline_hint);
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
            span: CSpan,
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
                    let sym_inline_hint = if sym.is_noinline {
                        InlineHint::NoInline
                    } else if sym.is_always_inline {
                        InlineHint::AlwaysInline
                    } else {
                        InlineHint::None
                    };
                    let (
                        prev_vis,
                        prev_used,
                        prev_noreturn,
                        prev_inline_hint,
                        prev_ctor,
                        prev_dtor,
                    ) = pending_funcs
                        .get(&name)
                        .map(|p| {
                            (
                                p.visibility,
                                p.is_used,
                                p.is_noreturn,
                                p.inline_hint,
                                p.is_constructor,
                                p.is_destructor,
                            )
                        })
                        .unwrap_or((
                            SymbolVisibility::Default,
                            false,
                            false,
                            InlineHint::None,
                            false,
                            false,
                        ));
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
                            inline_hint: prev_inline_hint.merge(sym_inline_hint),
                            is_constructor: prev_ctor || sym.is_constructor,
                            is_destructor: prev_dtor || sym.is_destructor,
                            is_elidable_inline,
                            def: Some(fdef.as_ref()),
                            span: fdef.declarator.span,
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
                                let sym_inline_hint = if sym.is_noinline {
                                    InlineHint::NoInline
                                } else if sym.is_always_inline {
                                    InlineHint::AlwaysInline
                                } else {
                                    InlineHint::None
                                };
                                sym_to_ir_name.insert(sym.name.clone(), name.clone());
                                if let Some(lbl) = &sym.asm_label {
                                    sym_to_ir_name.insert(lbl.clone(), name.clone());
                                }
                                if let Some(existing) = pending_funcs.get_mut(&name) {
                                    if existing.def.is_some() {
                                        existing.visibility = existing.visibility.merge(sym_vis);
                                        existing.is_used |= sym.is_used;
                                        existing.is_noreturn |= sym.is_noreturn;
                                        existing.inline_hint =
                                            existing.inline_hint.merge(sym_inline_hint);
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
                                            span: init_decl.span,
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
                                        existing.inline_hint =
                                            existing.inline_hint.merge(sym_inline_hint);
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
                                                inline_hint: sym_inline_hint,
                                                is_constructor: sym.is_constructor,
                                                is_destructor: sym.is_destructor,
                                                is_elidable_inline: false,
                                                def: None,
                                                span: init_decl.span,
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
                                    existing.inline_hint =
                                        existing.inline_hint.merge(sym_inline_hint);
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
                                            inline_hint: sym_inline_hint,
                                            is_constructor: sym.is_constructor,
                                            is_destructor: sym.is_destructor,
                                            is_elidable_inline: false,
                                            def: None,
                                            span: init_decl.span,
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
                                            span: init_decl.span,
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
                                                span: init_decl.span,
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
                                            span: init_decl.span,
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
                span: Some(self.unit.files.to_source_span(pg.span)),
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
                self.deferred_globals.push((gid, pg.c_ty, pg.init, pg.span));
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
            let is_referenced = pf
                .sym_id
                .and_then(|sid| self.checked.symbols.get(sid.0 as usize))
                .is_some_and(|s| s.referenced);
            if pf.def.is_none()
                && !pf.is_used
                && !is_referenced
                && !alias_targets.contains(&pf.name)
                && !module_asm_tokens.contains(&pf.name)
                && !module_asm_tokens.contains(&pf.orig_name)
                && self.func_sig_has_opaque_builtin(pf.func_ty)
            {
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
                    span: Some(self.unit.files.to_source_span(pa.span)),
                });
                if pa.linkage != Linkage::Internal && pa.visibility != SymbolVisibility::Default {
                    module.set_alias_visibility(pa.name.clone(), pa.visibility);
                }
            }
        }
        module.data_mut().abi_layouts = self.abi_layouts;
        (module, self.diagnostics)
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
        if pf.inline_hint != InlineHint::None {
            fb.set_inline_hint(pf.inline_hint);
        }
        let raw_dbg_file = self.unit.files.path(pf.span.file);
        let dbg_file = if raw_dbg_file.is_empty() {
            self.config
                .source_file
                .clone()
                .unwrap_or_else(|| "<input>".to_owned())
        } else {
            raw_dbg_file.to_owned()
        };
        let (dbg_line, _) = self.lookup_line_col(pf.span.file, pf.span.start);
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
            sym_vla_dims: BTreeMap::new(),
            val_vla_dims: BTreeMap::new(),
            sym_vla_pointee_dims: BTreeMap::new(),
            val_vla_pointee_dims: BTreeMap::new(),
            next_bb_id: 0,
            next_label_tag: 1,
            entry_allocas: BTreeSet::new(),
            goto_expr_hub: None,
        };

        // Pre-scan labels so forward `goto` and `asm goto` have valid BlockIds immediately.
        fl.prescan_labels(&fdef.body);

        let fn_params_ast = fdef.declarator.derived.iter().find_map(|d| match d {
            crate::c_v2::DerivedDecl::Func(plist) => Some(&plist.params),
            _ => None,
        });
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
            let param_cspan = fn_params_ast
                .and_then(|ps| ps.get(i))
                .map(|p| p.span)
                .unwrap_or(pf.span);
            let loc = fl.ml.resolve_debug_loc_source_span(&sym.span);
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
            if matches!(fl.ml.checked.types.get(param_c_ty).kind, CTypeKind::Ptr(_))
                && fl.ml.ptr_pointee_has_runtime_dim(param_c_ty)
            {
                if let Some(derived) = fn_params_ast
                    .and_then(|ps| ps.get(i))
                    .and_then(|p| p.declarator.as_ref())
                    .map(|d| d.derived.as_slice())
                {
                    let (dims, _) =
                        fl.lower_vla_pointee_dims(derived, param_c_ty, true, &param_cspan);
                    if !dims.is_empty() {
                        fl.sym_vla_pointee_dims.insert(sid, dims.clone());
                        fl.val_vla_pointee_dims.insert(slot, dims);
                    }
                }
            }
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
        fl.finalize_goto_expr_hub();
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
    sym_vla_dims: BTreeMap<SymbolId, Vec<ValueId>>,
    val_vla_dims: BTreeMap<ValueId, Vec<ValueId>>,
    sym_vla_pointee_dims: BTreeMap<SymbolId, Vec<ValueId>>,
    val_vla_pointee_dims: BTreeMap<ValueId, Vec<ValueId>>,
    next_bb_id: u32,
    next_label_tag: u64,
    entry_allocas: BTreeSet<ValueId>,
    goto_expr_hub: Option<(ValueId, BlockIdAlias)>,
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

    fn emit(&mut self, ty: SsaTypeId, inst: Inst, span: Option<&CSpan>) -> ValueId {
        self.ensure_open_block();
        let debug_loc = span.and_then(|s| self.ml.resolve_debug_loc(s));
        let src_span = span.map(|s| self.ml.unit.files.to_source_span(*s));
        self.fb
            .emit_with_loc(self.cur_bb, ty, inst, src_span, debug_loc)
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
        let ptr = self.fb.emit(
            self.entry_bb,
            SsaTypeTable::PTR,
            Inst::Alloca {
                ty: safe_ty,
                align: safe_align,
                count: None,
            },
        );
        self.entry_allocas.insert(ptr);
        ptr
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

    fn emit_const_int(&mut self, ty: SsaTypeId, value: u128, span: Option<&CSpan>) -> ValueId {
        let bits = self.ml.type_cache.int_bits(ty).unwrap_or(32);
        let masked = mask_to_bits(bits, value);
        self.emit(ty, Inst::ConstInt { ty, value: masked }, span)
    }

    fn emit_zero_val(&mut self, ty: SsaTypeId, span: Option<&CSpan>) -> ValueId {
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

    pub(super) fn alloc_vla_save_slot(&mut self) -> ValueId {
        let ptr_align = self.ml.c_alignof(CTypeArena::VOID_PTR);
        let slot = self.emit_entry_alloca(SsaTypeTable::PTR, ptr_align);
        let null_v = self
            .fb
            .emit(self.entry_bb, SsaTypeTable::PTR, Inst::ConstNull);
        self.fb.emit(
            self.entry_bb,
            SsaTypeTable::VOID,
            Inst::Store {
                ptr: slot,
                val: null_v,
                align: ptr_align,
                volatile: false,
                atomic: None,
            },
        );
        slot
    }

    pub(super) fn lower_vla_array_dims(
        &mut self,
        derived: &[crate::c_v2::DerivedDecl],
        mut cur_c_ty: CTypeId,
        span: &CSpan,
    ) -> (Vec<ValueId>, CTypeId) {
        let mut dims = Vec::new();
        for step in derived {
            let crate::c_v2::DerivedDecl::Array(arr) = step else {
                break;
            };
            let const_len = match self.ml.checked.types.get(cur_c_ty).kind {
                CTypeKind::Array { elem, len } => {
                    cur_c_ty = elem;
                    len
                }
                _ => None,
            };
            let dim_v = if let Some(c) = const_len {
                self.emit_const_int(SsaTypeTable::I64, u128::from(c), Some(span))
            } else if let Some(sz_expr) = &arr.size {
                if let Some(cv) = self.ml.eval_const_expr(sz_expr).and_then(|v| v.as_u64()) {
                    self.emit_const_int(SsaTypeTable::I64, u128::from(cv), Some(&sz_expr.span))
                } else {
                    let rv = self.lower_expr_rvalue(sz_expr);
                    self.cast_int(
                        rv.val,
                        rv.ssa_ty,
                        SsaTypeTable::I64,
                        self.ml.c_is_signed(rv.c_ty),
                        Some(&sz_expr.span),
                    )
                }
            } else {
                self.emit_const_int(SsaTypeTable::I64, 0, Some(span))
            };
            dims.push(dim_v);
        }
        (dims, cur_c_ty)
    }

    pub(super) fn lower_vla_pointee_dims(
        &mut self,
        derived: &[crate::c_v2::DerivedDecl],
        mut ty_with_ptr: CTypeId,
        is_param: bool,
        span: &CSpan,
    ) -> (Vec<ValueId>, CTypeId) {
        // Skip outer Array layers (e.g. `int (*a[3])[n]`), then skip Ptr layers to reach the pointee Array.
        while let CTypeKind::Array { elem, .. } = self.ml.checked.types.get(ty_with_ptr).kind {
            ty_with_ptr = elem;
        }
        while let CTypeKind::Ptr(p) = self.ml.checked.types.get(ty_with_ptr).kind {
            ty_with_ptr = p;
        }
        let start = if is_param {
            match derived.first() {
                Some(crate::c_v2::DerivedDecl::Array(_)) => derived[1..]
                    .iter()
                    .position(|s| !matches!(s, crate::c_v2::DerivedDecl::Pointer(..)))
                    .map(|off| 1 + off)
                    .unwrap_or(derived.len()),
                Some(crate::c_v2::DerivedDecl::Pointer(..)) => derived
                    .iter()
                    .position(|s| !matches!(s, crate::c_v2::DerivedDecl::Pointer(..)))
                    .unwrap_or(derived.len()),
                _ => derived.len(),
            }
        } else {
            let after_outer_arrays = derived
                .iter()
                .position(|s| !matches!(s, crate::c_v2::DerivedDecl::Array(_)))
                .unwrap_or(derived.len());
            if matches!(
                derived.get(after_outer_arrays),
                Some(crate::c_v2::DerivedDecl::Pointer(..))
            ) {
                derived[after_outer_arrays..]
                    .iter()
                    .position(|s| !matches!(s, crate::c_v2::DerivedDecl::Pointer(..)))
                    .map(|off| after_outer_arrays + off)
                    .unwrap_or(derived.len())
            } else {
                // No `Pointer` step in `derived` (e.g. `RowPtr a[3]` / `RowPtr b[m]`):
                // pointee dims come exclusively from the typedef in `specs`.
                derived.len()
            }
        };
        self.lower_vla_array_dims(&derived[start..], ty_with_ptr, span)
    }

    pub(super) fn lookup_typedef_vla_info(
        &self,
        specs: &crate::c_v2::DeclSpecs,
    ) -> Option<TypedefVlaInfo> {
        for ts in &specs.type_specs {
            if let crate::c_v2::TypeSpec::TypedefName(name) = ts {
                for scope in self.cleanup_stack.iter().rev() {
                    if let Some(info) = scope.typedef_vla_dims.get(name) {
                        return Some(info.clone());
                    }
                }
            }
        }
        None
    }

    pub(super) fn lookup_typedef_array_vla_dims(
        &self,
        specs: &crate::c_v2::DeclSpecs,
    ) -> Option<Vec<ValueId>> {
        match self.lookup_typedef_vla_info(specs) {
            Some(TypedefVlaInfo::ArrayDims(dims)) => Some(dims),
            _ => None,
        }
    }

    pub(super) fn lookup_typedef_pointee_vla_dims(
        &self,
        specs: &crate::c_v2::DeclSpecs,
    ) -> Option<Vec<ValueId>> {
        match self.lookup_typedef_vla_info(specs) {
            Some(TypedefVlaInfo::ArrayDims(dims) | TypedefVlaInfo::PointeeDims(dims)) => Some(dims),
            _ => None,
        }
    }

    fn append_const_array_dims(
        &mut self,
        dims: &mut Vec<ValueId>,
        mut rem_ty: CTypeId,
        span: &CSpan,
    ) {
        while let CTypeKind::Array { elem, len: Some(c) } = self.ml.checked.types.get(rem_ty).kind {
            let dim_v = self.emit_const_int(SsaTypeTable::I64, u128::from(c), Some(span));
            dims.push(dim_v);
            rem_ty = elem;
        }
    }

    pub(super) fn resolve_vla_decl_dims(
        &mut self,
        specs: &crate::c_v2::DeclSpecs,
        derived: &[crate::c_v2::DerivedDecl],
        cur_c_ty: CTypeId,
        span: &CSpan,
    ) -> Vec<ValueId> {
        let (mut dims, rem_ty) = self.lower_vla_array_dims(derived, cur_c_ty, span);
        if let Some(td_dims) = self.lookup_typedef_array_vla_dims(specs) {
            dims.extend(td_dims);
        } else {
            self.append_const_array_dims(&mut dims, rem_ty, span);
        }
        dims
    }

    pub(super) fn resolve_vla_pointee_dims(
        &mut self,
        specs: &crate::c_v2::DeclSpecs,
        derived: &[crate::c_v2::DerivedDecl],
        ty_with_ptr: CTypeId,
        is_param: bool,
        span: &CSpan,
    ) -> Vec<ValueId> {
        let (mut dims, rem_ty) = self.lower_vla_pointee_dims(derived, ty_with_ptr, is_param, span);
        if let Some(td_dims) = self.lookup_typedef_pointee_vla_dims(specs) {
            dims.extend(td_dims);
        } else {
            self.append_const_array_dims(&mut dims, rem_ty, span);
        }
        dims
    }

    pub(super) fn decayed_vla_dims(&self, rv: &RValue, dst_c_ty: CTypeId) -> Option<Vec<ValueId>> {
        let mut dims = self.val_vla_dims.get(&rv.val)?.clone();
        if matches!(
            self.ml.checked.types.get(rv.c_ty).kind,
            CTypeKind::Array { .. }
        ) && matches!(self.ml.checked.types.get(dst_c_ty).kind, CTypeKind::Ptr(_))
            && !dims.is_empty()
        {
            dims.remove(0);
        }
        (!dims.is_empty()).then_some(dims)
    }

    pub(super) fn emit_vla_product(&mut self, dims: &[ValueId], span: Option<&CSpan>) -> ValueId {
        if dims.is_empty() {
            return self.emit_const_int(SsaTypeTable::I64, 1, span);
        }
        let mut acc = dims[0];
        for &d in &dims[1..] {
            acc = self.emit(
                SsaTypeTable::I64,
                utiny_ir::ssa::Inst::BinOp {
                    op: utiny_ir::ssa::BinOp::Mul,
                    lhs: acc,
                    rhs: d,
                },
                span,
            );
        }
        acc
    }

    pub(super) fn emit_vla_elem_stride(
        &mut self,
        c_ty: CTypeId,
        ptr_val: ValueId,
        span: Option<&CSpan>,
    ) -> Option<(ValueId, Vec<ValueId>)> {
        let dims = self.val_vla_dims.get(&ptr_val)?.clone();
        let (stride_dims, rem_dims, innermost_c_ty) = match self.ml.checked.types.get(c_ty).kind {
            CTypeKind::Array { .. } => {
                let tail = if dims.len() > 1 { &dims[1..] } else { &[] };
                (tail, tail, self.ml.innermost_array_elem_ty(c_ty))
            }
            CTypeKind::Ptr(pointee) => {
                if !matches!(
                    self.ml.checked.types.get(pointee).kind,
                    CTypeKind::Array { .. }
                ) {
                    return None;
                }
                (
                    dims.as_slice(),
                    dims.as_slice(),
                    self.ml.innermost_array_elem_ty(pointee),
                )
            }
            _ => return None,
        };
        let elem_sz = self.ml.c_sizeof(innermost_c_ty).max(1);
        let mut stride = self.emit_const_int(SsaTypeTable::I64, u128::from(elem_sz), span);
        if !stride_dims.is_empty() {
            let prod = self.emit_vla_product(stride_dims, span);
            stride = self.emit(
                SsaTypeTable::I64,
                utiny_ir::ssa::Inst::BinOp {
                    op: utiny_ir::ssa::BinOp::Mul,
                    lhs: stride,
                    rhs: prod,
                },
                span,
            );
        }
        Some((stride, rem_dims.to_vec()))
    }

    pub(super) fn emit_vla_sizeof_dims(
        &mut self,
        c_ty: CTypeId,
        dims: &[ValueId],
        span: Option<&CSpan>,
    ) -> ValueId {
        let innermost = self.ml.innermost_array_elem_ty(c_ty);
        let elem_sz = self.ml.c_sizeof(innermost).max(1);
        let prod = self.emit_vla_product(dims, span);
        let elem_v = self.emit_const_int(SsaTypeTable::I64, u128::from(elem_sz), span);
        let total_i64 = self.emit(
            SsaTypeTable::I64,
            utiny_ir::ssa::Inst::BinOp {
                op: utiny_ir::ssa::BinOp::Mul,
                lhs: prod,
                rhs: elem_v,
            },
            span,
        );
        self.cast_int(
            total_i64,
            SsaTypeTable::I64,
            self.ml.ptr_int_ty,
            false,
            span,
        )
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

fn canonical_abi_rec_name(layout: &TypeLayout) -> String {
    let mut buf = Vec::with_capacity(24 + layout.fields.len() * 19);
    buf.extend_from_slice(&layout.size.to_le_bytes());
    buf.extend_from_slice(&layout.align.to_le_bytes());
    buf.extend_from_slice(&(layout.fields.len() as u64).to_le_bytes());
    for f in &layout.fields {
        buf.extend_from_slice(&f.offset.to_le_bytes());
        buf.extend_from_slice(&f.size.to_le_bytes());
        match f.kind {
            ScalarAbiKind::Int(b) => {
                buf.push(1);
                buf.extend_from_slice(&b.to_le_bytes());
            }
            ScalarAbiKind::Float(b) => {
                buf.push(2);
                buf.extend_from_slice(&b.to_le_bytes());
            }
            ScalarAbiKind::Pointer => {
                buf.push(3);
                buf.extend_from_slice(&0u16.to_le_bytes());
            }
        }
    }
    let hex = utiny_base::hash::blake3_hex(&buf);
    format!("__utiny_abi_{}", &hex[..16])
}

fn push_unique_field(out: &mut Vec<FieldLayout>, field: FieldLayout) {
    if !out.contains(&field) {
        out.push(field);
    }
}
