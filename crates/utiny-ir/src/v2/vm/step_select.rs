use super::goroutine::{
    GoroutineState, ResolvedSelectCase, WaitOp, build_deadlock_diag, find_blocked_receiver,
    find_blocked_sender, splitmix64, wake_receiver, wake_sender,
};
use super::state::VmState;
use super::*;

pub(super) fn step_select(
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
        total_steps,
        next_wait_order,
        limits,
        ..
    } = st;
    let frame = frames.last_mut().expect("active frame");
    match inst {
        InstructionV2::SelectAt {
            cases,
            has_default,
            site_id,
            source,
        } => {
            // Pop operands in reverse order
            let mut resolved: Vec<ResolvedSelectCase> = Vec::with_capacity(cases.len());
            for c in cases.iter().rev() {
                match c {
                    SelectCaseOp::Send { .. } => {
                        let val = stack.pop().expect("stack");
                        let VmValue::Chan { chan_id, .. } = stack.pop().expect("stack") else {
                            unreachable!()
                        };
                        resolved.push(ResolvedSelectCase::Send { chan_id, val });
                    }
                    SelectCaseOp::Recv {
                        dst_slot, ok_slot, ..
                    } => {
                        let VmValue::Chan { elem_ty, chan_id } = stack.pop().expect("stack") else {
                            unreachable!()
                        };
                        resolved.push(ResolvedSelectCase::Recv {
                            chan_id,
                            elem_ty,
                            dst_slot: *dst_slot,
                            ok_slot: *ok_slot,
                        });
                    }
                }
            }
            resolved.reverse();

            // Find all currently ready cases
            let mut ready_cases: Vec<usize> = Vec::new();
            for (idx, rc) in resolved.iter().enumerate() {
                match rc {
                    ResolvedSelectCase::Send {
                        chan_id: Some(cid), ..
                    } => {
                        let ch = &channels[(*cid - 1) as usize];
                        if ch.closed
                            || ch.buffer.len() < ch.cap
                            || find_blocked_receiver(goroutines, *cid).is_some()
                        {
                            ready_cases.push(idx);
                        }
                    }
                    ResolvedSelectCase::Recv {
                        chan_id: Some(cid), ..
                    } => {
                        let ch = &channels[(*cid - 1) as usize];
                        if !ch.buffer.is_empty()
                            || ch.closed
                            || find_blocked_sender(goroutines, *cid).is_some()
                        {
                            ready_cases.push(idx);
                        }
                    }
                    _ => {}
                }
            }

            if !ready_cases.is_empty() {
                let pick_idx = if ready_cases.len() == 1 {
                    ready_cases[0]
                } else {
                    let seed = *total_steps
                        ^ (*cur_gid as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15)
                        ^ u64::from(*site_id);
                    let r = splitmix64(seed) as usize;
                    ready_cases[r % ready_cases.len()]
                };
                match &resolved[pick_idx] {
                    ResolvedSelectCase::Send {
                        chan_id: Some(cid),
                        val,
                    } => {
                        let cid = *cid;
                        let val = val.clone();
                        if channels[(cid - 1) as usize].closed {
                            return Err(Diagnostic::runtime_fault(
                                "E-VM-SEND-CLOSED-CHAN",
                                "send on closed channel in select",
                                "do not send to a closed channel",
                                Some(source),
                            ));
                        }
                        if let Some((rgid, sel_idx)) = find_blocked_receiver(goroutines, cid) {
                            wake_receiver(&mut *goroutines, &mut *ready, rgid, sel_idx, val, true);
                        } else {
                            channels[(cid - 1) as usize].buffer.push_back(val);
                        }
                    }
                    ResolvedSelectCase::Recv {
                        chan_id: Some(cid),
                        elem_ty,
                        dst_slot,
                        ok_slot,
                    } => {
                        let cid = *cid;
                        let (val, ok) = if !channels[(cid - 1) as usize].buffer.is_empty() {
                            let v = channels[(cid - 1) as usize].buffer.pop_front().unwrap();
                            if let Some((sgid, sel_idx)) = find_blocked_sender(goroutines, cid) {
                                let sv = wake_sender(&mut *goroutines, &mut *ready, sgid, sel_idx);
                                channels[(cid - 1) as usize].buffer.push_back(sv);
                            }
                            (v, true)
                        } else if let Some((sgid, sel_idx)) = find_blocked_sender(goroutines, cid) {
                            (
                                wake_sender(&mut *goroutines, &mut *ready, sgid, sel_idx),
                                true,
                            )
                        } else {
                            (zero_value(table, *elem_ty), false)
                        };
                        if let Some(ds) = *dst_slot {
                            frame.locals[ds] = Some(val);
                        }
                        if let Some(os) = *ok_slot {
                            frame.locals[os] = Some(VmValue::Bool { value: ok });
                        }
                    }
                    _ => unreachable!(),
                }
                stack.push(VmValue::Int {
                    width: IntWidth::I64,
                    signed: true,
                    bits: pick_idx as u64,
                });
            } else if *has_default {
                stack.push(VmValue::Int {
                    width: IntWidth::I64,
                    signed: true,
                    bits: resolved.len() as u64,
                });
            } else {
                let wo = *next_wait_order;
                *next_wait_order += 1;
                goroutines[*cur_gid].state = GoroutineState::Blocked {
                    wait: WaitOp::Select { cases: resolved },
                    wait_order: wo,
                    source: source.clone(),
                };
                goroutines[*cur_gid].frames = std::mem::take(frames);
                goroutines[*cur_gid].stack = std::mem::take(stack);
                goroutines[*cur_gid].active_panic = active_panic.take();
                let Some(next_gid) = ready.pop_front() else {
                    return Err(build_deadlock_diag(goroutines));
                };
                *cur_gid = next_gid;
                *frames = std::mem::take(&mut goroutines[*cur_gid].frames);
                *stack = std::mem::take(&mut goroutines[*cur_gid].stack);
                *active_panic = goroutines[*cur_gid].active_panic.take();
                *quantum_left = limits.quantum_steps;
            }
        }
        _ => unreachable!("select dispatch"),
    }
    Ok(())
}
