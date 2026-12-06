use super::super::*;

impl<'p, 'x> FnLower<'p, 'x> {
    pub(super) fn lower_builtin_iter(
        &mut self,
        b: &BuiltinMethod,
        receiver: Option<&Expr>,
        args: &[Expr],
        span: &SourceSpan,
        ty: &Ty,
    ) {
        use BuiltinMethod as B;
        match b {
            B::IterNext
            | B::IterMap
            | B::IterFilter
            | B::IterFilterMap
            | B::IterEnumerate
            | B::IterZip
            | B::IterTake
            | B::IterSkip
            | B::IterRev
            | B::IterCopied
            | B::IterFold
            | B::IterSum
            | B::IterProduct
            | B::IterAny
            | B::IterAll
            | B::IterFind
            | B::IterPosition
            | B::IterCount
            | B::IterCollect => {
                self.lower_iterator_method(b, receiver.expect("iterator receiver"), args, span, ty);
            }
            B::RangeIter => {
                self.emit_zero_value(ty);
            }
            _ => unreachable!("iter builtins stay in the iter family"),
        }
    }
}
