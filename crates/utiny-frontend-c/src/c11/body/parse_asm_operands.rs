use super::asm_operand_spill_fn::AsmOperandSpill;
use super::*;
use utiny_ir::v2::types::TypeId;

impl<'a> BodyLowerer<'a, '_, '_> {
    /// Parses one operand list. Output operands lower to the address of the
    /// parenthesized lvalue; input operands lower to their value. The operand
    /// type follows the emitter contract: outputs carry the pointee type the
    /// asm writes through, inputs carry the value type.
    ///
    /// (AG-2: moved verbatim out of `parse_asm_statement.rs` for the 300-line
    /// source ratchet; no behavior change.)
    pub(super) fn parse_asm_operands(
        &mut self,
        is_output: bool,
        operands: &mut Vec<AsmOperandV2>,
        spill: &mut AsmOperandSpill,
    ) -> C11Result<()> {
        if self.peek_sym(":") || self.peek_sym(")") {
            return Ok(());
        }
        loop {
            let mut name = None;
            if self.consume_sym("[") {
                name = Some(match self.peek() {
                    Some(Token {
                        kind: TokenKind::Ident(text),
                        ..
                    }) => {
                        let taken = text.clone();
                        self.index += 1;
                        taken
                    }
                    _ => {
                        return Err(c11_error(
                            self.file,
                            self.current_span(),
                            "E-C11-SYNTAX",
                            "parse",
                            "expected asm operand name after `[`",
                        ));
                    }
                });
                self.expect_sym("]")?;
            }
            let constraint = match self.parse_asm_string_const() {
                Ok(constraint) => constraint,
                Err(_) => {
                    return Err(c11_error(
                        self.file,
                        self.current_span(),
                        "E-C11-SYNTAX",
                        "parse",
                        "expected asm operand constraint string",
                    ));
                }
            };
            // `+` marks a read-write output: the emitter prints the same
            // dereferenced pointer form and the downstream compiler reads the
            // initial value through it.
            let head = constraint.trim_start().as_bytes().first().copied();
            let starts_output = head == Some(b'=') || head == Some(b'+');
            if is_output != starts_output {
                return Err(c11_error(
                    self.file,
                    self.current_span(),
                    "E-C11-SYNTAX",
                    "parse",
                    if is_output {
                        "asm output operand constraint must start with `=`"
                    } else {
                        "asm input operand constraint must not start with `=`"
                    },
                ));
            }
            self.expect_sym("(")?;
            let expr = self.parse_expr()?;
            self.check_asm_memory_operand_null(&expr, &constraint, is_output)?;
            let spilled = self.spill_asm_operands_before(spill, &expr, &expr.span())?;
            let (ty, value_ty) = if is_output {
                let ptr_ty = self.lower_addr_of(&expr, &expr.span())?;
                let C11Type::Pointer { ref target, .. } = ptr_ty else {
                    return Err(c11_error(
                        self.file,
                        expr.span(),
                        "E-C11-LVALUE",
                        "type_check",
                        "asm output operand must be a modifiable lvalue",
                    ));
                };
                let ty = self.env.intern_ir(target);
                (ty, ptr_ty)
            } else {
                self.lower_asm_input_operand(&expr, &constraint)?
            };
            self.finish_asm_operand(spill, spilled, &value_ty, &expr.span())?;
            self.expect_sym(")")?;
            operands.push(AsmOperandV2 {
                name,
                constraint,
                ty,
                is_output,
            });
            if !self.consume_sym(",") {
                break;
            }
        }
        Ok(())
    }

    /// Lowers an asm input operand.
    ///
    /// Memory-operand contract: every `"m"` input denotes the original lvalue
    /// object's storage (like an output), never a value copy, and a non-lvalue
    /// `"m"` input is rejected. `movw %%fs:%1,%0` with `"m"(*ptr)` must bind
    /// `%1` to `*ptr`'s address: lowering a copy would emit a segment-less load
    /// of `*ptr` and apply `%fs:` to the copy's stack slot instead.
    ///
    /// Arrays, struct/union lvalues and scalar/pointer lvalues with the exact
    /// `m` constraint address their storage. A constraint that merely includes
    /// `m` as one alternative (`rm`, `m|r`) is rejected for arrays (the
    /// downstream compiler could pick a non-memory alternative and the decayed
    /// pointer would be miscompiled); every other constraint keeps the value
    /// path as before.
    fn lower_asm_input_operand(
        &mut self,
        expr: &Expr,
        constraint: &str,
    ) -> C11Result<(TypeId, C11Type)> {
        if constraint == "m" {
            if let Expr::Generic { ctrl, assocs, span } = expr {
                let chosen = self.select_generic_expr(ctrl, assocs, span)?;
                return self.lower_asm_input_operand(&chosen, constraint);
            }
            if !self.asm_input_lvalue(expr)? {
                return Err(self.asm_operand_error(
                    expr,
                    "invalid lvalue in asm input for constraint 'm': a memory operand must be an lvalue",
                ));
            }
        }
        let static_ty = self.expr_static_ty(expr);
        let array_ty = static_ty.as_ref().map(|t| t.strip_aligned());
        match array_ty {
            Some(C11Type::Array(elem, _)) if constraint == "m" => {
                // `extern T name[]` carries a length-1 placeholder in the
                // C11 type environment; it has no known storage size. Only
                // the visible file-scope binding is sizeless: a local array
                // shadowing the name owns its real storage.
                if let Expr::Var(name, _) = expr
                    && self.binding_is_file_scope_unsized_extern(name)
                {
                    return self.lower_sizeless_array_memory_input(expr, elem);
                }
                // String literals are array lvalues but have no addressable
                // declaration expression of their own; lower their value
                // pointer and retype it as a pointer to the array object.
                if matches!(expr, Expr::StringLit(..) | Expr::WideStringLit(..)) {
                    let arr_ty = static_ty.clone().expect("array static type");
                    let val_ty = self.lower_expr_decayed(expr)?;
                    return self.cast_array_memory_input(expr, &val_ty, &arr_ty);
                }
                let ptr_ty = self.lower_addr_of(expr, &expr.span())?;
                let C11Type::Pointer { ref target, .. } = ptr_ty else {
                    return Err(self.asm_operand_error(
                        expr,
                        "asm array memory operand must be addressable",
                    ));
                };
                if !matches!(target.strip_aligned(), C11Type::Array(..)) {
                    return Err(self.asm_operand_error(
                        expr,
                        "asm array memory operand must address an array",
                    ));
                }
                let ty = self.env.intern_ir(target);
                Ok((ty, ptr_ty))
            }
            Some(C11Type::IncompleteArray(elem)) if constraint == "m" => {
                self.lower_sizeless_array_memory_input(expr, elem)
            }
            Some(C11Type::Vla(elem)) if constraint == "m" => {
                self.lower_sizeless_array_memory_input(expr, elem)
            }
            Some(C11Type::Struct(_) | C11Type::Union(_)) if constraint == "m" => {
                self.lower_aggregate_memory_input(expr)
            }
            Some(C11Type::Array(..) | C11Type::IncompleteArray(..) | C11Type::Vla(..))
                if constraint_has_m(constraint) =>
            {
                Err(self.asm_operand_error(
                    expr,
                    &format!(
                        "asm array operand cannot use constraint \"{constraint}\": an array requires the exact `m` constraint"
                    ),
                ))
            }
            _ if constraint == "m" => self.lower_scalar_memory_input(expr),
            _ => {
                let val_ty = self.lower_expr_decayed(expr)?;
                let ty = self.env.intern_ir(&val_ty);
                Ok((ty, val_ty))
            }
        }
    }

    /// An incomplete array or VLA has no compile-time size. Route it through
    /// the aggregate memory path with array length 0 so LIR's existing
    /// "aggregate operand needs a known non-zero size" refusal
    /// (`E-LIR-UNSUPPORTED-TYPE`) rejects it; it never reaches codegen.
    fn lower_sizeless_array_memory_input(
        &mut self,
        expr: &Expr,
        elem: &C11Type,
    ) -> C11Result<(TypeId, C11Type)> {
        let val_ty = self.lower_expr_decayed(expr)?;
        let array_ty = C11Type::Array(Box::new(elem.clone()), 0);
        self.cast_array_memory_input(expr, &val_ty, &array_ty)
    }

    fn cast_array_memory_input(
        &mut self,
        expr: &Expr,
        val_ty: &C11Type,
        array_ty: &C11Type,
    ) -> C11Result<(TypeId, C11Type)> {
        let from = self.env.intern_ir(val_ty);
        let ptr_ty = C11Type::Pointer {
            target: Box::new(array_ty.clone()),
            quals: Qualifiers::default(),
        };
        let to = self.env.intern_ir(&ptr_ty);
        if from != to {
            self.emit(InstructionV2::CastAt {
                from,
                to,
                mode: CastMode::PtrToPtr,
                source: self.span(&expr.span()),
            });
        }
        let ty = self.env.intern_ir(array_ty);
        Ok((ty, ptr_ty))
    }

    pub(super) fn asm_operand_error(&self, expr: &Expr, message: &str) -> Box<Diagnostic> {
        c11_error(
            self.file,
            expr.span(),
            "E-C11-ASM-OPERAND",
            "type_check",
            message,
        )
    }

    /// A comma-separated clobber list; each clobber may be a run of adjacent
    /// string literals, merged into one constant.
    pub(super) fn parse_asm_clobbers(&mut self, clobbers: &mut Vec<String>) -> C11Result<()> {
        if self.peek_sym(":") || self.peek_sym(")") {
            return Ok(());
        }
        loop {
            let clobber = match self.parse_asm_string_const() {
                Ok(clobber) => clobber,
                Err(_) => {
                    return Err(c11_error(
                        self.file,
                        self.current_span(),
                        "E-C11-SYNTAX",
                        "parse",
                        "expected asm clobber string",
                    ));
                }
            };
            clobbers.push(clobber);
            if !self.consume_sym(",") {
                break;
            }
        }
        Ok(())
    }
}

/// Whether `m` is one of the `|`-separated constraint alternatives, after
/// trimming each alternative (so `rm`, `mr`, `m|r` and `" m "` all count).
fn constraint_has_m(constraint: &str) -> bool {
    constraint.split('|').any(|alt| alt.trim().contains('m'))
}
