use super::*;

mod iter;
mod map;
mod option_result;
mod smart_ptr;
mod string;
mod value_ops;
mod vec;

impl<'p, 'x> FnLower<'p, 'x> {
    // ------------------------------------------------------------------
    // Built-in virtual-std calls
    // ------------------------------------------------------------------

    pub(super) fn lower_builtin_call(
        &mut self,
        b: &BuiltinMethod,
        receiver: Option<&Expr>,
        args: &[Expr],
        span: &SourceSpan,
        ty: &Ty,
    ) {
        use BuiltinMethod as B;
        match b {
            B::VecPush
            | B::VecPop
            | B::VecLen
            | B::SliceLen
            | B::VecGet
            | B::SliceGet
            | B::VecAsSlice
            | B::VecIter
            | B::SliceIter
            | B::SliceSwap
            | B::VecNew
            | B::VecWithCapacity
            | B::VecExtend
            | B::SliceGetMut
            | B::SliceIsEmpty => self.lower_builtin_vec(b, receiver, args, span, ty),
            B::MapNew
            | B::MapInsert
            | B::MapGet
            | B::MapRemove
            | B::MapContainsKey
            | B::MapLen
            | B::MapIter
            | B::MapKeys
            | B::MapValues
            | B::MapEntry
            | B::EntryOrInsert
            | B::MapIsEmpty => self.lower_builtin_map(b, receiver, args, span, ty),
            B::StrNew
            | B::StrFrom
            | B::StrLen
            | B::StrIsEmpty
            | B::StrPush
            | B::StrPushStr
            | B::StrBytes
            | B::StrChars
            | B::StrSplit
            | B::StrParse
            | B::StrCharAt
            | B::StrAsStr
            | B::StrAsBytes => self.lower_builtin_str(b, receiver, args, span, ty),
            B::SomeCtor
            | B::NoneCtor
            | B::OkCtor
            | B::ErrCtor
            | B::OptionUnwrap
            | B::ResultUnwrap
            | B::OptionExpect
            | B::ResultExpect
            | B::OptionUnwrapOr
            | B::OptionIsSome
            | B::OptionIsNone
            | B::ResultIsOk
            | B::ResultIsErr
            | B::OptionMap
            | B::OptionAndThen
            | B::OptionUnwrapOrElse
            | B::OptionOkOr
            | B::OptionAsRef
            | B::ResultMap
            | B::ResultMapErr
            | B::ResultAndThen
            | B::ResultAsRef => self.lower_builtin_option_result(b, receiver, args, span, ty),
            B::RcNew
            | B::RcClone
            | B::RcStrongCount
            | B::RefCellNew
            | B::RefCellBorrow
            | B::RefCellBorrowMut
            | B::BoxNew => self.lower_builtin_smart_ptr(b, receiver, args, span, ty),
            B::MemDrop | B::CloneMethod | B::DefaultCtor | B::ToStringMethod | B::CloneVal => {
                self.lower_builtin_value_ops(b, receiver, args, span, ty)
            }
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
            | B::IterCollect
            | B::RangeIter => self.lower_builtin_iter(b, receiver, args, span, ty),
        }
    }
}
