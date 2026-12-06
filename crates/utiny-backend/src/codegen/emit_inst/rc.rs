use super::*;

impl<'e, 'a> FuncCodegen<'e, 'a> {
    pub(super) fn emit_rc_family(&mut self, inst: &InstructionV2) -> DiagnosticResult<()> {
        match inst {
            InstructionV2::RcNewAt { rc_ty, mutable, .. } => {
                let (vty, val) = self.pop()?;
                let elem = match self.ctx.kind(*rc_ty)? {
                    TypeKind::Rc { elem } => *elem,
                    _ => unreachable!(),
                };
                debug_assert_eq!(vty, elem);
                let sp = self.spill(vty, &val)?;
                let size = self.ctx.size_of(elem).max(1);
                let mf = if *mutable { 1 } else { 0 };
                self.rt_str_fn("utiny_rc_new", "ptr", &["ptr", "i64", "i32"]);
                let r = self.v();
                self.line(format!(
                    "{r} = call ptr @utiny_rc_new(ptr {sp}, i64 {size}, i32 {mf})"
                ));
                self.push(*rc_ty, r);
            }
            InstructionV2::RcClone { rc_ty } => {
                let (_, rc) = self.pop()?;
                self.rt_str_fn("utiny_rc_clone", "ptr", &["ptr"]);
                let r = self.v();
                self.line(format!("{r} = call ptr @utiny_rc_clone(ptr {rc})"));
                self.push(*rc_ty, r);
            }
            InstructionV2::RcDropAt { .. } => {
                let (_, rc) = self.pop()?;
                self.rt_str_fn("utiny_rc_drop", "void", &["ptr"]);
                self.line(format!("call void @utiny_rc_drop(ptr {rc})"));
            }
            InstructionV2::RcDerefAt { rc_ty, .. } => {
                let (_, rc) = self.pop()?;
                let elem = match self.ctx.kind(*rc_ty)? {
                    TypeKind::Rc { elem } => *elem,
                    _ => unreachable!(),
                };
                let e_llvm = self.llvm_ty(elem)?;
                let align = self.ctx.align_of(elem);
                let outp = self.v();
                self.line(format!("{outp} = alloca {e_llvm}, align {align}"));
                self.rt_str_fn("utiny_rc_deref", "void", &["ptr", "ptr"]);
                self.line(format!("call void @utiny_rc_deref(ptr {rc}, ptr {outp})"));
                let r = self.v();
                self.line(format!("{r} = load {e_llvm}, ptr {outp}, align {align}"));
                self.push(elem, r);
            }
            InstructionV2::RcAsPtrAt { out_ptr_ty, .. } => {
                let (_, rc) = self.pop()?;
                self.rt_str_fn("utiny_rc_as_ptr", "ptr", &["ptr"]);
                let r = self.v();
                self.line(format!("{r} = call ptr @utiny_rc_as_ptr(ptr {rc})"));
                self.push(*out_ptr_ty, r);
            }
            InstructionV2::RcStrongCount { .. } => {
                let (_, rc) = self.pop()?;
                self.rt_str_fn("utiny_rc_strong_count", "i64", &["ptr"]);
                let r = self.v();
                self.line(format!("{r} = call i64 @utiny_rc_strong_count(ptr {rc})"));
                let u64_ty = self.find_int_ty(IntWidth::I64, false)?;
                self.push(u64_ty, r);
            }
            InstructionV2::RefCellNewAt { cell_ty, .. } => {
                let (vty, val) = self.pop()?;
                let elem = match self.ctx.kind(*cell_ty)? {
                    TypeKind::RefCell { elem } => *elem,
                    _ => unreachable!(),
                };
                debug_assert_eq!(vty, elem);
                let sp = self.spill(vty, &val)?;
                let size = self.ctx.size_of(elem).max(1);
                self.rt_str_fn("utiny_refcell_new", "ptr", &["ptr", "i64"]);
                let r = self.v();
                self.line(format!(
                    "{r} = call ptr @utiny_refcell_new(ptr {sp}, i64 {size})"
                ));
                self.push(*cell_ty, r);
            }
            InstructionV2::RefCellBorrowAt {
                cell_ty,
                ptr_ty,
                mutable,
                ..
            } => {
                let (_, c) = self.pop()?;
                let mf = if *mutable { 1 } else { 0 };
                self.rt_str_fn("utiny_refcell_borrow", "ptr", &["ptr", "i32"]);
                let r = self.v();
                self.line(format!(
                    "{r} = call ptr @utiny_refcell_borrow(ptr {c}, i32 {mf})"
                ));
                self.push(*ptr_ty, r);
                let _ = cell_ty;
            }
            InstructionV2::RefCellReleaseAt { mutable, .. } => {
                let (_, c) = self.pop()?;
                let mf = if *mutable { 1 } else { 0 };
                self.rt_str_fn("utiny_refcell_release", "void", &["ptr", "i32"]);
                self.line(format!(
                    "call void @utiny_refcell_release(ptr {c}, i32 {mf})"
                ));
            }
            _ => unreachable!("instruction is not part of the rc family"),
        }
        Ok(())
    }
}
