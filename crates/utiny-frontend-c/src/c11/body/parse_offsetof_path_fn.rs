//! `__builtin_offsetof` in function bodies. The single-member form keeps
//! the pre-existing body contract (`E-TYPE-UNKNOWN-FIELD` naming the
//! declared type); dotted paths and constant subscripts delegate to the
//! shared designator walker so bodies and constant contexts fold
//! identically (C11 7.19 member-designator).

use super::*;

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
        let mut walk = crate::c11::parse_const_unary_fn::OffsetofWalk {
            env: &mut *self.env,
            tokens: self.tokens,
            index: &mut self.index,
            file: self.file,
            source_len: self.source_len,
            kw_span: span.clone(),
            ty: &ty,
        };
        let off = crate::c11::parse_const_unary_fn::parse_offsetof_designator(
            &mut walk,
            &member,
            member_span,
        )?;
        let end = self.expect_sym(")")?.end;
        Ok(Expr::IntLit(C11Type::ULong, off as u64, span.start..end))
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
