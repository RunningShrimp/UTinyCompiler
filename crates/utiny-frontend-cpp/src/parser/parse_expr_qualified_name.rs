use super::*;

impl<'a> Parser<'a> {
    pub(super) fn parse_expr_qualified_name(&mut self) -> Result<QualifiedName, ()> {
        let start = self.cur_span().start;
        let global = self.consume_sym("::");
        let mut segments = Vec::new();
        loop {
            let (name, nsp) = self.expect_ident()?;
            let template_args = self.try_parse_expr_template_args();
            segments.push(QualifiedSeg {
                name,
                template_args,
                span: nsp,
            });
            if !self.consume_sym("::") {
                break;
            }
            let _ = self.consume_kw("template");
        }
        let end = self.prev_span().end;
        Ok(QualifiedName {
            global,
            segments,
            span: start..end,
        })
    }

    pub(super) fn try_parse_expr_template_args(&mut self) -> Vec<TemplateArg> {
        if !self.peek_sym("<") {
            return Vec::new();
        }
        let save_pos = self.pos;
        let save_tokens_len = self.tokens.len();
        let save_bag_len = self.bag.len();
        let save_tok = self.tokens.clone();
        // Speculative parse: discard any diagnostics produced on this probe.
        let mut probe_bag = DiagnosticBag::new(self.bag.limits());
        std::mem::swap(&mut probe_bag, self.bag);
        let outcome = self.parse_template_args();
        // Accept the speculative template arguments only when the following
        // token cannot continue a `<` comparison. Beyond call/qualification
        // contexts, terminal symbols (`;` `}` `]` `,` `)` `.` `->` `...`)
        // also legitimately follow a template-id, e.g. `&fn<int, char>;`,
        // `init_{&make<T>}`, `&invoke_parse<T, Char>...`.
        let follower_ok = self.peek_sym("(")
            || self.peek_sym("::")
            || self.peek_sym("{")
            || self.peek_sym(")")
            || self.peek_sym("]")
            || self.peek_sym("}")
            || self.peek_sym(";")
            || self.peek_sym(",")
            || self.peek_sym(".")
            || self.peek_sym("->")
            || self.peek_sym("...")
            || self.peek_sym("+")
            || self.peek_sym("-")
            || self.peek_sym("*")
            || self.peek_sym("/")
            || self.peek_sym("%")
            || self.peek_sym("==")
            || self.peek_sym("!=")
            || self.peek_sym("&")
            || self.peek_sym("|")
            || self.peek_sym("^")
            || self.peek_sym("<<")
            || self.peek_sym(">>");
        let ok = outcome.is_ok() && self.bag.len() == save_bag_len && follower_ok;
        let args = if ok {
            outcome.unwrap_or_default()
        } else {
            Vec::new()
        };
        // Always restore the real bag (dropping probe diagnostics).
        std::mem::swap(&mut probe_bag, self.bag);
        // Accept also an EMPTY argument list (`Foo<>()` / `counting_buffer<>`),
        // which consumes the `<>` tokens; the qualified name keeps zero
        // template args, which is semantically identical.
        if ok {
            return args;
        }
        self.pos = save_pos;
        if self.tokens.len() == save_tokens_len {
            self.tokens = save_tok;
        }
        Vec::new()
    }

    pub(super) fn parse_lambda(&mut self, start: usize) -> Result<Expr, ()> {
        self.expect_sym("[")?;
        let mut capture_default = CaptureDefault::None;
        let mut captures = Vec::new();
        while !self.at_end() && !self.peek_sym("]") {
            let cstart = self.cur_span().start;
            if self.consume_sym("=") {
                capture_default = CaptureDefault::ByValue;
            } else if self.consume_sym("&") {
                if let Some((nm, sp)) = self.consume_any_ident() {
                    let init = if self.consume_sym("=") {
                        Some(self.parse_expr_no_comma()?)
                    } else {
                        None
                    };
                    captures.push(LambdaCapture {
                        name: nm,
                        by_ref: true,
                        init,
                        span: cstart..sp.end,
                    });
                } else {
                    capture_default = CaptureDefault::ByRef;
                }
            } else if self.consume_kw("this") {
                captures.push(LambdaCapture {
                    name: "this".to_owned(),
                    by_ref: true,
                    init: None,
                    span: self.prev_span(),
                });
            } else if let Some((nm, sp)) = self.consume_any_ident() {
                let init = if self.consume_sym("=") {
                    Some(self.parse_expr_no_comma()?)
                } else {
                    None
                };
                captures.push(LambdaCapture {
                    name: nm,
                    by_ref: false,
                    init,
                    span: cstart..sp.end,
                });
            } else {
                self.err_here("invalid lambda capture");
                return Err(());
            }
            if !self.consume_sym(",") {
                break;
            }
        }
        self.expect_sym("]")?;

        let params = if self.peek_sym("(") {
            self.parse_param_list()?
        } else {
            Vec::new()
        };
        let _ = self.consume_kw("mutable");
        let _ = self.consume_kw("noexcept");
        let ret_type = if self.consume_sym("->") {
            Some(self.parse_type_expr()?)
        } else {
            None
        };
        let (body, end) = self.parse_block_stmts()?;
        Ok(Expr {
            kind: ExprKind::Lambda {
                capture_default,
                captures,
                params,
                ret_type,
                body,
            },
            span: start..end,
        })
    }

    pub(super) fn skip_balanced_parens_or_until_semi(&mut self) {
        let mut depth = 0_usize;
        while !self.at_end() {
            if self.peek_sym("(") {
                depth += 1;
            } else if self.peek_sym(")") {
                depth = depth.saturating_sub(1);
            } else if depth == 0 && (self.consume_sym(";") || self.peek_sym("}")) {
                return;
            }
            self.pos += 1;
        }
    }

    pub(super) fn skip_balanced_braces(&mut self) {
        let mut depth = 0_usize;
        while !self.at_end() {
            if self.peek_sym("{") {
                depth += 1;
            } else if self.peek_sym("}") {
                depth = depth.saturating_sub(1);
                self.pos += 1;
                if depth == 0 {
                    return;
                }
                continue;
            }
            self.pos += 1;
        }
    }
}

pub(super) fn strip_declarator_ptr_ref(ty: &TypeExpr) -> TypeExpr {
    match &ty.kind {
        TypeExprKind::Pointer { pointee }
        | TypeExprKind::LValueRef(pointee)
        | TypeExprKind::RValueRef(pointee)
        | TypeExprKind::Array { elem: pointee, .. } => strip_declarator_ptr_ref(pointee),
        _ => ty.clone(),
    }
}
