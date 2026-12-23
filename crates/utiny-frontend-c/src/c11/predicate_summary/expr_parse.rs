//! Pure-expression parser for simple unary pointer predicates.

use super::super::*;
use super::type_parse::{self, Scalar};
use super::{CmpOp, PredAtom, PredFormula};

#[derive(Clone, Debug)]
enum Val {
    Param(Scalar),
    Const { value: i128, scalar: Scalar },
    Bool(PredFormula),
}

pub(super) fn parse_predicate_expr(
    tokens: &[Token],
    param: &str,
    env: &C11TypeEnv,
) -> Option<PredFormula> {
    let mut parser = Parser {
        tokens,
        pos: 0,
        param,
        env,
    };
    let value = parser.parse_or()?;
    if parser.pos != tokens.len() {
        return None;
    }
    to_formula(value)
}

struct Parser<'a> {
    tokens: &'a [Token],
    pos: usize,
    param: &'a str,
    env: &'a C11TypeEnv,
}

impl<'a> Parser<'a> {
    fn peek(&self) -> Option<&'a Token> {
        self.tokens.get(self.pos)
    }

    fn consume_sym(&mut self, want: &str) -> bool {
        if is_sym(self.peek(), want) {
            self.pos += 1;
            true
        } else {
            false
        }
    }

    fn expect_sym(&mut self, want: &str) -> Option<()> {
        self.consume_sym(want).then_some(())
    }

    fn parse_or(&mut self) -> Option<Val> {
        let mut left = self.parse_and()?;
        while self.consume_sym("||") {
            let right = self.parse_and()?;
            let lf = to_formula(left)?;
            let rf = to_formula(right)?;
            left = Val::Bool(PredFormula::or(lf, rf));
        }
        Some(left)
    }

    fn parse_and(&mut self) -> Option<Val> {
        let mut left = self.parse_equality()?;
        while self.consume_sym("&&") {
            let right = self.parse_equality()?;
            let lf = to_formula(left)?;
            let rf = to_formula(right)?;
            left = Val::Bool(PredFormula::and(lf, rf));
        }
        Some(left)
    }

    fn parse_equality(&mut self) -> Option<Val> {
        let mut left = self.parse_relational()?;
        loop {
            let op = if self.consume_sym("==") {
                CmpOp::Eq
            } else if self.consume_sym("!=") {
                CmpOp::Ne
            } else {
                break;
            };
            let right = self.parse_relational()?;
            left = Val::Bool(make_comparison(left, op, right)?);
        }
        Some(left)
    }

    fn parse_relational(&mut self) -> Option<Val> {
        let mut left = self.parse_unary()?;
        loop {
            let op = if self.consume_sym("<=") {
                CmpOp::Le
            } else if self.consume_sym(">=") {
                CmpOp::Ge
            } else if self.consume_sym("<") {
                CmpOp::Lt
            } else if self.consume_sym(">") {
                CmpOp::Gt
            } else {
                break;
            };
            let right = self.parse_unary()?;
            left = Val::Bool(make_comparison(left, op, right)?);
        }
        Some(left)
    }

    fn parse_unary(&mut self) -> Option<Val> {
        if self.consume_sym("!") {
            let inner = self.parse_unary()?;
            return Some(Val::Bool(PredFormula::not(to_formula(inner)?)));
        }
        if self.consume_sym("+") {
            let inner = self.parse_unary()?;
            return match inner {
                Val::Const { value, scalar } => Some(Val::Const { value, scalar }),
                _ => None,
            };
        }
        if self.consume_sym("-") {
            let inner = self.parse_unary()?;
            return match inner {
                Val::Const { value, scalar } => Some(Val::Const {
                    value: scalar.normalize_const(-value)?,
                    scalar,
                }),
                _ => None,
            };
        }
        if is_sym(self.peek(), "(")
            && let Some((scalar, after)) =
                type_parse::parse_cast_at(self.tokens, self.pos, self.param, self.env)
            && can_start_unary(self.tokens.get(after))
        {
            self.pos = after;
            let inner = self.parse_unary()?;
            return apply_cast(scalar, inner);
        }
        self.parse_primary()
    }

    fn parse_primary(&mut self) -> Option<Val> {
        if self.consume_sym("(") {
            let inner = self.parse_or()?;
            self.expect_sym(")")?;
            return Some(inner);
        }
        let tok = self.peek()?;
        match &tok.kind {
            TokenKind::Ident(name) if name == "__builtin_expect" => {
                self.pos += 1;
                self.expect_sym("(")?;
                let first = expect_long(self.parse_or()?)?;
                self.expect_sym(",")?;
                let second = self.parse_or()?;
                self.expect_sym(")")?;
                if !matches!(second, Val::Const { .. }) {
                    return None;
                }
                Some(first)
            }
            TokenKind::Ident(name) if name == self.param => {
                self.pos += 1;
                Some(Val::Param(Scalar::pointer()))
            }
            TokenKind::IntLit(text) => {
                let (ty, bits) = parse_c11_int_literal(text, "", tok.span.clone()).ok()?;
                let scalar = type_parse::scalar_from_c11_type(&ty, self.env)?;
                let value = scalar.normalize_const(bits as i128)?;
                self.pos += 1;
                Some(Val::Const { value, scalar })
            }
            _ => None,
        }
    }
}

/// `__builtin_expect(long exp, long c)` converts `exp` to target `long`
/// (LP64 signed 64-bit, bit-preserving for pointer/unsigned operands).
/// Boolean-valued `exp` keeps its 0/1 truth; comparisons and casts reject it
/// instead of treating it as an integer value.
fn expect_long(value: Val) -> Option<Val> {
    let target = Scalar {
        bits: 64,
        unsigned: false,
        pointer: false,
        boolean: false,
    };
    match value {
        Val::Param(src) if src.bits == 64 => Some(Val::Param(target)),
        Val::Const { value, .. } => Some(Val::Const {
            value: target.normalize_const(value)?,
            scalar: target,
        }),
        Val::Bool(formula) => Some(Val::Bool(formula)),
        _ => None,
    }
}

fn apply_cast(target: Scalar, value: Val) -> Option<Val> {
    match value {
        Val::Const { value, .. } => Some(Val::Const {
            value: target.normalize_const(value)?,
            scalar: target,
        }),
        Val::Param(src) => {
            if target.boolean || src.bits != 64 || target.bits != 64 {
                return None;
            }
            Some(Val::Param(target))
        }
        Val::Bool(_) => None,
    }
}

fn to_formula(value: Val) -> Option<PredFormula> {
    match value {
        Val::Bool(f) => Some(f),
        Val::Const { value, .. } => Some(PredFormula::Const(value != 0)),
        Val::Param(s) if s.pointer => Some(PredFormula::not(PredFormula::Atom(PredAtom::Null))),
        Val::Param(s) => {
            if s.bits != 64 {
                return None;
            }
            Some(PredFormula::not(PredFormula::Atom(PredAtom::BitsCmp {
                op: CmpOp::Eq,
                value: 0,
            })))
        }
    }
}

fn make_comparison(left: Val, op: CmpOp, right: Val) -> Option<PredFormula> {
    let (p_scalar, value, rs, op) = match (left, right) {
        (Val::Param(p), Val::Const { value, scalar }) => (p, value, scalar, op),
        (Val::Const { value, scalar }, Val::Param(p)) => (p, value, scalar, op.flip()),
        _ => return None,
    };
    if p_scalar.pointer || rs.pointer {
        if p_scalar.pointer && value == 0 && matches!(op, CmpOp::Eq | CmpOp::Ne) {
            let atom = PredFormula::Atom(PredAtom::Null);
            return Some(if op == CmpOp::Eq {
                atom
            } else {
                PredFormula::not(atom)
            });
        }
        return None;
    }
    if p_scalar.bits != 64 {
        return None;
    }
    let common_unsigned = if p_scalar.bits > rs.bits {
        p_scalar.unsigned
    } else if rs.bits > p_scalar.bits {
        rs.unsigned
    } else {
        p_scalar.unsigned || rs.unsigned
    };
    if !common_unsigned && !matches!(op, CmpOp::Eq | CmpOp::Ne) {
        return None;
    }
    let common = Scalar {
        bits: 64,
        unsigned: common_unsigned,
        pointer: false,
        boolean: false,
    };
    let normalized = common.normalize_const(value)?;
    let bits = (normalized as u128 & u64::MAX as u128) as u64;
    Some(PredFormula::Atom(PredAtom::BitsCmp { op, value: bits }))
}

fn can_start_unary(tok: Option<&Token>) -> bool {
    match tok.map(|t| &t.kind) {
        Some(TokenKind::Ident(_)) | Some(TokenKind::IntLit(_)) => true,
        Some(TokenKind::Symbol(s)) => matches!(s.as_str(), "(" | "!" | "+" | "-"),
        _ => false,
    }
}

fn is_sym(tok: Option<&Token>, want: &str) -> bool {
    matches!(tok.map(|t| &t.kind), Some(TokenKind::Symbol(s)) if s == want)
}
