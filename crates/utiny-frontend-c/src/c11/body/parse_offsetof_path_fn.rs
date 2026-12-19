//! `__builtin_offsetof` in function bodies. The single-member form keeps
//! the pre-existing body contract (`E-TYPE-UNKNOWN-FIELD` naming the
//! declared type); dotted paths and subscripts take the shared designator
//! stepper so `.name` segments and constant subscripts fold exactly as in
//! constant contexts (C11 7.19 member-designator), while a subscript whose
//! index is not a constant becomes a run-time term (GNU extension, kernel
//! rbtree_latch.h:72 `container_of(node, struct latch_tree_node,
//! node[idx])`, W9L-C3).

use super::*;
use crate::c11::parse_const_unary_fn::{
    OffsetofStep, OffsetofWalk, const_subscript_index, fold_offsetof_segment,
};

impl<'a> BodyLowerer<'a, '_, '_> {
    /// Parses `__builtin_offsetof(TYPE, member-designator)` (the builtin
    /// name is already matched at the call site), folding the member offset
    /// at parse time from the interned IR layout; the virtual stddef.h
    /// expands `offsetof(T, m)` to this builtin.
    pub(super) fn parse_offsetof_body(&mut self, span: Range<usize>) -> C11Result<Expr> {
        self.index += 1;
        self.expect_sym("(")?;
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
        self.expect_sym(",")?;
        let (member, member_span) = self.expect_ident()?;
        let path_follows = matches!(
            self.peek(),
            Some(Token {
                kind: TokenKind::Symbol(s),
                ..
            }) if s == "." || s == "["
        );
        if !path_follows {
            return self.parse_offsetof_single_member(&ty, &member, member_span, span);
        }
        let (first_off, mut designator) =
            fold_offsetof_segment(&*self.env, &ty, &member, self.file, member_span)?;
        let mut constant = first_off;
        let mut terms: Vec<Expr> = Vec::new();
        while let Some(step) = self.offsetof_step(&ty, &designator, &span)? {
            let (elem, elem_size, inner) = match step {
                OffsetofStep::Member { off, ty } => {
                    constant += off as i128;
                    designator = ty;
                    continue;
                }
                OffsetofStep::Subscript {
                    inner,
                    elem,
                    elem_size,
                } => (elem, elem_size, inner),
            };
            match const_subscript_index(
                self.tokens,
                inner.clone(),
                self.file,
                self.source_len,
                &mut *self.env,
            ) {
                Ok(idx) => constant += (idx as u64).wrapping_mul(elem_size) as i128,
                Err(_) => terms.push(self.run_time_subscript_term(inner, elem_size)?),
            }
            designator = elem;
        }
        let end = self.expect_sym(")")?.end;
        Ok(offsetof_value(constant, terms, span.start..end))
    }

    /// The next designator step at the cursor; `None` ends the designator.
    fn offsetof_step(
        &mut self,
        ty: &C11Type,
        designator: &C11Type,
        kw_span: &Range<usize>,
    ) -> C11Result<Option<OffsetofStep>> {
        OffsetofWalk {
            env: &mut *self.env,
            tokens: self.tokens,
            index: &mut self.index,
            file: self.file,
            source_len: self.source_len,
            kw_span: kw_span.clone(),
            ty,
        }
        .next_step(designator)
    }

    /// `(unsigned long)idx * elem_size` for a subscript whose index is not
    /// a constant: the index is parsed with the body expression parser over
    /// the step's token range, so it is evaluated exactly once.
    fn run_time_subscript_term(&mut self, inner: Range<usize>, elem_size: u64) -> C11Result<Expr> {
        self.index = inner.start;
        let idx = self.parse_expr()?;
        let close_end = self.tokens.get(inner.end).map(|t| t.span.end);
        if self.index != inner.end || close_end.is_none() {
            let span = self
                .tokens
                .get(self.index)
                .map(|t| t.span.clone())
                .unwrap_or(self.source_len..self.source_len);
            return Err(c11_error(
                self.file,
                span,
                "E-C11-SYNTAX",
                "parse",
                "expected symbol ]",
            ));
        }
        let idx_span = idx.span();
        // The re-parse stopped on the `]` the stepper had consumed.
        self.index = inner.end + 1;
        let cast = Expr::Cast(C11Type::ULong, Box::new(idx), idx_span.clone());
        let stride = Expr::IntLit(C11Type::ULong, elem_size, idx_span.clone());
        Ok(Expr::Binary(
            BinOp::Mul,
            Box::new(cast),
            Box::new(stride),
            idx_span.start..close_end.unwrap_or(idx_span.end),
        ))
    }

    /// Pre-existing single-member body contract, unchanged: the offset comes
    /// straight from `offsetof_fold`; failures name the declared type with
    /// `E-TYPE-UNKNOWN-FIELD`.
    fn parse_offsetof_single_member(
        &mut self,
        ty: &C11Type,
        member: &str,
        member_span: Range<usize>,
        span: Range<usize>,
    ) -> C11Result<Expr> {
        let end = self.expect_sym(")")?.end;
        let Some(offset) = self.env.offsetof_fold(ty, member) else {
            let desc = self.env.display_name(ty);
            return Err(c11_error(
                self.file,
                member_span,
                "E-TYPE-UNKNOWN-FIELD",
                "type_check",
                format!("offsetof: {desc} has no field {member}"),
            ));
        };
        Ok(Expr::IntLit(C11Type::ULong, offset, span.start..end))
    }
}

/// The value of the builtin: the folded offset plus every run-time
/// subscript term, all `unsigned long` (the `size_t` result of the
/// builtin).
fn offsetof_value(constant: i128, terms: Vec<Expr>, span: Range<usize>) -> Expr {
    let start = span.start;
    let mut value = Expr::IntLit(C11Type::ULong, constant as u64, span);
    for term in terms {
        let end = term.span().end;
        value = Expr::Binary(BinOp::Add, Box::new(value), Box::new(term), start..end);
    }
    value
}
