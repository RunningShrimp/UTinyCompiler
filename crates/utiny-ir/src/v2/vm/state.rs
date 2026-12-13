use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use super::frame::FrameV2;
use super::goroutine::{Channel, Goroutine, GoroutineState};
use super::limits::RunLimitsV2;
use super::map_key::DeterministicMap;
use super::*;
use crate::v2::memory::PtrHandle;

pub(super) struct VmState {
    pub(super) mem: MemoryStore,
    pub(super) dyn_arena: DynArena,
    pub(super) maps: Vec<DeterministicMap>,
    pub(super) channels: Vec<Channel>,
    /// R2-01 rework: file-scope mutable global cells, name -> heap handle.
    /// Allocated once on first GlobalCell reference and kept alive for the
    /// whole program so every function observes the same storage.
    pub(super) globals: BTreeMap<String, PtrHandle>,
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
    pub(super) oracle: DecisionOracle,
}

/// P5.1b scheduling decision oracle. Passive oracles (normal runs) keep the
/// deterministic default choice untouched; exploring oracles replay a
/// recorded choice while one is available and record every
/// (choice, arity) pair for schedule enumeration.
pub(super) struct DecisionOracle {
    replay: Vec<u64>,
    cursor: usize,
    log: Rc<RefCell<Vec<(u64, u64)>>>,
    active: bool,
}

impl DecisionOracle {
    pub(super) fn passive() -> Self {
        Self {
            replay: Vec::new(),
            cursor: 0,
            log: Rc::new(RefCell::new(Vec::new())),
            active: false,
        }
    }

    pub(super) fn exploring(replay: Vec<u64>, log: Rc<RefCell<Vec<(u64, u64)>>>) -> Self {
        Self {
            replay,
            cursor: 0,
            log,
            active: true,
        }
    }

    /// Resolves the next scheduling decision among `arity` alternatives.
    /// Single-alternative decisions always take the default and are not
    /// recorded, keeping decision logs minimal.
    pub(super) fn next(&mut self, arity: usize, default: u64) -> u64 {
        if !self.active || arity <= 1 {
            return default;
        }
        let arity = arity as u64;
        let choice = if self.cursor < self.replay.len() {
            self.replay[self.cursor].min(arity - 1)
        } else {
            default
        };
        self.cursor += 1;
        self.log.borrow_mut().push((choice, arity));
        choice
    }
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
            globals: BTreeMap::new(),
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
            oracle: DecisionOracle::passive(),
        }
    }

    /// Builds a state whose scheduler replays `replay` choices and records
    /// every decision into `log` (P5.1b exploration).
    pub(super) fn with_exploration(
        verified: &VerifiedIrV2,
        entry: usize,
        arguments: &[VmValue],
        limits: RunLimitsV2,
        replay: Vec<u64>,
        log: Rc<RefCell<Vec<(u64, u64)>>>,
    ) -> Self {
        let mut st = Self::new(verified, entry, arguments, limits);
        st.oracle = DecisionOracle::exploring(replay, log);
        st
    }

    pub(super) fn switch_to_ready(&mut self) {
        self.goroutines[self.cur_gid].frames = std::mem::take(&mut self.frames);
        self.goroutines[self.cur_gid].stack = std::mem::take(&mut self.stack);
        self.goroutines[self.cur_gid].active_panic = self.active_panic.take();
        self.goroutines[self.cur_gid].active_exception = self.active_exception.take();
        self.goroutines[self.cur_gid].state = GoroutineState::Runnable;
        self.ready.push_back(self.cur_gid);
        let pick = self.oracle.next(self.ready.len(), 0) as usize;
        self.cur_gid = self.ready.remove(pick).expect("non-empty ready queue");
        self.frames = std::mem::take(&mut self.goroutines[self.cur_gid].frames);
        self.stack = std::mem::take(&mut self.goroutines[self.cur_gid].stack);
        self.active_panic = self.goroutines[self.cur_gid].active_panic.take();
        self.active_exception = self.goroutines[self.cur_gid].active_exception.take();
        self.quantum_left = self.limits.quantum_steps;
    }
}
