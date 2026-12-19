use super::*;

impl<'a> BodyLowerer<'a, '_, '_> {
    /// Emits the conversion C11 applies when a context expects `to` and the
    /// operand has type `from` (6.3.1.3, 6.3.1.4, 6.3.2.3).
    ///
    /// The conversion is chosen by the shape of the operand: pointer-shaped
    /// pairs go to `emit_implicit_pointer_convert`, arithmetic pairs are
    /// unwrapped from their enum representation and cast by
    /// `emit_implicit_arithmetic_convert`.
    pub(super) fn emit_implicit_convert(
        &mut self,
        from: &C11Type,
        to: &C11Type,
        span: &Range<usize>,
    ) -> C11Result<()> {
        if from.is_poisoned() || to.is_poisoned() {
            self.record_suppressed_once();
            return Ok(());
        }
        let frontend_compatible = c11_types_compatible(from, to, self.env);
        // W5-B: the incomplete-array composite rule (C11 6.2.7) makes the C
        // types compatible while their IR carriers still differ
        // (Pointer{Array{len}} vs the element carrier), so a PtrToPtr cast
        // must be emitted instead of skipping the conversion. The check is
        // the interned carrier pair itself, scoped to types that involve an
        // incomplete array anywhere inside.
        fn touches_incomplete_array(t: &C11Type) -> bool {
            match t {
                C11Type::IncompleteArray(_) => true,
                C11Type::Pointer { target, .. }
                | C11Type::Array(target, _)
                | C11Type::Aligned(target, _)
                | C11Type::Vla(target) => touches_incomplete_array(target),
                _ => false,
            }
        }
        let ir_carriers_differ = frontend_compatible
            && from != to
            && (touches_incomplete_array(from) || touches_incomplete_array(to))
            && {
                let fir = self.env.intern_ir(from);
                let tir = self.env.intern_ir(to);
                fir != tir
            };
        if frontend_compatible && !ir_carriers_differ {
            return Ok(());
        }
        if self.emit_implicit_pointer_convert(from, to, span)? {
            return Ok(());
        }
        // C11 6.3.1.2p1: any pointer converts to `_Bool`, the conversion a
        // condition applies (W9L-B1: `return res->parent;`,
        // `bool has_mmap = file->f_op->mmap;`).
        if *to == C11Type::Bool && !from.is_arithmetic() && from.is_scalar() {
            return self.emit_scalar_to_bool(from, span);
        }
        if !from.is_arithmetic() || !to.is_arithmetic() {
            let exp_s = self.env.display_name(to);
            let act_s = self.env.display_name(from);
            let mut err = c11_error(
                self.file,
                span.clone(),
                "E-TYPE-ASSIGN",
                "type_check",
                format!("incompatible types: cannot convert {act_s} to {exp_s}"),
            );
            err.expected = Some(Box::new(exp_s.into()));
            err.actual = Some(Box::new(act_s.into()));
            err.constraint_id = Some("type.assign.c11".to_owned());
            return Err(err);
        }
        self.emit_implicit_arithmetic_convert(from, to, span)
    }
}
