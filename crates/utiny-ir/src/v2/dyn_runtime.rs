//! Deterministic runtime arenas & operations for ADR-017 `DynValue`, `Rc`, and `RefCell`.
//!
//! The root only wires the children together: values in `value`, storage in
//! `arena`, value inspection/formatting/comparison, the operator families,
//! container mutation per container kind, and the static/dynamic bridge.

mod arena;
mod arithmetic;
mod compare;
mod container;
mod container_dict;
mod container_item;
mod container_list;
mod container_object;
mod container_set;
mod convert;
mod errors;
mod format;
mod numeric;
mod ops;
mod slices;
mod value;
mod value_ops;

pub use arena::DynArena;
pub use convert::{box_vm_value, eval_dyn_const, to_hash_key, unbox_dyn_value};
pub use value::{DynHashKey, DynVal, RcCell, RefCellState};
