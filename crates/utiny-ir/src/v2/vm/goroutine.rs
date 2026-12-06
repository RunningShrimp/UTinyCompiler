use super::frame::FrameV2;
use super::*;

pub(super) struct Channel {
    pub(super) elem_ty: TypeId,
    pub(super) cap: usize,
    pub(super) closed: bool,
    pub(super) buffer: VecDeque<VmValue>,
}

pub(super) enum ResolvedSelectCase {
    Send {
        chan_id: Option<u64>,
        val: VmValue,
    },
    Recv {
        chan_id: Option<u64>,
        elem_ty: TypeId,
        dst_slot: Option<usize>,
        ok_slot: Option<usize>,
    },
}

pub(super) enum WaitOp {
    Send { chan_id: Option<u64>, val: VmValue },
    Recv { chan_id: Option<u64>, checked: bool },
    Select { cases: Vec<ResolvedSelectCase> },
}

pub(super) enum GoroutineState {
    Runnable,
    Blocked {
        wait: WaitOp,
        wait_order: u64,
        source: SourceSpan,
    },
    Finished,
}

pub(super) struct Goroutine {
    pub(super) frames: Vec<FrameV2>,
    pub(super) stack: Vec<VmValue>,
    pub(super) state: GoroutineState,
    pub(super) active_panic: Option<(VmValue, SourceSpan)>,
    pub(super) active_exception: Option<(TypeId, VmValue, SourceSpan)>,
}

pub(super) fn splitmix64(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9e37_79b9_7f4a_7c15);
    let mut z = x;
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

/// Finds the earliest (FIFO `wait_order`) goroutine blocked waiting to receive on `cid`.
pub(super) fn find_blocked_receiver(
    goroutines: &[Goroutine],
    cid: u64,
) -> Option<(usize, Option<usize>)> {
    let mut best: Option<(u64, usize, Option<usize>)> = None;
    for (gid, g) in goroutines.iter().enumerate() {
        if let GoroutineState::Blocked {
            wait, wait_order, ..
        } = &g.state
        {
            match wait {
                WaitOp::Recv {
                    chan_id: Some(c), ..
                } if *c == cid => {
                    if best.is_none_or(|(bo, _, _)| *wait_order < bo) {
                        best = Some((*wait_order, gid, None));
                    }
                }
                WaitOp::Select { cases } => {
                    for (idx, c) in cases.iter().enumerate() {
                        if matches!(
                            c,
                            ResolvedSelectCase::Recv {
                                chan_id: Some(cc),
                                ..
                            } if *cc == cid
                        ) {
                            if best.is_none_or(|(bo, _, _)| *wait_order < bo) {
                                best = Some((*wait_order, gid, Some(idx)));
                            }
                            break;
                        }
                    }
                }
                _ => {}
            }
        }
    }
    best.map(|(_, gid, sel)| (gid, sel))
}

/// Finds the earliest (FIFO `wait_order`) goroutine blocked waiting to send on `cid`.
pub(super) fn find_blocked_sender(
    goroutines: &[Goroutine],
    cid: u64,
) -> Option<(usize, Option<usize>)> {
    let mut best: Option<(u64, usize, Option<usize>)> = None;
    for (gid, g) in goroutines.iter().enumerate() {
        if let GoroutineState::Blocked {
            wait, wait_order, ..
        } = &g.state
        {
            match wait {
                WaitOp::Send {
                    chan_id: Some(c), ..
                } if *c == cid => {
                    if best.is_none_or(|(bo, _, _)| *wait_order < bo) {
                        best = Some((*wait_order, gid, None));
                    }
                }
                WaitOp::Select { cases } => {
                    for (idx, c) in cases.iter().enumerate() {
                        if matches!(
                            c,
                            ResolvedSelectCase::Send {
                                chan_id: Some(cc),
                                ..
                            } if *cc == cid
                        ) {
                            if best.is_none_or(|(bo, _, _)| *wait_order < bo) {
                                best = Some((*wait_order, gid, Some(idx)));
                            }
                            break;
                        }
                    }
                }
                _ => {}
            }
        }
    }
    best.map(|(_, gid, sel)| (gid, sel))
}

pub(super) fn wake_receiver(
    goroutines: &mut [Goroutine],
    ready: &mut VecDeque<usize>,
    target_gid: usize,
    sel_idx: Option<usize>,
    val: VmValue,
    ok: bool,
) {
    let g = &mut goroutines[target_gid];
    let prev = std::mem::replace(&mut g.state, GoroutineState::Runnable);
    match (prev, sel_idx) {
        (
            GoroutineState::Blocked {
                wait: WaitOp::Recv { checked, .. },
                ..
            },
            None,
        ) => {
            g.stack.push(val);
            if checked {
                g.stack.push(VmValue::Bool { value: ok });
            }
        }
        (
            GoroutineState::Blocked {
                wait: WaitOp::Select { cases },
                ..
            },
            Some(idx),
        ) => {
            if let ResolvedSelectCase::Recv {
                dst_slot, ok_slot, ..
            } = &cases[idx]
            {
                if let Some(frame) = g.frames.last_mut() {
                    if let Some(ds) = *dst_slot {
                        frame.locals[ds] = Some(val);
                    }
                    if let Some(os) = *ok_slot {
                        frame.locals[os] = Some(VmValue::Bool { value: ok });
                    }
                }
            }
            g.stack.push(VmValue::Int {
                width: IntWidth::I64,
                signed: true,
                bits: idx as u64,
            });
        }
        _ => unreachable!("mismatched wake_receiver state"),
    }
    ready.push_back(target_gid);
}

pub(super) fn wake_sender(
    goroutines: &mut [Goroutine],
    ready: &mut VecDeque<usize>,
    target_gid: usize,
    sel_idx: Option<usize>,
) -> VmValue {
    let g = &mut goroutines[target_gid];
    let prev = std::mem::replace(&mut g.state, GoroutineState::Runnable);
    let val = match (prev, sel_idx) {
        (
            GoroutineState::Blocked {
                wait: WaitOp::Send { val, .. },
                ..
            },
            None,
        ) => val,
        (
            GoroutineState::Blocked {
                wait: WaitOp::Select { mut cases },
                ..
            },
            Some(idx),
        ) => {
            g.stack.push(VmValue::Int {
                width: IntWidth::I64,
                signed: true,
                bits: idx as u64,
            });
            match cases.swap_remove(idx) {
                ResolvedSelectCase::Send { val, .. } => val,
                _ => unreachable!(),
            }
        }
        _ => unreachable!("mismatched wake_sender state"),
    };
    ready.push_back(target_gid);
    val
}

pub(super) fn build_deadlock_diag(goroutines: &[Goroutine]) -> Box<Diagnostic> {
    let mut blocked_spans: Vec<(usize, SourceSpan)> = Vec::new();
    for (gid, g) in goroutines.iter().enumerate() {
        if let GoroutineState::Blocked { source, .. } = &g.state {
            blocked_spans.push((gid, source.clone()));
        }
    }
    let primary = blocked_spans.first().map(|(_, s)| s.clone());
    let mut diag = Diagnostic::runtime_fault(
        "E-VM-DEADLOCK",
        "all goroutines are asleep - deadlock detected deterministically",
        "ensure every channel send/receive has a matching runnable peer or select default",
        primary.as_ref(),
    );
    for (gid, sp) in blocked_spans.iter().skip(1) {
        diag.related.push(RelatedSpan::new(
            sp.file.clone(),
            sp.start,
            sp.end,
            format!("goroutine {gid} blocked here"),
        ));
    }
    diag
}
