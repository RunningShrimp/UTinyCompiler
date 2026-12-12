use super::*;

/// Binary operator ladder accepted inside unparenthesized template arguments
/// (`parse_template_arg_expr`). Levels are ordered tightest-binding first;
/// each level's operands are parsed one level tighter. `<` relational and
/// `>>`/`>` shift/close tokens are deliberately absent: C++ reserves them for
/// the template bracket, so e.g. `conditional_t<sizeof(Char) == 1, A, B>` is
/// spelled with the remaining unambiguous operators only.
const TEMPLATE_ARG_BIN_LEVELS: [&[(&str, BinOp)]; 7] = [
    &[("<<", BinOp::Shl)],
    &[
        ("==", BinOp::Eq),
        ("!=", BinOp::Ne),
        ("<=", BinOp::Le),
        (">=", BinOp::Ge),
    ],
    &[("&", BinOp::BitAnd)],
    &[("^", BinOp::BitXor)],
    &[("|", BinOp::BitOr)],
    &[("&&", BinOp::LogAnd)],
    &[("||", BinOp::LogOr)],
];

impl<'a> Parser<'a> {
    pub(super) fn parse_template_arg_expr(&mut self) -> Result<Expr, ()> {
        // Inside `<...>`, stop before unparenthesized `>` / `>>` / `,`!
        self.enter_depth()?;
        let top = TEMPLATE_ARG_BIN_LEVELS.len() - 1;
        let res = self.template_arg_expr_with_ternary(top);
        self.leave_depth();
        res
    }

    // Lowest-precedence ternary `cond ? a : b` (right-associative), sitting
    // above the binary ladder: `TYPE == type::int_type ? TYPE : type::custom_type`.
    fn template_arg_expr_with_ternary(&mut self, top: usize) -> Result<Expr, ()> {
        let cond = self.template_arg_bin_level(top)?;
        if !self.consume_sym("?") {
            return Ok(cond);
        }
        let then_expr = self.template_arg_expr_with_ternary(top)?;
        self.expect_sym(":")?;
        let else_expr = self.template_arg_expr_with_ternary(top)?;
        let sp = cond.span.start..else_expr.span.end;
        Ok(Expr {
            kind: ExprKind::Ternary {
                cond: Box::new(cond),
                then_expr: Box::new(then_expr),
                else_expr: Box::new(else_expr),
            },
            span: sp,
        })
    }

    fn template_arg_bin_level(&mut self, level: usize) -> Result<Expr, ()> {
        let mut lhs = if level == 0 {
            self.parse_add()?
        } else {
            self.template_arg_bin_level(level - 1)?
        };
        while let Some(&(sym, op)) = TEMPLATE_ARG_BIN_LEVELS[level]
            .iter()
            .find(|&&(s, _)| self.peek_sym(s))
        {
            if !self.consume_sym(sym) {
                break;
            }
            let rhs = if level == 0 {
                self.parse_add()?
            } else {
                self.template_arg_bin_level(level - 1)?
            };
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
}
