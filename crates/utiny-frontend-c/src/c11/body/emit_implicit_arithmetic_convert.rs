use super::*;

impl<'a> BodyLowerer<'a, '_, '_> {
    /// Emits the C11 arithmetic conversion between two arithmetic types,
    /// including the enum wrapper the frontend puts around an enum's
    /// underlying integer type.
    pub(super) fn emit_implicit_arithmetic_convert(
        &mut self,
        from: &C11Type,
        to: &C11Type,
        span: &Range<usize>,
    ) -> C11Result<()> {
        let from_unwrapped = if matches!(from, C11Type::Enum(_)) {
            let under = self.env.unwrap_enum(from).clone();
            self.emit_unwrap_enum(from, &under);
            under
        } else {
            from.clone()
        };
        let (to_unwrapped, wrap_enum_back) = if matches!(to, C11Type::Enum(_)) {
            (self.env.unwrap_enum(to).clone(), Some(to.clone()))
        } else {
            (to.clone(), None)
        };

        let from_ir = self.env.intern_ir(&from_unwrapped);
        let to_ir = self.env.intern_ir(&to_unwrapped);
        if from_ir != to_ir {
            let src = self.span(span);
            let i32_id = self.env.table.i32_id();
            if to_unwrapped == C11Type::Bool {
                self.emit(InstructionV2::CastAt {
                    from: from_ir,
                    to: to_ir,
                    mode: CastMode::ScalarToBool,
                    source: src,
                });
            } else if from_unwrapped == C11Type::Bool {
                if to_unwrapped.is_integer() {
                    self.emit(InstructionV2::CastAt {
                        from: from_ir,
                        to: to_ir,
                        mode: CastMode::BoolToInt,
                        source: src,
                    });
                } else if to_unwrapped.is_real_float() {
                    self.emit(InstructionV2::CastAt {
                        from: from_ir,
                        to: i32_id,
                        mode: CastMode::BoolToInt,
                        source: src.clone(),
                    });
                    self.emit(InstructionV2::CastAt {
                        from: i32_id,
                        to: to_ir,
                        mode: CastMode::IntToFloat,
                        source: src,
                    });
                } else {
                    let f_id = self
                        .env
                        .table
                        .float_id(to_unwrapped.float_width().expect("complex"));
                    self.emit(InstructionV2::CastAt {
                        from: from_ir,
                        to: i32_id,
                        mode: CastMode::BoolToInt,
                        source: src.clone(),
                    });
                    self.emit(InstructionV2::CastAt {
                        from: i32_id,
                        to: f_id,
                        mode: CastMode::IntToFloat,
                        source: src.clone(),
                    });
                    self.emit(InstructionV2::CastAt {
                        from: f_id,
                        to: to_ir,
                        mode: CastMode::FloatToComplex,
                        source: src,
                    });
                }
            } else if from_unwrapped.is_integer() && to_unwrapped.is_integer() {
                self.emit(InstructionV2::CastAt {
                    from: from_ir,
                    to: to_ir,
                    mode: CastMode::IntToInt,
                    source: src,
                });
            } else if from_unwrapped.is_integer() && to_unwrapped.is_real_float() {
                self.emit(InstructionV2::CastAt {
                    from: from_ir,
                    to: to_ir,
                    mode: CastMode::IntToFloat,
                    source: src,
                });
            } else if from_unwrapped.is_integer() && to_unwrapped.is_complex() {
                let f_id = self
                    .env
                    .table
                    .float_id(to_unwrapped.float_width().expect("complex"));
                self.emit(InstructionV2::CastAt {
                    from: from_ir,
                    to: f_id,
                    mode: CastMode::IntToFloat,
                    source: src.clone(),
                });
                self.emit(InstructionV2::CastAt {
                    from: f_id,
                    to: to_ir,
                    mode: CastMode::FloatToComplex,
                    source: src,
                });
            } else if from_unwrapped.is_real_float() && to_unwrapped.is_integer() {
                self.emit(InstructionV2::CastAt {
                    from: from_ir,
                    to: to_ir,
                    mode: CastMode::FloatToIntC11,
                    source: src,
                });
            } else if from_unwrapped.is_real_float() && to_unwrapped.is_real_float() {
                self.emit(InstructionV2::CastAt {
                    from: from_ir,
                    to: to_ir,
                    mode: CastMode::FloatToFloat,
                    source: src,
                });
            } else if from_unwrapped.is_real_float() && to_unwrapped.is_complex() {
                self.emit(InstructionV2::CastAt {
                    from: from_ir,
                    to: to_ir,
                    mode: CastMode::FloatToComplex,
                    source: src,
                });
            } else if from_unwrapped.is_complex() && to_unwrapped.is_complex() {
                self.emit(InstructionV2::CastAt {
                    from: from_ir,
                    to: to_ir,
                    mode: CastMode::ComplexToComplex,
                    source: src,
                });
            } else if from_unwrapped.is_complex() && to_unwrapped.is_real_float() {
                let elem_ty = self
                    .env
                    .table
                    .float_id(from_unwrapped.float_width().expect("complex"));
                self.emit(InstructionV2::ComplexOpAt {
                    ty: from_ir,
                    op: ComplexOp::Real,
                    source: src.clone(),
                });
                if elem_ty != to_ir {
                    self.emit(InstructionV2::CastAt {
                        from: elem_ty,
                        to: to_ir,
                        mode: CastMode::FloatToFloat,
                        source: src,
                    });
                }
            } else if from_unwrapped.is_complex() && to_unwrapped.is_integer() {
                let elem_ty = self
                    .env
                    .table
                    .float_id(from_unwrapped.float_width().expect("complex"));
                self.emit(InstructionV2::ComplexOpAt {
                    ty: from_ir,
                    op: ComplexOp::Real,
                    source: src.clone(),
                });
                self.emit(InstructionV2::CastAt {
                    from: elem_ty,
                    to: to_ir,
                    mode: CastMode::FloatToIntC11,
                    source: src,
                });
            }
        }
        if let Some((bits, signed)) = to_unwrapped.bitint_width() {
            self.emit_bitint_mask(bits, signed, span);
        }
        if let Some(enum_target) = wrap_enum_back {
            let enum_ir = self.env.intern_ir(&enum_target);
            self.emit(InstructionV2::WrapNamed {
                from: to_ir,
                to: enum_ir,
            });
        }
        Ok(())
    }
}
