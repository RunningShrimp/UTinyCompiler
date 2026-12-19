use super::*;

impl<'a> BodyLowerer<'a, '_, '_> {
    /// C11 6.3.2.1p3 where a value is needed but no target type names it (a
    /// condition, the operand of `!`): an array operand becomes a pointer to
    /// its first element through the array-to-pointer conversion every value
    /// context applies (`int *p = a;`); a VLA operand already carries that
    /// pointer. Value-path arrays take this road too — `lower_expr_decayed`
    /// needs an addressable array (W9M-1).
    pub(in crate::c11::body) fn decay_array_operand(
        &mut self,
        ty: C11Type,
        span: &Range<usize>,
    ) -> C11Result<C11Type> {
        match ty {
            C11Type::Array(..) => {
                let ptr = match &ty {
                    C11Type::Array(elem, _) => C11Type::Pointer {
                        target: elem.clone(),
                        quals: Qualifiers::default(),
                    },
                    _ => unreachable!(),
                };
                self.emit_implicit_convert(&ty, &ptr, span)?;
                Ok(ptr)
            }
            C11Type::Vla(elem) => {
                let ptr = C11Type::Pointer {
                    target: elem,
                    quals: Qualifiers::default(),
                };
                self.env.intern_ir(&ptr);
                Ok(ptr)
            }
            other => Ok(other),
        }
    }
}
