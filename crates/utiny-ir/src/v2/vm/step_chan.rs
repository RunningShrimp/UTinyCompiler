use super::goroutine::{
    Channel, GoroutineState, WaitOp, build_deadlock_diag, find_blocked_receiver,
    find_blocked_sender, wake_receiver, wake_sender,
};
use super::goroutine_scan::{collect_blocked_receivers, collect_blocked_senders};
use super::stack::pop_i64_int;
use super::state::VmState;
use super::*;

pub(super) fn step_chan(
    verified: &VerifiedIrV2,
    st: &mut VmState,
    inst: &InstructionV2,
) -> DiagnosticResult<()> {
    let program = verified.program();
    let table = &program.type_table;
    let VmState {
        channels,
        goroutines,
        ready,
        cur_gid,
        frames,
        stack,
        active_panic,
        quantum_left,
        next_wait_order,
        limits,
        oracle,
        ..
    } = st;
    match inst {
        InstructionV2::ChanMakeAt { chan_ty, source } => {
            let cap_i = pop_i64_int(stack.pop().expect("stack"));
            if cap_i < 0 {
                return Err(Diagnostic::runtime_fault(
                    "E-VM-CHAN-CAP",
                    format!("negative channel buffer capacity {cap_i}"),
                    "use a non-negative channel capacity",
                    Some(source),
                ));
            }
            let TypeKind::Chan { elem, .. } =
                *table.get(table.unwrap_named(*chan_ty)).expect("chan ty")
            else {
                unreachable!()
            };
            let esize = table.size_of(elem).unwrap_or(8).max(8) as usize;
            let cap_usize = usize::try_from(cap_i).unwrap_or(usize::MAX);
            if cap_usize
                .checked_mul(esize)
                .is_none_or(|bytes| bytes > limits.max_memory_bytes)
            {
                return Err(Diagnostic::runtime_fault(
                    "E-VM-MEMORY-BUDGET",
                    format!(
                        "channel buffer capacity {cap_i} exceeds max_memory_bytes ({})",
                        limits.max_memory_bytes
                    ),
                    "reduce channel buffer capacity or increase max_memory_bytes",
                    Some(source),
                ));
            }
            let cid = (channels.len() as u64) + 1;
            channels.push(Channel {
                elem_ty: elem,
                cap: cap_usize,
                closed: false,
                buffer: VecDeque::new(),
            });
            stack.push(VmValue::Chan {
                elem_ty: elem,
                chan_id: Some(cid),
            });
        }
        InstructionV2::ChanSendAt { source, .. } => {
            let val = stack.pop().expect("stack");
            let VmValue::Chan { chan_id, .. } = stack.pop().expect("stack") else {
                unreachable!()
            };
            let mut blocked = false;
            if let Some(cid) = chan_id {
                let ch = &mut channels[(cid - 1) as usize];
                if ch.closed {
                    return Err(Diagnostic::runtime_fault(
                        "E-VM-SEND-CLOSED-CHAN",
                        "send on closed channel",
                        "do not send to a channel after close(ch)",
                        Some(source),
                    ));
                }
                let candidates = collect_blocked_receivers(goroutines, cid);
                if !candidates.is_empty() {
                    let (rgid, sel_idx) = candidates[oracle.next(candidates.len(), 0) as usize];
                    wake_receiver(&mut *goroutines, &mut *ready, rgid, sel_idx, val, true);
                } else if ch.buffer.len() < ch.cap {
                    ch.buffer.push_back(val);
                } else {
                    blocked = true;
                    let wo = *next_wait_order;
                    *next_wait_order += 1;
                    goroutines[*cur_gid].state = GoroutineState::Blocked {
                        wait: WaitOp::Send {
                            chan_id: Some(cid),
                            val,
                        },
                        wait_order: wo,
                        source: source.clone(),
                    };
                }
            } else {
                blocked = true;
                let wo = *next_wait_order;
                *next_wait_order += 1;
                goroutines[*cur_gid].state = GoroutineState::Blocked {
                    wait: WaitOp::Send { chan_id: None, val },
                    wait_order: wo,
                    source: source.clone(),
                };
            }
            if blocked {
                goroutines[*cur_gid].frames = std::mem::take(frames);
                goroutines[*cur_gid].stack = std::mem::take(stack);
                goroutines[*cur_gid].active_panic = active_panic.take();
                if ready.is_empty() {
                    return Err(build_deadlock_diag(goroutines));
                }
                let pick = oracle.next(ready.len(), 0) as usize;
                let next_gid = ready.remove(pick).expect("non-empty ready queue");
                *cur_gid = next_gid;
                *frames = std::mem::take(&mut goroutines[*cur_gid].frames);
                *stack = std::mem::take(&mut goroutines[*cur_gid].stack);
                *active_panic = goroutines[*cur_gid].active_panic.take();
                *quantum_left = limits.quantum_steps;
            }
        }
        InstructionV2::ChanRecvAt {
            checked, source, ..
        } => {
            let VmValue::Chan { elem_ty, chan_id } = stack.pop().expect("stack") else {
                unreachable!()
            };
            let mut blocked = false;
            if let Some(cid) = chan_id {
                if !channels[(cid - 1) as usize].buffer.is_empty() {
                    let val = channels[(cid - 1) as usize].buffer.pop_front().unwrap();
                    // If a sender was waiting on this full buffered channel, move its value in
                    let candidates = collect_blocked_senders(goroutines, cid);
                    if !candidates.is_empty() {
                        let (sgid, sel_idx) = candidates[oracle.next(candidates.len(), 0) as usize];
                        let sval = wake_sender(&mut *goroutines, &mut *ready, sgid, sel_idx);
                        channels[(cid - 1) as usize].buffer.push_back(sval);
                    }
                    stack.push(val);
                    if *checked {
                        stack.push(VmValue::Bool { value: true });
                    }
                } else if !collect_blocked_senders(goroutines, cid).is_empty() {
                    let candidates = collect_blocked_senders(goroutines, cid);
                    let (sgid, sel_idx) = candidates[oracle.next(candidates.len(), 0) as usize];
                    let val = wake_sender(&mut *goroutines, &mut *ready, sgid, sel_idx);
                    stack.push(val);
                    if *checked {
                        stack.push(VmValue::Bool { value: true });
                    }
                } else if channels[(cid - 1) as usize].closed {
                    stack.push(zero_value(table, elem_ty));
                    if *checked {
                        stack.push(VmValue::Bool { value: false });
                    }
                } else {
                    blocked = true;
                    let wo = *next_wait_order;
                    *next_wait_order += 1;
                    goroutines[*cur_gid].state = GoroutineState::Blocked {
                        wait: WaitOp::Recv {
                            chan_id: Some(cid),
                            checked: *checked,
                        },
                        wait_order: wo,
                        source: source.clone(),
                    };
                }
            } else {
                blocked = true;
                let wo = *next_wait_order;
                *next_wait_order += 1;
                goroutines[*cur_gid].state = GoroutineState::Blocked {
                    wait: WaitOp::Recv {
                        chan_id: None,
                        checked: *checked,
                    },
                    wait_order: wo,
                    source: source.clone(),
                };
            }
            if blocked {
                goroutines[*cur_gid].frames = std::mem::take(frames);
                goroutines[*cur_gid].stack = std::mem::take(stack);
                goroutines[*cur_gid].active_panic = active_panic.take();
                if ready.is_empty() {
                    return Err(build_deadlock_diag(goroutines));
                }
                let pick = oracle.next(ready.len(), 0) as usize;
                let next_gid = ready.remove(pick).expect("non-empty ready queue");
                *cur_gid = next_gid;
                *frames = std::mem::take(&mut goroutines[*cur_gid].frames);
                *stack = std::mem::take(&mut goroutines[*cur_gid].stack);
                *active_panic = goroutines[*cur_gid].active_panic.take();
                *quantum_left = limits.quantum_steps;
            }
        }
        InstructionV2::ChanCloseAt { source, .. } => {
            let VmValue::Chan { chan_id, .. } = stack.pop().expect("stack") else {
                unreachable!()
            };
            let Some(cid) = chan_id else {
                return Err(Diagnostic::runtime_fault(
                    "E-VM-CLOSE-NIL-CHAN",
                    "close of nil channel",
                    "initialize channel with make(chan T) before closing",
                    Some(source),
                ));
            };
            let ch = &mut channels[(cid - 1) as usize];
            if ch.closed {
                return Err(Diagnostic::runtime_fault(
                    "E-VM-CLOSE-CLOSED-CHAN",
                    "close of already closed channel",
                    "close each channel at most once",
                    Some(source),
                ));
            }
            ch.closed = true;
            let elem_ty = ch.elem_ty;
            // Any sender blocked on this channel traps with E-VM-SEND-CLOSED-CHAN
            if find_blocked_sender(goroutines, cid).is_some() {
                return Err(Diagnostic::runtime_fault(
                    "E-VM-SEND-CLOSED-CHAN",
                    "send on closed channel",
                    "do not close a channel while another goroutine is blocked sending to it",
                    Some(source),
                ));
            }
            // Wake all blocked receivers with (zero, false)
            while let Some((rgid, sel_idx)) = find_blocked_receiver(goroutines, cid) {
                let z = zero_value(table, elem_ty);
                wake_receiver(&mut *goroutines, &mut *ready, rgid, sel_idx, z, false);
            }
        }
        InstructionV2::ChanLen(_) => {
            let VmValue::Chan { chan_id, .. } = stack.pop().expect("stack") else {
                unreachable!()
            };
            let len = chan_id.map_or(0, |cid| channels[(cid - 1) as usize].buffer.len());
            stack.push(VmValue::Int {
                width: IntWidth::I64,
                signed: true,
                bits: len as u64,
            });
        }
        InstructionV2::ChanCap(_) => {
            let VmValue::Chan { chan_id, .. } = stack.pop().expect("stack") else {
                unreachable!()
            };
            let cap = chan_id.map_or(0, |cid| channels[(cid - 1) as usize].cap);
            stack.push(VmValue::Int {
                width: IntWidth::I64,
                signed: true,
                bits: cap as u64,
            });
        }
        _ => unreachable!("chan dispatch"),
    }
    Ok(())
}
