use super::*;

impl<'e, 'a> FuncCodegen<'e, 'a> {
    pub(super) fn fn_ref_name(&self, idx: usize) -> String {
        llvm_name(&self.em.llvm_fn_name(self.ir, idx))
    }

    pub(super) fn fn_ref_clo_name(&self, idx: usize) -> String {
        llvm_name(&format!("{}$clo", self.em.llvm_fn_name(self.ir, idx)))
    }

    // ------------------------------------------------------------- map helpers

    pub(super) fn map_kv_tys(&self, map_ty: TypeId) -> DiagnosticResult<(TypeId, TypeId)> {
        match self.ctx.kind(map_ty)? {
            TypeKind::Map { key, value } => Ok((*key, *value)),
            _ => unreachable!(),
        }
    }

    /// Returns `(kind, key_size, value_size)` for the rt_go map object.
    pub(super) fn map_kind_info(&self, map_ty: TypeId) -> DiagnosticResult<(i32, u64, u64)> {
        let (key_ty, val_ty) = self.map_kv_tys(map_ty)?;
        let kind = self.map_key_kind(key_ty)?;
        let ksize = self.ctx.size_of(key_ty).max(1);
        let vsize = self.ctx.size_of(val_ty).max(1);
        Ok((kind, ksize, vsize))
    }

    fn map_key_kind(&self, key_ty: TypeId) -> DiagnosticResult<i32> {
        let key_resolved = self.ctx.resolved(key_ty);
        match self.ctx.kind(key_resolved)? {
            TypeKind::Bool => Ok(0),
            TypeKind::Int { signed: true, .. } => Ok(1),
            TypeKind::Int { signed: false, .. }
            | TypeKind::Pointer { .. }
            | TypeKind::Chan { .. }
            | TypeKind::Rc { .. }
            | TypeKind::RefCell { .. } => Ok(2),
            TypeKind::Float { .. } => Ok(3),
            TypeKind::Complex { .. } => Ok(4),
            TypeKind::String => Ok(5),
            TypeKind::Enum { underlying, .. } => self.map_key_kind(*underlying),
            TypeKind::Array { .. } | TypeKind::Struct { .. } | TypeKind::Interface { .. } => Ok(6),
            other => Err(native_codegen_error(
                "E-NATIVE-UNSUPPORTED-TYPE",
                format!("map key type is not supported by the native ordered map: {other:?}"),
                "scalar, pointer/channel, string, array, struct, and interface map keys are supported",
            )),
        }
    }

    pub(super) fn build_slice_value(
        &mut self,
        _slice_ty: TypeId,
        ptr: &str,
        len: &str,
        cap: &str,
    ) -> DiagnosticResult<String> {
        let a = self.v();
        self.line(format!(
            "{a} = insertvalue {{ptr, i64, i64}} undef, ptr {ptr}, 0"
        ));
        let b = self.v();
        self.line(format!(
            "{b} = insertvalue {{ptr, i64, i64}} {a}, i64 {len}, 1"
        ));
        let c = self.v();
        self.line(format!(
            "{c} = insertvalue {{ptr, i64, i64}} {b}, i64 {cap}, 2"
        ));
        Ok(c)
    }

    // ------------------------------------------------------------- spawn helpers

    /// Packs spawn arguments into a heap block and returns `(arg_ptr, stub_llvm_text)`.
    pub(super) fn emit_spawn_stub_direct(
        &mut self,
        function: usize,
        args: &[(TypeId, String)],
    ) -> DiagnosticResult<(String, String)> {
        let callee = &self.ir.functions[function];
        let results = callee.results.clone();
        let ret = self.ctx.ret_ty(&results)?;
        let ret_decl = abi_cc::ret_decl(self.em.table, &results, &ret);
        let name = self.fn_ref_name(function);
        self.em.decl_malloc();
        // pack args: layout each at 8-byte aligned offsets, load back in the stub
        let argp = self.v();
        let total = (args.len().max(1) * 8) as u64;
        self.line(format!("{argp} = call ptr @malloc(i64 {total})"));
        let mut stub_body = String::new();
        for (i, (ty, val)) in args.iter().enumerate() {
            let lt = self.ctx.ty(*ty)?;
            let off = (i * 8) as u64;
            let gp = self.v();
            self.line(format!("{gp} = getelementptr i8, ptr {argp}, i64 {off}"));
            self.line(format!("store {lt} {val}, ptr {gp}, align 8"));
            let _ = writeln!(
                stub_body,
                "  %ap{off} = getelementptr i8, ptr %argp, i64 {off}"
            );
            let _ = writeln!(stub_body, "  %a{off} = load {lt}, ptr %ap{off}, align 8");
        }
        let call_args: Vec<String> = args
            .iter()
            .enumerate()
            .map(|(i, ty)| {
                let lt = self.ctx.ty(ty.0)?;
                Ok(format!(
                    "{} %a{}",
                    abi_cc::typed(self.em.table, ty.0, &lt),
                    i * 8
                ))
            })
            .collect::<DiagnosticResult<Vec<_>>>()?;
        let mut stub = String::new();
        let stub_name = stub_name_direct(function);
        let vis = self.em.fn_visibility("");
        let san = self.em.sanitizer_attr_suffix();
        let _ = writeln!(stub, "define {vis}void @\"{stub_name}\"(ptr %argp){san} {{");
        let _ = writeln!(stub, "entry:");
        stub.push_str(&stub_body);
        if results.is_empty() {
            let _ = writeln!(stub, "  call void {name}({})", call_args.join(", "));
        } else {
            let _ = writeln!(
                stub,
                "  %r = call {ret_decl} {name}({})",
                call_args.join(", ")
            );
        }
        let _ = writeln!(stub, "  ret void");
        let _ = writeln!(stub, "}}");
        Ok((argp, stub))
    }

    pub(super) fn emit_spawn_stub_indirect(
        &mut self,
        func_ty: TypeId,
        params: &[TypeId],
        is_closure: bool,
        args: &[(TypeId, String)],
        fval: &str,
    ) -> DiagnosticResult<(String, String)> {
        let results = match self.em.table.get(self.em.table.unwrap_named(func_ty)) {
            Some(TypeKind::Func { results, .. }) => results.clone(),
            _ => unreachable!(),
        };
        let ret = self.ctx.ret_ty(&results)?;
        let ret_decl = abi_cc::ret_decl(self.em.table, &results, &ret);
        self.em.decl_malloc();
        // pack {fn, env, args...}
        let argp = self.v();
        let total = ((args.len() + 2).max(1) * 8) as u64;
        self.line(format!("{argp} = call ptr @malloc(i64 {total})"));
        let (fnv, envv) = if is_closure {
            let f = self.v();
            self.line(format!("{f} = extractvalue {{ptr, ptr}} {fval}, 0"));
            let e = self.v();
            self.line(format!("{e} = extractvalue {{ptr, ptr}} {fval}, 1"));
            (f, e)
        } else {
            (fval.to_owned(), "null".to_owned())
        };
        self.line(format!("store ptr {fnv}, ptr {argp}, align 8"));
        let env_off = 8_u64;
        let egp = self.v();
        self.line(format!(
            "{egp} = getelementptr i8, ptr {argp}, i64 {env_off}"
        ));
        self.line(format!("store ptr {envv}, ptr {egp}, align 8"));
        let mut stub_body = String::new();
        let _ = writeln!(stub_body, "  %fn = load ptr, ptr %argp, align 8");
        let _ = writeln!(
            stub_body,
            "  %envp = getelementptr i8, ptr %argp, i64 {env_off}"
        );
        let _ = writeln!(stub_body, "  %env = load ptr, ptr %envp, align 8");
        for (i, (ty, val)) in args.iter().enumerate() {
            let lt = self.ctx.ty(*ty)?;
            let off = ((i + 2) * 8) as u64;
            let gp = self.v();
            self.line(format!("{gp} = getelementptr i8, ptr {argp}, i64 {off}"));
            self.line(format!("store {lt} {val}, ptr {gp}, align 8"));
            let _ = writeln!(
                stub_body,
                "  %ap{off} = getelementptr i8, ptr %argp, i64 {off}"
            );
            let _ = writeln!(stub_body, "  %a{off} = load {lt}, ptr %ap{off}, align 8");
        }
        let mut call_args: Vec<String> = Vec::new();
        if is_closure {
            call_args.push("ptr %env".to_owned());
        }
        for (i, ty) in args.iter().enumerate() {
            let lt = self.ctx.ty(ty.0)?;
            call_args.push(format!(
                "{} %a{}",
                abi_cc::typed(self.em.table, ty.0, &lt),
                (i + 2) * 8
            ));
        }
        let _ = params;
        let stub_id = self.em.spawn_stubs.len();
        let mut stub = String::new();
        let vis = self.em.fn_visibility("");
        let san = self.em.sanitizer_attr_suffix();
        let _ = writeln!(
            stub,
            "define {vis}void @\"__gostart_{stub_id}\"(ptr %argp){san} {{"
        );
        let _ = writeln!(stub, "entry:");
        stub.push_str(&stub_body);
        if results.is_empty() {
            let _ = writeln!(stub, "  call void %fn({})", call_args.join(", "));
        } else {
            let _ = writeln!(stub, "  %r = call {ret_decl} %fn({})", call_args.join(", "));
        }
        let _ = writeln!(stub, "  ret void");
        let _ = writeln!(stub, "}}");
        Ok((argp, stub))
    }
}
