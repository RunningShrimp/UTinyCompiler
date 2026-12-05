//! ISO C++20/23 Recursive-Descent Parser with multi-error recovery (`SPEC-CPP-001`).

use std::collections::BTreeSet;

use utiny_core::diagnostic::{Diagnostic, SourceSpan};
use utiny_core::diagnostic_bag::DiagnosticBag;

use super::ast::*;
use super::lexer::{Span, Token, TokenKind};

const MAX_PARSE_DEPTH: usize = 96;

pub fn parse_unit(
    file: &str,
    tokens: Vec<Token>,
    source_len: usize,
    bag: &mut DiagnosticBag,
    recovery_steps: &mut usize,
) -> TranslationUnit {
    let mut parser = Parser::new(file, tokens, source_len, bag, recovery_steps);
    let items = parser.parse_items_until(None);
    TranslationUnit { items }
}

struct Parser<'a> {
    file: &'a str,
    tokens: Vec<Token>,
    pos: usize,
    source_len: usize,
    bag: &'a mut DiagnosticBag,
    recovery_steps: &'a mut usize,
    depth: usize,
    known_types: BTreeSet<String>,
    in_extern_c: bool,
}

#[derive(Default)]
struct DeclSpecs {
    is_static: bool,
    is_inline: bool,
    is_constexpr: bool,
    is_virtual: bool,
    is_explicit: bool,
    is_extern: bool,
    is_mutable: bool,
    is_maybe_unused: bool,
    #[allow(dead_code)]
    is_const: bool,
    #[allow(dead_code)]
    is_volatile: bool,
    is_friend: bool,
    is_typedef: bool,
}

impl<'a> Parser<'a> {
    fn new(
        file: &'a str,
        tokens: Vec<Token>,
        source_len: usize,
        bag: &'a mut DiagnosticBag,
        recovery_steps: &'a mut usize,
    ) -> Self {
        let mut known_types = BTreeSet::new();
        for t in [
            "size_t",
            "ptrdiff_t",
            "nullptr_t",
            "int8_t",
            "uint8_t",
            "int16_t",
            "uint16_t",
            "int32_t",
            "uint32_t",
            "int64_t",
            "uint64_t",
            "intptr_t",
            "uintptr_t",
            "string",
            "string_view",
            "vector",
            "array",
            "map",
            "unordered_map",
            "set",
            "unordered_set",
            "pair",
            "tuple",
            "optional",
            "unique_ptr",
            "shared_ptr",
            "initializer_list",
            "ostream",
            "ostringstream",
            "exception",
            "runtime_error",
            "logic_error",
            "invalid_argument",
            "out_of_range",
            "length_error",
            "function",
            "numeric_limits",
            "nullopt_t",
        ] {
            known_types.insert(t.to_owned());
        }
        Self {
            file,
            tokens,
            pos: 0,
            source_len,
            bag,
            recovery_steps,
            depth: 0,
            known_types,
            in_extern_c: false,
        }
    }

    fn at_end(&self) -> bool {
        self.pos >= self.tokens.len()
    }

    fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.pos)
    }

    fn peek_at(&self, offset: usize) -> Option<&Token> {
        self.tokens.get(self.pos + offset)
    }

    fn cur_span(&self) -> Span {
        self.peek()
            .map(|t| t.span.clone())
            .unwrap_or(self.source_len..self.source_len)
    }

    fn prev_span(&self) -> Span {
        if self.pos > 0 {
            self.tokens[self.pos - 1].span.clone()
        } else {
            0..0
        }
    }

    fn peek_kw(&self, kw: &str) -> bool {
        matches!(self.peek(), Some(Token { kind: TokenKind::Kw(k), .. }) if *k == kw)
    }

    fn peek_sym(&self, sym: &str) -> bool {
        matches!(self.peek(), Some(Token { kind: TokenKind::Sym(s), .. }) if *s == sym)
    }

    fn peek_ident(&self, name: &str) -> bool {
        matches!(self.peek(), Some(Token { kind: TokenKind::Ident(n), .. }) if n == name)
    }

    fn consume_kw(&mut self, kw: &str) -> bool {
        if self.peek_kw(kw) {
            self.pos += 1;
            true
        } else {
            false
        }
    }

    fn consume_sym(&mut self, sym: &str) -> bool {
        if self.peek_sym(sym) {
            self.pos += 1;
            true
        } else {
            false
        }
    }

    fn consume_ident_eq(&mut self, name: &str) -> bool {
        if self.peek_ident(name) {
            self.pos += 1;
            true
        } else {
            false
        }
    }

    fn consume_any_ident(&mut self) -> Option<(String, Span)> {
        if let Some(Token {
            kind: TokenKind::Ident(s),
            span,
        }) = self.peek().cloned()
        {
            self.pos += 1;
            Some((s, span))
        } else {
            None
        }
    }

    fn expect_sym(&mut self, sym: &str) -> Result<Span, ()> {
        if self.peek_sym(sym) {
            let sp = self.cur_span();
            self.pos += 1;
            Ok(sp)
        } else {
            self.err_here(format!("expected `{sym}`"));
            Err(())
        }
    }

    fn expect_ident(&mut self) -> Result<(String, Span), ()> {
        if let Some(pair) = self.consume_any_ident() {
            Ok(pair)
        } else {
            self.err_here("expected identifier");
            Err(())
        }
    }

    fn consume_template_gt(&mut self) -> bool {
        if self.peek_sym(">") {
            self.pos += 1;
            return true;
        }
        if self.peek_sym(">>") {
            let sp = self.tokens[self.pos].span.clone();
            let mid = (sp.start + 1).min(sp.end);
            self.tokens[self.pos] = Token {
                kind: TokenKind::Sym(">"),
                span: mid..sp.end,
            };
            return true;
        }
        if self.peek_sym(">>=") {
            let sp = self.tokens[self.pos].span.clone();
            let mid = (sp.start + 1).min(sp.end);
            self.tokens[self.pos] = Token {
                kind: TokenKind::Sym(">="),
                span: mid..sp.end,
            };
            return true;
        }
        false
    }

    fn err_at(&mut self, span: Span, msg: impl Into<String>) {
        self.bag.push(*Diagnostic::user_source_with_span(
            "E-CPP-SYNTAX",
            "parse",
            msg,
            SourceSpan {
                file: self.file.to_owned(),
                start: span.start,
                end: span.end,
            },
            "check C++20 syntax near this token",
        ));
    }

    fn err_here(&mut self, msg: impl Into<String>) {
        let sp = self.cur_span();
        self.err_at(sp, msg);
    }

    fn enter_depth(&mut self) -> Result<(), ()> {
        if self.depth >= MAX_PARSE_DEPTH {
            self.err_here("nesting depth limit exceeded while parsing C++");
            return Err(());
        }
        self.depth += 1;
        Ok(())
    }

    fn leave_depth(&mut self) {
        self.depth = self.depth.saturating_sub(1);
    }

    fn sync_to_stmt_or_item(&mut self, prev_pos: usize) -> bool {
        if *self.recovery_steps == 0 {
            self.pos = self.tokens.len();
            return false;
        }
        *self.recovery_steps -= 1;
        if self.pos == prev_pos && !self.at_end() {
            self.pos += 1;
        }
        while !self.at_end() {
            if self.consume_sym(";") {
                return true;
            }
            if self.peek_sym("}") {
                return true;
            }
            self.pos += 1;
        }
        false
    }

    /// Parses zero or more C++11 `[[attr]]` attribute specifiers, returning `(maybe_unused, fallthrough)`.
    fn parse_attributes(&mut self) -> (bool, bool) {
        let mut maybe_unused = false;
        let mut fallthrough = false;
        while self.peek_sym("[")
            && matches!(
                self.peek_at(1),
                Some(Token {
                    kind: TokenKind::Sym("["),
                    ..
                })
            )
        {
            self.pos += 2;
            let mut depth = 2_usize;
            while !self.at_end() && depth > 0 {
                if let Some(Token {
                    kind: TokenKind::Ident(id),
                    ..
                }) = self.peek()
                {
                    if id == "maybe_unused" {
                        maybe_unused = true;
                    } else if id == "fallthrough" {
                        fallthrough = true;
                    }
                }
                if self.peek_sym("[") {
                    depth += 1;
                } else if self.peek_sym("]") {
                    depth -= 1;
                }
                self.pos += 1;
            }
        }
        (maybe_unused, fallthrough)
    }

    fn parse_items_until(&mut self, stop_sym: Option<&str>) -> Vec<Item> {
        let mut items = Vec::new();
        while !self.at_end() {
            if let Some(s) = stop_sym {
                if self.peek_sym(s) {
                    break;
                }
            }
            if self.consume_sym(";") {
                continue;
            }
            let prev = self.pos;
            match self.parse_item() {
                Ok(Some(item)) => items.push(item),
                Ok(None) => {
                    if self.pos == prev && !self.at_end() {
                        self.pos += 1;
                    }
                }
                Err(()) => {
                    if !self.sync_to_stmt_or_item(prev) {
                        break;
                    }
                }
            }
        }
        items
    }

    fn parse_item(&mut self) -> Result<Option<Item>, ()> {
        self.enter_depth()?;
        let res = self.parse_item_inner();
        self.leave_depth();
        res
    }

    fn parse_item_inner(&mut self) -> Result<Option<Item>, ()> {
        let start = self.cur_span().start;
        let _ = self.parse_attributes();

        // Unsupported C++20 modules / asm at top level
        if self.peek_kw("export") || self.peek_ident("module") {
            let sp = self.cur_span();
            self.pos += 1;
            while !self.at_end() && !self.peek_sym(";") && !self.peek_sym("{") {
                self.pos += 1;
            }
            let end = self.cur_span().end;
            let _ = self.consume_sym(";");
            return Ok(Some(Item::Unsupported {
                feature: "cpp20_modules".to_owned(),
                msg: "C++20 Modules (`export module`) are outside deterministic VM scope"
                    .to_owned(),
                span: sp.start..end,
            }));
        }
        if self.peek_kw("asm") {
            let sp = self.cur_span();
            self.pos += 1;
            self.skip_balanced_parens_or_until_semi();
            return Ok(Some(Item::Unsupported {
                feature: "inline_asm".to_owned(),
                msg: "inline assembly (`asm`) is outside deterministic VM scope".to_owned(),
                span: sp,
            }));
        }

        // namespace [a::b] { ... }
        if self.consume_kw("namespace") {
            let mut names = Vec::new();
            if self.peek_sym("{") {
                names.push(None);
            } else {
                let (first, _) = self.expect_ident()?;
                // namespace alias: `namespace foo = bar::baz;`
                if self.consume_sym("=") {
                    let _ = self.parse_qualified_name(false)?;
                    let _ = self.expect_sym(";");
                    return Ok(None);
                }
                names.push(Some(first));
                while self.consume_sym("::") {
                    let (seg, _) = self.expect_ident()?;
                    names.push(Some(seg));
                }
            }
            self.expect_sym("{")?;
            let inner_items = self.parse_items_until(Some("}"));
            let end = self.expect_sym("}")?.end;
            let mut cur = inner_items;
            for nm in names.into_iter().rev() {
                cur = vec![Item::Namespace {
                    name: nm,
                    items: cur,
                    span: start..end,
                }];
            }
            return Ok(cur.into_iter().next());
        }

        // static_assert(cond [, msg]);
        if self.consume_kw("static_assert") {
            self.expect_sym("(")?;
            let cond = self.parse_expr_no_comma()?;
            let msg = if self.consume_sym(",") {
                if let Some(Token {
                    kind: TokenKind::StrLit(b),
                    ..
                }) = self.peek().cloned()
                {
                    self.pos += 1;
                    Some(String::from_utf8_lossy(&b).into_owned())
                } else {
                    None
                }
            } else {
                None
            };
            self.expect_sym(")")?;
            let end = self.expect_sym(";")?.end;
            return Ok(Some(Item::StaticAssert {
                cond,
                msg,
                span: start..end,
            }));
        }

        // using ...
        if self.consume_kw("using") {
            if self.consume_kw("namespace") {
                let qn = self.parse_qualified_name(false)?;
                let end = self.expect_sym(";")?.end;
                let path = qn.segments.into_iter().map(|s| s.name).collect();
                return Ok(Some(Item::UsingNamespace {
                    path,
                    span: start..end,
                }));
            }
            // Check `using Alias = Type;` vs `using ns::Sym;`
            let save = self.pos;
            if let Some((alias_name, _)) = self.consume_any_ident() {
                if self.consume_sym("=") {
                    let target = self.parse_type_expr()?;
                    let end = self.expect_sym(";")?.end;
                    self.known_types.insert(alias_name.clone());
                    return Ok(Some(Item::UsingAlias {
                        name: alias_name,
                        template_params: Vec::new(),
                        target,
                        span: start..end,
                    }));
                }
            }
            self.pos = save;
            let qn = self.parse_qualified_name(false)?;
            let end = self.expect_sym(";")?.end;
            if let Some(last) = qn.segments.last() {
                self.known_types.insert(last.name.clone());
            }
            let path = qn.segments.into_iter().map(|s| s.name).collect();
            return Ok(Some(Item::UsingDecl {
                path,
                span: start..end,
            }));
        }

        // extern "C" { ... } or extern "C" decl
        if self.peek_kw("extern")
            && matches!(
                self.peek_at(1),
                Some(Token {
                    kind: TokenKind::StrLit(_),
                    ..
                })
            )
        {
            self.pos += 1;
            let abi = match self.peek().cloned() {
                Some(Token {
                    kind: TokenKind::StrLit(b),
                    ..
                }) => {
                    self.pos += 1;
                    String::from_utf8_lossy(&b).into_owned()
                }
                _ => "C".to_owned(),
            };
            let prev_ec = self.in_extern_c;
            self.in_extern_c = abi == "C";
            if self.consume_sym("{") {
                let items = self.parse_items_until(Some("}"));
                let end = self.expect_sym("}")?.end;
                self.in_extern_c = prev_ec;
                return Ok(Some(Item::ExternBlock {
                    abi,
                    items,
                    span: start..end,
                }));
            } else {
                let inner = self.parse_item()?;
                self.in_extern_c = prev_ec;
                return Ok(inner.map(|it| Item::ExternBlock {
                    abi,
                    items: vec![it],
                    span: start..self.prev_span().end,
                }));
            }
        }

        // template <...>
        let template_params = if self.peek_kw("template") {
            let params = self.parse_template_params()?;
            for p in &params {
                if let TemplateParam::Type { name, .. } = p {
                    self.known_types.insert(name.clone());
                }
            }
            // template using alias: `template <typename T> using Alias = ...;`
            if self.consume_kw("using") {
                let (alias_name, _) = self.expect_ident()?;
                self.expect_sym("=")?;
                let target = self.parse_type_expr()?;
                let end = self.expect_sym(";")?.end;
                self.known_types.insert(alias_name.clone());
                return Ok(Some(Item::UsingAlias {
                    name: alias_name,
                    template_params: params,
                    target,
                    span: start..end,
                }));
            }
            Some(params)
        } else {
            None
        };

        // typedef
        if self.consume_kw("typedef") {
            return self.parse_typedef(start).map(Some);
        }

        // enum [class|struct]
        if self.peek_kw("enum") {
            return self.parse_enum(start).map(Some);
        }

        // class / struct / union
        if self.peek_kw("class") || self.peek_kw("struct") || self.peek_kw("union") {
            // Disambiguate `struct Foo x;` / `struct Foo fn()` vs `struct Foo { ... };` / `struct Foo;`
            let save = self.pos;
            let is_class_def = self.looks_like_class_decl();
            self.pos = save;
            if is_class_def {
                let cd = self.parse_class_decl(start, template_params)?;
                return Ok(Some(Item::Class(cd)));
            }
        }

        // Function, out-of-line method/ctor/dtor, or global variable declaration
        self.parse_decl_item(start, template_params, None)
    }

    fn looks_like_class_decl(&mut self) -> bool {
        self.pos += 1; // skip class/struct/union
        let _ = self.parse_attributes();
        if self.peek_sym("{") {
            return true;
        }
        if self.consume_any_ident().is_none() {
            return false;
        }
        // Optional partial specialization `<...>`
        if self.peek_sym("<") {
            let mut depth = 0_usize;
            while !self.at_end() {
                if self.peek_sym("<") {
                    depth += 1;
                    self.pos += 1;
                } else if self.peek_sym(">") {
                    depth = depth.saturating_sub(1);
                    self.pos += 1;
                    if depth == 0 {
                        break;
                    }
                } else if self.peek_sym(">>") {
                    depth = depth.saturating_sub(2);
                    self.pos += 1;
                    if depth == 0 {
                        break;
                    }
                } else {
                    self.pos += 1;
                }
            }
        }
        let _ = self.consume_ident_eq("final");
        self.peek_sym("{") || self.peek_sym(":") || self.peek_sym(";")
    }

    fn parse_template_params(&mut self) -> Result<Vec<TemplateParam>, ()> {
        self.consume_kw("template");
        self.expect_sym("<")?;
        let mut params = Vec::new();
        while !self.at_end() && !self.peek_sym(">") && !self.peek_sym(">>") {
            let pstart = self.cur_span().start;
            if self.consume_kw("typename") || self.consume_kw("class") {
                // Skip optional parameter pack `...`
                let _ = self.consume_sym("...");
                let (name, _) = if let Some(pair) = self.consume_any_ident() {
                    pair
                } else {
                    (format!("__anon_T{}", params.len()), self.cur_span())
                };
                let default = if self.consume_sym("=") {
                    Some(self.parse_type_expr()?)
                } else {
                    None
                };
                let pend = self.prev_span().end;
                params.push(TemplateParam::Type {
                    name,
                    default,
                    span: pstart..pend,
                });
            } else {
                // Non-type template parameter (e.g. `size_t N = 3`, `int K`, `Json::Type tag`)
                let ty = self.parse_type_expr()?;
                let (name, _) = if let Some(pair) = self.consume_any_ident() {
                    pair
                } else {
                    (format!("__anon_N{}", params.len()), self.cur_span())
                };
                let default = if self.consume_sym("=") {
                    Some(self.parse_template_arg_expr()?)
                } else {
                    None
                };
                let pend = self.prev_span().end;
                params.push(TemplateParam::NonType {
                    ty,
                    name,
                    default,
                    span: pstart..pend,
                });
            }
            if !self.consume_sym(",") {
                break;
            }
        }
        if !self.consume_template_gt() {
            self.err_here("expected `>` to close template parameter list");
            return Err(());
        }
        // Optional C++20 `requires (...)` clause skipped cleanly if simple or flagged
        if self.consume_kw("requires") {
            let _ = self.parse_expr_no_comma();
        }
        Ok(params)
    }

    fn parse_template_args(&mut self) -> Result<Vec<TemplateArg>, ()> {
        self.expect_sym("<")?;
        let mut args = Vec::new();
        while !self.at_end() && !self.peek_sym(">") && !self.peek_sym(">>") && !self.peek_sym(">>=")
        {
            // Speculatively try type argument first if it looks like a type and ends cleanly at `,` or `>`
            let save = self.pos;
            let save_err_len = self.bag.len();
            if self.starts_like_type_for_template_arg() {
                if let Ok(ty) = self.parse_type_expr() {
                    if self.bag.len() == save_err_len
                        && (self.peek_sym(",")
                            || self.peek_sym(">")
                            || self.peek_sym(">>")
                            || self.peek_sym(">>="))
                    {
                        args.push(TemplateArg::Type(ty));
                        if !self.consume_sym(",") {
                            break;
                        }
                        continue;
                    }
                }
            }
            self.pos = save;
            let expr = self.parse_template_arg_expr()?;
            args.push(TemplateArg::Expr(expr));
            if !self.consume_sym(",") {
                break;
            }
        }
        if !self.consume_template_gt() {
            self.err_here("expected `>` to close template argument list");
            return Err(());
        }
        Ok(args)
    }

    fn starts_like_type_for_template_arg(&self) -> bool {
        let Some(tok) = self.peek() else {
            return false;
        };
        match &tok.kind {
            TokenKind::Kw(
                "void" | "bool" | "char" | "char8_t" | "char16_t" | "char32_t" | "wchar_t"
                | "short" | "int" | "long" | "signed" | "unsigned" | "float" | "double" | "const"
                | "volatile" | "struct" | "class" | "enum" | "typename" | "auto" | "decltype",
            ) => true,
            TokenKind::Sym("::") => true,
            TokenKind::Ident(id) => {
                // If followed by binary operator other than `*`/`&`/`::`/`<`/`>`/`,`, it's an expression (e.g. `N - 1`)!
                if let Some(next) = self.peek_at(1) {
                    if matches!(
                        next.kind,
                        TokenKind::Sym(
                            "+" | "-" | "/" | "%" | "==" | "!=" | "<=" | ">=" | "<<" | "&&" | "||"
                        )
                    ) {
                        return false;
                    }
                    if matches!(next.kind, TokenKind::Sym("*" | "&" | "&&" | "<")) {
                        return true;
                    }
                    if matches!(next.kind, TokenKind::Sym("::")) {
                        // Could be `std::string` (type) OR `Json::NUMBER` (enum value)!
                        // Check if last segment is a known type or uppercase enum const
                        let mut j = 0;
                        let mut last_id = id.as_str();
                        while let Some(Token {
                            kind: TokenKind::Sym("::"),
                            ..
                        }) = self.peek_at(j + 1)
                        {
                            if let Some(Token {
                                kind: TokenKind::Ident(seg),
                                ..
                            }) = self.peek_at(j + 2)
                            {
                                last_id = seg.as_str();
                                j += 2;
                            } else {
                                break;
                            }
                        }
                        if matches!(
                            self.peek_at(j + 1),
                            Some(Token {
                                kind: TokenKind::Sym("<" | "*" | "&" | "&&"),
                                ..
                            })
                        ) {
                            return true;
                        }
                        return self.known_types.contains(last_id)
                            || !last_id
                                .chars()
                                .all(|c| c.is_ascii_uppercase() || c == '_' || c.is_ascii_digit());
                    }
                }
                self.known_types.contains(id) || id.chars().next().is_some_and(char::is_uppercase)
            }
            _ => false,
        }
    }

    fn parse_typedef(&mut self, start: usize) -> Result<Item, ()> {
        let mut target = self.parse_type_expr()?;
        let (name, _) = self.expect_ident()?;
        while self.consume_sym("[") {
            let len = if !self.peek_sym("]") {
                Some(Box::new(self.parse_expr()?))
            } else {
                None
            };
            let end = self.expect_sym("]")?.end;
            target = TypeExpr {
                kind: TypeExprKind::Array {
                    elem: Box::new(target),
                    len,
                },
                is_const: false,
                is_volatile: false,
                span: start..end,
            };
        }
        let end = self.expect_sym(";")?.end;
        self.known_types.insert(name.clone());
        Ok(Item::Typedef {
            name,
            target,
            span: start..end,
        })
    }

    fn parse_enum(&mut self, start: usize) -> Result<Item, ()> {
        self.consume_kw("enum");
        let is_class = self.consume_kw("class") || self.consume_kw("struct");
        let name = if let Some((n, _)) = self.consume_any_ident() {
            self.known_types.insert(n.clone());
            n
        } else {
            format!("__anon_enum_{start}")
        };
        let underlying = if self.consume_sym(":") {
            Some(self.parse_type_expr()?)
        } else {
            None
        };
        let mut variants = Vec::new();
        if self.consume_sym("{") {
            while !self.at_end() && !self.peek_sym("}") {
                let (vname, vspan) = self.expect_ident()?;
                let val = if self.consume_sym("=") {
                    Some(self.parse_expr_no_comma()?)
                } else {
                    None
                };
                variants.push(EnumVariant {
                    name: vname,
                    value: val,
                    span: vspan,
                });
                if !self.consume_sym(",") {
                    break;
                }
            }
            self.expect_sym("}")?;
        }
        let end = self.expect_sym(";")?.end;
        Ok(Item::Enum {
            name,
            is_class,
            underlying,
            variants,
            span: start..end,
        })
    }

    fn parse_class_decl(
        &mut self,
        start: usize,
        template_params: Option<Vec<TemplateParam>>,
    ) -> Result<ClassDecl, ()> {
        let kind = if self.consume_kw("class") {
            ClassKind::Class
        } else if self.consume_kw("struct") {
            ClassKind::Struct
        } else {
            self.consume_kw("union");
            ClassKind::Union
        };
        let _ = self.parse_attributes();
        let (name, name_span) = if let Some(pair) = self.consume_any_ident() {
            self.known_types.insert(pair.0.clone());
            pair
        } else {
            (format!("__anon_class_{start}"), start..start)
        };
        let partial_spec_args = if self.peek_sym("<") {
            Some(self.parse_template_args()?)
        } else {
            None
        };
        let is_final = self.consume_ident_eq("final");

        if self.consume_sym(";") {
            return Ok(ClassDecl {
                kind,
                name,
                template_params: template_params.unwrap_or_default(),
                partial_spec_args,
                is_final,
                bases: Vec::new(),
                members: Vec::new(),
                is_forward_decl: true,
                span: start..self.prev_span().end,
                name_span,
            });
        }

        let mut bases = Vec::new();
        if self.consume_sym(":") {
            loop {
                let bstart = self.cur_span().start;
                let mut is_virtual = false;
                let mut access = match kind {
                    ClassKind::Class => Access::Private,
                    ClassKind::Struct | ClassKind::Union => Access::Public,
                };
                loop {
                    if self.consume_kw("virtual") {
                        is_virtual = true;
                    } else if self.consume_kw("public") {
                        access = Access::Public;
                    } else if self.consume_kw("protected") {
                        access = Access::Protected;
                    } else if self.consume_kw("private") {
                        access = Access::Private;
                    } else {
                        break;
                    }
                }
                let ty = self.parse_type_expr()?;
                let bend = self.prev_span().end;
                bases.push(BaseSpec {
                    access,
                    is_virtual,
                    ty,
                    span: bstart..bend,
                });
                if !self.consume_sym(",") {
                    break;
                }
            }
        }

        self.expect_sym("{")?;
        let mut cur_access = match kind {
            ClassKind::Class => Access::Private,
            ClassKind::Struct | ClassKind::Union => Access::Public,
        };
        let mut members = Vec::new();

        while !self.at_end() && !self.peek_sym("}") {
            if self.consume_sym(";") {
                continue;
            }
            if self.consume_kw("public") {
                self.expect_sym(":")?;
                cur_access = Access::Public;
                continue;
            }
            if self.consume_kw("protected") {
                self.expect_sym(":")?;
                cur_access = Access::Protected;
                continue;
            }
            if self.consume_kw("private") {
                self.expect_sym(":")?;
                cur_access = Access::Private;
                continue;
            }
            let prev = self.pos;
            match self.parse_class_member(&name, cur_access) {
                Ok(mut ms) => members.append(&mut ms),
                Err(()) => {
                    if !self.sync_to_stmt_or_item(prev) {
                        break;
                    }
                }
            }
        }

        let end = self.expect_sym("}")?.end;
        let _ = self.consume_sym(";");
        Ok(ClassDecl {
            kind,
            name,
            template_params: template_params.unwrap_or_default(),
            partial_spec_args,
            is_final,
            bases,
            members,
            is_forward_decl: false,
            span: start..end,
            name_span,
        })
    }

    fn parse_class_member(
        &mut self,
        class_name: &str,
        access: Access,
    ) -> Result<Vec<ClassMember>, ()> {
        let mstart = self.cur_span().start;
        let _ = self.parse_attributes();

        if self.consume_kw("friend") {
            let _ = self.consume_kw("class") || self.consume_kw("struct");
            let cname = self.consume_any_ident().map(|(n, _)| n).unwrap_or_default();
            while !self.at_end() && !self.peek_sym(";") && !self.peek_sym("{") {
                self.pos += 1;
            }
            if self.peek_sym("{") {
                self.skip_balanced_braces();
            } else {
                let _ = self.consume_sym(";");
            }
            return Ok(vec![ClassMember::Friend {
                class_name: cname,
                span: mstart..self.prev_span().end,
            }]);
        }

        if self.consume_kw("static_assert") {
            self.expect_sym("(")?;
            let cond = self.parse_expr_no_comma()?;
            let msg = if self.consume_sym(",") {
                if let Some(Token {
                    kind: TokenKind::StrLit(b),
                    ..
                }) = self.peek().cloned()
                {
                    self.pos += 1;
                    Some(String::from_utf8_lossy(&b).into_owned())
                } else {
                    None
                }
            } else {
                None
            };
            self.expect_sym(")")?;
            let end = self.expect_sym(";")?.end;
            return Ok(vec![ClassMember::NestedItem {
                item: Box::new(Item::StaticAssert {
                    cond,
                    msg,
                    span: mstart..end,
                }),
                access,
            }]);
        }

        let template_params = if self.peek_kw("template") {
            let params = self.parse_template_params()?;
            for p in &params {
                if let TemplateParam::Type { name, .. } = p {
                    self.known_types.insert(name.clone());
                }
            }
            Some(params)
        } else {
            None
        };

        if self.consume_kw("typedef") {
            let it = self.parse_typedef(mstart)?;
            return Ok(vec![ClassMember::NestedItem {
                item: Box::new(it),
                access,
            }]);
        }
        if self.consume_kw("using") {
            let (alias_name, _) = self.expect_ident()?;
            if self.consume_sym("=") {
                let target = self.parse_type_expr()?;
                let end = self.expect_sym(";")?.end;
                self.known_types.insert(alias_name.clone());
                return Ok(vec![ClassMember::NestedItem {
                    item: Box::new(Item::UsingAlias {
                        name: alias_name,
                        template_params: template_params.unwrap_or_default(),
                        target,
                        span: mstart..end,
                    }),
                    access,
                }]);
            }
            while !self.at_end() && !self.consume_sym(";") {
                self.pos += 1;
            }
            return Ok(Vec::new());
        }
        if self.peek_kw("enum") {
            let it = self.parse_enum(mstart)?;
            return Ok(vec![ClassMember::NestedItem {
                item: Box::new(it),
                access,
            }]);
        }
        if self.peek_kw("class") || self.peek_kw("struct") || self.peek_kw("union") {
            let save = self.pos;
            let is_cd = self.looks_like_class_decl();
            self.pos = save;
            if is_cd {
                let cd = self.parse_class_decl(mstart, template_params)?;
                return Ok(vec![ClassMember::NestedItem {
                    item: Box::new(Item::Class(cd)),
                    access,
                }]);
            }
        }

        match self.parse_decl_item(mstart, template_params, Some(class_name))? {
            Some(Item::Function(func)) => Ok(vec![ClassMember::Method { func, access }]),
            Some(Item::GlobalVar(vars)) => Ok(vars
                .into_iter()
                .map(|decl| ClassMember::Field { decl, access })
                .collect()),
            Some(other) => Ok(vec![ClassMember::NestedItem {
                item: Box::new(other),
                access,
            }]),
            None => Ok(Vec::new()),
        }
    }

    fn parse_decl_specs(&mut self) -> DeclSpecs {
        let mut specs = DeclSpecs::default();
        loop {
            let (mu, _) = self.parse_attributes();
            if mu {
                specs.is_maybe_unused = true;
            }
            if self.consume_kw("static") {
                specs.is_static = true;
            } else if self.consume_kw("inline") {
                specs.is_inline = true;
            } else if self.consume_kw("constexpr")
                || self.consume_kw("consteval")
                || self.consume_kw("constinit")
            {
                specs.is_constexpr = true;
            } else if self.consume_kw("virtual") {
                specs.is_virtual = true;
            } else if self.consume_kw("explicit") {
                specs.is_explicit = true;
            } else if self.consume_kw("extern") {
                specs.is_extern = true;
            } else if self.consume_kw("mutable") {
                specs.is_mutable = true;
            } else if self.consume_kw("friend") {
                specs.is_friend = true;
            } else if self.consume_kw("typedef") {
                specs.is_typedef = true;
            } else if self.consume_kw("register") || self.consume_kw("thread_local") {
                // ignored storage specifiers
            } else {
                break;
            }
        }
        specs
    }

    fn parse_decl_item(
        &mut self,
        start: usize,
        template_params: Option<Vec<TemplateParam>>,
        enclosing_class: Option<&str>,
    ) -> Result<Option<Item>, ()> {
        let specs = self.parse_decl_specs();
        let tparams = template_params.unwrap_or_default();

        // 1. Destructor inside class: `~ClassName(...)`
        if self.peek_sym("~") {
            self.pos += 1;
            let (dname, nspan) = self.expect_ident()?;
            let func = self.parse_func_tail(
                start,
                tparams,
                Vec::new(),
                FuncName::Destructor(dname),
                nspan,
                None,
                &specs,
                enclosing_class.is_some(),
            )?;
            return Ok(Some(Item::Function(func)));
        }

        // 2. Constructor inside class: `ClassName(...)`
        if let Some(cname) = enclosing_class {
            if self.peek_ident(cname)
                && matches!(
                    self.peek_at(1),
                    Some(Token {
                        kind: TokenKind::Sym("("),
                        ..
                    })
                )
            {
                let (nm, nspan) = self.expect_ident()?;
                let func = self.parse_func_tail(
                    start,
                    tparams,
                    Vec::new(),
                    FuncName::Constructor(nm),
                    nspan,
                    None,
                    &specs,
                    true,
                )?;
                return Ok(Some(Item::Function(func)));
            }
        }

        // 3. Conversion operator inside class: `operator bool() const`
        if enclosing_class.is_some() && self.peek_kw("operator") {
            let nspan = self.cur_span();
            self.pos += 1;
            let target_ty = self.parse_type_expr()?;
            let func = self.parse_func_tail(
                start,
                tparams,
                Vec::new(),
                FuncName::Conversion(target_ty.clone()),
                nspan,
                Some(target_ty),
                &specs,
                true,
            )?;
            return Ok(Some(Item::Function(func)));
        }

        // 4. Out-of-line constructor/destructor: `Class::Class(...)` or `Class::~Class(...)`
        if enclosing_class.is_none() {
            let save = self.pos;
            if let Ok((qual, fn_name, nspan)) = self.try_parse_out_of_line_ctor_dtor() {
                let func = self
                    .parse_func_tail(start, tparams, qual, fn_name, nspan, None, &specs, false)?;
                return Ok(Some(Item::Function(func)));
            }
            self.pos = save;
        }

        // 5. Regular type + declarator (function, method, operator, or variable(s))
        let base_ty = self.parse_type_expr_base()?;
        let (decl_ty, qualifier_path, fn_name, name_span) = self.parse_declarator(base_ty)?;

        // If followed by `(` and NOT a variable direct-init (check if params or args)
        let is_func = if self.peek_sym("(") {
            match &fn_name {
                FuncName::Operator(_) | FuncName::Constructor(_) | FuncName::Destructor(_) => true,
                FuncName::Ident(_) => {
                    if !qualifier_path.is_empty() || enclosing_class.is_some() {
                        // In class body or out-of-line: `Foo::bar(...)` or `int foo(...)`
                        // Note: field direct-init `int x(1);` is invalid in C++ class body (must be `= 1` or `{1}`),
                        // so `(` in class body is ALWAYS a method!
                        true
                    } else {
                        // At namespace/global scope, distinguish `int f(int a)` vs `Box b(5);`
                        self.looks_like_param_list()
                    }
                }
                FuncName::Conversion(_) => true,
            }
        } else {
            false
        };

        if is_func {
            let func = self.parse_func_tail(
                start,
                tparams,
                qualifier_path,
                fn_name,
                name_span,
                Some(decl_ty),
                &specs,
                enclosing_class.is_some(),
            )?;
            return Ok(Some(Item::Function(func)));
        }

        // Otherwise: variable / field declaration(s)
        let first_name = match fn_name {
            FuncName::Ident(n) => n,
            _ => {
                self.err_at(name_span, "expected variable name");
                return Err(());
            }
        };
        let mut vars = Vec::new();
        let mut cur_ty = decl_ty.clone();
        let mut cur_name = first_name;
        let mut cur_nspan = name_span;
        loop {
            while self.consume_sym("[") {
                let len = if !self.peek_sym("]") {
                    Some(Box::new(self.parse_expr()?))
                } else {
                    None
                };
                let end = self.expect_sym("]")?.end;
                cur_ty = TypeExpr {
                    kind: TypeExprKind::Array {
                        elem: Box::new(cur_ty),
                        len,
                    },
                    is_const: false,
                    is_volatile: false,
                    span: start..end,
                };
            }
            let init = self.parse_var_init_opt()?;
            let vend = self.prev_span().end;
            vars.push(VarDecl {
                ty: cur_ty,
                name: cur_name,
                init,
                is_static: specs.is_static,
                is_extern: specs.is_extern,
                is_constexpr: specs.is_constexpr,
                is_mutable: specs.is_mutable,
                is_maybe_unused: specs.is_maybe_unused,
                span: start..vend,
                name_span: cur_nspan,
            });
            if !self.consume_sym(",") {
                break;
            }
            let base_no_ptr = strip_declarator_ptr_ref(&decl_ty);
            let (nty, _, nfn, nsp) = self.parse_declarator(base_no_ptr)?;
            cur_ty = nty;
            cur_name = match nfn {
                FuncName::Ident(n) => n,
                _ => {
                    self.err_at(nsp, "expected variable name");
                    return Err(());
                }
            };
            cur_nspan = nsp;
        }
        let _ = self.expect_sym(";");
        Ok(Some(Item::GlobalVar(vars)))
    }

    fn try_parse_out_of_line_ctor_dtor(
        &mut self,
    ) -> Result<(Vec<QualifiedSeg>, FuncName, Span), ()> {
        let mut segs = Vec::new();
        let _ = self.consume_sym("::");
        let (first, fsp) = self.consume_any_ident().ok_or(())?;
        let targs = if self.peek_sym("<") {
            self.parse_template_args().map_err(|_| ())?
        } else {
            Vec::new()
        };
        segs.push(QualifiedSeg {
            name: first,
            template_args: targs,
            span: fsp,
        });
        if !self.consume_sym("::") {
            return Err(());
        }
        loop {
            if self.consume_sym("~") {
                let (dname, nspan) = self.consume_any_ident().ok_or(())?;
                if self.peek_sym("(") {
                    return Ok((segs, FuncName::Destructor(dname), nspan));
                }
                return Err(());
            }
            let (seg_name, sp) = self.consume_any_ident().ok_or(())?;
            if self.peek_sym("(") && segs.last().is_some_and(|s| s.name == seg_name) {
                return Ok((segs, FuncName::Constructor(seg_name), sp));
            }
            let targs = if self.peek_sym("<") {
                self.parse_template_args().map_err(|_| ())?
            } else {
                Vec::new()
            };
            segs.push(QualifiedSeg {
                name: seg_name,
                template_args: targs,
                span: sp,
            });
            if !self.consume_sym("::") {
                return Err(());
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn parse_func_tail(
        &mut self,
        start: usize,
        template_params: Vec<TemplateParam>,
        qualifier_path: Vec<QualifiedSeg>,
        name: FuncName,
        name_span: Span,
        mut return_type: Option<TypeExpr>,
        specs: &DeclSpecs,
        in_class_body: bool,
    ) -> Result<FuncDecl, ()> {
        let params = self.parse_param_list()?;
        let mut is_const = false;
        let mut is_noexcept = false;
        let mut is_override = false;
        let mut is_final = false;
        let mut is_pure_virtual = false;

        loop {
            if self.consume_kw("const") {
                is_const = true;
            } else if self.consume_kw("noexcept") {
                is_noexcept = true;
                if self.consume_sym("(") {
                    let _ = self.parse_expr();
                    let _ = self.expect_sym(")");
                }
            } else if self.consume_ident_eq("override") {
                is_override = true;
            } else if self.consume_ident_eq("final") {
                is_final = true;
            } else if self.consume_sym("&") || self.consume_sym("&&") || self.consume_kw("volatile")
            {
                // ref-qualifier ignored cleanly
            } else if self.consume_sym("->") {
                return_type = Some(self.parse_type_expr()?);
            } else {
                break;
            }
        }

        // `= 0;` | `= default;` | `= delete;`
        if self.consume_sym("=") {
            if self.consume_kw("default") {
                let end = self.expect_sym(";")?.end;
                return Ok(FuncDecl {
                    template_params,
                    qualifier_path,
                    name,
                    return_type,
                    params,
                    is_const,
                    is_virtual: specs.is_virtual,
                    is_override,
                    is_final,
                    is_pure_virtual: false,
                    is_static: specs.is_static,
                    is_inline: specs.is_inline || in_class_body,
                    is_constexpr: specs.is_constexpr,
                    is_explicit: specs.is_explicit,
                    is_noexcept,
                    is_extern_c: self.in_extern_c,
                    ctor_inits: Vec::new(),
                    body: FuncBody::Defaulted,
                    name_span,
                    span: start..end,
                });
            }
            if self.consume_kw("delete") {
                let end = self.expect_sym(";")?.end;
                return Ok(FuncDecl {
                    template_params,
                    qualifier_path,
                    name,
                    return_type,
                    params,
                    is_const,
                    is_virtual: specs.is_virtual,
                    is_override,
                    is_final,
                    is_pure_virtual: false,
                    is_static: specs.is_static,
                    is_inline: specs.is_inline || in_class_body,
                    is_constexpr: specs.is_constexpr,
                    is_explicit: specs.is_explicit,
                    is_noexcept,
                    is_extern_c: self.in_extern_c,
                    ctor_inits: Vec::new(),
                    body: FuncBody::Deleted,
                    name_span,
                    span: start..end,
                });
            }
            if matches!(
                self.peek(),
                Some(Token {
                    kind: TokenKind::IntLit { value: 0, .. },
                    ..
                })
            ) {
                self.pos += 1;
                is_pure_virtual = true;
                let end = self.expect_sym(";")?.end;
                return Ok(FuncDecl {
                    template_params,
                    qualifier_path,
                    name,
                    return_type,
                    params,
                    is_const,
                    is_virtual: specs.is_virtual || is_pure_virtual,
                    is_override,
                    is_final,
                    is_pure_virtual,
                    is_static: specs.is_static,
                    is_inline: specs.is_inline,
                    is_constexpr: specs.is_constexpr,
                    is_explicit: specs.is_explicit,
                    is_noexcept,
                    is_extern_c: self.in_extern_c,
                    ctor_inits: Vec::new(),
                    body: FuncBody::DeclOnly,
                    name_span,
                    span: start..end,
                });
            }
            self.err_here("expected `0`, `default`, or `delete` after `=`");
            return Err(());
        }

        // Constructor member initializer list `: a(1), Base(x)`
        let mut ctor_inits = Vec::new();
        if self.consume_sym(":") {
            loop {
                let istart = self.cur_span().start;
                let (first, _) = self.expect_ident()?;
                let mut iname = first;
                // Qualified base-class initializer (e.g. `std::runtime_error(m)`)
                while self.consume_sym("::") {
                    let _ = self.consume_kw("template");
                    let (seg, _) = self.expect_ident()?;
                    iname.push_str("::");
                    iname.push_str(&seg);
                }
                let targs = if self.peek_sym("<") {
                    self.parse_template_args()?
                } else {
                    Vec::new()
                };
                let args = if self.consume_sym("(") {
                    let a = self.parse_arg_list(")")?;
                    self.expect_sym(")")?;
                    a
                } else if self.consume_sym("{") {
                    let a = self.parse_arg_list("}")?;
                    self.expect_sym("}")?;
                    a
                } else {
                    self.err_here("expected `(` or `{` in member initializer");
                    return Err(());
                };
                let iend = self.prev_span().end;
                ctor_inits.push(MemberInit {
                    name: iname,
                    template_args: targs,
                    args,
                    span: istart..iend,
                });
                if !self.consume_sym(",") {
                    break;
                }
            }
        }

        if self.consume_sym(";") {
            return Ok(FuncDecl {
                template_params,
                qualifier_path,
                name,
                return_type,
                params,
                is_const,
                is_virtual: specs.is_virtual,
                is_override,
                is_final,
                is_pure_virtual,
                is_static: specs.is_static,
                is_inline: specs.is_inline,
                is_constexpr: specs.is_constexpr,
                is_explicit: specs.is_explicit,
                is_noexcept,
                is_extern_c: self.in_extern_c,
                ctor_inits,
                body: FuncBody::DeclOnly,
                name_span,
                span: start..self.prev_span().end,
            });
        }

        let (stmts, bend) = self.parse_block_stmts()?;
        Ok(FuncDecl {
            template_params,
            qualifier_path,
            name,
            return_type,
            params,
            is_const,
            is_virtual: specs.is_virtual,
            is_override,
            is_final,
            is_pure_virtual,
            is_static: specs.is_static,
            is_inline: specs.is_inline || in_class_body,
            is_constexpr: specs.is_constexpr,
            is_explicit: specs.is_explicit,
            is_noexcept,
            is_extern_c: self.in_extern_c,
            ctor_inits,
            body: FuncBody::Block(stmts),
            name_span,
            span: start..bend,
        })
    }

    fn parse_param_list(&mut self) -> Result<Vec<ParamDecl>, ()> {
        self.expect_sym("(")?;
        let mut params = Vec::new();
        if self.consume_sym(")") {
            return Ok(params);
        }
        // `(void)` -> 0 params
        if self.peek_kw("void")
            && matches!(
                self.peek_at(1),
                Some(Token {
                    kind: TokenKind::Sym(")"),
                    ..
                })
            )
        {
            self.pos += 2;
            return Ok(params);
        }
        while !self.at_end() && !self.peek_sym(")") {
            if self.consume_sym("...") {
                break;
            }
            let pstart = self.cur_span().start;
            let (is_maybe_unused, _) = self.parse_attributes();
            let mut ty = self.parse_type_expr()?;
            let name = self.consume_any_ident().map(|(n, _)| n);
            while self.consume_sym("[") {
                let len = if !self.peek_sym("]") {
                    Some(Box::new(self.parse_expr()?))
                } else {
                    None
                };
                let end = self.expect_sym("]")?.end;
                ty = TypeExpr {
                    kind: TypeExprKind::Array {
                        elem: Box::new(ty),
                        len,
                    },
                    is_const: false,
                    is_volatile: false,
                    span: pstart..end,
                };
            }
            let default = if self.consume_sym("=") {
                Some(self.parse_expr_no_comma()?)
            } else {
                None
            };
            let pend = self.prev_span().end;
            params.push(ParamDecl {
                ty,
                name,
                default,
                is_maybe_unused,
                span: pstart..pend,
            });
            if !self.consume_sym(",") {
                break;
            }
        }
        self.expect_sym(")")?;
        Ok(params)
    }

    fn looks_like_param_list(&self) -> bool {
        if !self.peek_sym("(") {
            return false;
        }
        let Some(t1) = self.peek_at(1) else {
            return false;
        };
        match &t1.kind {
            TokenKind::Sym(")") => true,
            TokenKind::Kw(
                "void" | "bool" | "char" | "char8_t" | "char16_t" | "char32_t" | "short" | "int"
                | "long" | "signed" | "unsigned" | "float" | "double" | "const" | "volatile"
                | "auto" | "struct" | "class" | "enum" | "typename",
            ) => true,
            TokenKind::Sym("[") => true, // [[maybe_unused]]
            TokenKind::Ident(id) => {
                self.known_types.contains(id)
                    || matches!(
                        self.peek_at(2),
                        Some(Token {
                            kind: TokenKind::Sym("::" | "*" | "&" | "&&" | "<"),
                            ..
                        }) | Some(Token {
                            kind: TokenKind::Ident(_),
                            ..
                        })
                    )
            }
            TokenKind::Sym("::") => true,
            _ => false,
        }
    }

    fn parse_declarator(
        &mut self,
        base_ty: TypeExpr,
    ) -> Result<(TypeExpr, Vec<QualifiedSeg>, FuncName, Span), ()> {
        let ty = self.parse_ptr_ref_suffixes(base_ty);
        let mut qualifier = Vec::new();
        let _ = self.consume_sym("::");

        if self.peek_kw("operator") {
            let (op_name, nspan) = self.parse_operator_name()?;
            return Ok((ty, qualifier, op_name, nspan));
        }

        // Parse optional `A::B::` qualifier before final name / `operator...`
        let (mut cur_name, mut cur_span) = self.expect_ident()?;
        loop {
            let targs = if self.peek_sym("<") {
                self.parse_template_args()?
            } else {
                Vec::new()
            };
            if self.consume_sym("::") {
                qualifier.push(QualifiedSeg {
                    name: cur_name,
                    template_args: targs,
                    span: cur_span,
                });
                if self.peek_kw("operator") {
                    let (op_name, nspan) = self.parse_operator_name()?;
                    return Ok((ty, qualifier, op_name, nspan));
                }
                if self.consume_sym("~") {
                    let (dname, nspan) = self.expect_ident()?;
                    return Ok((ty, qualifier, FuncName::Destructor(dname), nspan));
                }
                let (next_n, next_sp) = self.expect_ident()?;
                cur_name = next_n;
                cur_span = next_sp;
            } else {
                return Ok((ty, qualifier, FuncName::Ident(cur_name), cur_span));
            }
        }
    }

    fn parse_operator_name(&mut self) -> Result<(FuncName, Span), ()> {
        let start = self.cur_span().start;
        self.consume_kw("operator");
        let kind = if self.consume_sym("+") {
            OpKind::Add
        } else if self.consume_sym("-") {
            OpKind::Sub
        } else if self.consume_sym("*") {
            OpKind::Mul
        } else if self.consume_sym("/") {
            OpKind::Div
        } else if self.consume_sym("%") {
            OpKind::Mod
        } else if self.consume_sym("==") {
            OpKind::Eq
        } else if self.consume_sym("!=") {
            OpKind::Ne
        } else if self.consume_sym("<=") {
            OpKind::Le
        } else if self.consume_sym(">=") {
            OpKind::Ge
        } else if self.consume_sym("<") {
            OpKind::Lt
        } else if self.consume_sym(">") {
            OpKind::Gt
        } else if self.consume_sym("[") {
            self.expect_sym("]")?;
            OpKind::Subscript
        } else if self.consume_sym("(") {
            self.expect_sym(")")?;
            OpKind::Call
        } else if self.consume_sym("->") {
            OpKind::Arrow
        } else if self.consume_sym("++") {
            OpKind::Inc
        } else if self.consume_sym("--") {
            OpKind::Dec
        } else if self.consume_sym("<<") {
            OpKind::Shl
        } else if self.consume_sym(">>") {
            OpKind::Shr
        } else if self.consume_sym("=") {
            OpKind::Assign
        } else if self.consume_sym("+=") {
            OpKind::AddAssign
        } else if self.consume_sym("-=") {
            OpKind::SubAssign
        } else if self.consume_sym("*=") {
            OpKind::MulAssign
        } else if self.consume_sym("/=") {
            OpKind::DivAssign
        } else if self.consume_sym("&") {
            OpKind::BitAnd
        } else if self.consume_sym("|") {
            OpKind::BitOr
        } else if self.consume_sym("^") {
            OpKind::BitXor
        } else if self.consume_sym("~") {
            OpKind::BitNot
        } else if self.consume_sym("!") {
            OpKind::LogNot
        } else if self.consume_sym("&&") {
            OpKind::LogAnd
        } else if self.consume_sym("||") {
            OpKind::LogOr
        } else {
            let target = self.parse_type_expr()?;
            let end = self.prev_span().end;
            return Ok((FuncName::Conversion(target), start..end));
        };
        let end = self.prev_span().end;
        Ok((FuncName::Operator(kind), start..end))
    }

    fn parse_type_expr(&mut self) -> Result<TypeExpr, ()> {
        let base = self.parse_type_expr_base()?;
        Ok(self.parse_ptr_ref_suffixes(base))
    }

    fn parse_ptr_ref_suffixes(&mut self, mut ty: TypeExpr) -> TypeExpr {
        loop {
            if self.consume_sym("*") {
                let is_const = self.consume_kw("const");
                let is_volatile = self.consume_kw("volatile");
                let sp = ty.span.start..self.prev_span().end;
                ty = TypeExpr {
                    kind: TypeExprKind::Pointer {
                        pointee: Box::new(ty),
                    },
                    is_const,
                    is_volatile,
                    span: sp,
                };
            } else if self.consume_sym("&&") {
                let sp = ty.span.start..self.prev_span().end;
                ty = TypeExpr {
                    kind: TypeExprKind::RValueRef(Box::new(ty)),
                    is_const: false,
                    is_volatile: false,
                    span: sp,
                };
            } else if self.consume_sym("&") {
                let sp = ty.span.start..self.prev_span().end;
                ty = TypeExpr {
                    kind: TypeExprKind::LValueRef(Box::new(ty)),
                    is_const: false,
                    is_volatile: false,
                    span: sp,
                };
            } else if self.consume_kw("const") {
                ty.is_const = true;
            } else if self.consume_kw("volatile") {
                ty.is_volatile = true;
            } else {
                break;
            }
        }
        ty
    }

    fn parse_type_expr_base(&mut self) -> Result<TypeExpr, ()> {
        let start = self.cur_span().start;
        let mut is_const = false;
        let mut is_volatile = false;
        loop {
            if self.consume_kw("const") {
                is_const = true;
            } else if self.consume_kw("volatile") {
                is_volatile = true;
            } else if self.consume_kw("typename")
                || self.consume_kw("struct")
                || self.consume_kw("class")
                || self.consume_kw("enum")
                || self.consume_kw("union")
            {
                // elaborated type specifier
            } else {
                break;
            }
        }

        if self.consume_kw("void") {
            let end = self.prev_span().end;
            return Ok(self.finish_trailing_cv(
                TypeExprKind::Void,
                is_const,
                is_volatile,
                start..end,
            ));
        }
        if self.consume_kw("bool") {
            let end = self.prev_span().end;
            return Ok(self.finish_trailing_cv(
                TypeExprKind::Bool,
                is_const,
                is_volatile,
                start..end,
            ));
        }
        if self.consume_kw("auto") {
            let end = self.prev_span().end;
            return Ok(self.finish_trailing_cv(
                TypeExprKind::Auto,
                is_const,
                is_volatile,
                start..end,
            ));
        }
        if self.consume_kw("decltype") {
            self.expect_sym("(")?;
            let e = self.parse_expr()?;
            let end = self.expect_sym(")")?.end;
            return Ok(self.finish_trailing_cv(
                TypeExprKind::Decltype(Box::new(e)),
                is_const,
                is_volatile,
                start..end,
            ));
        }
        if self.consume_kw("char8_t") {
            let end = self.prev_span().end;
            return Ok(self.finish_trailing_cv(
                TypeExprKind::UChar,
                is_const,
                is_volatile,
                start..end,
            ));
        }
        if self.consume_kw("char16_t") {
            let end = self.prev_span().end;
            return Ok(self.finish_trailing_cv(
                TypeExprKind::UShort,
                is_const,
                is_volatile,
                start..end,
            ));
        }
        if self.consume_kw("char32_t") || self.consume_kw("wchar_t") {
            let end = self.prev_span().end;
            return Ok(self.finish_trailing_cv(
                TypeExprKind::UInt,
                is_const,
                is_volatile,
                start..end,
            ));
        }
        if self.consume_kw("float") {
            let end = self.prev_span().end;
            return Ok(self.finish_trailing_cv(
                TypeExprKind::Float,
                is_const,
                is_volatile,
                start..end,
            ));
        }
        if self.consume_kw("double") {
            let end = self.prev_span().end;
            return Ok(self.finish_trailing_cv(
                TypeExprKind::Double,
                is_const,
                is_volatile,
                start..end,
            ));
        }

        // Integral type combinations: signed/unsigned/short/long/char/int
        let mut saw_int_spec = false;
        let mut is_signed = false;
        let mut is_unsigned = false;
        let mut is_char = false;
        let mut is_short = false;
        let mut long_cnt = 0_u8;
        let mut is_double = false;
        loop {
            if self.consume_kw("signed") {
                is_signed = true;
                saw_int_spec = true;
            } else if self.consume_kw("unsigned") {
                is_unsigned = true;
                saw_int_spec = true;
            } else if self.consume_kw("char") {
                is_char = true;
                saw_int_spec = true;
            } else if self.consume_kw("short") {
                is_short = true;
                saw_int_spec = true;
            } else if self.consume_kw("long") {
                long_cnt = long_cnt.saturating_add(1);
                saw_int_spec = true;
            } else if self.consume_kw("int") {
                saw_int_spec = true;
            } else if saw_int_spec && self.consume_kw("double") {
                is_double = true;
            } else if saw_int_spec && self.consume_kw("const") {
                is_const = true;
            } else {
                break;
            }
        }
        if saw_int_spec {
            let kind = if is_double {
                TypeExprKind::Double
            } else if is_char {
                if is_unsigned {
                    TypeExprKind::UChar
                } else if is_signed {
                    TypeExprKind::SChar
                } else {
                    TypeExprKind::Char
                }
            } else if is_short {
                if is_unsigned {
                    TypeExprKind::UShort
                } else {
                    TypeExprKind::Short
                }
            } else if long_cnt >= 2 {
                if is_unsigned {
                    TypeExprKind::ULongLong
                } else {
                    TypeExprKind::LongLong
                }
            } else if long_cnt == 1 {
                if is_unsigned {
                    TypeExprKind::ULong
                } else {
                    TypeExprKind::Long
                }
            } else if is_unsigned {
                TypeExprKind::UInt
            } else {
                TypeExprKind::Int
            };
            let end = self.prev_span().end;
            return Ok(self.finish_trailing_cv(kind, is_const, is_volatile, start..end));
        }

        // Qualified type name (e.g. `std::vector<int>`, `::std::exception`, `MyClass`)
        let qn = self.parse_qualified_name(true)?;
        let end = qn.span.end;
        Ok(self.finish_trailing_cv(TypeExprKind::Named(qn), is_const, is_volatile, start..end))
    }

    fn finish_trailing_cv(
        &mut self,
        kind: TypeExprKind,
        mut is_const: bool,
        mut is_volatile: bool,
        span: Span,
    ) -> TypeExpr {
        loop {
            if self.consume_kw("const") {
                is_const = true;
            } else if self.consume_kw("volatile") {
                is_volatile = true;
            } else {
                break;
            }
        }
        TypeExpr {
            kind,
            is_const,
            is_volatile,
            span,
        }
    }

    fn parse_qualified_name(&mut self, allow_template_args: bool) -> Result<QualifiedName, ()> {
        let start = self.cur_span().start;
        let global = self.consume_sym("::");
        let mut segments = Vec::new();
        loop {
            let (name, nsp) = self.expect_ident()?;
            let template_args = if allow_template_args && self.peek_sym("<") {
                self.parse_template_args()?
            } else {
                Vec::new()
            };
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

    fn parse_block_stmts(&mut self) -> Result<(Vec<Stmt>, usize), ()> {
        self.enter_depth()?;
        let res = (|| {
            self.expect_sym("{")?;
            let mut stmts = Vec::new();
            while !self.at_end() && !self.peek_sym("}") {
                let prev = self.pos;
                match self.parse_stmt() {
                    Ok(s) => stmts.push(s),
                    Err(()) => {
                        if !self.sync_to_stmt_or_item(prev) {
                            break;
                        }
                    }
                }
            }
            let end = self.expect_sym("}")?.end;
            Ok((stmts, end))
        })();
        self.leave_depth();
        res
    }

    fn parse_stmt(&mut self) -> Result<Stmt, ()> {
        self.enter_depth()?;
        let res = self.parse_stmt_inner();
        self.leave_depth();
        res
    }

    fn parse_stmt_inner(&mut self) -> Result<Stmt, ()> {
        let start = self.cur_span().start;

        if matches!(
            self.peek(),
            Some(Token {
                kind: TokenKind::FallthroughComment,
                ..
            })
        ) {
            let sp = self.cur_span();
            self.pos += 1;
            return Ok(Stmt::Fallthrough(sp));
        }

        let (attr_maybe_unused, attr_fallthrough) = self.parse_attributes();
        if attr_fallthrough {
            self.consume_sym(";");
            let end = self.prev_span().end;
            return Ok(Stmt::Fallthrough(start..end));
        }

        if self.consume_sym(";") {
            return Ok(Stmt::Empty(start..self.prev_span().end));
        }

        if self.peek_sym("{") {
            let (stmts, end) = self.parse_block_stmts()?;
            return Ok(Stmt::Block(stmts, start..end));
        }

        // Unsupported C++20 coroutine / asm keywords
        if self.peek_kw("asm") {
            let sp = self.cur_span();
            self.pos += 1;
            self.skip_balanced_parens_or_until_semi();
            return Ok(Stmt::Unsupported {
                feature: "inline_asm".to_owned(),
                msg: "inline assembly (`asm`) is outside deterministic VM scope".to_owned(),
                span: sp,
            });
        }
        if self.peek_kw("co_await") || self.peek_kw("co_return") || self.peek_kw("co_yield") {
            let sp = self.cur_span();
            self.pos += 1;
            while !self.at_end() && !self.consume_sym(";") && !self.peek_sym("}") {
                self.pos += 1;
            }
            return Ok(Stmt::Unsupported {
                feature: "cpp20_coroutines".to_owned(),
                msg: "C++20 coroutines (`co_await`/`co_yield`/`co_return`) are outside deterministic VM scope".to_owned(),
                span: sp,
            });
        }

        if self.consume_kw("return") {
            let expr = if self.peek_sym(";") {
                None
            } else {
                Some(self.parse_expr()?)
            };
            let end = self.expect_sym(";")?.end;
            return Ok(Stmt::Return(expr, start..end));
        }

        if self.consume_kw("break") {
            let end = self.expect_sym(";")?.end;
            return Ok(Stmt::Break(start..end));
        }

        if self.consume_kw("continue") {
            let end = self.expect_sym(";")?.end;
            return Ok(Stmt::Continue(start..end));
        }

        if self.consume_kw("throw") {
            let expr = if self.peek_sym(";") {
                None
            } else {
                Some(self.parse_expr()?)
            };
            let end = self.expect_sym(";")?.end;
            return Ok(Stmt::Throw(expr, start..end));
        }

        if self.consume_kw("if") {
            let is_constexpr = self.consume_kw("constexpr");
            self.expect_sym("(")?;
            // Optional C++17 init-statement: `if (int x = f(); x > 0)`
            let mut init = None;
            let cond = if self.has_top_level_semi_before_rparen() {
                let s = self.parse_stmt()?;
                init = Some(Box::new(s));
                self.parse_expr()?
            } else {
                self.parse_expr()?
            };
            self.expect_sym(")")?;
            let then_branch = Box::new(self.parse_stmt()?);
            let else_branch = if self.consume_kw("else") {
                Some(Box::new(self.parse_stmt()?))
            } else {
                None
            };
            let end = self.prev_span().end;
            return Ok(Stmt::If {
                is_constexpr,
                init,
                cond,
                then_branch,
                else_branch,
                span: start..end,
            });
        }

        if self.consume_kw("while") {
            self.expect_sym("(")?;
            let cond = self.parse_expr()?;
            self.expect_sym(")")?;
            let body = Box::new(self.parse_stmt()?);
            let end = self.prev_span().end;
            return Ok(Stmt::While {
                cond,
                body,
                span: start..end,
            });
        }

        if self.consume_kw("do") {
            let body = Box::new(self.parse_stmt()?);
            if !self.consume_kw("while") {
                self.err_here("expected `while` after `do` body");
                return Err(());
            }
            self.expect_sym("(")?;
            let cond = self.parse_expr()?;
            self.expect_sym(")")?;
            let end = self.expect_sym(";")?.end;
            return Ok(Stmt::DoWhile {
                body,
                cond,
                span: start..end,
            });
        }

        if self.consume_kw("for") {
            return self.parse_for_stmt(start);
        }

        if self.consume_kw("switch") {
            return self.parse_switch_stmt(start);
        }

        if self.consume_kw("try") {
            return self.parse_try_stmt(start);
        }

        if self.consume_kw("static_assert") {
            self.expect_sym("(")?;
            let cond = self.parse_expr_no_comma()?;
            let msg = if self.consume_sym(",") {
                if let Some(Token {
                    kind: TokenKind::StrLit(b),
                    ..
                }) = self.peek().cloned()
                {
                    self.pos += 1;
                    Some(String::from_utf8_lossy(&b).into_owned())
                } else {
                    None
                }
            } else {
                None
            };
            self.expect_sym(")")?;
            let end = self.expect_sym(";")?.end;
            return Ok(Stmt::StaticAssert {
                cond,
                msg,
                span: start..end,
            });
        }

        if self.peek_kw("using")
            || self.peek_kw("typedef")
            || self.peek_kw("enum")
            || ((self.peek_kw("class") || self.peek_kw("struct") || self.peek_kw("union")) && {
                let save = self.pos;
                let ok = self.looks_like_class_decl();
                self.pos = save;
                ok
            })
        {
            if let Some(item) = self.parse_item()? {
                return Ok(Stmt::LocalItem(Box::new(item)));
            }
            return Ok(Stmt::Empty(start..self.prev_span().end));
        }

        // Speculatively try structured binding or local variable declaration!
        let save = self.pos;
        let save_bag_len = self.bag.len();
        if let Some(stmt) = self.try_parse_local_decl(start, attr_maybe_unused) {
            if self.bag.len() == save_bag_len {
                return Ok(stmt);
            }
        }
        self.pos = save;

        // Expression statement
        let expr = self.parse_expr()?;
        let end = self.expect_sym(";")?.end;
        Ok(Stmt::Expr(expr, start..end))
    }

    fn has_top_level_semi_before_rparen(&self) -> bool {
        let mut i = self.pos;
        let mut depth = 0_usize;
        while i < self.tokens.len() {
            match &self.tokens[i].kind {
                TokenKind::Sym("(") | TokenKind::Sym("[") | TokenKind::Sym("{") => depth += 1,
                TokenKind::Sym(")") if depth == 0 => return false,
                TokenKind::Sym(")") | TokenKind::Sym("]") | TokenKind::Sym("}") => {
                    depth = depth.saturating_sub(1);
                }
                TokenKind::Sym(";") if depth == 0 => return true,
                _ => {}
            }
            i += 1;
        }
        false
    }

    fn has_range_for_colon(&self) -> bool {
        let mut i = self.pos;
        let mut depth = 0_usize;
        while i < self.tokens.len() {
            match &self.tokens[i].kind {
                TokenKind::Sym("(") | TokenKind::Sym("[") | TokenKind::Sym("{") => depth += 1,
                TokenKind::Sym(")") if depth == 0 => return false,
                TokenKind::Sym(")") | TokenKind::Sym("]") | TokenKind::Sym("}") => {
                    depth = depth.saturating_sub(1);
                }
                TokenKind::Sym(";") if depth == 0 => return false,
                TokenKind::Sym(":") if depth == 0 => return true,
                _ => {}
            }
            i += 1;
        }
        false
    }

    fn parse_for_stmt(&mut self, start: usize) -> Result<Stmt, ()> {
        self.expect_sym("(")?;
        if self.has_range_for_colon() {
            let dstart = self.cur_span().start;
            let ty = self.parse_type_expr()?;
            let (names, is_structured) = if self.consume_sym("[") {
                let mut ns = Vec::new();
                while !self.at_end() && !self.peek_sym("]") {
                    ns.push(self.expect_ident()?);
                    if !self.consume_sym(",") {
                        break;
                    }
                }
                self.expect_sym("]")?;
                (ns, true)
            } else {
                (vec![self.expect_ident()?], false)
            };
            let dend = self.prev_span().end;
            self.expect_sym(":")?;
            let range = self.parse_expr()?;
            self.expect_sym(")")?;
            let body = Box::new(self.parse_stmt()?);
            let end = self.prev_span().end;
            return Ok(Stmt::RangeFor {
                decl: RangeForDecl {
                    ty,
                    names,
                    is_structured,
                    span: dstart..dend,
                },
                range,
                body,
                span: start..end,
            });
        }

        let init = if self.consume_sym(";") {
            None
        } else {
            Some(Box::new(self.parse_stmt()?))
        };
        let cond = if self.peek_sym(";") {
            None
        } else {
            Some(self.parse_expr()?)
        };
        self.expect_sym(";")?;
        let step = if self.peek_sym(")") {
            None
        } else {
            Some(self.parse_expr()?)
        };
        self.expect_sym(")")?;
        let body = Box::new(self.parse_stmt()?);
        let end = self.prev_span().end;
        Ok(Stmt::For {
            init,
            cond,
            step,
            body,
            span: start..end,
        })
    }

    fn parse_switch_stmt(&mut self, start: usize) -> Result<Stmt, ()> {
        self.expect_sym("(")?;
        let cond = self.parse_expr()?;
        self.expect_sym(")")?;
        self.expect_sym("{")?;
        let mut cases = Vec::new();
        while !self.at_end() && !self.peek_sym("}") {
            let cstart = self.cur_span().start;
            let label = if self.consume_kw("case") {
                let e = self.parse_expr()?;
                self.expect_sym(":")?;
                Some(e)
            } else if self.consume_kw("default") {
                self.expect_sym(":")?;
                None
            } else {
                self.err_here("expected `case` or `default` inside `switch`");
                let prev = self.pos;
                if !self.sync_to_stmt_or_item(prev) {
                    break;
                }
                continue;
            };
            let mut stmts = Vec::new();
            let mut has_fallthrough = false;
            while !self.at_end()
                && !self.peek_sym("}")
                && !self.peek_kw("case")
                && !self.peek_kw("default")
            {
                let prev = self.pos;
                match self.parse_stmt() {
                    Ok(Stmt::Fallthrough(_)) => {
                        has_fallthrough = true;
                    }
                    Ok(s) => stmts.push(s),
                    Err(()) => {
                        if !self.sync_to_stmt_or_item(prev) {
                            break;
                        }
                    }
                }
            }
            let cend = self.prev_span().end;
            cases.push(SwitchCase {
                label,
                stmts,
                has_fallthrough,
                span: cstart..cend,
            });
        }
        let end = self.expect_sym("}")?.end;
        Ok(Stmt::Switch {
            cond,
            cases,
            span: start..end,
        })
    }

    fn parse_try_stmt(&mut self, start: usize) -> Result<Stmt, ()> {
        let (try_body, _) = self.parse_block_stmts()?;
        let mut catches = Vec::new();
        while self.consume_kw("catch") {
            let cstart = self.cur_span().start;
            self.expect_sym("(")?;
            let param = if self.consume_sym("...") {
                None
            } else {
                let ty = self.parse_type_expr()?;
                let nm = self.consume_any_ident().map(|(n, _)| n);
                Some((ty, nm))
            };
            self.expect_sym(")")?;
            let (body, cend) = self.parse_block_stmts()?;
            catches.push(CatchClause {
                param,
                body,
                span: cstart..cend,
            });
        }
        if catches.is_empty() {
            self.err_here("expected at least one `catch` clause after `try`");
            return Err(());
        }
        let end = self.prev_span().end;
        Ok(Stmt::Try {
            try_body,
            catches,
            span: start..end,
        })
    }

    fn try_parse_local_decl(&mut self, start: usize, attr_maybe_unused: bool) -> Option<Stmt> {
        let mut specs = self.parse_decl_specs();
        if attr_maybe_unused {
            specs.is_maybe_unused = true;
        }
        let mut is_const = false;
        if self.consume_kw("const") {
            is_const = true;
        }

        // Structured binding: `[const] auto [&|&&] [a, b] = expr;`
        if self.peek_kw("auto") {
            let after_auto = self.pos + 1;
            let mut j = after_auto;
            let mut is_ref = false;
            let mut is_rval_ref = false;
            if matches!(
                self.tokens.get(j),
                Some(Token {
                    kind: TokenKind::Sym("&&"),
                    ..
                })
            ) {
                is_rval_ref = true;
                j += 1;
            } else if matches!(
                self.tokens.get(j),
                Some(Token {
                    kind: TokenKind::Sym("&"),
                    ..
                })
            ) {
                is_ref = true;
                j += 1;
            }
            if matches!(
                self.tokens.get(j),
                Some(Token {
                    kind: TokenKind::Sym("["),
                    ..
                })
            ) {
                self.pos = j + 1;
                let mut names = Vec::new();
                while !self.at_end() && !self.peek_sym("]") {
                    names.push(self.expect_ident().ok()?);
                    if !self.consume_sym(",") {
                        break;
                    }
                }
                self.expect_sym("]").ok()?;
                let init = if self.consume_sym("=") {
                    self.parse_expr().ok()?
                } else if self.consume_sym("(") {
                    let e = self.parse_expr().ok()?;
                    self.expect_sym(")").ok()?;
                    e
                } else if self.consume_sym("{") {
                    let e = self.parse_expr().ok()?;
                    self.expect_sym("}").ok()?;
                    e
                } else {
                    return None;
                };
                let end = self.expect_sym(";").ok()?.end;
                return Some(Stmt::StructuredBinding {
                    is_const,
                    is_ref,
                    is_rval_ref,
                    names,
                    init,
                    span: start..end,
                });
            }
        }

        // Backtrack `const` so `parse_type_expr_base` sees it cleanly
        if is_const {
            self.pos -= 1;
        }

        // Quick rejection for obvious expressions (literals, unary ops, control flow)
        if !self.can_start_local_decl() {
            return None;
        }

        let base_ty = self.parse_type_expr_base().ok()?;
        let mut cur_ty = self.parse_ptr_ref_suffixes(base_ty.clone());

        // Must be followed by an identifier (variable name)!
        let (mut cur_name, mut cur_nspan) = self.consume_any_ident()?;

        // Ambiguity check for `a * b;`: if `cur_ty` is `Pointer(Named(simple))` with no `const`/`static`/`constexpr`
        // and next token is `;` AND base name is NOT in `known_types`, treat as multiplication expression!
        if !specs.is_static && !specs.is_constexpr && self.peek_sym(";") {
            if let TypeExprKind::Pointer { ref pointee } = cur_ty.kind {
                if let TypeExprKind::Named(ref qn) = pointee.kind {
                    if !qn.global
                        && qn.segments.len() == 1
                        && qn.segments[0].template_args.is_empty()
                        && !self.known_types.contains(&qn.segments[0].name)
                    {
                        return None;
                    }
                }
            }
        }

        // Must be followed by `;`, `=`, `(`, `{`, `[`, or `,`
        if !(self.peek_sym(";")
            || self.peek_sym("=")
            || self.peek_sym("(")
            || self.peek_sym("{")
            || self.peek_sym("[")
            || self.peek_sym(","))
        {
            return None;
        }

        let mut vars = Vec::new();
        loop {
            while self.consume_sym("[") {
                let len = if !self.peek_sym("]") {
                    Some(Box::new(self.parse_expr().ok()?))
                } else {
                    None
                };
                let end = self.expect_sym("]").ok()?.end;
                cur_ty = TypeExpr {
                    kind: TypeExprKind::Array {
                        elem: Box::new(cur_ty),
                        len,
                    },
                    is_const: false,
                    is_volatile: false,
                    span: start..end,
                };
            }
            let init = self.parse_var_init_opt().ok()?;
            let vend = self.prev_span().end;
            vars.push(VarDecl {
                ty: cur_ty,
                name: cur_name,
                init,
                is_static: specs.is_static,
                is_extern: specs.is_extern,
                is_constexpr: specs.is_constexpr,
                is_mutable: specs.is_mutable,
                is_maybe_unused: specs.is_maybe_unused,
                span: start..vend,
                name_span: cur_nspan,
            });
            if !self.consume_sym(",") {
                break;
            }
            cur_ty = self.parse_ptr_ref_suffixes(base_ty.clone());
            let (nn, nsp) = self.consume_any_ident()?;
            cur_name = nn;
            cur_nspan = nsp;
        }
        let end = self.expect_sym(";").ok()?.end;
        Some(Stmt::VarDecl(vars, start..end))
    }

    fn can_start_local_decl(&self) -> bool {
        let Some(tok) = self.peek() else {
            return false;
        };
        match &tok.kind {
            TokenKind::Kw(
                "void" | "bool" | "char" | "char8_t" | "char16_t" | "char32_t" | "wchar_t"
                | "short" | "int" | "long" | "signed" | "unsigned" | "float" | "double" | "const"
                | "volatile" | "auto" | "decltype" | "struct" | "class" | "enum" | "typename"
                | "static" | "constexpr" | "constinit" | "extern" | "mutable",
            ) => true,
            TokenKind::Sym("::") => true,
            _ => matches!(tok.kind, TokenKind::Ident(_)),
        }
    }

    fn parse_var_init_opt(&mut self) -> Result<Option<VarInit>, ()> {
        if self.consume_sym("=") {
            let e = self.parse_expr_no_comma()?;
            return Ok(Some(VarInit::Assign(e)));
        }
        if self.consume_sym("(") {
            let args = self.parse_arg_list(")")?;
            self.expect_sym(")")?;
            return Ok(Some(VarInit::Direct(args)));
        }
        if self.consume_sym("{") {
            let args = self.parse_arg_list("}")?;
            self.expect_sym("}")?;
            return Ok(Some(VarInit::Brace(args)));
        }
        Ok(None)
    }

    fn parse_arg_list(&mut self, close: &str) -> Result<Vec<Expr>, ()> {
        let mut args = Vec::new();
        while !self.at_end() && !self.peek_sym(close) {
            args.push(self.parse_expr_no_comma()?);
            if !self.consume_sym(",") {
                break;
            }
        }
        Ok(args)
    }

    // =========================================================================
    // Expressions (Precedence Climbing)
    // =========================================================================

    fn parse_expr(&mut self) -> Result<Expr, ()> {
        let mut lhs = self.parse_expr_no_comma()?;
        while self.consume_sym(",") {
            let rhs = self.parse_expr_no_comma()?;
            let sp = lhs.span.start..rhs.span.end;
            lhs = Expr {
                kind: ExprKind::Binary {
                    op: BinOp::Comma,
                    lhs: Box::new(lhs),
                    rhs: Box::new(rhs),
                },
                span: sp,
            };
        }
        Ok(lhs)
    }

    fn parse_expr_no_comma(&mut self) -> Result<Expr, ()> {
        self.enter_depth()?;
        let res = self.parse_assignment();
        self.leave_depth();
        res
    }

    fn parse_template_arg_expr(&mut self) -> Result<Expr, ()> {
        // Inside `<...>`, stop before unparenthesized `>` / `>>` / `,`!
        self.enter_depth()?;
        let res = self.parse_shift_for_template_arg();
        self.leave_depth();
        res
    }

    fn parse_shift_for_template_arg(&mut self) -> Result<Expr, ()> {
        let mut lhs = self.parse_add()?;
        while self.consume_sym("<<") {
            let rhs = self.parse_add()?;
            let sp = lhs.span.start..rhs.span.end;
            lhs = Expr {
                kind: ExprKind::Binary {
                    op: BinOp::Shl,
                    lhs: Box::new(lhs),
                    rhs: Box::new(rhs),
                },
                span: sp,
            };
        }
        Ok(lhs)
    }

    fn parse_assignment(&mut self) -> Result<Expr, ()> {
        if self.consume_kw("throw") {
            let start = self.prev_span().start;
            let expr = if self.peek_sym(";") || self.peek_sym(")") || self.peek_sym(",") {
                None
            } else {
                Some(Box::new(self.parse_assignment()?))
            };
            let end = self.prev_span().end;
            return Ok(Expr {
                kind: ExprKind::ThrowExpr(expr),
                span: start..end,
            });
        }
        let lhs = self.parse_ternary()?;
        let op = if self.consume_sym("=") {
            Some(AssignOp::Assign)
        } else if self.consume_sym("+=") {
            Some(AssignOp::AddAssign)
        } else if self.consume_sym("-=") {
            Some(AssignOp::SubAssign)
        } else if self.consume_sym("*=") {
            Some(AssignOp::MulAssign)
        } else if self.consume_sym("/=") {
            Some(AssignOp::DivAssign)
        } else if self.consume_sym("%=") {
            Some(AssignOp::ModAssign)
        } else if self.consume_sym("&=") {
            Some(AssignOp::BitAndAssign)
        } else if self.consume_sym("|=") {
            Some(AssignOp::BitOrAssign)
        } else if self.consume_sym("^=") {
            Some(AssignOp::BitXorAssign)
        } else if self.consume_sym("<<=") {
            Some(AssignOp::ShlAssign)
        } else if self.consume_sym(">>=") {
            Some(AssignOp::ShrAssign)
        } else {
            None
        };
        if let Some(op) = op {
            let rhs = self.parse_assignment()?;
            let sp = lhs.span.start..rhs.span.end;
            return Ok(Expr {
                kind: ExprKind::Assign {
                    op,
                    lhs: Box::new(lhs),
                    rhs: Box::new(rhs),
                },
                span: sp,
            });
        }
        Ok(lhs)
    }

    fn parse_ternary(&mut self) -> Result<Expr, ()> {
        let cond = self.parse_log_or()?;
        if self.consume_sym("?") {
            let then_expr = self.parse_expr()?;
            self.expect_sym(":")?;
            let else_expr = self.parse_assignment()?;
            let sp = cond.span.start..else_expr.span.end;
            return Ok(Expr {
                kind: ExprKind::Ternary {
                    cond: Box::new(cond),
                    then_expr: Box::new(then_expr),
                    else_expr: Box::new(else_expr),
                },
                span: sp,
            });
        }
        Ok(cond)
    }

    fn parse_log_or(&mut self) -> Result<Expr, ()> {
        let mut lhs = self.parse_log_and()?;
        while self.consume_sym("||") {
            let rhs = self.parse_log_and()?;
            let sp = lhs.span.start..rhs.span.end;
            lhs = Expr {
                kind: ExprKind::Binary {
                    op: BinOp::LogOr,
                    lhs: Box::new(lhs),
                    rhs: Box::new(rhs),
                },
                span: sp,
            };
        }
        Ok(lhs)
    }

    fn parse_log_and(&mut self) -> Result<Expr, ()> {
        let mut lhs = self.parse_bit_or()?;
        while self.consume_sym("&&") {
            let rhs = self.parse_bit_or()?;
            let sp = lhs.span.start..rhs.span.end;
            lhs = Expr {
                kind: ExprKind::Binary {
                    op: BinOp::LogAnd,
                    lhs: Box::new(lhs),
                    rhs: Box::new(rhs),
                },
                span: sp,
            };
        }
        Ok(lhs)
    }

    fn parse_bit_or(&mut self) -> Result<Expr, ()> {
        let mut lhs = self.parse_bit_xor()?;
        while self.consume_sym("|") {
            let rhs = self.parse_bit_xor()?;
            let sp = lhs.span.start..rhs.span.end;
            lhs = Expr {
                kind: ExprKind::Binary {
                    op: BinOp::BitOr,
                    lhs: Box::new(lhs),
                    rhs: Box::new(rhs),
                },
                span: sp,
            };
        }
        Ok(lhs)
    }

    fn parse_bit_xor(&mut self) -> Result<Expr, ()> {
        let mut lhs = self.parse_bit_and()?;
        while self.consume_sym("^") {
            let rhs = self.parse_bit_and()?;
            let sp = lhs.span.start..rhs.span.end;
            lhs = Expr {
                kind: ExprKind::Binary {
                    op: BinOp::BitXor,
                    lhs: Box::new(lhs),
                    rhs: Box::new(rhs),
                },
                span: sp,
            };
        }
        Ok(lhs)
    }

    fn parse_bit_and(&mut self) -> Result<Expr, ()> {
        let mut lhs = self.parse_equality()?;
        while self.consume_sym("&") {
            let rhs = self.parse_equality()?;
            let sp = lhs.span.start..rhs.span.end;
            lhs = Expr {
                kind: ExprKind::Binary {
                    op: BinOp::BitAnd,
                    lhs: Box::new(lhs),
                    rhs: Box::new(rhs),
                },
                span: sp,
            };
        }
        Ok(lhs)
    }

    fn parse_equality(&mut self) -> Result<Expr, ()> {
        let mut lhs = self.parse_relational()?;
        loop {
            let op = if self.consume_sym("==") {
                BinOp::Eq
            } else if self.consume_sym("!=") {
                BinOp::Ne
            } else {
                break;
            };
            let rhs = self.parse_relational()?;
            let sp = lhs.span.start..rhs.span.end;
            lhs = Expr {
                kind: ExprKind::Binary {
                    op,
                    lhs: Box::new(lhs),
                    rhs: Box::new(rhs),
                },
                span: sp,
            };
        }
        Ok(lhs)
    }

    fn parse_relational(&mut self) -> Result<Expr, ()> {
        let mut lhs = self.parse_shift()?;
        loop {
            let op = if self.consume_sym("<=") {
                BinOp::Le
            } else if self.consume_sym(">=") {
                BinOp::Ge
            } else if self.consume_sym("<") {
                BinOp::Lt
            } else if self.consume_sym(">") {
                BinOp::Gt
            } else {
                break;
            };
            let rhs = self.parse_shift()?;
            let sp = lhs.span.start..rhs.span.end;
            lhs = Expr {
                kind: ExprKind::Binary {
                    op,
                    lhs: Box::new(lhs),
                    rhs: Box::new(rhs),
                },
                span: sp,
            };
        }
        Ok(lhs)
    }

    fn parse_shift(&mut self) -> Result<Expr, ()> {
        let mut lhs = self.parse_add()?;
        loop {
            let op = if self.consume_sym("<<") {
                BinOp::Shl
            } else if self.consume_sym(">>") {
                BinOp::Shr
            } else {
                break;
            };
            let rhs = self.parse_add()?;
            let sp = lhs.span.start..rhs.span.end;
            lhs = Expr {
                kind: ExprKind::Binary {
                    op,
                    lhs: Box::new(lhs),
                    rhs: Box::new(rhs),
                },
                span: sp,
            };
        }
        Ok(lhs)
    }

    fn parse_add(&mut self) -> Result<Expr, ()> {
        let mut lhs = self.parse_mul()?;
        loop {
            let op = if self.consume_sym("+") {
                BinOp::Add
            } else if self.consume_sym("-") {
                BinOp::Sub
            } else {
                break;
            };
            let rhs = self.parse_mul()?;
            let sp = lhs.span.start..rhs.span.end;
            lhs = Expr {
                kind: ExprKind::Binary {
                    op,
                    lhs: Box::new(lhs),
                    rhs: Box::new(rhs),
                },
                span: sp,
            };
        }
        Ok(lhs)
    }

    fn parse_mul(&mut self) -> Result<Expr, ()> {
        let mut lhs = self.parse_unary()?;
        loop {
            let op = if self.consume_sym("*") {
                BinOp::Mul
            } else if self.consume_sym("/") {
                BinOp::Div
            } else if self.consume_sym("%") {
                BinOp::Mod
            } else {
                break;
            };
            let rhs = self.parse_unary()?;
            let sp = lhs.span.start..rhs.span.end;
            lhs = Expr {
                kind: ExprKind::Binary {
                    op,
                    lhs: Box::new(lhs),
                    rhs: Box::new(rhs),
                },
                span: sp,
            };
        }
        Ok(lhs)
    }

    fn parse_unary(&mut self) -> Result<Expr, ()> {
        let start = self.cur_span().start;

        if self.consume_sym("++") {
            let e = self.parse_unary()?;
            let sp = start..e.span.end;
            return Ok(Expr {
                kind: ExprKind::Unary {
                    op: UnaryOp::PreInc,
                    expr: Box::new(e),
                },
                span: sp,
            });
        }
        if self.consume_sym("--") {
            let e = self.parse_unary()?;
            let sp = start..e.span.end;
            return Ok(Expr {
                kind: ExprKind::Unary {
                    op: UnaryOp::PreDec,
                    expr: Box::new(e),
                },
                span: sp,
            });
        }
        if self.consume_sym("-") {
            let e = self.parse_unary()?;
            let sp = start..e.span.end;
            return Ok(Expr {
                kind: ExprKind::Unary {
                    op: UnaryOp::Neg,
                    expr: Box::new(e),
                },
                span: sp,
            });
        }
        if self.consume_sym("+") {
            let e = self.parse_unary()?;
            let sp = start..e.span.end;
            return Ok(Expr {
                kind: ExprKind::Unary {
                    op: UnaryOp::Pos,
                    expr: Box::new(e),
                },
                span: sp,
            });
        }
        if self.consume_sym("!") {
            let e = self.parse_unary()?;
            let sp = start..e.span.end;
            return Ok(Expr {
                kind: ExprKind::Unary {
                    op: UnaryOp::LogNot,
                    expr: Box::new(e),
                },
                span: sp,
            });
        }
        if self.consume_sym("~") {
            let e = self.parse_unary()?;
            let sp = start..e.span.end;
            return Ok(Expr {
                kind: ExprKind::Unary {
                    op: UnaryOp::BitNot,
                    expr: Box::new(e),
                },
                span: sp,
            });
        }
        if self.consume_sym("*") {
            let e = self.parse_unary()?;
            let sp = start..e.span.end;
            return Ok(Expr {
                kind: ExprKind::Unary {
                    op: UnaryOp::Deref,
                    expr: Box::new(e),
                },
                span: sp,
            });
        }
        if self.consume_sym("&") {
            let e = self.parse_unary()?;
            let sp = start..e.span.end;
            return Ok(Expr {
                kind: ExprKind::Unary {
                    op: UnaryOp::AddrOf,
                    expr: Box::new(e),
                },
                span: sp,
            });
        }
        if self.consume_kw("sizeof") {
            if self.consume_sym("(") {
                let save = self.pos;
                let save_bag = self.bag.len();
                if self.starts_like_type_for_template_arg() {
                    if let Ok(ty) = self.parse_type_expr() {
                        if self.bag.len() == save_bag && self.consume_sym(")") {
                            return Ok(Expr {
                                kind: ExprKind::SizeofType(ty),
                                span: start..self.prev_span().end,
                            });
                        }
                    }
                }
                self.pos = save;
                let e = self.parse_expr()?;
                let end = self.expect_sym(")")?.end;
                return Ok(Expr {
                    kind: ExprKind::SizeofExpr(Box::new(e)),
                    span: start..end,
                });
            }
            let e = self.parse_unary()?;
            let sp = start..e.span.end;
            return Ok(Expr {
                kind: ExprKind::SizeofExpr(Box::new(e)),
                span: sp,
            });
        }
        if self.consume_kw("new") {
            let ty = self.parse_type_expr()?;
            if self.consume_sym("[") {
                let len = self.parse_expr()?;
                let end = self.expect_sym("]")?.end;
                return Ok(Expr {
                    kind: ExprKind::New {
                        ty,
                        args: Vec::new(),
                        is_array: true,
                        array_len: Some(Box::new(len)),
                    },
                    span: start..end,
                });
            }
            let args = if self.consume_sym("(") {
                let a = self.parse_arg_list(")")?;
                self.expect_sym(")")?;
                a
            } else if self.consume_sym("{") {
                let a = self.parse_arg_list("}")?;
                self.expect_sym("}")?;
                a
            } else {
                Vec::new()
            };
            let end = self.prev_span().end;
            return Ok(Expr {
                kind: ExprKind::New {
                    ty,
                    args,
                    is_array: false,
                    array_len: None,
                },
                span: start..end,
            });
        }
        if self.consume_kw("delete") {
            let is_array = if self.consume_sym("[") {
                self.expect_sym("]")?;
                true
            } else {
                false
            };
            let e = self.parse_unary()?;
            let sp = start..e.span.end;
            return Ok(Expr {
                kind: ExprKind::Delete {
                    expr: Box::new(e),
                    is_array,
                },
                span: sp,
            });
        }

        // C-style cast `(Type)expr`
        if self.peek_sym("(") {
            let save = self.pos;
            let save_bag = self.bag.len();
            self.pos += 1;
            if self.starts_like_c_cast_type() {
                if let Ok(target) = self.parse_type_expr() {
                    if self.bag.len() == save_bag && self.consume_sym(")") {
                        // Must be followed by something that can start a unary operand!
                        if self.can_start_unary_after_cast() {
                            let e = self.parse_unary()?;
                            let sp = start..e.span.end;
                            return Ok(Expr {
                                kind: ExprKind::Cast {
                                    kind: CastKind::CStyle,
                                    target,
                                    expr: Box::new(e),
                                },
                                span: sp,
                            });
                        }
                    }
                }
            }
            self.pos = save;
        }

        self.parse_postfix()
    }

    fn starts_like_c_cast_type(&self) -> bool {
        let Some(tok) = self.peek() else {
            return false;
        };
        match &tok.kind {
            TokenKind::Kw(
                "void" | "bool" | "char" | "char8_t" | "char16_t" | "char32_t" | "short" | "int"
                | "long" | "signed" | "unsigned" | "float" | "double" | "const" | "volatile"
                | "struct" | "class" | "enum",
            ) => true,
            TokenKind::Ident(id) => self.known_types.contains(id),
            _ => false,
        }
    }

    fn can_start_unary_after_cast(&self) -> bool {
        let Some(tok) = self.peek() else {
            return false;
        };
        matches!(
            tok.kind,
            TokenKind::Ident(_)
                | TokenKind::IntLit { .. }
                | TokenKind::FloatLit { .. }
                | TokenKind::CharLit(_)
                | TokenKind::StrLit(_)
                | TokenKind::Kw(
                    "true"
                        | "false"
                        | "nullptr"
                        | "this"
                        | "sizeof"
                        | "static_cast"
                        | "const_cast"
                        | "dynamic_cast"
                        | "reinterpret_cast"
                )
                | TokenKind::Sym("(" | "!" | "~" | "*" | "&" | "++" | "--" | "::")
        )
    }

    fn parse_postfix(&mut self) -> Result<Expr, ()> {
        let mut expr = self.parse_primary()?;
        loop {
            if self.consume_sym("(") {
                let args = self.parse_arg_list(")")?;
                let end = self.expect_sym(")")?.end;
                let sp = expr.span.start..end;
                expr = Expr {
                    kind: ExprKind::Call {
                        callee: Box::new(expr),
                        args,
                    },
                    span: sp,
                };
            } else if self.consume_sym("[") {
                let idx = self.parse_expr()?;
                let end = self.expect_sym("]")?.end;
                let sp = expr.span.start..end;
                expr = Expr {
                    kind: ExprKind::Index {
                        base: Box::new(expr),
                        index: Box::new(idx),
                    },
                    span: sp,
                };
            } else if self.consume_sym(".") || self.peek_sym("->") {
                let is_arrow = self.consume_sym("->");
                let _ = self.consume_kw("template");
                let (name, mspan) = self.expect_ident()?;
                let template_args = self.try_parse_expr_template_args();
                let sp = expr.span.start..self.prev_span().end;
                expr = Expr {
                    kind: ExprKind::Member {
                        base: Box::new(expr),
                        is_arrow,
                        name,
                        template_args,
                        member_span: mspan,
                    },
                    span: sp,
                };
            } else if self.consume_sym("++") {
                let sp = expr.span.start..self.prev_span().end;
                expr = Expr {
                    kind: ExprKind::PostIncDec {
                        is_inc: true,
                        expr: Box::new(expr),
                    },
                    span: sp,
                };
            } else if self.consume_sym("--") {
                let sp = expr.span.start..self.prev_span().end;
                expr = Expr {
                    kind: ExprKind::PostIncDec {
                        is_inc: false,
                        expr: Box::new(expr),
                    },
                    span: sp,
                };
            } else {
                break;
            }
        }
        Ok(expr)
    }

    fn parse_primary(&mut self) -> Result<Expr, ()> {
        let start = self.cur_span().start;

        // Named C++ casts: static_cast<T>(e), const_cast<T>(e), dynamic_cast<T>(e), reinterpret_cast<T>(e)
        let named_cast = if self.consume_kw("static_cast") {
            Some(CastKind::Static)
        } else if self.consume_kw("const_cast") {
            Some(CastKind::Const)
        } else if self.consume_kw("dynamic_cast") {
            Some(CastKind::Dynamic)
        } else if self.consume_kw("reinterpret_cast") {
            Some(CastKind::Reinterpret)
        } else {
            None
        };
        if let Some(kind) = named_cast {
            self.expect_sym("<")?;
            let target = self.parse_type_expr()?;
            if !self.consume_template_gt() {
                self.err_here("expected `>` in C++ cast");
                return Err(());
            }
            self.expect_sym("(")?;
            let inner = self.parse_expr()?;
            let end = self.expect_sym(")")?.end;
            return Ok(Expr {
                kind: ExprKind::Cast {
                    kind,
                    target,
                    expr: Box::new(inner),
                },
                span: start..end,
            });
        }

        // Functional primitive cast: `int(x)`, `double(x)`, `unsigned int(x)`
        if self.peek_kw("bool")
            || self.peek_kw("char")
            || self.peek_kw("short")
            || self.peek_kw("int")
            || self.peek_kw("long")
            || self.peek_kw("unsigned")
            || self.peek_kw("signed")
            || self.peek_kw("float")
            || self.peek_kw("double")
        {
            let ty = self.parse_type_expr_base()?;
            if self.consume_sym("(") {
                let args = self.parse_arg_list(")")?;
                let end = self.expect_sym(")")?.end;
                if args.len() == 1 {
                    return Ok(Expr {
                        kind: ExprKind::Cast {
                            kind: CastKind::Functional,
                            target: ty,
                            expr: Box::new(args.into_iter().next().unwrap()),
                        },
                        span: start..end,
                    });
                }
                return Ok(Expr {
                    kind: ExprKind::Construct {
                        ty,
                        args,
                        is_brace: false,
                    },
                    span: start..end,
                });
            }
            if self.consume_sym("{") {
                let args = self.parse_arg_list("}")?;
                let end = self.expect_sym("}")?.end;
                return Ok(Expr {
                    kind: ExprKind::Construct {
                        ty,
                        args,
                        is_brace: true,
                    },
                    span: start..end,
                });
            }
            self.err_here("expected `(` or `{` after primitive type in expression");
            return Err(());
        }

        // Lambda `[captures](params) -> ret { body }`
        if self.peek_sym("[") {
            return self.parse_lambda(start);
        }

        // Braced initializer list `{1, 2, 3}`
        if self.consume_sym("{") {
            let items = self.parse_arg_list("}")?;
            let end = self.expect_sym("}")?.end;
            return Ok(Expr {
                kind: ExprKind::InitList(items),
                span: start..end,
            });
        }

        // Parenthesized expression `(expr)`
        if self.consume_sym("(") {
            let e = self.parse_expr()?;
            let _ = self.expect_sym(")")?;
            return Ok(e);
        }

        // Literals
        if self.consume_kw("true") {
            return Ok(Expr {
                kind: ExprKind::BoolLit(true),
                span: self.prev_span(),
            });
        }
        if self.consume_kw("false") {
            return Ok(Expr {
                kind: ExprKind::BoolLit(false),
                span: self.prev_span(),
            });
        }
        if self.consume_kw("nullptr") {
            return Ok(Expr {
                kind: ExprKind::Nullptr,
                span: self.prev_span(),
            });
        }
        if self.consume_kw("this") {
            return Ok(Expr {
                kind: ExprKind::This,
                span: self.prev_span(),
            });
        }

        if let Some(tok) = self.peek().cloned() {
            match tok.kind {
                TokenKind::IntLit { value, suffix } => {
                    self.pos += 1;
                    return Ok(Expr {
                        kind: ExprKind::IntLit { value, suffix },
                        span: tok.span,
                    });
                }
                TokenKind::FloatLit { value, is_f32 } => {
                    self.pos += 1;
                    return Ok(Expr {
                        kind: ExprKind::FloatLit { value, is_f32 },
                        span: tok.span,
                    });
                }
                TokenKind::CharLit(c) => {
                    self.pos += 1;
                    return Ok(Expr {
                        kind: ExprKind::CharLit(c),
                        span: tok.span,
                    });
                }
                TokenKind::StrLit(mut bytes) => {
                    self.pos += 1;
                    let mut end = tok.span.end;
                    // Adjacent string literal concatenation
                    while let Some(Token {
                        kind: TokenKind::StrLit(more),
                        span: msp,
                    }) = self.peek().cloned()
                    {
                        self.pos += 1;
                        bytes.extend_from_slice(&more);
                        end = msp.end;
                    }
                    return Ok(Expr {
                        kind: ExprKind::StrLit(bytes),
                        span: tok.span.start..end,
                    });
                }
                TokenKind::Ident(_) | TokenKind::Sym("::") => {
                    let qn = self.parse_expr_qualified_name()?;
                    // Brace construction: `Type{a, b}` or `std::vector<int>{1, 2}`
                    if self.peek_sym("{") && self.looks_like_type_brace_init(&qn) {
                        self.pos += 1;
                        let args = self.parse_arg_list("}")?;
                        let end = self.expect_sym("}")?.end;
                        let ty = TypeExpr {
                            kind: TypeExprKind::Named(qn),
                            is_const: false,
                            is_volatile: false,
                            span: start..end,
                        };
                        return Ok(Expr {
                            kind: ExprKind::Construct {
                                ty,
                                args,
                                is_brace: true,
                            },
                            span: start..end,
                        });
                    }
                    let sp = qn.span.clone();
                    return Ok(Expr {
                        kind: ExprKind::Ident(qn),
                        span: sp,
                    });
                }
                _ => {}
            }
        }

        self.err_here("expected expression");
        Err(())
    }

    fn looks_like_type_brace_init(&self, qn: &QualifiedName) -> bool {
        if qn.segments.iter().any(|s| !s.template_args.is_empty()) {
            return true;
        }
        let last = qn.last_name();
        self.known_types.contains(last) || qn.segments.len() > 1
    }

    fn parse_expr_qualified_name(&mut self) -> Result<QualifiedName, ()> {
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

    fn try_parse_expr_template_args(&mut self) -> Vec<TemplateArg> {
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
        let ok = outcome.is_ok()
            && self.bag.len() == save_bag_len
            && (self.peek_sym("(") || self.peek_sym("::") || self.peek_sym("{"));
        let args = if ok {
            outcome.unwrap_or_default()
        } else {
            Vec::new()
        };
        // Always restore the real bag (dropping probe diagnostics).
        std::mem::swap(&mut probe_bag, self.bag);
        if ok && !args.is_empty() {
            return args;
        }
        self.pos = save_pos;
        if self.tokens.len() == save_tokens_len {
            self.tokens = save_tok;
        }
        Vec::new()
    }

    fn parse_lambda(&mut self, start: usize) -> Result<Expr, ()> {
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

    fn skip_balanced_parens_or_until_semi(&mut self) {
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

    fn skip_balanced_braces(&mut self) {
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

fn strip_declarator_ptr_ref(ty: &TypeExpr) -> TypeExpr {
    match &ty.kind {
        TypeExprKind::Pointer { pointee }
        | TypeExprKind::LValueRef(pointee)
        | TypeExprKind::RValueRef(pointee)
        | TypeExprKind::Array { elem: pointee, .. } => strip_declarator_ptr_ref(pointee),
        _ => ty.clone(),
    }
}
