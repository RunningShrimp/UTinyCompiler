//! I-04 集成棘轮拆分（G8）：`lowerer.rs` 超过 300 行，把 call 调度与循环
//! 上下文两个状态类型移入本文件；`lowerer.rs` 经 `pub(super) use` 保持
//! `lowerer::{CallTarget, LoopCtx}` 旧引用路径不变。

/// Direct (indexed itable/vtable slot) or extern (imported) call target.
#[derive(Debug, Clone, Copy)]
pub(super) enum CallTarget {
    Direct(usize),
    Extern(usize),
}

/// Per-block loop context stack entry (`break`/`continue`/scope base).
pub(super) struct LoopCtx {
    pub(super) break_target: usize,
    pub(super) continue_target: usize,
    pub(super) scope_base: usize,
}
