use super::*;

impl<'a> BodyLowerer<'a, '_, '_> {
    /// Emits the pointer-shaped half of `emit_implicit_convert`.
    ///
    /// Returns `Ok(true)` when the pair was handled here and `Ok(false)`
    /// when the pair is not pointer-shaped and the arithmetic path has to
    /// decide. `nullptr_t`, `void *` and variable-length-array conversions
    /// are C11's implicit conversions to and from the null pointer.
    pub(super) fn emit_implicit_pointer_convert(
        &mut self,
        from: &C11Type,
        to: &C11Type,
        span: &Range<usize>,
    ) -> C11Result<bool> {
        if *from == C11Type::Nullptr {
            match to {
                C11Type::Nullptr => return Ok(true),
                C11Type::Pointer { .. } | C11Type::FuncPtr { .. } => {
                    self.emit(InstructionV2::Drop);
                    let tir = self.env.intern_ir(to);
                    self.emit(InstructionV2::ConstNull(tir));
                    return Ok(true);
                }
                C11Type::Bool => {
                    self.emit(InstructionV2::Drop);
                    self.emit(InstructionV2::ConstBool(false));
                    return Ok(true);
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
        if matches!(from, C11Type::Pointer { target, .. } if target.strip_aligned() == &C11Type::Void)
        {
            if matches!(to, C11Type::Pointer { .. }) {
                self.emit_pointer_cast(from, to, span);
                return Ok(true);
            }
            if matches!(to, C11Type::FuncPtr { .. }) {
                self.emit(InstructionV2::Drop);
                let tir = self.env.intern_ir(to);
                self.emit(InstructionV2::ConstNull(tir));
                return Ok(true);
            }
        }
        // C11 6.3.2.1p3: a function designator (function name) decays to a
        // pointer to the function in every context except sizeof and &.
        // W9-B: the pointer target side splits by what the slot wants:
        //   - a compatible `F *` slot takes the decayed view (the stack
        //     value is a `Func`-shaped reference; retype cast);
        //   - an object-pointer slot is implementation-defined — clang
        //     gnu11 accepts with -Wincompatible-pointer-types (warning),
        //     so utiny accepts with the same retype;
        //   - an incompatible `F *` slot keeps the E-TYPE-ASSIGN error
        //     (clang: incompatible-function-pointer-types, error).
        if let (
            C11Type::FuncPtr {
                params: p1,
                return_type: r1,
                is_variadic: v1,
            },
            C11Type::Pointer { target: t2, .. },
        ) = (from, to)
        {
            let compatible_sig = match &**t2 {
                C11Type::FuncPtr {
                    params: p2,
                    return_type: r2,
                    is_variadic: v2,
                } => {
                    v1 == v2
                        && c11_types_compatible(r1, r2, self.env)
                        && p1.len() == p2.len()
                        && p1
                            .iter()
                            .zip(p2.iter())
                            .all(|(x, y)| c11_types_compatible(x, y, self.env))
                }
                _ => true,
            };
            if compatible_sig {
                self.emit_pointer_cast(from, to, span);
                return Ok(true);
            }
        }
        if let (
            C11Type::Array(elem, _),
            C11Type::Pointer {
                target: t2,
                quals: _,
            },
        ) = (from.strip_aligned(), to)
        {
            // C11 6.3.2.1: array lvalue decays to a pointer to its first
            // element, then converts to the target pointer type. A target
            // of incomplete-array type (W5-B: `int arr[3]; a2 *p = arr;`)
            // accepts the same element type.
            if t2.strip_aligned() == &C11Type::Void
                || c11_types_compatible(elem, t2, self.env)
                || self.pointer_sign_only_compatible(elem, t2)
                || matches!(t2.strip_aligned(), C11Type::IncompleteArray(t2e)
                    if c11_types_compatible(elem, t2e, self.env))
            {
                self.emit_pointer_cast(from, to, span);
                return Ok(true);
            }
        }
        if let (C11Type::IncompleteArray(elem), C11Type::Pointer { .. }) =
            (from.strip_aligned(), to)
        {
            // W5-B (C11 6.3.2.1): an incomplete-array lvalue (the deref of a
            // pointer to it) decays to a pointer just like a sized array;
            // the stack already holds the element-address carrier.
            let elem_ptr = C11Type::Pointer {
                target: elem.clone(),
                quals: Qualifiers::default(),
            };
            self.emit_pointer_cast(&elem_ptr, to, span);
            return Ok(true);
        }
        if let (
            C11Type::Vla(elem),
            C11Type::Pointer {
                target: t2,
                quals: _,
            },
        ) = (from.strip_aligned(), to)
        {
            if **t2 == C11Type::Void
                || c11_types_compatible(elem, t2, self.env)
                || self.pointer_sign_only_compatible(elem, t2)
            {
                let elem_ptr = C11Type::Pointer {
                    target: elem.clone(),
                    quals: Qualifiers::default(),
                };
                self.emit_pointer_cast(&elem_ptr, to, span);
                return Ok(true);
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
        ) = (from.strip_aligned(), to.strip_aligned())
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
            // C11 6.5.16.1p1: the pointed-to type of the left operand has
            // all the qualifiers of the right one, so adding a top-level
            // qualifier (`char *` -> `const char *`) is a valid implicit
            // conversion. Only the immediate pointed-to type may gain the
            // qualifier: `char **` -> `const char **` stays rejected,
            // matching common C implementations.
            let qualifier_add = q2.is_const && !q1.is_const;
            if **t2 == C11Type::Void
                || **t1 == C11Type::Void
                || c11_types_compatible(t1, t2, self.env)
                || self.pointer_sign_only_compatible(t1, t2)
                || self.pointer_enum_underlying_compatible(t1, t2)
                || (qualifier_add && {
                    let mut t2_unqualified = (**t2).clone();
                    if let C11Type::Pointer { quals, .. } = &mut t2_unqualified {
                        *quals = Qualifiers::default();
                    }
                    c11_types_compatible(t1, &t2_unqualified, self.env)
                        || self.pointer_sign_only_compatible(t1, &t2_unqualified)
                })
            {
                self.emit_pointer_cast(from, to, span);
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// C11 6.7.2.2p4: an enum is compatible with a specific integer type;
    /// allow one enum pointee against an integer pointee matching that
    /// underlying type (kernel `enum pg_level *` passed as `unsigned int *`).
    fn pointer_enum_underlying_compatible(&self, a: &C11Type, b: &C11Type) -> bool {
        let a = a.strip_aligned();
        let b = b.strip_aligned();
        if matches!(a, C11Type::Enum(_)) == matches!(b, C11Type::Enum(_)) {
            return false;
        }
        let au = self.env.unwrap_enum(a).strip_aligned();
        let bu = self.env.unwrap_enum(b).strip_aligned();
        au == bu || self.pointer_sign_only_compatible(au, bu)
    }

    /// `-Wno-pointer-sign` compatibility: integer pointers of the same rank
    /// whose pointed-to types differ only in signedness convert implicitly
    /// (kernel builds with -Wno-pointer-sign). Different-width integer pointers
    /// and aggregate/non-integer differences stay incompatible.
    fn pointer_sign_only_compatible(&self, a: &C11Type, b: &C11Type) -> bool {
        use C11Type::*;
        let (a, b) = (a.strip_aligned(), b.strip_aligned());
        match (a, b) {
            (Char | SChar | UChar, Char | SChar | UChar) => a != b,
            (Short, UShort) | (UShort, Short) => true,
            (Int, UInt) | (UInt, Int) => true,
            (Long, ULong) | (ULong, Long) => true,
            (LongLong, ULongLong) | (ULongLong, LongLong) => true,
            (Int128, UInt128) | (UInt128, Int128) => true,
            _ => false,
        }
    }

    /// Emits a `PtrToPtr` cast when the two interned pointer types differ.
    fn emit_pointer_cast(&mut self, from: &C11Type, to: &C11Type, span: &Range<usize>) {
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
    }
}
