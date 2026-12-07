use super::*;

// ============================================================================
// Emitter
// ============================================================================

pub(super) struct Emitter<'a> {
    pub(super) table: &'a TypeTable,
    pub(super) opts: &'a CodegenOptions,
    pub(super) entry_policy: EntrySignaturePolicy,
    pub(super) plan: ClosurePlan,
    pub(super) strings: BTreeMap<Vec<u8>, usize>,
    pub(super) decls: BTreeSet<String>,
    pub(super) uses_rt: BTreeSet<&'static str>,
    pub(super) dwarf_files: BTreeMap<String, usize>,
    pub(super) dwarf_nodes: Vec<String>,
    pub(super) dwarf_next: usize,
    /// Memoised line-0 `!DILocation` per DISubprogram scope (span-less instruction
    /// fallback so `--debug` IR always validates).
    pub(super) dwarf_line0: BTreeMap<usize, usize>,
    pub(super) line_indices: BTreeMap<String, LineIndex>,
    pub(super) triple: String,
    pub(super) datalayout: String,
    /// Concrete type ids that need a no-methods identity descriptor (`@__idesc_N`)
    /// (empty-interface `MakeInterface` / `WidenInterface` / `TypeAssertAt` targets).
    pub(super) idesc_types: BTreeSet<u32>,
    /// The program spawns goroutines: loop back-edges get cooperative yield points.
    has_goroutines: bool,
    /// Per-spawn-site starter shims emitted after all functions.
    pub(super) spawn_stubs: Vec<String>,
    /// Functions containing `DeferPush { recover_block: Some(rb) }`: fn idx -> rb block idx.
    pub(super) defer_recover_blocks: BTreeMap<usize, usize>,
    /// Functions containing `CleanupPush`: need the RAII frame drain at every `ret`.
    pub(super) cleanup_frame_fns: BTreeSet<usize>,
    /// Concrete type ids for which a `__eq_<N>` deep-equality function has been emitted
    /// (interface payload structural comparison, Phase 1 M3-d).
    pub(super) eq_fns_emitted: BTreeSet<u32>,
    /// Function indices that can be reached via a boxed `DynValue` (`ConstFunc` /
    /// `MakeClosure` whose value is later `DynBox`ed). Used to emit the
    /// `@utiny_dyn_call_dispatch` switch table for `CallDyn`.
    pub(super) dyn_call_fns: BTreeSet<usize>,
    /// Module-level imports (symbol + signature) for resolving `CallExtern` when
    /// emitting a standalone module (empty for whole-program emission, where the
    /// linker has already rewritten `CallExtern` to `CallDirect`).
    pub(super) module_imports: Vec<(String, Vec<TypeId>, Vec<TypeId>)>,
    /// ABI-CC-05: functions whose public symbol carries a C ABI wrapper, mapped
    /// to the internal name their real definition is emitted under.
    pub(super) fn_name_overrides: BTreeMap<usize, String>,
}

impl<'a> Emitter<'a> {
    pub(super) fn new(
        table: &'a TypeTable,
        opts: &'a CodegenOptions,
        entry_policy: EntrySignaturePolicy,
    ) -> Self {
        let (triple, datalayout) = match opts
            .target_triple
            .as_deref()
            .and_then(utiny_core::abi::abi_codegen_profile)
        {
            Some(profile) => (profile.triple.to_owned(), profile.datalayout.to_owned()),
            None => target_triple_and_datalayout(),
        };
        Self {
            table,
            opts,
            entry_policy,
            plan: ClosurePlan::default(),
            strings: BTreeMap::new(),
            decls: BTreeSet::new(),
            uses_rt: BTreeSet::new(),
            dwarf_files: BTreeMap::new(),
            dwarf_nodes: Vec::new(),
            // DWARF metadata node counter starts above the fixed module-level ids
            // (!996/!997 module-flags, !998 compile-unit, !999 empty list, !1000 void
            // subroutine type) so large projects with many DILocation/DIFile nodes
            // never collide with them ("Metadata id is already used").
            dwarf_next: 1001,
            dwarf_line0: BTreeMap::new(),
            line_indices: BTreeMap::new(),
            triple,
            datalayout,
            idesc_types: BTreeSet::new(),
            has_goroutines: false,
            spawn_stubs: Vec::new(),
            defer_recover_blocks: BTreeMap::new(),
            cleanup_frame_fns: BTreeSet::new(),
            eq_fns_emitted: BTreeSet::new(),
            dyn_call_fns: BTreeSet::new(),
            module_imports: Vec::new(),
            fn_name_overrides: BTreeMap::new(),
        }
    }

    pub(super) fn scan_closures(&mut self, ir: &ProgramIrV2) -> DiagnosticResult<()> {
        for (fn_idx, f) in ir.functions.iter().enumerate() {
            for b in &f.blocks {
                for inst in &b.instructions {
                    match inst {
                        InstructionV2::MakeClosure {
                            func_ty,
                            function,
                            env_ptr_ty,
                        } => {
                            let is_clo = matches!(
                                self.table.get(self.table.unwrap_named(*func_ty)),
                                Some(TypeKind::Func {
                                    is_closure: true,
                                    ..
                                })
                            );
                            if env_ptr_ty.is_some() {
                                self.plan.expects_env.insert(*function);
                            } else if is_clo {
                                self.plan.trampoline.insert(*function);
                            }
                        }
                        // NOTE: `ConstFunc` with a closure-capable Func TypeId is rejected by
                        // `verify_ir_v2` (closures must be built via `MakeClosure`), so no
                        // trampoline planning is needed for `ConstFunc` here.
                        InstructionV2::MakeInterface {
                            concrete_ty,
                            itable_idx,
                            ..
                        } => {
                            if itable_idx.is_none() {
                                self.idesc_types.insert(concrete_ty.0);
                            }
                        }
                        InstructionV2::SpawnGoroutineDirect { .. }
                        | InstructionV2::SpawnGoroutineIndirect { .. } => {
                            self.has_goroutines = true;
                        }
                        InstructionV2::DeferPush {
                            recover_block: Some(rb),
                            ..
                        } => {
                            self.defer_recover_blocks.insert(fn_idx, *rb);
                        }
                        InstructionV2::CleanupPush { .. } => {
                            self.cleanup_frame_fns.insert(fn_idx);
                        }
                        _ => {}
                    }
                }
            }
        }
        // Every concrete type appearing in program itables may also be widened/asserted
        // into the empty interface (`any`): pre-register its identity descriptor.
        for it in &ir.itables {
            self.idesc_types.insert(it.concrete_ty.0);
        }
        Ok(())
    }

    // ------------------------------------------------------------ spawn stubs

    pub(super) fn emit_spawn_stubs(&mut self, out: &mut String) {
        for stub in std::mem::take(&mut self.spawn_stubs) {
            out.push_str(&stub);
            let _ = writeln!(out);
        }
    }

    // ------------------------------------------------------------ itables

    pub(super) fn emit_itables(
        &mut self,
        out: &mut String,
        ir: &ProgramIrV2,
    ) -> DiagnosticResult<()> {
        if ir.itables.is_empty() && self.idesc_types.is_empty() {
            return Ok(());
        }
        // 1. Method receiver thunks + method tables.
        // Each thunk unwraps the boxed concrete receiver (pointer) and tail-calls the
        // real method with the receiver passed by value — making the itable call
        // convention uniform (`fn(ptr recv, sig...) -> sig_results`) regardless of
        // the concrete receiver type known only at runtime at the call site.
        for (i, it) in ir.itables.iter().enumerate() {
            for (j, &midx) in it.methods.iter().enumerate() {
                let callee = &ir.functions[midx];
                let mut ctx = TyLower::new(self.table);
                let ret = ctx.ret_ty(&callee.results)?;
                let recv_ty = callee.params[0];
                let recv_llvm = ctx.ty(recv_ty)?;
                let recv_align = self.table.align_of(recv_ty).unwrap_or(8);
                let sig_params: DiagnosticResult<Vec<String>> =
                    callee.params[1..].iter().map(|&p| ctx.ty(p)).collect();
                let sig_params = sig_params?;
                let mut param_list = vec!["ptr %recv_ptr".to_owned()];
                param_list.extend(
                    sig_params
                        .iter()
                        .enumerate()
                        .map(|(k, t)| format!("{t} %a{k}")),
                );
                let call_args: Vec<String> = std::iter::once(format!("{recv_llvm} %recv"))
                    .chain(
                        sig_params
                            .iter()
                            .enumerate()
                            .map(|(k, t)| format!("{t} %a{k}")),
                    )
                    .collect();
                let mname = self.llvm_fn_name(ir, midx);
                let _ = writeln!(
                    out,
                    "define {ret} @\"__imthunk_{i}_{j}\"({}) {{",
                    param_list.join(", ")
                );
                let _ = writeln!(out, "entry:");
                let _ = writeln!(
                    out,
                    "  %recv = load {recv_llvm}, ptr %recv_ptr, align {recv_align}"
                );
                if callee.results.is_empty() {
                    let _ = writeln!(
                        out,
                        "  call void {}({})",
                        llvm_name(&mname),
                        call_args.join(", ")
                    );
                    let _ = writeln!(out, "  ret void");
                } else {
                    let _ = writeln!(
                        out,
                        "  %r = call {ret} {}({})",
                        llvm_name(&mname),
                        call_args.join(", ")
                    );
                    let _ = writeln!(out, "  ret {ret} %r");
                }
                let _ = writeln!(out, "}}");
                let _ = writeln!(out);
            }
        }
        // 2. Method tables: {i32 concrete_ty, i32 method_count, [N x ptr]} (of thunks)
        for (i, it) in ir.itables.iter().enumerate() {
            let n = it.methods.len();
            let mut methods = String::new();
            for (j, _) in it.methods.iter().enumerate() {
                if j > 0 {
                    methods.push_str(", ");
                }
                methods.push_str(&format!("ptr @\"__imthunk_{i}_{j}\""));
            }
            let _ = writeln!(
                out,
                "@\"__itab_{i}\" = constant {{i32, i32, [{n} x ptr]}} {{i32 {}, i32 {n}, [{n} x ptr] [{}]}}",
                it.concrete_ty.0, methods
            );
        }
        // 2. Identity descriptors for empty-interface targets: {i32 concrete_ty, i32 0, [0 x ptr]}
        for c in std::mem::take(&mut self.idesc_types.clone()) {
            let _ = writeln!(
                out,
                "@\"__idesc_{c}\" = constant {{i32, i32, [0 x ptr]}} {{i32 {c}, i32 0, [0 x ptr] []}}"
            );
        }
        // 3. Lookup registry: {i32 count, [K x {i32 iface, i32 concrete, ptr desc}]}
        if !ir.itables.is_empty() {
            let k = ir.itables.len();
            let mut rows = String::new();
            for (i, it) in ir.itables.iter().enumerate() {
                if i > 0 {
                    rows.push_str(", ");
                }
                let iface = self.table.unwrap_named(it.interface_ty);
                rows.push_str(&format!(
                    "{{i32, i32, ptr}} {{i32 {}, i32 {}, ptr @\"__itab_{i}\"}}",
                    iface.0, it.concrete_ty.0
                ));
            }
            let _ = writeln!(
                out,
                "@\"__itab_registry\" = constant {{i32, [{k} x {{i32, i32, ptr}}]}} {{i32 {k}, [{k} x {{i32, i32, ptr}}] [{rows}]}}"
            );
        }
        // 4. Identity descriptor table: {i32 count, [M x {i32 concrete, ptr desc}]}
        let idescs: Vec<u32> = self.idesc_types.iter().copied().collect();
        if !idescs.is_empty() {
            let m = idescs.len();
            let mut rows = String::new();
            for (i, c) in idescs.iter().enumerate() {
                if i > 0 {
                    rows.push_str(", ");
                }
                rows.push_str(&format!("{{i32, ptr}} {{i32 {c}, ptr @\"__idesc_{c}\"}}"));
            }
            let _ = writeln!(
                out,
                "@\"__itab_idescs\" = constant {{i32, [{m} x {{i32, ptr}}]}} {{i32 {m}, [{m} x {{i32, ptr}}] [{rows}]}}"
            );
        }
        let _ = writeln!(out);
        Ok(())
    }
}
