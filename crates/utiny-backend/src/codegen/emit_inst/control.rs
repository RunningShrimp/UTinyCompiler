use super::*;

impl<'e, 'a> FuncCodegen<'e, 'a> {
    pub(super) fn emit_control_family(&mut self, inst: &InstructionV2) -> DiagnosticResult<()> {
        match inst {
            InstructionV2::DeferPush { .. } => {
                let (fty, clo) = self.pop()?;
                let is_closure = matches!(
                    self.ctx.kind(self.ctx.resolved(fty))?,
                    TypeKind::Func {
                        is_closure: true,
                        ..
                    }
                );
                if is_closure {
                    let fnp = self.v();
                    self.line(format!("{fnp} = extractvalue {{ptr, ptr}} {clo}, 0"));
                    let env = self.v();
                    self.line(format!("{env} = extractvalue {{ptr, ptr}} {clo}, 1"));
                    self.rt_str_fn("utiny_defer_push", "void", &["ptr", "ptr"]);
                    self.line(format!("call void @utiny_defer_push(ptr {fnp}, ptr {env})"));
                } else {
                    self.rt_str_fn("utiny_defer_push_plain", "void", &["ptr"]);
                    self.line(format!("call void @utiny_defer_push_plain(ptr {clo})"));
                }
            }
            InstructionV2::DeferRun { .. } => {
                self.rt_str_fn("utiny_defer_run", "void", &[]);
                self.line("call void @utiny_defer_run()");
            }
            InstructionV2::PanicAt { any_ty, .. } => {
                let (vty, val) = self.pop()?;
                debug_assert_eq!(vty, *any_ty);
                let sp = self.spill(vty, &val)?;
                self.rt_str_fn("utiny_panic", "void", &["ptr"]);
                self.line(format!("call void @utiny_panic(ptr {sp})"));
                self.line("unreachable");
            }
            InstructionV2::Recover { any_ty } => {
                let buf = self.v();
                self.line(format!("{buf} = alloca {{ptr, ptr}}, align 8"));
                self.rt_str_fn("utiny_recover", "i8", &["ptr"]);
                let r = self.v();
                self.line(format!("{r} = call i8 @utiny_recover(ptr {buf})"));
                let iv = self.v();
                self.line(format!("{iv} = load {{ptr, ptr}}, ptr {buf}, align 8"));
                self.push(*any_ty, iv);
                let _ = r;
            }
            InstructionV2::TryPush {
                catch_block,
                exc_ty,
            } => {
                self.rt_str_fn("utiny_try_push", "ptr", &["ptr", "i32"]);
                self.em.decl("declare i32 @setjmp(ptr) returns_twice");
                let jb = self.v();
                self.line(format!("{jb} = alloca [1024 x i8], align 16"));
                let t = self.v();
                self.line(format!(
                    "{t} = call ptr @utiny_try_push(ptr {jb}, i32 {})",
                    exc_ty.0
                ));
                let c = self.v();
                self.line(format!("{c} = call i32 @setjmp(ptr {jb}) returns_twice"));
                let isc = self.v();
                self.line(format!("{isc} = icmp eq i32 {c}, 1"));
                self.line(format!(
                    "br i1 {isc}, label %bb{catch_block}, label %trycont{catch_block}"
                ));
                let _ = writeln!(self.out, "trycont{catch_block}:");
                let _ = t;
            }
            InstructionV2::TryPop => {
                self.rt_str_fn("utiny_try_pop", "void", &[]);
                self.line("call void @utiny_try_pop()");
            }
            InstructionV2::ThrowAt { exc_ty, .. } => {
                let (vty, val) = self.pop()?;
                debug_assert_eq!(vty, *exc_ty);
                let sp = self.spill(vty, &val)?;
                let size = self.ctx.size_of(vty).max(1);
                self.rt_str_fn("utiny_throw", "void", &["i32", "ptr", "i64"]);
                self.line(format!(
                    "call void @utiny_throw(i32 {}, ptr {sp}, i64 {size})",
                    exc_ty.0
                ));
                self.line("unreachable");
            }
            InstructionV2::CatchValue { exc_ty } => {
                let e_llvm = self.llvm_ty(*exc_ty)?;
                let align = self.ctx.align_of(*exc_ty);
                let outp = self.v();
                self.line(format!("{outp} = alloca {e_llvm}, align {align}"));
                self.rt_str_fn("utiny_catch_value", "void", &["ptr", "i32"]);
                self.line(format!(
                    "call void @utiny_catch_value(ptr {outp}, i32 {})",
                    exc_ty.0
                ));
                let r = self.v();
                self.line(format!("{r} = load {e_llvm}, ptr {outp}, align {align}"));
                self.push(*exc_ty, r);
            }
            InstructionV2::RethrowAt { .. } => {
                self.rt_str_fn("utiny_rethrow", "void", &[]);
                self.line("call void @utiny_rethrow()");
                self.line("unreachable");
            }
            InstructionV2::ClearException => {
                self.rt_str_fn("utiny_clear_exception", "void", &[]);
                self.line("call void @utiny_clear_exception()");
            }
            InstructionV2::CleanupPush { .. } => {
                let (fty, clo) = self.pop()?;
                let is_closure = matches!(
                    self.ctx.kind(self.ctx.resolved(fty))?,
                    TypeKind::Func {
                        is_closure: true,
                        ..
                    }
                );
                if is_closure {
                    let fnp = self.v();
                    self.line(format!("{fnp} = extractvalue {{ptr, ptr}} {clo}, 0"));
                    let env = self.v();
                    self.line(format!("{env} = extractvalue {{ptr, ptr}} {clo}, 1"));
                    self.rt_str_fn("utiny_cleanup_push", "void", &["ptr", "ptr"]);
                    self.line(format!(
                        "call void @utiny_cleanup_push(ptr {fnp}, ptr {env})"
                    ));
                } else {
                    self.rt_str_fn("utiny_cleanup_push_plain", "void", &["ptr"]);
                    self.line(format!("call void @utiny_cleanup_push_plain(ptr {clo})"));
                }
            }
            _ => unreachable!("instruction is not part of the control family"),
        }
        Ok(())
    }
}
