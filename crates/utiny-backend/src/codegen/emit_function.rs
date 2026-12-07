use super::*;

impl<'a> Emitter<'a> {
    pub(super) fn emit_function(
        &mut self,
        out: &mut String,
        ir: &ProgramIrV2,
        idx: usize,
        f: &FunctionIrV2,
    ) -> DiagnosticResult<()> {
        let mut ctx = TyLower::new(self.table);
        let (ret, params, name) = self.fn_sig(ir, idx, &mut ctx)?;
        let ret_decl = abi_cc::ret_decl(self.table, &f.results, &ret);
        let dbg_ref = if self.opts.debug {
            Some(self.dwarf_subprogram(out, f))
        } else {
            None
        };
        let param_list = params
            .iter()
            .zip(&f.params)
            .enumerate()
            .map(|(i, (t, &ty))| format!("{} %arg{i}", abi_cc::typed(self.table, ty, t)))
            .collect::<Vec<_>>()
            .join(", ");
        match dbg_ref {
            Some(dbg) => {
                let _ = writeln!(
                    out,
                    "define {ret_decl} {}({param_list}) !dbg !{dbg} {{",
                    llvm_name(&name)
                );
            }
            None => {
                let _ = writeln!(
                    out,
                    "define {ret_decl} {}({param_list}) {{",
                    llvm_name(&name)
                );
            }
        }

        // Local slot allocation (params + Local declarations)
        let locals = collect_local_tys(f, self.table)?;
        let defer_frame_block = self.defer_recover_blocks.get(&idx).copied();
        let needs_cleanup_frame = self.cleanup_frame_fns.contains(&idx);
        let mut fc = FuncCodegen {
            em: self,
            ir,
            fn_idx: idx,
            dbg_scope: dbg_ref,
            cur_dbg: None,
            has_defer_frame: defer_frame_block.is_some(),
            needs_cleanup_frame,
            cleanup_marker_slot: None,
            ctx,
            vstack: Vec::new(),
            locals: Vec::with_capacity(locals.len()),
            fn_val_to_idx: std::collections::BTreeMap::new(),
            fn_slot_to_idx: std::collections::BTreeMap::new(),
            vcounter: 0,
            trap_counter: 0,
            out: String::new(),
        };
        let _ = writeln!(fc.out, "entry:");
        for (slot, ty_opt) in locals.iter().enumerate() {
            if let Some(ty) = ty_opt {
                let llvm_ty = fc.ctx.ty(*ty)?;
                let align = fc.ctx.align_of(*ty);
                let _ = writeln!(fc.out, "  %slot{slot} = alloca {llvm_ty}, align {align}");
                fc.locals.push(Some((*ty, format!("%slot{slot}"))));
            } else {
                fc.locals.push(None);
            }
        }
        for (pidx, &pty) in f.params.iter().enumerate() {
            let llvm_ty = fc.ctx.ty(pty)?;
            let align = fc.ctx.align_of(pty);
            let _ = writeln!(
                fc.out,
                "  store {llvm_ty} %arg{pidx}, ptr %slot{pidx}, align {align}"
            );
        }
        // defer-recover landing pad: setjmp at entry, branch to recover_block on recover
        if let Some(rb) = defer_frame_block {
            fc.emit_defer_frame_setup(rb)?;
        }
        // RAII frame marker: drain this frame's cleanups at every `ret` (VM parity)
        if needs_cleanup_frame {
            fc.rt_str_fn("utiny_cleanup_frame_enter", "ptr", &[]);
            let marker_slot = fc.v();
            let _ = writeln!(fc.out, "  {marker_slot} = alloca ptr, align 8");
            let m = fc.v();
            let _ = writeln!(fc.out, "  {m} = call ptr @utiny_cleanup_frame_enter()");
            let _ = writeln!(fc.out, "  store ptr {m}, ptr {marker_slot}, align 8");
            fc.cleanup_marker_slot = Some(marker_slot);
        }

        for (bidx, block) in f.blocks.iter().enumerate() {
            if bidx != 0 {
                let _ = writeln!(fc.out, "bb{bidx}:");
            }
            for inst in &block.instructions {
                fc.emit_inst(inst)?;
            }
            fc.emit_terminator(&block.terminator)?;
        }
        out.push_str(&fc.out);
        let _ = writeln!(out, "}}");
        let _ = writeln!(out);

        // Optional env-compatible trampoline `$clo`
        if self.plan.trampoline.contains(&idx) {
            let mut ctx2 = TyLower::new(self.table);
            let ret2 = ctx2.ret_ty(&f.results)?;
            let ret2_decl = abi_cc::ret_decl(self.table, &f.results, &ret2);
            let real_params = f
                .params
                .iter()
                .map(|&p| ctx2.ty(p))
                .collect::<DiagnosticResult<Vec<_>>>()?;
            let clo_params = std::iter::once("ptr %env".to_owned())
                .chain(
                    real_params
                        .iter()
                        .zip(&f.params)
                        .enumerate()
                        .map(|(i, (t, &ty))| format!("{} %a{i}", abi_cc::typed(self.table, ty, t))),
                )
                .collect::<Vec<_>>()
                .join(", ");
            let call_args = real_params
                .iter()
                .zip(&f.params)
                .enumerate()
                .map(|(i, (t, &ty))| format!("{} %a{i}", abi_cc::typed(self.table, ty, t)))
                .collect::<Vec<_>>()
                .join(", ");
            let clo_name = llvm_name(&format!("{name}$clo"));
            let plain_name = llvm_name(&name);
            let _ = writeln!(out, "define {ret2_decl} {clo_name}({clo_params}) {{");
            let _ = writeln!(out, "entry:");
            if f.results.is_empty() {
                let _ = writeln!(out, "  call void {plain_name}({call_args})");
                let _ = writeln!(out, "  ret void");
            } else {
                let _ = writeln!(
                    out,
                    "  %r = call {ret2_decl} {}({call_args})",
                    llvm_name(&name)
                );
                let _ = writeln!(out, "  ret {ret2} %r");
            }
            let _ = writeln!(out, "}}");
            let _ = writeln!(out);
        }
        Ok(())
    }

    // ---------------------------------------------------------------- dwarf

    pub(super) fn dwarf_subprogram(&mut self, _out: &mut String, f: &FunctionIrV2) -> usize {
        // Associate the subprogram with the source file of its first span-carrying
        // instruction (falling back to the first known file), so each function's
        // DWARF scope matches the file its body actually came from (lldb needs this
        // to map breakpoints onto the right file/line table).
        let file = f
            .blocks
            .iter()
            .flat_map(|b| &b.instructions)
            .find_map(|i| span_of_inst(i).map(|s| s.file.clone()))
            .or_else(|| self.opts.sources.keys().next().cloned())
            .unwrap_or_else(|| "unknown".to_owned());
        let file_id = self.dwarf_file(&file);
        let node_id = self.next_dwarf_node();
        self.dwarf_nodes.push(format!(
            "!{node_id} = distinct !DISubprogram(name: \"{}\", scope: !{file_id}, file: !{file_id}, line: 1, type: !1000, scopeLine: 1, spFlags: DISPFlagDefinition, unit: !998, retainedNodes: !999)",
            f.name.replace('\\', "\\\\").replace('"', "\\\"")
        ));
        node_id
    }

    pub(super) fn next_dwarf_node(&mut self) -> usize {
        let id = self.dwarf_next;
        self.dwarf_next += 1;
        id
    }

    /// Emits (and memoises) a line-0 `!DILocation` scoped to `scope`, used as the
    /// fallback `!dbg` for span-less instructions inside a debug function so every
    /// emitted instruction carries a valid debug location.
    pub(super) fn dwarf_location_line0(&mut self, scope: usize) -> Option<usize> {
        if !self.opts.debug {
            return None;
        }
        if let Some(&id) = self.dwarf_line0.get(&scope) {
            return Some(id);
        }
        let node_id = self.next_dwarf_node();
        self.dwarf_nodes.push(format!(
            "!{node_id} = !DILocation(line: 0, scope: !{scope})"
        ));
        self.dwarf_line0.insert(scope, node_id);
        Some(node_id)
    }

    pub(super) fn dwarf_location(
        &mut self,
        span: &utiny_core::diagnostic::SourceSpan,
        scope: usize,
    ) -> Option<usize> {
        if !self.opts.debug {
            return None;
        }
        let src = self.opts.sources.get(&span.file)?;
        let idx = self
            .line_indices
            .entry(span.file.clone())
            .or_insert_with(|| LineIndex::from_str(src));
        let loc = idx.location(src, span.start, span.end.max(span.start + 1));
        self.dwarf_file(&span.file);
        let node_id = self.next_dwarf_node();
        self.dwarf_nodes.push(format!(
            "!{node_id} = !DILocation(line: {}, column: {}, scope: !{scope})",
            loc.line, loc.column
        ));
        Some(node_id)
    }

    pub(super) fn dwarf_file(&mut self, path: &str) -> usize {
        if let Some(id) = self.dwarf_files.get(path) {
            return *id;
        }
        let id = self.next_dwarf_node();
        self.dwarf_files.insert(path.to_owned(), id);
        let name = escape_llvm_string(path.as_bytes());
        self.dwarf_nodes.push(format!(
            "!{id} = !DIFile(filename: \"{name}\", directory: \".\")"
        ));
        id
    }

    pub(super) fn emit_dwarf_footer(&mut self, out: &mut String) {
        if !self.opts.debug {
            self.clear_decls();
            return;
        }
        let _ = writeln!(out, "!llvm.dbg.cu = !{{!998}}");
        let _ = writeln!(out, "!llvm.module.flags = !{{!996, !997}}");
        let _ = writeln!(out, "!996 = !{{i32 2, !\"Dwarf Version\", i32 4}}");
        let _ = writeln!(out, "!997 = !{{i32 2, !\"Debug Info Version\", i32 3}}");
        let main_file = self
            .dwarf_files
            .keys()
            .next()
            .cloned()
            .unwrap_or_else(|| "unknown".to_owned());
        let fid = self.dwarf_file(&main_file);
        let _ = writeln!(
            out,
            "!998 = distinct !DICompileUnit(language: DW_LANG_C11, file: !{fid}, producer: \"utiny 0.1\", isOptimized: false, runtimeVersion: 0, emissionKind: FullDebug, enums: !999, retainedTypes: !999, globals: !999, imports: !999)"
        );
        // `!999` is the empty element list reused as the subroutine-type's types
        // array; `!1000` is a valid void DISubroutineType referenced by subprograms.
        let _ = writeln!(out, "!999 = !{{}}");
        let _ = writeln!(out, "!1000 = !DISubroutineType(types: !999)");
        let nodes = std::mem::take(&mut self.dwarf_nodes);
        for n in nodes {
            let _ = writeln!(out, "{n}");
        }
    }

    pub(super) fn emit_string_globals(&mut self, out: &mut String) {
        self.flush_decls(out);
        let strings = std::mem::take(&mut self.strings);
        let had_strings = !strings.is_empty();
        for (bytes, id) in strings {
            let escaped = escape_llvm_string(&bytes);
            let _ = writeln!(
                out,
                "@\"str{id}\" = private unnamed_addr constant [{} x i8] c\"{escaped}\", align 1",
                bytes.len()
            );
        }
        if had_strings {
            let _ = writeln!(out);
        }
    }

    pub(super) fn intern_string(&mut self, bytes: &[u8]) -> usize {
        if let Some(id) = self.strings.get(bytes) {
            return *id;
        }
        let id = self.strings.len();
        self.strings.insert(bytes.to_vec(), id);
        id
    }
}
