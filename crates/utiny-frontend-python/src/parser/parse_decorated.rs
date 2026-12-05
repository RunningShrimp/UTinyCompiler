use super::*;

impl<'a> Parser<'a> {
    pub(super) fn parse_decorated(&mut self) -> Option<Stmt> {
        let mut decorators = Vec::new();
        while self.eat(&TokenKind::At) {
            let dec = self.parse_expr();
            decorators.push(dec);
            if !self.eat(&TokenKind::Newline) && !self.at_eof() {
                let sp = self.cur_span();
                self.err_syntax(
                    sp,
                    "expected newline after decorator expression",
                    "place the decorated `def` or `class` on the next line",
                );
                self.sync_to_stmt();
            }
            while self.eat(&TokenKind::Newline) {}
        }
        match self.peek() {
            TokenKind::Def => self.parse_funcdef(decorators),
            TokenKind::Class => self.parse_classdef(decorators),
            _ => {
                let sp = self.cur_span();
                self.err_syntax(
                    sp,
                    "decorator must be followed by `def` or `class`",
                    "apply `@decorator` directly above a function or class definition",
                );
                self.sync_to_stmt();
                None
            }
        }
    }

    pub(super) fn parse_type_params(&mut self) -> Vec<TypeParam> {
        let mut params = Vec::new();
        if !self.eat(&TokenKind::LBracket) {
            return params;
        }
        while !self.at_eof() && !matches!(self.peek(), TokenKind::RBracket) {
            // Optional `*` or `**` for TypeVarTuple / ParamSpec
            let _ = self.eat(&TokenKind::DoubleStar) || self.eat(&TokenKind::Star);
            let (name, span) = self.expect_ident("type parameter name");
            let bound = if self.eat(&TokenKind::Colon) {
                Some(self.parse_expr())
            } else {
                None
            };
            // Optional default `= T` (PEP 696)
            if self.eat(&TokenKind::Assign) {
                let _ = self.parse_expr();
            }
            if !name.is_empty() {
                params.push(TypeParam { name, span, bound });
            }
            if !self.eat(&TokenKind::Comma) {
                break;
            }
        }
        self.expect(&TokenKind::RBracket, "`]`");
        params
    }

    pub(super) fn parse_funcdef(&mut self, decorators: Vec<Expr>) -> Option<Stmt> {
        let start = self.cur_span().start;
        self.advance(); // `def`
        let (name, name_span) = self.expect_ident("function name");
        let type_params = self.parse_type_params();
        let args = if self.expect(&TokenKind::LParen, "`(`") {
            let a = self.parse_parameters(TokenKind::RParen);
            self.expect(&TokenKind::RParen, "`)`");
            a
        } else {
            Arguments::default()
        };
        let returns = if self.eat(&TokenKind::Arrow) {
            Some(self.parse_expr())
        } else {
            None
        };
        self.expect_colon("function definition");
        let body = self.parse_suite();
        let end = self.prev_span().end.max(start);
        Some(Stmt {
            kind: StmtKind::FunctionDef(FunctionDef {
                name,
                name_span,
                type_params,
                args,
                body,
                decorators,
                returns,
            }),
            span: start..end,
        })
    }

    pub(super) fn parse_classdef(&mut self, decorators: Vec<Expr>) -> Option<Stmt> {
        let start = self.cur_span().start;
        self.advance(); // `class`
        let (name, name_span) = self.expect_ident("class name");
        let type_params = self.parse_type_params();
        let mut bases = Vec::new();
        let mut keywords = Vec::new();
        if self.eat(&TokenKind::LParen) {
            let (b, k) = self.parse_call_arg_list();
            bases = b;
            keywords = k;
        }
        self.expect_colon("class definition");
        let body = self.parse_suite();
        let end = self.prev_span().end.max(start);
        Some(Stmt {
            kind: StmtKind::ClassDef(ClassDef {
                name,
                name_span,
                type_params,
                bases,
                keywords,
                body,
                decorators,
            }),
            span: start..end,
        })
    }

    pub(super) fn parse_parameters(&mut self, end_tok: TokenKind) -> Arguments {
        let mut args = Arguments::default();
        let mut all_pos: Vec<(Arg, Option<Expr>)> = Vec::new();
        let mut saw_star = false;
        let mut saw_slash = false;
        let mut saw_kwarg = false;

        while !self.at_eof() && self.peek() != &end_tok {
            if self.eat(&TokenKind::Slash) {
                if saw_slash || saw_star {
                    let sp = self.prev_span();
                    self.err_syntax(
                        sp,
                        "invalid `/` positional-only parameter separator",
                        "place `/` once before regular and `*` parameters",
                    );
                } else {
                    saw_slash = true;
                    // Move currently parsed positional args into posonlyargs
                    for (a, _) in &all_pos {
                        args.posonlyargs.push(a.clone());
                    }
                }
                if !self.eat(&TokenKind::Comma) {
                    break;
                }
                continue;
            }
            if self.eat(&TokenKind::DoubleStar) {
                let (name, span) = self.expect_ident("`**kwargs` parameter name");
                let annotation = if end_tok == TokenKind::RParen && self.eat(&TokenKind::Colon) {
                    Some(self.parse_expr())
                } else {
                    None
                };
                if saw_kwarg {
                    self.err_syntax(
                        span.clone(),
                        "duplicate `**kwargs` parameter",
                        "declare at most one `**kwargs` parameter",
                    );
                }
                saw_kwarg = true;
                args.kwarg = Some(Arg {
                    name,
                    annotation,
                    span,
                });
                let _ = self.eat(&TokenKind::Comma);
                continue;
            }
            if self.eat(&TokenKind::Star) {
                if saw_star || saw_kwarg {
                    let sp = self.prev_span();
                    self.err_syntax(
                        sp,
                        "duplicate `*` or `*args` parameter",
                        "declare `*` or `*args` at most once before `**kwargs`",
                    );
                }
                saw_star = true;
                if matches!(self.peek(), TokenKind::Ident(_)) {
                    let (name, span) = self.expect_ident("`*args` parameter name");
                    let annotation = if end_tok == TokenKind::RParen && self.eat(&TokenKind::Colon)
                    {
                        Some(self.parse_expr())
                    } else {
                        None
                    };
                    args.vararg = Some(Arg {
                        name,
                        annotation,
                        span,
                    });
                }
                if !self.eat(&TokenKind::Comma) {
                    break;
                }
                continue;
            }

            let before = self.pos;
            let (name, span) = self.expect_ident("parameter name");
            let annotation = if end_tok == TokenKind::RParen && self.eat(&TokenKind::Colon) {
                Some(self.parse_expr())
            } else {
                None
            };
            let default_val = if self.eat(&TokenKind::Assign) {
                Some(self.parse_expr())
            } else {
                None
            };
            let arg = Arg {
                name,
                annotation,
                span: span.clone(),
            };
            if saw_kwarg {
                self.err_syntax(
                    span,
                    "parameter cannot follow `**kwargs`",
                    "move `**kwargs` to the end of the parameter list",
                );
            } else if saw_star {
                args.kwonlyargs.push(arg);
                args.kw_defaults.push(default_val);
            } else {
                all_pos.push((arg, default_val));
            }
            if !self.eat(&TokenKind::Comma) {
                if self.pos == before {
                    self.advance();
                }
                break;
            }
        }

        // Partition `all_pos` into posonlyargs + args and check default ordering
        let posonly_len = args.posonlyargs.len();
        args.posonlyargs.clear();
        let mut seen_default = false;
        for (idx, (arg, def)) in all_pos.into_iter().enumerate() {
            if idx < posonly_len {
                args.posonlyargs.push(arg);
            } else {
                args.args.push(arg);
            }
            if let Some(d) = def {
                seen_default = true;
                args.defaults.push(d);
            } else if seen_default {
                let sp = self.prev_span();
                self.err_syntax(
                    sp,
                    "non-default argument follows default argument",
                    "give trailing positional parameters default values or reorder them",
                );
            }
        }
        args
    }
}
