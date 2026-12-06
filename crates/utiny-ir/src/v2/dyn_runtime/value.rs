//! Dynamic values, hashable keys, and the `Rc`/`RefCell` payloads used by the
//! deterministic runtime arena.

use serde::{Deserialize, Serialize};

use crate::v2::bigint::DetBigInt;
use crate::v2::memory::PtrHandle;
use crate::v2::types::TypeId;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "dyn_kind", rename_all = "snake_case")]
pub enum DynVal {
    Null,
    Bool(bool),
    Int(DetBigInt),
    Float(u64),
    Complex {
        re_bits: u64,
        im_bits: u64,
    },
    Str(Vec<u8>),
    Bytes(Vec<u8>),
    Tuple(Vec<DynVal>),
    List(u64),
    Dict(u64),
    Set(u64),
    Object {
        class_id: u32,
        attrs: u64,
    },
    Func {
        function: usize,
        env: Option<PtrHandle>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum DynHashKey {
    Null,
    Int(DetBigInt),
    Float(u64),
    Str(Vec<u8>),
    Bytes(Vec<u8>),
    Tuple(Vec<DynHashKey>),
    Obj(u32, u64),
    Func(usize, Option<PtrHandle>),
}

#[derive(Debug, Clone)]
pub struct RcCell {
    pub elem_ty: TypeId,
    pub strong: usize,
    pub storage: PtrHandle,
    pub mutable: bool,
}

#[derive(Debug, Clone)]
pub struct RefCellState {
    pub elem_ty: TypeId,
    pub storage: PtrHandle,
    /// `0` = unborrowed, `> 0` = shared borrow count, `-1` = exclusive mutable borrow.
    pub borrow_state: i64,
}
