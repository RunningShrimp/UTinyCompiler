use super::*;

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

pub(super) struct FnSig {
    #[allow(dead_code)]
    pub(super) results: Vec<TypeId>,
    pub(super) params: Vec<TypeId>,
    pub(super) local_idx: Option<usize>,
}

#[derive(Clone)]
pub(super) struct ClassLayout {
    /// (field_idx, TypeId) in IR field order; field 0 may be the vptr interface.
    #[allow(dead_code)]
    pub(super) fields: Vec<(usize, TypeId)>,
    pub(super) ir_ty: TypeId,
    /// vptr interface type per polymorphic subobject path (empty path = own vptr)
    pub(super) vptr_paths: Vec<(Vec<usize>, TypeId, String)>, // (path, iface_ty, view_class)
}

pub(super) struct Lowerer<'u> {
    pub(super) unit: &'u CheckedUnit,
    pub(super) module_id: String,
    pub(super) target: String,
    pub(super) snapshot_id: String,
    pub(super) profile: String,
    pub(super) table: TypeTable,
    pub(super) functions: Vec<FunctionIrV2>,
    pub(super) exports: Vec<ExportFunc>,
    pub(super) imports: Vec<ImportFunc>,
    pub(super) import_map: BTreeMap<String, usize>,
    pub(super) fn_sigs: BTreeMap<String, FnSig>,
    pub(super) itables: Vec<ITableDef>,
    pub(super) layouts: BTreeMap<String, ClassLayout>,
    /// Class layouts currently being expanded — cycle guard for types that
    /// reference their own class through fn-ptr params ([temp.local]).
    pub(super) building_classes: BTreeSet<String>,
    pub(super) iface_tys: BTreeMap<String, TypeId>,
    #[allow(dead_code)]
    generated_helpers: BTreeSet<String>,
    pub(super) lambda_fns: BTreeMap<usize, usize>,
    span_dummy: SourceSpan,
}

pub(super) const CLASS_PREFIX: &str = "cpp.class.";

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

    pub(super) fn sp(&self) -> SourceSpan {
        self.span_dummy.clone()
    }

    pub(super) fn nominal(&self, prefix: &str, name: &str) -> NominalId {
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
    pub(super) fn ty(&mut self, t: &CppType) -> TypeId {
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

    pub(super) fn ptr_ty(&mut self, t: &CppType) -> TypeId {
        let tgt = self.ty(t);
        self.table.intern(TypeKind::Pointer {
            target: tgt,
            qualifiers: Qualifiers::default(),
            allow_arithmetic: true,
        })
    }

    pub(super) fn const_char_ptr_ty(&mut self) -> TypeId {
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
