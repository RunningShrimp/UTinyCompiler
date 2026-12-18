//! GNU `__builtin_types_compatible_p(type1, type2)` in the body-expression
//! channel (W9-D; kernel `nospec-branch.h:671` and the `static_branch_*`
//! family). Both arguments are type names; the predicate folds to an int
//! constant (1 compatible / 0 incompatible) at parse time, so the native
//! `c11-emit` channel only ever sees the folded literal.
//!
//! Semantics measured against `clang 21.1.8 -std=gnu11` (2026-12-19):
//! top-level qualifiers are ignored (`const int`/int -> 1, `int * const`/
//! `int *` -> 1) while pointee qualifiers are significant (`char *`/
//! `const char *` -> 0); an array of unknown bound is compatible with the
//! bounded array of the same element type (C11 6.2.7 composite) but arrays
//! are never compatible with pointers; `typeof(lvalue)` drops top-level
//! qualifiers (`typeof(*cp)` over a `const struct S *` matches `struct S`);
//! distinct struct tags are incompatible and `enum` is not compatible with
//! `int`.

use super::*;

impl<'a> BodyLowerer<'a, '_, '_> {
    /// Parses the two type-name operands and folds the compatibility answer
    /// into an `int` literal. A non-type-name argument or a wrong arity
    /// surfaces through the ordinary type-name parse diagnostics (clang:
    /// "unknown type name" / "type trait requires 2 arguments") — a clear
    /// diagnostic, never a panic; no IR block is touched, so the construct is
    /// also safe under an earlier in-TU error (no-IR mode) and in unreachable
    /// code.
    pub(super) fn parse_types_compatible_p_body(&mut self, span: Range<usize>) -> C11Result<Expr> {
        self.index += 1;
        self.expect_sym("(")?;
        let first = self.parse_compatible_p_type_name()?;
        self.expect_sym(",")?;
        let second = self.parse_compatible_p_type_name()?;
        let end = self.expect_sym(")")?.end;
        let compatible = c11_types_compatible(&first, &second, self.env);
        Ok(Expr::IntLit(
            C11Type::Int,
            u64::from(compatible),
            span.start..end,
        ))
    }

    /// One type-name operand: specifier-qualifier list plus abstract
    /// declarator, the same path `sizeof(type)` uses. The qualifier set
    /// returned beside the type is the *top-level* qualifier in this parser's
    /// representation (`parse_pointer_stars` stores pointee quals inside the
    /// `Pointer` type), so dropping it here implements the measured
    /// top-level-qualifier-ignoring rule exactly.
    fn parse_compatible_p_type_name(&mut self) -> C11Result<C11Type> {
        let (base, quals) = parse_type_specifier_with_quals(
            self.tokens,
            &mut self.index,
            self.file,
            self.source_len,
            self.env,
        )?;
        let (ty, _) = parse_pointer_stars(
            base,
            quals,
            self.tokens,
            &mut self.index,
            self.file,
            self.env,
        )?;
        parse_array_suffixes(
            ty,
            self.tokens,
            &mut self.index,
            self.file,
            self.source_len,
            self.env,
        )
    }
}
