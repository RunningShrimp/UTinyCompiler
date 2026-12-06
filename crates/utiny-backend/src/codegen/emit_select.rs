use super::*;

impl<'e, 'a> FuncCodegen<'e, 'a> {
    // ------------------------------------------------------------- select lowering

    pub(super) fn emit_select(
        &mut self,
        cases: &[utiny_ir::v2::inst::SelectCaseOp],
        has_default: bool,
        site_id: u32,
    ) -> DiagnosticResult<()> {
        use utiny_ir::v2::inst::SelectCaseOp;
        // 1. pop operands per case (VM reverse order) and park them in allocas
        struct CaseCtx {
            chan: String,
            val_ptr: Option<String>,
            esize: u64,
            is_send: bool,
            dst_slot: Option<usize>,
            ok_slot: Option<usize>,
            elem_ty: TypeId,
        }
        let mut ctxs: Vec<CaseCtx> = Vec::with_capacity(cases.len());
        for c in cases.iter().rev() {
            match c {
                SelectCaseOp::Send { chan_ty } => {
                    let (vty, val) = self.pop()?;
                    let (_, ch) = self.pop()?;
                    let elem = match self.ctx.kind(*chan_ty)? {
                        TypeKind::Chan { elem, .. } => *elem,
                        _ => unreachable!(),
                    };
                    debug_assert_eq!(vty, elem);
                    let vptr = self.spill(vty, &val)?;
                    ctxs.push(CaseCtx {
                        chan: ch,
                        val_ptr: Some(vptr),
                        esize: self.ctx.size_of(elem).max(1),
                        is_send: true,
                        dst_slot: None,
                        ok_slot: None,
                        elem_ty: elem,
                    });
                }
                SelectCaseOp::Recv {
                    chan_ty,
                    dst_slot,
                    ok_slot,
                } => {
                    let (_, ch) = self.pop()?;
                    let elem = match self.ctx.kind(*chan_ty)? {
                        TypeKind::Chan { elem, .. } => *elem,
                        _ => unreachable!(),
                    };
                    ctxs.push(CaseCtx {
                        chan: ch,
                        val_ptr: None,
                        esize: self.ctx.size_of(elem).max(1),
                        is_send: false,
                        dst_slot: *dst_slot,
                        ok_slot: *ok_slot,
                        elem_ty: elem,
                    });
                }
            }
        }
        ctxs.reverse();
        let sid = site_id as usize;
        // VM contract: SelectAt pushes the selected case index (i64), or cases.len()
        // when the default case is taken. Route it through a temp alloca across branches.
        let sel_idx_slot = self.v();
        self.line(format!("{sel_idx_slot} = alloca i64, align 8"));
        // 2. evaluation loop: first ready case wins; else default or park+retry
        self.line(format!("br label %select_{sid}_check0"));
        for (i, cc) in ctxs.iter().enumerate() {
            let _ = writeln!(self.out, "select_{sid}_check{i}:");
            let probe = if cc.is_send {
                "utiny_chan_send_ready"
            } else {
                "utiny_chan_recv_ready"
            };
            self.rt_str_fn(probe, "i1", &["ptr"]);
            let r = self.v();
            self.line(format!(
                "{r} = call i1 @{probe}(ptr {chan})",
                chan = cc.chan
            ));
            let next = if i + 1 < ctxs.len() {
                format!("select_{sid}_check{}", i + 1)
            } else if has_default {
                format!("select_{sid}_default")
            } else {
                format!("select_{sid}_park")
            };
            self.line(format!(
                "br i1 {r}, label %select_{sid}_case{i}, label %{next}"
            ));
        }
        if has_default {
            let _ = writeln!(self.out, "select_{sid}_default:");
            self.line(format!(
                "store i64 {}, ptr {sel_idx_slot}, align 8",
                ctxs.len()
            ));
            self.line(format!("br label %select_{sid}_done"));
        } else {
            let _ = writeln!(self.out, "select_{sid}_park:");
            for cc in &ctxs {
                self.rt_str_fn(
                    "utiny_select_wait_register",
                    "void",
                    &["ptr", "i32", "ptr", "i64"],
                );
                let vp = cc.val_ptr.clone().unwrap_or_else(|| "null".to_owned());
                let is_send = if cc.is_send { 1 } else { 0 };
                self.line(format!(
                    "call void @utiny_select_wait_register(ptr {chan}, i32 {is_send}, ptr {vp}, i64 {esize})",
                    chan = cc.chan,
                    esize = cc.esize
                ));
            }
            self.rt_str_fn("utiny_select_wait_park", "void", &[]);
            self.line("call void @utiny_select_wait_park()");
            self.rt_str_fn("utiny_select_wait_cleanup", "void", &[]);
            self.line("call void @utiny_select_wait_cleanup()");
            self.line(format!("br label %select_{sid}_check0"));
        }
        // 3. case bodies
        for (i, cc) in ctxs.iter().enumerate() {
            let _ = writeln!(self.out, "select_{sid}_case{i}:");
            if cc.is_send {
                self.rt_str_fn("utiny_chan_send", "void", &["ptr", "ptr"]);
                let vp = cc.val_ptr.clone().expect("send case has val");
                self.line(format!(
                    "call void @utiny_chan_send(ptr {chan}, ptr {vp})",
                    chan = cc.chan
                ));
            } else {
                let elem_llvm = self.llvm_ty(cc.elem_ty)?;
                let align = self.ctx.align_of(cc.elem_ty);
                let outp = self.v();
                self.line(format!("{outp} = alloca {elem_llvm}, align {align}"));
                let okp = self.v();
                self.line(format!("{okp} = alloca i8, align 1"));
                self.rt_str_fn("utiny_chan_recv", "void", &["ptr", "ptr", "ptr"]);
                self.line(format!(
                    "call void @utiny_chan_recv(ptr {chan}, ptr {outp}, ptr {okp})",
                    chan = cc.chan
                ));
                if let Some(dst) = cc.dst_slot {
                    let r = self.v();
                    self.line(format!("{r} = load {elem_llvm}, ptr {outp}, align {align}"));
                    let (_, ptr) = self.locals[dst].clone().ok_or_else(|| {
                        native_codegen_error("E-IR-LOCAL", "select dst slot missing", "")
                    })?;
                    self.line(format!("store {elem_llvm} {r}, ptr {ptr}, align {align}"));
                }
                if let Some(ok_slot) = cc.ok_slot {
                    let ok8 = self.v();
                    self.line(format!("{ok8} = load i8, ptr {okp}, align 1"));
                    let ok1 = self.v();
                    self.line(format!("{ok1} = icmp ne i8 {ok8}, 0"));
                    let (_, ptr) = self.locals[ok_slot].clone().ok_or_else(|| {
                        native_codegen_error("E-IR-LOCAL", "select ok slot missing", "")
                    })?;
                    self.line(format!("store i1 {ok1}, ptr {ptr}, align 1"));
                }
            }
            self.line(format!("store i64 {i}, ptr {sel_idx_slot}, align 8"));
            self.line(format!("br label %select_{sid}_done"));
        }
        let _ = writeln!(self.out, "select_{sid}_done:");
        let idx = self.v();
        self.line(format!("{idx} = load i64, ptr {sel_idx_slot}, align 8"));
        let i64_ty = self.find_int_ty(IntWidth::I64, true)?;
        self.push(i64_ty, idx);
        Ok(())
    }

    // ------------------------------------------------------------- assert helpers

    pub(super) fn emit_iface_assert_comma_ok(
        &mut self,
        target_iface: TypeId,
        new_hdr: &str,
        payload: &str,
        okc: &str,
    ) -> DiagnosticResult<()> {
        let a = self.v();
        self.line(format!(
            "{a} = insertvalue {{ptr, ptr}} undef, ptr {new_hdr}, 0"
        ));
        let b = self.v();
        self.line(format!(
            "{b} = insertvalue {{ptr, ptr}} {a}, ptr {payload}, 1"
        ));
        let sel = self.v();
        self.line(format!(
            "{sel} = select i1 {okc}, {{ptr, ptr}} {b}, {{ptr, ptr}} zeroinitializer"
        ));
        self.push(target_iface, sel);
        self.push(TypeId(1), okc.to_owned());
        Ok(())
    }

    pub(super) fn emit_concrete_assert_comma_ok(
        &mut self,
        target_ty: TypeId,
        payload: &str,
        okc: &str,
    ) -> DiagnosticResult<()> {
        let t_llvm = self.llvm_ty(target_ty)?;
        let align = self.ctx.align_of(target_ty);
        // nil-interface payloads are null: route the load through a zero page so the
        // comma-ok path never dereferences null (loaded bytes are discarded by select).
        self.em.decl("@\"__zero_page\" = private unnamed_addr constant [65536 x i8] zeroinitializer, align 16");
        let sp = self.v();
        self.line(format!(
            "{sp} = select i1 {okc}, ptr {payload}, ptr @\"__zero_page\""
        ));
        let loaded = self.v();
        self.line(format!("{loaded} = load {t_llvm}, ptr {sp}, align {align}"));
        let sel = self.v();
        self.line(format!(
            "{sel} = select i1 {okc}, {t_llvm} {loaded}, {t_llvm} zeroinitializer"
        ));
        self.push(target_ty, sel);
        self.push(TypeId(1), okc.to_owned());
        Ok(())
    }

    pub(super) fn find_type_id(&self, kind: TypeKind) -> DiagnosticResult<TypeId> {
        // Fixed prefix slots for canonical scalars.
        match kind {
            TypeKind::String => Ok(TypeId(14)),
            _ => Err(native_codegen_error(
                "E-IR-TYPE",
                "unsupported canonical type",
                "",
            )),
        }
    }

    /// Locates the `TypeKind::DynValue` type id in the program type table.
    pub(super) fn dyn_ty(&self) -> DiagnosticResult<TypeId> {
        for (i, k) in self.em.table.entries().iter().enumerate() {
            if matches!(k, TypeKind::DynValue) {
                return Ok(TypeId(i as u32));
            }
        }
        Err(native_codegen_error(
            "E-IR-TYPE",
            "DynValue type not present in type table",
            "the frontend must intern TypeKind::DynValue before emitting Dyn instructions",
        ))
    }

    pub(super) fn find_int_ty(&self, width: IntWidth, signed: bool) -> DiagnosticResult<TypeId> {
        let slot = match (width, signed) {
            (IntWidth::I8, true) => 2,
            (IntWidth::I8, false) => 3,
            (IntWidth::I16, true) => 4,
            (IntWidth::I16, false) => 5,
            (IntWidth::I32, true) => 6,
            (IntWidth::I32, false) => 7,
            (IntWidth::I64, true) => 8,
            (IntWidth::I64, false) => 9,
        };
        Ok(TypeId(slot))
    }
}
