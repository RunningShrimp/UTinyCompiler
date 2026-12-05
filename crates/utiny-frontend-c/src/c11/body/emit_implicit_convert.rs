use super::*;

impl<'a> BodyLowerer<'a, '_, '_> {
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
        if *from == C11Type::Nullptr {
            match to {
                C11Type::Nullptr => return Ok(()),
                C11Type::Pointer { .. } | C11Type::FuncPtr { .. } => {
                    self.emit(InstructionV2::Drop);
                    let tir = self.env.intern_ir(to);
                    self.emit(InstructionV2::ConstNull(tir));
                    return Ok(());
                }
                C11Type::Bool => {
                    self.emit(InstructionV2::Drop);
                    self.emit(InstructionV2::ConstBool(false));
                    return Ok(());
                }
                _ => {
                    let exp_s = self.env.display_name(to);
                    return Err(c11_error(
                        self.file,
                        span.clone(),
                        "E-TYPE-ASSIGN",
                        "type_check",
                        format!("cannot implicitly convert `nullptr_t` to `{exp_s}`"),
                    ));
                }
            }
        }
        if matches!(from, C11Type::Pointer { target, .. } if **target == C11Type::Void) {
            if matches!(to, C11Type::Pointer { .. }) {
                let fir = self.env.intern_ir(from);
                let tir = self.env.intern_ir(to);
                if fir != tir {
                    self.emit(InstructionV2::CastAt {
                        from: fir,
                        to: tir,
                        mode: CastMode::PtrToPtr,
                        source: self.span(span),
                    });
                }
                return Ok(());
            }
            if matches!(to, C11Type::FuncPtr { .. }) {
                self.emit(InstructionV2::Drop);
                let tir = self.env.intern_ir(to);
                self.emit(InstructionV2::ConstNull(tir));
                return Ok(());
            }
        }
        if let (
            C11Type::Vla(elem),
            C11Type::Pointer {
                target: t2,
                quals: _,
            },
        ) = (from, to)
        {
            if **t2 == C11Type::Void || c11_types_compatible(elem, t2, self.env) {
                let elem_ptr = C11Type::Pointer {
                    target: elem.clone(),
                    quals: Qualifiers::default(),
                };
                let fir = self.env.intern_ir(&elem_ptr);
                let tir = self.env.intern_ir(to);
                if fir != tir {
                    self.emit(InstructionV2::CastAt {
                        from: fir,
                        to: tir,
                        mode: CastMode::PtrToPtr,
                        source: self.span(span),
                    });
                }
                return Ok(());
            }
        }
        if let (
            C11Type::Pointer {
                target: t1,
                quals: q1,
            },
            C11Type::Pointer {
                target: t2,
                quals: q2,
            },
        ) = (from, to)
        {
            if q1.is_const && !q2.is_const {
                return Err(c11_error(
                    self.file,
                    span.clone(),
                    "E-TYPE-QUALIFIER-DISCARD",
                    "type_check",
                    "implicit conversion discards 'const' qualifier from pointer target",
                ));
            }
            if **t2 == C11Type::Void
                || **t1 == C11Type::Void
                || c11_types_compatible(t1, t2, self.env)
            {
                let fir = self.env.intern_ir(from);
                let tir = self.env.intern_ir(to);
                if fir != tir {
                    self.emit(InstructionV2::CastAt {
                        from: fir,
                        to: tir,
                        mode: CastMode::PtrToPtr,
                        source: self.span(span),
                    });
                }
                return Ok(());
            }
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
