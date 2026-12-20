//! Where an address points: the walk from a pointer expression to the
//! object it designates.

use super::path_fn::ObjectPath;
use super::*;

/// The pointee of a pointer type.
fn pointee(ty: &C11Type) -> Option<&C11Type> {
    match ty {
        C11Type::Pointer { target, .. } => Some(target),
        _ => None,
    }
}

impl<'a> BodyLowerer<'a, '_, '_> {
    /// The object pointer-valued `expr` designates (`&s.m`, `a + 3`,
    /// `(void *)&s.b`); `None` when nothing about it is statically known.
    pub(super) fn object_path(&mut self, expr: &Expr) -> Option<ObjectPath> {
        let path = self.pointer_path(expr)?;
        path.is_known().then_some(path)
    }

    /// Static type of a sub-expression; a file-scope object that is not
    /// bound as a local yet (inside a file-scope initializer) counts too.
    pub(super) fn operand_ty(&mut self, expr: &Expr) -> Option<C11Type> {
        self.expr_static_ty(expr).or_else(|| match expr {
            Expr::Var(name, _) => self.env.global_var_types.get(name).cloned(),
            _ => None,
        })
    }

    /// Size in bytes of a complete, non-variable-length type.
    fn static_bytes(&self, ty: &C11Type) -> Option<i128> {
        if matches!(
            ty,
            C11Type::Void
                | C11Type::Error
                | C11Type::Vla(_)
                | C11Type::IncompleteArray(_)
                | C11Type::FuncPtr { .. }
        ) {
            return None;
        }
        Some(i128::from(self.env.size_and_align(ty)?.0))
    }

    /// A pointer value: `&lvalue`, a pointer cast, pointer arithmetic with
    /// a constant offset, or an array designator (its first element).
    fn pointer_path(&mut self, expr: &Expr) -> Option<ObjectPath> {
        match expr {
            Expr::AddrOf(inner, _) => self.lvalue_path(inner),
            Expr::Cast(_, inner, _)
                if self.operand_ty(inner).is_some_and(|ty| {
                    matches!(ty, C11Type::Pointer { .. } | C11Type::Array(..))
                }) =>
            {
                self.pointer_path(inner)
            }
            Expr::Binary(BinOp::Add | BinOp::Sub, ..) => self.pointer_sum_path(expr),
            _ => {
                let ty = self.operand_ty(expr)?;
                if !matches!(ty, C11Type::Array(..)) {
                    return None;
                }
                let mut path = self.lvalue_path(expr)?;
                path.decay(self.static_bytes(&ty)?);
                Some(path)
            }
        }
    }

    /// `p + n`, `n + p` or `p - n` with an integer constant `n`.
    fn pointer_sum_path(&mut self, expr: &Expr) -> Option<ObjectPath> {
        let Expr::Binary(op, left, right, _) = expr else {
            return None;
        };
        let (pointer, count) = if self.is_pointer_value(left) {
            (left, right.const_int_value(self.env)?)
        } else if *op == BinOp::Add && self.is_pointer_value(right) {
            (right, left.const_int_value(self.env)?)
        } else {
            return None;
        };
        let mut path = self.pointer_path(pointer)?;
        let pointee_ty = match self.operand_ty(pointer)? {
            C11Type::Pointer { target, .. } => *target,
            C11Type::Array(elem, _) => *elem,
            _ => return None,
        };
        let bytes = self.static_bytes(&pointee_ty)?;
        path.move_by(if *op == BinOp::Sub { -count } else { count } * bytes);
        Some(path)
    }

    /// Whether the expression has pointer type, or array type (a pointer
    /// after the decay).
    fn is_pointer_value(&mut self, expr: &Expr) -> bool {
        self.operand_ty(expr)
            .is_some_and(|ty| matches!(ty, C11Type::Pointer { .. } | C11Type::Array(..)))
    }

    /// The object an lvalue designates and the member or array it lies in.
    fn lvalue_path(&mut self, expr: &Expr) -> Option<ObjectPath> {
        match expr {
            Expr::Var(name, _) => {
                let ty = self
                    .find_local(name)
                    .map(|local| local.ty)
                    .or_else(|| self.env.global_var_types.get(name).cloned())?;
                self.static_bytes(&ty)?;
                Some(ObjectPath::complete(ty))
            }
            Expr::CompoundLiteral(ty, _, _) => {
                self.static_bytes(ty)?;
                Some(ObjectPath::complete(ty.clone()))
            }
            Expr::StringLit(..) => {
                let ty = self.operand_ty(expr)?;
                self.static_bytes(&ty)?;
                Some(ObjectPath::complete(ty))
            }
            Expr::Field(base, name, _) => {
                let base_ty = self.operand_ty(base)?;
                let (offset, member) = self.env.offsetof_segment(&base_ty, name)?;
                let mut path = self.lvalue_path(base)?;
                path.member(i128::from(offset), self.static_bytes(&member)?);
                Some(path)
            }
            Expr::Arrow(pointer, name, _) => {
                let ptr_ty = self.operand_ty(pointer)?;
                let target = pointee(&ptr_ty)?.clone();
                let (offset, member) = self.env.offsetof_segment(&target, name)?;
                // Through a pointer to an unknown object (`p->b`) only the
                // member is known.
                let mut path = self
                    .pointer_path(pointer)
                    .unwrap_or_else(ObjectPath::unknown);
                path.member(i128::from(offset), self.static_bytes(&member)?);
                Some(path)
            }
            Expr::Deref(inner, _) => self.pointer_path(inner),
            Expr::Index(base, idx, _) => self.index_path(base, idx),
            _ => None,
        }
    }

    /// `base[idx]` with a constant `idx`. An array base is the array the
    /// subscript steps in; a pointer to an array (`(&a)[i]`) steps in whole
    /// arrays; any other pointer is moved to its element.
    fn index_path(&mut self, base: &Expr, idx: &Expr) -> Option<ObjectPath> {
        let idx = idx.const_int_value(self.env)?;
        let base_ty = self.operand_ty(base)?;
        match &base_ty {
            C11Type::Array(elem, len) => {
                let mut path = self.lvalue_path(base)?;
                path.subscript(self.static_bytes(elem)?, i128::from(*len), idx);
                Some(path)
            }
            C11Type::Pointer { target, .. } => {
                let mut path = self.pointer_path(base).unwrap_or_else(ObjectPath::unknown);
                if matches!(target.as_ref(), C11Type::Array(..)) {
                    path.subscript(self.static_bytes(target)?, 1, idx);
                } else {
                    path.move_by(idx * self.static_bytes(target)?);
                }
                Some(path)
            }
            _ => None,
        }
    }
}
