//! Method tables, identity descriptors and their lookup registries.
//!
//! Every table is module-scope constant data; its storage visibility follows
//! `Emitter::table_visibility` (private in a standalone module object, default
//! in whole-program IR).

use super::*;

impl<'a> Emitter<'a> {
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
                let vis = self.fn_visibility("");
                let _ = writeln!(
                    out,
                    "define {vis}{ret} @\"__imthunk_{i}_{j}\"({}) {{",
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
        let gvis = self.table_visibility();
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
                "@\"__itab_{i}\" = {gvis}constant {{i32, i32, [{n} x ptr]}} {{i32 {}, i32 {n}, [{n} x ptr] [{}]}}",
                it.concrete_ty.0, methods
            );
        }
        // 2. Identity descriptors for empty-interface targets: {i32 concrete_ty, i32 0, [0 x ptr]}
        for c in std::mem::take(&mut self.idesc_types.clone()) {
            let _ = writeln!(
                out,
                "@\"__idesc_{c}\" = {gvis}constant {{i32, i32, [0 x ptr]}} {{i32 {c}, i32 0, [0 x ptr] []}}"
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
                "@\"__itab_registry\" = {gvis}constant {{i32, [{k} x {{i32, i32, ptr}}]}} {{i32 {k}, [{k} x {{i32, i32, ptr}}] [{rows}]}}"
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
                "@\"__itab_idescs\" = {gvis}constant {{i32, [{m} x {{i32, ptr}}]}} {{i32 {m}, [{m} x {{i32, ptr}}] [{rows}]}}"
            );
        }
        let _ = writeln!(out);
        Ok(())
    }
}
