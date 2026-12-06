use super::frame::FrameV2;
use super::goroutine::{Channel, Goroutine, GoroutineState};
use super::limits::RunLimitsV2;
use super::map_key::DeterministicMap;
use super::*;

pub(super) struct VmState {
    pub(super) mem: MemoryStore,
    pub(super) dyn_arena: DynArena,
    pub(super) maps: Vec<DeterministicMap>,
    pub(super) channels: Vec<Channel>,
    pub(super) stdout_buf: Vec<u8>,
    pub(super) stderr_buf: Vec<u8>,
    pub(super) goroutines: Vec<Goroutine>,
    pub(super) ready: VecDeque<usize>,
    pub(super) cur_gid: usize,
    pub(super) frames: Vec<FrameV2>,
    pub(super) stack: Vec<VmValue>,
    pub(super) active_panic: Option<(VmValue, SourceSpan)>,
    pub(super) active_exception: Option<(TypeId, VmValue, SourceSpan)>,
    pub(super) remaining: u64,
    pub(super) quantum_left: u64,
    pub(super) total_steps: u64,
    pub(super) next_wait_order: u64,
    pub(super) limits: RunLimitsV2,
}

pub(super) enum Flow {
    Next,
    Done(VmExecResult),
}

impl VmState {
    pub(super) fn new(
        verified: &VerifiedIrV2,
        entry: usize,
        arguments: &[VmValue],
        limits: RunLimitsV2,
    ) -> Self {
        let mut entry_frame = FrameV2::new(verified, entry);
        for (slot, arg) in entry_frame.locals.iter_mut().zip(arguments) {
            *slot = Some(arg.clone());
        }
        Self {
            mem: MemoryStore::new(limits.max_memory_bytes),
            dyn_arena: DynArena::new(limits.max_memory_bytes),
            maps: Vec::new(),
            channels: Vec::new(),
            stdout_buf: Vec::new(),
            stderr_buf: Vec::new(),
            goroutines: vec![Goroutine {
                frames: Vec::new(),
                stack: Vec::new(),
                state: GoroutineState::Runnable,
                active_panic: None,
                active_exception: None,
            }],
            ready: VecDeque::new(),
            cur_gid: 0,
            frames: vec![entry_frame],
            stack: Vec::new(),
            active_panic: None,
            active_exception: None,
            remaining: limits.max_steps,
            quantum_left: limits.quantum_steps,
            total_steps: 0,
            next_wait_order: 1,
            limits,
        }
    }

    pub(super) fn switch_to_ready(&mut self) {
        self.goroutines[self.cur_gid].frames = std::mem::take(&mut self.frames);
        self.goroutines[self.cur_gid].stack = std::mem::take(&mut self.stack);
        self.goroutines[self.cur_gid].active_panic = self.active_panic.take();
        self.goroutines[self.cur_gid].active_exception = self.active_exception.take();
        self.goroutines[self.cur_gid].state = GoroutineState::Runnable;
        self.ready.push_back(self.cur_gid);
        self.cur_gid = self.ready.pop_front().expect("non-empty ready queue");
        self.frames = std::mem::take(&mut self.goroutines[self.cur_gid].frames);
        self.stack = std::mem::take(&mut self.goroutines[self.cur_gid].stack);
        self.active_panic = self.goroutines[self.cur_gid].active_panic.take();
        self.active_exception = self.goroutines[self.cur_gid].active_exception.take();
        self.quantum_left = self.limits.quantum_steps;
    }
}
