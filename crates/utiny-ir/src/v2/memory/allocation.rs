use std::collections::BTreeMap;

use crate::v2::vm::VmValue;

use super::handle::PtrHandle;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AllocKind {
    StackScope {
        frame_depth: usize,
        scope_depth: usize,
    },
    Heap,
    SliceBacking,
    StringConst,
    ClosureEnv,
    RcBacking,
    RefCellBacking,
}

#[derive(Debug, Clone)]
pub struct Allocation {
    pub alloc_id: u64,
    pub generation: u64,
    pub kind: AllocKind,
    pub readonly: bool,
    pub size: usize,
    pub align: usize,
    pub alive: bool,
    pub bytes: Vec<u8>,
    pub provenance: BTreeMap<usize, PtrHandle>,
    pub func_provenance: BTreeMap<usize, Option<usize>>,
    pub value_provenance: BTreeMap<usize, (usize, VmValue)>,
}
