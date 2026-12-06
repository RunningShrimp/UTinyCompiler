use super::*;

#[derive(Debug, Clone)]
pub(super) struct TryHandler {
    pub(super) catch_block: usize,
    pub(super) exc_ty: TypeId,
    pub(super) scope_depth: usize,
    pub(super) stack_height: usize,
}

pub(super) struct FrameV2 {
    pub(super) function: usize,
    pub(super) block: usize,
    pub(super) instruction: usize,
    pub(super) scope_depth: usize,
    pub(super) locals: Vec<Option<VmValue>>,
    pub(super) defers: Vec<VmValue>,
    pub(super) is_defer_frame: bool,
    pub(super) is_defer_wrapper: bool,
    pub(super) unwinding: bool,
    pub(super) recover_block: Option<usize>,
    pub(super) stack_base: usize,
    // ADR-017: deterministic scope RAII cleanups & structured exceptions
    pub(super) cleanups: Vec<(usize, VmValue)>,
    pub(super) try_handlers: Vec<TryHandler>,
    pub(super) caught_exception: Option<(TypeId, VmValue, SourceSpan)>,
    pub(super) pending_return: Option<Vec<VmValue>>,
    pub(super) exc_unwinding: bool,
    pub(super) is_cleanup_frame: bool,
    pub(super) is_unwind_cleanup_frame: bool,
}

impl FrameV2 {
    pub(super) fn new(program: &VerifiedIrV2, function: usize) -> Self {
        Self {
            function,
            block: program.program().functions[function].entry,
            instruction: 0,
            scope_depth: 0,
            locals: vec![None; program.local_count(function)],
            defers: Vec::new(),
            is_defer_frame: false,
            is_defer_wrapper: false,
            unwinding: false,
            recover_block: None,
            stack_base: 0,
            cleanups: Vec::new(),
            try_handlers: Vec::new(),
            caught_exception: None,
            pending_return: None,
            exc_unwinding: false,
            is_cleanup_frame: false,
            is_unwind_cleanup_frame: false,
        }
    }

    pub(super) fn jump(&mut self, block: usize) {
        self.block = block;
        self.instruction = 0;
    }
}
