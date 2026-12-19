//! `__builtin_object_size(ptr, type)` in a function body (W12-B, GNU,
//! `c11-native/0.5` only; kernel uaccess.h:400 `ksize >
//! __builtin_object_size(dst, 1)`, ucopysize.h:47 `int sz =
//! __builtin_object_size(addr, 0)`).
//!
//! The call folds at parse time into a `size_t` literal, so it works
//! wherever the body channel parses the expression: value contexts, `case`
//! labels, array lengths, static-local and file-scope initializers. The
//! pointer operand is parsed for validity and never lowered: it is
//! unevaluated (clang 21.1.8 probe 2026-12-19: `&a[n++]` leaves `n`
//! unchanged).
//!
//! Reference values: clang 21.1.8 `-std=gnu11` x86_64 at `-O0` (probe
//! 2026-12-19, `fix/w12b/probe/clang_values*.run.txt`). With the complete
//! object the address lies in and the innermost member or array it points
//! into:
//! * type 0 and 2: the bytes left in the complete object;
//! * type 1 and 3: the bytes left in that member or array (the complete
//!   object when the address went through no member access or subscript);
//! * 0 once the byte offset is at or past the end, or before the start;
//! * "unknown" — `(size_t)-1` for types 0/1, 0 for types 2/3 — for the part
//!   that is not statically known: a pointer parameter or pointer variable
//!   has no known complete object (0/2 unknown), and only a member access
//!   through it yields a member size for 1/3 (`p->b` → `sizeof(b)`).
//!   Run-time indices are unknown.
//!
//! There is no interprocedural or post-optimization inference (clang knows
//! `char *q = &buf[3]` only at `-O2`). Known deviations: `(char *)&s + 4`
//! and `&"abc"` answer type 3 with the type 1 value where clang answers 0;
//! both values are true lower bounds.

mod operand_fn;
mod path_fn;
mod size_fn;
mod walk_fn;

use super::*;
use size_fn::{object_size, unknown_object_size};

impl<'a> BodyLowerer<'a, '_, '_> {
    /// The call at the builtin name starting at `span.start`: its folded
    /// `size_t` literal.
    pub(in crate::c11::body) fn parse_object_size_body(
        &mut self,
        span: Range<usize>,
    ) -> C11Result<Expr> {
        self.index += 1;
        self.expect_sym("(")?;
        // Parsed for validity, never lowered: the operand is unevaluated.
        let operand = self.parse_expr_no_comma()?;
        self.expect_sym(",")?;
        let type_span = self.current_span();
        let kind = self.object_size_kind(&type_span)?;
        let end = self.expect_sym(")")?.end;
        self.check_object_size_operand(&operand)?;
        let env: &C11TypeEnv = self.env;
        let known = self
            .object_path(&operand)
            .map(|path| object_size(&path, env, kind));
        let value = known.unwrap_or_else(|| unknown_object_size(kind));
        Ok(Expr::IntLit(C11Type::ULong, value, span.start..end))
    }

    /// The `type` argument: an integer constant expression in `0..=3`.
    fn object_size_kind(&mut self, span: &Range<usize>) -> C11Result<u8> {
        let parsed = parse_const_i128(
            self.tokens,
            &mut self.index,
            self.file,
            self.source_len,
            self.env,
        );
        let kind = parsed.map_err(|_| {
            c11_error(
                self.file,
                span.clone(),
                "E-C11-SYNTAX",
                "parse",
                "argument to '__builtin_object_size' must be a constant integer",
            )
        })?;
        if !(0..=3).contains(&kind) {
            return Err(c11_error(
                self.file,
                span.clone(),
                "E-C11-SYNTAX",
                "parse",
                format!("argument value {kind} is outside the valid range [0, 3]"),
            ));
        }
        Ok(kind as u8)
    }
}
