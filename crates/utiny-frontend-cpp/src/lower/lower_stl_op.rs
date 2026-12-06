use super::*;

mod algo;
mod array;
mod iter;
mod map;
mod optional;
mod shared_access;
mod shared_make;
mod shared_upcast;
mod stream;
mod string;
mod unique_ptr;
mod utility;
mod vec;

impl<'u> Lowerer<'u> {
    pub(super) fn lower_stl_op(
        &mut self,
        fb: &mut FnBuilder,
        op: &StlCallOp,
        args: &[CheckedExpr],
        _result_ty: &CppType,
        bag: &mut DiagnosticBag,
    ) {
        match op {
            StlCallOp::StrFromCStr
            | StlCallOp::StrFromLiteral(..)
            | StlCallOp::StrSize
            | StlCallOp::StrEmpty
            | StlCallOp::StrPushBack
            | StlCallOp::StrAppend
            | StlCallOp::StrAppendCStr
            | StlCallOp::StrSubstr
            | StlCallOp::StrFind
            | StlCallOp::StrRFind
            | StlCallOp::StrCompare
            | StlCallOp::StrCStr
            | StlCallOp::StrIndex
            | StlCallOp::StrConcat
            | StlCallOp::StrEq
            | StlCallOp::StrNe
            | StlCallOp::StrLt
            | StlCallOp::StrLe
            | StlCallOp::StrGt
            | StlCallOp::StrGe
            | StlCallOp::StrClear
            | StlCallOp::StrBegin
            | StlCallOp::StrEnd
            | StlCallOp::ToStringI64
            | StlCallOp::ToStringU64
            | StlCallOp::ToStringF64
            | StlCallOp::Stoi
            | StlCallOp::Stod => self.lower_stl_string(fb, op, args, bag),
            StlCallOp::VecNew(..)
            | StlCallOp::VecPushBack(..)
            | StlCallOp::VecPopBack(..)
            | StlCallOp::VecSize(..)
            | StlCallOp::VecEmpty(..)
            | StlCallOp::VecCapacity(..)
            | StlCallOp::VecReserve(..)
            | StlCallOp::VecResize(..)
            | StlCallOp::VecClear(..)
            | StlCallOp::VecFront(..)
            | StlCallOp::VecBack(..)
            | StlCallOp::VecIndex(..)
            | StlCallOp::VecData(..)
            | StlCallOp::VecBegin(..)
            | StlCallOp::VecEnd(..)
            | StlCallOp::VecInsert(..)
            | StlCallOp::VecErase(..) => self.lower_stl_vec(fb, op, args, bag),
            StlCallOp::ArrSize(..)
            | StlCallOp::ArrEmpty(..)
            | StlCallOp::ArrIndex(..)
            | StlCallOp::ArrFront(..)
            | StlCallOp::ArrBack(..)
            | StlCallOp::ArrFill(..)
            | StlCallOp::ArrData(..)
            | StlCallOp::ArrBegin(..)
            | StlCallOp::ArrEnd(..) => self.lower_stl_array(fb, op, args, bag),
            StlCallOp::MapNew(..)
            | StlCallOp::MapIndexGetOrInsert(..)
            | StlCallOp::MapAt(..)
            | StlCallOp::MapInsert(..)
            | StlCallOp::MapEmplace(..)
            | StlCallOp::MapContains(..)
            | StlCallOp::MapCount(..)
            | StlCallOp::MapErase(..)
            | StlCallOp::MapSize(..)
            | StlCallOp::MapEmpty(..)
            | StlCallOp::MapClear(..)
            | StlCallOp::MapFind(..)
            | StlCallOp::MapBegin(..)
            | StlCallOp::MapEnd(..) => self.lower_stl_map(fb, op, args, bag),
            StlCallOp::PairMake(..)
            | StlCallOp::BackInserter(..)
            | StlCallOp::BackInsertPush(..) => self.lower_stl_utility(fb, op, args, bag),
            StlCallOp::OptNone(..)
            | StlCallOp::OptSome(..)
            | StlCallOp::OptHasValue(..)
            | StlCallOp::OptValue(..)
            | StlCallOp::OptValueOr(..)
            | StlCallOp::OptReset(..) => self.lower_stl_optional(fb, op, args, bag),
            StlCallOp::UniqueNull(..)
            | StlCallOp::UniqueMake(..)
            | StlCallOp::UniqueGet(..)
            | StlCallOp::UniqueDeref(..)
            | StlCallOp::UniqueRelease(..)
            | StlCallOp::UniqueReset(..)
            | StlCallOp::UniqueBool(..)
            | StlCallOp::UniqueUpcast { .. } => self.lower_stl_unique_ptr(fb, op, args, bag),
            StlCallOp::SharedNull(..)
            | StlCallOp::SharedClone(..)
            | StlCallOp::SharedUseCount(..)
            | StlCallOp::SharedGet(..)
            | StlCallOp::SharedDeref(..)
            | StlCallOp::SharedReset(..)
            | StlCallOp::SharedBool(..) => self.lower_stl_shared_access(fb, op, args, bag),
            StlCallOp::SharedMake(..) => self.lower_stl_shared_make(fb, op, args, bag),
            StlCallOp::SharedUpcast { .. } => self.lower_stl_shared_upcast(fb, op, args, bag),
            StlCallOp::IterDeref(..)
            | StlCallOp::IterInc(..)
            | StlCallOp::IterDec(..)
            | StlCallOp::IterAdd(..)
            | StlCallOp::IterSub(..)
            | StlCallOp::IterEq(..)
            | StlCallOp::IterNe(..)
            | StlCallOp::IterLt(..) => self.lower_stl_iter(fb, op, args, bag),
            StlCallOp::AlgoSort(..)
            | StlCallOp::AlgoStableSort(..)
            | StlCallOp::AlgoReverse(..)
            | StlCallOp::AlgoFill(..)
            | StlCallOp::AlgoCopy(..)
            | StlCallOp::AlgoTransform(..)
            | StlCallOp::AlgoFind(..)
            | StlCallOp::AlgoFindIf(..)
            | StlCallOp::AlgoCount(..)
            | StlCallOp::AlgoCountIf(..)
            | StlCallOp::AlgoLowerBound(..)
            | StlCallOp::AlgoUpperBound(..)
            | StlCallOp::AlgoBinarySearch(..)
            | StlCallOp::AlgoAccumulate(..)
            | StlCallOp::AlgoMin(..)
            | StlCallOp::AlgoMax(..)
            | StlCallOp::AlgoClamp(..)
            | StlCallOp::AlgoSwap(..) => self.lower_stl_algo(fb, op, args, bag),
            StlCallOp::StreamWrite { .. }
            | StlCallOp::OStringStreamNew
            | StlCallOp::OStringStreamWrite
            | StlCallOp::OStringStreamStr => self.lower_stl_stream(fb, op, args, bag),
        }
    }
}
