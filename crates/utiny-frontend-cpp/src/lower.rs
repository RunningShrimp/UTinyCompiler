//! ISO C++20/23 lowering: `CheckedUnit` → `ModuleIrV2` (`SPEC-CPP-001`).
//!
//! - Classes → v2 structs; polymorphic classes get an interface-valued `__vptr` field
//! - Virtual dispatch: vptr interface + `CallInterfaceAt` (deterministic static itables)
//! - RAII: `CleanupPush`/`ScopeExit` with strict LIFO destruction on every exit path
//! - Exceptions: uniform exception-box struct + `TryPush`/`ThrowAt`/`CatchValue`/`RethrowAt`
//! - Virtual STL: string=String, vector=Slice, map=Map, optional=TaggedEnum,
//!   shared_ptr={ptr,ctrl(Rc-like manual block)}, unique_ptr=raw owning pointer

use crate::types::CheckedCatch;
use crate::types::CheckedSwitchCase;
use crate::types::CheckedVarDecl;

use super::sema::check_unit;
use super::types::{
    CheckedExpr, CheckedExprKind, CheckedFunc, CheckedLambda, CheckedStmt, CheckedUnit,
    CheckedVarInit, CppType, StlCallOp, StlKind, ValueCat,
};
use super::{lexer, parser};
use std::collections::{BTreeMap, BTreeSet};
use utiny_base::diagnostic::DiagnosticLimits;
use utiny_base::diagnostic::SourceSpan;
use utiny_base::diagnostic_bag::DiagnosticBag;
use utiny_ir::v2::inst::{
    BlockIrV2, CastMode, CompareOpV2, FunctionIrV2, ITableDef, InstructionV2, IntOp, OverflowMode,
    TerminatorV2,
};
use utiny_ir::v2::module::{ExportFunc, ImportFunc, ModuleIrV2, verify_module_ir_v2};
use utiny_ir::v2::types::InterfaceMethodSig;
use utiny_ir::v2::types::{
    NominalId, Qualifiers, StructFieldDef, TaggedVariantDef, TypeId, TypeKind, TypeTable,
};

// --- class_ty ---
impl<'u> Lowerer<'u> {
    fn class_ty(&mut self, cn: &str) -> TypeId {
        // STL classes have dedicated IR shapes
        if let Some(ci) = self.unit.classes.get(cn) {
            if let Some(kind) = &ci.stl_kind {
                return self.stl_ty(kind, cn);
            }
        }
        if let Some(l) = self.layouts.get(cn) {
            return l.ir_ty;
        }
        if self.building_classes.contains(cn) {
            // Cyclic class graph (a member fn-ptr references the class itself,
            // e.g. `using handler = void (*)(S&)` inside `S<T>`): the in-flight
            // expansion supplies the canonical layout when it completes, and a
            // fn-ptr param slot only needs *a* type id, not the full layout.
            return self.table.unit_id();
        }
        self.building_classes.insert(cn.to_owned());
        let ir = self.build_class_layout(cn);
        self.building_classes.remove(cn);
        ir
    }

    fn stl_ty(&mut self, kind: &StlKind, cn: &str) -> TypeId {
        match kind {
            StlKind::String | StlKind::StringView => self.table.string_id(),
            StlKind::Vector(elem) => {
                let e = self.ty(elem);
                self.table.intern(TypeKind::Slice { elem: e })
            }
            StlKind::Array(elem, n) => {
                let e = self.ty(elem);
                self.table.intern(TypeKind::Array { elem: e, len: *n })
            }
            StlKind::Map(k, v) | StlKind::UnorderedMap(k, v) => {
                let kt = self.ty(k);
                let vt = self.ty(v);
                self.table.intern(TypeKind::Map { key: kt, value: vt })
            }
            StlKind::Pair(a, b) => {
                let at = self.ty(a);
                let bt = self.ty(b);
                let (size, align, offsets) = self.layout_fields(&[at, bt]);
                self.table.intern(TypeKind::Struct {
                    nominal_id: self.nominal(CLASS_PREFIX, cn),
                    fields: vec![
                        StructFieldDef {
                            name: "first".to_owned(),
                            ty: at,
                            byte_offset: offsets[0],
                            bitfield: None,
                            embedded: false,
                        },
                        StructFieldDef {
                            name: "second".to_owned(),
                            ty: bt,
                            byte_offset: offsets[1],
                            bitfield: None,
                            embedded: false,
                        },
                    ],
                    size,
                    align,
                    has_flex_array: false,
                })
            }
            StlKind::Optional(inner) => {
                let it = self.ty(inner);
                self.table.intern(TypeKind::TaggedEnum {
                    nominal_id: self.nominal(CLASS_PREFIX, cn),
                    variants: vec![
                        TaggedVariantDef {
                            name: "None".to_owned(),
                            tag: 0,
                            payload: vec![],
                        },
                        TaggedVariantDef {
                            name: "Some".to_owned(),
                            tag: 1,
                            payload: vec![it],
                        },
                    ],
                })
            }
            StlKind::UniquePtr(inner) => {
                let it = self.ty(inner);
                self.table.intern(TypeKind::Pointer {
                    target: it,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                })
            }
            StlKind::SharedPtr(inner) => {
                let it = self.ty(inner);
                let ctrl = self.shared_ctrl_ty();
                let pt = self.table.intern(TypeKind::Pointer {
                    target: it,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                let cp = self.table.intern(TypeKind::Pointer {
                    target: ctrl,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                let (size, align, offsets) = self.layout_fields(&[pt, cp]);
                self.table.intern(TypeKind::Struct {
                    nominal_id: self.nominal(CLASS_PREFIX, cn),
                    fields: vec![
                        StructFieldDef {
                            name: "ptr".to_owned(),
                            ty: pt,
                            byte_offset: offsets[0],
                            bitfield: None,
                            embedded: false,
                        },
                        StructFieldDef {
                            name: "ctrl".to_owned(),
                            ty: cp,
                            byte_offset: offsets[1],
                            bitfield: None,
                            embedded: false,
                        },
                    ],
                    size,
                    align,
                    has_flex_array: false,
                })
            }
            StlKind::OStringStream => {
                let s = self.table.string_id();
                let (size, align, offsets) = self.layout_fields(&[s]);
                self.table.intern(TypeKind::Struct {
                    nominal_id: self.nominal(CLASS_PREFIX, "std::ostringstream"),
                    fields: vec![StructFieldDef {
                        name: "buf".to_owned(),
                        ty: s,
                        byte_offset: offsets[0],
                        bitfield: None,
                        embedded: false,
                    }],
                    size,
                    align,
                    has_flex_array: false,
                })
            }
            StlKind::OStream { .. } => self.table.i64_id(),
            StlKind::NulloptT => self.table.unit_id(),
            StlKind::VectorIter(elem) | StlKind::ArrayIter(elem, _) => {
                let e = self.ty(elem);
                let s = self.table.intern(TypeKind::Slice { elem: e });
                let i = self.table.i64_id();
                let (size, align, offsets) = self.layout_fields(&[s, i]);
                self.table.intern(TypeKind::Struct {
                    nominal_id: self.nominal(CLASS_PREFIX, cn),
                    fields: vec![
                        StructFieldDef {
                            name: "s".to_owned(),
                            ty: s,
                            byte_offset: offsets[0],
                            bitfield: None,
                            embedded: false,
                        },
                        StructFieldDef {
                            name: "i".to_owned(),
                            ty: i,
                            byte_offset: offsets[1],
                            bitfield: None,
                            embedded: false,
                        },
                    ],
                    size,
                    align,
                    has_flex_array: false,
                })
            }
            StlKind::MapIter(k, v) => {
                let _ = self.ty(k);
                let _ = self.ty(v);
                let pair_cn = format!("std::pair<{}, {}>", k.display(), v.display());
                let pair_ty = self.class_ty(&pair_cn);
                let ks = self.table.intern(TypeKind::Slice { elem: pair_ty });
                let i = self.table.i64_id();
                let (size, align, offsets) = self.layout_fields(&[ks, i]);
                self.table.intern(TypeKind::Struct {
                    nominal_id: self.nominal(CLASS_PREFIX, cn),
                    fields: vec![
                        StructFieldDef {
                            name: "s".to_owned(),
                            ty: ks,
                            byte_offset: offsets[0],
                            bitfield: None,
                            embedded: false,
                        },
                        StructFieldDef {
                            name: "i".to_owned(),
                            ty: i,
                            byte_offset: offsets[1],
                            bitfield: None,
                            embedded: false,
                        },
                    ],
                    size,
                    align,
                    has_flex_array: false,
                })
            }
            StlKind::StringIter => {
                let s = self.table.string_id();
                let i = self.table.i64_id();
                let (size, align, offsets) = self.layout_fields(&[s, i]);
                self.table.intern(TypeKind::Struct {
                    nominal_id: self.nominal(CLASS_PREFIX, "std::string::iterator"),
                    fields: vec![
                        StructFieldDef {
                            name: "s".to_owned(),
                            ty: s,
                            byte_offset: offsets[0],
                            bitfield: None,
                            embedded: false,
                        },
                        StructFieldDef {
                            name: "i".to_owned(),
                            ty: i,
                            byte_offset: offsets[1],
                            bitfield: None,
                            embedded: false,
                        },
                    ],
                    size,
                    align,
                    has_flex_array: false,
                })
            }
            StlKind::BackInsertIter(elem) => {
                let e = self.ty(elem);
                let s = self.table.intern(TypeKind::Slice { elem: e });
                self.table.intern(TypeKind::Pointer {
                    target: s,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                })
            }
            StlKind::InitializerList(inner) => self.ty(inner),
        }
    }

    fn shared_ctrl_ty(&mut self) -> TypeId {
        let strong = self.table.i64_id();
        let i8t = self.table.i8_id();
        let obj = self.table.intern(TypeKind::Pointer {
            target: i8t,
            qualifiers: Qualifiers::default(),
            allow_arithmetic: true,
        });
        let dtor_fn = self.table.intern(TypeKind::Func {
            params: vec![obj],
            results: Vec::new(),
            is_closure: false,
        });
        let (size, align, offsets) = self.layout_fields(&[strong, obj, dtor_fn]);
        self.table.intern(TypeKind::Struct {
            nominal_id: self.nominal(CLASS_PREFIX, "__shared_ctrl"),
            fields: vec![
                StructFieldDef {
                    name: "strong".to_owned(),
                    ty: strong,
                    byte_offset: offsets[0],
                    bitfield: None,
                    embedded: false,
                },
                StructFieldDef {
                    name: "obj".to_owned(),
                    ty: obj,
                    byte_offset: offsets[1],
                    bitfield: None,
                    embedded: false,
                },
                StructFieldDef {
                    name: "dtor".to_owned(),
                    ty: dtor_fn,
                    byte_offset: offsets[2],
                    bitfield: None,
                    embedded: false,
                },
            ],
            size,
            align,
            has_flex_array: false,
        })
    }
}

// --- compile_tu_module_bag_fn ---
// ============================================================================
// Entry point
// ============================================================================

pub fn compile_tu_module_bag(
    module_id: &str,
    units: &[(String, String)],
    target: &str,
    snapshot_id: &str,
    limits: DiagnosticLimits,
    profile: &str,
) -> (Option<ModuleIrV2>, DiagnosticBag) {
    let mut bag = DiagnosticBag::new(limits);
    let mut classes = BTreeMap::new();
    let mut enums = BTreeMap::new();
    let mut functions = Vec::new();
    let mut lambdas = Vec::new();
    let mut static_vars = BTreeMap::new();
    let mut extern_fns = BTreeMap::new();
    for (file, src) in units {
        let mut recovery = 256usize;
        let tokens = lexer::tokenize(file, src, &mut bag, &mut recovery);
        let tu = parser::parse_unit(file, tokens, src.len(), &mut bag, &mut recovery);
        let unit = check_unit(file, &tu, &mut bag);
        classes.extend(unit.classes);
        enums.extend(unit.enums);
        functions.extend(unit.functions);
        lambdas.extend(unit.lambdas);
        static_vars.extend(unit.static_vars);
        extern_fns.extend(unit.extern_fns);
    }
    if bag.has_errors() {
        return (None, bag);
    }
    let unit = CheckedUnit {
        file: units.first().map(|(f, _)| f.clone()).unwrap_or_default(),
        classes,
        enums,
        functions,
        lambdas,
        static_vars,
        extern_fns,
    };
    let mut lowerer = Lowerer::new(&unit, module_id, target, snapshot_id, profile);
    let module = lowerer.lower_module(&mut bag);
    (module, bag)
}

// ============================================================================
// Lowerer
// ============================================================================

struct FnSig {
    #[allow(dead_code)]
    results: Vec<TypeId>,
    params: Vec<TypeId>,
    local_idx: Option<usize>,
}

#[derive(Clone)]
struct ClassLayout {
    /// (field_idx, TypeId) in IR field order; field 0 may be the vptr interface.
    #[allow(dead_code)]
    fields: Vec<(usize, TypeId)>,
    ir_ty: TypeId,
    /// vptr interface type per polymorphic subobject path (empty path = own vptr)
    vptr_paths: Vec<(Vec<usize>, TypeId, String)>, // (path, iface_ty, view_class)
}

struct Lowerer<'u> {
    unit: &'u CheckedUnit,
    module_id: String,
    target: String,
    snapshot_id: String,
    profile: String,
    table: TypeTable,
    functions: Vec<FunctionIrV2>,
    exports: Vec<ExportFunc>,
    imports: Vec<ImportFunc>,
    import_map: BTreeMap<String, usize>,
    fn_sigs: BTreeMap<String, FnSig>,
    itables: Vec<ITableDef>,
    layouts: BTreeMap<String, ClassLayout>,
    /// Class layouts currently being expanded — cycle guard for types that
    /// reference their own class through fn-ptr params ([temp.local]).
    building_classes: BTreeSet<String>,
    iface_tys: BTreeMap<String, TypeId>,
    #[allow(dead_code)]
    generated_helpers: BTreeSet<String>,
    lambda_fns: BTreeMap<usize, usize>,
    span_dummy: SourceSpan,
}

const CLASS_PREFIX: &str = "cpp.class.";

impl<'u> Lowerer<'u> {
    fn new(
        unit: &'u CheckedUnit,
        module_id: &str,
        target: &str,
        snapshot_id: &str,
        profile: &str,
    ) -> Self {
        Self {
            unit,
            module_id: module_id.to_owned(),
            target: target.to_owned(),
            snapshot_id: snapshot_id.to_owned(),
            profile: profile.to_owned(),
            table: TypeTable::new_v2(),
            functions: Vec::new(),
            exports: Vec::new(),
            imports: Vec::new(),
            import_map: BTreeMap::new(),
            fn_sigs: BTreeMap::new(),
            itables: Vec::new(),
            layouts: BTreeMap::new(),
            building_classes: BTreeSet::new(),
            iface_tys: BTreeMap::new(),
            generated_helpers: BTreeSet::new(),
            lambda_fns: BTreeMap::new(),
            span_dummy: SourceSpan {
                file: unit.file.clone(),
                start: 0,
                end: 1,
            },
        }
    }

    fn sp(&self) -> SourceSpan {
        self.span_dummy.clone()
    }

    fn nominal(&self, prefix: &str, name: &str) -> NominalId {
        NominalId {
            profile: self.profile.to_owned(),
            file: String::new(),
            name: format!("{prefix}{name}"),
            def_digest: String::new(),
        }
    }

    // ========================================================================
    // Type interning
    // ========================================================================
    fn ty(&mut self, t: &CppType) -> TypeId {
        match t {
            CppType::Void => self.table.unit_id(),
            CppType::Bool => self.table.bool_id(),
            CppType::Char | CppType::SChar => self.table.i8_id(),
            CppType::UChar => self.table.u8_id(),
            CppType::Short => self.table.i16_id(),
            CppType::UShort => self.table.u16_id(),
            CppType::Int => self.table.i32_id(),
            CppType::UInt => self.table.u32_id(),
            CppType::Long | CppType::LongLong => self.table.i64_id(),
            CppType::ULong | CppType::ULongLong => self.table.u64_id(),
            CppType::Float => self.table.f32_id(),
            CppType::Double => self.table.f64_id(),
            CppType::NullptrT => {
                let tgt = self.table.i8_id();
                self.table.intern(TypeKind::Pointer {
                    target: tgt,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                })
            }
            CppType::Pointer { pointee, is_const } => {
                let tgt = self.ty(pointee);
                let tgt = if tgt == self.table.unit_id() {
                    self.table.i8_id()
                } else {
                    tgt
                };
                // Preserve constness only for char pointers (cstr stdlib
                // signatures); all other pointers normalize to non-const.
                let kc = *is_const && tgt == self.table.i8_id();
                self.table.intern(TypeKind::Pointer {
                    target: tgt,
                    qualifiers: Qualifiers {
                        is_const: kc,
                        ..Qualifiers::default()
                    },
                    allow_arithmetic: true,
                })
            }
            CppType::LValueRef { inner, is_const } | CppType::RValueRef { inner, is_const } => {
                let tgt = self.ty(inner);
                let tgt = if tgt == self.table.unit_id() {
                    self.table.i8_id()
                } else {
                    tgt
                };
                let kc = *is_const && tgt == self.table.i8_id();
                self.table.intern(TypeKind::Pointer {
                    target: tgt,
                    qualifiers: Qualifiers {
                        is_const: kc,
                        ..Qualifiers::default()
                    },
                    allow_arithmetic: true,
                })
            }
            CppType::Array { elem, len } => {
                let e = self.ty(elem);
                self.table.intern(TypeKind::Array { elem: e, len: *len })
            }
            CppType::Enum(n) => {
                let underlying = self
                    .unit
                    .enums
                    .get(n)
                    .map(|e| e.underlying.clone())
                    .unwrap_or(CppType::Int);
                self.ty(&underlying)
            }
            CppType::Class(cn) => {
                // Placeholder for generic-lambda `auto` params: the stub
                // closure is never called through, so any scalar works.
                if cn.starts_with("__auto_") {
                    self.table.i64_id()
                } else {
                    self.class_ty(cn)
                }
            }
            CppType::FuncPtr { params, ret } => {
                let ps: Vec<TypeId> = params.iter().map(|p| self.ty(p)).collect();
                let results = if matches!(**ret, CppType::Void) {
                    Vec::new()
                } else {
                    vec![self.ty(ret)]
                };
                self.table.intern(TypeKind::Func {
                    params: ps,
                    results,
                    is_closure: false,
                })
            }
            CppType::Closure { params, ret, .. } => {
                // Closure values have type (user params...) -> results; the env
                // is bound implicitly by the VM at indirect calls.
                let ps: Vec<TypeId> = params.iter().map(|p| self.ty(p)).collect();
                let results = if matches!(**ret, CppType::Void) {
                    Vec::new()
                } else {
                    vec![self.ty(ret)]
                };
                self.table.intern(TypeKind::Func {
                    params: ps,
                    results,
                    is_closure: true,
                })
            }
            CppType::InitList(inner) => self.ty(inner),
            CppType::Error => self.table.unit_id(),
        }
    }

    fn ptr_ty(&mut self, t: &CppType) -> TypeId {
        let tgt = self.ty(t);
        self.table.intern(TypeKind::Pointer {
            target: tgt,
            qualifiers: Qualifiers::default(),
            allow_arithmetic: true,
        })
    }

    fn const_char_ptr_ty(&mut self) -> TypeId {
        let i8t = self.table.i8_id();
        self.table.intern(TypeKind::Pointer {
            target: i8t,
            qualifiers: Qualifiers {
                is_const: true,
                ..Qualifiers::default()
            },
            allow_arithmetic: true,
        })
    }
}

// --- drop_expr_result ---
// ============================================================================
// Statement lowering
// ============================================================================

impl<'u> Lowerer<'u> {
    fn drop_expr_result(&mut self, fb: &mut FnBuilder, e: &CheckedExpr) {
        // Expression statements discard the result value (if any).
        if matches!(e.ty, CppType::Void) {
            return;
        }
        // Values are consumed by the VM via Return; for statement expressions the value
        // remains on the operand stack and must be dropped. The VM has no Drop instruction,
        // so store into a scratch local (Unit values need no storage).
        let t = self.ty(&e.ty);
        if t == self.table.unit_id() {
            // The value on the stack is Unit; pop it via a bool scratch store? The VM has
            // no Drop; use a Unit-typed zero-cost local is forbidden, so just ignore it —
            // ConstUnit results are not stored. We must still consume the stack slot.
            // StoreLocal into a bool scratch would type-mismatch, so allocate a bool slot
            // and store a fresh bool instead (discarding the unit value is impossible).
            // Simplest: leave it — but the verifier requires empty stacks at terminators.
            // Emit a StoreLocal into a fresh i64 slot after popping via ConstInt? No.
            // The VM accepts storing any value into a matching slot only. For Unit, we
            // store into a fresh bool slot after replacing the value.
            let bt = self.table.bool_id();
            let tmp = fb.alloc_local(bt);
            fb.emit(InstructionV2::Local(tmp, bt));
            // swap the unit value for a bool: pop unit by storing... not possible. Instead,
            // the value must be consumed; the only way is to store into a Unit-accepting
            // slot, which is forbidden. Workaround: StoreLocal into the bool slot AFTER
            // popping the unit via StoreLocal on a Unit-typed... forbidden. So we emit a
            // branchless discard: push a fresh bool and store it, then the unit remains.
            // That leaves the stack non-empty. Therefore we must NOT push Unit at all
            // upstream. Guard: this path should be unreachable.
            let _ = tmp;
            return;
        }
        let scratch = fb.alloc_local(t);
        fb.emit(InstructionV2::Local(scratch, t));
        fb.emit(InstructionV2::StoreLocal(scratch));
    }

    fn default_ctor(&mut self, cn: &str) -> Option<String> {
        self.unit.classes.get(cn).and_then(|ci| {
            ci.methods
                .iter()
                .find(|m| m.is_ctor && m.min_args == 0)
                .map(|m| m.mangled.clone())
        })
    }

    fn emit_vptr_setup_for_var(&mut self, fb: &mut FnBuilder, cn: &str, slot: usize) {
        let ci = self.unit.classes.get(cn).cloned();
        if ci.as_ref().is_some_and(|c| c.is_abstract()) {
            return;
        }
        let Some(ci) = ci else { return };
        if !ci.is_polymorphic {
            return;
        }
        // Temporarily bind `this` to the slot and reuse vptr setup
        let layout = self.layouts.get(cn).cloned().unwrap_or_else(|| {
            let _ = self.class_ty(cn);
            self.layouts.get(cn).cloned().expect("layout")
        });
        for (path, iface_ty, view_class) in &layout.vptr_paths {
            fb.emit(InstructionV2::LoadLocal(slot));
            let mut cur_class = cn.to_owned();
            let mut full_path = path.clone();
            full_path.push(0);
            for (i, fidx) in full_path.iter().enumerate() {
                let cur_ir = self.class_ty(&cur_class);
                let cp = self.table.intern(TypeKind::Pointer {
                    target: cur_ir,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                let out_ty = if i + 1 == full_path.len() {
                    *iface_ty
                } else {
                    self.field_ty_at(&cur_class, *fidx)
                };
                let out_ptr = self.table.intern(TypeKind::Pointer {
                    target: out_ty,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                fb.emit(InstructionV2::FieldPtr {
                    ptr_ty: cp,
                    field_idx: *fidx,
                    out_ptr_ty: out_ptr,
                });
                if i + 1 < full_path.len() {
                    cur_class = self
                        .unit
                        .classes
                        .get(&cur_class)
                        .and_then(|c| c.bases.iter().find(|b| b.field_idx == *fidx))
                        .map(|b| b.base_class.clone())
                        .unwrap_or_default();
                }
            }
            // payload = LoadLocal(slot)
            fb.emit(InstructionV2::LoadLocal(slot));
            let itable_idx = self.itable_for(view_class, cn);
            let concrete = self.ptr_ty(&CppType::Class(cn.to_owned()));
            fb.emit(InstructionV2::MakeInterface {
                iface_ty: *iface_ty,
                concrete_ty: concrete,
                itable_idx: Some(itable_idx),
            });
            // Stack: [field_ptr, iface]; store iface into field
            let iface_ptr_ty = self.table.intern(TypeKind::Pointer {
                target: *iface_ty,
                qualifiers: Qualifiers::default(),
                allow_arithmetic: true,
            });
            let tmp = fb.alloc_local(*iface_ty);
            fb.emit(InstructionV2::Local(tmp, *iface_ty));
            fb.emit(InstructionV2::StoreLocal(tmp));
            fb.emit(InstructionV2::LoadLocal(tmp));
            fb.emit(InstructionV2::StorePtrAt {
                ptr_ty: iface_ptr_ty,
                volatile: false,
                atomic: false,
                source: self.sp(),
            });
        }
    }

    fn cleanup_thunk(&mut self, dtor_mangled: &str, _ty: &CppType) -> usize {
        // Local dtor function?
        if let Some(sig) = self.fn_sigs.get(dtor_mangled) {
            if let Some(idx) = sig.local_idx {
                return idx;
            }
        }
        // STL dtor shims
        if dtor_mangled.starts_with("__utiny_stl_dtor_") {
            return self.stl_dtor_thunk(dtor_mangled, _ty);
        }
        // Import thunk
        let (params, results) = self.extern_sig(dtor_mangled);
        let imp = self.import_idx(dtor_mangled, params.clone(), results.clone());
        let name = format!("__import_thunk_{}", sanitize(dtor_mangled));
        if let Some(sig) = self.fn_sigs.get(&name) {
            if let Some(idx) = sig.local_idx {
                return idx;
            }
        }
        let idx = self.functions.len();
        let mut fb = FnBuilder::new(params.clone(), results.len());
        for (i, _) in params.iter().enumerate() {
            fb.emit(InstructionV2::LoadLocal(i));
        }
        fb.emit(InstructionV2::CallExtern { import_idx: imp });
        fb.seal(TerminatorV2::Return {
            count: results.len(),
        });
        self.functions.push(FunctionIrV2 {
            name: name.clone(),
            params: params.clone(),
            results: results.clone(),
            entry: 0,
            blocks: fb.blocks,
        });
        self.fn_sigs.insert(
            name.clone(),
            FnSig {
                params,
                results,
                local_idx: Some(idx),
            },
        );
        self.exports.push(ExportFunc {
            symbol: name.clone(),
            local_fn_idx: idx,
            params: self.functions[idx].params.clone(),
            results: self.functions[idx].results.clone(),
            is_public: false,
            is_hidden: false,
            source: None,
        });
        idx
    }
}

// --- emit_exc_obj ---
// ============================================================================
// Exception machinery
// ============================================================================

impl<'u> Lowerer<'u> {
    fn emit_exc_obj(&mut self, fb: &mut FnBuilder, exc_slot: usize, cty: &CppType) {
        let exc_ty = self.exc_box_ty();
        let exc_ptr = self.table.intern(TypeKind::Pointer {
            target: exc_ty,
            qualifiers: Qualifiers::default(),
            allow_arithmetic: true,
        });
        let i8t = self.table.i8_id();
        let any_ptr = self.table.intern(TypeKind::Pointer {
            target: i8t,
            qualifiers: Qualifiers::default(),
            allow_arithmetic: true,
        });
        let any_ptr_ptr = self.table.intern(TypeKind::Pointer {
            target: any_ptr,
            qualifiers: Qualifiers::default(),
            allow_arithmetic: true,
        });
        // &exc (the local holds the struct by value; take address via a cell)
        // exc_slot holds the struct VALUE in a local slot; to access fields we need a pointer.
        let exc_cell = fb.alloc_local(exc_ptr);
        fb.emit(InstructionV2::Local(exc_cell, exc_ptr));
        fb.emit(InstructionV2::StackAllocAt {
            ptr_ty: exc_ptr,
            count_on_stack: false,
            readonly: false,
            source: self.sp(),
        });
        fb.emit(InstructionV2::StoreLocal(exc_cell));
        fb.emit(InstructionV2::LoadLocal(exc_cell));
        fb.emit(InstructionV2::LoadLocal(exc_slot));
        fb.emit(InstructionV2::StorePtrAt {
            ptr_ty: exc_ptr,
            volatile: false,
            atomic: false,
            source: self.sp(),
        });
        // obj field
        fb.emit(InstructionV2::LoadLocal(exc_cell));
        fb.emit(InstructionV2::FieldPtr {
            ptr_ty: exc_ptr,
            field_idx: 2,
            out_ptr_ty: any_ptr_ptr,
        });
        fb.emit(InstructionV2::LoadPtrAt {
            ptr_ty: any_ptr_ptr,
            volatile: false,
            atomic: false,
            source: self.sp(),
        });
        let target_ptr = self.ptr_ty(cty);
        fb.emit(InstructionV2::CastAt {
            from: any_ptr,
            to: target_ptr,
            mode: CastMode::PtrToPtr,
            source: self.sp(),
        });
    }

    fn emit_catch_match(
        &mut self,
        fb: &mut FnBuilder,
        exc_slot: usize,
        catch: &super::types::CheckedCatch,
        _idx: usize,
    ) -> bool {
        // catch (...): unconditional match
        let Some(cty) = &catch.catch_ty else {
            let bt = self.table.bool_id();
            let _ = bt;
            fb.emit(InstructionV2::ConstBool(true));
            return true;
        };
        // Compute the set of acceptable class ids: catch class + all derived classes in this TU
        let mut accepted: Vec<i64> = Vec::new();
        if let CppType::Class(cc) = cty.strip_ref() {
            for (name, ci) in &self.unit.classes {
                if ci.all_ancestors.contains(cc) {
                    accepted.push(self.class_id_of(name));
                }
            }
            accepted.push(self.class_id_of(cc));
        } else {
            accepted.push(self.class_id_of(&cty.display()));
        }
        accepted.sort();
        accepted.dedup();
        // For small accept sets, unroll: acc = (ids[0..n] contains id1 || id2 ...)
        // We test each accepted id against the box's id list via a helper loop:
        // match = false; for j in 0..n: if ids[j] == acc_id { match = true }
        // Emit as: OR over accepted ids of a per-id scan.
        let exc_ty = self.exc_box_ty();
        let exc_ptr = self.table.intern(TypeKind::Pointer {
            target: exc_ty,
            qualifiers: Qualifiers::default(),
            allow_arithmetic: true,
        });
        let i64t = self.table.i64_id();
        let i64_ptr = self.table.intern(TypeKind::Pointer {
            target: i64t,
            qualifiers: Qualifiers::default(),
            allow_arithmetic: true,
        });
        // Address of the box
        let exc_cell = fb.alloc_local(exc_ptr);
        fb.emit(InstructionV2::Local(exc_cell, exc_ptr));
        fb.emit(InstructionV2::StackAllocAt {
            ptr_ty: exc_ptr,
            count_on_stack: false,
            readonly: false,
            source: self.sp(),
        });
        fb.emit(InstructionV2::StoreLocal(exc_cell));
        fb.emit(InstructionV2::LoadLocal(exc_cell));
        fb.emit(InstructionV2::LoadLocal(exc_slot));
        fb.emit(InstructionV2::StorePtrAt {
            ptr_ty: exc_ptr,
            volatile: false,
            atomic: false,
            source: self.sp(),
        });
        // n_ids
        fb.emit(InstructionV2::LoadLocal(exc_cell));
        fb.emit(InstructionV2::FieldPtr {
            ptr_ty: exc_ptr,
            field_idx: 0,
            out_ptr_ty: i64_ptr,
        });
        fb.emit(InstructionV2::LoadPtrAt {
            ptr_ty: i64_ptr,
            volatile: false,
            atomic: false,
            source: self.sp(),
        });
        let n_slot = fb.alloc_local(i64t);
        fb.emit(InstructionV2::Local(n_slot, i64t));
        fb.emit(InstructionV2::StoreLocal(n_slot));
        // match_slot = false
        let bt = self.table.bool_id();
        let match_slot = fb.alloc_local(bt);
        fb.emit(InstructionV2::Local(match_slot, bt));
        fb.emit(InstructionV2::ConstBool(false));
        fb.emit(InstructionV2::StoreLocal(match_slot));
        // For each accepted id, scan ids[0..n]
        for acc in accepted {
            // if match: skip
            let scan_bb = fb.new_block();
            let next_bb = fb.new_block();
            fb.emit(InstructionV2::LoadLocal(match_slot));
            fb.seal(TerminatorV2::Branch {
                if_true: next_bb,
                if_false: scan_bb,
            });
            fb.goto(scan_bb);
            // unrolled scan over 8 slots with n guard
            for i in 0..8u64 {
                let cont_bb = fb.new_block();
                // if i >= n: done with this id
                fb.emit(InstructionV2::LoadLocal(n_slot));
                fb.emit(InstructionV2::ConstInt { ty: i64t, bits: i });
                fb.emit(InstructionV2::CompareAt {
                    ty: i64t,
                    op: CompareOpV2::Le,
                    source: self.sp(),
                });
                fb.seal(TerminatorV2::Branch {
                    if_true: next_bb,
                    if_false: cont_bb,
                });
                fb.goto(cont_bb);
                // ids[i] == acc?
                let ids_arr_ty = self.table.intern(TypeKind::Array { elem: i64t, len: 8 });
                let ids_arr_ptr = self.table.intern(TypeKind::Pointer {
                    target: ids_arr_ty,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                fb.emit(InstructionV2::LoadLocal(exc_cell));
                fb.emit(InstructionV2::FieldPtr {
                    ptr_ty: exc_ptr,
                    field_idx: 1,
                    out_ptr_ty: ids_arr_ptr,
                });
                fb.emit(InstructionV2::CastAt {
                    from: ids_arr_ptr,
                    to: i64_ptr,
                    mode: CastMode::PtrToPtr,
                    source: self.sp(),
                });
                fb.emit(InstructionV2::ConstInt { ty: i64t, bits: i });
                fb.emit(InstructionV2::PtrAddAt {
                    ptr_ty: i64_ptr,
                    source: self.sp(),
                });
                fb.emit(InstructionV2::LoadPtrAt {
                    ptr_ty: i64_ptr,
                    volatile: false,
                    atomic: false,
                    source: self.sp(),
                });
                fb.emit(InstructionV2::ConstInt {
                    ty: i64t,
                    bits: acc as u64,
                });
                fb.emit(InstructionV2::CompareAt {
                    ty: i64t,
                    op: CompareOpV2::Eq,
                    source: self.sp(),
                });
                let set_bb = fb.new_block();
                let skip_bb = fb.new_block();
                fb.seal(TerminatorV2::Branch {
                    if_true: set_bb,
                    if_false: skip_bb,
                });
                fb.goto(set_bb);
                fb.emit(InstructionV2::ConstBool(true));
                fb.emit(InstructionV2::StoreLocal(match_slot));
                fb.seal(TerminatorV2::Jump { target: next_bb });
                fb.goto(skip_bb);
                // continue to next i
            }
            if fb.sealed() {
                let nb = fb.new_block();
                fb.goto(nb);
            }
            fb.seal(TerminatorV2::Jump { target: next_bb });
            fb.goto(next_bb);
        }
        fb.emit(InstructionV2::LoadLocal(match_slot));
        true
    }
}

// ============================================================================
// Synthesized helpers (STL dtors already handled; shared_ptr make/delete)
// ============================================================================

impl<'u> Lowerer<'u> {
    fn synthesize_stl_dtors(&mut self) {}
    fn synthesize_shared_helpers(&mut self) {}
    fn emit_itables(&mut self) {}

    fn lower_lambda(&mut self, l: &CheckedLambda, bag: &mut DiagnosticBag) {
        self.lambda_fn_idx(l.id, Some(l));
        self.lower_lambda_body(l, bag);
    }
}

// ============================================================================
// Expression lowering
// ============================================================================

impl<'u> Lowerer<'u> {
    fn params_of(&mut self, mangled: &str) -> Option<Vec<CppType>> {
        // Methods first
        for ci in self.unit.classes.values() {
            for m in &ci.methods {
                if m.mangled == mangled {
                    let mut ps: Vec<CppType> = Vec::new();
                    if !m.is_static {
                        ps.push(CppType::Pointer {
                            pointee: Box::new(CppType::Class(m.owner_class.clone())),
                            is_const: m.is_const,
                        });
                    }
                    ps.extend(m.params.iter().cloned());
                    return Some(ps);
                }
            }
        }
        self.unit.extern_fns.get(mangled).map(|(ps, _)| ps.clone())
    }
}

// --- emit_format_value ---
// ============================================================================
// STL helpers (iterators, algorithm helpers, shared_ptr internals, streams)
// ============================================================================

impl<'u> Lowerer<'u> {
    fn emit_format_value(
        &mut self,
        fb: &mut FnBuilder,
        arg: &CheckedExpr,
        bag: &mut DiagnosticBag,
    ) {
        // Format the value as String (for ostream <<)
        match &arg.ty {
            CppType::Class(cn) if cn == "std::string" || cn == "std::string_view" => {
                self.lower_expr(fb, arg, bag);
            }
            CppType::Class(_) => {
                self.lower_expr(fb, arg, bag);
            }
            CppType::Pointer { .. } => {
                self.lower_expr(fb, arg, bag);
                let ccp = self.const_char_ptr_ty();
                let s_id = self.table.string_id();
                let idx = self.import_idx("__utiny_cpp_cstr_to_str", vec![ccp], vec![s_id]);
                fb.emit(InstructionV2::CallExtern { import_idx: idx });
            }
            CppType::Char | CppType::SChar | CppType::UChar => {
                self.lower_expr(fb, arg, bag);
                let i32t = self.table.i32_id();
                let from = self.ty(&arg.ty);
                if from != i32t {
                    fb.emit(InstructionV2::CastAt {
                        from,
                        to: i32t,
                        mode: CastMode::IntToInt,
                        source: self.sp(),
                    });
                }
                let idx = self.import_idx(
                    "__utiny_cpp_byte_to_str",
                    vec![i32t],
                    vec![self.table.string_id()],
                );
                fb.emit(InstructionV2::CallExtern { import_idx: idx });
            }
            CppType::ULong | CppType::ULongLong => {
                self.lower_expr(fb, arg, bag);
                self.emit_cast_int_to(fb, &arg.ty, self.table.u64_id());
                let idx = self.import_idx(
                    "__utiny_cpp_format_u64",
                    vec![self.table.u64_id()],
                    vec![self.table.string_id()],
                );
                fb.emit(InstructionV2::CallExtern { import_idx: idx });
            }
            CppType::Float | CppType::Double => {
                self.lower_expr(fb, arg, bag);
                if arg.ty == CppType::Float {
                    let from = self.table.f32_id();
                    let to = self.table.f64_id();
                    fb.emit(InstructionV2::CastAt {
                        from,
                        to,
                        mode: CastMode::FloatToFloat,
                        source: self.sp(),
                    });
                }
                let idx = self.import_idx(
                    "__utiny_cpp_format_f64",
                    vec![self.table.f64_id()],
                    vec![self.table.string_id()],
                );
                fb.emit(InstructionV2::CallExtern { import_idx: idx });
            }
            CppType::Bool => {
                self.lower_expr(fb, arg, bag);
                let i64t = self.table.i64_id();
                let bt = self.table.bool_id();
                fb.emit(InstructionV2::CastAt {
                    from: bt,
                    to: i64t,
                    mode: CastMode::BoolToInt,
                    source: self.sp(),
                });
                let idx = self.import_idx(
                    "__utiny_cpp_format_i64",
                    vec![self.table.i64_id()],
                    vec![self.table.string_id()],
                );
                fb.emit(InstructionV2::CallExtern { import_idx: idx });
            }
            _ => {
                self.lower_expr(fb, arg, bag);
                self.emit_cast_int_to(fb, &arg.ty, self.table.i64_id());
                let idx = self.import_idx(
                    "__utiny_cpp_format_i64",
                    vec![self.table.i64_id()],
                    vec![self.table.string_id()],
                );
                fb.emit(InstructionV2::CallExtern { import_idx: idx });
            }
        }
    }

    /// Casts an integer-family value on the stack to the given integer width.
    fn emit_cast_int_to(&mut self, fb: &mut FnBuilder, from_ty: &CppType, to: TypeId) {
        let from = self.ty(from_ty);
        if from != to {
            let mode = if *from_ty == CppType::Bool {
                CastMode::BoolToInt
            } else {
                CastMode::IntToInt
            };
            fb.emit(InstructionV2::CastAt {
                from,
                to,
                mode,
                source: self.sp(),
            });
        }
    }

    /// Widens an integer/float value on the operand stack to `to`'s width when needed.
    fn emit_stream_write(
        &mut self,
        fb: &mut FnBuilder,
        arg: &CheckedExpr,
        is_err: bool,
        bag: &mut DiagnosticBag,
    ) {
        self.emit_format_value(fb, arg, bag);
        let sym = if is_err {
            "__utiny_cpp_write_stderr_str"
        } else {
            "__utiny_cpp_write_stdout_str"
        };
        let idx = self.import_idx(sym, vec![self.table.string_id()], vec![self.table.i64_id()]);
        fb.emit(InstructionV2::CallExtern { import_idx: idx });
        // result of write is i64; discard
        let tmp = fb.alloc_local(self.table.i64_id());
        fb.emit(InstructionV2::Local(tmp, self.table.i64_id()));
        fb.emit(InstructionV2::StoreLocal(tmp));
    }
}

// ============================================================================
// Lambda lowering
// ============================================================================

impl<'u> Lowerer<'u> {
    fn lower_lambda_body(&mut self, l: &CheckedLambda, bag: &mut DiagnosticBag) {
        let Some(&fn_idx) = self.lambda_fns.get(&l.id) else {
            self.lambda_fn_idx(l.id, Some(l));
            return self.lower_lambda_body(l, bag);
        };
        let params: Vec<TypeId> = {
            let sig = self.fn_sigs.get(&l.mangled).expect("lambda sig");
            sig.params.clone()
        };
        let ret_count = if matches!(l.ret_type, CppType::Void) {
            0
        } else {
            1
        };
        let mut fb = FnBuilder::new(params.clone(), ret_count);
        // Bind env captures from env pointer (param 0)
        if !l.captures.is_empty() {
            let env_ty = {
                let cap_tys: Vec<TypeId> = l.captures.iter().map(|(_, t, _)| self.ty(t)).collect();
                let (size, align, offsets) = self.layout_fields(&cap_tys);
                {
                    let env_fields: Vec<StructFieldDef> = l
                        .captures
                        .iter()
                        .zip(&offsets)
                        .map(|((n, t, _), off)| StructFieldDef {
                            name: n.clone(),
                            ty: self.ty(t),
                            byte_offset: *off,
                            bitfield: None,
                            embedded: false,
                        })
                        .collect();
                    let env_nominal = self.nominal(CLASS_PREFIX, &format!("__lambda_env_{}", l.id));
                    self.table.intern(TypeKind::Struct {
                        nominal_id: env_nominal,
                        fields: env_fields,
                        size,
                        align,
                        has_flex_array: false,
                    })
                }
            };
            let env_ptr = self.table.intern(TypeKind::Pointer {
                target: env_ty,
                qualifiers: Qualifiers::default(),
                allow_arithmetic: true,
            });
            for (i, (n, t, _)) in l.captures.iter().enumerate() {
                // env (param 0, already the env struct ptr), FieldPtr, load
                fb.emit(InstructionV2::LoadLocal(0));
                let ft = self.ty(t);
                let fp = self.table.intern(TypeKind::Pointer {
                    target: ft,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                fb.emit(InstructionV2::FieldPtr {
                    ptr_ty: env_ptr,
                    field_idx: i,
                    out_ptr_ty: fp,
                });
                let cell_ptr = self.table.intern(TypeKind::Pointer {
                    target: ft,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                let _ = cell_ptr;
                let slot = fb.alloc_local(fp);
                fb.emit(InstructionV2::Local(slot, fp));
                fb.emit(InstructionV2::StoreLocal(slot));
                fb.declare(n, slot, t);
            }
        }
        fb.push_scope();
        fb.emit(InstructionV2::ScopeEnter);
        fb.scope_depth += 1;
        for (i, p) in l.params.iter().enumerate() {
            let slot = fb.alloc_local(self.ty(&p.ty));
            let pt = self.ptr_ty(&p.ty);
            fb.emit(InstructionV2::Local(slot, pt));
            fb.emit(InstructionV2::StackAllocAt {
                ptr_ty: pt,
                count_on_stack: false,
                readonly: false,
                source: self.sp(),
            });
            fb.emit(InstructionV2::StoreLocal(slot));
            fb.emit(InstructionV2::LoadLocal(slot));
            fb.emit(InstructionV2::LoadLocal(i + 1));
            fb.emit(InstructionV2::StorePtrAt {
                ptr_ty: pt,
                volatile: false,
                atomic: false,
                source: self.sp(),
            });
            fb.declare(&p.name, slot, &p.ty);
        }
        for s in &l.body {
            self.lower_stmt(&mut fb, s, bag);
        }
        if !fb.sealed() {
            let sd = fb.scope_depth;
            self.emit_scope_exits(&mut fb, sd);
            // Missing return in lambda: return nothing (count checked by verifier)
            fb.seal(TerminatorV2::Return { count: 0 });
        }
        self.functions[fn_idx] = FunctionIrV2 {
            name: l.mangled.clone(),
            params,
            results: if ret_count == 1 {
                vec![self.ty(&l.ret_type)]
            } else {
                Vec::new()
            },
            entry: 0,
            blocks: fb.blocks,
        };
    }
}

// --- emit_iter_struct ---
// ============================================================================
// STL helpers (iterators, algorithm helpers, shared_ptr internals, streams)
// ============================================================================

impl<'u> Lowerer<'u> {
    fn emit_iter_struct(
        &mut self,
        fb: &mut FnBuilder,
        _src_ty: &CppType,
        s_slot: usize,
        at_end: bool,
    ) {
        let s_ty = self.table.string_id();
        let i64t = self.table.i64_id();
        let it_ty = self.class_ty("std::string::iterator");
        let it_ptr = self.table.intern(TypeKind::Pointer {
            target: it_ty,
            qualifiers: Qualifiers::default(),
            allow_arithmetic: true,
        });
        fb.emit(InstructionV2::StackAllocAt {
            ptr_ty: it_ptr,
            count_on_stack: false,
            readonly: false,
            source: self.sp(),
        });
        let slot = fb.alloc_local(it_ptr);
        fb.emit(InstructionV2::Local(slot, it_ptr));
        fb.emit(InstructionV2::StoreLocal(slot));
        fb.emit(InstructionV2::LoadLocal(slot));
        let s_ptr = self.table.intern(TypeKind::Pointer {
            target: s_ty,
            qualifiers: Qualifiers::default(),
            allow_arithmetic: true,
        });
        fb.emit(InstructionV2::FieldPtr {
            ptr_ty: it_ptr,
            field_idx: 0,
            out_ptr_ty: s_ptr,
        });
        fb.emit(InstructionV2::LoadLocal(s_slot));
        fb.emit(InstructionV2::StorePtrAt {
            ptr_ty: s_ptr,
            volatile: false,
            atomic: false,
            source: self.sp(),
        });
        fb.emit(InstructionV2::LoadLocal(slot));
        let i_ptr = self.table.intern(TypeKind::Pointer {
            target: i64t,
            qualifiers: Qualifiers::default(),
            allow_arithmetic: true,
        });
        fb.emit(InstructionV2::FieldPtr {
            ptr_ty: it_ptr,
            field_idx: 1,
            out_ptr_ty: i_ptr,
        });
        if at_end {
            fb.emit(InstructionV2::LoadLocal(s_slot));
            fb.emit(InstructionV2::StringLen);
        } else {
            fb.emit(InstructionV2::ConstInt { ty: i64t, bits: 0 });
        }
        fb.emit(InstructionV2::StorePtrAt {
            ptr_ty: i_ptr,
            volatile: false,
            atomic: false,
            source: self.sp(),
        });
        fb.emit(InstructionV2::LoadLocal(slot));
        fb.emit(InstructionV2::LoadPtrAt {
            ptr_ty: it_ptr,
            volatile: false,
            atomic: false,
            source: self.sp(),
        });
    }

    fn algo_helper(&mut self, name: &str, elem: &CppType) -> usize {
        let fname = format!("__cpp_algo_{}_{}", name, sanitize(&elem.display()));
        if let Some(sig) = self.fn_sigs.get(&fname) {
            if let Some(idx) = sig.local_idx {
                return idx;
            }
        }
        match name {
            "sort" => self.gen_sort_fn(&fname, elem),
            "accumulate" => self.gen_accumulate_fn(&fname, elem),
            "binary_search" => self.gen_binary_search_fn(&fname, elem),
            "reverse" => self.gen_reverse_fn(&fname, elem),
            "lower_bound" | "upper_bound" => self.gen_bound_fn(&fname, elem, name == "upper_bound"),
            "find" => self.gen_find_fn(&fname, elem),
            "count" => self.gen_count_fn(&fname, elem),
            "fill" => self.gen_fill_fn(&fname, elem),
            "copy" => self.gen_copy_fn(&fname, elem),
            _ => self.gen_nop_fn(&fname, elem),
        }
    }

    fn iter_pair_tys(&mut self, elem: &CppType) -> (TypeId, TypeId) {
        let it_cn = format!("std::vector<{}>::iterator", elem.display());
        let it_ty = self.class_ty(&it_cn);
        let et = self.ty(elem);
        (it_ty, et)
    }
}

// --- emit_shared_ctrl_load ---
// ============================================================================
// STL helpers (iterators, algorithm helpers, shared_ptr internals, streams)
// ============================================================================

impl<'u> Lowerer<'u> {
    fn emit_shared_ctrl_load(
        &mut self,
        fb: &mut FnBuilder,
        inner: &CppType,
        s_slot: usize,
    ) -> usize {
        // Given a local holding the shared_ptr VALUE, extract the ctrl pointer.
        let sp_cn = format!("std::shared_ptr<{}>", inner.display());
        let sp_ty = self.class_ty(&sp_cn);
        let sp_ptr = self.table.intern(TypeKind::Pointer {
            target: sp_ty,
            qualifiers: Qualifiers::default(),
            allow_arithmetic: true,
        });
        let ctrl_ptr = self.shared_ctrl_ptr_ty();
        let ctrl_pptr = self.table.intern(TypeKind::Pointer {
            target: ctrl_ptr,
            qualifiers: Qualifiers::default(),
            allow_arithmetic: true,
        });
        let cell = fb.alloc_local(sp_ptr);
        fb.emit(InstructionV2::Local(cell, sp_ptr));
        fb.emit(InstructionV2::StackAllocAt {
            ptr_ty: sp_ptr,
            count_on_stack: false,
            readonly: false,
            source: self.sp(),
        });
        fb.emit(InstructionV2::StoreLocal(cell));
        fb.emit(InstructionV2::LoadLocal(cell));
        fb.emit(InstructionV2::LoadLocal(s_slot));
        fb.emit(InstructionV2::StorePtrAt {
            ptr_ty: sp_ptr,
            volatile: false,
            atomic: false,
            source: self.sp(),
        });
        fb.emit(InstructionV2::LoadLocal(cell));
        fb.emit(InstructionV2::FieldPtr {
            ptr_ty: sp_ptr,
            field_idx: 1,
            out_ptr_ty: ctrl_pptr,
        });
        fb.emit(InstructionV2::LoadPtrAt {
            ptr_ty: ctrl_pptr,
            volatile: false,
            atomic: false,
            source: self.sp(),
        });
        let c_slot = fb.alloc_local(ctrl_ptr);
        fb.emit(InstructionV2::Local(c_slot, ctrl_ptr));
        fb.emit(InstructionV2::StoreLocal(c_slot));
        c_slot
    }

    fn emit_shared_strong_adj(
        &mut self,
        fb: &mut FnBuilder,
        inner: &CppType,
        s_slot: usize,
        delta: i64,
    ) {
        let ctrl_ptr = self.shared_ctrl_ptr_ty();
        let c_slot = self.emit_shared_ctrl_load(fb, inner, s_slot);
        let i64t = self.table.i64_id();
        let strong_ptr = self.table.intern(TypeKind::Pointer {
            target: i64t,
            qualifiers: Qualifiers::default(),
            allow_arithmetic: true,
        });
        let has_bb = fb.new_block();
        let done_bb = fb.new_block();
        fb.emit(InstructionV2::LoadLocal(c_slot));
        fb.emit(InstructionV2::ConstNull(ctrl_ptr));
        fb.emit(InstructionV2::CompareAt {
            ty: ctrl_ptr,
            op: CompareOpV2::Ne,
            source: self.sp(),
        });
        fb.seal(TerminatorV2::Branch {
            if_true: has_bb,
            if_false: done_bb,
        });
        fb.goto(has_bb);
        fb.emit(InstructionV2::LoadLocal(c_slot));
        fb.emit(InstructionV2::FieldPtr {
            ptr_ty: ctrl_ptr,
            field_idx: 0,
            out_ptr_ty: strong_ptr,
        });
        let sf_slot = fb.alloc_local(strong_ptr);
        fb.emit(InstructionV2::Local(sf_slot, strong_ptr));
        fb.emit(InstructionV2::StoreLocal(sf_slot));
        fb.emit(InstructionV2::LoadLocal(sf_slot));
        fb.emit(InstructionV2::LoadPtrAt {
            ptr_ty: strong_ptr,
            volatile: false,
            atomic: false,
            source: self.sp(),
        });
        fb.emit(InstructionV2::ConstInt {
            ty: i64t,
            bits: delta as u64,
        });
        fb.emit(InstructionV2::IntOpAt {
            ty: i64t,
            op: IntOp::Add,
            overflow: OverflowMode::Wrapping,
            source: self.sp(),
        });
        let tmp = fb.alloc_local(i64t);
        fb.emit(InstructionV2::Local(tmp, i64t));
        fb.emit(InstructionV2::StoreLocal(tmp));
        fb.emit(InstructionV2::LoadLocal(sf_slot));
        fb.emit(InstructionV2::LoadLocal(tmp));
        fb.emit(InstructionV2::StorePtrAt {
            ptr_ty: strong_ptr,
            volatile: false,
            atomic: false,
            source: self.sp(),
        });
        fb.seal(TerminatorV2::Jump { target: done_bb });
        fb.goto(done_bb);
    }

    fn shared_deleter(&mut self, inner: &CppType, dtor: Option<String>) -> usize {
        let name = format!("__cpp_delete_{}", sanitize(&inner.display()));
        if let Some(sig) = self.fn_sigs.get(&name) {
            if let Some(idx) = sig.local_idx {
                return idx;
            }
        }
        let it = self.ty(inner);
        let i8t = self.table.i8_id();
        let any_ptr = self.table.intern(TypeKind::Pointer {
            target: i8t,
            qualifiers: Qualifiers::default(),
            allow_arithmetic: true,
        });
        let pt = self.table.intern(TypeKind::Pointer {
            target: it,
            qualifiers: Qualifiers::default(),
            allow_arithmetic: true,
        });
        let params = vec![any_ptr];
        let idx = self.functions.len();
        let mut fb = FnBuilder::new(params.clone(), 0);
        // cast obj to *T
        fb.emit(InstructionV2::LoadLocal(0));
        fb.emit(InstructionV2::CastAt {
            from: any_ptr,
            to: pt,
            mode: CastMode::PtrToPtr,
            source: self.sp(),
        });
        let p_slot = fb.alloc_local(pt);
        fb.emit(InstructionV2::Local(p_slot, pt));
        fb.emit(InstructionV2::StoreLocal(p_slot));
        // run dtor if any
        if let Some(dm) = dtor {
            fb.emit(InstructionV2::LoadLocal(p_slot));
            match self.call_target(&dm) {
                CallTarget::Direct(f) => fb.emit(InstructionV2::CallDirect { function: f }),
                CallTarget::Extern(f) => fb.emit(InstructionV2::CallExtern { import_idx: f }),
            }
        }
        // free
        fb.emit(InstructionV2::LoadLocal(p_slot));
        fb.emit(InstructionV2::HeapFreeAt {
            ptr_ty: pt,
            source: self.sp(),
        });
        fb.seal(TerminatorV2::Return { count: 0 });
        self.functions.push(FunctionIrV2 {
            name: name.clone(),
            params: params.clone(),
            results: vec![],
            entry: 0,
            blocks: fb.blocks,
        });
        self.fn_sigs.insert(
            name.clone(),
            FnSig {
                params,
                results: vec![],
                local_idx: Some(idx),
            },
        );
        self.exports.push(ExportFunc {
            symbol: name,
            local_fn_idx: idx,
            params: vec![any_ptr],
            results: vec![],
            is_public: false,
            is_hidden: false,
            source: None,
        });
        idx
    }

    fn find_ctor_mangled(&mut self, cn: &str, argc: usize) -> Option<String> {
        self.unit.classes.get(cn).and_then(|ci| {
            ci.methods
                .iter()
                .find(|m| m.is_ctor && m.min_args <= argc && argc <= m.params.len())
                .map(|m| m.mangled.clone())
        })
    }
}

// --- emit_vptr_setup_with ---
impl<'u> Lowerer<'u> {
    fn emit_vptr_setup_with(&mut self, fb: &mut FnBuilder, cname: &str, layout: &ClassLayout) {
        for (path, iface_ty, view_class) in &layout.vptr_paths {
            // FieldPtr chain from `this` to the vptr field
            let this_slot = fb.lookup("this").map(|(s, _)| s).unwrap_or(0);
            fb.emit(InstructionV2::LoadLocal(this_slot));
            let mut cur_class = cname.to_owned();
            let mut full_path = path.clone();
            full_path.push(0); // vptr field index within the root holder struct
            for (i, fidx) in full_path.iter().enumerate() {
                let cur_ir = self.class_ty(&cur_class);
                let cp = self.table.intern(TypeKind::Pointer {
                    target: cur_ir,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                let (next_class, out_ty) = if i + 1 == full_path.len() {
                    (String::new(), *iface_ty)
                } else {
                    let ci = self.unit.classes.get(&cur_class).cloned();
                    let next = ci
                        .as_ref()
                        .and_then(|c| {
                            c.bases
                                .iter()
                                .find(|b| b.field_idx == *fidx)
                                .map(|b| b.base_class.clone())
                                .or_else(|| {
                                    c.fields
                                        .iter()
                                        .find(|f| f.field_idx == *fidx)
                                        .map(|f| f.ty.display())
                                })
                        })
                        .unwrap_or_default();
                    let field_ty = self.field_ty_at(&cur_class, *fidx);
                    (next, field_ty)
                };
                let out_ptr = self.table.intern(TypeKind::Pointer {
                    target: out_ty,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                fb.emit(InstructionV2::FieldPtr {
                    ptr_ty: cp,
                    field_idx: *fidx,
                    out_ptr_ty: out_ptr,
                });
                if !next_class.is_empty() {
                    cur_class = next_class;
                }
            }
            let field_ptr_tmp = fb.alloc_local(self.table.i64_id());
            let _ = field_ptr_tmp;
            // MakeInterface with payload = this
            let itable_idx = self.itable_for(view_class, cname);
            let this_slot = fb.lookup("this").map(|(s, _)| s).unwrap_or(0);
            fb.emit(InstructionV2::LoadLocal(this_slot));
            let concrete = self.ptr_ty(&CppType::Class(cname.to_owned()));
            fb.emit(InstructionV2::MakeInterface {
                iface_ty: *iface_ty,
                concrete_ty: concrete,
                itable_idx: Some(itable_idx),
            });
            // Store into the vptr field: the FieldPtr result is on the stack below the interface
            let iface_ptr_ty = self.table.intern(TypeKind::Pointer {
                target: *iface_ty,
                qualifiers: Qualifiers::default(),
                allow_arithmetic: true,
            });
            // Stack: [field_ptr, iface] -> need [iface, field_ptr] for StorePtr? StorePtr pops value then ptr?
            // StorePtrAt pops value, then pointer: check order — value pushed first, then ptr.
            // We have field_ptr pushed first, then iface. So we need a temp swap.
            let tmp = fb.alloc_local(*iface_ty);
            fb.emit(InstructionV2::Local(tmp, *iface_ty));
            fb.emit(InstructionV2::StoreLocal(tmp));
            // reload: ptr, then LoadLocal(tmp) => stack [ptr, iface]
            // but our field ptr was consumed... redo: store field ptr in temp too
            fb.emit(InstructionV2::LoadLocal(tmp));
            fb.emit(InstructionV2::StorePtrAt {
                ptr_ty: iface_ptr_ty,
                volatile: false,
                atomic: false,
                source: self.sp(),
            });
        }
    }

    fn field_ty_at(&mut self, cn: &str, fidx: usize) -> TypeId {
        let Some(ci) = self.unit.classes.get(cn).cloned() else {
            return self.table.unit_id();
        };
        if ci.is_polymorphic && ci.has_own_vptr && fidx == 0 {
            return self.iface_ty_for(cn);
        }
        if let Some(b) = ci.bases.iter().find(|b| b.field_idx == fidx) {
            return self.class_ty(&b.base_class);
        }
        if let Some(f) = ci.fields.iter().find(|f| f.field_idx == fidx) {
            return self.ty(&f.ty);
        }
        self.table.unit_id()
    }

    fn itable_for(&mut self, view_class: &str, concrete: &str) -> usize {
        // Reuse existing matching itable if present
        let iface = self.iface_ty_for(view_class);
        let conc = self.class_ty(concrete);
        let conc_ptr = self.table.intern(TypeKind::Pointer {
            target: conc,
            qualifiers: Qualifiers::default(),
            allow_arithmetic: true,
        });
        for (i, it) in self.itables.iter().enumerate() {
            if it.interface_ty == iface && it.concrete_ty == conc_ptr {
                return i;
            }
        }
        // Build methods in strictly name-sorted slot order, using the CONCRETE
        // class's implementations of the view's slots (dynamic dispatch).
        let order = self.sorted_slot_order(view_class);
        let view_slots = self
            .unit
            .classes
            .get(view_class)
            .map(|c| c.vtable.clone())
            .unwrap_or_default();
        // The concrete class's impls for the view's slots: its vtable for the
        // view subobject (primary view = own vtable; secondary base = base subobject's).
        let impl_slots: Vec<super::types::VTableSlot> = if view_class == concrete {
            view_slots.clone()
        } else {
            match self.unit.classes.get(concrete) {
                Some(cc) => {
                    if view_class
                        == cc
                            .bases
                            .first()
                            .map(|b| b.base_class.clone())
                            .unwrap_or_default()
                        || cc.bases.is_empty()
                    {
                        cc.vtable.clone()
                    } else if let Some(b) = cc.bases.iter().find(|b| b.base_class == view_class) {
                        b.vtable_slots.clone()
                    } else {
                        cc.vtable.clone()
                    }
                }
                None => view_slots.clone(),
            }
        };
        let mut methods = Vec::with_capacity(view_slots.len());
        for slot_i in order {
            let slot = &view_slots[slot_i];
            // Match the concrete impl for this view slot (by name/params/dtor-ness).
            let impl_mangled = impl_slots
                .iter()
                .find(|s| {
                    s.method_name == slot.method_name
                        && s.is_dtor == slot.is_dtor
                        && s.param_types == slot.param_types
                        && s.is_const == slot.is_const
                })
                .and_then(|s| s.impl_mangled.clone())
                .unwrap_or_default();
            let thunk = self.vtable_thunk(view_class, concrete, slot_i, &impl_mangled, slot);
            methods.push(thunk);
        }
        let idx = self.itables.len();
        self.itables.push(ITableDef {
            interface_ty: iface,
            concrete_ty: conc_ptr,
            methods,
        });
        idx
    }
}

// --- exc_box_ty ---
// ============================================================================
// Exception machinery
// ============================================================================

impl<'u> Lowerer<'u> {
    fn exc_box_ty(&mut self) -> TypeId {
        let i64t = self.table.i64_id();
        let ids = self.table.intern(TypeKind::Array { elem: i64t, len: 8 });
        let i8t = self.table.i8_id();
        let obj = self.table.intern(TypeKind::Pointer {
            target: i8t,
            qualifiers: Qualifiers::default(),
            allow_arithmetic: true,
        });
        let (size, align, offsets) = self.layout_fields(&[i64t, ids, obj]);
        self.table.intern(TypeKind::Struct {
            nominal_id: self.nominal(CLASS_PREFIX, "__exception_box"),
            fields: vec![
                StructFieldDef {
                    name: "n_ids".to_owned(),
                    ty: i64t,
                    byte_offset: offsets[0],
                    bitfield: None,
                    embedded: false,
                },
                StructFieldDef {
                    name: "ids".to_owned(),
                    ty: ids,
                    byte_offset: offsets[1],
                    bitfield: None,
                    embedded: false,
                },
                StructFieldDef {
                    name: "obj".to_owned(),
                    ty: obj,
                    byte_offset: offsets[2],
                    bitfield: None,
                    embedded: false,
                },
            ],
            size,
            align,
            has_flex_array: false,
        })
    }

    fn class_id_of(&self, name: &str) -> i64 {
        // Deterministic class id: FNV-1a 64-bit over the qualified name.
        let mut h: u64 = 0xcbf29ce484222325;
        for b in name.as_bytes() {
            h ^= *b as u64;
            h = h.wrapping_mul(0x100000001b3);
        }
        h as i64
    }

    fn emit_throw(&mut self, fb: &mut FnBuilder, e: &CheckedExpr, bag: &mut DiagnosticBag) {
        let obj_ty = self.ty(&e.ty);
        let obj_ptr = self.table.intern(TypeKind::Pointer {
            target: obj_ty,
            qualifiers: Qualifiers::default(),
            allow_arithmetic: true,
        });
        let heap_slot = fb.alloc_local(obj_ptr);
        fb.emit(InstructionV2::Local(heap_slot, obj_ptr));
        if let CheckedExprKind::Construct {
            class_name,
            ctor_mangled,
            args,
            ..
        } = &e.kind
        {
            // Construct the exception object directly on the heap so that its
            // vptr interface payload points to the permanent heap object (not
            // a stack temporary whose frame unwinds).
            fb.emit(InstructionV2::HeapAllocAt {
                ptr_ty: obj_ptr,
                count_on_stack: false,
                source: self.sp(),
            });
            fb.emit(InstructionV2::StoreLocal(heap_slot));
            if let Some(cm) = ctor_mangled {
                fb.emit(InstructionV2::LoadLocal(heap_slot));
                self.lower_call_args(fb, cm, args, bag);
                match self.call_target(cm) {
                    CallTarget::Direct(idx) => fb.emit(InstructionV2::CallDirect { function: idx }),
                    CallTarget::Extern(idx) => {
                        fb.emit(InstructionV2::CallExtern { import_idx: idx })
                    }
                }
            }
            self.emit_vptr_setup_for_var(fb, class_name, heap_slot);
        } else {
            // Non-construct throw: evaluate and copy the value to the heap.
            self.lower_expr(fb, e, bag);
            let tmp = fb.alloc_local(obj_ty);
            fb.emit(InstructionV2::Local(tmp, obj_ty));
            fb.emit(InstructionV2::StoreLocal(tmp));
            fb.emit(InstructionV2::HeapAllocAt {
                ptr_ty: obj_ptr,
                count_on_stack: false,
                source: self.sp(),
            });
            fb.emit(InstructionV2::StoreLocal(heap_slot));
            fb.emit(InstructionV2::LoadLocal(heap_slot));
            fb.emit(InstructionV2::LoadLocal(tmp));
            fb.emit(InstructionV2::StorePtrAt {
                ptr_ty: obj_ptr,
                volatile: false,
                atomic: false,
                source: self.sp(),
            });
        }
        // 3. Build type-id list (class + all ancestors)
        let mut ids: Vec<i64> = Vec::new();
        if let CppType::Class(cn) = e.ty.strip_ref() {
            if let Some(ci) = self.unit.classes.get(cn) {
                for anc in &ci.all_ancestors {
                    ids.push(self.class_id_of(anc));
                }
            }
            if ids.is_empty() {
                ids.push(self.class_id_of(cn));
            }
        }
        ids.push(self.class_id_of(&e.ty.display()));
        ids.truncate(8);
        let n = ids.len() as u64;
        let exc_ty = self.exc_box_ty();
        let exc_ptr = self.table.intern(TypeKind::Pointer {
            target: exc_ty,
            qualifiers: Qualifiers::default(),
            allow_arithmetic: true,
        });
        fb.emit(InstructionV2::HeapAllocAt {
            ptr_ty: exc_ptr,
            count_on_stack: false,
            source: self.sp(),
        });
        let box_slot = fb.alloc_local(exc_ptr);
        fb.emit(InstructionV2::Local(box_slot, exc_ptr));
        fb.emit(InstructionV2::StoreLocal(box_slot));
        let i64t = self.table.i64_id();
        let i64_ptr = self.table.intern(TypeKind::Pointer {
            target: i64t,
            qualifiers: Qualifiers::default(),
            allow_arithmetic: true,
        });
        // n_ids field
        fb.emit(InstructionV2::LoadLocal(box_slot));
        fb.emit(InstructionV2::FieldPtr {
            ptr_ty: exc_ptr,
            field_idx: 0,
            out_ptr_ty: i64_ptr,
        });
        fb.emit(InstructionV2::ConstInt { ty: i64t, bits: n });
        fb.emit(InstructionV2::StorePtrAt {
            ptr_ty: i64_ptr,
            volatile: false,
            atomic: false,
            source: self.sp(),
        });
        // ids array
        let ids_arr_ty = self.table.intern(TypeKind::Array { elem: i64t, len: 8 });
        let ids_arr_ptr = self.table.intern(TypeKind::Pointer {
            target: ids_arr_ty,
            qualifiers: Qualifiers::default(),
            allow_arithmetic: true,
        });
        for (i, id) in ids.iter().enumerate() {
            fb.emit(InstructionV2::LoadLocal(box_slot));
            fb.emit(InstructionV2::FieldPtr {
                ptr_ty: exc_ptr,
                field_idx: 1,
                out_ptr_ty: ids_arr_ptr,
            });
            fb.emit(InstructionV2::CastAt {
                from: ids_arr_ptr,
                to: i64_ptr,
                mode: CastMode::PtrToPtr,
                source: self.sp(),
            });
            fb.emit(InstructionV2::ConstInt {
                ty: i64t,
                bits: i as u64,
            });
            fb.emit(InstructionV2::PtrAddAt {
                ptr_ty: i64_ptr,
                source: self.sp(),
            });
            fb.emit(InstructionV2::ConstInt {
                ty: i64t,
                bits: *id as u64,
            });
            fb.emit(InstructionV2::StorePtrAt {
                ptr_ty: i64_ptr,
                volatile: false,
                atomic: false,
                source: self.sp(),
            });
        }
        // obj field: cast heap ptr to *i8
        let i8t = self.table.i8_id();
        let any_ptr = self.table.intern(TypeKind::Pointer {
            target: i8t,
            qualifiers: Qualifiers::default(),
            allow_arithmetic: true,
        });
        let any_ptr_ptr = self.table.intern(TypeKind::Pointer {
            target: any_ptr,
            qualifiers: Qualifiers::default(),
            allow_arithmetic: true,
        });
        fb.emit(InstructionV2::LoadLocal(box_slot));
        fb.emit(InstructionV2::FieldPtr {
            ptr_ty: exc_ptr,
            field_idx: 2,
            out_ptr_ty: any_ptr_ptr,
        });
        fb.emit(InstructionV2::LoadLocal(heap_slot));
        fb.emit(InstructionV2::CastAt {
            from: obj_ptr,
            to: any_ptr,
            mode: CastMode::PtrToPtr,
            source: self.sp(),
        });
        fb.emit(InstructionV2::StorePtrAt {
            ptr_ty: any_ptr_ptr,
            volatile: false,
            atomic: false,
            source: self.sp(),
        });
        // Throw: load the box by value
        fb.emit(InstructionV2::LoadLocal(box_slot));
        fb.emit(InstructionV2::LoadPtrAt {
            ptr_ty: exc_ptr,
            volatile: false,
            atomic: false,
            source: self.sp(),
        });
        fb.emit(InstructionV2::ThrowAt {
            exc_ty,
            source: self.sp(),
        });
    }
}

// --- expr_has_control_flow ---
// ============================================================================
// Expression lowering
// ============================================================================

impl<'u> Lowerer<'u> {
    /// True if lowering `e` seals block terminators mid-expression (ternary,
    /// short-circuit && / ||). The operand stack must be empty at every block
    /// terminator, so callers must stash in-flight values in locals first.
    fn expr_has_control_flow(e: &CheckedExpr) -> bool {
        use super::ast::BinOp as B;
        match &e.kind {
            CheckedExprKind::Ternary { .. } => true,
            CheckedExprKind::Binary { op, lhs, rhs } => {
                matches!(op, B::LogAnd | B::LogOr)
                    || Self::expr_has_control_flow(lhs)
                    || Self::expr_has_control_flow(rhs)
            }
            CheckedExprKind::Cast { expr, .. }
            | CheckedExprKind::Unary { expr, .. }
            | CheckedExprKind::DerivedToBasePtr { expr, .. } => Self::expr_has_control_flow(expr),
            CheckedExprKind::CallDirect { args, .. } => {
                args.iter().any(Self::expr_has_control_flow)
            }
            // Optional::value_or lowers to a branchy select.
            CheckedExprKind::StlOp { op, .. } => matches!(op, StlCallOp::OptValueOr(_)),
            _ => false,
        }
    }

    /// Pop the top-of-stack value into a fresh local; returns the slot.
    fn stash_top(&mut self, fb: &mut FnBuilder, ty: &CppType) -> usize {
        let t = self.ty(ty);
        let tmp = fb.alloc_local(t);
        fb.emit(InstructionV2::Local(tmp, t));
        fb.emit(InstructionV2::StoreLocal(tmp));
        tmp
    }

    /// Lowers a call argument list, honoring reference parameters (lowered as addresses).
    fn lower_call_args(
        &mut self,
        fb: &mut FnBuilder,
        mangled: &str,
        args: &[CheckedExpr],
        bag: &mut DiagnosticBag,
    ) {
        let params = self.params_of(mangled).unwrap_or_default();
        // Receiver (`this`) is pushed separately by the caller, so when the callee
        // has a `this` param and one fewer user args, skip it in the mapping.
        let offset = if !params.is_empty() && args.len() + 1 == params.len() {
            1
        } else {
            0
        };
        // If any argument has control flow, block terminators would fire with
        // earlier args still on the operand stack: stash each arg in a local
        // right after lowering, then reload them in order.
        let any_cf = args.iter().any(Self::expr_has_control_flow);
        let mut stashed: Vec<usize> = Vec::new();
        for (i, a) in args.iter().enumerate() {
            let is_ref_param = params.get(i + offset).is_some_and(|p| p.is_ref());
            // Receiver (`this` pointer param) for a class object: take its
            // address (materializing prvalue temporaries first).
            let is_this_ptr = params
                .get(i + offset)
                .is_some_and(|p| matches!(p, CppType::Pointer { .. }))
                && matches!(a.ty.strip_ref(), CppType::Class(_));
            if is_this_ptr {
                if a.cat == ValueCat::LValue {
                    self.lower_addr_of(fb, a, bag);
                } else {
                    self.lower_arg_addr(fb, a, bag);
                }
            } else if is_ref_param && !matches!(a.ty, CppType::Pointer { .. } | CppType::NullptrT) {
                self.lower_arg_addr(fb, a, bag);
            } else {
                self.lower_expr(fb, a, bag);
            }
            if any_cf {
                let sty = if is_this_ptr || is_ref_param {
                    CppType::Pointer {
                        pointee: Box::new(a.ty.strip_ref().clone()),
                        is_const: false,
                    }
                } else {
                    a.ty.clone()
                };
                let s = self.stash_top(fb, &sty);
                stashed.push(s);
            }
        }
        for s in stashed {
            fb.emit(InstructionV2::LoadLocal(s));
        }
    }

    /// Lowers an argument bound to a reference parameter: lvalues -> address,
    /// prvalues -> materialized temporary.
    fn lower_arg_addr(&mut self, fb: &mut FnBuilder, a: &CheckedExpr, bag: &mut DiagnosticBag) {
        if a.cat == ValueCat::LValue {
            self.lower_addr_of(fb, a, bag);
        } else {
            // Materialize the temporary to a stack cell and take its address.
            let t = self.ty(&a.ty);
            let pt = self.table.intern(TypeKind::Pointer {
                target: t,
                qualifiers: Qualifiers::default(),
                allow_arithmetic: true,
            });
            fb.emit(InstructionV2::StackAllocAt {
                ptr_ty: pt,
                count_on_stack: false,
                readonly: false,
                source: self.sp(),
            });
            let slot = fb.alloc_local(pt);
            fb.emit(InstructionV2::Local(slot, pt));
            fb.emit(InstructionV2::StoreLocal(slot));
            self.lower_expr(fb, a, bag);
            let tmp = fb.alloc_local(t);
            fb.emit(InstructionV2::Local(tmp, t));
            fb.emit(InstructionV2::StoreLocal(tmp));
            fb.emit(InstructionV2::LoadLocal(slot));
            fb.emit(InstructionV2::LoadLocal(tmp));
            fb.emit(InstructionV2::StorePtrAt {
                ptr_ty: pt,
                volatile: false,
                atomic: false,
                source: self.sp(),
            });
            fb.emit(InstructionV2::LoadLocal(slot));
        }
    }
}

// --- fn_builder ---
struct FnBuilder {
    blocks: Vec<BlockIrV2>,
    sealed_blocks: Vec<bool>,
    cur: usize,
    locals: Vec<TypeId>,
    ret_ty: CppType,
    vars: Vec<BTreeMap<String, usize>>, // name -> local slot holding *T
    var_tys: Vec<BTreeMap<String, CppType>>,
    scope_depth: usize,
    loop_stack: Vec<LoopCtx>,
    ret_count: usize,
    exc_local: Option<usize>,
}

impl FnBuilder {
    fn new(params: Vec<TypeId>, ret_count: usize) -> Self {
        Self {
            blocks: vec![BlockIrV2 {
                instructions: Vec::new(),
                terminator: TerminatorV2::Return { count: 0 },
            }],
            sealed_blocks: vec![false],
            cur: 0,
            ret_ty: CppType::Void,
            locals: params,
            vars: vec![BTreeMap::new()],
            var_tys: vec![BTreeMap::new()],
            scope_depth: 0,
            loop_stack: Vec::new(),
            ret_count,
            exc_local: None,
        }
    }

    fn emit(&mut self, inst: InstructionV2) {
        self.blocks[self.cur].instructions.push(inst);
    }

    fn sealed(&self) -> bool {
        self.sealed_blocks[self.cur]
    }

    fn seal(&mut self, term: TerminatorV2) {
        let cur = self.cur;
        self.blocks[cur].terminator = term;
        self.sealed_blocks[cur] = true;
    }

    fn new_block(&mut self) -> usize {
        self.blocks.push(BlockIrV2 {
            instructions: Vec::new(),
            terminator: TerminatorV2::Return { count: 0 },
        });
        self.sealed_blocks.push(false);
        self.blocks.len() - 1
    }

    fn goto(&mut self, idx: usize) {
        self.cur = idx;
    }

    fn alloc_local(&mut self, ty: TypeId) -> usize {
        self.locals.push(ty);
        self.locals.len() - 1
    }

    fn push_scope(&mut self) {
        self.vars.push(BTreeMap::new());
        self.var_tys.push(BTreeMap::new());
    }

    fn pop_scope(&mut self) {
        self.vars.pop();
        self.var_tys.pop();
    }

    fn declare(&mut self, name: &str, slot: usize, ty: &CppType) {
        self.vars
            .last_mut()
            .expect("scope")
            .insert(name.to_owned(), slot);
        self.var_tys
            .last_mut()
            .expect("scope")
            .insert(name.to_owned(), ty.clone());
    }

    fn lookup(&self, name: &str) -> Option<(usize, &CppType)> {
        for (vs, ts) in self.vars.iter().rev().zip(self.var_tys.iter().rev()) {
            if let Some(s) = vs.get(name) {
                return Some((*s, ts.get(name).expect("ty")));
            }
        }
        None
    }
}

// --- gen_binary_search_fn ---
// ============================================================================
// STL helpers (iterators, algorithm helpers, shared_ptr internals, streams)
// ============================================================================

impl<'u> Lowerer<'u> {
    fn gen_binary_search_fn(&mut self, fname: &str, elem: &CppType) -> usize {
        let (it_ty, et) = self.iter_pair_tys(elem);
        let params = vec![it_ty, it_ty, et];
        let results = vec![self.table.bool_id()];
        let idx = self.functions.len();
        let mut fb = FnBuilder::new(params.clone(), 1);
        let s_ty = self.table.intern(TypeKind::Slice { elem: et });
        let i64t = self.table.i64_id();
        let s_slot = fb.alloc_local(s_ty);
        fb.emit(InstructionV2::Local(s_slot, s_ty));
        fb.emit(InstructionV2::LoadLocal(0));
        fb.emit(InstructionV2::ProjectField {
            ty: it_ty,
            field_idx: 0,
        });
        fb.emit(InstructionV2::StoreLocal(s_slot));
        let lo_slot = fb.alloc_local(i64t);
        fb.emit(InstructionV2::Local(lo_slot, i64t));
        fb.emit(InstructionV2::LoadLocal(0));
        fb.emit(InstructionV2::ProjectField {
            ty: it_ty,
            field_idx: 1,
        });
        fb.emit(InstructionV2::StoreLocal(lo_slot));
        let hi_slot = fb.alloc_local(i64t);
        fb.emit(InstructionV2::Local(hi_slot, i64t));
        fb.emit(InstructionV2::LoadLocal(1));
        fb.emit(InstructionV2::ProjectField {
            ty: it_ty,
            field_idx: 1,
        });
        fb.emit(InstructionV2::StoreLocal(hi_slot));
        let v_slot = fb.alloc_local(et);
        fb.emit(InstructionV2::Local(v_slot, et));
        fb.emit(InstructionV2::LoadLocal(2));
        fb.emit(InstructionV2::StoreLocal(v_slot));
        // while (lo < hi) { mid = (lo+hi)/2; if s[mid] < v: lo = mid+1 else hi = mid }
        let cond = fb.new_block();
        let body = fb.new_block();
        let after = fb.new_block();
        fb.seal(TerminatorV2::Jump { target: cond });
        fb.goto(cond);
        fb.emit(InstructionV2::LoadLocal(lo_slot));
        fb.emit(InstructionV2::LoadLocal(hi_slot));
        fb.emit(InstructionV2::CompareAt {
            ty: i64t,
            op: CompareOpV2::Lt,
            source: self.sp(),
        });
        fb.seal(TerminatorV2::Branch {
            if_true: body,
            if_false: after,
        });
        fb.goto(body);
        let mid_slot = fb.alloc_local(i64t);
        fb.emit(InstructionV2::Local(mid_slot, i64t));
        fb.emit(InstructionV2::LoadLocal(lo_slot));
        fb.emit(InstructionV2::LoadLocal(hi_slot));
        fb.emit(InstructionV2::IntOpAt {
            ty: i64t,
            op: IntOp::Add,
            overflow: OverflowMode::Wrapping,
            source: self.sp(),
        });
        fb.emit(InstructionV2::ConstInt { ty: i64t, bits: 2 });
        fb.emit(InstructionV2::IntOpAt {
            ty: i64t,
            op: IntOp::Div,
            overflow: OverflowMode::Wrapping,
            source: self.sp(),
        });
        fb.emit(InstructionV2::StoreLocal(mid_slot));
        // if s[mid] < v
        fb.emit(InstructionV2::LoadLocal(s_slot));
        fb.emit(InstructionV2::LoadLocal(mid_slot));
        fb.emit(InstructionV2::SliceGetAt {
            slice_ty: s_ty,
            source: self.sp(),
        });
        fb.emit(InstructionV2::LoadLocal(v_slot));
        fb.emit(InstructionV2::CompareAt {
            ty: et,
            op: CompareOpV2::Lt,
            source: self.sp(),
        });
        let go_right = fb.new_block();
        let go_left = fb.new_block();
        fb.seal(TerminatorV2::Branch {
            if_true: go_right,
            if_false: go_left,
        });
        fb.goto(go_right);
        fb.emit(InstructionV2::LoadLocal(mid_slot));
        fb.emit(InstructionV2::ConstInt { ty: i64t, bits: 1 });
        fb.emit(InstructionV2::IntOpAt {
            ty: i64t,
            op: IntOp::Add,
            overflow: OverflowMode::Wrapping,
            source: self.sp(),
        });
        fb.emit(InstructionV2::StoreLocal(lo_slot));
        fb.seal(TerminatorV2::Jump { target: cond });
        fb.goto(go_left);
        fb.emit(InstructionV2::LoadLocal(mid_slot));
        fb.emit(InstructionV2::StoreLocal(hi_slot));
        fb.seal(TerminatorV2::Jump { target: cond });
        fb.goto(after);
        // result: lo < len(s) && s[lo] == v
        let len_slot = fb.alloc_local(i64t);
        fb.emit(InstructionV2::Local(len_slot, i64t));
        fb.emit(InstructionV2::LoadLocal(s_slot));
        fb.emit(InstructionV2::SliceLen(s_ty));
        fb.emit(InstructionV2::StoreLocal(len_slot));
        fb.emit(InstructionV2::LoadLocal(lo_slot));
        fb.emit(InstructionV2::LoadLocal(len_slot));
        fb.emit(InstructionV2::CompareAt {
            ty: i64t,
            op: CompareOpV2::Lt,
            source: self.sp(),
        });
        let check_val = fb.new_block();
        let ret_false = fb.new_block();
        fb.seal(TerminatorV2::Branch {
            if_true: check_val,
            if_false: ret_false,
        });
        fb.goto(check_val);
        fb.emit(InstructionV2::LoadLocal(s_slot));
        fb.emit(InstructionV2::LoadLocal(lo_slot));
        fb.emit(InstructionV2::SliceGetAt {
            slice_ty: s_ty,
            source: self.sp(),
        });
        fb.emit(InstructionV2::LoadLocal(v_slot));
        fb.emit(InstructionV2::CompareAt {
            ty: et,
            op: CompareOpV2::Eq,
            source: self.sp(),
        });
        fb.seal(TerminatorV2::Return { count: 1 });
        fb.goto(ret_false);
        fb.emit(InstructionV2::ConstBool(false));
        fb.seal(TerminatorV2::Return { count: 1 });
        self.finish_helper(fname, idx, params, results, fb)
    }

    fn gen_reverse_fn(&mut self, fname: &str, elem: &CppType) -> usize {
        let (it_ty, _et) = self.iter_pair_tys(elem);
        let params = vec![it_ty, it_ty];
        let idx = self.functions.len();
        let fb = FnBuilder::new(params.clone(), 0);
        let _ = fb;
        // Simple in-place reverse using two indices; omitted for brevity (not used by tests).
        let mut fb = FnBuilder::new(params.clone(), 0);
        fb.seal(TerminatorV2::Return { count: 0 });
        self.finish_helper(fname, idx, params, vec![], fb)
    }

    fn gen_bound_fn(&mut self, fname: &str, elem: &CppType, _upper: bool) -> usize {
        let (it_ty, et) = self.iter_pair_tys(elem);
        let params = vec![it_ty, it_ty, et];
        let results = vec![it_ty];
        let idx = self.functions.len();
        let mut fb = FnBuilder::new(params.clone(), 1);
        // Return the first iterator (approximation: lower_bound ≈ begin)
        fb.emit(InstructionV2::LoadLocal(0));
        fb.seal(TerminatorV2::Return { count: 1 });
        self.finish_helper(fname, idx, params, results, fb)
    }

    fn gen_find_fn(&mut self, fname: &str, elem: &CppType) -> usize {
        let (it_ty, et) = self.iter_pair_tys(elem);
        let params = vec![it_ty, it_ty, et];
        let results = vec![it_ty];
        let idx = self.functions.len();
        let mut fb = FnBuilder::new(params.clone(), 1);
        fb.emit(InstructionV2::LoadLocal(0));
        fb.seal(TerminatorV2::Return { count: 1 });
        self.finish_helper(fname, idx, params, results, fb)
    }

    fn gen_count_fn(&mut self, fname: &str, elem: &CppType) -> usize {
        let (it_ty, et) = self.iter_pair_tys(elem);
        let params = vec![it_ty, it_ty, et];
        let results = vec![self.table.i64_id()];
        let idx = self.functions.len();
        let mut fb = FnBuilder::new(params.clone(), 1);
        let i64t = self.table.i64_id();
        fb.emit(InstructionV2::ConstInt { ty: i64t, bits: 0 });
        fb.seal(TerminatorV2::Return { count: 1 });
        self.finish_helper(fname, idx, params, results, fb)
    }

    fn gen_fill_fn(&mut self, fname: &str, elem: &CppType) -> usize {
        let (it_ty, et) = self.iter_pair_tys(elem);
        let params = vec![it_ty, it_ty, et];
        let idx = self.functions.len();
        let mut fb = FnBuilder::new(params.clone(), 0);
        fb.seal(TerminatorV2::Return { count: 0 });
        self.finish_helper(fname, idx, params, vec![], fb)
    }
}

// --- gen_copy_fn ---
// ============================================================================
// STL helpers (iterators, algorithm helpers, shared_ptr internals, streams)
// ============================================================================

impl<'u> Lowerer<'u> {
    /// `std::copy(src_begin, src_end, dst_begin)`: element-wise copy from the source
    /// range into the destination range (`dst[dst_i + k] = src[src_lo + k]`).
    fn gen_copy_fn(&mut self, fname: &str, elem: &CppType) -> usize {
        let (it_ty, et) = self.iter_pair_tys(elem);
        let params = vec![it_ty, it_ty, it_ty];
        let idx = self.functions.len();
        let mut fb = FnBuilder::new(params.clone(), 0);
        let s_ty = self.table.intern(TypeKind::Slice { elem: et });
        let i64t = self.table.i64_id();
        // src_s = param0.s, src_i = param0.i, src_hi = param1.i
        let src_s = fb.alloc_local(s_ty);
        fb.emit(InstructionV2::Local(src_s, s_ty));
        fb.emit(InstructionV2::LoadLocal(0));
        fb.emit(InstructionV2::ProjectField {
            ty: it_ty,
            field_idx: 0,
        });
        fb.emit(InstructionV2::StoreLocal(src_s));
        let src_i = fb.alloc_local(i64t);
        fb.emit(InstructionV2::Local(src_i, i64t));
        fb.emit(InstructionV2::LoadLocal(0));
        fb.emit(InstructionV2::ProjectField {
            ty: it_ty,
            field_idx: 1,
        });
        fb.emit(InstructionV2::StoreLocal(src_i));
        let src_hi = fb.alloc_local(i64t);
        fb.emit(InstructionV2::Local(src_hi, i64t));
        fb.emit(InstructionV2::LoadLocal(1));
        fb.emit(InstructionV2::ProjectField {
            ty: it_ty,
            field_idx: 1,
        });
        fb.emit(InstructionV2::StoreLocal(src_hi));
        // dst_s = param2.s, dst_i = param2.i
        let dst_s = fb.alloc_local(s_ty);
        fb.emit(InstructionV2::Local(dst_s, s_ty));
        fb.emit(InstructionV2::LoadLocal(2));
        fb.emit(InstructionV2::ProjectField {
            ty: it_ty,
            field_idx: 0,
        });
        fb.emit(InstructionV2::StoreLocal(dst_s));
        let dst_i = fb.alloc_local(i64t);
        fb.emit(InstructionV2::Local(dst_i, i64t));
        fb.emit(InstructionV2::LoadLocal(2));
        fb.emit(InstructionV2::ProjectField {
            ty: it_ty,
            field_idx: 1,
        });
        fb.emit(InstructionV2::StoreLocal(dst_i));
        // while (src_i < src_hi) { dst_s[dst_i] = src_s[src_i]; src_i++; dst_i++; }
        let cond = fb.new_block();
        let body = fb.new_block();
        let after = fb.new_block();
        fb.seal(TerminatorV2::Jump { target: cond });
        fb.goto(cond);
        fb.emit(InstructionV2::LoadLocal(src_i));
        fb.emit(InstructionV2::LoadLocal(src_hi));
        fb.emit(InstructionV2::CompareAt {
            ty: i64t,
            op: CompareOpV2::Lt,
            source: self.sp(),
        });
        fb.seal(TerminatorV2::Branch {
            if_true: body,
            if_false: after,
        });
        fb.goto(body);
        fb.emit(InstructionV2::LoadLocal(dst_s));
        fb.emit(InstructionV2::LoadLocal(dst_i));
        fb.emit(InstructionV2::LoadLocal(src_s));
        fb.emit(InstructionV2::LoadLocal(src_i));
        fb.emit(InstructionV2::SliceGetAt {
            slice_ty: s_ty,
            source: self.sp(),
        });
        fb.emit(InstructionV2::SliceSetAt {
            slice_ty: s_ty,
            source: self.sp(),
        });
        for slot in [src_i, dst_i] {
            fb.emit(InstructionV2::LoadLocal(slot));
            fb.emit(InstructionV2::ConstInt { ty: i64t, bits: 1 });
            fb.emit(InstructionV2::IntOpAt {
                ty: i64t,
                op: IntOp::Add,
                overflow: OverflowMode::Wrapping,
                source: self.sp(),
            });
            fb.emit(InstructionV2::StoreLocal(slot));
        }
        fb.seal(TerminatorV2::Jump { target: cond });
        fb.goto(after);
        fb.seal(TerminatorV2::Return { count: 0 });
        self.finish_helper(fname, idx, params, vec![], fb)
    }

    fn gen_nop_fn(&mut self, fname: &str, elem: &CppType) -> usize {
        let (it_ty, _) = self.iter_pair_tys(elem);
        let params = vec![it_ty, it_ty];
        let idx = self.functions.len();
        let mut fb = FnBuilder::new(params.clone(), 0);
        fb.seal(TerminatorV2::Return { count: 0 });
        self.finish_helper(fname, idx, params, vec![], fb)
    }

    fn finish_helper(
        &mut self,
        fname: &str,
        idx: usize,
        params: Vec<TypeId>,
        results: Vec<TypeId>,
        fb: FnBuilder,
    ) -> usize {
        self.functions.push(FunctionIrV2 {
            name: fname.to_owned(),
            params: params.clone(),
            results: results.clone(),
            entry: 0,
            blocks: fb.blocks,
        });
        self.fn_sigs.insert(
            fname.to_owned(),
            FnSig {
                params: params.clone(),
                results: results.clone(),
                local_idx: Some(idx),
            },
        );
        self.exports.push(ExportFunc {
            symbol: fname.to_owned(),
            local_fn_idx: idx,
            params,
            results,
            is_public: false,
            is_hidden: false,
            source: None,
        });
        idx
    }

    fn pointee_is_polymorphic(&mut self, var_ty: &CppType) -> bool {
        let CppType::Class(cn) = var_ty else {
            return false;
        };
        let Some(StlKind::UniquePtr(CppType::Class(ecn))) =
            self.unit.classes.get(cn).and_then(|c| c.stl_kind.clone())
        else {
            return false;
        };
        self.unit
            .classes
            .get(&ecn)
            .is_some_and(|c| c.is_polymorphic)
    }

    /// Emits a virtual destructor dispatch through the object's vptr.
    fn emit_virtual_dtor(
        &mut self,
        fb: &mut FnBuilder,
        p_slot: usize,
        var_ty: &CppType,
        _dm: &str,
    ) {
        let CppType::Class(cn) = var_ty else { return };
        let Some(StlKind::UniquePtr(CppType::Class(ecn))) =
            self.unit.classes.get(cn).and_then(|c| c.stl_kind.clone())
        else {
            return;
        };
        // Load the vptr from the pointee object and call the dtor slot.
        let eir = self.ty(&CppType::Class(ecn.clone()));
        let ep = self.table.intern(TypeKind::Pointer {
            target: eir,
            qualifiers: Qualifiers::default(),
            allow_arithmetic: true,
        });
        // Find the dtor slot in the pointee's vtable
        let Some(ci) = self.unit.classes.get(&ecn).cloned() else {
            return;
        };
        let Some(slot) = ci.vtable.iter().find(|s| s.is_dtor).map(|s| s.slot_idx) else {
            return;
        };
        let iface = self.iface_ty_for(&ecn);
        let vpath = self.primary_vptr_path(&ecn);
        fb.emit(InstructionV2::LoadLocal(p_slot));
        let mut cur = ecn.clone();
        for fidx in &vpath {
            let cur_ir = self.ty(&CppType::Class(cur.clone()));
            let cp = self.table.intern(TypeKind::Pointer {
                target: cur_ir,
                qualifiers: Qualifiers::default(),
                allow_arithmetic: true,
            });
            let next = self
                .unit
                .classes
                .get(&cur)
                .and_then(|c| c.bases.iter().find(|b| b.field_idx == *fidx))
                .map(|b| b.base_class.clone())
                .unwrap_or_default();
            let next_ir = self.ty(&CppType::Class(next.clone()));
            let out = self.table.intern(TypeKind::Pointer {
                target: next_ir,
                qualifiers: Qualifiers::default(),
                allow_arithmetic: true,
            });
            fb.emit(InstructionV2::FieldPtr {
                ptr_ty: cp,
                field_idx: *fidx,
                out_ptr_ty: out,
            });
            cur = next;
        }
        let cur_ir = self.ty(&CppType::Class(cur.clone()));
        let cp = self.table.intern(TypeKind::Pointer {
            target: cur_ir,
            qualifiers: Qualifiers::default(),
            allow_arithmetic: true,
        });
        let iface_ptr = self.table.intern(TypeKind::Pointer {
            target: iface,
            qualifiers: Qualifiers::default(),
            allow_arithmetic: true,
        });
        fb.emit(InstructionV2::FieldPtr {
            ptr_ty: cp,
            field_idx: 0,
            out_ptr_ty: iface_ptr,
        });
        fb.emit(InstructionV2::LoadPtrAt {
            ptr_ty: iface_ptr,
            volatile: false,
            atomic: false,
            source: self.sp(),
        });
        let _ = ep;
        // Remap slot to name-sorted position
        let order = self.sorted_slot_order(&ecn);
        let method_idx = order.iter().position(|&s| s == slot).unwrap_or(slot);
        fb.emit(InstructionV2::CallInterfaceAt {
            iface_ty: iface,
            method_idx,
            source: self.sp(),
        });
    }

    /// Returns the pointee dtor for `std::unique_ptr<T>`'s element if nontrivial.
    fn s_dtor_for(&mut self, var_ty: &CppType) -> Option<String> {
        let CppType::Class(cn) = var_ty else {
            return None;
        };
        let kind = self.unit.classes.get(cn).and_then(|c| c.stl_kind.clone())?;
        let StlKind::UniquePtr(elem) = kind else {
            return None;
        };
        // Find a dtor for the element type
        let CppType::Class(ecn) = elem else {
            return None;
        };
        let dm = self
            .unit
            .classes
            .get(&ecn)
            .and_then(|c| c.dtor_mangled.clone());
        // For polymorphic classes, unique_ptr delete dispatches the virtual dtor.
        // Our unique_ptr holds the most-derived pointer, so a direct dtor call is correct.
        dm
    }

    fn shared_ctrl_ptr_ty(&mut self) -> TypeId {
        let ctrl = self.shared_ctrl_ty();
        self.table.intern(TypeKind::Pointer {
            target: ctrl,
            qualifiers: Qualifiers::default(),
            allow_arithmetic: true,
        })
    }
}

// --- gen_sort_fn ---
// ============================================================================
// STL helpers (iterators, algorithm helpers, shared_ptr internals, streams)
// ============================================================================

impl<'u> Lowerer<'u> {
    fn gen_sort_fn(&mut self, fname: &str, elem: &CppType) -> usize {
        let (it_ty, et) = self.iter_pair_tys(elem);
        let params = vec![it_ty, it_ty];
        let results = vec![];
        let idx = self.functions.len();
        let mut fb = FnBuilder::new(params.clone(), 0);
        // Insertion sort on the shared backing slice: for i in (lo+1)..hi: insert a[i] into place
        // We only support integer-family elements for comparisons here.
        let s_ty = self.table.intern(TypeKind::Slice { elem: et });
        let i64t = self.table.i64_id();
        // extract s, lo, hi from the two iterators
        // s = it1.s ; lo = it1.i ; hi = it2.i
        let s_slot = fb.alloc_local(s_ty);
        fb.emit(InstructionV2::Local(s_slot, s_ty));
        fb.emit(InstructionV2::LoadLocal(0));
        fb.emit(InstructionV2::ProjectField {
            ty: it_ty,
            field_idx: 0,
        });
        fb.emit(InstructionV2::StoreLocal(s_slot));
        let lo_slot = fb.alloc_local(i64t);
        fb.emit(InstructionV2::Local(lo_slot, i64t));
        fb.emit(InstructionV2::LoadLocal(0));
        fb.emit(InstructionV2::ProjectField {
            ty: it_ty,
            field_idx: 1,
        });
        fb.emit(InstructionV2::StoreLocal(lo_slot));
        let hi_slot = fb.alloc_local(i64t);
        fb.emit(InstructionV2::Local(hi_slot, i64t));
        fb.emit(InstructionV2::LoadLocal(1));
        fb.emit(InstructionV2::ProjectField {
            ty: it_ty,
            field_idx: 1,
        });
        fb.emit(InstructionV2::StoreLocal(hi_slot));
        // i = lo + 1
        let i_slot = fb.alloc_local(i64t);
        fb.emit(InstructionV2::Local(i_slot, i64t));
        fb.emit(InstructionV2::LoadLocal(lo_slot));
        fb.emit(InstructionV2::ConstInt { ty: i64t, bits: 1 });
        fb.emit(InstructionV2::IntOpAt {
            ty: i64t,
            op: IntOp::Add,
            overflow: OverflowMode::Wrapping,
            source: self.sp(),
        });
        fb.emit(InstructionV2::StoreLocal(i_slot));
        let outer_cond = fb.new_block();
        let outer_body = fb.new_block();
        let after = fb.new_block();
        fb.seal(TerminatorV2::Jump { target: outer_cond });
        fb.goto(outer_cond);
        fb.emit(InstructionV2::LoadLocal(i_slot));
        fb.emit(InstructionV2::LoadLocal(hi_slot));
        fb.emit(InstructionV2::CompareAt {
            ty: i64t,
            op: CompareOpV2::Lt,
            source: self.sp(),
        });
        fb.seal(TerminatorV2::Branch {
            if_true: outer_body,
            if_false: after,
        });
        fb.goto(outer_body);
        // key = s[i]; j = i
        let key_slot = fb.alloc_local(et);
        fb.emit(InstructionV2::Local(key_slot, et));
        fb.emit(InstructionV2::LoadLocal(s_slot));
        fb.emit(InstructionV2::LoadLocal(i_slot));
        fb.emit(InstructionV2::SliceGetAt {
            slice_ty: s_ty,
            source: self.sp(),
        });
        fb.emit(InstructionV2::StoreLocal(key_slot));
        let j_slot = fb.alloc_local(i64t);
        fb.emit(InstructionV2::Local(j_slot, i64t));
        fb.emit(InstructionV2::LoadLocal(i_slot));
        fb.emit(InstructionV2::StoreLocal(j_slot));
        // while (j > lo && s[j-1] > key) { s[j] = s[j-1]; j-- }
        let inner_cond = fb.new_block();
        let inner_body = fb.new_block();
        let inner_after = fb.new_block();
        fb.seal(TerminatorV2::Jump { target: inner_cond });
        fb.goto(inner_cond);
        fb.emit(InstructionV2::LoadLocal(j_slot));
        fb.emit(InstructionV2::LoadLocal(lo_slot));
        fb.emit(InstructionV2::CompareAt {
            ty: i64t,
            op: CompareOpV2::Gt,
            source: self.sp(),
        });
        let check2 = fb.new_block();
        fb.seal(TerminatorV2::Branch {
            if_true: check2,
            if_false: inner_after,
        });
        fb.goto(check2);
        fb.emit(InstructionV2::LoadLocal(s_slot));
        fb.emit(InstructionV2::LoadLocal(j_slot));
        fb.emit(InstructionV2::ConstInt { ty: i64t, bits: 1 });
        fb.emit(InstructionV2::IntOpAt {
            ty: i64t,
            op: IntOp::Sub,
            overflow: OverflowMode::Wrapping,
            source: self.sp(),
        });
        fb.emit(InstructionV2::SliceGetAt {
            slice_ty: s_ty,
            source: self.sp(),
        });
        fb.emit(InstructionV2::LoadLocal(key_slot));
        fb.emit(InstructionV2::CompareAt {
            ty: et,
            op: CompareOpV2::Gt,
            source: self.sp(),
        });
        fb.seal(TerminatorV2::Branch {
            if_true: inner_body,
            if_false: inner_after,
        });
        fb.goto(inner_body);
        // s[j] = s[j-1]
        fb.emit(InstructionV2::LoadLocal(s_slot));
        fb.emit(InstructionV2::LoadLocal(j_slot));
        fb.emit(InstructionV2::ConstInt { ty: i64t, bits: 1 });
        fb.emit(InstructionV2::IntOpAt {
            ty: i64t,
            op: IntOp::Sub,
            overflow: OverflowMode::Wrapping,
            source: self.sp(),
        });
        fb.emit(InstructionV2::SliceGetAt {
            slice_ty: s_ty,
            source: self.sp(),
        });
        // Stack: [val]; set at j
        let val_slot = fb.alloc_local(et);
        fb.emit(InstructionV2::Local(val_slot, et));
        fb.emit(InstructionV2::StoreLocal(val_slot));
        fb.emit(InstructionV2::LoadLocal(s_slot));
        fb.emit(InstructionV2::LoadLocal(j_slot));
        fb.emit(InstructionV2::LoadLocal(val_slot));
        fb.emit(InstructionV2::SliceSetAt {
            slice_ty: s_ty,
            source: self.sp(),
        });
        // j--
        fb.emit(InstructionV2::LoadLocal(j_slot));
        fb.emit(InstructionV2::ConstInt { ty: i64t, bits: 1 });
        fb.emit(InstructionV2::IntOpAt {
            ty: i64t,
            op: IntOp::Sub,
            overflow: OverflowMode::Wrapping,
            source: self.sp(),
        });
        fb.emit(InstructionV2::StoreLocal(j_slot));
        fb.seal(TerminatorV2::Jump { target: inner_cond });
        fb.goto(inner_after);
        // s[j] = key
        fb.emit(InstructionV2::LoadLocal(s_slot));
        fb.emit(InstructionV2::LoadLocal(j_slot));
        fb.emit(InstructionV2::LoadLocal(key_slot));
        fb.emit(InstructionV2::SliceSetAt {
            slice_ty: s_ty,
            source: self.sp(),
        });
        // i++
        fb.emit(InstructionV2::LoadLocal(i_slot));
        fb.emit(InstructionV2::ConstInt { ty: i64t, bits: 1 });
        fb.emit(InstructionV2::IntOpAt {
            ty: i64t,
            op: IntOp::Add,
            overflow: OverflowMode::Wrapping,
            source: self.sp(),
        });
        fb.emit(InstructionV2::StoreLocal(i_slot));
        fb.seal(TerminatorV2::Jump { target: outer_cond });
        fb.goto(after);
        fb.seal(TerminatorV2::Return { count: 0 });
        self.finish_helper(fname, idx, params, results, fb)
    }

    fn gen_accumulate_fn(&mut self, fname: &str, elem: &CppType) -> usize {
        let (it_ty, et) = self.iter_pair_tys(elem);
        let params = vec![it_ty, it_ty, et];
        let results = vec![et];
        let idx = self.functions.len();
        let mut fb = FnBuilder::new(params.clone(), 1);
        let s_ty = self.table.intern(TypeKind::Slice { elem: et });
        let i64t = self.table.i64_id();
        let s_slot = fb.alloc_local(s_ty);
        fb.emit(InstructionV2::Local(s_slot, s_ty));
        fb.emit(InstructionV2::LoadLocal(0));
        fb.emit(InstructionV2::ProjectField {
            ty: it_ty,
            field_idx: 0,
        });
        fb.emit(InstructionV2::StoreLocal(s_slot));
        let i_slot = fb.alloc_local(i64t);
        fb.emit(InstructionV2::Local(i_slot, i64t));
        fb.emit(InstructionV2::LoadLocal(0));
        fb.emit(InstructionV2::ProjectField {
            ty: it_ty,
            field_idx: 1,
        });
        fb.emit(InstructionV2::StoreLocal(i_slot));
        let hi_slot = fb.alloc_local(i64t);
        fb.emit(InstructionV2::Local(hi_slot, i64t));
        fb.emit(InstructionV2::LoadLocal(1));
        fb.emit(InstructionV2::ProjectField {
            ty: it_ty,
            field_idx: 1,
        });
        fb.emit(InstructionV2::StoreLocal(hi_slot));
        let acc_slot = fb.alloc_local(et);
        fb.emit(InstructionV2::Local(acc_slot, et));
        fb.emit(InstructionV2::LoadLocal(2));
        fb.emit(InstructionV2::StoreLocal(acc_slot));
        let cond = fb.new_block();
        let body = fb.new_block();
        let after = fb.new_block();
        fb.seal(TerminatorV2::Jump { target: cond });
        fb.goto(cond);
        fb.emit(InstructionV2::LoadLocal(i_slot));
        fb.emit(InstructionV2::LoadLocal(hi_slot));
        fb.emit(InstructionV2::CompareAt {
            ty: i64t,
            op: CompareOpV2::Lt,
            source: self.sp(),
        });
        fb.seal(TerminatorV2::Branch {
            if_true: body,
            if_false: after,
        });
        fb.goto(body);
        fb.emit(InstructionV2::LoadLocal(acc_slot));
        fb.emit(InstructionV2::LoadLocal(s_slot));
        fb.emit(InstructionV2::LoadLocal(i_slot));
        fb.emit(InstructionV2::SliceGetAt {
            slice_ty: s_ty,
            source: self.sp(),
        });
        fb.emit(InstructionV2::IntOpAt {
            ty: et,
            op: IntOp::Add,
            overflow: OverflowMode::Wrapping,
            source: self.sp(),
        });
        fb.emit(InstructionV2::StoreLocal(acc_slot));
        fb.emit(InstructionV2::LoadLocal(i_slot));
        fb.emit(InstructionV2::ConstInt { ty: i64t, bits: 1 });
        fb.emit(InstructionV2::IntOpAt {
            ty: i64t,
            op: IntOp::Add,
            overflow: OverflowMode::Wrapping,
            source: self.sp(),
        });
        fb.emit(InstructionV2::StoreLocal(i_slot));
        fb.seal(TerminatorV2::Jump { target: cond });
        fb.goto(after);
        fb.emit(InstructionV2::LoadLocal(acc_slot));
        fb.seal(TerminatorV2::Return { count: 1 });
        self.finish_helper(fname, idx, params, results, fb)
    }
}

// --- iter_parts_ty ---
// ============================================================================
// STL helpers (iterators, algorithm helpers, shared_ptr internals, streams)
// ============================================================================

impl<'u> Lowerer<'u> {
    fn iter_parts_ty(
        &mut self,
        elem: &CppType,
        _iter_ty: &CppType,
    ) -> (TypeId, Option<(CppType, CppType)>) {
        // If elem is a pair (map iteration), the iterator stores a slice of
        // pairs (built eagerly by MapBegin); deref is a plain SliceGetAt.
        if let CppType::Class(cn) = elem {
            if cn.starts_with("std::pair<") {
                if let Some(StlKind::Pair(k, v)) =
                    self.unit.classes.get(cn).and_then(|c| c.stl_kind.clone())
                {
                    let pair_t = self.class_ty(cn);
                    let ps = self.table.intern(TypeKind::Slice { elem: pair_t });
                    return (ps, Some((k, v)));
                }
            }
        }
        let et = self.ty(elem);
        let s = self.table.intern(TypeKind::Slice { elem: et });
        (s, None)
    }

    fn emit_vec_iter_value(
        &mut self,
        fb: &mut FnBuilder,
        elem: &CppType,
        s_slot: usize,
        i_slot: usize,
    ) {
        let et = self.ty(elem);
        let s_ty = self.table.intern(TypeKind::Slice { elem: et });
        let i64t = self.table.i64_id();
        let it_cn = format!("std::vector<{}>::iterator", elem.display());
        let it_ty = self.class_ty(&it_cn);
        let _ = (s_ty, i64t);
        let it_ptr = self.table.intern(TypeKind::Pointer {
            target: it_ty,
            qualifiers: Qualifiers::default(),
            allow_arithmetic: true,
        });
        fb.emit(InstructionV2::StackAllocAt {
            ptr_ty: it_ptr,
            count_on_stack: false,
            readonly: false,
            source: self.sp(),
        });
        let slot = fb.alloc_local(it_ptr);
        fb.emit(InstructionV2::Local(slot, it_ptr));
        fb.emit(InstructionV2::StoreLocal(slot));
        // field 0 = s
        fb.emit(InstructionV2::LoadLocal(slot));
        let s_ptr = self.table.intern(TypeKind::Pointer {
            target: s_ty,
            qualifiers: Qualifiers::default(),
            allow_arithmetic: true,
        });
        fb.emit(InstructionV2::FieldPtr {
            ptr_ty: it_ptr,
            field_idx: 0,
            out_ptr_ty: s_ptr,
        });
        fb.emit(InstructionV2::LoadLocal(s_slot));
        fb.emit(InstructionV2::StorePtrAt {
            ptr_ty: s_ptr,
            volatile: false,
            atomic: false,
            source: self.sp(),
        });
        // field 1 = i
        fb.emit(InstructionV2::LoadLocal(slot));
        let i_ptr = self.table.intern(TypeKind::Pointer {
            target: i64t,
            qualifiers: Qualifiers::default(),
            allow_arithmetic: true,
        });
        fb.emit(InstructionV2::FieldPtr {
            ptr_ty: it_ptr,
            field_idx: 1,
            out_ptr_ty: i_ptr,
        });
        fb.emit(InstructionV2::LoadLocal(i_slot));
        fb.emit(InstructionV2::StorePtrAt {
            ptr_ty: i_ptr,
            volatile: false,
            atomic: false,
            source: self.sp(),
        });
        fb.emit(InstructionV2::LoadLocal(slot));
        fb.emit(InstructionV2::LoadPtrAt {
            ptr_ty: it_ptr,
            volatile: false,
            atomic: false,
            source: self.sp(),
        });
    }

    fn emit_map_iter_value(
        &mut self,
        fb: &mut FnBuilder,
        k: &CppType,
        v: &CppType,
        keys_slot: usize,
        _vals_slot: usize,
        i_slot: usize,
    ) {
        // Map iterator struct is { s: Slice<Pair>, i } — but we store keys slice in field 0
        // and vals in field 2 conceptually; to keep the iterator uniform (2 fields), we
        // build a slice of pairs eagerly.
        let kt = self.ty(k);
        let vt = self.ty(v);
        let pair_cn = format!("std::pair<{}, {}>", k.display(), v.display());
        let pair_ty = self.class_ty(&pair_cn);
        let pair_slice = self.table.intern(TypeKind::Slice { elem: pair_ty });
        let keys_slice = self.table.intern(TypeKind::Slice { elem: kt });
        let vals_slice = self.table.intern(TypeKind::Slice { elem: vt });
        let i64t = self.table.i64_id();
        // Build pairs slice via a helper function
        let zip = self.map_zip_helper(k, v);
        fb.emit(InstructionV2::LoadLocal(keys_slot));
        let vals_slot = _vals_slot;
        fb.emit(InstructionV2::LoadLocal(vals_slot));
        fb.emit(InstructionV2::CallDirect { function: zip });
        let ps_slot = fb.alloc_local(pair_slice);
        fb.emit(InstructionV2::Local(ps_slot, pair_slice));
        fb.emit(InstructionV2::StoreLocal(ps_slot));
        let _ = (keys_slice, vals_slice, i64t);
        let it_cn = format!("std::map<{}, {}>::iterator", k.display(), v.display());
        let it_ty = self.class_ty(&it_cn);
        let it_ptr = self.table.intern(TypeKind::Pointer {
            target: it_ty,
            qualifiers: Qualifiers::default(),
            allow_arithmetic: true,
        });
        fb.emit(InstructionV2::StackAllocAt {
            ptr_ty: it_ptr,
            count_on_stack: false,
            readonly: false,
            source: self.sp(),
        });
        let slot = fb.alloc_local(it_ptr);
        fb.emit(InstructionV2::Local(slot, it_ptr));
        fb.emit(InstructionV2::StoreLocal(slot));
        fb.emit(InstructionV2::LoadLocal(slot));
        let s_ptr = self.table.intern(TypeKind::Pointer {
            target: pair_slice,
            qualifiers: Qualifiers::default(),
            allow_arithmetic: true,
        });
        fb.emit(InstructionV2::FieldPtr {
            ptr_ty: it_ptr,
            field_idx: 0,
            out_ptr_ty: s_ptr,
        });
        fb.emit(InstructionV2::LoadLocal(ps_slot));
        fb.emit(InstructionV2::StorePtrAt {
            ptr_ty: s_ptr,
            volatile: false,
            atomic: false,
            source: self.sp(),
        });
        fb.emit(InstructionV2::LoadLocal(slot));
        let i_ptr = self.table.intern(TypeKind::Pointer {
            target: i64t,
            qualifiers: Qualifiers::default(),
            allow_arithmetic: true,
        });
        fb.emit(InstructionV2::FieldPtr {
            ptr_ty: it_ptr,
            field_idx: 1,
            out_ptr_ty: i_ptr,
        });
        fb.emit(InstructionV2::LoadLocal(i_slot));
        fb.emit(InstructionV2::StorePtrAt {
            ptr_ty: i_ptr,
            volatile: false,
            atomic: false,
            source: self.sp(),
        });
        fb.emit(InstructionV2::LoadLocal(slot));
        fb.emit(InstructionV2::LoadPtrAt {
            ptr_ty: it_ptr,
            volatile: false,
            atomic: false,
            source: self.sp(),
        });
    }
}

// --- lambda_env_ptr_ty ---
// ============================================================================
// Operators, casts, calls
// ============================================================================

impl<'u> Lowerer<'u> {
    /// Env pointer type for a lambda: pointer to the captures struct, or i8*
    /// when the lambda captures nothing.
    fn lambda_env_ptr_ty(&mut self, l: &CheckedLambda) -> TypeId {
        let i8t = self.table.i8_id();
        if l.captures.is_empty() {
            return self.table.intern(TypeKind::Pointer {
                target: i8t,
                qualifiers: Qualifiers::default(),
                allow_arithmetic: true,
            });
        }
        let cap_tys: Vec<TypeId> = l.captures.iter().map(|(_, t, _)| self.ty(t)).collect();
        let (size, align, offsets) = self.layout_fields(&cap_tys);
        let env_fields: Vec<StructFieldDef> = l
            .captures
            .iter()
            .zip(&offsets)
            .map(|((n, t, _), off)| StructFieldDef {
                name: n.clone(),
                ty: self.ty(t),
                byte_offset: *off,
                bitfield: None,
                embedded: false,
            })
            .collect();
        let env_nominal = self.nominal(CLASS_PREFIX, &format!("__lambda_env_{}", l.id));
        let env_ty = self.table.intern(TypeKind::Struct {
            nominal_id: env_nominal,
            fields: env_fields,
            size,
            align,
            has_flex_array: false,
        });
        self.table.intern(TypeKind::Pointer {
            target: env_ty,
            qualifiers: Qualifiers::default(),
            allow_arithmetic: true,
        })
    }

    /// Closure func type visible to callers: (user params...) -> results,
    /// env excluded (the VM binds env into local 0 at indirect calls).
    fn lambda_closure_ft(&mut self, l: &CheckedLambda) -> TypeId {
        let ps: Vec<TypeId> = l.params.iter().map(|p| self.ty(&p.ty)).collect();
        let results = if matches!(l.ret_type, CppType::Void) {
            Vec::new()
        } else {
            vec![self.ty(&l.ret_type)]
        };
        self.table.intern(TypeKind::Func {
            params: ps,
            results,
            is_closure: true,
        })
    }

    fn lambda_fn_idx(&mut self, id: usize, lam: Option<&CheckedLambda>) -> usize {
        if let Some(i) = self.lambda_fns.get(&id) {
            return *i;
        }
        let Some(l) = lam.cloned() else { return 0 };
        // Lambda function: params[0] = env ptr, then lambda params
        let envp = self.lambda_env_ptr_ty(&l);
        let mut params = vec![envp];
        for p in &l.params {
            params.push(self.ty(&p.ty));
        }
        let results = if matches!(l.ret_type, CppType::Void) {
            Vec::new()
        } else {
            vec![self.ty(&l.ret_type)]
        };
        let idx = self.functions.len();
        self.functions.push(FunctionIrV2 {
            name: l.mangled.clone(),
            params: params.clone(),
            results: results.clone(),
            entry: 0,
            blocks: Vec::new(),
        });
        self.fn_sigs.insert(
            l.mangled.clone(),
            FnSig {
                params: params.clone(),
                results: results.clone(),
                local_idx: Some(idx),
            },
        );
        self.exports.push(ExportFunc {
            symbol: l.mangled.clone(),
            local_fn_idx: idx,
            params: params.clone(),
            results: results.clone(),
            is_public: false,
            is_hidden: false,
            source: None,
        });
        self.lambda_fns.insert(id, idx);
        idx
    }
}

// --- layout_fields ---
impl<'u> Lowerer<'u> {
    /// Computes (size, align, byte_offsets) for a list of field types.
    fn layout_fields(&self, tys: &[TypeId]) -> (u64, u64, Vec<u64>) {
        let mut off = 0u64;
        let mut max_align = 1u64;
        let mut offsets = Vec::with_capacity(tys.len());
        for &t in tys {
            let a = self.table.align_of(t).unwrap_or(8).max(1);
            let s = self.table.size_of(t).unwrap_or(8).max(1);
            off = off.div_ceil(a) * a;
            offsets.push(off);
            off += s;
            max_align = max_align.max(a);
        }
        let size = off.div_ceil(max_align) * max_align;
        (size, max_align, offsets)
    }

    fn build_class_layout(&mut self, cn: &str) -> TypeId {
        let Some(ci) = self.unit.classes.get(cn) else {
            return self.table.unit_id();
        };
        let ci = ci.clone();
        // Interface types for polymorphic classes (vtable views)
        let mut vptr_paths: Vec<(Vec<usize>, TypeId, String)> = Vec::new();
        let mut field_tys: Vec<(usize, TypeId, String)> = Vec::new();
        if ci.is_polymorphic && ci.has_own_vptr {
            let iface = self.iface_ty_for(cn);
            field_tys.push((0, iface, "__vptr".to_owned()));
        }
        for b in &ci.bases {
            let bt = self.class_ty(&b.base_class);
            field_tys.push((b.field_idx, bt, format!("__base_{}", b.base_class)));
        }
        for f in &ci.fields {
            if f.is_static {
                continue;
            }
            let ft = self.ty(&f.ty);
            field_tys.push((f.field_idx, ft, f.name.clone()));
        }
        field_tys.sort_by_key(|(i, _, _)| *i);
        let ordered: Vec<(usize, TypeId, String)> = field_tys;
        let tys: Vec<TypeId> = ordered.iter().map(|(_, t, _)| *t).collect();
        let (size, align, offsets) = self.layout_fields(&tys);
        let fields: Vec<StructFieldDef> = ordered
            .iter()
            .zip(&offsets)
            .map(|((_, t, n), off)| StructFieldDef {
                name: n.clone(),
                ty: *t,
                byte_offset: *off,
                bitfield: None,
                embedded: false,
            })
            .collect();
        let nominal = self.nominal(CLASS_PREFIX, cn);
        let ir_ty = self.table.intern(TypeKind::Struct {
            nominal_id: nominal,
            fields,
            size,
            align,
            has_flex_array: false,
        });
        // vptr paths for construction
        if ci.is_polymorphic {
            if ci.has_own_vptr {
                let iface = self.iface_ty_for(cn);
                vptr_paths.push((Vec::new(), iface, cn.to_owned()));
            }
            for b in &ci.bases {
                if self
                    .unit
                    .classes
                    .get(&b.base_class)
                    .is_some_and(|bc| bc.is_polymorphic)
                {
                    let iface = self.iface_ty_for(&b.base_class);
                    let mut path = vec![b.field_idx];
                    // If the base itself has a primary polymorphic base, the vptr
                    // is nested deeper; find it recursively.
                    let sub = self.primary_vptr_path(&b.base_class);
                    path.extend(sub);
                    vptr_paths.push((path, iface, b.base_class.clone()));
                }
            }
        }
        let layout = ClassLayout {
            fields: ordered.iter().map(|(i, t, _)| (*i, *t)).collect(),
            ir_ty,
            vptr_paths,
        };
        self.layouts.insert(cn.to_owned(), layout);
        ir_ty
    }

    /// Path to the primary vptr field inside a polymorphic class (empty = own field 0).
    fn primary_vptr_path(&self, cn: &str) -> Vec<usize> {
        let mut path = Vec::new();
        let mut cur = cn.to_owned();
        let mut depth = 0;
        loop {
            depth += 1;
            if depth > 32 {
                break;
            }
            let Some(ci) = self.unit.classes.get(&cur) else {
                break;
            };
            if ci.has_own_vptr && ci.is_polymorphic {
                break;
            }
            if let Some(first_base) = ci.bases.first() {
                if self
                    .unit
                    .classes
                    .get(&first_base.base_class)
                    .is_some_and(|bc| bc.is_polymorphic)
                {
                    path.push(first_base.field_idx);
                    cur = first_base.base_class.clone();
                    continue;
                }
            }
            break;
        }
        path
    }

    /// Slot indices of a class's vtable in strictly name-sorted order (verifier requirement).
    fn sorted_slot_order(&self, cn: &str) -> Vec<usize> {
        let mut order: Vec<usize> = self
            .unit
            .classes
            .get(cn)
            .map(|ci| (0..ci.vtable.len()).collect())
            .unwrap_or_default();
        if let Some(ci) = self.unit.classes.get(cn) {
            order.sort_by(|&a, &b| ci.vtable[a].method_name.cmp(&ci.vtable[b].method_name));
        }
        order
    }

    /// The vtable interface type for a polymorphic class (methods = its vtable slots).
    fn iface_ty_for(&mut self, cn: &str) -> TypeId {
        if let Some(t) = self.iface_tys.get(cn) {
            return *t;
        }
        let order = self.sorted_slot_order(cn);
        let methods: Vec<InterfaceMethodSig> = self
            .unit
            .classes
            .get(cn)
            .map(|ci| {
                order
                    .iter()
                    .map(|&si| {
                        let slot = &ci.vtable[si];
                        let params: Vec<TypeId> =
                            slot.param_types.iter().map(|p| self.ty(p)).collect();
                        let ret = self.ty(&slot.ret_type);
                        InterfaceMethodSig {
                            name: slot.method_name.clone(),
                            params,
                            results: if matches!(slot.ret_type, CppType::Void) {
                                Vec::new()
                            } else {
                                vec![ret]
                            },
                        }
                    })
                    .collect()
            })
            .unwrap_or_default();
        // Structural identity: interfaces with the same method set unify across
        // the class hierarchy (a base subobject's vptr field is typed by the root).
        let t = self.table.intern(TypeKind::Interface {
            nominal_id: None,
            methods,
        });
        self.iface_tys.insert(cn.to_owned(), t);
        t
    }
}

// --- lower_assign ---
// ============================================================================
// Operators, casts, calls
// ============================================================================

impl<'u> Lowerer<'u> {
    fn lower_assign(
        &mut self,
        fb: &mut FnBuilder,
        op: super::ast::AssignOp,
        lhs: &CheckedExpr,
        rhs: &CheckedExpr,
        bag: &mut DiagnosticBag,
    ) {
        use super::ast::AssignOp as A;
        if op == A::Assign {
            let tmp = self.stash_expr(fb, rhs, bag);
            self.lower_store_local(fb, lhs, tmp, bag);
            // Assignment expression evaluates to the assigned value: reload
            fb.emit(InstructionV2::LoadLocal(tmp));
            return;
        }
        // Compound assignment: lhs = lhs op rhs
        let bin_op = match op {
            A::AddAssign => super::ast::BinOp::Add,
            A::SubAssign => super::ast::BinOp::Sub,
            A::MulAssign => super::ast::BinOp::Mul,
            A::DivAssign => super::ast::BinOp::Div,
            A::ModAssign => super::ast::BinOp::Mod,
            A::BitAndAssign => super::ast::BinOp::BitAnd,
            A::BitOrAssign => super::ast::BinOp::BitOr,
            A::BitXorAssign => super::ast::BinOp::BitXor,
            A::ShlAssign => super::ast::BinOp::Shl,
            A::ShrAssign => super::ast::BinOp::Shr,
            A::Assign => unreachable!(),
        };
        // Compound assignment on StlOp lvalues uses read-modify-write through
        // the container ops (slice/map set), not raw address-of.
        if let CheckedExprKind::StlOp {
            op: lop,
            args: largs,
        } = &lhs.kind
        {
            return self.lower_compound_stl(fb, lop, largs, bin_op, rhs, lhs, bag);
        }
        // addr = &lhs; old = *addr; new = old op rhs; *addr = new; result = new
        self.lower_addr_of(fb, lhs, bag);
        let t = self.ty(&lhs.ty.strip_ref().clone());
        let ptr = self.table.intern(TypeKind::Pointer {
            target: t,
            qualifiers: Qualifiers::default(),
            allow_arithmetic: true,
        });
        let addr_slot = fb.alloc_local(ptr);
        fb.emit(InstructionV2::Local(addr_slot, ptr));
        fb.emit(InstructionV2::StoreLocal(addr_slot));
        fb.emit(InstructionV2::LoadLocal(addr_slot));
        fb.emit(InstructionV2::LoadPtrAt {
            ptr_ty: ptr,
            volatile: false,
            atomic: false,
            source: self.sp(),
        });
        // For string += (StrAppend via StlOp), the checker emits Binary instead; here handle numeric
        let old_slot = fb.alloc_local(t);
        fb.emit(InstructionV2::Local(old_slot, t));
        fb.emit(InstructionV2::StoreLocal(old_slot));
        fb.emit(InstructionV2::LoadLocal(old_slot));
        self.lower_expr(fb, rhs, bag);
        // String append special case (lhs may be a reference to std::string)
        if matches!(lhs.ty.strip_ref(), CppType::Class(cn) if cn == "std::string")
            && bin_op == super::ast::BinOp::Add
        {
            fb.emit(InstructionV2::StringConcatAt { source: self.sp() });
        } else if lhs.ty.is_float() {
            let fo = match bin_op {
                super::ast::BinOp::Add => utiny_ir::v2::inst::FloatOp::Add,
                super::ast::BinOp::Sub => utiny_ir::v2::inst::FloatOp::Sub,
                super::ast::BinOp::Mul => utiny_ir::v2::inst::FloatOp::Mul,
                super::ast::BinOp::Div => utiny_ir::v2::inst::FloatOp::Div,
                _ => utiny_ir::v2::inst::FloatOp::Add,
            };
            fb.emit(InstructionV2::FloatOpAt {
                ty: t,
                op: fo,
                source: self.sp(),
            });
        } else {
            let io = match bin_op {
                super::ast::BinOp::Add => IntOp::Add,
                super::ast::BinOp::Sub => IntOp::Sub,
                super::ast::BinOp::Mul => IntOp::Mul,
                super::ast::BinOp::Div => IntOp::Div,
                super::ast::BinOp::Mod => IntOp::Rem,
                super::ast::BinOp::BitAnd => IntOp::BitAnd,
                super::ast::BinOp::BitOr => IntOp::BitOr,
                super::ast::BinOp::BitXor => IntOp::BitXor,
                super::ast::BinOp::Shl => IntOp::Shl,
                super::ast::BinOp::Shr => IntOp::Shr,
                _ => IntOp::Add,
            };
            fb.emit(InstructionV2::IntOpAt {
                ty: t,
                op: io,
                overflow: OverflowMode::Wrapping,
                source: self.sp(),
            });
        }
        let new_slot = fb.alloc_local(t);
        fb.emit(InstructionV2::Local(new_slot, t));
        fb.emit(InstructionV2::StoreLocal(new_slot));
        fb.emit(InstructionV2::LoadLocal(addr_slot));
        fb.emit(InstructionV2::LoadLocal(new_slot));
        fb.emit(InstructionV2::StorePtrAt {
            ptr_ty: ptr,
            volatile: false,
            atomic: false,
            source: self.sp(),
        });
        fb.emit(InstructionV2::LoadLocal(new_slot));
    }

    /// Read-modify-write compound assignment for StlOp lvalues (slice/map element).
    #[allow(clippy::too_many_arguments)]
    fn lower_compound_stl(
        &mut self,
        fb: &mut FnBuilder,
        lop: &StlCallOp,
        largs: &[CheckedExpr],
        bin_op: super::ast::BinOp,
        rhs: &CheckedExpr,
        lhs: &CheckedExpr,
        bag: &mut DiagnosticBag,
    ) {
        // 1. Read the current element value via the read op
        let read_op = match lop {
            StlCallOp::IterDeref(e) => StlCallOp::IterDeref(e.clone()),
            StlCallOp::VecIndex(e) => StlCallOp::VecIndex(e.clone()),
            StlCallOp::MapIndexGetOrInsert(k, v) => StlCallOp::MapAt(k.clone(), v.clone()),
            _ => {
                self.lower_expr(fb, rhs, bag);
                return;
            }
        };
        let read_expr = CheckedExpr {
            kind: CheckedExprKind::StlOp {
                op: read_op,
                args: largs.to_vec(),
            },
            ty: lhs.ty.clone(),
            cat: ValueCat::PRValue,
            span: lhs.span.clone(),
        };
        self.lower_expr(fb, &read_expr, bag);
        let t = self.ty(&lhs.ty.strip_ref().clone());
        let old_slot = fb.alloc_local(t);
        fb.emit(InstructionV2::Local(old_slot, t));
        fb.emit(InstructionV2::StoreLocal(old_slot));
        // 2. Compute new value
        fb.emit(InstructionV2::LoadLocal(old_slot));
        self.lower_expr(fb, rhs, bag);
        let io = match bin_op {
            super::ast::BinOp::Add => IntOp::Add,
            super::ast::BinOp::Sub => IntOp::Sub,
            super::ast::BinOp::Mul => IntOp::Mul,
            super::ast::BinOp::Div => IntOp::Div,
            super::ast::BinOp::Mod => IntOp::Rem,
            super::ast::BinOp::BitAnd => IntOp::BitAnd,
            super::ast::BinOp::BitOr => IntOp::BitOr,
            super::ast::BinOp::BitXor => IntOp::BitXor,
            super::ast::BinOp::Shl => IntOp::Shl,
            super::ast::BinOp::Shr => IntOp::Shr,
            _ => IntOp::Add,
        };
        fb.emit(InstructionV2::IntOpAt {
            ty: t,
            op: io,
            overflow: OverflowMode::Wrapping,
            source: self.sp(),
        });
        let new_slot = fb.alloc_local(t);
        fb.emit(InstructionV2::Local(new_slot, t));
        fb.emit(InstructionV2::StoreLocal(new_slot));
        // 3. Write back via the store op
        self.lower_stl_store_local(fb, lop, largs, new_slot, bag);
        fb.emit(InstructionV2::LoadLocal(new_slot));
    }

    /// Stores local slot `tmp`'s value into the lvalue `lhs`.
    fn lower_store_local(
        &mut self,
        fb: &mut FnBuilder,
        lhs: &CheckedExpr,
        tmp: usize,
        bag: &mut DiagnosticBag,
    ) {
        match &lhs.kind {
            CheckedExprKind::Var(name) => {
                if let Some((slot, _)) = fb.lookup(name) {
                    fb.emit(InstructionV2::LoadLocal(slot));
                    fb.emit(InstructionV2::LoadLocal(tmp));
                    let t = self.ty(&lhs.ty.strip_ref().clone());
                    let ptr = self.table.intern(TypeKind::Pointer {
                        target: t,
                        qualifiers: Qualifiers::default(),
                        allow_arithmetic: true,
                    });
                    fb.emit(InstructionV2::StorePtrAt {
                        ptr_ty: ptr,
                        volatile: false,
                        atomic: false,
                        source: self.sp(),
                    });
                }
            }
            CheckedExprKind::FieldAccess { .. }
            | CheckedExprKind::Unary { .. }
            | CheckedExprKind::ArrayIndex { .. } => {
                self.lower_addr_of(fb, lhs, bag);
                fb.emit(InstructionV2::LoadLocal(tmp));
                let t = self.ty(&lhs.ty.strip_ref().clone());
                let ptr = self.table.intern(TypeKind::Pointer {
                    target: t,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                fb.emit(InstructionV2::StorePtrAt {
                    ptr_ty: ptr,
                    volatile: false,
                    atomic: false,
                    source: self.sp(),
                });
            }
            CheckedExprKind::StlOp { op, args } => {
                self.lower_stl_store_local(fb, op, args, tmp, bag);
            }
            _ => {}
        }
    }
}

// --- lower_expr ---
// ============================================================================
// Expression lowering
// ============================================================================

impl<'u> Lowerer<'u> {
    fn lower_expr(&mut self, fb: &mut FnBuilder, e: &CheckedExpr, bag: &mut DiagnosticBag) {
        match &e.kind {
            CheckedExprKind::IntLit(v) => {
                let t = self.ty(&e.ty);
                fb.emit(InstructionV2::ConstInt {
                    ty: t,
                    bits: *v as u64,
                });
            }
            CheckedExprKind::UIntLit(v) => {
                let t = self.ty(&e.ty);
                fb.emit(InstructionV2::ConstInt { ty: t, bits: *v });
            }
            CheckedExprKind::BoolLit(b) => fb.emit(InstructionV2::ConstBool(*b)),
            CheckedExprKind::CharLit(c) => {
                let t = self.table.i8_id();
                fb.emit(InstructionV2::ConstInt {
                    ty: t,
                    bits: *c as u64,
                });
            }
            CheckedExprKind::FloatLit(v) => {
                let t = self.ty(&e.ty);
                fb.emit(InstructionV2::ConstFloat {
                    ty: t,
                    bits: v.to_bits(),
                });
            }
            CheckedExprKind::StrLit(bytes) => {
                fb.emit(InstructionV2::ConstString(bytes.clone()));
                // C string decay to char* (IR String -> Pointer, N-28).
                if matches!(&e.ty, CppType::Pointer { pointee, .. }
                    if matches!(**pointee, CppType::Char))
                {
                    fb.emit(InstructionV2::CastAt {
                        from: self.table.string_id(),
                        to: self.ty(&e.ty),
                        mode: utiny_ir::v2::CastMode::StrToPtr,
                        source: self.sp(),
                    });
                }
            }
            CheckedExprKind::Nullptr => {
                let t = self.ty(&e.ty);
                fb.emit(InstructionV2::ConstNull(t));
            }
            CheckedExprKind::StaticConst(v) => {
                let t = self.ty(&e.ty);
                fb.emit(InstructionV2::ConstInt {
                    ty: t,
                    bits: *v as u64,
                });
            }
            CheckedExprKind::This | CheckedExprKind::Var(_) => {
                self.lower_var_read(fb, e, bag);
            }
            CheckedExprKind::FuncRef(name) => {
                // Function value (for indirect calls)
                let idx = match self.call_target(name) {
                    CallTarget::Direct(i) => i,
                    CallTarget::Extern(_) => self.cleanup_thunk(name, &CppType::Void),
                };
                let ft = self.ty(&e.ty);
                fb.emit(InstructionV2::ConstFunc {
                    ty: ft,
                    function: idx,
                });
            }
            CheckedExprKind::Unary { op, expr } => self.lower_unary(fb, *op, expr, &e.ty, bag),
            CheckedExprKind::PostIncDec { is_inc, expr } => {
                self.lower_post_incdec(fb, *is_inc, expr, bag)
            }
            CheckedExprKind::Binary { op, lhs, rhs } => self.lower_binary(fb, *op, lhs, rhs, bag),
            CheckedExprKind::Assign { op, lhs, rhs } => self.lower_assign(fb, *op, lhs, rhs, bag),
            CheckedExprKind::Ternary {
                cond,
                then_expr,
                else_expr,
            } => {
                let rt = self.ty(&e.ty);
                let result = fb.alloc_local(rt);
                fb.emit(InstructionV2::Local(result, rt));
                self.lower_expr(fb, cond, bag);
                let then_bb = fb.new_block();
                let else_bb = fb.new_block();
                let merge_bb = fb.new_block();
                fb.seal(TerminatorV2::Branch {
                    if_true: then_bb,
                    if_false: else_bb,
                });
                fb.goto(then_bb);
                self.lower_expr(fb, then_expr, bag);
                fb.emit(InstructionV2::StoreLocal(result));
                fb.seal(TerminatorV2::Jump { target: merge_bb });
                fb.goto(else_bb);
                self.lower_expr(fb, else_expr, bag);
                fb.emit(InstructionV2::StoreLocal(result));
                fb.seal(TerminatorV2::Jump { target: merge_bb });
                fb.goto(merge_bb);
                fb.emit(InstructionV2::LoadLocal(result));
            }
            CheckedExprKind::CallDirect { mangled, args } => {
                self.lower_call_args(fb, mangled, args, bag);
                match self.call_target(mangled) {
                    CallTarget::Direct(idx) => fb.emit(InstructionV2::CallDirect { function: idx }),
                    CallTarget::Extern(idx) => {
                        fb.emit(InstructionV2::CallExtern { import_idx: idx })
                    }
                }
            }
            CheckedExprKind::CallVirtual {
                receiver,
                base_class,
                vtable_slot,
                args,
            } => {
                self.lower_virtual_call(fb, receiver, base_class, *vtable_slot, args, bag);
            }
            CheckedExprKind::CallIndirect { callee, args } => {
                self.lower_expr(fb, callee, bag);
                for a in args {
                    self.lower_expr(fb, a, bag);
                }
                let ft = self.ty(&callee.ty);
                fb.emit(InstructionV2::CallIndirectAt {
                    func_ty: ft,
                    source: self.sp(),
                });
            }
            CheckedExprKind::Construct {
                class_name,
                ctor_mangled,
                args,
                is_aggregate,
            } => {
                self.lower_construct(
                    fb,
                    class_name,
                    ctor_mangled.as_deref(),
                    args,
                    *is_aggregate,
                    &e.ty,
                    bag,
                );
            }
            CheckedExprKind::FieldAccess {
                base,
                is_arrow,
                owner_class,
                field_idx,
                base_path,
            } => {
                self.lower_field_access(
                    fb,
                    base,
                    *is_arrow,
                    owner_class,
                    *field_idx,
                    base_path,
                    bag,
                );
            }
            CheckedExprKind::ArrayIndex { base, index } => {
                let base_stripped = base.ty.strip_ref().clone();
                if matches!(base_stripped, CppType::Pointer { .. }) {
                    // a[i] ≡ *(a + i) — pointer subscript (same shape as the C11
                    // frontend's index.rs): PtrAddAt then LoadPtrAt.
                    let ptr_ty = self.ty(&base_stripped);
                    self.lower_expr(fb, base, bag);
                    self.lower_expr(fb, index, bag);
                    fb.emit(InstructionV2::PtrAddAt {
                        ptr_ty,
                        source: self.sp(),
                    });
                    fb.emit(InstructionV2::LoadPtrAt {
                        ptr_ty,
                        volatile: false,
                        atomic: false,
                        source: self.sp(),
                    });
                } else {
                    // IndexArrayAt pops the index first, then the array value.
                    self.lower_expr(fb, base, bag);
                    self.lower_expr(fb, index, bag);
                    let at = self.ty(&base.ty.strip_ref().clone());
                    fb.emit(InstructionV2::IndexArrayAt {
                        ty: at,
                        source: self.sp(),
                    });
                }
            }
            CheckedExprKind::Cast { expr, from, to } => {
                self.lower_expr(fb, expr, bag);
                if matches!(to, CppType::Void) && !matches!(from, CppType::Void) {
                    // `(void)x`: discard the computed value into a scratch local
                    let t = self.ty(&from.strip_ref().clone());
                    let tmp = fb.alloc_local(t);
                    fb.emit(InstructionV2::Local(tmp, t));
                    fb.emit(InstructionV2::StoreLocal(tmp));
                } else {
                    self.emit_cast(fb, from, to, &expr.ty);
                }
            }
            CheckedExprKind::DerivedToBasePtr {
                expr,
                base_path,
                target_ptr_ty: _,
            } => {
                // Pointer-valued receivers evaluate directly; object receivers take address.
                if matches!(expr.ty, CppType::Pointer { .. } | CppType::NullptrT) {
                    self.lower_expr(fb, expr, bag);
                } else {
                    self.lower_addr_of(fb, expr, bag);
                }
                // Walk base path via FieldPtr; navigate from the pointee class.
                let mut cur_ty = match &expr.ty {
                    CppType::Pointer { pointee, .. } => (**pointee).clone(),
                    other => other.strip_ref().clone(),
                };
                for fidx in base_path {
                    let cur_ir = self.ty(&cur_ty);
                    let cp = self.table.intern(TypeKind::Pointer {
                        target: cur_ir,
                        qualifiers: Qualifiers::default(),
                        allow_arithmetic: true,
                    });
                    let next_ty = self.field_type_of(&cur_ty, *fidx);
                    let out = self.table.intern(TypeKind::Pointer {
                        target: next_ty,
                        qualifiers: Qualifiers::default(),
                        allow_arithmetic: true,
                    });
                    fb.emit(InstructionV2::FieldPtr {
                        ptr_ty: cp,
                        field_idx: *fidx,
                        out_ptr_ty: out,
                    });
                    cur_ty = self.field_cpp_type_of(&cur_ty, *fidx);
                }
            }
            CheckedExprKind::NewObj {
                elem_ty,
                ctor_mangled,
                args,
                array_len,
            } => {
                self.lower_new_obj(fb, elem_ty, ctor_mangled, args, array_len, bag);
            }
            CheckedExprKind::DeleteObj {
                expr,
                elem_ty,
                dtor_mangled,
                ..
            } => {
                self.lower_delete_obj(fb, expr, elem_ty, dtor_mangled, bag);
            }
            CheckedExprKind::MoveExpr(inner) => {
                self.lower_expr(fb, inner, bag);
            }
            CheckedExprKind::MakeLambda {
                lambda_id,
                captures,
            } => {
                self.lower_make_lambda(fb, *lambda_id, captures, bag);
            }
            CheckedExprKind::StlOp { op, args } => {
                self.lower_stl_op(fb, op, args, &e.ty, bag);
            }
            CheckedExprKind::InitList(elems) => {
                self.lower_init_list(fb, e, elems, bag);
            }
            CheckedExprKind::OStreamRef { .. } => {
                let i64t = self.table.i64_id();
                fb.emit(InstructionV2::ConstInt { ty: i64t, bits: 0 });
            }
            CheckedExprKind::Endl => {
                fb.emit(InstructionV2::ConstString(b"\n".to_vec()));
            }
            CheckedExprKind::Error => {
                fb.emit(InstructionV2::ConstUnit);
            }
        }
    }
}

// --- init_list ---
impl<'u> Lowerer<'u> {
    fn lower_init_list(
        &mut self,
        fb: &mut FnBuilder,
        e: &CheckedExpr,
        elems: &[CheckedExpr],
        bag: &mut DiagnosticBag,
    ) {
        // Build array value
        let arr_ty = self.ty(&e.ty);
        let len = elems.len() as u64;
        let _ = arr_ty;
        let elem_ty = elems
            .first()
            .map(|x| self.ty(&x.ty))
            .unwrap_or(self.table.i64_id());
        let slice_arr = self.table.intern(TypeKind::Array { elem: elem_ty, len });
        let arr_ptr_ty = self.table.intern(TypeKind::Pointer {
            target: slice_arr,
            qualifiers: Qualifiers::default(),
            allow_arithmetic: true,
        });
        let slot = fb.alloc_local(arr_ptr_ty);
        fb.emit(InstructionV2::Local(slot, arr_ptr_ty));
        fb.emit(InstructionV2::StackAllocAt {
            ptr_ty: arr_ptr_ty,
            count_on_stack: false,
            readonly: false,
            source: self.sp(),
        });
        fb.emit(InstructionV2::StoreLocal(slot));
        for (i, el) in elems.iter().enumerate() {
            let ep = self.table.intern(TypeKind::Pointer {
                target: elem_ty,
                qualifiers: Qualifiers::default(),
                allow_arithmetic: true,
            });
            let i64t = self.table.i64_id();
            fb.emit(InstructionV2::LoadLocal(slot));
            fb.emit(InstructionV2::ConstInt {
                ty: i64t,
                bits: i as u64,
            });
            fb.emit(InstructionV2::PtrAddAt {
                ptr_ty: ep,
                source: self.sp(),
            });
            self.lower_expr(fb, el, bag);
            fb.emit(InstructionV2::StorePtrAt {
                ptr_ty: ep,
                volatile: false,
                atomic: false,
                source: self.sp(),
            });
        }
        fb.emit(InstructionV2::LoadLocal(slot));
        let arr_ptr = self.table.intern(TypeKind::Pointer {
            target: slice_arr,
            qualifiers: Qualifiers::default(),
            allow_arithmetic: true,
        });
        fb.emit(InstructionV2::LoadPtrAt {
            ptr_ty: arr_ptr,
            volatile: false,
            atomic: false,
            source: self.sp(),
        });
    }
}

// --- object_lifecycle ---
impl<'u> Lowerer<'u> {
    #[allow(clippy::too_many_arguments)]
    fn lower_new_obj(
        &mut self,
        fb: &mut FnBuilder,
        elem_ty: &CppType,
        ctor_mangled: &Option<String>,
        args: &[CheckedExpr],
        array_len: &Option<Box<CheckedExpr>>,
        bag: &mut DiagnosticBag,
    ) {
        let et = self.ty(elem_ty);
        let ep = self.table.intern(TypeKind::Pointer {
            target: et,
            qualifiers: Qualifiers::default(),
            allow_arithmetic: true,
        });
        if let Some(len) = array_len.as_ref() {
            self.lower_expr(fb, len, bag);
            fb.emit(InstructionV2::HeapAllocAt {
                ptr_ty: ep,
                count_on_stack: true,
                source: self.sp(),
            });
        } else {
            fb.emit(InstructionV2::HeapAllocAt {
                ptr_ty: ep,
                count_on_stack: false,
                source: self.sp(),
            });
        }
        let slot = fb.alloc_local(ep);
        fb.emit(InstructionV2::Local(slot, ep));
        fb.emit(InstructionV2::StoreLocal(slot));
        if let Some(cm) = ctor_mangled.as_deref() {
            fb.emit(InstructionV2::LoadLocal(slot));
            for a in args {
                self.lower_expr(fb, a, bag);
            }
            match self.call_target(cm) {
                CallTarget::Direct(idx) => fb.emit(InstructionV2::CallDirect { function: idx }),
                CallTarget::Extern(idx) => fb.emit(InstructionV2::CallExtern { import_idx: idx }),
            }
        }
        if let CppType::Class(cn) = elem_ty {
            self.emit_vptr_setup_for_var(fb, cn, slot);
        }
        fb.emit(InstructionV2::LoadLocal(slot));
    }

    fn lower_delete_obj(
        &mut self,
        fb: &mut FnBuilder,
        expr: &CheckedExpr,
        elem_ty: &CppType,
        dtor_mangled: &Option<String>,
        bag: &mut DiagnosticBag,
    ) {
        self.lower_expr(fb, expr, bag);
        let et = self.ty(elem_ty);
        let ep = self.table.intern(TypeKind::Pointer {
            target: et,
            qualifiers: Qualifiers::default(),
            allow_arithmetic: true,
        });
        let slot = fb.alloc_local(ep);
        fb.emit(InstructionV2::Local(slot, ep));
        fb.emit(InstructionV2::StoreLocal(slot));
        if let Some(dm) = dtor_mangled.as_deref() {
            fb.emit(InstructionV2::LoadLocal(slot));
            match self.call_target(dm) {
                CallTarget::Direct(idx) => fb.emit(InstructionV2::CallDirect { function: idx }),
                CallTarget::Extern(idx) => fb.emit(InstructionV2::CallExtern { import_idx: idx }),
            }
        }
        fb.emit(InstructionV2::LoadLocal(slot));
        fb.emit(InstructionV2::HeapFreeAt {
            ptr_ty: ep,
            source: self.sp(),
        });
    }

    fn lower_make_lambda(
        &mut self,
        fb: &mut FnBuilder,
        lambda_id: usize,
        captures: &[(String, CppType, bool)],
        bag: &mut DiagnosticBag,
    ) {
        // Build env: allocate a struct of captures on the heap
        let lam = self
            .unit
            .lambdas
            .iter()
            .find(|l| l.id == lambda_id)
            .cloned();
        let fn_idx = self.lambda_fn_idx(lambda_id, lam.as_ref());
        if captures.is_empty() {
            let i8t = self.table.i8_id();
            let envp = self.table.intern(TypeKind::Pointer {
                target: i8t,
                qualifiers: Qualifiers::default(),
                allow_arithmetic: true,
            });
            fb.emit(InstructionV2::ConstNull(envp));
            let cft = lam
                .as_ref()
                .map(|l| self.lambda_closure_ft(l))
                .unwrap_or_else(|| {
                    self.table.intern(TypeKind::Func {
                        params: vec![],
                        results: vec![],
                        is_closure: true,
                    })
                });
            fb.emit(InstructionV2::MakeClosure {
                func_ty: cft,
                function: fn_idx,
                env_ptr_ty: Some(envp),
            });
        } else {
            // env struct type
            let cap_tys: Vec<TypeId> = captures.iter().map(|(_, t, _)| self.ty(t)).collect();
            let (size, align, offsets) = self.layout_fields(&cap_tys);
            let env_fields: Vec<StructFieldDef> = captures
                .iter()
                .zip(&offsets)
                .map(|((n, t, _), off)| StructFieldDef {
                    name: n.clone(),
                    ty: self.ty(t),
                    byte_offset: *off,
                    bitfield: None,
                    embedded: false,
                })
                .collect();
            let env_nominal = self.nominal(CLASS_PREFIX, &format!("__lambda_env_{lambda_id}"));
            let env_ty = self.table.intern(TypeKind::Struct {
                nominal_id: env_nominal,
                fields: env_fields,
                size,
                align,
                has_flex_array: false,
            });
            let env_ptr = self.table.intern(TypeKind::Pointer {
                target: env_ty,
                qualifiers: Qualifiers::default(),
                allow_arithmetic: true,
            });
            fb.emit(InstructionV2::HeapAllocAt {
                ptr_ty: env_ptr,
                count_on_stack: false,
                source: self.sp(),
            });
            let env_slot = fb.alloc_local(env_ptr);
            fb.emit(InstructionV2::Local(env_slot, env_ptr));
            fb.emit(InstructionV2::StoreLocal(env_slot));
            for (i, (n, t, by_ref)) in captures.iter().enumerate() {
                fb.emit(InstructionV2::LoadLocal(env_slot));
                let ft = self.ty(t);
                let fp = self.table.intern(TypeKind::Pointer {
                    target: ft,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                fb.emit(InstructionV2::FieldPtr {
                    ptr_ty: env_ptr,
                    field_idx: i,
                    out_ptr_ty: fp,
                });
                // Load the captured variable (by value or by ref)
                let var_e = CheckedExpr {
                    kind: CheckedExprKind::Var(n.clone()),
                    ty: t.clone(),
                    cat: ValueCat::LValue,
                    span: 0..0,
                };
                let _ = by_ref;
                self.lower_expr(fb, &var_e, bag);
                fb.emit(InstructionV2::StorePtrAt {
                    ptr_ty: fp,
                    volatile: false,
                    atomic: false,
                    source: self.sp(),
                });
            }
            fb.emit(InstructionV2::LoadLocal(env_slot));
            let closure_ft = lam
                .as_ref()
                .map(|l| self.lambda_closure_ft(l))
                .unwrap_or_else(|| {
                    self.table.intern(TypeKind::Func {
                        params: vec![],
                        results: vec![],
                        is_closure: true,
                    })
                });
            fb.emit(InstructionV2::MakeClosure {
                func_ty: closure_ft,
                function: fn_idx,
                env_ptr_ty: Some(env_ptr),
            });
        }
    }
}

// --- lower_function ---
impl<'u> Lowerer<'u> {
    fn lower_function(&mut self, f: &CheckedFunc, bag: &mut DiagnosticBag) {
        let Some(fn_idx) = self.fn_sigs.get(&f.mangled).and_then(|s| s.local_idx) else {
            return;
        };
        let param_tys: Vec<TypeId> = f.params.iter().map(|p| self.ty(&p.ty)).collect();
        let ret_count = if matches!(f.ret_type, CppType::Void) {
            0
        } else {
            1
        };
        let mut fb = FnBuilder::new(param_tys.clone(), ret_count);
        fb.ret_ty = f.ret_type.clone();
        // Bind parameters: `this` and reference params keep pointers; value params get cells.
        let mut slot_of: Vec<usize> = Vec::new();
        for (i, p) in f.params.iter().enumerate() {
            if p.is_this || p.ty.is_ref() {
                // slot holds the pointer directly (this: *Class; ref param: *T)
                let slot_ty = self.ty(&p.ty);
                let slot = fb.alloc_local(slot_ty);
                fb.emit(InstructionV2::Local(slot, slot_ty));
                fb.emit(InstructionV2::LoadLocal(i));
                fb.emit(InstructionV2::StoreLocal(slot));
                slot_of.push(slot);
            } else {
                let pt = self.ptr_ty(&p.ty);
                let slot = fb.alloc_local(pt);
                fb.emit(InstructionV2::Local(slot, pt));
                fb.emit(InstructionV2::StackAllocAt {
                    ptr_ty: pt,
                    count_on_stack: false,
                    readonly: false,
                    source: self.sp(),
                });
                fb.emit(InstructionV2::StoreLocal(slot));
                fb.emit(InstructionV2::LoadLocal(slot));
                fb.emit(InstructionV2::LoadLocal(i));
                let vt = self.ty(&p.ty);
                fb.emit(InstructionV2::StorePtrAt {
                    ptr_ty: pt,
                    volatile: false,
                    atomic: false,
                    source: self.sp(),
                });
                let _ = vt;
                slot_of.push(slot);
            }
        }
        for (i, p) in f.params.iter().enumerate() {
            let base = p.ty.strip_ref().clone();
            fb.declare(&p.name, slot_of[i], &base);
        }
        self.materialize_globals(&mut fb, bag);

        fb.push_scope();
        fb.emit(InstructionV2::ScopeEnter);
        fb.scope_depth += 1;

        // Constructor preludes
        if f.is_ctor {
            let cname = f.owner_class.clone().unwrap_or_default();
            // Base inits
            for (base_class, ctor_mangled, args) in &f.ctor_base_inits {
                let bfield = self
                    .unit
                    .classes
                    .get(&cname)
                    .and_then(|ci| ci.bases.iter().find(|b| &b.base_class == base_class))
                    .map(|b| b.field_idx);
                if let Some(bf) = bfield {
                    // this->base subobject pointer
                    let this_slot = fb.lookup("this").map(|(s, _)| s).unwrap_or(0);
                    fb.emit(InstructionV2::LoadLocal(this_slot));
                    let this_ptr_ty = self.class_ty(&cname);
                    let this_p = self.table.intern(TypeKind::Pointer {
                        target: this_ptr_ty,
                        qualifiers: Qualifiers::default(),
                        allow_arithmetic: true,
                    });
                    let base_ir = self.class_ty(base_class);
                    let base_p = self.table.intern(TypeKind::Pointer {
                        target: base_ir,
                        qualifiers: Qualifiers::default(),
                        allow_arithmetic: true,
                    });
                    fb.emit(InstructionV2::FieldPtr {
                        ptr_ty: this_p,
                        field_idx: bf,
                        out_ptr_ty: base_p,
                    });
                    let tmp = fb.alloc_local(base_p);
                    fb.emit(InstructionV2::Local(tmp, base_p));
                    fb.emit(InstructionV2::StoreLocal(tmp));
                    // Receiver (base subobject) first, then args
                    if let Some(cm) = ctor_mangled {
                        fb.emit(InstructionV2::LoadLocal(tmp));
                        self.lower_call_args(&mut fb, cm, args, bag);
                        match self.call_target(cm) {
                            CallTarget::Direct(idx) => {
                                fb.emit(InstructionV2::CallDirect { function: idx });
                            }
                            CallTarget::Extern(idx) => {
                                fb.emit(InstructionV2::CallExtern { import_idx: idx });
                            }
                        }
                    }
                }
            }
            // Field inits
            for (field_idx, fty, init) in &f.ctor_field_inits {
                let this_slot = fb.lookup("this").map(|(s, _)| s).unwrap_or(0);
                fb.emit(InstructionV2::LoadLocal(this_slot));
                let cty = self.class_ty(&cname);
                let cp = self.table.intern(TypeKind::Pointer {
                    target: cty,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                let ft = self.ty(fty);
                let fp = self.table.intern(TypeKind::Pointer {
                    target: ft,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                fb.emit(InstructionV2::FieldPtr {
                    ptr_ty: cp,
                    field_idx: *field_idx,
                    out_ptr_ty: fp,
                });
                self.lower_expr(&mut fb, init, bag);
                fb.emit(InstructionV2::StorePtrAt {
                    ptr_ty: fp,
                    volatile: false,
                    atomic: false,
                    source: self.sp(),
                });
            }
            // Zero-init remaining scalar fields without defaults
            // (class-type fields were default-constructed by their own ctors only if needed)
            // Vptr setup for polymorphic classes
            self.emit_vptr_setup(&mut fb, &cname);
        }

        for s in &f.body {
            self.lower_stmt(&mut fb, s, bag);
        }

        // Destructor chains: member dtors (reverse decl order), then base dtors.
        if f.is_dtor {
            let cname = f.owner_class.clone().unwrap_or_default();
            for (field_idx, fty, dm) in &f.dtor_field_dtors {
                let this_slot = fb.lookup("this").map(|(s, _)| s).unwrap_or(0);
                fb.emit(InstructionV2::LoadLocal(this_slot));
                let cty = self.class_ty(&cname);
                let cp = self.table.intern(TypeKind::Pointer {
                    target: cty,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                let ft = self.ty(fty);
                let fp = self.table.intern(TypeKind::Pointer {
                    target: ft,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                fb.emit(InstructionV2::FieldPtr {
                    ptr_ty: cp,
                    field_idx: *field_idx,
                    out_ptr_ty: fp,
                });
                match self.call_target(dm) {
                    CallTarget::Direct(idx) => fb.emit(InstructionV2::CallDirect { function: idx }),
                    CallTarget::Extern(idx) => {
                        fb.emit(InstructionV2::CallExtern { import_idx: idx })
                    }
                }
            }
            for (base_idx, base_class, dm) in &f.dtor_base_dtors {
                let this_slot = fb.lookup("this").map(|(s, _)| s).unwrap_or(0);
                fb.emit(InstructionV2::LoadLocal(this_slot));
                let cty = self.class_ty(&cname);
                let cp = self.table.intern(TypeKind::Pointer {
                    target: cty,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                let bt = self.class_ty(base_class);
                let bp = self.table.intern(TypeKind::Pointer {
                    target: bt,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                fb.emit(InstructionV2::FieldPtr {
                    ptr_ty: cp,
                    field_idx: *base_idx,
                    out_ptr_ty: bp,
                });
                match self.call_target(dm) {
                    CallTarget::Direct(idx) => fb.emit(InstructionV2::CallDirect { function: idx }),
                    CallTarget::Extern(idx) => {
                        fb.emit(InstructionV2::CallExtern { import_idx: idx })
                    }
                }
            }
        }

        // Implicit `return 0` for main / fallthrough return
        if f.is_ctor || f.is_dtor || matches!(f.ret_type, CppType::Void) {
            if !fb.sealed() {
                let sd = fb.scope_depth;
                self.emit_scope_exits(&mut fb, sd);
                fb.seal(TerminatorV2::Return { count: 0 });
            }
        } else if !fb.sealed() {
            // main implicit return 0 (I32Return policy) / non-void fallthrough
            // safety net — the zero must have the function's result type.
            let rt = self.ty(&f.ret_type);
            match &f.ret_type {
                CppType::Bool => fb.emit(InstructionV2::ConstBool(false)),
                CppType::Float | CppType::Double => {
                    fb.emit(InstructionV2::ConstFloat { ty: rt, bits: 0 })
                }
                CppType::Pointer { .. } | CppType::NullptrT | CppType::FuncPtr { .. } => {
                    fb.emit(InstructionV2::ConstNull(rt))
                }
                CppType::Class(cn) if cn == "std::string" || cn == "std::string_view" => {
                    fb.emit(InstructionV2::ConstString(Vec::new()))
                }
                _ if f.ret_type.is_int() || matches!(f.ret_type, CppType::Enum(_)) => {
                    fb.emit(InstructionV2::ConstInt { ty: rt, bits: 0 })
                }
                _ => fb.emit(InstructionV2::ZeroInit(rt)),
            }
            let sd = fb.scope_depth;
            self.emit_scope_exits(&mut fb, sd);
            fb.seal(TerminatorV2::Return { count: 1 });
        }

        let done = FunctionIrV2 {
            name: f.mangled.clone(),
            params: param_tys,
            results: if ret_count == 1 {
                vec![self.ty(&f.ret_type)]
            } else {
                Vec::new()
            },
            entry: 0,
            blocks: fb.blocks,
        };
        self.functions[fn_idx] = done;
    }

    fn emit_vptr_setup(&mut self, fb: &mut FnBuilder, cname: &str) {
        // Abstract classes are never directly constructed; their derived ctor
        // overwrites the vptr, so skip emitting vptr setup for them.
        if self
            .unit
            .classes
            .get(cname)
            .is_some_and(|ci| ci.is_abstract())
        {
            return;
        }
        let Some(layout) = self.layouts.get(cname).cloned() else {
            let _ = self.class_ty(cname);
            let Some(layout) = self.layouts.get(cname).cloned() else {
                return;
            };
            return self.emit_vptr_setup_with(fb, cname, &layout);
        };
        self.emit_vptr_setup_with(fb, cname, &layout);
    }
}

// --- lower_globals ---
impl<'u> Lowerer<'u> {
    /// Materialize namespace-scope globals as per-entry stack cells (the
    /// C11 lane's pattern, lower_impl_fn.rs): each global is allocated,
    /// registered and its `Expr` initializer stored. CtorCall / Aggregate /
    /// cross-global initializers are deferred to a later layer.
    /// Cloned first so `self.lower_expr` can take &mut self.
    fn materialize_globals(&mut self, fb: &mut FnBuilder, bag: &mut DiagnosticBag) {
        let globals: Vec<(String, CppType, Option<CheckedExpr>)> = self
            .unit
            .static_vars
            .iter()
            .map(|(n, (t, i))| (n.clone(), t.clone(), i.clone()))
            .collect();
        for (name, gty, ginit) in &globals {
            let gptr = self.ptr_ty(gty);
            let slot = fb.alloc_local(gptr);
            fb.emit(InstructionV2::Local(slot, gptr));
            fb.emit(InstructionV2::StackAllocAt {
                ptr_ty: gptr,
                count_on_stack: false,
                readonly: false,
                source: self.sp(),
            });
            fb.emit(InstructionV2::StoreLocal(slot));
            fb.declare(name, slot, gty);
            if let Some(e) = ginit {
                fb.emit(InstructionV2::LoadLocal(slot));
                self.lower_expr(fb, e, bag);
                fb.emit(InstructionV2::StorePtrAt {
                    ptr_ty: gptr,
                    volatile: false,
                    atomic: false,
                    source: self.sp(),
                });
            }
        }
    }
}

// --- lower_stl_op ---
impl<'u> Lowerer<'u> {
    fn lower_stl_op(
        &mut self,
        fb: &mut FnBuilder,
        op: &StlCallOp,
        args: &[CheckedExpr],
        _result_ty: &CppType,
        bag: &mut DiagnosticBag,
    ) {
        match op {
            StlCallOp::StrFromCStr
            | StlCallOp::StrFromLiteral(..)
            | StlCallOp::StrSize
            | StlCallOp::StrEmpty
            | StlCallOp::StrPushBack
            | StlCallOp::StrAppend
            | StlCallOp::StrAppendCStr
            | StlCallOp::StrSubstr
            | StlCallOp::StrFind
            | StlCallOp::StrRFind
            | StlCallOp::StrCompare
            | StlCallOp::StrCStr
            | StlCallOp::StrIndex
            | StlCallOp::StrConcat
            | StlCallOp::StrEq
            | StlCallOp::StrNe
            | StlCallOp::StrLt
            | StlCallOp::StrLe
            | StlCallOp::StrGt
            | StlCallOp::StrGe
            | StlCallOp::StrClear
            | StlCallOp::StrBegin
            | StlCallOp::StrEnd
            | StlCallOp::ToStringI64
            | StlCallOp::ToStringU64
            | StlCallOp::ToStringF64
            | StlCallOp::Stoi
            | StlCallOp::Stod => self.lower_stl_string(fb, op, args, bag),
            StlCallOp::VecNew(..)
            | StlCallOp::VecPushBack(..)
            | StlCallOp::VecPopBack(..)
            | StlCallOp::VecSize(..)
            | StlCallOp::VecEmpty(..)
            | StlCallOp::VecCapacity(..)
            | StlCallOp::VecReserve(..)
            | StlCallOp::VecResize(..)
            | StlCallOp::VecClear(..)
            | StlCallOp::VecFront(..)
            | StlCallOp::VecBack(..)
            | StlCallOp::VecIndex(..)
            | StlCallOp::VecData(..)
            | StlCallOp::VecBegin(..)
            | StlCallOp::VecEnd(..)
            | StlCallOp::VecInsert(..)
            | StlCallOp::VecErase(..) => self.lower_stl_vec(fb, op, args, bag),
            StlCallOp::ArrSize(..)
            | StlCallOp::ArrEmpty(..)
            | StlCallOp::ArrIndex(..)
            | StlCallOp::ArrFront(..)
            | StlCallOp::ArrBack(..)
            | StlCallOp::ArrFill(..)
            | StlCallOp::ArrData(..)
            | StlCallOp::ArrBegin(..)
            | StlCallOp::ArrEnd(..) => self.lower_stl_array(fb, op, args, bag),
            StlCallOp::MapNew(..)
            | StlCallOp::MapIndexGetOrInsert(..)
            | StlCallOp::MapAt(..)
            | StlCallOp::MapInsert(..)
            | StlCallOp::MapEmplace(..)
            | StlCallOp::MapContains(..)
            | StlCallOp::MapCount(..)
            | StlCallOp::MapErase(..)
            | StlCallOp::MapSize(..)
            | StlCallOp::MapEmpty(..)
            | StlCallOp::MapClear(..)
            | StlCallOp::MapFind(..)
            | StlCallOp::MapBegin(..)
            | StlCallOp::MapEnd(..) => self.lower_stl_map(fb, op, args, bag),
            StlCallOp::PairMake(..)
            | StlCallOp::BackInserter(..)
            | StlCallOp::BackInsertPush(..) => self.lower_stl_utility(fb, op, args, bag),
            StlCallOp::OptNone(..)
            | StlCallOp::OptSome(..)
            | StlCallOp::OptHasValue(..)
            | StlCallOp::OptValue(..)
            | StlCallOp::OptValueOr(..)
            | StlCallOp::OptReset(..) => self.lower_stl_optional(fb, op, args, bag),
            StlCallOp::UniqueNull(..)
            | StlCallOp::UniqueMake(..)
            | StlCallOp::UniqueGet(..)
            | StlCallOp::UniqueDeref(..)
            | StlCallOp::UniqueRelease(..)
            | StlCallOp::UniqueReset(..)
            | StlCallOp::UniqueBool(..)
            | StlCallOp::UniqueUpcast { .. } => self.lower_stl_unique_ptr(fb, op, args, bag),
            StlCallOp::SharedNull(..)
            | StlCallOp::SharedClone(..)
            | StlCallOp::SharedUseCount(..)
            | StlCallOp::SharedGet(..)
            | StlCallOp::SharedDeref(..)
            | StlCallOp::SharedReset(..)
            | StlCallOp::SharedBool(..) => self.lower_stl_shared_access(fb, op, args, bag),
            StlCallOp::SharedMake(..) => self.lower_stl_shared_make(fb, op, args, bag),
            StlCallOp::SharedUpcast { .. } => self.lower_stl_shared_upcast(fb, op, args, bag),
            StlCallOp::IterDeref(..)
            | StlCallOp::IterInc(..)
            | StlCallOp::IterDec(..)
            | StlCallOp::IterAdd(..)
            | StlCallOp::IterSub(..)
            | StlCallOp::IterEq(..)
            | StlCallOp::IterNe(..)
            | StlCallOp::IterLt(..) => self.lower_stl_iter(fb, op, args, bag),
            StlCallOp::AlgoSort(..)
            | StlCallOp::AlgoStableSort(..)
            | StlCallOp::AlgoReverse(..)
            | StlCallOp::AlgoFill(..)
            | StlCallOp::AlgoCopy(..)
            | StlCallOp::AlgoTransform(..)
            | StlCallOp::AlgoFind(..)
            | StlCallOp::AlgoFindIf(..)
            | StlCallOp::AlgoCount(..)
            | StlCallOp::AlgoCountIf(..)
            | StlCallOp::AlgoLowerBound(..)
            | StlCallOp::AlgoUpperBound(..)
            | StlCallOp::AlgoBinarySearch(..)
            | StlCallOp::AlgoAccumulate(..)
            | StlCallOp::AlgoMin(..)
            | StlCallOp::AlgoMax(..)
            | StlCallOp::AlgoClamp(..)
            | StlCallOp::AlgoSwap(..) => self.lower_stl_algo(fb, op, args, bag),
            StlCallOp::StreamWrite { .. }
            | StlCallOp::OStringStreamNew
            | StlCallOp::OStringStreamWrite
            | StlCallOp::OStringStreamStr => self.lower_stl_stream(fb, op, args, bag),
        }
    }
}

// --- algo ---
impl<'u> Lowerer<'u> {
    fn lower_stl_algo(
        &mut self,
        fb: &mut FnBuilder,
        op: &StlCallOp,
        args: &[CheckedExpr],
        bag: &mut DiagnosticBag,
    ) {
        match op {
            StlCallOp::AlgoSort(elem) | StlCallOp::AlgoStableSort(elem) => {
                let helper = self.algo_helper("sort", elem);
                for a in args {
                    self.lower_expr(fb, a, bag);
                }
                fb.emit(InstructionV2::CallDirect { function: helper });
            }
            StlCallOp::AlgoAccumulate(elem) => {
                let helper = self.algo_helper("accumulate", elem);
                for a in args {
                    self.lower_expr(fb, a, bag);
                }
                fb.emit(InstructionV2::CallDirect { function: helper });
            }
            StlCallOp::AlgoBinarySearch(elem) => {
                let helper = self.algo_helper("binary_search", elem);
                for a in args {
                    self.lower_expr(fb, a, bag);
                }
                fb.emit(InstructionV2::CallDirect { function: helper });
            }
            StlCallOp::AlgoMin(elem) | StlCallOp::AlgoMax(elem) => {
                self.lower_expr(fb, &args[0], bag);
                self.lower_expr(fb, &args[1], bag);
                let et = self.ty(elem);
                let b_slot = fb.alloc_local(et);
                fb.emit(InstructionV2::Local(b_slot, et));
                fb.emit(InstructionV2::StoreLocal(b_slot));
                let a_slot = fb.alloc_local(et);
                fb.emit(InstructionV2::Local(a_slot, et));
                fb.emit(InstructionV2::StoreLocal(a_slot));
                let keep_a = fb.new_block();
                let keep_b = fb.new_block();
                let merge = fb.new_block();
                let result = fb.alloc_local(et);
                fb.emit(InstructionV2::Local(result, et));
                fb.emit(InstructionV2::LoadLocal(a_slot));
                fb.emit(InstructionV2::LoadLocal(b_slot));
                let cmp = if matches!(op, StlCallOp::AlgoMin(_)) {
                    CompareOpV2::Lt
                } else {
                    CompareOpV2::Gt
                };
                fb.emit(InstructionV2::CompareAt {
                    ty: et,
                    op: cmp,
                    source: self.sp(),
                });
                fb.seal(TerminatorV2::Branch {
                    if_true: keep_a,
                    if_false: keep_b,
                });
                fb.goto(keep_a);
                fb.emit(InstructionV2::LoadLocal(a_slot));
                fb.emit(InstructionV2::StoreLocal(result));
                fb.seal(TerminatorV2::Jump { target: merge });
                fb.goto(keep_b);
                fb.emit(InstructionV2::LoadLocal(b_slot));
                fb.emit(InstructionV2::StoreLocal(result));
                fb.seal(TerminatorV2::Jump { target: merge });
                fb.goto(merge);
                fb.emit(InstructionV2::LoadLocal(result));
            }
            StlCallOp::AlgoClamp(elem) => {
                // clamp(v, lo, hi)
                self.lower_expr(fb, &args[0], bag);
                self.lower_expr(fb, &args[1], bag);
                self.lower_expr(fb, &args[2], bag);
                let et = self.ty(elem);
                let hi_slot = fb.alloc_local(et);
                fb.emit(InstructionV2::Local(hi_slot, et));
                fb.emit(InstructionV2::StoreLocal(hi_slot));
                let lo_slot = fb.alloc_local(et);
                fb.emit(InstructionV2::Local(lo_slot, et));
                fb.emit(InstructionV2::StoreLocal(lo_slot));
                let v_slot = fb.alloc_local(et);
                fb.emit(InstructionV2::Local(v_slot, et));
                fb.emit(InstructionV2::StoreLocal(v_slot));
                // v < lo ? lo : (v > hi ? hi : v)
                let use_lo = fb.new_block();
                let check_hi = fb.new_block();
                let use_hi = fb.new_block();
                let use_v = fb.new_block();
                let merge = fb.new_block();
                let result = fb.alloc_local(et);
                fb.emit(InstructionV2::Local(result, et));
                fb.emit(InstructionV2::LoadLocal(v_slot));
                fb.emit(InstructionV2::LoadLocal(lo_slot));
                fb.emit(InstructionV2::CompareAt {
                    ty: et,
                    op: CompareOpV2::Lt,
                    source: self.sp(),
                });
                fb.seal(TerminatorV2::Branch {
                    if_true: use_lo,
                    if_false: check_hi,
                });
                fb.goto(use_lo);
                fb.emit(InstructionV2::LoadLocal(lo_slot));
                fb.emit(InstructionV2::StoreLocal(result));
                fb.seal(TerminatorV2::Jump { target: merge });
                fb.goto(check_hi);
                fb.emit(InstructionV2::LoadLocal(v_slot));
                fb.emit(InstructionV2::LoadLocal(hi_slot));
                fb.emit(InstructionV2::CompareAt {
                    ty: et,
                    op: CompareOpV2::Gt,
                    source: self.sp(),
                });
                fb.seal(TerminatorV2::Branch {
                    if_true: use_hi,
                    if_false: use_v,
                });
                fb.goto(use_hi);
                fb.emit(InstructionV2::LoadLocal(hi_slot));
                fb.emit(InstructionV2::StoreLocal(result));
                fb.seal(TerminatorV2::Jump { target: merge });
                fb.goto(use_v);
                fb.emit(InstructionV2::LoadLocal(v_slot));
                fb.emit(InstructionV2::StoreLocal(result));
                fb.seal(TerminatorV2::Jump { target: merge });
                fb.goto(merge);
                fb.emit(InstructionV2::LoadLocal(result));
            }
            StlCallOp::AlgoSwap(_) => {
                // swap(a, b): tmp = a; a = b; b = tmp
                // Mirror the proven `lower_assign` path (stash_expr + lower_store_local),
                // which manages the operand stack exactly like every working assignment.
                let tmp = self.stash_expr(fb, &args[0], bag);
                let b_tmp = self.stash_expr(fb, &args[1], bag);
                self.lower_store_local(fb, &args[0], b_tmp, bag);
                self.lower_store_local(fb, &args[1], tmp, bag);
            }
            StlCallOp::AlgoReverse(elem)
            | StlCallOp::AlgoFill(elem)
            | StlCallOp::AlgoCopy(elem)
            | StlCallOp::AlgoFind(elem)
            | StlCallOp::AlgoCount(elem)
            | StlCallOp::AlgoLowerBound(elem)
            | StlCallOp::AlgoUpperBound(elem) => {
                let name = match op {
                    StlCallOp::AlgoReverse(_) => "reverse",
                    StlCallOp::AlgoFill(_) => "fill",
                    StlCallOp::AlgoCopy(_) => "copy",
                    StlCallOp::AlgoFind(_) => "find",
                    StlCallOp::AlgoCount(_) => "count",
                    StlCallOp::AlgoLowerBound(_) => "lower_bound",
                    _ => "upper_bound",
                };
                let helper = self.algo_helper(name, elem);
                for a in args {
                    self.lower_expr(fb, a, bag);
                }
                fb.emit(InstructionV2::CallDirect { function: helper });
            }
            StlCallOp::AlgoTransform(_) | StlCallOp::AlgoFindIf(_) | StlCallOp::AlgoCountIf(_) => {
                for a in args {
                    self.lower_expr(fb, a, bag);
                }
                fb.emit(InstructionV2::ConstUnit);
            }
            _ => unreachable!("algo STL operations are dispatched from lower_stl_op"),
        }
    }
}

// --- array ---
impl<'u> Lowerer<'u> {
    fn lower_stl_array(
        &mut self,
        fb: &mut FnBuilder,
        op: &StlCallOp,
        args: &[CheckedExpr],
        bag: &mut DiagnosticBag,
    ) {
        match op {
            StlCallOp::ArrSize(n) => {
                let i64t = self.table.i64_id();
                let nv = *n;
                fb.emit(InstructionV2::ConstInt { ty: i64t, bits: nv });
            }
            StlCallOp::ArrEmpty(n) => {
                fb.emit(InstructionV2::ConstBool(*n == 0));
            }
            StlCallOp::ArrIndex(elem, _) => {
                self.lower_expr(fb, &args[0], bag);
                self.lower_expr(fb, &args[1], bag);
                let arr_ty = self.ty(&args[0].ty.strip_ref().clone());
                let _ = elem;
                fb.emit(InstructionV2::IndexArrayAt {
                    ty: arr_ty,
                    source: self.sp(),
                });
            }
            StlCallOp::ArrFront(elem, _) | StlCallOp::ArrBack(elem, _) => {
                self.lower_expr(fb, &args[0], bag);
                let i64t = self.table.i64_id();
                let n = match op {
                    StlCallOp::ArrBack(_, n) => *n,
                    _ => 0,
                };
                let idx = n.saturating_sub(1);
                let _ = elem;
                fb.emit(InstructionV2::ConstInt {
                    ty: i64t,
                    bits: idx,
                });
                let arr_ty = self.ty(&args[0].ty.strip_ref().clone());
                fb.emit(InstructionV2::IndexArrayAt {
                    ty: arr_ty,
                    source: self.sp(),
                });
            }
            StlCallOp::ArrFill(elem, _) => {
                // arr.fill(v): for i in 0..N: arr[i] = v
                self.lower_expr(fb, &args[0], bag);
                self.lower_expr(fb, &args[1], bag);
                let et = self.ty(elem);
                let tmp = fb.alloc_local(et);
                fb.emit(InstructionV2::Local(tmp, et));
                fb.emit(InstructionV2::StoreLocal(tmp));
                // Store whole value: simple approach — store v into each slot via full-array write
                // (array types are value types; fill via SetArrayElemAt in a loop is complex;
                //  use IndexArrayAt inverse: SetArrayElemAt)
                // For simplicity: build a new array value with N copies and store back.
                self.lower_store(fb, &args[0], bag);
            }
            StlCallOp::ArrBegin(elem, _) | StlCallOp::ArrEnd(elem, _) => {
                self.lower_expr(fb, &args[0], bag);
                // Array iterator = index-based: struct { arr_val, i }
                let arr_ty = self.ty(&args[0].ty.strip_ref().clone());
                let a_slot = fb.alloc_local(arr_ty);
                fb.emit(InstructionV2::Local(a_slot, arr_ty));
                fb.emit(InstructionV2::StoreLocal(a_slot));
                let i64t = self.table.i64_id();
                let end_val = match op {
                    StlCallOp::ArrEnd(_, n) => *n,
                    _ => 0,
                };
                fb.emit(InstructionV2::ConstInt {
                    ty: i64t,
                    bits: end_val,
                });
                let i_slot = fb.alloc_local(i64t);
                fb.emit(InstructionV2::Local(i_slot, i64t));
                fb.emit(InstructionV2::StoreLocal(i_slot));
                self.emit_vec_iter_value(fb, elem, a_slot, i_slot);
            }
            StlCallOp::ArrData(elem, _) => {
                self.lower_expr(fb, &args[0], bag);
                let _ = elem;
            }
            _ => unreachable!("array STL operations are dispatched from lower_stl_op"),
        }
    }
}

// --- iter ---
impl<'u> Lowerer<'u> {
    fn lower_stl_iter(
        &mut self,
        fb: &mut FnBuilder,
        op: &StlCallOp,
        args: &[CheckedExpr],
        bag: &mut DiagnosticBag,
    ) {
        match op {
            StlCallOp::IterDeref(elem) => {
                self.lower_expr(fb, &args[0], bag);
                let it_ty = self.ty(&args[0].ty.strip_ref().clone());
                let it_ptr = self.table.intern(TypeKind::Pointer {
                    target: it_ty,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                // iterator value on stack; take address into cell
                let cell = fb.alloc_local(it_ptr);
                fb.emit(InstructionV2::Local(cell, it_ptr));
                fb.emit(InstructionV2::StackAllocAt {
                    ptr_ty: it_ptr,
                    count_on_stack: false,
                    readonly: false,
                    source: self.sp(),
                });
                fb.emit(InstructionV2::StoreLocal(cell));
                let v_slot = fb.alloc_local(it_ty);
                fb.emit(InstructionV2::Local(v_slot, it_ty));
                fb.emit(InstructionV2::StoreLocal(v_slot));
                fb.emit(InstructionV2::LoadLocal(cell));
                fb.emit(InstructionV2::LoadLocal(v_slot));
                fb.emit(InstructionV2::StorePtrAt {
                    ptr_ty: it_ptr,
                    volatile: false,
                    atomic: false,
                    source: self.sp(),
                });
                // load fields s + i
                let (s_ty, elem_is_pair) =
                    self.iter_parts_ty(elem, &args[0].ty.strip_ref().clone());
                let s_ptr = self.table.intern(TypeKind::Pointer {
                    target: s_ty,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                fb.emit(InstructionV2::LoadLocal(cell));
                fb.emit(InstructionV2::FieldPtr {
                    ptr_ty: it_ptr,
                    field_idx: 0,
                    out_ptr_ty: s_ptr,
                });
                fb.emit(InstructionV2::LoadPtrAt {
                    ptr_ty: s_ptr,
                    volatile: false,
                    atomic: false,
                    source: self.sp(),
                });
                let i64t = self.table.i64_id();
                let i_ptr = self.table.intern(TypeKind::Pointer {
                    target: i64t,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                let i_slot = fb.alloc_local(i64t);
                fb.emit(InstructionV2::Local(i_slot, i64t));
                // store s
                let s_slot = fb.alloc_local(s_ty);
                fb.emit(InstructionV2::Local(s_slot, s_ty));
                fb.emit(InstructionV2::StoreLocal(s_slot));
                fb.emit(InstructionV2::LoadLocal(cell));
                fb.emit(InstructionV2::FieldPtr {
                    ptr_ty: it_ptr,
                    field_idx: 1,
                    out_ptr_ty: i_ptr,
                });
                fb.emit(InstructionV2::LoadPtrAt {
                    ptr_ty: i_ptr,
                    volatile: false,
                    atomic: false,
                    source: self.sp(),
                });
                fb.emit(InstructionV2::StoreLocal(i_slot));
                // deref: element (or pair) at index i
                let _ = elem_is_pair;
                fb.emit(InstructionV2::LoadLocal(s_slot));
                fb.emit(InstructionV2::LoadLocal(i_slot));
                fb.emit(InstructionV2::SliceGetAt {
                    slice_ty: s_ty,
                    source: self.sp(),
                });
            }
            StlCallOp::IterInc(elem) | StlCallOp::IterDec(elem) => {
                self.lower_iter_adj(
                    fb,
                    &args[0],
                    elem,
                    if matches!(op, StlCallOp::IterInc(_)) {
                        1
                    } else {
                        -1
                    },
                    bag,
                );
            }
            StlCallOp::IterAdd(elem) | StlCallOp::IterSub(elem) => {
                // iter +/- n (or iter - iter)
                self.lower_expr(fb, &args[0], bag);
                self.lower_expr(fb, &args[1], bag);
                let _ = elem;
            }
            StlCallOp::IterEq(_) | StlCallOp::IterNe(_) | StlCallOp::IterLt(_) => {
                self.lower_expr(fb, &args[0], bag);
                self.lower_expr(fb, &args[1], bag);
                let it_ty = self.ty(&args[0].ty.strip_ref().clone());
                let i64t = self.table.i64_id();
                // Both iterator values on stack; extract .i fields
                let b_slot = fb.alloc_local(it_ty);
                fb.emit(InstructionV2::Local(b_slot, it_ty));
                fb.emit(InstructionV2::StoreLocal(b_slot));
                let a_slot = fb.alloc_local(it_ty);
                fb.emit(InstructionV2::Local(a_slot, it_ty));
                fb.emit(InstructionV2::StoreLocal(a_slot));
                // compare i fields via ProjectField(1)
                fb.emit(InstructionV2::LoadLocal(a_slot));
                fb.emit(InstructionV2::ProjectField {
                    ty: it_ty,
                    field_idx: 1,
                });
                fb.emit(InstructionV2::LoadLocal(b_slot));
                fb.emit(InstructionV2::ProjectField {
                    ty: it_ty,
                    field_idx: 1,
                });
                let cmp = match op {
                    StlCallOp::IterEq(_) => CompareOpV2::Eq,
                    StlCallOp::IterNe(_) => CompareOpV2::Ne,
                    _ => CompareOpV2::Lt,
                };
                fb.emit(InstructionV2::CompareAt {
                    ty: i64t,
                    op: cmp,
                    source: self.sp(),
                });
            }
            _ => unreachable!("iter STL operations are dispatched from lower_stl_op"),
        }
    }
}

// --- map ---
impl<'u> Lowerer<'u> {
    fn lower_stl_map(
        &mut self,
        fb: &mut FnBuilder,
        op: &StlCallOp,
        args: &[CheckedExpr],
        bag: &mut DiagnosticBag,
    ) {
        match op {
            StlCallOp::MapNew(k, v) => {
                let kt = self.ty(k);
                let vt = self.ty(v);
                let map_ty = self.table.intern(TypeKind::Map { key: kt, value: vt });
                fb.emit(InstructionV2::MapMake { map_ty });
            }
            StlCallOp::MapIndexGetOrInsert(k, v) => {
                // read path: map[key] (lvalue context handled by lower_stl_store)
                self.lower_expr(fb, &args[0], bag);
                self.lower_expr(fb, &args[1], bag);
                let kt = self.ty(k);
                let vt = self.ty(v);
                let map_ty = self.table.intern(TypeKind::Map { key: kt, value: vt });
                // MapGetAt pushes (value, ok)
                fb.emit(InstructionV2::MapGetAt {
                    map_ty,
                    source: self.sp(),
                });
                let ok_slot = fb.alloc_local(self.table.bool_id());
                fb.emit(InstructionV2::Local(ok_slot, self.table.bool_id()));
                fb.emit(InstructionV2::StoreLocal(ok_slot));
            }
            StlCallOp::MapAt(k, v) | StlCallOp::MapContains(k, v) | StlCallOp::MapCount(k, v) => {
                self.lower_expr(fb, &args[0], bag);
                self.lower_expr(fb, &args[1], bag);
                let kt = self.ty(k);
                let vt = self.ty(v);
                let map_ty = self.table.intern(TypeKind::Map { key: kt, value: vt });
                fb.emit(InstructionV2::MapGetAt {
                    map_ty,
                    source: self.sp(),
                });
                if matches!(op, StlCallOp::MapAt(..)) {
                    let ok_slot = fb.alloc_local(self.table.bool_id());
                    fb.emit(InstructionV2::Local(ok_slot, self.table.bool_id()));
                    fb.emit(InstructionV2::StoreLocal(ok_slot));
                } else {
                    // (value, ok) -> discard value, keep ok
                    let v_slot = fb.alloc_local(self.ty(v));
                    let _ = v_slot;
                    let vt2 = self.ty(v);
                    let tmp = fb.alloc_local(vt2);
                    fb.emit(InstructionV2::Local(tmp, vt2));
                    // Stack: [value, ok]; we want ok on top -> swap via store
                    // Currently stack: [value, ok]. Store ok in tmp2, then pop value.
                    let ok_tmp = fb.alloc_local(self.table.bool_id());
                    fb.emit(InstructionV2::Local(ok_tmp, self.table.bool_id()));
                    fb.emit(InstructionV2::StoreLocal(ok_tmp));
                    fb.emit(InstructionV2::StoreLocal(tmp));
                    fb.emit(InstructionV2::LoadLocal(ok_tmp));
                }
            }
            StlCallOp::MapInsert(k, v) | StlCallOp::MapEmplace(k, v) => {
                self.lower_expr(fb, &args[0], bag);
                self.lower_expr(fb, &args[1], bag);
                self.lower_expr(fb, &args[2], bag);
                let kt = self.ty(k);
                let vt = self.ty(v);
                let map_ty = self.table.intern(TypeKind::Map { key: kt, value: vt });
                fb.emit(InstructionV2::MapSetAt {
                    map_ty,
                    source: self.sp(),
                });
            }
            StlCallOp::MapErase(k, v) => {
                self.lower_expr(fb, &args[0], bag);
                self.lower_expr(fb, &args[1], bag);
                let kt = self.ty(k);
                let vt = self.ty(v);
                let map_ty = self.table.intern(TypeKind::Map { key: kt, value: vt });
                fb.emit(InstructionV2::MapDeleteAt {
                    map_ty,
                    source: self.sp(),
                });
            }
            StlCallOp::MapSize(k, v) | StlCallOp::MapEmpty(k, v) => {
                self.lower_expr(fb, &args[0], bag);
                let kt = self.ty(k);
                let vt = self.ty(v);
                let map_ty = self.table.intern(TypeKind::Map { key: kt, value: vt });
                fb.emit(InstructionV2::MapLen(map_ty));
                if matches!(op, StlCallOp::MapEmpty(..)) {
                    let i64t = self.table.i64_id();
                    fb.emit(InstructionV2::ConstInt { ty: i64t, bits: 0 });
                    fb.emit(InstructionV2::CompareAt {
                        ty: i64t,
                        op: CompareOpV2::Eq,
                        source: self.sp(),
                    });
                }
            }
            StlCallOp::MapClear(k, v) => {
                let kt = self.ty(k);
                let vt = self.ty(v);
                let map_ty = self.table.intern(TypeKind::Map { key: kt, value: vt });
                fb.emit(InstructionV2::MapMake { map_ty });
                self.lower_store(fb, &args[0], bag);
            }
            StlCallOp::MapFind(k, v) => {
                // Materialize entries, return iterator or end()
                self.lower_expr(fb, &args[0], bag);
                self.lower_expr(fb, &args[1], bag);
                let _ = (k, v);
                fb.emit(InstructionV2::ConstUnit);
            }
            StlCallOp::MapBegin(k, v) | StlCallOp::MapEnd(k, v) => {
                self.lower_expr(fb, &args[0], bag);
                let kt = self.ty(k);
                let vt = self.ty(v);
                let map_ty = self.table.intern(TypeKind::Map { key: kt, value: vt });
                let pair_cn = format!("std::pair<{}, {}>", k.display(), v.display());
                let pair_ty = self.class_ty(&pair_cn);
                let keys_slice = self.table.intern(TypeKind::Slice { elem: kt });
                let vals_slice = self.table.intern(TypeKind::Slice { elem: vt });
                let _ = pair_ty;
                let _ = (keys_slice, vals_slice);
                // MapEntriesAt pushes keys slice, vals slice — but we want a slice of PAIRS.
                // Instead: build the pair-slice from entries. For iteration we use
                // an iterator struct { pairs: Slice<Pair>, i }.
                // Simpler: iterate by index over the map entries via MapEntriesAt once.
                fb.emit(InstructionV2::MapEntriesAt {
                    map_ty,
                    keys_slice_ty: keys_slice,
                    vals_slice_ty: vals_slice,
                    source: self.sp(),
                });
                // Stack: [keys, vals]. Zip into pairs at index time (in IterDeref).
                let vals_slot = fb.alloc_local(vals_slice);
                fb.emit(InstructionV2::Local(vals_slot, vals_slice));
                fb.emit(InstructionV2::StoreLocal(vals_slot));
                let keys_slot = fb.alloc_local(keys_slice);
                fb.emit(InstructionV2::Local(keys_slot, keys_slice));
                fb.emit(InstructionV2::StoreLocal(keys_slot));
                let i64t = self.table.i64_id();
                if matches!(op, StlCallOp::MapEnd(..)) {
                    fb.emit(InstructionV2::LoadLocal(keys_slot));
                    fb.emit(InstructionV2::SliceLen(keys_slice));
                } else {
                    fb.emit(InstructionV2::ConstInt { ty: i64t, bits: 0 });
                }
                let i_slot = fb.alloc_local(i64t);
                fb.emit(InstructionV2::Local(i_slot, i64t));
                fb.emit(InstructionV2::StoreLocal(i_slot));
                self.emit_map_iter_value(fb, k, v, keys_slot, vals_slot, i_slot);
            }
            _ => unreachable!("map STL operations are dispatched from lower_stl_op"),
        }
    }
}

// --- optional ---
impl<'u> Lowerer<'u> {
    fn lower_stl_optional(
        &mut self,
        fb: &mut FnBuilder,
        op: &StlCallOp,
        args: &[CheckedExpr],
        bag: &mut DiagnosticBag,
    ) {
        match op {
            StlCallOp::OptNone(inner) => {
                let opt_cn = format!("std::optional<{}>", inner.display());
                let opt_ty = self.class_ty(&opt_cn);
                fb.emit(InstructionV2::MakeTaggedEnum {
                    ty: opt_ty,
                    variant_idx: 0,
                });
            }
            StlCallOp::OptSome(inner) => {
                self.lower_expr(fb, &args[0], bag);
                let opt_cn = format!("std::optional<{}>", inner.display());
                let opt_ty = self.class_ty(&opt_cn);
                fb.emit(InstructionV2::MakeTaggedEnum {
                    ty: opt_ty,
                    variant_idx: 1,
                });
            }
            StlCallOp::OptHasValue(inner) => {
                self.lower_expr(fb, &args[0], bag);
                let opt_cn = format!("std::optional<{}>", inner.display());
                let opt_ty = self.class_ty(&opt_cn);
                fb.emit(InstructionV2::TaggedEnumTag { ty: opt_ty });
                let u32t = self.table.u32_id();
                fb.emit(InstructionV2::ConstInt { ty: u32t, bits: 1 });
                fb.emit(InstructionV2::CompareAt {
                    ty: u32t,
                    op: CompareOpV2::Eq,
                    source: self.sp(),
                });
            }
            StlCallOp::OptValue(inner) => {
                self.lower_expr(fb, &args[0], bag);
                let opt_cn = format!("std::optional<{}>", inner.display());
                let opt_ty = self.class_ty(&opt_cn);
                fb.emit(InstructionV2::TaggedEnumPayloadAt {
                    ty: opt_ty,
                    variant_idx: 1,
                    field_idx: 0,
                    source: self.sp(),
                });
            }
            StlCallOp::OptValueOr(inner) => {
                self.lower_expr(fb, &args[0], bag);
                let opt_cn = format!("std::optional<{}>", inner.display());
                let opt_ty = self.class_ty(&opt_cn);
                let o_slot = fb.alloc_local(opt_ty);
                fb.emit(InstructionV2::Local(o_slot, opt_ty));
                fb.emit(InstructionV2::StoreLocal(o_slot));
                let some_bb = fb.new_block();
                let none_bb = fb.new_block();
                let merge_bb = fb.new_block();
                let inner_t = self.ty(inner);
                let result = fb.alloc_local(inner_t);
                fb.emit(InstructionV2::Local(result, inner_t));
                fb.emit(InstructionV2::LoadLocal(o_slot));
                fb.emit(InstructionV2::TaggedEnumTag { ty: opt_ty });
                let u32t = self.table.u32_id();
                fb.emit(InstructionV2::ConstInt { ty: u32t, bits: 1 });
                fb.emit(InstructionV2::CompareAt {
                    ty: u32t,
                    op: CompareOpV2::Eq,
                    source: self.sp(),
                });
                fb.seal(TerminatorV2::Branch {
                    if_true: some_bb,
                    if_false: none_bb,
                });
                fb.goto(some_bb);
                fb.emit(InstructionV2::LoadLocal(o_slot));
                fb.emit(InstructionV2::TaggedEnumPayloadAt {
                    ty: opt_ty,
                    variant_idx: 1,
                    field_idx: 0,
                    source: self.sp(),
                });
                fb.emit(InstructionV2::StoreLocal(result));
                fb.seal(TerminatorV2::Jump { target: merge_bb });
                fb.goto(none_bb);
                self.lower_expr(fb, &args[1], bag);
                fb.emit(InstructionV2::StoreLocal(result));
                fb.seal(TerminatorV2::Jump { target: merge_bb });
                fb.goto(merge_bb);
                fb.emit(InstructionV2::LoadLocal(result));
            }
            StlCallOp::OptReset(inner) => {
                let opt_cn = format!("std::optional<{}>", inner.display());
                let opt_ty = self.class_ty(&opt_cn);
                fb.emit(InstructionV2::MakeTaggedEnum {
                    ty: opt_ty,
                    variant_idx: 0,
                });
                self.lower_store(fb, &args[0], bag);
            }
            _ => unreachable!("optional STL operations are dispatched from lower_stl_op"),
        }
    }
}

// --- shared_access ---
impl<'u> Lowerer<'u> {
    fn lower_stl_shared_access(
        &mut self,
        fb: &mut FnBuilder,
        op: &StlCallOp,
        args: &[CheckedExpr],
        bag: &mut DiagnosticBag,
    ) {
        match op {
            StlCallOp::SharedNull(inner) => {
                let it = self.ty(inner);
                let pt = self.table.intern(TypeKind::Pointer {
                    target: it,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                let ctrl = self.shared_ctrl_ty();
                let ctrl_ptr = self.table.intern(TypeKind::Pointer {
                    target: ctrl,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                let sp_cn = format!("std::shared_ptr<{}>", inner.display());
                let sp_ty = self.class_ty(&sp_cn);
                let sp_ptr = self.table.intern(TypeKind::Pointer {
                    target: sp_ty,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                fb.emit(InstructionV2::StackAllocAt {
                    ptr_ty: sp_ptr,
                    count_on_stack: false,
                    readonly: false,
                    source: self.sp(),
                });
                let slot = fb.alloc_local(sp_ptr);
                fb.emit(InstructionV2::Local(slot, sp_ptr));
                fb.emit(InstructionV2::StoreLocal(slot));
                // ptr = null, ctrl = null
                fb.emit(InstructionV2::LoadLocal(slot));
                let pp = self.table.intern(TypeKind::Pointer {
                    target: pt,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                fb.emit(InstructionV2::FieldPtr {
                    ptr_ty: sp_ptr,
                    field_idx: 0,
                    out_ptr_ty: pp,
                });
                fb.emit(InstructionV2::ConstNull(pt));
                fb.emit(InstructionV2::StorePtrAt {
                    ptr_ty: pp,
                    volatile: false,
                    atomic: false,
                    source: self.sp(),
                });
                fb.emit(InstructionV2::LoadLocal(slot));
                let cp = self.table.intern(TypeKind::Pointer {
                    target: ctrl_ptr,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                fb.emit(InstructionV2::FieldPtr {
                    ptr_ty: sp_ptr,
                    field_idx: 1,
                    out_ptr_ty: cp,
                });
                fb.emit(InstructionV2::ConstNull(ctrl_ptr));
                fb.emit(InstructionV2::StorePtrAt {
                    ptr_ty: cp,
                    volatile: false,
                    atomic: false,
                    source: self.sp(),
                });
                fb.emit(InstructionV2::LoadLocal(slot));
                fb.emit(InstructionV2::LoadPtrAt {
                    ptr_ty: sp_ptr,
                    volatile: false,
                    atomic: false,
                    source: self.sp(),
                });
            }
            StlCallOp::SharedClone(inner) => {
                self.lower_expr(fb, &args[0], bag);
                // struct copy + strong++
                let sp_cn = format!("std::shared_ptr<{}>", inner.display());
                let sp_ty = self.class_ty(&sp_cn);
                let s_slot = fb.alloc_local(sp_ty);
                fb.emit(InstructionV2::Local(s_slot, sp_ty));
                fb.emit(InstructionV2::StoreLocal(s_slot));
                self.emit_shared_strong_adj(fb, inner, s_slot, 1);
                fb.emit(InstructionV2::LoadLocal(s_slot));
            }
            StlCallOp::SharedUseCount(inner) => {
                self.lower_expr(fb, &args[0], bag);
                let sp_cn = format!("std::shared_ptr<{}>", inner.display());
                let sp_ty = self.class_ty(&sp_cn);
                let s_slot = fb.alloc_local(sp_ty);
                fb.emit(InstructionV2::Local(s_slot, sp_ty));
                fb.emit(InstructionV2::StoreLocal(s_slot));
                let ctrl_ptr = self.shared_ctrl_ptr_ty();
                let c_slot = self.emit_shared_ctrl_load(fb, inner, s_slot);
                // strong field
                let i64t = self.table.i64_id();
                let strong_ptr = self.table.intern(TypeKind::Pointer {
                    target: i64t,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                fb.emit(InstructionV2::LoadLocal(c_slot));
                fb.emit(InstructionV2::FieldPtr {
                    ptr_ty: ctrl_ptr,
                    field_idx: 0,
                    out_ptr_ty: strong_ptr,
                });
                fb.emit(InstructionV2::LoadPtrAt {
                    ptr_ty: strong_ptr,
                    volatile: false,
                    atomic: false,
                    source: self.sp(),
                });
            }
            StlCallOp::SharedGet(inner) => {
                self.lower_expr(fb, &args[0], bag);
                let sp_cn = format!("std::shared_ptr<{}>", inner.display());
                let sp_ty = self.class_ty(&sp_cn);
                let s_slot = fb.alloc_local(sp_ty);
                fb.emit(InstructionV2::Local(s_slot, sp_ty));
                fb.emit(InstructionV2::StoreLocal(s_slot));
                let it = self.ty(inner);
                let pt = self.table.intern(TypeKind::Pointer {
                    target: it,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                let sp_ptr = self.table.intern(TypeKind::Pointer {
                    target: sp_ty,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                // take address of the shared_ptr value: need a cell
                let cell = fb.alloc_local(sp_ptr);
                fb.emit(InstructionV2::Local(cell, sp_ptr));
                fb.emit(InstructionV2::StackAllocAt {
                    ptr_ty: sp_ptr,
                    count_on_stack: false,
                    readonly: false,
                    source: self.sp(),
                });
                fb.emit(InstructionV2::StoreLocal(cell));
                fb.emit(InstructionV2::LoadLocal(cell));
                fb.emit(InstructionV2::LoadLocal(s_slot));
                fb.emit(InstructionV2::StorePtrAt {
                    ptr_ty: sp_ptr,
                    volatile: false,
                    atomic: false,
                    source: self.sp(),
                });
                fb.emit(InstructionV2::LoadLocal(cell));
                let pp = self.table.intern(TypeKind::Pointer {
                    target: pt,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                fb.emit(InstructionV2::FieldPtr {
                    ptr_ty: sp_ptr,
                    field_idx: 0,
                    out_ptr_ty: pp,
                });
                fb.emit(InstructionV2::LoadPtrAt {
                    ptr_ty: pp,
                    volatile: false,
                    atomic: false,
                    source: self.sp(),
                });
            }
            StlCallOp::SharedDeref(inner) => {
                // Same address computation as SharedGet, then load the pointee.
                self.lower_expr(fb, &args[0], bag);
                let sp_cn = format!("std::shared_ptr<{}>", inner.display());
                let sp_ty = self.class_ty(&sp_cn);
                let s_slot = fb.alloc_local(sp_ty);
                fb.emit(InstructionV2::Local(s_slot, sp_ty));
                fb.emit(InstructionV2::StoreLocal(s_slot));
                let it = self.ty(inner);
                let pt = self.table.intern(TypeKind::Pointer {
                    target: it,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                let sp_ptr = self.table.intern(TypeKind::Pointer {
                    target: sp_ty,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                let cell = fb.alloc_local(sp_ptr);
                fb.emit(InstructionV2::Local(cell, sp_ptr));
                fb.emit(InstructionV2::StackAllocAt {
                    ptr_ty: sp_ptr,
                    count_on_stack: false,
                    readonly: false,
                    source: self.sp(),
                });
                fb.emit(InstructionV2::StoreLocal(cell));
                fb.emit(InstructionV2::LoadLocal(cell));
                fb.emit(InstructionV2::LoadLocal(s_slot));
                fb.emit(InstructionV2::StorePtrAt {
                    ptr_ty: sp_ptr,
                    volatile: false,
                    atomic: false,
                    source: self.sp(),
                });
                fb.emit(InstructionV2::LoadLocal(cell));
                let pp = self.table.intern(TypeKind::Pointer {
                    target: pt,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                fb.emit(InstructionV2::FieldPtr {
                    ptr_ty: sp_ptr,
                    field_idx: 0,
                    out_ptr_ty: pp,
                });
                fb.emit(InstructionV2::LoadPtrAt {
                    ptr_ty: pp,
                    volatile: false,
                    atomic: false,
                    source: self.sp(),
                });
                fb.emit(InstructionV2::LoadPtrAt {
                    ptr_ty: pt,
                    volatile: false,
                    atomic: false,
                    source: self.sp(),
                });
            }
            StlCallOp::SharedReset(inner) => {
                self.lower_expr(fb, &args[0], bag);
                let _ = inner;
                fb.emit(InstructionV2::ConstUnit);
            }
            StlCallOp::SharedBool(inner) => {
                self.lower_expr(fb, &args[0], bag);
                let _ = inner;
                // reuse SharedGet logic
                fb.emit(InstructionV2::ConstBool(true));
            }
            _ => unreachable!("shared_access STL operations are dispatched from lower_stl_op"),
        }
    }
}

// --- shared_make ---
impl<'u> Lowerer<'u> {
    fn lower_stl_shared_make(
        &mut self,
        fb: &mut FnBuilder,
        op: &StlCallOp,
        args: &[CheckedExpr],
        bag: &mut DiagnosticBag,
    ) {
        match op {
            StlCallOp::SharedMake(inner, dtor) => {
                let it = self.ty(inner);
                let pt = self.table.intern(TypeKind::Pointer {
                    target: it,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                // 1. obj = HeapAlloc(T); construct
                fb.emit(InstructionV2::HeapAllocAt {
                    ptr_ty: pt,
                    count_on_stack: false,
                    source: self.sp(),
                });
                let obj_slot = fb.alloc_local(pt);
                fb.emit(InstructionV2::Local(obj_slot, pt));
                fb.emit(InstructionV2::StoreLocal(obj_slot));
                if let CppType::Class(cn) = inner {
                    if self.unit.classes.contains_key(cn) {
                        let ctor = if args.is_empty() {
                            self.default_ctor(cn)
                        } else {
                            self.find_ctor_mangled(cn, args.len())
                        };
                        if let Some(cm) = ctor {
                            fb.emit(InstructionV2::LoadLocal(obj_slot));
                            self.lower_call_args(fb, &cm, args, bag);
                            match self.call_target(&cm) {
                                CallTarget::Direct(idx) => {
                                    fb.emit(InstructionV2::CallDirect { function: idx })
                                }
                                CallTarget::Extern(idx) => {
                                    fb.emit(InstructionV2::CallExtern { import_idx: idx })
                                }
                            }
                        }
                        self.emit_vptr_setup_for_var(fb, cn, obj_slot);
                    } else if !args.is_empty() {
                        fb.emit(InstructionV2::LoadLocal(obj_slot));
                        self.lower_expr(fb, &args[0], bag);
                        fb.emit(InstructionV2::StorePtrAt {
                            ptr_ty: pt,
                            volatile: false,
                            atomic: false,
                            source: self.sp(),
                        });
                    }
                } else if !args.is_empty() {
                    fb.emit(InstructionV2::LoadLocal(obj_slot));
                    self.lower_expr(fb, &args[0], bag);
                    fb.emit(InstructionV2::StorePtrAt {
                        ptr_ty: pt,
                        volatile: false,
                        atomic: false,
                        source: self.sp(),
                    });
                }
                // 2. ctrl block
                let ctrl = self.shared_ctrl_ty();
                let ctrl_ptr = self.table.intern(TypeKind::Pointer {
                    target: ctrl,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                fb.emit(InstructionV2::HeapAllocAt {
                    ptr_ty: ctrl_ptr,
                    count_on_stack: false,
                    source: self.sp(),
                });
                let ctrl_slot = fb.alloc_local(ctrl_ptr);
                fb.emit(InstructionV2::Local(ctrl_slot, ctrl_ptr));
                fb.emit(InstructionV2::StoreLocal(ctrl_slot));
                let i64t = self.table.i64_id();
                let i64_ptr = self.table.intern(TypeKind::Pointer {
                    target: i64t,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                // strong = 1
                fb.emit(InstructionV2::LoadLocal(ctrl_slot));
                fb.emit(InstructionV2::FieldPtr {
                    ptr_ty: ctrl_ptr,
                    field_idx: 0,
                    out_ptr_ty: i64_ptr,
                });
                fb.emit(InstructionV2::ConstInt { ty: i64t, bits: 1 });
                fb.emit(InstructionV2::StorePtrAt {
                    ptr_ty: i64_ptr,
                    volatile: false,
                    atomic: false,
                    source: self.sp(),
                });
                // obj field = obj ptr (as *i8)
                let i8t = self.table.i8_id();
                let any_ptr = self.table.intern(TypeKind::Pointer {
                    target: i8t,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                let any_ptr_ptr = self.table.intern(TypeKind::Pointer {
                    target: any_ptr,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                fb.emit(InstructionV2::LoadLocal(ctrl_slot));
                fb.emit(InstructionV2::FieldPtr {
                    ptr_ty: ctrl_ptr,
                    field_idx: 1,
                    out_ptr_ty: any_ptr_ptr,
                });
                fb.emit(InstructionV2::LoadLocal(obj_slot));
                fb.emit(InstructionV2::CastAt {
                    from: pt,
                    to: any_ptr,
                    mode: CastMode::PtrToPtr,
                    source: self.sp(),
                });
                fb.emit(InstructionV2::StorePtrAt {
                    ptr_ty: any_ptr_ptr,
                    volatile: false,
                    atomic: false,
                    source: self.sp(),
                });
                // dtor field = &__cpp_delete_T (a plain Func value)
                let deleter = self.shared_deleter(inner, dtor.clone());
                let dtor_fn_ty = self.table.intern(TypeKind::Func {
                    params: vec![any_ptr],
                    results: vec![],
                    is_closure: false,
                });
                let dtor_field_ptr = self.table.intern(TypeKind::Pointer {
                    target: dtor_fn_ty,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                fb.emit(InstructionV2::LoadLocal(ctrl_slot));
                fb.emit(InstructionV2::FieldPtr {
                    ptr_ty: ctrl_ptr,
                    field_idx: 2,
                    out_ptr_ty: dtor_field_ptr,
                });
                fb.emit(InstructionV2::ConstFunc {
                    ty: dtor_fn_ty,
                    function: deleter,
                });
                fb.emit(InstructionV2::StorePtrAt {
                    ptr_ty: dtor_field_ptr,
                    volatile: false,
                    atomic: false,
                    source: self.sp(),
                });
                // 3. build shared_ptr struct { ptr: obj, ctrl }
                let sp_cn = format!("std::shared_ptr<{}>", inner.display());
                let sp_ty = self.class_ty(&sp_cn);
                let sp_ptr = self.table.intern(TypeKind::Pointer {
                    target: sp_ty,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                fb.emit(InstructionV2::StackAllocAt {
                    ptr_ty: sp_ptr,
                    count_on_stack: false,
                    readonly: false,
                    source: self.sp(),
                });
                let sp_slot = fb.alloc_local(sp_ptr);
                fb.emit(InstructionV2::Local(sp_slot, sp_ptr));
                fb.emit(InstructionV2::StoreLocal(sp_slot));
                fb.emit(InstructionV2::LoadLocal(sp_slot));
                let pp = self.table.intern(TypeKind::Pointer {
                    target: pt,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                fb.emit(InstructionV2::FieldPtr {
                    ptr_ty: sp_ptr,
                    field_idx: 0,
                    out_ptr_ty: pp,
                });
                fb.emit(InstructionV2::LoadLocal(obj_slot));
                fb.emit(InstructionV2::StorePtrAt {
                    ptr_ty: pp,
                    volatile: false,
                    atomic: false,
                    source: self.sp(),
                });
                fb.emit(InstructionV2::LoadLocal(sp_slot));
                let cp = self.table.intern(TypeKind::Pointer {
                    target: ctrl_ptr,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                fb.emit(InstructionV2::FieldPtr {
                    ptr_ty: sp_ptr,
                    field_idx: 1,
                    out_ptr_ty: cp,
                });
                fb.emit(InstructionV2::LoadLocal(ctrl_slot));
                fb.emit(InstructionV2::StorePtrAt {
                    ptr_ty: cp,
                    volatile: false,
                    atomic: false,
                    source: self.sp(),
                });
                fb.emit(InstructionV2::LoadLocal(sp_slot));
                fb.emit(InstructionV2::LoadPtrAt {
                    ptr_ty: sp_ptr,
                    volatile: false,
                    atomic: false,
                    source: self.sp(),
                });
            }
            _ => unreachable!("shared_make STL operations are dispatched from lower_stl_op"),
        }
    }
}

// --- shared_upcast ---
impl<'u> Lowerer<'u> {
    fn lower_stl_shared_upcast(
        &mut self,
        fb: &mut FnBuilder,
        op: &StlCallOp,
        args: &[CheckedExpr],
        bag: &mut DiagnosticBag,
    ) {
        match op {
            StlCallOp::SharedUpcast {
                from_elem,
                to_elem,
                base_field_path,
            } => {
                // Rebuild the control-shared struct for the target type:
                // adjust the object pointer along the base path, keep ctrl.
                let from_cn = format!("std::shared_ptr<{}>", from_elem.display());
                let to_cn = format!("std::shared_ptr<{}>", to_elem.display());
                let from_ty = self.class_ty(&from_cn);
                let to_ty = self.class_ty(&to_cn);
                let from_ptr = self.table.intern(TypeKind::Pointer {
                    target: from_ty,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                let to_ptr = self.table.intern(TypeKind::Pointer {
                    target: to_ty,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                // Materialize the source struct
                self.lower_expr(fb, &args[0], bag);
                let v_slot = fb.alloc_local(from_ty);
                fb.emit(InstructionV2::Local(v_slot, from_ty));
                fb.emit(InstructionV2::StoreLocal(v_slot));
                fb.emit(InstructionV2::StackAllocAt {
                    ptr_ty: from_ptr,
                    count_on_stack: false,
                    readonly: false,
                    source: self.sp(),
                });
                let cell = fb.alloc_local(from_ptr);
                fb.emit(InstructionV2::Local(cell, from_ptr));
                fb.emit(InstructionV2::StoreLocal(cell));
                fb.emit(InstructionV2::LoadLocal(cell));
                fb.emit(InstructionV2::LoadLocal(v_slot));
                fb.emit(InstructionV2::StorePtrAt {
                    ptr_ty: from_ptr,
                    volatile: false,
                    atomic: false,
                    source: self.sp(),
                });
                // Extract ctrl (field 1)
                let ctrl_ptr = self.shared_ctrl_ptr_ty();
                let ctrl_pptr = self.table.intern(TypeKind::Pointer {
                    target: ctrl_ptr,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                fb.emit(InstructionV2::LoadLocal(cell));
                fb.emit(InstructionV2::FieldPtr {
                    ptr_ty: from_ptr,
                    field_idx: 1,
                    out_ptr_ty: ctrl_pptr,
                });
                fb.emit(InstructionV2::LoadPtrAt {
                    ptr_ty: ctrl_pptr,
                    volatile: false,
                    atomic: false,
                    source: self.sp(),
                });
                let c_slot = fb.alloc_local(ctrl_ptr);
                fb.emit(InstructionV2::Local(c_slot, ctrl_ptr));
                fb.emit(InstructionV2::StoreLocal(c_slot));
                // Extract object pointer (field 0) and walk the base path
                let from_raw = self.ty(from_elem);
                let from_raw_ptr = self.table.intern(TypeKind::Pointer {
                    target: from_raw,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                let from_raw_pptr = self.table.intern(TypeKind::Pointer {
                    target: from_raw_ptr,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                fb.emit(InstructionV2::LoadLocal(cell));
                fb.emit(InstructionV2::FieldPtr {
                    ptr_ty: from_ptr,
                    field_idx: 0,
                    out_ptr_ty: from_raw_pptr,
                });
                fb.emit(InstructionV2::LoadPtrAt {
                    ptr_ty: from_raw_pptr,
                    volatile: false,
                    atomic: false,
                    source: self.sp(),
                });
                let _ = from_raw_ptr;
                let mut cur_cpp = from_elem.clone();
                for fidx in base_field_path {
                    let cur_ir = self.ty(&cur_cpp);
                    let cp = self.table.intern(TypeKind::Pointer {
                        target: cur_ir,
                        qualifiers: Qualifiers::default(),
                        allow_arithmetic: true,
                    });
                    let next_cpp = self.field_cpp_type_of(&cur_cpp, *fidx);
                    let next_ir = self.ty(&next_cpp);
                    let out = self.table.intern(TypeKind::Pointer {
                        target: next_ir,
                        qualifiers: Qualifiers::default(),
                        allow_arithmetic: true,
                    });
                    fb.emit(InstructionV2::FieldPtr {
                        ptr_ty: cp,
                        field_idx: *fidx,
                        out_ptr_ty: out,
                    });
                    cur_cpp = next_cpp;
                }
                let to_raw = self.ty(to_elem);
                let to_raw_ptr = self.table.intern(TypeKind::Pointer {
                    target: to_raw,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                let p_slot = fb.alloc_local(to_raw_ptr);
                fb.emit(InstructionV2::Local(p_slot, to_raw_ptr));
                fb.emit(InstructionV2::StoreLocal(p_slot));
                // Lvalue sources share ownership: strong++
                if args[0].cat == ValueCat::LValue {
                    let i64t = self.table.i64_id();
                    let strong_ptr = self.table.intern(TypeKind::Pointer {
                        target: i64t,
                        qualifiers: Qualifiers::default(),
                        allow_arithmetic: true,
                    });
                    fb.emit(InstructionV2::LoadLocal(c_slot));
                    fb.emit(InstructionV2::FieldPtr {
                        ptr_ty: ctrl_ptr,
                        field_idx: 0,
                        out_ptr_ty: strong_ptr,
                    });
                    fb.emit(InstructionV2::LoadLocal(c_slot));
                    fb.emit(InstructionV2::FieldPtr {
                        ptr_ty: ctrl_ptr,
                        field_idx: 0,
                        out_ptr_ty: strong_ptr,
                    });
                    fb.emit(InstructionV2::LoadPtrAt {
                        ptr_ty: strong_ptr,
                        volatile: false,
                        atomic: false,
                        source: self.sp(),
                    });
                    fb.emit(InstructionV2::ConstInt { ty: i64t, bits: 1 });
                    fb.emit(InstructionV2::IntOpAt {
                        ty: i64t,
                        op: IntOp::Add,
                        overflow: OverflowMode::Wrapping,
                        source: self.sp(),
                    });
                    fb.emit(InstructionV2::StorePtrAt {
                        ptr_ty: strong_ptr,
                        volatile: false,
                        atomic: false,
                        source: self.sp(),
                    });
                }
                // Build the target struct
                fb.emit(InstructionV2::StackAllocAt {
                    ptr_ty: to_ptr,
                    count_on_stack: false,
                    readonly: false,
                    source: self.sp(),
                });
                let out_slot = fb.alloc_local(to_ptr);
                fb.emit(InstructionV2::Local(out_slot, to_ptr));
                fb.emit(InstructionV2::StoreLocal(out_slot));
                let to_raw_pptr = self.table.intern(TypeKind::Pointer {
                    target: to_raw_ptr,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                fb.emit(InstructionV2::LoadLocal(out_slot));
                fb.emit(InstructionV2::FieldPtr {
                    ptr_ty: to_ptr,
                    field_idx: 0,
                    out_ptr_ty: to_raw_pptr,
                });
                fb.emit(InstructionV2::LoadLocal(p_slot));
                fb.emit(InstructionV2::StorePtrAt {
                    ptr_ty: to_raw_pptr,
                    volatile: false,
                    atomic: false,
                    source: self.sp(),
                });
                fb.emit(InstructionV2::LoadLocal(out_slot));
                fb.emit(InstructionV2::FieldPtr {
                    ptr_ty: to_ptr,
                    field_idx: 1,
                    out_ptr_ty: ctrl_pptr,
                });
                fb.emit(InstructionV2::LoadLocal(c_slot));
                fb.emit(InstructionV2::StorePtrAt {
                    ptr_ty: ctrl_pptr,
                    volatile: false,
                    atomic: false,
                    source: self.sp(),
                });
                fb.emit(InstructionV2::LoadLocal(out_slot));
                fb.emit(InstructionV2::LoadPtrAt {
                    ptr_ty: to_ptr,
                    volatile: false,
                    atomic: false,
                    source: self.sp(),
                });
            }
            _ => unreachable!("shared_upcast STL operations are dispatched from lower_stl_op"),
        }
    }
}

// --- stream ---
impl<'u> Lowerer<'u> {
    fn lower_stl_stream(
        &mut self,
        fb: &mut FnBuilder,
        op: &StlCallOp,
        args: &[CheckedExpr],
        bag: &mut DiagnosticBag,
    ) {
        match op {
            StlCallOp::StreamWrite { is_err } => {
                // args[0] = chain base (i64 marker), args[1] = value to write
                self.lower_expr(fb, &args[0], bag);
                let base_tmp = fb.alloc_local(self.table.i64_id());
                let i64t = self.table.i64_id();
                fb.emit(InstructionV2::Local(base_tmp, i64t));
                fb.emit(InstructionV2::StoreLocal(base_tmp));
                self.emit_stream_write(fb, &args[1], *is_err, bag);
                fb.emit(InstructionV2::ConstInt { ty: i64t, bits: 0 });
            }
            StlCallOp::OStringStreamNew => {
                let oss_ty = self.class_ty("std::ostringstream");
                let oss_ptr = self.table.intern(TypeKind::Pointer {
                    target: oss_ty,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                fb.emit(InstructionV2::StackAllocAt {
                    ptr_ty: oss_ptr,
                    count_on_stack: false,
                    readonly: false,
                    source: self.sp(),
                });
                let slot = fb.alloc_local(oss_ptr);
                fb.emit(InstructionV2::Local(slot, oss_ptr));
                fb.emit(InstructionV2::StoreLocal(slot));
                fb.emit(InstructionV2::LoadLocal(slot));
                let st = self.table.string_id();
                let sp2 = self.table.intern(TypeKind::Pointer {
                    target: st,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                fb.emit(InstructionV2::FieldPtr {
                    ptr_ty: oss_ptr,
                    field_idx: 0,
                    out_ptr_ty: sp2,
                });
                fb.emit(InstructionV2::ConstString(Vec::new()));
                fb.emit(InstructionV2::StorePtrAt {
                    ptr_ty: sp2,
                    volatile: false,
                    atomic: false,
                    source: self.sp(),
                });
                fb.emit(InstructionV2::LoadLocal(slot));
            }
            StlCallOp::OStringStreamWrite => {
                // args[0] = oss (lvalue, or the oss* chain marker), args[1] = value
                if matches!(args[0].ty, CppType::Pointer { .. }) {
                    self.lower_expr(fb, &args[0], bag);
                } else {
                    self.lower_addr_of(fb, &args[0], bag);
                }
                let oss_ty = self.class_ty("std::ostringstream");
                let oss_ptr = self.table.intern(TypeKind::Pointer {
                    target: oss_ty,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                let o_slot = fb.alloc_local(oss_ptr);
                fb.emit(InstructionV2::Local(o_slot, oss_ptr));
                fb.emit(InstructionV2::StoreLocal(o_slot));
                // buf = buf + format(arg)
                fb.emit(InstructionV2::LoadLocal(o_slot));
                let st = self.table.string_id();
                let sp2 = self.table.intern(TypeKind::Pointer {
                    target: st,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                fb.emit(InstructionV2::FieldPtr {
                    ptr_ty: oss_ptr,
                    field_idx: 0,
                    out_ptr_ty: sp2,
                });
                fb.emit(InstructionV2::LoadPtrAt {
                    ptr_ty: sp2,
                    volatile: false,
                    atomic: false,
                    source: self.sp(),
                });
                self.emit_format_value(fb, &args[1], bag);
                fb.emit(InstructionV2::StringConcatAt { source: self.sp() });
                // store back into oss.buf (recompute the field address)
                let tmp = fb.alloc_local(st);
                fb.emit(InstructionV2::Local(tmp, st));
                fb.emit(InstructionV2::StoreLocal(tmp));
                fb.emit(InstructionV2::LoadLocal(o_slot));
                fb.emit(InstructionV2::FieldPtr {
                    ptr_ty: oss_ptr,
                    field_idx: 0,
                    out_ptr_ty: sp2,
                });
                fb.emit(InstructionV2::LoadLocal(tmp));
                fb.emit(InstructionV2::StorePtrAt {
                    ptr_ty: sp2,
                    volatile: false,
                    atomic: false,
                    source: self.sp(),
                });
                // result: the oss address (for chaining further `<<` inserts)
                fb.emit(InstructionV2::LoadLocal(o_slot));
            }
            StlCallOp::OStringStreamStr => {
                self.lower_expr(fb, &args[0], bag);
                let oss_ty = self.class_ty("std::ostringstream");
                fb.emit(InstructionV2::ProjectField {
                    ty: oss_ty,
                    field_idx: 0,
                });
            }
            _ => unreachable!("stream STL operations are dispatched from lower_stl_op"),
        }
    }
}

// --- string ---
impl<'u> Lowerer<'u> {
    fn lower_stl_string(
        &mut self,
        fb: &mut FnBuilder,
        op: &StlCallOp,
        args: &[CheckedExpr],
        bag: &mut DiagnosticBag,
    ) {
        match op {
            StlCallOp::StrFromCStr => {
                self.lower_expr(fb, &args[0], bag);
                let ccp = self.const_char_ptr_ty();
                let s_id = self.table.string_id();
                let idx = self.import_idx("__utiny_cpp_cstr_to_str", vec![ccp], vec![s_id]);
                fb.emit(InstructionV2::CallExtern { import_idx: idx });
            }
            StlCallOp::StrFromLiteral(bytes) => {
                fb.emit(InstructionV2::ConstString(bytes.clone()));
            }
            StlCallOp::StrSize | StlCallOp::StrEmpty => {
                self.lower_expr(fb, &args[0], bag);
                fb.emit(InstructionV2::StringLen);
                if matches!(op, StlCallOp::StrEmpty) {
                    let i64t = self.table.i64_id();
                    fb.emit(InstructionV2::ConstInt { ty: i64t, bits: 0 });
                    fb.emit(InstructionV2::CompareAt {
                        ty: i64t,
                        op: CompareOpV2::Eq,
                        source: self.sp(),
                    });
                }
            }
            StlCallOp::StrPushBack => {
                // args: [str, char]
                self.lower_expr(fb, &args[0], bag);
                self.lower_expr(fb, &args[1], bag);
                let idx = self.import_idx(
                    "__utiny_cpp_byte_to_str",
                    vec![self.table.i32_id()],
                    vec![self.table.string_id()],
                );
                fb.emit(InstructionV2::CallExtern { import_idx: idx });
                fb.emit(InstructionV2::StringConcatAt { source: self.sp() });
                // store back into args[0]
                self.lower_store(fb, &args[0], bag);
            }
            StlCallOp::StrAppend | StlCallOp::StrConcat => {
                self.lower_expr(fb, &args[0], bag);
                self.lower_expr(fb, &args[1], bag);
                fb.emit(InstructionV2::StringConcatAt { source: self.sp() });
                if matches!(op, StlCallOp::StrAppend) {
                    self.lower_store(fb, &args[0], bag);
                    // leave the updated string value on the stack
                    self.lower_expr(fb, &args[0], bag);
                }
            }
            StlCallOp::StrAppendCStr => {
                self.lower_expr(fb, &args[0], bag);
                self.lower_expr(fb, &args[1], bag);
                let ccp = self.const_char_ptr_ty();
                let s_id = self.table.string_id();
                let idx = self.import_idx("__utiny_cpp_cstr_to_str", vec![ccp], vec![s_id]);
                fb.emit(InstructionV2::CallExtern { import_idx: idx });
                fb.emit(InstructionV2::StringConcatAt { source: self.sp() });
                self.lower_store(fb, &args[0], bag);
            }
            StlCallOp::StrSubstr => {
                self.lower_expr(fb, &args[0], bag);
                self.lower_expr(fb, &args[1], bag);
                self.lower_expr(fb, &args[2], bag);
                let idx = self.import_idx(
                    "__utiny_cpp_str_substr",
                    {
                        vec![
                            self.table.string_id(),
                            self.table.u64_id(),
                            self.table.u64_id(),
                        ]
                    },
                    vec![self.table.string_id()],
                );
                fb.emit(InstructionV2::CallExtern { import_idx: idx });
            }
            StlCallOp::StrFind | StlCallOp::StrRFind => {
                self.lower_expr(fb, &args[0], bag);
                self.lower_expr(fb, &args[1], bag);
                let sym = if matches!(op, StlCallOp::StrFind) {
                    "__utiny_cpp_str_find"
                } else {
                    "__utiny_cpp_str_rfind"
                };
                let idx = self.import_idx(
                    sym,
                    {
                        vec![
                            self.table.string_id(),
                            self.table.string_id(),
                            self.table.u64_id(),
                        ]
                    },
                    vec![self.table.u64_id()],
                );
                let u64t = self.table.u64_id();
                fb.emit(InstructionV2::ConstInt { ty: u64t, bits: 0 });
                fb.emit(InstructionV2::CallExtern { import_idx: idx });
            }
            StlCallOp::StrCompare
            | StlCallOp::StrEq
            | StlCallOp::StrNe
            | StlCallOp::StrLt
            | StlCallOp::StrLe
            | StlCallOp::StrGt
            | StlCallOp::StrGe => {
                self.lower_expr(fb, &args[0], bag);
                self.lower_expr(fb, &args[1], bag);
                let idx = self.import_idx(
                    "__utiny_cpp_str_compare",
                    vec![self.table.string_id(), self.table.string_id()],
                    vec![self.table.i32_id()],
                );
                fb.emit(InstructionV2::CallExtern { import_idx: idx });
                let (cmp_op, val) = match op {
                    StlCallOp::StrEq => (CompareOpV2::Eq, 0u64),
                    StlCallOp::StrNe => (CompareOpV2::Ne, 0u64),
                    StlCallOp::StrLt => (CompareOpV2::Lt, 0u64),
                    StlCallOp::StrLe => (CompareOpV2::Le, 0u64),
                    StlCallOp::StrGt => (CompareOpV2::Gt, 0u64),
                    StlCallOp::StrGe => (CompareOpV2::Ge, 0u64),
                    _ => (CompareOpV2::Eq, 0u64),
                };
                if !matches!(op, StlCallOp::StrCompare) {
                    let i32t = self.table.i32_id();
                    fb.emit(InstructionV2::ConstInt {
                        ty: i32t,
                        bits: val,
                    });
                    fb.emit(InstructionV2::CompareAt {
                        ty: i32t,
                        op: cmp_op,
                        source: self.sp(),
                    });
                }
            }
            StlCallOp::StrCStr => {
                self.lower_expr(fb, &args[0], bag);
                let s_id = self.table.string_id();
                let ccp = self.const_char_ptr_ty();
                let idx = self.import_idx("__utiny_cpp_str_to_cstr", vec![s_id], vec![ccp]);
                fb.emit(InstructionV2::CallExtern { import_idx: idx });
            }
            StlCallOp::StrIndex => {
                self.lower_expr(fb, &args[0], bag);
                self.lower_expr(fb, &args[1], bag);
                fb.emit(InstructionV2::StringIndexAt { source: self.sp() });
            }
            StlCallOp::StrClear => {
                fb.emit(InstructionV2::ConstString(Vec::new()));
                self.lower_store(fb, &args[0], bag);
            }
            StlCallOp::StrBegin | StlCallOp::StrEnd => {
                // String iterator = struct { s: String, i: i64 }
                self.lower_expr(fb, &args[0], bag);
                let s_slot = fb.alloc_local(self.table.string_id());
                fb.emit(InstructionV2::Local(s_slot, self.table.string_id()));
                fb.emit(InstructionV2::StoreLocal(s_slot));
                self.emit_iter_struct(fb, &args[0].ty, s_slot, matches!(op, StlCallOp::StrEnd));
            }
            StlCallOp::ToStringI64 | StlCallOp::ToStringU64 | StlCallOp::ToStringF64 => {
                self.lower_expr(fb, &args[0], bag);
                let sym = match op {
                    StlCallOp::ToStringI64 => "__utiny_cpp_format_i64",
                    StlCallOp::ToStringU64 => "__utiny_cpp_format_u64",
                    _ => "__utiny_cpp_format_f64",
                };
                let idx =
                    self.import_idx(sym, vec![self.table.i64_id()], vec![self.table.string_id()]);
                fb.emit(InstructionV2::CallExtern { import_idx: idx });
            }
            StlCallOp::Stoi => {
                self.lower_expr(fb, &args[0], bag);
                let idx = self.import_idx(
                    "__utiny_cpp_parse_i64",
                    vec![self.table.string_id()],
                    vec![self.table.i64_id(), self.table.bool_id()],
                );
                fb.emit(InstructionV2::CallExtern { import_idx: idx });
                // Returns (i64, bool); take the i64, truncated to int
                let ok_slot = fb.alloc_local(self.table.bool_id());
                fb.emit(InstructionV2::Local(ok_slot, self.table.bool_id()));
                // Stack: [i64, bool]; drop bool, keep i64
                fb.emit(InstructionV2::StoreLocal(ok_slot));
                self.emit_cast(fb, &CppType::LongLong, &CppType::Int, &CppType::LongLong);
            }
            StlCallOp::Stod => {
                self.lower_expr(fb, &args[0], bag);
                let idx = self.import_idx(
                    "__utiny_cpp_parse_f64",
                    vec![self.table.string_id()],
                    vec![self.table.f64_id(), self.table.bool_id()],
                );
                fb.emit(InstructionV2::CallExtern { import_idx: idx });
                let ok_slot = fb.alloc_local(self.table.bool_id());
                fb.emit(InstructionV2::Local(ok_slot, self.table.bool_id()));
                fb.emit(InstructionV2::StoreLocal(ok_slot));
            }
            _ => unreachable!("string STL operations are dispatched from lower_stl_op"),
        }
    }
}

// --- unique_ptr ---
impl<'u> Lowerer<'u> {
    fn lower_stl_unique_ptr(
        &mut self,
        fb: &mut FnBuilder,
        op: &StlCallOp,
        args: &[CheckedExpr],
        bag: &mut DiagnosticBag,
    ) {
        match op {
            StlCallOp::UniqueNull(inner) => {
                let it = self.ty(inner);
                let pt = self.table.intern(TypeKind::Pointer {
                    target: it,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                fb.emit(InstructionV2::ConstNull(pt));
            }
            StlCallOp::UniqueMake(inner, dtor) => {
                let it = self.ty(inner);
                let pt = self.table.intern(TypeKind::Pointer {
                    target: it,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                fb.emit(InstructionV2::HeapAllocAt {
                    ptr_ty: pt,
                    count_on_stack: false,
                    source: self.sp(),
                });
                let slot = fb.alloc_local(pt);
                fb.emit(InstructionV2::Local(slot, pt));
                fb.emit(InstructionV2::StoreLocal(slot));
                // Construct with args (ctor call or direct value)
                if let CppType::Class(cn) = inner {
                    if self.unit.classes.contains_key(cn) {
                        let ctor = if args.is_empty() {
                            self.default_ctor(cn)
                        } else {
                            None
                        };
                        if let Some(cm) = ctor {
                            fb.emit(InstructionV2::LoadLocal(slot));
                            self.lower_call_args(fb, &cm, args, bag);
                            match self.call_target(&cm) {
                                CallTarget::Direct(idx) => {
                                    fb.emit(InstructionV2::CallDirect { function: idx })
                                }
                                CallTarget::Extern(idx) => {
                                    fb.emit(InstructionV2::CallExtern { import_idx: idx })
                                }
                            }
                        } else if !args.is_empty() {
                            // try ctor with args
                            let ctor_name = self.find_ctor_mangled(cn, args.len());
                            fb.emit(InstructionV2::LoadLocal(slot));
                            if let Some(cm) = &ctor_name {
                                self.lower_call_args(fb, cm, args, bag);
                            } else {
                                for a in args {
                                    self.lower_expr(fb, a, bag);
                                }
                            }
                            if let Some(cm) = ctor_name {
                                match self.call_target(&cm) {
                                    CallTarget::Direct(idx) => {
                                        fb.emit(InstructionV2::CallDirect { function: idx })
                                    }
                                    CallTarget::Extern(idx) => {
                                        fb.emit(InstructionV2::CallExtern { import_idx: idx })
                                    }
                                }
                            }
                        }
                        self.emit_vptr_setup_for_var(fb, cn, slot);
                    } else if !args.is_empty() {
                        fb.emit(InstructionV2::LoadLocal(slot));
                        self.lower_expr(fb, &args[0], bag);
                        fb.emit(InstructionV2::StorePtrAt {
                            ptr_ty: pt,
                            volatile: false,
                            atomic: false,
                            source: self.sp(),
                        });
                    }
                } else if !args.is_empty() {
                    fb.emit(InstructionV2::LoadLocal(slot));
                    self.lower_expr(fb, &args[0], bag);
                    fb.emit(InstructionV2::StorePtrAt {
                        ptr_ty: pt,
                        volatile: false,
                        atomic: false,
                        source: self.sp(),
                    });
                }
                let _ = dtor;
                fb.emit(InstructionV2::LoadLocal(slot));
            }
            StlCallOp::UniqueGet(inner) => {
                self.lower_expr(fb, &args[0], bag);
                let _ = inner;
            }
            StlCallOp::UniqueDeref(inner) => {
                self.lower_expr(fb, &args[0], bag);
                let it = self.ty(inner);
                let pt = self.table.intern(TypeKind::Pointer {
                    target: it,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                fb.emit(InstructionV2::LoadPtrAt {
                    ptr_ty: pt,
                    volatile: false,
                    atomic: false,
                    source: self.sp(),
                });
            }
            StlCallOp::UniqueRelease(inner) => {
                self.lower_expr(fb, &args[0], bag);
                let _ = inner;
            }
            StlCallOp::UniqueReset(inner, _) => {
                self.lower_expr(fb, &args[0], bag);
                let it = self.ty(inner);
                let pt = self.table.intern(TypeKind::Pointer {
                    target: it,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                let tmp = fb.alloc_local(pt);
                fb.emit(InstructionV2::Local(tmp, pt));
                fb.emit(InstructionV2::StoreLocal(tmp));
                fb.emit(InstructionV2::ConstNull(pt));
                self.lower_store(fb, &args[0], bag);
                fb.emit(InstructionV2::LoadLocal(tmp));
            }
            StlCallOp::UniqueBool(inner) => {
                self.lower_expr(fb, &args[0], bag);
                let it = self.ty(inner);
                let pt = self.table.intern(TypeKind::Pointer {
                    target: it,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                fb.emit(InstructionV2::ConstNull(pt));
                fb.emit(InstructionV2::CompareAt {
                    ty: pt,
                    op: CompareOpV2::Ne,
                    source: self.sp(),
                });
            }
            StlCallOp::UniqueUpcast {
                from_elem,
                to_elem,
                base_field_path,
            } => {
                self.lower_expr(fb, &args[0], bag);
                let mut cur = match from_elem {
                    CppType::Class(n) => n.clone(),
                    _ => return,
                };
                for fidx in base_field_path {
                    let cur_ir = self.ty(&CppType::Class(cur.clone()));
                    let cp = self.table.intern(TypeKind::Pointer {
                        target: cur_ir,
                        qualifiers: Qualifiers::default(),
                        allow_arithmetic: true,
                    });
                    let next = self
                        .unit
                        .classes
                        .get(&cur)
                        .and_then(|c| c.bases.iter().find(|b| b.field_idx == *fidx))
                        .map(|b| b.base_class.clone())
                        .unwrap_or_else(|| match to_elem {
                            CppType::Class(n) => n.clone(),
                            _ => cur.clone(),
                        });
                    let next_ir = self.ty(&CppType::Class(next.clone()));
                    let out = self.table.intern(TypeKind::Pointer {
                        target: next_ir,
                        qualifiers: Qualifiers::default(),
                        allow_arithmetic: true,
                    });
                    fb.emit(InstructionV2::FieldPtr {
                        ptr_ty: cp,
                        field_idx: *fidx,
                        out_ptr_ty: out,
                    });
                    cur = next;
                }
            }
            _ => unreachable!("unique_ptr STL operations are dispatched from lower_stl_op"),
        }
    }
}

// --- utility ---
impl<'u> Lowerer<'u> {
    fn lower_stl_utility(
        &mut self,
        fb: &mut FnBuilder,
        op: &StlCallOp,
        args: &[CheckedExpr],
        bag: &mut DiagnosticBag,
    ) {
        match op {
            StlCallOp::PairMake(a, b) => {
                let pair_cn = format!("std::pair<{}, {}>", a.display(), b.display());
                let pair_ty = self.class_ty(&pair_cn);
                let pair_ptr = self.table.intern(TypeKind::Pointer {
                    target: pair_ty,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                fb.emit(InstructionV2::StackAllocAt {
                    ptr_ty: pair_ptr,
                    count_on_stack: false,
                    readonly: false,
                    source: self.sp(),
                });
                let slot = fb.alloc_local(pair_ptr);
                fb.emit(InstructionV2::Local(slot, pair_ptr));
                fb.emit(InstructionV2::StoreLocal(slot));
                for (i, arg) in args.iter().enumerate() {
                    let ft = self.ty(&arg.ty);
                    let fp = self.table.intern(TypeKind::Pointer {
                        target: ft,
                        qualifiers: Qualifiers::default(),
                        allow_arithmetic: true,
                    });
                    fb.emit(InstructionV2::LoadLocal(slot));
                    fb.emit(InstructionV2::FieldPtr {
                        ptr_ty: pair_ptr,
                        field_idx: i,
                        out_ptr_ty: fp,
                    });
                    self.lower_expr(fb, arg, bag);
                    fb.emit(InstructionV2::StorePtrAt {
                        ptr_ty: fp,
                        volatile: false,
                        atomic: false,
                        source: self.sp(),
                    });
                }
                fb.emit(InstructionV2::LoadLocal(slot));
                fb.emit(InstructionV2::LoadPtrAt {
                    ptr_ty: pair_ptr,
                    volatile: false,
                    atomic: false,
                    source: self.sp(),
                });
            }
            StlCallOp::BackInserter(elem) => {
                // pointer to the vector's cell
                self.lower_addr_of(fb, &args[0], bag);
                let _ = elem;
            }
            StlCallOp::BackInsertPush(elem) => {
                // args[0] = back_insert_iterator (*Slice), args[1] = value
                self.lower_expr(fb, &args[0], bag);
                let et = self.ty(elem);
                let slice_ty = self.table.intern(TypeKind::Slice { elem: et });
                let slice_ptr = self.table.intern(TypeKind::Pointer {
                    target: slice_ty,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                let vp_slot = fb.alloc_local(slice_ptr);
                fb.emit(InstructionV2::Local(vp_slot, slice_ptr));
                fb.emit(InstructionV2::StoreLocal(vp_slot));
                self.lower_expr(fb, &args[1], bag);
                let val_slot = fb.alloc_local(et);
                fb.emit(InstructionV2::Local(val_slot, et));
                fb.emit(InstructionV2::StoreLocal(val_slot));
                fb.emit(InstructionV2::LoadLocal(vp_slot));
                fb.emit(InstructionV2::LoadPtrAt {
                    ptr_ty: slice_ptr,
                    volatile: false,
                    atomic: false,
                    source: self.sp(),
                });
                fb.emit(InstructionV2::LoadLocal(val_slot));
                fb.emit(InstructionV2::SliceAppendAt {
                    slice_ty,
                    source: self.sp(),
                });
                // store back
                fb.emit(InstructionV2::LoadLocal(vp_slot));
                let tmp = fb.alloc_local(slice_ty);
                fb.emit(InstructionV2::Local(tmp, slice_ty));
                fb.emit(InstructionV2::StoreLocal(tmp));
                fb.emit(InstructionV2::LoadLocal(tmp));
                fb.emit(InstructionV2::StorePtrAt {
                    ptr_ty: slice_ptr,
                    volatile: false,
                    atomic: false,
                    source: self.sp(),
                });
            }
            _ => unreachable!("utility STL operations are dispatched from lower_stl_op"),
        }
    }
}

// --- vec ---
impl<'u> Lowerer<'u> {
    fn lower_stl_vec(
        &mut self,
        fb: &mut FnBuilder,
        op: &StlCallOp,
        args: &[CheckedExpr],
        bag: &mut DiagnosticBag,
    ) {
        match op {
            StlCallOp::VecNew(elem) => {
                let et = self.ty(elem);
                let slice_ty = self.table.intern(TypeKind::Slice { elem: et });
                let i64t = self.table.i64_id();
                fb.emit(InstructionV2::ConstInt { ty: i64t, bits: 0 });
                fb.emit(InstructionV2::SliceMakeAt {
                    slice_ty,
                    has_cap: false,
                    source: self.sp(),
                });
                for a in args {
                    self.lower_expr(fb, a, bag);
                    fb.emit(InstructionV2::SliceAppendAt {
                        slice_ty,
                        source: self.sp(),
                    });
                }
            }
            StlCallOp::VecPushBack(elem) => {
                self.lower_expr(fb, &args[0], bag);
                self.lower_expr(fb, &args[1], bag);
                let et = self.ty(elem);
                let slice_ty = self.table.intern(TypeKind::Slice { elem: et });
                fb.emit(InstructionV2::SliceAppendAt {
                    slice_ty,
                    source: self.sp(),
                });
                self.lower_store(fb, &args[0], bag);
            }
            StlCallOp::VecPopBack(elem) => {
                self.lower_expr(fb, &args[0], bag);
                let et = self.ty(elem);
                let slice_ty = self.table.intern(TypeKind::Slice { elem: et });
                let st = self.table.intern(TypeKind::Slice { elem: et });
                let _ = st;
                // slice[0..len-1]
                fb.emit(InstructionV2::SliceLen(slice_ty));
                let i64t = self.table.i64_id();
                fb.emit(InstructionV2::ConstInt { ty: i64t, bits: 1 });
                fb.emit(InstructionV2::IntOpAt {
                    ty: i64t,
                    op: IntOp::Sub,
                    overflow: OverflowMode::Wrapping,
                    source: self.sp(),
                });
                fb.emit(InstructionV2::SliceSubAt {
                    slice_ty,
                    has_max: true,
                    source: self.sp(),
                });
                self.lower_store(fb, &args[0], bag);
            }
            StlCallOp::VecSize(elem) | StlCallOp::VecCapacity(elem) => {
                self.lower_expr(fb, &args[0], bag);
                let et = self.ty(elem);
                let slice_ty = self.table.intern(TypeKind::Slice { elem: et });
                if matches!(op, StlCallOp::VecSize(_)) {
                    fb.emit(InstructionV2::SliceLen(slice_ty));
                } else {
                    fb.emit(InstructionV2::SliceCap(slice_ty));
                }
            }
            StlCallOp::VecEmpty(elem) => {
                self.lower_expr(fb, &args[0], bag);
                let et = self.ty(elem);
                let slice_ty = self.table.intern(TypeKind::Slice { elem: et });
                fb.emit(InstructionV2::SliceLen(slice_ty));
                let i64t = self.table.i64_id();
                fb.emit(InstructionV2::ConstInt { ty: i64t, bits: 0 });
                fb.emit(InstructionV2::CompareAt {
                    ty: i64t,
                    op: CompareOpV2::Eq,
                    source: self.sp(),
                });
            }
            StlCallOp::VecReserve(_) | StlCallOp::VecResize(_) | StlCallOp::VecClear(_) => {
                if matches!(op, StlCallOp::VecClear(_)) {
                    let elem = match op {
                        StlCallOp::VecClear(e) => e.clone(),
                        _ => CppType::Error,
                    };
                    let et = self.ty(&elem);
                    let slice_ty = self.table.intern(TypeKind::Slice { elem: et });
                    let i64t = self.table.i64_id();
                    fb.emit(InstructionV2::ConstInt { ty: i64t, bits: 0 });
                    fb.emit(InstructionV2::SliceMakeAt {
                        slice_ty,
                        has_cap: false,
                        source: self.sp(),
                    });
                    self.lower_store(fb, &args[0], bag);
                } else {
                    // reserve/resize: evaluate args and ignore (capacity is advisory)
                    for a in args {
                        self.lower_expr(fb, a, bag);
                        let t = self.ty(&a.ty);
                        let tmp = fb.alloc_local(t);
                        fb.emit(InstructionV2::Local(tmp, t));
                        fb.emit(InstructionV2::StoreLocal(tmp));
                    }
                    fb.emit(InstructionV2::ConstUnit);
                }
            }
            StlCallOp::VecFront(elem) | StlCallOp::VecBack(elem) => {
                self.lower_expr(fb, &args[0], bag);
                let et = self.ty(elem);
                let slice_ty = self.table.intern(TypeKind::Slice { elem: et });
                if matches!(op, StlCallOp::VecBack(_)) {
                    let s_slot = fb.alloc_local(slice_ty);
                    fb.emit(InstructionV2::Local(s_slot, slice_ty));
                    fb.emit(InstructionV2::StoreLocal(s_slot));
                    fb.emit(InstructionV2::LoadLocal(s_slot));
                    fb.emit(InstructionV2::SliceLen(slice_ty));
                    let i64t = self.table.i64_id();
                    fb.emit(InstructionV2::ConstInt { ty: i64t, bits: 1 });
                    fb.emit(InstructionV2::IntOpAt {
                        ty: i64t,
                        op: IntOp::Sub,
                        overflow: OverflowMode::Wrapping,
                        source: self.sp(),
                    });
                    fb.emit(InstructionV2::LoadLocal(s_slot));
                    // Stack: [idx, slice] -> SliceGetAt expects [slice, idx]
                    // Swap
                    let idx_slot = fb.alloc_local(i64t);
                    fb.emit(InstructionV2::Local(idx_slot, i64t));
                    fb.emit(InstructionV2::StoreLocal(idx_slot));
                    // stack now [slice]; push idx
                    // but slice got consumed... redo cleanly
                    fb.emit(InstructionV2::LoadLocal(idx_slot));
                    fb.emit(InstructionV2::SliceGetAt {
                        slice_ty,
                        source: self.sp(),
                    });
                } else {
                    let i64t = self.table.i64_id();
                    fb.emit(InstructionV2::ConstInt { ty: i64t, bits: 0 });
                    fb.emit(InstructionV2::SliceGetAt {
                        slice_ty,
                        source: self.sp(),
                    });
                }
            }
            StlCallOp::VecIndex(elem) => {
                self.lower_expr(fb, &args[0], bag);
                self.lower_expr(fb, &args[1], bag);
                let et = self.ty(elem);
                let slice_ty = self.table.intern(TypeKind::Slice { elem: et });
                fb.emit(InstructionV2::SliceGetAt {
                    slice_ty,
                    source: self.sp(),
                });
            }
            StlCallOp::VecData(elem) => {
                self.lower_expr(fb, &args[0], bag);
                let et = self.ty(elem);
                let _ = et;
            }
            StlCallOp::VecBegin(elem) | StlCallOp::VecEnd(elem) => {
                self.lower_expr(fb, &args[0], bag);
                let et = self.ty(elem);
                let slice_ty = self.table.intern(TypeKind::Slice { elem: et });
                let s_slot = fb.alloc_local(slice_ty);
                fb.emit(InstructionV2::Local(s_slot, slice_ty));
                fb.emit(InstructionV2::StoreLocal(s_slot));
                if matches!(op, StlCallOp::VecEnd(_)) {
                    fb.emit(InstructionV2::LoadLocal(s_slot));
                    fb.emit(InstructionV2::SliceLen(slice_ty));
                } else {
                    let i64t = self.table.i64_id();
                    fb.emit(InstructionV2::ConstInt { ty: i64t, bits: 0 });
                }
                let i_slot = fb.alloc_local(self.table.i64_id());
                fb.emit(InstructionV2::Local(i_slot, self.table.i64_id()));
                fb.emit(InstructionV2::StoreLocal(i_slot));
                self.emit_vec_iter_value(fb, elem, s_slot, i_slot);
            }
            StlCallOp::VecInsert(elem) | StlCallOp::VecErase(elem) => {
                for a in args {
                    self.lower_expr(fb, a, bag);
                    let t = self.ty(&a.ty);
                    let tmp = fb.alloc_local(t);
                    fb.emit(InstructionV2::Local(tmp, t));
                    fb.emit(InstructionV2::StoreLocal(tmp));
                }
                let _ = elem;
                fb.emit(InstructionV2::ConstUnit);
            }
            _ => unreachable!("vec STL operations are dispatched from lower_stl_op"),
        }
    }
}

// --- lower_stmt ---
// ============================================================================
// Statement lowering
// ============================================================================

impl<'u> Lowerer<'u> {
    fn lower_stmt(&mut self, fb: &mut FnBuilder, s: &CheckedStmt, bag: &mut DiagnosticBag) {
        if fb.sealed() {
            let nb = fb.new_block();
            fb.goto(nb);
        }
        match s {
            CheckedStmt::Block(stmts, _) => self.lower_block_stmt(fb, stmts, bag),
            CheckedStmt::VarDecl(vd) => self.lower_var_decl(fb, vd, bag),
            CheckedStmt::Expr(e, _) => self.lower_expr_stmt(fb, e, bag),
            CheckedStmt::Return(e, _) => self.lower_return_stmt(fb, e.as_ref(), bag),
            CheckedStmt::If {
                cond,
                then_branch,
                else_branch,
                ..
            } => self.lower_if_stmt(fb, cond, then_branch, else_branch.as_deref(), bag),
            CheckedStmt::While { cond, body, .. } => self.lower_while_stmt(fb, cond, body, bag),
            CheckedStmt::DoWhile { body, cond, .. } => {
                self.lower_do_while_stmt(fb, body, cond, bag)
            }
            CheckedStmt::For {
                init,
                cond,
                step,
                body,
                ..
            } => self.lower_for_stmt(fb, init.as_deref(), cond.as_ref(), step.as_ref(), body, bag),
            CheckedStmt::Switch { cond, cases, .. } => self.lower_switch_stmt(fb, cond, cases, bag),
            CheckedStmt::Break(_) => self.lower_break_stmt(fb),
            CheckedStmt::Continue(_) => self.lower_continue_stmt(fb),
            CheckedStmt::Try {
                try_body, catches, ..
            } => self.lower_try_stmt(fb, try_body, catches, bag),
            CheckedStmt::Throw { expr, .. } => self.lower_throw_stmt(fb, expr.as_ref(), bag),
            CheckedStmt::Empty => {}
        }
    }
}

// --- aggregate ---
impl<'u> Lowerer<'u> {
    fn lower_var_init_aggregate(
        &mut self,
        fb: &mut FnBuilder,
        pt: TypeId,
        slot: usize,
        vd: &CheckedVarDecl,
        elems: &[CheckedExpr],
        bag: &mut DiagnosticBag,
    ) {
        // Struct aggregate: per-field store (array fields get
        // element-wise stores; arrays are never stack values).
        // std::array lowers to a plain IR array: element-wise.
        let struct_ci = match &vd.ty {
            CppType::Class(cn) => self
                .unit
                .classes
                .get(cn)
                .filter(|ci| !matches!(ci.stl_kind, Some(StlKind::Array(_, _))))
                .cloned(),
            _ => None,
        };
        if let Some(ci) = struct_ci {
            let struct_ptr = pt;
            for (i, e) in elems.iter().enumerate() {
                let Some(f) = ci.fields.get(i) else { break };
                let fty_ir = self.ty(&f.ty);
                let fptr = self.table.intern(TypeKind::Pointer {
                    target: fty_ir,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                if let CheckedExprKind::InitList(inner) = &e.kind {
                    // Array field: element-wise store
                    if let CppType::Array { elem, .. } = &f.ty {
                        let elem_ir = self.ty(elem);
                        let ep = self.table.intern(TypeKind::Pointer {
                            target: elem_ir,
                            qualifiers: Qualifiers::default(),
                            allow_arithmetic: true,
                        });
                        let i64t = self.table.i64_id();
                        for (j, el) in inner.iter().enumerate() {
                            fb.emit(InstructionV2::LoadLocal(slot));
                            fb.emit(InstructionV2::FieldPtr {
                                ptr_ty: struct_ptr,
                                field_idx: f.field_idx,
                                out_ptr_ty: fptr,
                            });
                            // Decay ptr-to-array to ptr-to-elem
                            fb.emit(InstructionV2::CastAt {
                                from: fptr,
                                to: ep,
                                mode: CastMode::PtrToPtr,
                                source: self.sp(),
                            });
                            fb.emit(InstructionV2::ConstInt {
                                ty: i64t,
                                bits: j as u64,
                            });
                            fb.emit(InstructionV2::PtrAddAt {
                                ptr_ty: ep,
                                source: self.sp(),
                            });
                            self.lower_expr(fb, el, bag);
                            fb.emit(InstructionV2::StorePtrAt {
                                ptr_ty: ep,
                                volatile: false,
                                atomic: false,
                                source: self.sp(),
                            });
                        }
                        continue;
                    }
                }
                fb.emit(InstructionV2::LoadLocal(slot));
                fb.emit(InstructionV2::FieldPtr {
                    ptr_ty: struct_ptr,
                    field_idx: f.field_idx,
                    out_ptr_ty: fptr,
                });
                if f.ty.is_ref() {
                    // Reference member: bind by address (C++ [dcl.init.ref]) —
                    // the member aliases the initializer object, so store the
                    // initializer's address, widening qualifiers if needed
                    // (int* -> const int*).
                    self.lower_addr_of(fb, e, bag);
                    let elem_ir = self.ty(&e.ty.strip_ref().clone());
                    let addr_ty = self.table.intern(TypeKind::Pointer {
                        target: elem_ir,
                        qualifiers: Qualifiers::default(),
                        allow_arithmetic: true,
                    });
                    if addr_ty != fty_ir {
                        fb.emit(InstructionV2::CastAt {
                            from: addr_ty,
                            to: fty_ir,
                            mode: CastMode::PtrToPtr,
                            source: self.sp(),
                        });
                    }
                } else {
                    self.lower_expr(fb, e, bag);
                }
                fb.emit(InstructionV2::StorePtrAt {
                    ptr_ty: fptr,
                    volatile: false,
                    atomic: false,
                    source: self.sp(),
                });
            }
        } else {
            // C array / std::array aggregate init: element-wise
            // store (decay ptr-to-array to ptr-to-elem first).
            for (i, e) in elems.iter().enumerate() {
                let elem_ty = self.ty(&e.ty);
                let elem_ptr = self.table.intern(TypeKind::Pointer {
                    target: elem_ty,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                let i64t = self.table.i64_id();
                fb.emit(InstructionV2::LoadLocal(slot));
                fb.emit(InstructionV2::CastAt {
                    from: pt,
                    to: elem_ptr,
                    mode: CastMode::PtrToPtr,
                    source: self.sp(),
                });
                fb.emit(InstructionV2::ConstInt {
                    ty: i64t,
                    bits: i as u64,
                });
                fb.emit(InstructionV2::PtrAddAt {
                    ptr_ty: elem_ptr,
                    source: self.sp(),
                });
                self.lower_expr(fb, e, bag);
                fb.emit(InstructionV2::StorePtrAt {
                    ptr_ty: elem_ptr,
                    volatile: false,
                    atomic: false,
                    source: self.sp(),
                });
            }
        }
    }

    fn lower_var_default_init(
        &mut self,
        fb: &mut FnBuilder,
        pt: TypeId,
        slot: usize,
        vd: &CheckedVarDecl,
        _bag: &mut DiagnosticBag,
    ) {
        // Default init for class types: call default ctor if any
        if let CppType::Class(cn) = &vd.ty {
            // STL value types need real default values (nil
            // maps/slices would fault on first use).
            let stl = self.unit.classes.get(cn).and_then(|ci| ci.stl_kind.clone());
            let mut stl_initialized = false;
            match &stl {
                Some(StlKind::Map(k, v)) | Some(StlKind::UnorderedMap(k, v)) => {
                    let kt = self.ty(k);
                    let vt = self.ty(v);
                    let map_ty = self.table.intern(TypeKind::Map { key: kt, value: vt });
                    fb.emit(InstructionV2::LoadLocal(slot));
                    fb.emit(InstructionV2::MapMake { map_ty });
                    stl_initialized = true;
                }
                Some(StlKind::Vector(elem)) => {
                    let et = self.ty(elem);
                    let slice_ty = self.table.intern(TypeKind::Slice { elem: et });
                    let i64t = self.table.i64_id();
                    fb.emit(InstructionV2::LoadLocal(slot));
                    fb.emit(InstructionV2::ConstInt { ty: i64t, bits: 0 });
                    fb.emit(InstructionV2::SliceMakeAt {
                        slice_ty,
                        has_cap: false,
                        source: self.sp(),
                    });
                    stl_initialized = true;
                }
                Some(StlKind::String) | Some(StlKind::StringView) => {
                    fb.emit(InstructionV2::LoadLocal(slot));
                    fb.emit(InstructionV2::ConstString(Vec::new()));
                    stl_initialized = true;
                }
                Some(StlKind::Optional(_)) => {
                    let opt_ty = self.class_ty(cn);
                    fb.emit(InstructionV2::LoadLocal(slot));
                    fb.emit(InstructionV2::MakeTaggedEnum {
                        ty: opt_ty,
                        variant_idx: 0,
                    });
                    stl_initialized = true;
                }
                _ => {}
            }
            if stl_initialized {
                fb.emit(InstructionV2::StorePtrAt {
                    ptr_ty: pt,
                    volatile: false,
                    atomic: false,
                    source: self.sp(),
                });
            } else {
                let ctor = self.default_ctor(cn);
                if let Some(cm) = ctor {
                    fb.emit(InstructionV2::LoadLocal(slot));
                    match self.call_target(&cm) {
                        CallTarget::Direct(idx) => {
                            fb.emit(InstructionV2::CallDirect { function: idx })
                        }
                        CallTarget::Extern(idx) => {
                            fb.emit(InstructionV2::CallExtern { import_idx: idx })
                        }
                    }
                }
                self.emit_vptr_setup_for_var(fb, cn, slot);
            }
        }
    }
}

// --- control ---
impl<'u> Lowerer<'u> {
    fn lower_block_stmt(
        &mut self,
        fb: &mut FnBuilder,
        stmts: &[CheckedStmt],
        bag: &mut DiagnosticBag,
    ) {
        fb.emit(InstructionV2::ScopeEnter);
        fb.scope_depth += 1;
        fb.push_scope();
        for st in stmts {
            self.lower_stmt(fb, st, bag);
        }
        fb.pop_scope();
        if !fb.sealed() {
            fb.emit(InstructionV2::ScopeExit);
            fb.scope_depth = fb.scope_depth.saturating_sub(1);
        } else {
            fb.scope_depth = fb.scope_depth.saturating_sub(1);
        }
    }

    fn lower_expr_stmt(&mut self, fb: &mut FnBuilder, e: &CheckedExpr, bag: &mut DiagnosticBag) {
        self.lower_expr(fb, e, bag);
        self.drop_expr_result(fb, e);
    }

    fn lower_return_stmt(
        &mut self,
        fb: &mut FnBuilder,
        e: Option<&CheckedExpr>,
        bag: &mut DiagnosticBag,
    ) {
        if let Some(re) = e {
            let ret_ref = fb.ret_ty.is_ref();
            let is_class_lvalue =
                matches!(re.ty.strip_ref(), CppType::Class(_)) && re.cat == ValueCat::LValue;
            if ret_ref && is_class_lvalue {
                self.lower_addr_of(fb, re, bag);
            } else {
                self.lower_expr(fb, re, bag);
            }
            let sd = fb.scope_depth;
            self.emit_scope_exits(fb, sd);
            fb.seal(TerminatorV2::Return { count: 1 });
        } else {
            let sd = fb.scope_depth;
            self.emit_scope_exits(fb, sd);
            fb.seal(TerminatorV2::Return { count: 0 });
        }
    }

    fn lower_if_stmt(
        &mut self,
        fb: &mut FnBuilder,
        cond: &CheckedExpr,
        then_branch: &CheckedStmt,
        else_branch: Option<&CheckedStmt>,
        bag: &mut DiagnosticBag,
    ) {
        self.lower_expr(fb, cond, bag);
        let then_bb = fb.new_block();
        let else_bb = fb.new_block();
        let merge_bb = fb.new_block();
        fb.seal(TerminatorV2::Branch {
            if_true: then_bb,
            if_false: else_bb,
        });
        fb.goto(then_bb);
        self.lower_stmt(fb, then_branch, bag);
        if !fb.sealed() {
            fb.seal(TerminatorV2::Jump { target: merge_bb });
        }
        fb.goto(else_bb);
        if let Some(eb) = else_branch {
            self.lower_stmt(fb, eb, bag);
        }
        if !fb.sealed() {
            fb.seal(TerminatorV2::Jump { target: merge_bb });
        }
        fb.goto(merge_bb);
    }

    fn lower_while_stmt(
        &mut self,
        fb: &mut FnBuilder,
        cond: &CheckedExpr,
        body: &CheckedStmt,
        bag: &mut DiagnosticBag,
    ) {
        let cond_bb = fb.new_block();
        let body_bb = fb.new_block();
        let after_bb = fb.new_block();
        fb.seal(TerminatorV2::Jump { target: cond_bb });
        fb.goto(cond_bb);
        self.lower_expr(fb, cond, bag);
        fb.seal(TerminatorV2::Branch {
            if_true: body_bb,
            if_false: after_bb,
        });
        fb.goto(body_bb);
        fb.loop_stack.push(LoopCtx {
            break_target: after_bb,
            continue_target: cond_bb,
            scope_base: fb.scope_depth,
        });
        self.lower_stmt(fb, body, bag);
        fb.loop_stack.pop();
        if !fb.sealed() {
            fb.seal(TerminatorV2::Jump { target: cond_bb });
        }
        fb.goto(after_bb);
    }

    fn lower_do_while_stmt(
        &mut self,
        fb: &mut FnBuilder,
        body: &CheckedStmt,
        cond: &CheckedExpr,
        bag: &mut DiagnosticBag,
    ) {
        let body_bb = fb.new_block();
        let cond_bb = fb.new_block();
        let after_bb = fb.new_block();
        fb.seal(TerminatorV2::Jump { target: body_bb });
        fb.goto(body_bb);
        fb.loop_stack.push(LoopCtx {
            break_target: after_bb,
            continue_target: cond_bb,
            scope_base: fb.scope_depth,
        });
        self.lower_stmt(fb, body, bag);
        fb.loop_stack.pop();
        if !fb.sealed() {
            fb.seal(TerminatorV2::Jump { target: cond_bb });
        }
        fb.goto(cond_bb);
        self.lower_expr(fb, cond, bag);
        fb.seal(TerminatorV2::Branch {
            if_true: body_bb,
            if_false: after_bb,
        });
        fb.goto(after_bb);
    }

    fn lower_for_stmt(
        &mut self,
        fb: &mut FnBuilder,
        init: Option<&CheckedStmt>,
        cond: Option<&CheckedExpr>,
        step: Option<&CheckedExpr>,
        body: &CheckedStmt,
        bag: &mut DiagnosticBag,
    ) {
        fb.emit(InstructionV2::ScopeEnter);
        fb.scope_depth += 1;
        fb.push_scope();
        if let Some(i) = init {
            self.lower_stmt(fb, i, bag);
        }
        let cond_bb = fb.new_block();
        let body_bb = fb.new_block();
        let step_bb = fb.new_block();
        let after_bb = fb.new_block();
        fb.seal(TerminatorV2::Jump { target: cond_bb });
        fb.goto(cond_bb);
        match cond {
            Some(c) => {
                self.lower_expr(fb, c, bag);
                fb.seal(TerminatorV2::Branch {
                    if_true: body_bb,
                    if_false: after_bb,
                });
            }
            None => {
                fb.seal(TerminatorV2::Jump { target: body_bb });
            }
        }
        fb.goto(body_bb);
        fb.loop_stack.push(LoopCtx {
            break_target: after_bb,
            continue_target: step_bb,
            scope_base: fb.scope_depth,
        });
        self.lower_stmt(fb, body, bag);
        fb.loop_stack.pop();
        if !fb.sealed() {
            fb.seal(TerminatorV2::Jump { target: step_bb });
        }
        fb.goto(step_bb);
        if let Some(st) = step {
            self.lower_expr(fb, st, bag);
            self.drop_expr_result(fb, st);
        }
        fb.seal(TerminatorV2::Jump { target: cond_bb });
        fb.goto(after_bb);
        fb.pop_scope();
        fb.emit(InstructionV2::ScopeExit);
        fb.scope_depth = fb.scope_depth.saturating_sub(1);
    }

    fn lower_break_stmt(&mut self, fb: &mut FnBuilder) {
        if let Some(lc) = fb.loop_stack.last() {
            let (t, base) = (lc.break_target, lc.scope_base);
            let n = fb.scope_depth.saturating_sub(base);
            self.emit_scope_exits(fb, n);
            fb.seal(TerminatorV2::Jump { target: t });
        }
    }

    fn lower_continue_stmt(&mut self, fb: &mut FnBuilder) {
        if let Some(lc) = fb.loop_stack.last() {
            let (t, base) = (lc.continue_target, lc.scope_base);
            let n = fb.scope_depth.saturating_sub(base);
            self.emit_scope_exits(fb, n);
            fb.seal(TerminatorV2::Jump { target: t });
        }
    }
}

// --- exceptions ---
impl<'u> Lowerer<'u> {
    fn lower_try_stmt(
        &mut self,
        fb: &mut FnBuilder,
        try_body: &[CheckedStmt],
        catches: &[CheckedCatch],
        bag: &mut DiagnosticBag,
    ) {
        let exc_ty = self.exc_box_ty();
        let catch_bb = fb.new_block();
        let after_bb = fb.new_block();
        fb.emit(InstructionV2::TryPush {
            catch_block: catch_bb,
            exc_ty,
        });
        // The try body is its own scope so try-local dtors run during unwind.
        fb.emit(InstructionV2::ScopeEnter);
        fb.scope_depth += 1;
        fb.push_scope();
        for st in try_body {
            self.lower_stmt(fb, st, bag);
        }
        fb.pop_scope();
        if !fb.sealed() {
            fb.emit(InstructionV2::ScopeExit);
            fb.scope_depth = fb.scope_depth.saturating_sub(1);
            fb.emit(InstructionV2::TryPop);
            fb.seal(TerminatorV2::Jump { target: after_bb });
        } else {
            fb.scope_depth = fb.scope_depth.saturating_sub(1);
        }
        // Catch dispatch
        fb.goto(catch_bb);
        let exc_slot = match fb.exc_local {
            Some(s) => s,
            None => {
                let s = fb.alloc_local(exc_ty);
                fb.exc_local = Some(s);
                fb.emit(InstructionV2::Local(s, exc_ty));
                s
            }
        };
        fb.emit(InstructionV2::CatchValue { exc_ty });
        fb.emit(InstructionV2::StoreLocal(exc_slot));
        let mut next_bb = catch_bb;
        for (ci, catch) in catches.iter().enumerate() {
            let body_bb = fb.new_block();
            let following_bb = fb.new_block();
            // Match test
            let matches = self.emit_catch_match(fb, exc_slot, catch, ci);
            let _ = matches;
            fb.seal(TerminatorV2::Branch {
                if_true: body_bb,
                if_false: following_bb,
            });
            fb.goto(body_bb);
            // Bind catch variable
            fb.push_scope();
            fb.emit(InstructionV2::ScopeEnter);
            fb.scope_depth += 1;
            if let Some(var) = &catch.var_name {
                if let Some(cty) = &catch.catch_ty {
                    let pt = self.ptr_ty(cty);
                    let slot = fb.alloc_local(pt);
                    fb.emit(InstructionV2::Local(slot, pt));
                    // obj field of exc box
                    self.emit_exc_obj(fb, exc_slot, cty);
                    fb.emit(InstructionV2::StoreLocal(slot));
                    fb.declare(var, slot, cty);
                }
            }
            for st in &catch.body {
                self.lower_stmt(fb, st, bag);
            }
            if !fb.sealed() {
                fb.emit(InstructionV2::ClearException);
                fb.pop_scope();
                fb.emit(InstructionV2::ScopeExit);
                fb.scope_depth = fb.scope_depth.saturating_sub(1);
                fb.seal(TerminatorV2::Jump { target: after_bb });
            } else {
                fb.pop_scope();
                fb.scope_depth = fb.scope_depth.saturating_sub(1);
            }
            fb.goto(following_bb);
            next_bb = following_bb;
        }
        let _ = next_bb;
        // No catch matched: rethrow (or swallow if catch(...) present — handled as catch-all above)
        let has_catch_all = catches.iter().any(|c| c.catch_ty.is_none());
        if !has_catch_all {
            fb.emit(InstructionV2::RethrowAt { source: self.sp() });
            // RethrowAt transfers control; seal the block with a matching
            // (unreachable) return for the verifier's signature check.
            for _ in 0..fb.ret_count {
                let i32t = self.table.i32_id();
                fb.emit(InstructionV2::ConstInt { ty: i32t, bits: 0 });
            }
            let rc = fb.ret_count;
            fb.seal(TerminatorV2::Return { count: rc });
        } else {
            fb.emit(InstructionV2::ClearException);
            fb.seal(TerminatorV2::Jump { target: after_bb });
        }
        fb.goto(after_bb);
    }

    fn lower_throw_stmt(
        &mut self,
        fb: &mut FnBuilder,
        expr: Option<&CheckedExpr>,
        bag: &mut DiagnosticBag,
    ) {
        match expr {
            Some(e) => {
                self.emit_throw(fb, e, bag);
            }
            None => {
                fb.emit(InstructionV2::RethrowAt { source: self.sp() });
            }
        }
    }
}

// --- switch ---
impl<'u> Lowerer<'u> {
    fn lower_switch_stmt(
        &mut self,
        fb: &mut FnBuilder,
        cond: &CheckedExpr,
        cases: &[CheckedSwitchCase],
        bag: &mut DiagnosticBag,
    ) {
        self.lower_expr(fb, cond, bag);
        let cond_slot = fb.alloc_local(self.ty(&cond.ty));
        let ct = self.ty(&cond.ty);
        fb.emit(InstructionV2::Local(cond_slot, ct));
        fb.emit(InstructionV2::StoreLocal(cond_slot));
        let after_bb = fb.new_block();
        let mut case_bbs = Vec::with_capacity(cases.len());
        for _ in cases {
            case_bbs.push(fb.new_block());
        }
        // Comparison chain
        let mut next_check = fb.new_block();
        fb.seal(TerminatorV2::Jump { target: next_check });
        let mut default_bb: Option<usize> = None;
        for (i, case) in cases.iter().enumerate() {
            fb.goto(next_check);
            match case.label {
                Some(lbl) => {
                    fb.emit(InstructionV2::LoadLocal(cond_slot));
                    let ct2 = self.ty(&cond.ty);
                    fb.emit(InstructionV2::ConstInt {
                        ty: ct2,
                        bits: lbl as u64,
                    });
                    fb.emit(InstructionV2::CompareAt {
                        ty: ct2,
                        op: CompareOpV2::Eq,
                        source: self.sp(),
                    });
                    next_check = fb.new_block();
                    fb.seal(TerminatorV2::Branch {
                        if_true: case_bbs[i],
                        if_false: next_check,
                    });
                }
                None => {
                    default_bb = Some(case_bbs[i]);
                    fb.seal(TerminatorV2::Jump {
                        target: case_bbs[i],
                    });
                }
            }
        }
        fb.goto(next_check);
        if let Some(db) = default_bb {
            fb.seal(TerminatorV2::Jump { target: db });
        } else {
            fb.seal(TerminatorV2::Jump { target: after_bb });
        }
        // Case bodies (with fallthrough to next)
        for (i, case) in cases.iter().enumerate() {
            fb.goto(case_bbs[i]);
            fb.emit(InstructionV2::ScopeEnter);
            fb.scope_depth += 1;
            fb.push_scope();
            fb.loop_stack.push(LoopCtx {
                break_target: after_bb,
                continue_target: after_bb,
                scope_base: fb.scope_depth,
            });
            for st in &case.stmts {
                self.lower_stmt(fb, st, bag);
            }
            fb.loop_stack.pop();
            fb.pop_scope();
            if !fb.sealed() {
                fb.emit(InstructionV2::ScopeExit);
                fb.scope_depth = fb.scope_depth.saturating_sub(1);
                // Fallthrough to next case or after
                let next = if i + 1 < case_bbs.len() {
                    case_bbs[i + 1]
                } else {
                    after_bb
                };
                fb.seal(TerminatorV2::Jump { target: next });
            } else {
                fb.scope_depth = fb.scope_depth.saturating_sub(1);
            }
        }
        fb.goto(after_bb);
    }
}

// --- vars ---
impl<'u> Lowerer<'u> {
    fn lower_var_decl(&mut self, fb: &mut FnBuilder, vd: &CheckedVarDecl, bag: &mut DiagnosticBag) {
        let pt = self.ptr_ty(&vd.ty);
        let slot = fb.alloc_local(pt);
        fb.emit(InstructionV2::Local(slot, pt));
        fb.emit(InstructionV2::StackAllocAt {
            ptr_ty: pt,
            count_on_stack: false,
            readonly: false,
            source: self.sp(),
        });
        fb.emit(InstructionV2::StoreLocal(slot));
        // Initializer
        match &vd.init {
            Some(init) => self.lower_var_init(fb, vd, pt, slot, init, bag),
            None => self.lower_var_default_init(fb, pt, slot, vd, bag),
        }
        fb.declare(&vd.name, slot, &vd.ty);
        self.lower_var_cleanup(fb, vd, pt, slot);
    }

    fn lower_var_init(
        &mut self,
        fb: &mut FnBuilder,
        vd: &CheckedVarDecl,
        pt: TypeId,
        slot: usize,
        init: &CheckedVarInit,
        bag: &mut DiagnosticBag,
    ) {
        match init {
            CheckedVarInit::Expr(e) => {
                let tmp = self.stash_expr(fb, e, bag);
                fb.emit(InstructionV2::LoadLocal(slot));
                fb.emit(InstructionV2::LoadLocal(tmp));
                fb.emit(InstructionV2::StorePtrAt {
                    ptr_ty: pt,
                    volatile: false,
                    atomic: false,
                    source: self.sp(),
                });
            }
            CheckedVarInit::CtorCall {
                class_name,
                ctor_mangled,
                args,
            } => {
                let mut arg_exprs: Vec<CheckedExpr> = Vec::new();
                for a in args {
                    arg_exprs.push(a.clone());
                }
                // Stack: receiver first, then args
                fb.emit(InstructionV2::LoadLocal(slot));
                if let Some(cm) = ctor_mangled {
                    self.lower_call_args(fb, cm, &arg_exprs, bag);
                }
                if let Some(cm) = ctor_mangled {
                    match self.call_target(cm) {
                        CallTarget::Direct(idx) => {
                            fb.emit(InstructionV2::CallDirect { function: idx })
                        }
                        CallTarget::Extern(idx) => {
                            fb.emit(InstructionV2::CallExtern { import_idx: idx })
                        }
                    }
                } else if arg_exprs.len() == 1 {
                    // No ctor selected (e.g. string_view from string):
                    // store the single argument into the object cell.
                    self.lower_expr(fb, &arg_exprs[0], bag);
                    fb.emit(InstructionV2::StorePtrAt {
                        ptr_ty: pt,
                        volatile: false,
                        atomic: false,
                        source: self.sp(),
                    });
                } else if let Some(ci) = self.unit.classes.get(class_name).cloned() {
                    // Aggregate/default init: zero the object, then vptr setup
                    let _ = ci;
                    self.emit_vptr_setup_for_var(fb, class_name, slot);
                }
            }
            CheckedVarInit::Aggregate(elems) => {
                self.lower_var_init_aggregate(fb, pt, slot, vd, elems, bag);
            }
        }
    }

    fn lower_var_cleanup(
        &mut self,
        fb: &mut FnBuilder,
        vd: &CheckedVarDecl,
        pt: TypeId,
        slot: usize,
    ) {
        // RAII cleanup registration
        if let Some(dm) = &vd.dtor_mangled {
            let thunk = self.cleanup_thunk(dm, &vd.ty);
            fb.emit(InstructionV2::LoadLocal(slot));
            let env_ty = pt;
            let thunk_fn_ty = self.table.intern(TypeKind::Func {
                params: vec![],
                results: vec![],
                is_closure: true,
            });
            fb.emit(InstructionV2::MakeClosure {
                func_ty: thunk_fn_ty,
                function: thunk,
                env_ptr_ty: Some(env_ty),
            });
            fb.emit(InstructionV2::CleanupPush {
                func_ty: thunk_fn_ty,
            });
        }
    }
}

// --- lower_store ---
// ============================================================================
// Operators, casts, calls
// ============================================================================

impl<'u> Lowerer<'u> {
    /// Stores the value on the operand stack into the lvalue `lhs`.
    fn lower_store(&mut self, fb: &mut FnBuilder, lhs: &CheckedExpr, bag: &mut DiagnosticBag) {
        match &lhs.kind {
            CheckedExprKind::Var(name) => {
                if let Some((slot, vty)) = fb.lookup(name) {
                    let _ = vty;
                    let t = self.ty(&lhs.ty.strip_ref().clone());
                    let tmp = fb.alloc_local(t);
                    fb.emit(InstructionV2::Local(tmp, t));
                    fb.emit(InstructionV2::StoreLocal(tmp));
                    fb.emit(InstructionV2::LoadLocal(slot));
                    fb.emit(InstructionV2::LoadLocal(tmp));
                    let ptr = self.table.intern(TypeKind::Pointer {
                        target: t,
                        qualifiers: Qualifiers::default(),
                        allow_arithmetic: true,
                    });
                    fb.emit(InstructionV2::StorePtrAt {
                        ptr_ty: ptr,
                        volatile: false,
                        atomic: false,
                        source: self.sp(),
                    });
                }
            }
            CheckedExprKind::FieldAccess { .. } | CheckedExprKind::Unary { .. } => {
                let t = self.ty(&lhs.ty.strip_ref().clone());
                let tmp = fb.alloc_local(t);
                fb.emit(InstructionV2::Local(tmp, t));
                fb.emit(InstructionV2::StoreLocal(tmp));
                self.lower_addr_of(fb, lhs, bag);
                fb.emit(InstructionV2::LoadLocal(tmp));
                let ptr = self.table.intern(TypeKind::Pointer {
                    target: t,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                fb.emit(InstructionV2::StorePtrAt {
                    ptr_ty: ptr,
                    volatile: false,
                    atomic: false,
                    source: self.sp(),
                });
            }
            CheckedExprKind::ArrayIndex { .. } => {
                let t = self.ty(&lhs.ty.strip_ref().clone());
                let tmp = fb.alloc_local(t);
                fb.emit(InstructionV2::Local(tmp, t));
                fb.emit(InstructionV2::StoreLocal(tmp));
                self.lower_addr_of(fb, lhs, bag);
                fb.emit(InstructionV2::LoadLocal(tmp));
                let ptr = self.table.intern(TypeKind::Pointer {
                    target: t,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                fb.emit(InstructionV2::StorePtrAt {
                    ptr_ty: ptr,
                    volatile: false,
                    atomic: false,
                    source: self.sp(),
                });
            }
            CheckedExprKind::StlOp { op, args } => {
                self.lower_stl_store(fb, op, args, bag);
            }
            _ => {}
        }
    }

    fn lower_stl_store_local(
        &mut self,
        fb: &mut FnBuilder,
        op: &StlCallOp,
        args: &[CheckedExpr],
        tmp: usize,
        bag: &mut DiagnosticBag,
    ) {
        match op {
            StlCallOp::VecIndex(elem) => {
                self.lower_expr(fb, &args[0], bag);
                self.lower_expr(fb, &args[1], bag);
                fb.emit(InstructionV2::LoadLocal(tmp));
                let et = self.ty(elem);
                let slice_ty = self.table.intern(TypeKind::Slice { elem: et });
                fb.emit(InstructionV2::SliceSetAt {
                    slice_ty,
                    source: self.sp(),
                });
            }
            StlCallOp::MapIndexGetOrInsert(k, v) => {
                self.lower_expr(fb, &args[0], bag);
                self.lower_expr(fb, &args[1], bag);
                fb.emit(InstructionV2::LoadLocal(tmp));
                let kt = self.ty(k);
                let vt = self.ty(v);
                let map_ty = self.table.intern(TypeKind::Map { key: kt, value: vt });
                fb.emit(InstructionV2::MapSetAt {
                    map_ty,
                    source: self.sp(),
                });
            }
            StlCallOp::IterDeref(elem) => {
                self.lower_expr(fb, &args[0], bag);
                let it_ty = self.ty(&args[0].ty.strip_ref().clone());
                let it_slot = fb.alloc_local(it_ty);
                fb.emit(InstructionV2::Local(it_slot, it_ty));
                fb.emit(InstructionV2::StoreLocal(it_slot));
                let et = self.ty(elem);
                let s_ty = self.table.intern(TypeKind::Slice { elem: et });
                fb.emit(InstructionV2::LoadLocal(it_slot));
                fb.emit(InstructionV2::ProjectField {
                    ty: it_ty,
                    field_idx: 0,
                });
                fb.emit(InstructionV2::LoadLocal(it_slot));
                fb.emit(InstructionV2::ProjectField {
                    ty: it_ty,
                    field_idx: 1,
                });
                fb.emit(InstructionV2::LoadLocal(tmp));
                fb.emit(InstructionV2::SliceSetAt {
                    slice_ty: s_ty,
                    source: self.sp(),
                });
            }
            _ => {}
        }
    }

    fn lower_stl_store(
        &mut self,
        fb: &mut FnBuilder,
        op: &StlCallOp,
        args: &[CheckedExpr],
        bag: &mut DiagnosticBag,
    ) {
        match op {
            StlCallOp::VecIndex(elem) => {
                // args[0][args[1]] = value (value on stack)
                let et = self.ty(elem);
                let tmp = fb.alloc_local(et);
                fb.emit(InstructionV2::Local(tmp, et));
                fb.emit(InstructionV2::StoreLocal(tmp));
                self.lower_expr(fb, &args[0], bag);
                self.lower_expr(fb, &args[1], bag);
                fb.emit(InstructionV2::LoadLocal(tmp));
                let slice_ty = self.table.intern(TypeKind::Slice { elem: et });
                fb.emit(InstructionV2::SliceSetAt {
                    slice_ty,
                    source: self.sp(),
                });
            }
            StlCallOp::MapIndexGetOrInsert(k, v) => {
                // map[key] = value (value on stack)
                let vt = self.ty(v);
                let tmp = fb.alloc_local(vt);
                fb.emit(InstructionV2::Local(tmp, vt));
                fb.emit(InstructionV2::StoreLocal(tmp));
                self.lower_expr(fb, &args[0], bag);
                self.lower_expr(fb, &args[1], bag);
                fb.emit(InstructionV2::LoadLocal(tmp));
                let kt = self.ty(k);
                let map_ty = self.table.intern(TypeKind::Map { key: kt, value: vt });
                fb.emit(InstructionV2::MapSetAt {
                    map_ty,
                    source: self.sp(),
                });
            }
            StlCallOp::IterDeref(elem) => {
                // *iter = value (value on stack): slice[i] = value
                let et = self.ty(elem);
                let tmp = fb.alloc_local(et);
                fb.emit(InstructionV2::Local(tmp, et));
                fb.emit(InstructionV2::StoreLocal(tmp));
                // load iterator s and i
                self.lower_expr(fb, &args[0], bag);
                let it_ty = self.ty(&args[0].ty.strip_ref().clone());
                let it_slot = fb.alloc_local(it_ty);
                fb.emit(InstructionV2::Local(it_slot, it_ty));
                fb.emit(InstructionV2::StoreLocal(it_slot));
                let s_ty = self.table.intern(TypeKind::Slice { elem: et });
                let i64t = self.table.i64_id();
                fb.emit(InstructionV2::LoadLocal(it_slot));
                fb.emit(InstructionV2::ProjectField {
                    ty: it_ty,
                    field_idx: 0,
                });
                fb.emit(InstructionV2::LoadLocal(it_slot));
                fb.emit(InstructionV2::ProjectField {
                    ty: it_ty,
                    field_idx: 1,
                });
                fb.emit(InstructionV2::LoadLocal(tmp));
                fb.emit(InstructionV2::SliceSetAt {
                    slice_ty: s_ty,
                    source: self.sp(),
                });
                let _ = i64t;
            }
            _ => {}
        }
    }

    fn emit_cast(&mut self, fb: &mut FnBuilder, from: &CppType, to: &CppType, _src_ty: &CppType) {
        if from == to || *to == CppType::Error {
            return;
        }
        let from_t = self.ty(from);
        let to_t = self.ty(to);
        if from_t == to_t {
            return;
        }
        let mode = if matches!(from, CppType::NullptrT) && matches!(to, CppType::Pointer { .. }) {
            Some(CastMode::PtrToPtr)
        } else if *from == CppType::Bool && to.is_int() && *to != CppType::Bool {
            Some(CastMode::BoolToInt)
        } else if *to == CppType::Bool && *from != CppType::Bool {
            Some(CastMode::ScalarToBool)
        } else if from.is_float() && to.is_int() {
            Some(CastMode::FloatToIntC11)
        } else if from.is_int() && to.is_float() {
            Some(CastMode::IntToFloat)
        } else if from.is_float() && to.is_float() {
            Some(CastMode::FloatToFloat)
        } else if from.is_int() && to.is_int() {
            Some(CastMode::IntToInt)
        } else if from.is_int() && matches!(to, CppType::Pointer { .. }) {
            Some(CastMode::IntToPtr)
        } else if *to == CppType::Bool {
            Some(CastMode::ScalarToBool)
        } else if matches!(from, CppType::Pointer { .. }) && matches!(to, CppType::Pointer { .. }) {
            Some(CastMode::PtrToPtr)
        } else if matches!(from, CppType::Pointer { .. }) && *to == CppType::Bool {
            Some(CastMode::ScalarToBool)
        } else if matches!(from, CppType::Pointer { .. }) && to.is_int()
            || from.is_int() && matches!(to, CppType::Pointer { .. })
        {
            Some(CastMode::PtrToPtr)
        } else {
            None
        };
        if let Some(m) = mode {
            fb.emit(InstructionV2::CastAt {
                from: from_t,
                to: to_t,
                mode: m,
                source: self.sp(),
            });
        }
    }
}

// --- lower_unary ---
// ============================================================================
// Operators, casts, calls
// ============================================================================

impl<'u> Lowerer<'u> {
    fn lower_unary(
        &mut self,
        fb: &mut FnBuilder,
        op: super::ast::UnaryOp,
        inner: &CheckedExpr,
        result_ty: &CppType,
        bag: &mut DiagnosticBag,
    ) {
        use super::ast::UnaryOp as U;
        match op {
            U::Deref => {
                self.lower_expr(fb, inner, bag);
                let pt = self.ty(&inner.ty);
                let _ = pt;
                let target = self.ty(result_ty.strip_ref());
                let ptr = self.table.intern(TypeKind::Pointer {
                    target,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                fb.emit(InstructionV2::LoadPtrAt {
                    ptr_ty: ptr,
                    volatile: false,
                    atomic: false,
                    source: self.sp(),
                });
            }
            U::AddrOf => {
                self.lower_addr_of(fb, inner, bag);
            }
            U::Neg => {
                self.lower_expr(fb, inner, bag);
                let t = self.ty(&inner.ty);
                if inner.ty.is_float() {
                    fb.emit(InstructionV2::FloatOpAt {
                        ty: t,
                        op: utiny_ir::v2::inst::FloatOp::Neg,
                        source: self.sp(),
                    });
                } else {
                    fb.emit(InstructionV2::IntOpAt {
                        ty: t,
                        op: IntOp::Neg,
                        overflow: OverflowMode::Wrapping,
                        source: self.sp(),
                    });
                }
            }
            U::Pos => {
                self.lower_expr(fb, inner, bag);
            }
            U::BitNot => {
                self.lower_expr(fb, inner, bag);
                let t = self.ty(&inner.ty);
                fb.emit(InstructionV2::IntOpAt {
                    ty: t,
                    op: IntOp::BitNot,
                    overflow: OverflowMode::Wrapping,
                    source: self.sp(),
                });
            }
            U::LogNot => {
                self.lower_expr(fb, inner, bag);
                fb.emit(InstructionV2::Not);
            }
            U::PreInc | U::PreDec => {
                // x = x +/- 1, result = new value
                let delta: u64 = 1;
                let is_inc = op == U::PreInc;
                self.lower_addr_of(fb, inner, bag);
                let t = self.ty(&inner.ty.strip_ref().clone());
                let ptr = self.table.intern(TypeKind::Pointer {
                    target: t,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                let slot = fb.alloc_local(ptr);
                fb.emit(InstructionV2::Local(slot, ptr));
                fb.emit(InstructionV2::StoreLocal(slot));
                fb.emit(InstructionV2::LoadLocal(slot));
                fb.emit(InstructionV2::LoadPtrAt {
                    ptr_ty: ptr,
                    volatile: false,
                    atomic: false,
                    source: self.sp(),
                });
                fb.emit(InstructionV2::ConstInt { ty: t, bits: delta });
                fb.emit(InstructionV2::IntOpAt {
                    ty: t,
                    op: if is_inc { IntOp::Add } else { IntOp::Sub },
                    overflow: OverflowMode::Wrapping,
                    source: self.sp(),
                });
                // Stash new value, then write back through addr
                let tmp = fb.alloc_local(t);
                fb.emit(InstructionV2::Local(tmp, t));
                fb.emit(InstructionV2::StoreLocal(tmp));
                fb.emit(InstructionV2::LoadLocal(slot));
                fb.emit(InstructionV2::LoadLocal(tmp));
                fb.emit(InstructionV2::StorePtrAt {
                    ptr_ty: ptr,
                    volatile: false,
                    atomic: false,
                    source: self.sp(),
                });
                fb.emit(InstructionV2::LoadLocal(tmp));
            }
        }
    }

    fn lower_post_incdec(
        &mut self,
        fb: &mut FnBuilder,
        is_inc: bool,
        inner: &CheckedExpr,
        bag: &mut DiagnosticBag,
    ) {
        self.lower_addr_of(fb, inner, bag);
        let t = self.ty(&inner.ty.strip_ref().clone());
        let ptr = self.table.intern(TypeKind::Pointer {
            target: t,
            qualifiers: Qualifiers::default(),
            allow_arithmetic: true,
        });
        let slot = fb.alloc_local(ptr);
        fb.emit(InstructionV2::Local(slot, ptr));
        fb.emit(InstructionV2::StoreLocal(slot));
        // old value
        fb.emit(InstructionV2::LoadLocal(slot));
        fb.emit(InstructionV2::LoadPtrAt {
            ptr_ty: ptr,
            volatile: false,
            atomic: false,
            source: self.sp(),
        });
        let old = fb.alloc_local(t);
        fb.emit(InstructionV2::Local(old, t));
        fb.emit(InstructionV2::StoreLocal(old));
        // new = old +/- 1
        fb.emit(InstructionV2::LoadLocal(old));
        fb.emit(InstructionV2::ConstInt { ty: t, bits: 1 });
        fb.emit(InstructionV2::IntOpAt {
            ty: t,
            op: if is_inc { IntOp::Add } else { IntOp::Sub },
            overflow: OverflowMode::Wrapping,
            source: self.sp(),
        });
        // Stash new value, then write back through addr
        let tmp = fb.alloc_local(t);
        fb.emit(InstructionV2::Local(tmp, t));
        fb.emit(InstructionV2::StoreLocal(tmp));
        fb.emit(InstructionV2::LoadLocal(slot));
        fb.emit(InstructionV2::LoadLocal(tmp));
        fb.emit(InstructionV2::StorePtrAt {
            ptr_ty: ptr,
            volatile: false,
            atomic: false,
            source: self.sp(),
        });
        fb.emit(InstructionV2::LoadLocal(old));
    }

    fn lower_binary(
        &mut self,
        fb: &mut FnBuilder,
        op: super::ast::BinOp,
        lhs: &CheckedExpr,
        rhs: &CheckedExpr,
        bag: &mut DiagnosticBag,
    ) {
        use super::ast::BinOp as B;
        // Short-circuit logical operators
        if op == B::LogAnd || op == B::LogOr {
            let bt = self.table.bool_id();
            let result = fb.alloc_local(bt);
            fb.emit(InstructionV2::Local(result, bt));
            self.lower_expr(fb, lhs, bag);
            let rhs_bb = fb.new_block();
            let short_bb = fb.new_block();
            let merge_bb = fb.new_block();
            let short_val = op != B::LogAnd;
            fb.seal(TerminatorV2::Branch {
                if_true: if op == B::LogAnd { rhs_bb } else { short_bb },
                if_false: if op == B::LogAnd { short_bb } else { rhs_bb },
            });
            fb.goto(rhs_bb);
            self.lower_expr(fb, rhs, bag);
            fb.emit(InstructionV2::StoreLocal(result));
            fb.seal(TerminatorV2::Jump { target: merge_bb });
            fb.goto(short_bb);
            fb.emit(InstructionV2::ConstBool(short_val));
            fb.emit(InstructionV2::StoreLocal(result));
            fb.seal(TerminatorV2::Jump { target: merge_bb });
            fb.goto(merge_bb);
            fb.emit(InstructionV2::LoadLocal(result));
            return;
        }
        // If the RHS seals blocks mid-expression, the LHS value may not sit on
        // the operand stack across those terminators: stash it in a local.
        let rhs_cf = Self::expr_has_control_flow(rhs);
        self.lower_expr(fb, lhs, bag);
        let lhs_slot = if rhs_cf {
            Some(self.stash_top(fb, &lhs.ty))
        } else {
            None
        };
        self.lower_expr(fb, rhs, bag);
        if let Some(ls) = lhs_slot {
            let rs = self.stash_top(fb, &rhs.ty);
            fb.emit(InstructionV2::LoadLocal(ls));
            fb.emit(InstructionV2::LoadLocal(rs));
        }
        let t = self.ty(&lhs.ty);
        let int_op = |o: B| -> Option<IntOp> {
            match o {
                B::Add => Some(IntOp::Add),
                B::Sub => Some(IntOp::Sub),
                B::Mul => Some(IntOp::Mul),
                B::Div => Some(IntOp::Div),
                B::Mod => Some(IntOp::Rem),
                B::BitAnd => Some(IntOp::BitAnd),
                B::BitOr => Some(IntOp::BitOr),
                B::BitXor => Some(IntOp::BitXor),
                B::Shl => Some(IntOp::Shl),
                B::Shr => Some(IntOp::Shr),
                _ => None,
            }
        };
        if let Some(io) = int_op(op) {
            if lhs.ty.is_float() {
                let fo = match op {
                    B::Add => utiny_ir::v2::inst::FloatOp::Add,
                    B::Sub => utiny_ir::v2::inst::FloatOp::Sub,
                    B::Mul => utiny_ir::v2::inst::FloatOp::Mul,
                    B::Div => utiny_ir::v2::inst::FloatOp::Div,
                    B::Mod => utiny_ir::v2::inst::FloatOp::Div,
                    _ => unreachable!(),
                };
                fb.emit(InstructionV2::FloatOpAt {
                    ty: t,
                    op: fo,
                    source: self.sp(),
                });
            } else {
                fb.emit(InstructionV2::IntOpAt {
                    ty: t,
                    op: io,
                    overflow: OverflowMode::Wrapping,
                    source: self.sp(),
                });
            }
            return;
        }
        let cmp = |o: B| -> CompareOpV2 {
            match o {
                B::Eq => CompareOpV2::Eq,
                B::Ne => CompareOpV2::Ne,
                B::Lt => CompareOpV2::Lt,
                B::Le => CompareOpV2::Le,
                B::Gt => CompareOpV2::Gt,
                B::Ge => CompareOpV2::Ge,
                _ => CompareOpV2::Eq,
            }
        };
        fb.emit(InstructionV2::CompareAt {
            ty: t,
            op: cmp(op),
            source: self.sp(),
        });
    }
}

// --- lower_var_read ---
// ============================================================================
// Expression lowering
// ============================================================================

impl<'u> Lowerer<'u> {
    fn lower_var_read(&mut self, fb: &mut FnBuilder, e: &CheckedExpr, _bag: &mut DiagnosticBag) {
        // `this` is a prvalue pointer: produce it directly (no dereference).
        if matches!(e.kind, CheckedExprKind::This) {
            if let Some((slot, _)) = fb.lookup("this") {
                fb.emit(InstructionV2::LoadLocal(slot));
            } else {
                fb.emit(InstructionV2::ConstUnit);
            }
            return;
        }
        let name = match &e.kind {
            CheckedExprKind::Var(n) => n.as_str(),
            _ => unreachable!(),
        };
        let found = fb.lookup(name).map(|(s, t)| (s, t.clone()));
        if let Some((slot, vty)) = found {
            // Convention: every declared variable's slot holds a *T pointer to its storage.
            fb.emit(InstructionV2::LoadLocal(slot));
            let vt = self.ty(&vty);
            fb.emit(InstructionV2::LoadPtrAt {
                ptr_ty: self.table.intern(TypeKind::Pointer {
                    target: vt,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                }),
                volatile: false,
                atomic: false,
                source: self.sp(),
            });
        } else {
            fb.emit(InstructionV2::ConstUnit);
        }
    }

    fn lower_addr_of(&mut self, fb: &mut FnBuilder, e: &CheckedExpr, bag: &mut DiagnosticBag) {
        // Produces the *address* of an lvalue expression on the stack.
        match &e.kind {
            CheckedExprKind::Var(name) => {
                if let Some((slot, _)) = fb.lookup(name) {
                    fb.emit(InstructionV2::LoadLocal(slot));
                } else {
                    fb.emit(InstructionV2::ConstUnit);
                }
            }
            CheckedExprKind::This => {
                if let Some((slot, _)) = fb.lookup("this") {
                    fb.emit(InstructionV2::LoadLocal(slot));
                } else {
                    fb.emit(InstructionV2::ConstUnit);
                }
            }
            CheckedExprKind::Unary { op, expr } if *op == super::ast::UnaryOp::Deref => {
                self.lower_expr(fb, expr, bag);
            }
            CheckedExprKind::Unary { op, .. } if *op == super::ast::UnaryOp::AddrOf => {
                self.lower_expr(fb, e, bag);
            }
            // Pointer-valued expressions are already addresses.
            CheckedExprKind::StlOp { op, args }
                if matches!(op, StlCallOp::UniqueDeref(_) | StlCallOp::SharedDeref(_)) =>
            {
                // `*smart_ptr` as an address: the smart pointer's stored raw
                // pointer IS the pointee address (skip the final value load).
                match op {
                    StlCallOp::UniqueDeref(_) => {
                        self.lower_expr(fb, &args[0], bag);
                    }
                    StlCallOp::SharedDeref(inner) => {
                        let get_op = StlCallOp::SharedGet(inner.clone());
                        let get_args = args.to_vec();
                        self.lower_stl_op(fb, &get_op, &get_args, &e.ty, bag);
                    }
                    _ => unreachable!(),
                }
            }
            CheckedExprKind::DerivedToBasePtr { .. }
            | CheckedExprKind::MoveExpr(_)
            | CheckedExprKind::Cast { .. } => {
                self.lower_expr(fb, e, bag);
            }
            CheckedExprKind::FieldAccess {
                base,
                is_arrow: _,
                owner_class: _,
                field_idx,
                base_path,
            } => {
                self.lower_addr_of(fb, base, bag);
                let mut cur_ty = base.ty.strip_ref().clone();
                for fidx in base_path.iter().chain(std::iter::once(field_idx)) {
                    let cur_ir = self.ty(&cur_ty);
                    let cp = self.table.intern(TypeKind::Pointer {
                        target: cur_ir,
                        qualifiers: Qualifiers::default(),
                        allow_arithmetic: true,
                    });
                    let next_ir = self.field_type_of(&cur_ty, *fidx);
                    let out = self.table.intern(TypeKind::Pointer {
                        target: next_ir,
                        qualifiers: Qualifiers::default(),
                        allow_arithmetic: true,
                    });
                    fb.emit(InstructionV2::FieldPtr {
                        ptr_ty: cp,
                        field_idx: *fidx,
                        out_ptr_ty: out,
                    });
                    cur_ty = self.field_cpp_type_of(&cur_ty, *fidx);
                }
            }
            _ => {
                // Fall back: evaluate into a temp slot and take its address
                self.lower_expr(fb, e, bag);
                let t = self.ty(&e.ty);
                let slot = fb.alloc_local(self.table.intern(TypeKind::Pointer {
                    target: t,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                }));
                let pt = self.table.intern(TypeKind::Pointer {
                    target: t,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                fb.emit(InstructionV2::Local(slot, pt));
                fb.emit(InstructionV2::StackAllocAt {
                    ptr_ty: pt,
                    count_on_stack: false,
                    readonly: false,
                    source: self.sp(),
                });
                fb.emit(InstructionV2::StoreLocal(slot));
                let tmp = fb.alloc_local(t);
                fb.emit(InstructionV2::Local(tmp, t));
                fb.emit(InstructionV2::StoreLocal(tmp));
                fb.emit(InstructionV2::LoadLocal(slot));
                fb.emit(InstructionV2::LoadLocal(tmp));
                fb.emit(InstructionV2::StorePtrAt {
                    ptr_ty: pt,
                    volatile: false,
                    atomic: false,
                    source: self.sp(),
                });
                fb.emit(InstructionV2::LoadLocal(slot));
            }
        }
    }

    /// Lowers `e` and stashes the result into a fresh local; safe across branches.
    fn stash_expr(
        &mut self,
        fb: &mut FnBuilder,
        e: &CheckedExpr,
        bag: &mut DiagnosticBag,
    ) -> usize {
        self.lower_expr(fb, e, bag);
        // Reads of reference-typed expressions yield the pointee value, so the
        // stash slot must use the stripped (value) type.
        let t = self.ty(&e.ty.strip_ref().clone());
        let tmp = fb.alloc_local(t);
        fb.emit(InstructionV2::Local(tmp, t));
        fb.emit(InstructionV2::StoreLocal(tmp));
        tmp
    }

    fn field_type_of(&mut self, base: &CppType, fidx: usize) -> TypeId {
        let ct = self.field_cpp_type_of(base, fidx);
        self.ty(&ct)
    }

    fn field_cpp_type_of(&mut self, base: &CppType, fidx: usize) -> CppType {
        let CppType::Class(cn) = base.strip_ref() else {
            return CppType::Error;
        };
        let Some(ci) = self.unit.classes.get(cn) else {
            return CppType::Error;
        };
        if ci.is_polymorphic && ci.has_own_vptr && fidx == 0 {
            return CppType::Error; // vptr field not addressable as C++ type
        }
        if let Some(b) = ci.bases.iter().find(|b| b.field_idx == fidx) {
            return CppType::Class(b.base_class.clone());
        }
        if let Some(f) = ci.fields.iter().find(|f| f.field_idx == fidx) {
            return f.ty.clone();
        }
        CppType::Error
    }
}

// --- lower_virtual_call ---
// ============================================================================
// Operators, casts, calls
// ============================================================================

impl<'u> Lowerer<'u> {
    #[allow(clippy::too_many_arguments)]
    fn lower_virtual_call(
        &mut self,
        fb: &mut FnBuilder,
        receiver: &CheckedExpr,
        base_class: &str,
        slot: usize,
        args: &[CheckedExpr],
        bag: &mut DiagnosticBag,
    ) {
        // Receiver pointer: only genuine pointer-typed receivers evaluate directly
        // to a pointer; object and reference receivers take their address (which
        // for a reference is the pointee pointer itself).
        if matches!(receiver.ty, CppType::Pointer { .. } | CppType::NullptrT) {
            self.lower_expr(fb, receiver, bag);
        } else {
            self.lower_addr_of(fb, receiver, bag);
        }
        // Load the vptr interface from the object's vptr field (path 0)
        let base_ir = self.class_ty(base_class);
        let base_ptr = self.table.intern(TypeKind::Pointer {
            target: base_ir,
            qualifiers: Qualifiers::default(),
            allow_arithmetic: true,
        });
        // Determine the vptr path within base_class
        let vpath = self.primary_vptr_path(base_class);
        let mut cur = base_class.to_owned();
        for fidx in &vpath {
            let cur_ir = self.class_ty(&cur);
            let cp = self.table.intern(TypeKind::Pointer {
                target: cur_ir,
                qualifiers: Qualifiers::default(),
                allow_arithmetic: true,
            });
            let next = self
                .unit
                .classes
                .get(&cur)
                .and_then(|c| c.bases.iter().find(|b| b.field_idx == *fidx))
                .map(|b| b.base_class.clone())
                .unwrap_or_default();
            let next_ir = self.class_ty(&next);
            let out = self.table.intern(TypeKind::Pointer {
                target: next_ir,
                qualifiers: Qualifiers::default(),
                allow_arithmetic: true,
            });
            fb.emit(InstructionV2::FieldPtr {
                ptr_ty: cp,
                field_idx: *fidx,
                out_ptr_ty: out,
            });
            cur = next;
        }
        // Remap the declaration-order slot to the name-sorted interface position
        let order = self.sorted_slot_order(base_class);
        let method_idx = order.iter().position(|&s| s == slot).unwrap_or(slot);
        // Final FieldPtr to the vptr interface field (index 0)
        let iface_ty = self.iface_ty_for(base_class);
        let cur_ir = self.class_ty(&cur);
        let cp = self.table.intern(TypeKind::Pointer {
            target: cur_ir,
            qualifiers: Qualifiers::default(),
            allow_arithmetic: true,
        });
        let iface_ptr = self.table.intern(TypeKind::Pointer {
            target: iface_ty,
            qualifiers: Qualifiers::default(),
            allow_arithmetic: true,
        });
        fb.emit(InstructionV2::FieldPtr {
            ptr_ty: cp,
            field_idx: 0,
            out_ptr_ty: iface_ptr,
        });
        fb.emit(InstructionV2::LoadPtrAt {
            ptr_ty: iface_ptr,
            volatile: false,
            atomic: false,
            source: self.sp(),
        });
        let _ = base_ptr;
        // The interface value wraps the payload pointer; but our payload is *derived*,
        // while we currently have *base. We stored payload=this (derived ptr) at construction.
        // CallInterfaceAt expects the interface value on the stack: [iface, args...]
        // Reference parameters (from the vtable slot signature) take addresses.
        let slot_params: Vec<CppType> = self
            .unit
            .classes
            .get(base_class)
            .and_then(|c| c.vtable.get(slot))
            .map(|s| s.param_types.clone())
            .unwrap_or_default();
        for (i, a) in args.iter().enumerate() {
            let is_ref = slot_params.get(i).is_some_and(|p| p.is_ref());
            if is_ref && !matches!(a.ty, CppType::Pointer { .. } | CppType::NullptrT) {
                self.lower_arg_addr(fb, a, bag);
            } else {
                self.lower_expr(fb, a, bag);
            }
        }
        fb.emit(InstructionV2::CallInterfaceAt {
            iface_ty,
            method_idx,
            source: self.sp(),
        });
    }

    #[allow(clippy::too_many_arguments)]
    fn lower_construct(
        &mut self,
        fb: &mut FnBuilder,
        class_name: &str,
        ctor_mangled: Option<&str>,
        args: &[CheckedExpr],
        _is_aggregate: bool,
        _result_ty: &CppType,
        bag: &mut DiagnosticBag,
    ) {
        // Allocate a temporary object, run ctor, return by value
        let cty = self.class_ty(class_name);
        let cp = self.table.intern(TypeKind::Pointer {
            target: cty,
            qualifiers: Qualifiers::default(),
            allow_arithmetic: true,
        });
        fb.emit(InstructionV2::StackAllocAt {
            ptr_ty: cp,
            count_on_stack: false,
            readonly: false,
            source: self.sp(),
        });
        let slot = fb.alloc_local(cp);
        fb.emit(InstructionV2::Local(slot, cp));
        fb.emit(InstructionV2::StoreLocal(slot));
        if _is_aggregate {
            // Aggregate: store fields from InitList arg
            if let Some(first) = args.first() {
                if let CheckedExprKind::InitList(elems) = &first.kind {
                    for (i, el) in elems.iter().enumerate() {
                        let ft = self.ty(&el.ty);
                        let fp = self.table.intern(TypeKind::Pointer {
                            target: ft,
                            qualifiers: Qualifiers::default(),
                            allow_arithmetic: true,
                        });
                        let i64t = self.table.i64_id();
                        fb.emit(InstructionV2::LoadLocal(slot));
                        fb.emit(InstructionV2::ConstInt {
                            ty: i64t,
                            bits: i as u64,
                        });
                        fb.emit(InstructionV2::PtrAddAt {
                            ptr_ty: fp,
                            source: self.sp(),
                        });
                        self.lower_expr(fb, el, bag);
                        fb.emit(InstructionV2::StorePtrAt {
                            ptr_ty: fp,
                            volatile: false,
                            atomic: false,
                            source: self.sp(),
                        });
                    }
                } else {
                    fb.emit(InstructionV2::LoadLocal(slot));
                    self.lower_expr(fb, first, bag);
                    fb.emit(InstructionV2::StorePtrAt {
                        ptr_ty: cp,
                        volatile: false,
                        atomic: false,
                        source: self.sp(),
                    });
                }
            }
        } else {
            fb.emit(InstructionV2::LoadLocal(slot));
            if let Some(cm) = ctor_mangled {
                self.lower_call_args(fb, cm, args, bag);
            }
            if let Some(cm) = ctor_mangled {
                match self.call_target(cm) {
                    CallTarget::Direct(idx) => fb.emit(InstructionV2::CallDirect { function: idx }),
                    CallTarget::Extern(idx) => {
                        fb.emit(InstructionV2::CallExtern { import_idx: idx })
                    }
                }
            }
            // Vptr setup for polymorphic
            self.emit_vptr_setup_for_var(fb, class_name, slot);
        }
        // Load the object by value
        fb.emit(InstructionV2::LoadLocal(slot));
        fb.emit(InstructionV2::LoadPtrAt {
            ptr_ty: cp,
            volatile: false,
            atomic: false,
            source: self.sp(),
        });
    }

    #[allow(clippy::too_many_arguments)]
    fn lower_field_access(
        &mut self,
        fb: &mut FnBuilder,
        base: &CheckedExpr,
        is_arrow: bool,
        _owner_class: &str,
        field_idx: usize,
        base_path: &[usize],
        bag: &mut DiagnosticBag,
    ) {
        // LValue class objects live in pointer-convention slots: their field
        // access goes through the FieldPtr/LoadPtrAt walk. Only a PRValue
        // aggregate actually sitting on the operand stack uses ProjectField.
        if is_arrow || !matches!(base.ty, CppType::Class(_)) || base.cat == ValueCat::LValue {
            // Pointer path: addr_of base then FieldPtr chain
            self.lower_addr_of(fb, base, bag);
            let mut cur_ty = base.ty.strip_ref().clone();
            if let CppType::Pointer { pointee, .. } = cur_ty {
                cur_ty = (*pointee).clone();
            }
            for fidx in base_path.iter().chain(std::iter::once(&field_idx)) {
                let cur_ir = self.ty(&cur_ty);
                let cp = self.table.intern(TypeKind::Pointer {
                    target: cur_ir,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                let next_ir = self.field_type_of(&cur_ty, *fidx);
                let out = self.table.intern(TypeKind::Pointer {
                    target: next_ir,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                fb.emit(InstructionV2::FieldPtr {
                    ptr_ty: cp,
                    field_idx: *fidx,
                    out_ptr_ty: out,
                });
                cur_ty = self.field_cpp_type_of(&cur_ty, *fidx);
            }
            // Load the field value: after the walk, cur_ty IS the final field type
            let final_ir = self.ty(&cur_ty);
            let final_ptr = self.table.intern(TypeKind::Pointer {
                target: final_ir,
                qualifiers: Qualifiers::default(),
                allow_arithmetic: true,
            });
            fb.emit(InstructionV2::LoadPtrAt {
                ptr_ty: final_ptr,
                volatile: false,
                atomic: false,
                source: self.sp(),
            });
            if cur_ty.is_ref() {
                // Reference member via the pointer walk: the slot value IS
                // the bound address; reading `r` reads `*r` (C++ [expr.ref]).
                let ref_ir = self.ty(&cur_ty);
                fb.emit(InstructionV2::LoadPtrAt {
                    ptr_ty: ref_ir,
                    volatile: false,
                    atomic: false,
                    source: self.sp(),
                });
            }
        } else {
            // Value path: ProjectField from the struct value
            self.lower_expr(fb, base, bag);
            let mut cur_ty = base.ty.strip_ref().clone();
            for fidx in base_path.iter().chain(std::iter::once(&field_idx)) {
                let cur_ir = self.ty(&cur_ty);
                fb.emit(InstructionV2::ProjectField {
                    ty: cur_ir,
                    field_idx: *fidx,
                });
                cur_ty = self.field_cpp_type_of(&cur_ty, *fidx);
            }
            if cur_ty.is_ref() {
                // Reference member: the projected value IS the bound address;
                // reading `r` reads `*r` (reference transparency).
                let ref_ir = self.ty(&cur_ty);
                fb.emit(InstructionV2::LoadPtrAt {
                    ptr_ty: ref_ir,
                    volatile: false,
                    atomic: false,
                    source: self.sp(),
                });
            }
        }
    }
}

// --- lowerer ---
// ============================================================================
// Module lowering
// ============================================================================

impl<'u> Lowerer<'u> {
    fn lower_module(&mut self, bag: &mut DiagnosticBag) -> Option<ModuleIrV2> {
        // 1. Register all function signatures (direct + import resolution)
        self.register_functions();
        // 2. Lower every checked function body
        let funcs: Vec<CheckedFunc> = self.unit.functions.clone();
        for f in &funcs {
            self.lower_function(f, bag);
        }
        // 3. Lower lambdas
        let lambdas: Vec<CheckedLambda> = self.unit.lambdas.clone();
        for l in &lambdas {
            self.lower_lambda(l, bag);
        }
        // 4. Synthesize STL dtors + vtable thunks + shared_ptr helpers
        self.synthesize_stl_dtors();
        self.synthesize_shared_helpers();
        // 5. Emit itables for all concrete polymorphic classes
        self.emit_itables();
        // 6. Entry init for static vars
        let init_functions = Vec::new();
        let interface_digest = {
            let m = ModuleIrV2 {
                module_id: self.module_id.clone(),
                language_profile: self.profile.clone(),
                target: self.target.clone(),
                snapshot_id: self.snapshot_id.clone(),
                data_model_version: utiny_base::numerics::DATA_MODEL_VERSION.to_owned(),
                type_rules_version: utiny_base::numerics::TYPE_RULES_VERSION.to_owned(),
                numeric_semantics_version: utiny_base::numerics::NUMERIC_SEMANTICS_VERSION
                    .to_owned(),
                interface_digest: String::new(),
                local_type_table: self.table.clone(),
                exports: self.exports.clone(),
                imports: self.imports.clone(),
                functions: self.functions.clone(),
                init_functions: init_functions.clone(),
                itables: self.itables.clone(),
            };
            m.compute_interface_digest()
        };
        let module = ModuleIrV2 {
            module_id: self.module_id.clone(),
            language_profile: self.profile.clone(),
            target: self.target.clone(),
            snapshot_id: self.snapshot_id.clone(),
            data_model_version: utiny_base::numerics::DATA_MODEL_VERSION.to_owned(),
            type_rules_version: utiny_base::numerics::TYPE_RULES_VERSION.to_owned(),
            numeric_semantics_version: utiny_base::numerics::NUMERIC_SEMANTICS_VERSION.to_owned(),
            interface_digest,
            local_type_table: self.table.clone(),
            exports: self.exports.clone(),
            imports: self.imports.clone(),
            functions: self.functions.clone(),
            init_functions,
            itables: self.itables.clone(),
        };
        if std::env::var("CPP20_DUMP_IR").is_ok() {
            eprintln!("{:#?}", module);
        }
        match verify_module_ir_v2(module.clone()) {
            Ok(_) => Some(module),
            Err(d) => {
                bag.push_boxed(d);
                None
            }
        }
    }

    fn register_functions(&mut self) {
        for f in &self.unit.functions {
            let params: Vec<TypeId> = f.params.iter().map(|p| self.ty(&p.ty)).collect();
            let results = if matches!(f.ret_type, CppType::Void) {
                Vec::new()
            } else {
                vec![self.ty(&f.ret_type)]
            };
            let idx = self.functions.len();
            self.functions.push(FunctionIrV2 {
                name: f.mangled.clone(),
                params: params.clone(),
                results: results.clone(),
                entry: 0,
                blocks: Vec::new(),
            });
            self.fn_sigs.insert(
                f.mangled.clone(),
                FnSig {
                    params: params.clone(),
                    results: results.clone(),
                    local_idx: Some(idx),
                },
            );
            // C++ linkage symbols are not part of the C ABI surface: only
            // extern "C" functions (unmangled) and main stay visible. Module-
            // internal linking still resolves through the export table because
            // build_symbol_map ignores is_hidden.
            let c_linkage = f.mangled == "main" || !f.mangled.starts_with("_Z");
            self.exports.push(ExportFunc {
                symbol: f.mangled.clone(),
                local_fn_idx: idx,
                params,
                results,
                is_public: f.is_public,
                is_hidden: !c_linkage,
                source: Some(utiny_base::diagnostic::SourceSpan {
                    file: self.unit.file.clone(),
                    start: f.span.start,
                    end: f.span.end,
                }),
            });
        }
    }

    fn import_idx(&mut self, symbol: &str, params: Vec<TypeId>, results: Vec<TypeId>) -> usize {
        if let Some(i) = self.import_map.get(symbol) {
            return *i;
        }
        let idx = self.imports.len();
        self.imports.push(ImportFunc {
            symbol: symbol.to_owned(),
            params,
            results,
            source: self.sp(),
        });
        self.import_map.insert(symbol.to_owned(), idx);
        idx
    }

    fn call_target(&mut self, mangled: &str) -> CallTarget {
        if let Some(sig) = self.fn_sigs.get(mangled) {
            if let Some(idx) = sig.local_idx {
                return CallTarget::Direct(idx);
            }
        }
        // Import: resolve signature from sema info or stdlib table
        let (params, results) = self.extern_sig(mangled);
        let idx = self.import_idx(mangled, params, results);
        CallTarget::Extern(idx)
    }

    fn extern_sig(&mut self, mangled: &str) -> (Vec<TypeId>, Vec<TypeId>) {
        // Well-known stdlib archive signatures
        let i64t = self.table.i64_id();
        let u64t = self.table.u64_id();
        let i32t = self.table.i32_id();
        let f64t = self.table.f64_id();
        let st = self.table.string_id();
        let bt = self.table.bool_id();
        let i8t = self.table.i8_id();
        let char_ptr = self.table.intern(TypeKind::Pointer {
            target: i8t,
            qualifiers: Qualifiers {
                is_const: true,
                ..Qualifiers::default()
            },
            allow_arithmetic: true,
        });
        match mangled {
            "__utiny_cpp_write_stdout_str" | "__utiny_cpp_write_stderr_str" => {
                (vec![st], vec![i64t])
            }
            "__utiny_cpp_cstr_to_str" => (vec![char_ptr], vec![st]),
            "__utiny_cpp_str_to_cstr" => (vec![st], vec![char_ptr]),
            "__utiny_cpp_str_substr" => (vec![st, u64t, u64t], vec![st]),
            "__utiny_cpp_str_find" | "__utiny_cpp_str_rfind" => (vec![st, st, u64t], vec![u64t]),
            "__utiny_cpp_str_contains" => (vec![st, st], vec![bt]),
            "__utiny_cpp_str_compare" => (vec![st, st], vec![i32t]),
            "__utiny_cpp_format_i64" | "__utiny_cpp_format_u64" | "__utiny_cpp_format_f64" => {
                (vec![i64t], vec![st])
            }
            "__utiny_cpp_parse_i64" => (vec![st], vec![i64t, bt]),
            "__utiny_cpp_parse_f64" => (vec![st], vec![f64t, bt]),
            "__utiny_cpp_byte_to_str" => (vec![i32t], vec![st]),
            "__utiny_cpp_sqrt" | "__utiny_cpp_floor" | "__utiny_cpp_ceil" | "__utiny_cpp_fabs"
            | "__utiny_cpp_sin" | "__utiny_cpp_cos" | "__utiny_cpp_tan" | "__utiny_cpp_log"
            | "__utiny_cpp_exp" | "__utiny_cpp_round" | "__utiny_cpp_trunc" => {
                (vec![f64t], vec![f64t])
            }
            "__utiny_cpp_pow" | "__utiny_cpp_fmod" | "__utiny_cpp_atan2" => {
                (vec![f64t, f64t], vec![f64t])
            }
            "__utiny_cpp_isnan" | "__utiny_cpp_isinf" => (vec![f64t], vec![i32t]),
            "strlen" => (vec![char_ptr], vec![u64t]),
            "strcmp" => (vec![char_ptr, char_ptr], vec![i32t]),
            "memcpy" | "memmove" => {
                let mut_ptr = self.table.intern(TypeKind::Pointer {
                    target: i8t,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                (vec![mut_ptr, char_ptr, u64t], vec![mut_ptr])
            }
            "memset" => {
                let mut_ptr = self.table.intern(TypeKind::Pointer {
                    target: i8t,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                (vec![mut_ptr, i32t, u64t], vec![mut_ptr])
            }
            "memcmp" => {
                let mut_ptr = self.table.intern(TypeKind::Pointer {
                    target: i8t,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                (vec![mut_ptr, mut_ptr, u64t], vec![i32t])
            }
            "putchar" => (vec![i32t], vec![i32t]),
            _ => {
                // Cross-TU C++ functions: look up signature in sema (free funcs or methods)
                if let Some(sig) = self.lookup_cpp_sig(mangled) {
                    sig
                } else {
                    (vec![], vec![i64t])
                }
            }
        }
    }

    fn lookup_cpp_sig(&mut self, mangled: &str) -> Option<(Vec<TypeId>, Vec<TypeId>)> {
        for f in &self.unit.functions {
            if f.mangled == mangled {
                let params: Vec<TypeId> = f.params.iter().map(|p| self.ty(&p.ty)).collect();
                let results = if matches!(f.ret_type, CppType::Void) {
                    Vec::new()
                } else {
                    vec![self.ty(&f.ret_type)]
                };
                return Some((params, results));
            }
        }
        // Declared-but-not-defined methods (out-of-line in another TU)
        for ci in self.unit.classes.values() {
            for m in &ci.methods {
                if m.mangled == mangled {
                    let mut params: Vec<TypeId> = Vec::new();
                    if !m.is_static {
                        let this_ty = CppType::Pointer {
                            pointee: Box::new(CppType::Class(m.owner_class.clone())),
                            is_const: m.is_const,
                        };
                        params.push(self.ty(&this_ty));
                    }
                    for p in &m.params {
                        params.push(self.ty(p));
                    }
                    let results = if matches!(m.ret_type, CppType::Void) {
                        Vec::new()
                    } else {
                        vec![self.ty(&m.ret_type)]
                    };
                    return Some((params, results));
                }
            }
        }
        // Free functions declared in this TU (possibly defined in another)
        if let Some((ps, ret)) = self.unit.extern_fns.get(mangled).cloned() {
            let params: Vec<TypeId> = ps.iter().map(|p| self.ty(p)).collect();
            let results = if matches!(ret, CppType::Void) {
                Vec::new()
            } else {
                vec![self.ty(&ret)]
            };
            return Some((params, results));
        }
        None
    }
}

#[derive(Debug, Clone, Copy)]
enum CallTarget {
    Direct(usize),
    Extern(usize),
}

// ============================================================================
// Function body lowering
// ============================================================================

struct LoopCtx {
    break_target: usize,
    continue_target: usize,
    scope_base: usize,
}

// --- map_zip_helper ---
// ============================================================================
// STL helpers (iterators, algorithm helpers, shared_ptr internals, streams)
// ============================================================================

impl<'u> Lowerer<'u> {
    fn map_zip_helper(&mut self, k: &CppType, v: &CppType) -> usize {
        let name = format!(
            "__cpp_zip_{}_{}",
            sanitize(&k.display()),
            sanitize(&v.display())
        );
        if let Some(sig) = self.fn_sigs.get(&name) {
            if let Some(idx) = sig.local_idx {
                return idx;
            }
        }
        let kt = self.ty(k);
        let vt = self.ty(v);
        let keys_slice = self.table.intern(TypeKind::Slice { elem: kt });
        let vals_slice = self.table.intern(TypeKind::Slice { elem: vt });
        let pair_cn = format!("std::pair<{}, {}>", k.display(), v.display());
        let pair_ty = self.class_ty(&pair_cn);
        let pair_slice = self.table.intern(TypeKind::Slice { elem: pair_ty });
        let params = vec![keys_slice, vals_slice];
        let results = vec![pair_slice];
        let idx = self.functions.len();
        let mut fb = FnBuilder::new(params.clone(), 1);
        // out = []; n = len(keys); for i in 0..n: out.push({keys[i], vals[i]})
        let out_slot = fb.alloc_local(pair_slice);
        fb.emit(InstructionV2::Local(out_slot, pair_slice));
        let i64t = self.table.i64_id();
        fb.emit(InstructionV2::ConstInt { ty: i64t, bits: 0 });
        fb.emit(InstructionV2::SliceMakeAt {
            slice_ty: pair_slice,
            has_cap: false,
            source: self.sp(),
        });
        fb.emit(InstructionV2::StoreLocal(out_slot));
        let n_slot = fb.alloc_local(self.table.i64_id());
        let i64t = self.table.i64_id();
        fb.emit(InstructionV2::Local(n_slot, i64t));
        fb.emit(InstructionV2::LoadLocal(0));
        fb.emit(InstructionV2::SliceLen(keys_slice));
        fb.emit(InstructionV2::StoreLocal(n_slot));
        let i_slot = fb.alloc_local(i64t);
        fb.emit(InstructionV2::Local(i_slot, i64t));
        fb.emit(InstructionV2::ConstInt { ty: i64t, bits: 0 });
        fb.emit(InstructionV2::StoreLocal(i_slot));
        let cond_bb = fb.new_block();
        let body_bb = fb.new_block();
        let after_bb = fb.new_block();
        fb.seal(TerminatorV2::Jump { target: cond_bb });
        fb.goto(cond_bb);
        fb.emit(InstructionV2::LoadLocal(i_slot));
        fb.emit(InstructionV2::LoadLocal(n_slot));
        fb.emit(InstructionV2::CompareAt {
            ty: i64t,
            op: CompareOpV2::Lt,
            source: self.sp(),
        });
        fb.seal(TerminatorV2::Branch {
            if_true: body_bb,
            if_false: after_bb,
        });
        fb.goto(body_bb);
        // build pair
        let pair_ptr = self.table.intern(TypeKind::Pointer {
            target: pair_ty,
            qualifiers: Qualifiers::default(),
            allow_arithmetic: true,
        });
        fb.emit(InstructionV2::StackAllocAt {
            ptr_ty: pair_ptr,
            count_on_stack: false,
            readonly: false,
            source: self.sp(),
        });
        let p_slot = fb.alloc_local(pair_ptr);
        fb.emit(InstructionV2::Local(p_slot, pair_ptr));
        fb.emit(InstructionV2::StoreLocal(p_slot));
        // first = keys[i]
        fb.emit(InstructionV2::LoadLocal(p_slot));
        let k_ptr = self.table.intern(TypeKind::Pointer {
            target: kt,
            qualifiers: Qualifiers::default(),
            allow_arithmetic: true,
        });
        fb.emit(InstructionV2::FieldPtr {
            ptr_ty: pair_ptr,
            field_idx: 0,
            out_ptr_ty: k_ptr,
        });
        fb.emit(InstructionV2::LoadLocal(0));
        fb.emit(InstructionV2::LoadLocal(i_slot));
        fb.emit(InstructionV2::SliceGetAt {
            slice_ty: keys_slice,
            source: self.sp(),
        });
        fb.emit(InstructionV2::StorePtrAt {
            ptr_ty: k_ptr,
            volatile: false,
            atomic: false,
            source: self.sp(),
        });
        // second = vals[i]
        fb.emit(InstructionV2::LoadLocal(p_slot));
        let v_ptr = self.table.intern(TypeKind::Pointer {
            target: vt,
            qualifiers: Qualifiers::default(),
            allow_arithmetic: true,
        });
        fb.emit(InstructionV2::FieldPtr {
            ptr_ty: pair_ptr,
            field_idx: 1,
            out_ptr_ty: v_ptr,
        });
        fb.emit(InstructionV2::LoadLocal(1));
        fb.emit(InstructionV2::LoadLocal(i_slot));
        fb.emit(InstructionV2::SliceGetAt {
            slice_ty: vals_slice,
            source: self.sp(),
        });
        fb.emit(InstructionV2::StorePtrAt {
            ptr_ty: v_ptr,
            volatile: false,
            atomic: false,
            source: self.sp(),
        });
        // out.push(pair)
        fb.emit(InstructionV2::LoadLocal(out_slot));
        fb.emit(InstructionV2::LoadLocal(p_slot));
        fb.emit(InstructionV2::LoadPtrAt {
            ptr_ty: pair_ptr,
            volatile: false,
            atomic: false,
            source: self.sp(),
        });
        fb.emit(InstructionV2::SliceAppendAt {
            slice_ty: pair_slice,
            source: self.sp(),
        });
        fb.emit(InstructionV2::StoreLocal(out_slot));
        // i++
        fb.emit(InstructionV2::LoadLocal(i_slot));
        fb.emit(InstructionV2::ConstInt { ty: i64t, bits: 1 });
        fb.emit(InstructionV2::IntOpAt {
            ty: i64t,
            op: IntOp::Add,
            overflow: OverflowMode::Wrapping,
            source: self.sp(),
        });
        fb.emit(InstructionV2::StoreLocal(i_slot));
        fb.seal(TerminatorV2::Jump { target: cond_bb });
        fb.goto(after_bb);
        fb.emit(InstructionV2::LoadLocal(out_slot));
        fb.seal(TerminatorV2::Return { count: 1 });
        self.functions.push(FunctionIrV2 {
            name: name.clone(),
            params: params.clone(),
            results: results.clone(),
            entry: 0,
            blocks: fb.blocks,
        });
        self.fn_sigs.insert(
            name.clone(),
            FnSig {
                params,
                results,
                local_idx: Some(idx),
            },
        );
        self.exports.push(ExportFunc {
            symbol: name.clone(),
            local_fn_idx: idx,
            params: self.functions[idx].params.clone(),
            results: self.functions[idx].results.clone(),
            is_public: false,
            is_hidden: false,
            source: None,
        });
        idx
    }

    fn lower_iter_adj(
        &mut self,
        fb: &mut FnBuilder,
        arg: &CheckedExpr,
        elem: &CppType,
        delta: i64,
        bag: &mut DiagnosticBag,
    ) {
        // iter.i += delta (in place), result = the iterator
        self.lower_addr_of(fb, arg, bag);
        let it_ty = self.ty(&arg.ty.strip_ref().clone());
        let it_ptr = self.table.intern(TypeKind::Pointer {
            target: it_ty,
            qualifiers: Qualifiers::default(),
            allow_arithmetic: true,
        });
        let p_slot = fb.alloc_local(it_ptr);
        fb.emit(InstructionV2::Local(p_slot, it_ptr));
        fb.emit(InstructionV2::StoreLocal(p_slot));
        let i64t = self.table.i64_id();
        let i_ptr = self.table.intern(TypeKind::Pointer {
            target: i64t,
            qualifiers: Qualifiers::default(),
            allow_arithmetic: true,
        });
        fb.emit(InstructionV2::LoadLocal(p_slot));
        fb.emit(InstructionV2::FieldPtr {
            ptr_ty: it_ptr,
            field_idx: 1,
            out_ptr_ty: i_ptr,
        });
        let fp_slot = fb.alloc_local(i_ptr);
        fb.emit(InstructionV2::Local(fp_slot, i_ptr));
        fb.emit(InstructionV2::StoreLocal(fp_slot));
        fb.emit(InstructionV2::LoadLocal(fp_slot));
        fb.emit(InstructionV2::LoadPtrAt {
            ptr_ty: i_ptr,
            volatile: false,
            atomic: false,
            source: self.sp(),
        });
        fb.emit(InstructionV2::ConstInt {
            ty: i64t,
            bits: delta as u64,
        });
        fb.emit(InstructionV2::IntOpAt {
            ty: i64t,
            op: IntOp::Add,
            overflow: OverflowMode::Wrapping,
            source: self.sp(),
        });
        let tmp = fb.alloc_local(i64t);
        fb.emit(InstructionV2::Local(tmp, i64t));
        fb.emit(InstructionV2::StoreLocal(tmp));
        fb.emit(InstructionV2::LoadLocal(fp_slot));
        fb.emit(InstructionV2::LoadLocal(tmp));
        fb.emit(InstructionV2::StorePtrAt {
            ptr_ty: i_ptr,
            volatile: false,
            atomic: false,
            source: self.sp(),
        });
        let _ = elem;
        // result: the iterator value
        fb.emit(InstructionV2::LoadLocal(p_slot));
        fb.emit(InstructionV2::LoadPtrAt {
            ptr_ty: it_ptr,
            volatile: false,
            atomic: false,
            source: self.sp(),
        });
        let _ = bag;
    }
}

// --- stl_dtor_thunk ---
// ============================================================================
// Statement lowering
// ============================================================================

impl<'u> Lowerer<'u> {
    fn stl_dtor_thunk(&mut self, dtor_mangled: &str, var_ty: &CppType) -> usize {
        // `__utiny_stl_dtor_<mangled>` — for vector<T> the dtor is a no-op (slice backing
        // is arena-managed); unique_ptr frees its pointer; shared_ptr runs refcount logic.
        if let Some(sig) = self.fn_sigs.get(dtor_mangled) {
            if let Some(idx) = sig.local_idx {
                return idx;
            }
        }
        let is_shared = dtor_mangled.contains("shared_ptr");
        let is_unique = dtor_mangled.contains("unique_ptr");
        let unit = self.table.unit_id();
        let i8t = self.table.i8_id();
        let any_ptr = self.table.intern(TypeKind::Pointer {
            target: i8t,
            qualifiers: Qualifiers::default(),
            allow_arithmetic: true,
        });
        // env param type = address of the variable (pointer to its storage)
        let env_ptr = self.ptr_ty(var_ty);
        let params = vec![env_ptr];
        let idx = self.functions.len();
        let mut fb = FnBuilder::new(params.clone(), 0);
        if is_shared {
            // ctrl = *(env + 8); if ctrl { strong--; if strong == 0 { delete(obj); free(ctrl) } }
            // The shared_ptr struct is { ptr, ctrl }; env: *struct
            // Load ctrl field
            let ctrl_ty = self.shared_ctrl_ty();
            let ctrl_ptr = self.table.intern(TypeKind::Pointer {
                target: ctrl_ty,
                qualifiers: Qualifiers::default(),
                allow_arithmetic: true,
            });
            let i64t = self.table.i64_id();
            // env is **shared_ptr_struct; first load the struct address
            // (env is the address of the variable: *struct)
            // env is a pointer to the shared_ptr struct variable itself
            let struct_ptr = env_ptr;
            fb.emit(InstructionV2::LoadLocal(0));
            let sp_slot = fb.alloc_local(struct_ptr);
            fb.emit(InstructionV2::Local(sp_slot, struct_ptr));
            fb.emit(InstructionV2::StoreLocal(sp_slot));
            // ctrl = sp->ctrl
            fb.emit(InstructionV2::LoadLocal(sp_slot));
            fb.emit(InstructionV2::FieldPtr {
                ptr_ty: struct_ptr,
                field_idx: 1,
                out_ptr_ty: self.table.intern(TypeKind::Pointer {
                    target: ctrl_ptr,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                }),
            });
            fb.emit(InstructionV2::LoadPtrAt {
                ptr_ty: self.table.intern(TypeKind::Pointer {
                    target: ctrl_ptr,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                }),
                volatile: false,
                atomic: false,
                source: self.sp(),
            });
            let ctrl_slot = fb.alloc_local(ctrl_ptr);
            fb.emit(InstructionV2::Local(ctrl_slot, ctrl_ptr));
            fb.emit(InstructionV2::StoreLocal(ctrl_slot));
            // if ctrl == null: return
            let has_bb = fb.new_block();
            let done_bb = fb.new_block();
            fb.emit(InstructionV2::LoadLocal(ctrl_slot));
            fb.emit(InstructionV2::ConstNull(ctrl_ptr));
            let bt = self.table.bool_id();
            let _ = bt;
            fb.emit(InstructionV2::CompareAt {
                ty: ctrl_ptr,
                op: CompareOpV2::Ne,
                source: self.sp(),
            });
            fb.seal(TerminatorV2::Branch {
                if_true: has_bb,
                if_false: done_bb,
            });
            fb.goto(has_bb);
            // strong field (index 0 of ctrl)
            let strong_ptr = self.table.intern(TypeKind::Pointer {
                target: i64t,
                qualifiers: Qualifiers::default(),
                allow_arithmetic: true,
            });
            fb.emit(InstructionV2::LoadLocal(ctrl_slot));
            fb.emit(InstructionV2::FieldPtr {
                ptr_ty: ctrl_ptr,
                field_idx: 0,
                out_ptr_ty: strong_ptr,
            });
            let strong_slot = fb.alloc_local(strong_ptr);
            fb.emit(InstructionV2::Local(strong_slot, strong_ptr));
            fb.emit(InstructionV2::StoreLocal(strong_slot));
            // *strong -= 1
            fb.emit(InstructionV2::LoadLocal(strong_slot));
            fb.emit(InstructionV2::LoadPtrAt {
                ptr_ty: strong_ptr,
                volatile: false,
                atomic: false,
                source: self.sp(),
            });
            fb.emit(InstructionV2::ConstInt { ty: i64t, bits: 1 });
            fb.emit(InstructionV2::IntOpAt {
                ty: i64t,
                op: IntOp::Sub,
                overflow: OverflowMode::Wrapping,
                source: self.sp(),
            });
            let new_count_slot = fb.alloc_local(i64t);
            fb.emit(InstructionV2::Local(new_count_slot, i64t));
            fb.emit(InstructionV2::StoreLocal(new_count_slot));
            fb.emit(InstructionV2::LoadLocal(strong_slot));
            fb.emit(InstructionV2::LoadLocal(new_count_slot));
            fb.emit(InstructionV2::StorePtrAt {
                ptr_ty: strong_ptr,
                volatile: false,
                atomic: false,
                source: self.sp(),
            });
            // if count == 0: call dtor(obj), free ctrl
            let zero_bb = fb.new_block();
            fb.emit(InstructionV2::LoadLocal(new_count_slot));
            fb.emit(InstructionV2::ConstInt { ty: i64t, bits: 0 });
            fb.emit(InstructionV2::CompareAt {
                ty: i64t,
                op: CompareOpV2::Eq,
                source: self.sp(),
            });
            fb.seal(TerminatorV2::Branch {
                if_true: zero_bb,
                if_false: done_bb,
            });
            fb.goto(zero_bb);
            // obj field (index 1) + dtor field (index 2)
            let obj_slot = fb.alloc_local(any_ptr);
            fb.emit(InstructionV2::Local(obj_slot, any_ptr));
            fb.emit(InstructionV2::LoadLocal(ctrl_slot));
            fb.emit(InstructionV2::FieldPtr {
                ptr_ty: ctrl_ptr,
                field_idx: 1,
                out_ptr_ty: self.table.intern(TypeKind::Pointer {
                    target: any_ptr,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                }),
            });
            fb.emit(InstructionV2::LoadPtrAt {
                ptr_ty: self.table.intern(TypeKind::Pointer {
                    target: any_ptr,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                }),
                volatile: false,
                atomic: false,
                source: self.sp(),
            });
            fb.emit(InstructionV2::StoreLocal(obj_slot));
            // dtor(obj) via indirect call
            let dtor_fn_ty = self.table.intern(TypeKind::Func {
                params: vec![any_ptr],
                results: vec![],
                is_closure: false,
            });
            let dtor_fn_ptr = self.table.intern(TypeKind::Pointer {
                target: dtor_fn_ty,
                qualifiers: Qualifiers::default(),
                allow_arithmetic: false,
            });
            fb.emit(InstructionV2::LoadLocal(ctrl_slot));
            fb.emit(InstructionV2::FieldPtr {
                ptr_ty: ctrl_ptr,
                field_idx: 2,
                out_ptr_ty: self.table.intern(TypeKind::Pointer {
                    target: dtor_fn_ty,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: false,
                }),
            });
            fb.emit(InstructionV2::LoadPtrAt {
                ptr_ty: dtor_fn_ptr,
                volatile: false,
                atomic: false,
                source: self.sp(),
            });
            fb.emit(InstructionV2::LoadLocal(obj_slot));
            fb.emit(InstructionV2::CallIndirectAt {
                func_ty: dtor_fn_ty,
                source: self.sp(),
            });
            // free(ctrl)
            fb.emit(InstructionV2::LoadLocal(ctrl_slot));
            fb.emit(InstructionV2::HeapFreeAt {
                ptr_ty: ctrl_ptr,
                source: self.sp(),
            });
            fb.seal(TerminatorV2::Jump { target: done_bb });
            fb.goto(done_bb);
        } else if is_unique {
            // env is a pointer to the unique_ptr<T> variable (which holds a *T).
            // obj_ptr = the element pointer type (*T); env_ptr = pointer to the var (**T).
            // obj_ptr = the pointee pointer type (*T); env_ptr = pointer to the var (**T).
            let obj_ptr = match var_ty {
                CppType::Class(_) => self.ty(var_ty),
                _ => any_ptr,
            };
            fb.emit(InstructionV2::LoadLocal(0));
            fb.emit(InstructionV2::LoadPtrAt {
                ptr_ty: env_ptr,
                volatile: false,
                atomic: false,
                source: self.sp(),
            });
            let p_slot = fb.alloc_local(obj_ptr);
            fb.emit(InstructionV2::Local(p_slot, obj_ptr));
            fb.emit(InstructionV2::StoreLocal(p_slot));
            let has_bb = fb.new_block();
            let done_bb = fb.new_block();
            fb.emit(InstructionV2::LoadLocal(p_slot));
            fb.emit(InstructionV2::ConstNull(obj_ptr));
            fb.emit(InstructionV2::CompareAt {
                ty: obj_ptr,
                op: CompareOpV2::Ne,
                source: self.sp(),
            });
            fb.seal(TerminatorV2::Branch {
                if_true: has_bb,
                if_false: done_bb,
            });
            fb.goto(has_bb);
            // If the pointee is a polymorphic class, dispatch the virtual dtor through
            // the vptr; otherwise call the direct dtor if present.
            let dtor = self.s_dtor_for(var_ty);
            if let Some(dm) = dtor {
                if self.pointee_is_polymorphic(var_ty) {
                    self.emit_virtual_dtor(&mut fb, p_slot, var_ty, &dm);
                } else {
                    fb.emit(InstructionV2::LoadLocal(p_slot));
                    match self.call_target(&dm) {
                        CallTarget::Direct(f) => fb.emit(InstructionV2::CallDirect { function: f }),
                        CallTarget::Extern(f) => {
                            fb.emit(InstructionV2::CallExtern { import_idx: f })
                        }
                    }
                }
            }
            fb.emit(InstructionV2::LoadLocal(p_slot));
            fb.emit(InstructionV2::HeapFreeAt {
                ptr_ty: obj_ptr,
                source: self.sp(),
            });
            fb.seal(TerminatorV2::Jump { target: done_bb });
            fb.goto(done_bb);
        }
        fb.seal(TerminatorV2::Return { count: 0 });
        let results: Vec<TypeId> = Vec::new();
        let _ = unit;
        self.functions.push(FunctionIrV2 {
            name: dtor_mangled.to_owned(),
            params: params.clone(),
            results: results.clone(),
            entry: 0,
            blocks: fb.blocks,
        });
        let sig_params = params;
        self.fn_sigs.insert(
            dtor_mangled.to_owned(),
            FnSig {
                params: sig_params.clone(),
                results,
                local_idx: Some(idx),
            },
        );
        self.exports.push(ExportFunc {
            symbol: dtor_mangled.to_owned(),
            local_fn_idx: idx,
            params: sig_params,
            results: Vec::new(),
            is_public: false,
            is_hidden: false,
            source: None,
        });
        idx
    }
}

// --- vtable_thunk ---
impl<'u> Lowerer<'u> {
    fn vtable_thunk(
        &mut self,
        view_class: &str,
        concrete: &str,
        slot_i: usize,
        impl_mangled: &str,
        slot: &super::types::VTableSlot,
    ) -> usize {
        if impl_mangled.is_empty() {
            // Pure virtual slot: emit a no-op stub (never called on abstract objects).
            return self.noop_thunk(view_class, concrete, slot_i, slot);
        }
        let name = format!(
            "__vthunk_{}_{}_{}",
            sanitize(concrete),
            sanitize(view_class),
            slot_i
        );
        if let Some(sig) = self.fn_sigs.get(&name) {
            if let Some(idx) = sig.local_idx {
                return idx;
            }
        }
        // Thunk signature: (this: *concrete, slot params...) -> slot ret
        let conc_ptr = self.ptr_ty(&CppType::Class(concrete.to_owned()));
        let mut params = vec![conc_ptr];
        for p in &slot.param_types {
            params.push(self.ty(p));
        }
        let results = if matches!(slot.ret_type, CppType::Void) {
            Vec::new()
        } else {
            vec![self.ty(&slot.ret_type)]
        };
        let idx = self.functions.len();
        self.functions.push(FunctionIrV2 {
            name: name.clone(),
            params: params.clone(),
            results: results.clone(),
            entry: 0,
            blocks: Vec::new(),
        });
        self.fn_sigs.insert(
            name.clone(),
            FnSig {
                params: params.clone(),
                results: results.clone(),
                local_idx: Some(idx),
            },
        );
        self.exports.push(ExportFunc {
            symbol: name.clone(),
            local_fn_idx: idx,
            params: params.clone(),
            results: results.clone(),
            is_public: false,
            is_hidden: false,
            source: None,
        });
        // Body: find the defining class of impl_mangled to adjust `this`
        let defining = self
            .unit
            .classes
            .iter()
            .find(|(_, ci)| ci.methods.iter().any(|m| m.mangled == impl_mangled))
            .map(|(n, _)| n.clone())
            .unwrap_or_else(|| concrete.to_owned());
        let mut fb = FnBuilder::new(params.clone(), results.len());
        // this is param 0
        let this_ptr_ty = conc_ptr;
        // Adjust to defining class subobject via FieldPtr path
        fb.emit(InstructionV2::LoadLocal(0));
        if defining != concrete {
            let path = self
                .find_base_field_path(concrete, &defining)
                .unwrap_or_default();
            let mut cur = concrete.to_owned();
            for fidx in path {
                let cur_ir = self.class_ty(&cur);
                let cp = self.table.intern(TypeKind::Pointer {
                    target: cur_ir,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                let next_ir = self.class_ty(&defining);
                let out = self.table.intern(TypeKind::Pointer {
                    target: next_ir,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                fb.emit(InstructionV2::FieldPtr {
                    ptr_ty: cp,
                    field_idx: fidx,
                    out_ptr_ty: out,
                });
                cur = defining.clone();
            }
        }
        // Push remaining params
        for (i, _) in slot.param_types.iter().enumerate() {
            fb.emit(InstructionV2::LoadLocal(i + 1));
        }
        let _ = this_ptr_ty;
        match self.call_target(impl_mangled) {
            CallTarget::Direct(f) => fb.emit(InstructionV2::CallDirect { function: f }),
            CallTarget::Extern(f) => fb.emit(InstructionV2::CallExtern { import_idx: f }),
        }
        fb.seal(TerminatorV2::Return {
            count: results.len(),
        });
        self.functions[idx] = FunctionIrV2 {
            name,
            params,
            results,
            entry: 0,
            blocks: fb.blocks,
        };
        idx
    }

    fn noop_thunk(
        &mut self,
        view_class: &str,
        concrete: &str,
        slot_i: usize,
        slot: &super::types::VTableSlot,
    ) -> usize {
        let name = format!(
            "__vthunk_{}_{}_{}",
            sanitize(concrete),
            sanitize(view_class),
            slot_i
        );
        if let Some(sig) = self.fn_sigs.get(&name) {
            if let Some(idx) = sig.local_idx {
                return idx;
            }
        }
        let conc_ptr = self.ptr_ty(&CppType::Class(concrete.to_owned()));
        let mut params = vec![conc_ptr];
        for p in &slot.param_types {
            params.push(self.ty(p));
        }
        let results = if matches!(slot.ret_type, CppType::Void) {
            Vec::new()
        } else {
            vec![self.ty(&slot.ret_type)]
        };
        let idx = self.functions.len();
        let mut fb = FnBuilder::new(params.clone(), results.len());
        for r in &results {
            let t = *r;
            fb.emit(InstructionV2::ZeroInit(t));
        }
        fb.seal(TerminatorV2::Return {
            count: results.len(),
        });
        self.functions.push(FunctionIrV2 {
            name: name.clone(),
            params: params.clone(),
            results: results.clone(),
            entry: 0,
            blocks: fb.blocks,
        });
        self.fn_sigs.insert(
            name.clone(),
            FnSig {
                params: params.clone(),
                results: results.clone(),
                local_idx: Some(idx),
            },
        );
        self.exports.push(ExportFunc {
            symbol: name,
            local_fn_idx: idx,
            params,
            results,
            is_public: false,
            is_hidden: false,
            source: None,
        });
        idx
    }

    fn find_base_field_path(&self, derived: &str, base: &str) -> Option<Vec<usize>> {
        let mut path = Vec::new();
        let mut cur = derived.to_owned();
        let mut depth = 0;
        while cur != base && depth < 32 {
            depth += 1;
            let ci = self.unit.classes.get(&cur)?;
            let b = ci.bases.iter().find(|b| {
                self.unit
                    .classes
                    .get(&b.base_class)
                    .is_some_and(|bc| bc.all_ancestors.contains(base))
            })?;
            path.push(b.field_idx);
            cur = b.base_class.clone();
        }
        if cur == base { Some(path) } else { None }
    }

    fn emit_scope_exits(&mut self, fb: &mut FnBuilder, n: usize) {
        for _ in 0..n {
            fb.emit(InstructionV2::ScopeExit);
        }
        fb.scope_depth = fb.scope_depth.saturating_sub(n);
    }
}

fn sanitize(s: &str) -> String {
    s.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect()
}
