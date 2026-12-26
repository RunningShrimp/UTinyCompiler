use super::*;

impl<'a> Emitter<'a> {
    // ------------------------------------------------------ dynamic call dispatch

    /// Emits `@utiny_dyn_call_dispatch(ptr callee, i64 argc, ptr argv) -> ptr`, a
    /// switch over every dynamically-reachable function index (`dyn_call_fns`).
    /// Each case unpacks the namespace/closure env (first param) plus the fixed
    /// DynValue arguments and tail-calls the concrete function (`CallDyn` parity).
    pub(super) fn emit_dyn_call_dispatch(
        &mut self,
        out: &mut String,
        ir: &ProgramIrV2,
    ) -> DiagnosticResult<()> {
        if self.dyn_call_fns.is_empty() {
            return Ok(());
        }
        self.rt("utiny_dyn_func_idx");
        self.rt("utiny_dyn_func_env");
        self.rt("utiny_dyn_func_has_env");
        self.decl("declare i32 @utiny_dyn_func_idx(ptr)".to_owned());
        self.decl("declare ptr @utiny_dyn_func_env(ptr)".to_owned());
        self.decl("declare i32 @utiny_dyn_func_has_env(ptr)".to_owned());
        self.decl("declare void @utiny_dyn_trap_bad_call() cold noreturn".to_owned());
        let vis = self.fn_visibility("");
        let _ = writeln!(
            out,
            "define {vis}ptr @utiny_dyn_call_dispatch(ptr %callee, i64 %argc, ptr %argv) {{"
        );
        let _ = writeln!(out, "entry:");
        let _ = writeln!(out, "  %idx = call i32 @utiny_dyn_func_idx(ptr %callee)");
        let _ = writeln!(out, "  %env = call ptr @utiny_dyn_func_env(ptr %callee)");
        let _ = writeln!(
            out,
            "  %has_env = call i32 @utiny_dyn_func_has_env(ptr %callee)"
        );
        let _ = writeln!(out, "  switch i32 %idx, label %trap [");
        let fns: Vec<usize> = self.dyn_call_fns.iter().copied().collect();
        for idx in &fns {
            let _ = writeln!(out, "    i32 {idx}, label %fn{idx}");
        }
        let _ = writeln!(out, "  ]");
        let _ = writeln!(out, "trap:");
        let _ = writeln!(out, "  call void @utiny_dyn_trap_bad_call()");
        let _ = writeln!(out, "  unreachable");
        let mut ctx = TyLower::new(self.table);
        for idx in &fns {
            let f = &ir.functions[*idx];
            let has_env = self.plan.expects_env.contains(idx);
            let env_off = usize::from(has_env);
            let ret = ctx.ret_ty(&f.results)?;
            let name = self.llvm_fn_name(ir, *idx);
            let _ = writeln!(out, "fn{idx}:");
            // build call args: [env (if any)] + argv[0..user_params]
            let mut call_args: Vec<String> = Vec::new();
            for (pi, &pty) in f.params.iter().enumerate() {
                let p_llvm = ctx.ty(pty)?;
                if has_env && pi == 0 {
                    call_args.push(format!("{p_llvm} %env"));
                } else {
                    let ai = pi - env_off;
                    let gp = format!("%av{idx}_{ai}");
                    let _ = writeln!(out, "  {gp} = getelementptr ptr, ptr %argv, i64 {ai}");
                    let av = format!("%avv{idx}_{ai}");
                    let _ = writeln!(out, "  {av} = load ptr, ptr {gp}, align 8");
                    call_args.push(format!("{p_llvm} {av}"));
                }
            }
            let fname = llvm_name(&name);
            if f.results.is_empty() {
                let _ = writeln!(out, "  call void {fname}({})", call_args.join(", "));
                let _ = writeln!(out, "  ret ptr null");
            } else {
                let _ = writeln!(
                    out,
                    "  %r{idx} = call {ret} {fname}({})",
                    call_args.join(", ")
                );
                let _ = writeln!(out, "  ret {ret} %r{idx}");
            }
        }
        let _ = writeln!(out, "}}");
        let _ = writeln!(out);
        Ok(())
    }

    // ------------------------------------------------------ interface deep eq

    /// Emits the structural (deep) equality runtime for interface payloads
    /// (`vm_values_equal` parity, Phase 1 M3-d): one `__eq_<N>(ptr, ptr) -> i1`
    /// per concrete type plus a `@utiny_iface_deep_eq` switch dispatcher keyed by
    /// the descriptor's `concrete_ty` word. Identity-comparable payloads
    /// (slice/map/func/chan) fall back to null-identity exactly as the VM does.
    pub(super) fn emit_iface_deep_eq(
        &mut self,
        out: &mut String,
        ir: &ProgramIrV2,
    ) -> DiagnosticResult<()> {
        // Collect every concrete type that can appear as an interface payload:
        // empty-interface identity descriptors + all itable concrete types.
        let mut concrete: BTreeSet<u32> = self.idesc_types.iter().copied().collect();
        for it in &ir.itables {
            concrete.insert(it.concrete_ty.0);
        }
        if concrete.is_empty()
            && self.needed_eq_types.is_empty()
            && self.needed_eq_c_types.is_empty()
        {
            return Ok(());
        }
        // Forward-declare the helpers referenced by eq bodies (String compare and
        // the nested-interface recursive dispatcher). Declarations are flushed
        // alongside the other runtime decls in `emit_string_globals`.
        self.rt("utiny_str_eq");
        self.decl("declare i8 @utiny_str_eq({ptr, i64}, {ptr, i64})".to_owned());
        // NOTE: `@utiny_iface_deep_eq` is defined below in this same module; LLVM
        // permits forward references to module-local function symbols, so no
        // explicit `declare` is needed (and one would collide with the `define`).
        // Emit per-type eq functions first (recursive), then the dispatcher.
        let ids: Vec<u32> = concrete.iter().copied().collect();
        for id in &ids {
            self.gen_eq_fn(out, TypeId(*id))?;
        }
        let extra_eq: Vec<TypeId> = self.needed_eq_types.iter().copied().collect();
        for ty in extra_eq {
            self.gen_eq_fn(out, ty)?;
        }
        let extra_eq_c: Vec<TypeId> = self.needed_eq_c_types.iter().copied().collect();
        let vis = self.fn_visibility("");
        let san = self.sanitizer_attr_suffix();
        for ty in extra_eq_c {
            self.gen_eq_fn(out, ty)?;
            let id = ty.0;
            let _ = writeln!(
                out,
                "define {vis}i8 @\"__eq_c_{id}\"(ptr %a, ptr %b){san} {{"
            );
            let _ = writeln!(out, "entry:");
            let _ = writeln!(out, "  %r = call i1 @\"__eq_{id}\"(ptr %a, ptr %b)");
            let _ = writeln!(out, "  %z = zext i1 %r to i8");
            let _ = writeln!(out, "  ret i8 %z");
            let _ = writeln!(out, "}}");
            let _ = writeln!(out);
        }
        // Dispatcher: nil-safe (a nil interface desc is null), then read both
        // concrete_ty words, bail on mismatch, switch. Returns true only for
        // both-nil; one-nil → false; both non-nil → per-type structural eq.
        let _ = writeln!(
            out,
            "define {vis}i1 @utiny_iface_deep_eq(ptr %da, ptr %pa, ptr %db, ptr %pb){san} {{"
        );
        let _ = writeln!(out, "entry:");
        let _ = writeln!(out, "  %na = icmp eq ptr %da, null");
        let _ = writeln!(out, "  %nb = icmp eq ptr %db, null");
        let _ = writeln!(out, "  %both_nil = and i1 %na, %nb");
        let _ = writeln!(out, "  %one_nil = xor i1 %na, %nb");
        let _ = writeln!(out, "  br i1 %one_nil, label %neq, label %chk_nil");
        let _ = writeln!(out, "chk_nil:");
        let _ = writeln!(out, "  br i1 %both_nil, label %eq_nil, label %load_ty");
        let _ = writeln!(out, "eq_nil:");
        let _ = writeln!(out, "  ret i1 true");
        let _ = writeln!(out, "load_ty:");
        let _ = writeln!(out, "  %ca = load i32, ptr %da, align 4");
        let _ = writeln!(out, "  %cb = load i32, ptr %db, align 4");
        let _ = writeln!(out, "  %same = icmp eq i32 %ca, %cb");
        let _ = writeln!(out, "  br i1 %same, label %go, label %neq");
        let _ = writeln!(out, "go:");
        let _ = writeln!(out, "  switch i32 %ca, label %neq [");
        for id in &ids {
            let _ = writeln!(out, "    i32 {id}, label %eq{id}");
        }
        let _ = writeln!(out, "  ]");
        for id in &ids {
            let _ = writeln!(out, "eq{id}:");
            let _ = writeln!(out, "  %r{id} = call i1 @\"__eq_{id}\"(ptr %pa, ptr %pb)");
            let _ = writeln!(out, "  ret i1 %r{id}");
        }
        let _ = writeln!(out, "neq:");
        let _ = writeln!(out, "  ret i1 false");
        let _ = writeln!(out, "}}");
        let _ = writeln!(out);
        Ok(())
    }

    /// Emits a single `define i1 @__eq_<N>(ptr %a, ptr %b)` for `ty` (memoised).
    /// The function is named by the RAW `ty.0` — this is exactly the `concrete_ty`
    /// word stored in `@__idesc_N` / `@__itab_N` and used by the dispatcher switch
    /// (which may be a `Named` id); the body resolves the underlying kind itself.
    pub(super) fn gen_eq_fn(&mut self, out: &mut String, ty: TypeId) -> DiagnosticResult<()> {
        let id = ty.0;
        if !self.eq_fns_emitted.insert(id) {
            return Ok(());
        }
        let mut g = EqGen::new(self.table);
        let body = g.gen_root(ty)?;
        let vis = self.fn_visibility("");
        let san = self.sanitizer_attr_suffix();
        let _ = writeln!(out, "define {vis}i1 @\"__eq_{id}\"(ptr %a, ptr %b){san} {{");
        out.push_str(&body);
        let _ = writeln!(out, "}}");
        let _ = writeln!(out);
        Ok(())
    }

    pub(super) fn emit_header(&mut self, out: &mut String, module_id: &str) {
        let _ = writeln!(out, "; ModuleID = '{}'", escape_comment(module_id));
        let _ = writeln!(
            out,
            "source_filename = \"{}\"",
            escape_llvm_string(module_id.as_bytes())
        );
        let _ = writeln!(out, "target datalayout = \"{}\"", self.datalayout);
        let _ = writeln!(out, "target triple = \"{}\"", self.triple);
        let _ = writeln!(out);
    }

    pub(super) fn decl(&mut self, d: impl Into<String>) {
        self.decls.insert(d.into());
    }

    pub(super) fn decl_malloc(&mut self) {
        self.decls.insert("declare ptr @malloc(i64)".to_owned());
    }

    pub(super) fn rt(&mut self, name: &'static str) {
        self.uses_rt.insert(name);
    }

    pub(super) fn emit_runtime_decls(&mut self, out: &mut String) {
        let _ = out;
    }

    pub(super) fn flush_decls(&mut self, out: &mut String) {
        let decls = std::mem::take(&mut self.decls);
        let had = !decls.is_empty();
        for d in &decls {
            let _ = writeln!(out, "{d}");
        }
        if had {
            let _ = writeln!(out);
        }
    }

    pub(super) fn clear_decls(&mut self) {
        self.decls.clear();
    }

    // ------------------------------------------------------------------ fns

    pub(super) fn llvm_fn_name(&self, ir: &ProgramIrV2, idx: usize) -> String {
        if let Some(name) = self.fn_name_overrides.get(&idx) {
            return name.clone();
        }
        let f = &ir.functions[idx];
        if f.name == "main" && self.entry_policy == EntrySignaturePolicy::UnitReturn {
            "utiny_user_main".to_owned()
        } else {
            f.name.clone()
        }
    }

    pub(super) fn fn_sig(
        &self,
        ir: &ProgramIrV2,
        idx: usize,
        ctx: &mut TyLower<'_>,
    ) -> DiagnosticResult<(String, Vec<String>, String)> {
        let f = &ir.functions[idx];
        let ret = ctx.ret_ty(&f.results)?;
        let mut params = Vec::with_capacity(f.params.len());
        for &p in &f.params {
            params.push(ctx.ty(p)?);
        }
        let name = self.llvm_fn_name(ir, idx);
        Ok((ret, params, name))
    }

    pub(super) fn emit_entry_wrapper(
        &mut self,
        out: &mut String,
        ir: &ProgramIrV2,
    ) -> DiagnosticResult<()> {
        if self.entry_policy != EntrySignaturePolicy::UnitReturn {
            return Ok(());
        }
        let Some(main_idx) = ir.functions.iter().position(|f| f.name == "main") else {
            return Ok(());
        };
        let mut ctx = TyLower::new(self.table);
        let (ret, _params, name) = self.fn_sig(ir, main_idx, &mut ctx)?;
        debug_assert_eq!(ret, "void");
        let san_attrs = self.sanitizer_attr_suffix();
        let _ = writeln!(out, "define i32 @main(){san_attrs} {{");
        let _ = writeln!(out, "entry:");
        let _ = writeln!(out, "  call void {}()", llvm_name(&name));
        let _ = writeln!(out, "  ret i32 0");
        let _ = writeln!(out, "}}");
        let _ = writeln!(out);
        Ok(())
    }
}
