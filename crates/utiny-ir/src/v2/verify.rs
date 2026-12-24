//! Whole-program verification for IR v2.

mod abi_lifetime;
mod block;
mod block_addr;
mod block_aggregate;
mod block_arith;
mod block_asm;
mod block_builtin;
mod block_calls;
mod block_calls_tail;
mod block_chan;
mod block_constants;
mod block_enum_dyn;
mod block_exception;
mod block_interface;
mod block_map;
mod block_pointer;
mod block_rc;
mod block_slice_string;
mod block_va;
mod function;
mod helpers;
mod ir;
mod ir_asm_unit;
#[cfg(test)]
mod ir_reserved_init_test;
mod types_state;
mod ub_lifetime;

pub(crate) use abi_lifetime::check_module_abi_lifetimes;
pub(crate) use function::verify_functions_with_imports;
pub use ir::verify_ir_v2;
pub use ub_lifetime::check_module_undefined_behavior;
