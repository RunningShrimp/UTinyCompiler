use super::*;

impl<'a> FnLowerer<'a, '_, '_, '_> {
    pub(super) fn parse_deref_assign(&mut self) -> Go1Result<()> {
        let star = self.cursor.tokens.next().expect("*");
        let ptr_expr = self.parse_operand()?;
        let ptr_ty = ptr_expr.concrete_ty();
        let GoType::Pointer(target) = self.env.underlying(&ptr_ty).clone() else {
            return Err(go1_error(
                self.cursor.file,
                star.span.clone(),
                "E-TYPE-OPERATOR",
                "type_check",
                "cannot dereference non-pointer expression",
            ));
        };
        let ptr_ir = self.env.intern_ir(&ptr_ty);
        // Store targets through an obvious-nil pointer are undefined exactly
        // like loads; primary_deref only guards the load path, so guard the
        // assignment/inc-dec lowering here too (TEST-CHK-MEM-CONC-01 go1
        // store-target half).
        let deref_span = star.span.start..ptr_expr.span.end;
        self.check_nil_deref(&ptr_expr, &deref_span)?;
        if let Some(inc_op) = match self.cursor.peek().map(|t| t.text) {
            Some("++") => Some(BinOp::Add),
            Some("--") => Some(BinOp::Sub),
            _ => None,
        } {
            let op_span = self.cursor.tokens.next().unwrap().span.clone();
            let ptr_slot = self.new_local(&ptr_ty, ptr_expr.span.clone())?;
            self.emit_expr(&ptr_expr, &ptr_ty)?;
            self.emit(InstructionV2::StoreLocal(ptr_slot));
            let deref_expr = Expr {
                span: star.span.start..ptr_expr.span.end,
                ty: Some((*target).clone()),
                multi: Vec::new(),
                kind: ExprKind::Deref(Box::new(Expr {
                    span: ptr_expr.span.clone(),
                    ty: Some(ptr_ty.clone()),
                    multi: Vec::new(),
                    kind: ExprKind::Load(ptr_slot),
                })),
            };
            let one = Expr {
                span: op_span.clone(),
                ty: None,
                multi: Vec::new(),
                kind: ExprKind::Const(ConstValue::Int(BigInt::one())),
            };
            let bin = self.check_binary(inc_op, op_span, deref_expr, one)?;
            self.emit(InstructionV2::LoadLocal(ptr_slot));
            self.emit_expr(&bin, &target)?;
            self.emit(InstructionV2::StorePtrAt {
                ptr_ty: ptr_ir,
                volatile: false,
                atomic: false,
                source: self.span(&star.span),
            });
            return Ok(());
        }
        self.cursor.expect("=")?;
        let rhs = self.parse_expr(1)?;
        self.check_assignable(&rhs, &target, None, "E-TYPE-ASSIGN")?;
        self.emit_expr(&ptr_expr, &ptr_ty)?;
        let pslot = self.new_local(&ptr_ty, ptr_expr.span.clone())?;
        self.emit(InstructionV2::StoreLocal(pslot));
        self.emit_expr(&rhs, &target)?;
        let vslot = self.new_local(&target, rhs.span.clone())?;
        self.emit(InstructionV2::StoreLocal(vslot));
        self.emit(InstructionV2::LoadLocal(pslot));
        self.emit(InstructionV2::LoadLocal(vslot));
        self.emit(InstructionV2::StorePtrAt {
            ptr_ty: ptr_ir,
            volatile: false,
            atomic: false,
            source: self.span(&star.span),
        });
        Ok(())
    }
}
