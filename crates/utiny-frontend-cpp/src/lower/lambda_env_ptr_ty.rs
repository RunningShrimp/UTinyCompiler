use super::*;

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
            flex_member: None,
        });
        self.table.intern(TypeKind::Pointer {
            target: env_ty,
            qualifiers: Qualifiers::default(),
            allow_arithmetic: true,
        })
    }

    /// Closure func type visible to callers: (user params...) -> results,
    /// env excluded (the VM binds env into local 0 at indirect calls).
    pub(super) fn lambda_closure_ft(&mut self, l: &CheckedLambda) -> TypeId {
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

    pub(super) fn lambda_fn_idx(&mut self, id: usize, lam: Option<&CheckedLambda>) -> usize {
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
