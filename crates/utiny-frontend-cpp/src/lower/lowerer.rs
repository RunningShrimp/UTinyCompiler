use super::*;

// ============================================================================
// Module lowering
// ============================================================================

impl<'u> Lowerer<'u> {
    pub(super) fn lower_module(&mut self, bag: &mut DiagnosticBag) -> Option<ModuleIrV2> {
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
                data_model_version: utiny_core::numerics::DATA_MODEL_VERSION.to_owned(),
                type_rules_version: utiny_core::numerics::TYPE_RULES_VERSION.to_owned(),
                numeric_semantics_version: utiny_core::numerics::NUMERIC_SEMANTICS_VERSION
                    .to_owned(),
                interface_digest: String::new(),
                local_type_table: self.table.clone(),
                exports: self.exports.clone(),
                imports: self.imports.clone(),
                functions: self.functions.clone(),
                init_functions: init_functions.clone(),
                itables: self.itables.clone(),
                data_exports: Vec::new(),
                asm_units: Vec::new(),
            };
            m.compute_interface_digest()
        };
        let module = ModuleIrV2 {
            module_id: self.module_id.clone(),
            language_profile: self.profile.clone(),
            target: self.target.clone(),
            snapshot_id: self.snapshot_id.clone(),
            data_model_version: utiny_core::numerics::DATA_MODEL_VERSION.to_owned(),
            type_rules_version: utiny_core::numerics::TYPE_RULES_VERSION.to_owned(),
            numeric_semantics_version: utiny_core::numerics::NUMERIC_SEMANTICS_VERSION.to_owned(),
            interface_digest,
            local_type_table: self.table.clone(),
            exports: self.exports.clone(),
            imports: self.imports.clone(),
            functions: self.functions.clone(),
            init_functions,
            itables: self.itables.clone(),
            data_exports: Vec::new(),
            asm_units: Vec::new(),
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
                source: Some(utiny_core::diagnostic::SourceSpan {
                    file: self.unit.file.clone(),
                    start: f.span.start,
                    end: f.span.end,
                }),
            });
        }
    }

    pub(super) fn import_idx(
        &mut self,
        symbol: &str,
        params: Vec<TypeId>,
        results: Vec<TypeId>,
    ) -> usize {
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

    pub(super) fn call_target(&mut self, mangled: &str) -> CallTarget {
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

    pub(super) fn extern_sig(&mut self, mangled: &str) -> (Vec<TypeId>, Vec<TypeId>) {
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
pub(super) enum CallTarget {
    Direct(usize),
    Extern(usize),
}

// ============================================================================
// Function body lowering
// ============================================================================

pub(super) struct LoopCtx {
    pub(super) break_target: usize,
    pub(super) continue_target: usize,
    pub(super) scope_base: usize,
}
