use super::*;

pub(super) enum ParsedSelectClause<'a> {
    Send {
        chan_expr: Expr,
        val_expr: Box<Expr>,
        chan_ty: GoType,
        elem_ty: GoType,
        body: &'a [Token<'a>],
    },
    Recv {
        chan_expr: Expr,
        chan_ty: GoType,
        elem_ty: GoType,
        var_tok: Option<&'a Token<'a>>,
        ok_tok: Option<&'a Token<'a>>,
        is_short: bool,
        body: &'a [Token<'a>],
    },
    Default {
        body: &'a [Token<'a>],
    },
}

impl<'a> FnLowerer<'a, '_, '_, '_> {
    /// Parses every clause of a select statement and separates the optional
    /// default body from the channel cases.
    pub(super) fn parse_select_clauses(
        &mut self,
    ) -> Go1Result<(Option<&'a [Token<'a>]>, Vec<ParsedSelectClause<'a>>)> {
        let mut clauses: Vec<ParsedSelectClause<'a>> = Vec::new();
        while !self.cursor.consume("}") {
            if self.cursor.consume(";") {
                continue;
            }
            if self.cursor.consume("default") {
                self.cursor.expect(":")?;
                let body = self.capture_select_case_body();
                clauses.push(ParsedSelectClause::Default { body });
                continue;
            }
            self.cursor.expect("case")?;
            // Detect recv vs send:
            // `case <-ch:`
            // `case v := <-ch:` / `case v, ok := <-ch:` / `case v = <-ch:` / `case v, ok = <-ch:`
            // `case ch <- val:`
            let clause = if self.cursor.consume("<-") {
                let ch_expr = self.parse_expr(1)?;
                self.cursor.expect(":")?;
                let body = self.capture_select_case_body();
                let cty = ch_expr.concrete_ty();
                let GoType::Chan(elem, dir) = self.env.underlying(&cty).clone() else {
                    return Err(go1_error(
                        self.cursor.file,
                        ch_expr.span,
                        "E-TYPE-OPERATOR",
                        "type_check",
                        "select case requires channel receive",
                    ));
                };
                if dir == ChanDir::SendOnly {
                    return Err(go1_error(
                        self.cursor.file,
                        ch_expr.span,
                        "E-TYPE-CHAN-DIR",
                        "type_check",
                        "cannot receive from send-only channel",
                    ));
                }
                ParsedSelectClause::Recv {
                    chan_expr: ch_expr,
                    chan_ty: cty,
                    elem_ty: *elem,
                    var_tok: None,
                    ok_tok: None,
                    is_short: false,
                    body,
                }
            } else if matches!(
                self.cursor.tokens.as_slice(),
                [a, op, ..] if (is_identifier(a.text) || a.text == "_") && matches!(op.text, ":=" | "=" | ",")
            ) {
                let var_tok = if self.cursor.consume("_") {
                    None
                } else {
                    Some(self.cursor.expect_identifier()?)
                };
                let ok_tok = if self.cursor.consume(",") {
                    if self.cursor.consume("_") {
                        None
                    } else {
                        Some(self.cursor.expect_identifier()?)
                    }
                } else {
                    None
                };
                let is_short = self.cursor.consume(":=");
                if !is_short {
                    self.cursor.expect("=")?;
                }
                self.cursor.expect("<-")?;
                let ch_expr = self.parse_expr(1)?;
                self.cursor.expect(":")?;
                let body = self.capture_select_case_body();
                let cty = ch_expr.concrete_ty();
                let GoType::Chan(elem, dir) = self.env.underlying(&cty).clone() else {
                    return Err(go1_error(
                        self.cursor.file,
                        ch_expr.span,
                        "E-TYPE-OPERATOR",
                        "type_check",
                        "select case requires channel receive",
                    ));
                };
                if dir == ChanDir::SendOnly {
                    return Err(go1_error(
                        self.cursor.file,
                        ch_expr.span,
                        "E-TYPE-CHAN-DIR",
                        "type_check",
                        "cannot receive from send-only channel",
                    ));
                }
                ParsedSelectClause::Recv {
                    chan_expr: ch_expr,
                    chan_ty: cty,
                    elem_ty: *elem,
                    var_tok,
                    ok_tok,
                    is_short,
                    body,
                }
            } else {
                let ch_expr = self.parse_expr(1)?;
                self.cursor.expect("<-")?;
                let val_expr = self.parse_expr(1)?;
                self.cursor.expect(":")?;
                let body = self.capture_select_case_body();
                let cty = ch_expr.concrete_ty();
                let GoType::Chan(elem, dir) = self.env.underlying(&cty).clone() else {
                    return Err(go1_error(
                        self.cursor.file,
                        ch_expr.span,
                        "E-TYPE-OPERATOR",
                        "type_check",
                        "select send requires a channel",
                    ));
                };
                if dir == ChanDir::RecvOnly {
                    return Err(go1_error(
                        self.cursor.file,
                        ch_expr.span,
                        "E-TYPE-CHAN-DIR",
                        "type_check",
                        "cannot send to receive-only channel",
                    ));
                }
                self.check_assignable(&val_expr, &elem, None, "E-TYPE-ASSIGN")?;
                ParsedSelectClause::Send {
                    chan_expr: ch_expr,
                    val_expr: Box::new(val_expr),
                    chan_ty: cty,
                    elem_ty: *elem,
                    body,
                }
            };
            clauses.push(clause);
        }

        // Separate channel cases and optional default
        let mut default_body: Option<&'a [Token<'a>]> = None;
        let mut chan_clauses: Vec<ParsedSelectClause<'a>> = Vec::new();
        for c in clauses {
            match c {
                ParsedSelectClause::Default { body } => default_body = Some(body),
                other => chan_clauses.push(other),
            }
        }
        Ok((default_body, chan_clauses))
    }
}
