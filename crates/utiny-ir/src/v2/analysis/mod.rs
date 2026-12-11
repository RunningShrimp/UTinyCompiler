//! Static analysis over IR v2 functions: CFG construction and generic
//! forward data-flow.

pub mod cfg;
pub mod dataflow;

pub use cfg::ControlFlowGraph;
pub use dataflow::forward_fixpoint;
