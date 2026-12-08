//! ABI-CC-05: the C ABI shape of exported functions.
//!
//! 'ModuleIrV2::exports' names the symbols a native C caller links against,
//! but the exported function body keeps utiny's plain internal signature. Each
//! public export is therefore emitted as a wrapper with the measured C ABI
//! ('SPEC-ABI-001' section 5): a 24-byte result crosses through a hidden sret
//! pointer, a 24-byte input crosses as a pointer (byval on SysV), and a
//! register-sized integer aggregate is coerced into its measured register
//! classes. The real definition keeps the plain signature under a
//! '.utiny_internal' suffix and every internal reference is renamed through
//! 'Emitter::fn_name_overrides', so recursive, indirect and spawn calls stay
//! coherent.

use super::*;

impl<'a> Emitter<'a> {
    /// Rename the definition behind every public export so its symbol can
    /// carry the C ABI wrapper.
    pub(super) fn plan_export_wrappers(&mut self, module: &VerifiedModuleIrV2) {
        for export in &module.module().exports {
            if !export.is_public || export.is_hidden || export.symbol == "main" {
                continue;
            }
            self.visible_export_symbols.insert(export.symbol.clone());
            self.fn_name_overrides
                .entry(export.local_fn_idx)
                .or_insert_with(|| format!("{}.utiny_internal", export.symbol));
        }
    }

    pub(super) fn emit_export_wrappers(
        &mut self,
        out: &mut String,
        module: &VerifiedModuleIrV2,
        ir: &ProgramIrV2,
    ) -> DiagnosticResult<()> {
        for export in &module.module().exports {
            if !export.is_public || export.is_hidden || export.symbol == "main" {
                continue;
            }
            self.emit_export_wrapper(
                out,
                &export.symbol,
                export.local_fn_idx,
                &export.params,
                &export.results,
                ir,
            )?;
        }
        Ok(())
    }

    /// ABI-CC-05 whole-program: rename the definition behind every promised
    /// C ABI export so the wrapper can take over the public symbol.
    pub(super) fn plan_program_export_wrappers(&mut self, ir: &ProgramIrV2) {
        for (symbol, &fn_idx) in &ir.exports {
            if symbol == "main" {
                continue;
            }
            self.visible_export_symbols.insert(symbol.clone());
            self.fn_name_overrides
                .entry(fn_idx)
                .or_insert_with(|| format!("{symbol}.utiny_internal"));
        }
    }

    pub(super) fn emit_program_export_wrappers(
        &mut self,
        out: &mut String,
        ir: &ProgramIrV2,
    ) -> DiagnosticResult<()> {
        for (symbol, &fn_idx) in &ir.exports {
            if symbol == "main" {
                continue;
            }
            let Some(function) = ir.functions.get(fn_idx) else {
                return Err(utiny_core::diagnostic::Diagnostic::project_config(
                    "E-ABI-CC-UNSUPPORTED",
                    format!("whole-program export {symbol:?} references missing function {fn_idx}"),
                    "rebuild the program so the export table points at a defined function",
                ));
            };
            self.emit_export_wrapper(out, symbol, fn_idx, &function.params, &function.results, ir)?;
        }
        Ok(())
    }

    fn emit_export_wrapper(
        &mut self,
        out: &mut String,
        symbol: &str,
        fn_idx: usize,
        params: &[TypeId],
        results: &[TypeId],
        ir: &ProgramIrV2,
    ) -> DiagnosticResult<()> {
        let sig = abi_aggregate::extern_sig(self.table, &self.triple, params, results)?;
        let mut ctx = TyLower::new(self.table);
        let mut parameters: Vec<String> = Vec::new();
        let mut body = String::new();
        let mut raw_args: Vec<String> = Vec::new();
        if sig.sret.is_some() {
            parameters.push(format!(
                "ptr sret({}) align {} %sret",
                sig.sret_llvm, sig.sret_align
            ));
        }
        for (index, (&param, arg_abi)) in params.iter().zip(&sig.args).enumerate() {
            let lowered = ctx.ty(param)?;
            let align = self.table.align_of(param).unwrap_or(8);
            match arg_abi {
                abi_aggregate::ArgAbi::Plain => {
                    parameters.push(format!(
                        "{} %arg{index}",
                        abi_cc::typed(self.table, param, &lowered)
                    ));
                    raw_args.push(format!("{lowered} %arg{index}"));
                }
                abi_aggregate::ArgAbi::Pointer {
                    byval,
                    align: arg_align,
                } => {
                    if *byval {
                        parameters.push(format!(
                            "ptr byval({lowered}) align {arg_align} %arg{index}"
                        ));
                    } else {
                        parameters.push(format!("ptr %arg{index}"));
                    }
                    let loaded = format!("%p{index}");
                    let _ = writeln!(
                        body,
                        "  {loaded} = load {lowered}, ptr %arg{index}, align {align}"
                    );
                    raw_args.push(format!("{lowered} {loaded}"));
                }
                abi_aggregate::ArgAbi::Split(chunks) => {
                    for (piece, chunk) in chunks.iter().enumerate() {
                        parameters.push(format!("{} %arg{index}_{piece}", chunk.llvm));
                    }
                    let slot = format!("%w{index}");
                    let _ = writeln!(body, "  {slot} = alloca [2 x i64], align 8");
                    for (piece, chunk) in chunks.iter().enumerate() {
                        let address = if chunk.offset == 0 {
                            slot.clone()
                        } else {
                            let address = format!("%w{index}_{piece}ptr");
                            let _ = writeln!(
                                body,
                                "  {address} = getelementptr i8, ptr {slot}, i64 {}",
                                chunk.offset
                            );
                            address
                        };
                        let _ = writeln!(
                            body,
                            "  store {} %arg{index}_{piece}, ptr {address}, align 8",
                            chunk.llvm
                        );
                    }
                    let loaded = format!("%p{index}");
                    let _ = writeln!(
                        body,
                        "  {loaded} = load {lowered}, ptr {slot}, align {align}"
                    );
                    raw_args.push(format!("{lowered} {loaded}"));
                }
            }
        }
        let internal = llvm_name(&self.llvm_fn_name(ir, fn_idx));
        let raw_ret = ctx.ret_ty(results)?;
        let call_args = raw_args.join(", ");
        let ret = match &sig.ret_abi {
            abi_aggregate::RetAbi::Coerced { llvm } => {
                let _ = writeln!(body, "  %r0 = call {raw_ret} {internal}({call_args})");
                let _ = writeln!(body, "  %wret = alloca [2 x i64], align 8");
                let _ = writeln!(body, "  store {raw_ret} %r0, ptr %wret, align 8");
                let _ = writeln!(body, "  %c0 = load {llvm}, ptr %wret, align 8");
                let _ = writeln!(body, "  ret {llvm} %c0");
                llvm.clone()
            }
            abi_aggregate::RetAbi::Plain if sig.sret.is_some() => {
                let _ = writeln!(body, "  %r0 = call {raw_ret} {internal}({call_args})");
                let _ = writeln!(
                    body,
                    "  store {raw_ret} %r0, ptr %sret, align {}",
                    sig.sret_align
                );
                let _ = writeln!(body, "  ret void");
                "void".to_owned()
            }
            abi_aggregate::RetAbi::Plain if results.is_empty() => {
                let _ = writeln!(body, "  call void {internal}({call_args})");
                let _ = writeln!(body, "  ret void");
                "void".to_owned()
            }
            abi_aggregate::RetAbi::Plain => {
                let _ = writeln!(body, "  %r0 = call {raw_ret} {internal}({call_args})");
                let _ = writeln!(body, "  ret {raw_ret} %r0");
                sig.ret.clone()
            }
        };
        let _ = writeln!(
            out,
            "define {ret} {}({}) {{",
            llvm_name(symbol),
            parameters.join(", ")
        );
        let _ = writeln!(out, "entry:");
        out.push_str(&body);
        let _ = writeln!(out, "}}");
        let _ = writeln!(out);
        Ok(())
    }
}
