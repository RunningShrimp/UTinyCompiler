use super::*;

mod access;
mod aggregate;
mod index;
mod literal;
mod member;
mod member_flex;
mod sequence;
mod type_op;

impl<'a> BodyLowerer<'a, '_, '_> {
    pub(super) fn lower_expr(&mut self, expr: &Expr) -> C11Result<C11Type> {
        match expr {
            Expr::IntLit(..)
            | Expr::FloatLit(..)
            | Expr::StringLit(..)
            | Expr::WideStringLit(..)
            | Expr::BoolLit(..)
            | Expr::Nullptr(..)
            | Expr::Null(..) => self.lower_literal_expr(expr),
            Expr::CompoundLiteral(..) => self.lower_aggregate_expr(expr),
            Expr::Generic { .. }
            | Expr::SizeofType(..)
            | Expr::SizeofValue(..)
            | Expr::AlignofType(..)
            | Expr::AlignofValue(..)
            | Expr::Cast(..) => self.lower_type_op_expr(expr),
            Expr::Var(..) | Expr::AddrOf(..) | Expr::Deref(..) => self.lower_access_expr(expr),
            Expr::Arrow(..) | Expr::Field(..) => self.lower_member_expr(expr),
            Expr::Index(..) => self.lower_index_expr(expr),
            Expr::StatementExpression { body, span } => self.lower_stmt_expr(body, span),
            Expr::VaArg(ap, ty, span) => self.lower_va_arg_expr(ap, ty, span),
            _ => self.lower_sequence_expr(expr),
        }
    }
}
