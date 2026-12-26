//! Generic Pratt precedence-climbing expression engine with depth guard.

use crate::depth::DepthGuard;

/// Associativity of a binary infix operator.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Assoc {
    Left,
    Right,
}

/// Precedence table descriptor for one infix operator.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InfixOp<Op> {
    pub op: Op,
    pub prec: u8,
    pub assoc: Assoc,
}

/// Language-specific hooks driving [`parse_expr_bp`].
pub trait PrattDriver {
    type Expr;
    type Op;
    type Error;

    fn parse_prefix(&mut self) -> Result<Self::Expr, Self::Error>;
    fn peek_infix(&self) -> Option<InfixOp<Self::Op>>;
    fn consume_infix(&mut self, op: &Self::Op);
    fn combine_infix(
        &mut self,
        op: Self::Op,
        lhs: Self::Expr,
        rhs: Self::Expr,
    ) -> Result<Self::Expr, Self::Error>;
    fn depth_guard(&mut self) -> &mut DepthGuard;
    fn depth_exceeded(&mut self) -> Self::Error;
}

/// Parses an expression with minimum binding power `min_bp`.
///
/// Enforces [`DepthGuard`] on entry/exit so pathological operator chains fail
/// cleanly instead of overflowing the call stack.
pub fn parse_expr_bp<D: PrattDriver>(driver: &mut D, min_bp: u8) -> Result<D::Expr, D::Error> {
    parse_expr_bp_u16(driver, u16::from(min_bp))
}

fn parse_expr_bp_u16<D: PrattDriver>(driver: &mut D, min_bp: u16) -> Result<D::Expr, D::Error> {
    if !driver.depth_guard().enter() {
        return Err(driver.depth_exceeded());
    }
    let result = (|| {
        let mut lhs = driver.parse_prefix()?;
        while let Some(info) = driver.peek_infix() {
            let l_bp = u16::from(info.prec) * 2;
            if l_bp < min_bp {
                break;
            }
            let r_bp = match info.assoc {
                Assoc::Left => l_bp + 1,
                Assoc::Right => l_bp,
            };
            driver.consume_infix(&info.op);
            let rhs = parse_expr_bp_u16(driver, r_bp)?;
            lhs = driver.combine_infix(info.op, lhs, rhs)?;
        }
        Ok(lhs)
    })();
    driver.depth_guard().leave();
    result
}
