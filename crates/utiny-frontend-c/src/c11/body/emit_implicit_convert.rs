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
        if c11_types_compatible(from, to, self.env) {
            return Ok(());
        }
        if self.emit_implicit_pointer_convert(from, to, span)? {
            return Ok(());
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
