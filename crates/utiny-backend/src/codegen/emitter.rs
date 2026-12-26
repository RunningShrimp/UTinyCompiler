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
    /// R2-01 rework: interned mutable global cells. Maps the IR-level global
    /// name to its pre-rendered module-level zero-initialized definition line;
    /// first reference wins, all later references reuse the same symbol so
    /// cross-function writes observe one storage object.
    pub(super) global_cells: BTreeMap<String, String>,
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
    /// Direct spawn target function indices whose `__gostart_fn_<N>` stub was already emitted.
    pub(super) direct_spawn_emitted: BTreeSet<usize>,
    /// Functions containing `DeferPush { recover_block: Some(rb) }`: fn idx -> rb block idx.
    pub(super) defer_recover_blocks: BTreeMap<usize, usize>,
    /// Functions containing `CleanupPush`: need the RAII frame drain at every `ret`.
    pub(super) cleanup_frame_fns: BTreeSet<usize>,
    /// Concrete type ids for which a `__eq_<N>` deep-equality function has been emitted
    /// (interface payload structural comparison, Phase 1 M3-d).
    pub(super) eq_fns_emitted: BTreeSet<u32>,
    /// Non-interface types (structs, arrays) compared via `CompareAt` that need `__eq_<N>`.
    pub(super) needed_eq_types: BTreeSet<TypeId>,
    /// Map key types needing a C-ABI `i8 @__eq_c_<N>(ptr, ptr)` wrapper for `utiny_map_make_eq`.
    pub(super) needed_eq_c_types: BTreeSet<TypeId>,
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
    /// ABI-SYM-04: a standalone module is being emitted, so every definition
    /// that is not a visible C ABI export gets `hidden` visibility (the symbol
    /// stays external for cross-module static linking) and module-scope tables
    /// become `private`.
    pub(super) abi_module: bool,
    /// C ABI symbols this module exports (public, not hidden, not `main`).
    pub(super) visible_export_symbols: BTreeSet<String>,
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
            global_cells: BTreeMap::new(),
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
            direct_spawn_emitted: BTreeSet::new(),
            defer_recover_blocks: BTreeMap::new(),
            cleanup_frame_fns: BTreeSet::new(),
            eq_fns_emitted: BTreeSet::new(),
            needed_eq_types: BTreeSet::new(),
            needed_eq_c_types: BTreeSet::new(),
            dyn_call_fns: BTreeSet::new(),
            module_imports: Vec::new(),
            fn_name_overrides: BTreeMap::new(),
            abi_module: false,
            visible_export_symbols: BTreeSet::new(),
        }
    }

    /// LLVM IR function attribute suffix for active sanitizers (LLVM ignores
    /// `-fsanitize=address`/`thread` on `.ll` inputs without these attributes).
    pub(super) fn sanitizer_attr_suffix(&self) -> String {
        let mut out = String::new();
        for s in &self.opts.sanitizers {
            match s.as_str() {
                "address" => out.push_str(" sanitize_address"),
                "thread" => out.push_str(" sanitize_thread"),
                _ => {}
            }
        }
        out
    }

    /// LLVM linkage prefix for a function definition in a module object. Visible
    /// C ABI exports (and `main`) stay `default`; every other definition is
    /// `hidden`, which is a private external on Mach-O and a non-exported global
    /// on ELF while still resolving for static cross-module links.
    pub(super) fn fn_visibility(&self, name: &str) -> &'static str {
        if self.abi_module && name != "main" && !self.visible_export_symbols.contains(name) {
            "hidden "
        } else {
            ""
        }
    }

    /// Storage prefix for module-scope constant tables (itables and identity
    /// descriptors): private in module objects, default in whole-program IR.
    pub(super) fn table_visibility(&self) -> &'static str {
        if self.abi_module { "private " } else { "" }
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
}
