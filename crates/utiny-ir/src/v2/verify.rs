//! Whole-program verification for IR v2.

mod abi_lifetime;
mod block;
mod block_aggregate;
mod block_arith;
mod block_asm;
mod block_builtin;
mod block_calls;
mod block_chan;
mod block_constants;
mod block_enum_dyn;
mod block_exception;
mod block_interface;
mod block_map;
mod block_pointer;
mod block_rc;
mod block_slice_string;
mod function;
mod helpers;
mod ir;
mod types_state;

pub(crate) use abi_lifetime::check_module_abi_lifetimes;
pub(crate) use function::verify_functions_with_imports;
pub use ir::{default_entry_policy, verify_ir_v2, verify_ir_v2_with_policy};
