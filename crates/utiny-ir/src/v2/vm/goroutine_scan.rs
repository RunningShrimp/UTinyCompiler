//! P5.1b blocked-waiter scans: full candidate lists (FIFO by wait_order)
//! for the exploration oracle, complementing the single-winner find_*
//! helpers in super::goroutine.

use super::goroutine::{Goroutine, GoroutineState, ResolvedSelectCase, WaitOp};

fn collect_blocked(
    goroutines: &[Goroutine],
    cid: u64,
    want_send: bool,
) -> Vec<(usize, Option<usize>)> {
    let mut hits: Vec<(u64, (usize, Option<usize>))> = Vec::new();
    for (gid, g) in goroutines.iter().enumerate() {
        if let GoroutineState::Blocked {
            wait, wait_order, ..
        } = &g.state
        {
            match wait {
                WaitOp::Send {
                    chan_id: Some(c), ..
                } if want_send && *c == cid => {
                    hits.push((*wait_order, (gid, None)));
                }
                WaitOp::Recv {
                    chan_id: Some(c), ..
                } if !want_send && *c == cid => {
                    hits.push((*wait_order, (gid, None)));
                }
                WaitOp::Select { cases } => {
                    for (idx, c) in cases.iter().enumerate() {
                        let matched = match c {
                            ResolvedSelectCase::Send {
                                chan_id: Some(cc), ..
                            } => want_send && *cc == cid,
                            ResolvedSelectCase::Recv {
                                chan_id: Some(cc), ..
                            } => !want_send && *cc == cid,
                            _ => false,
                        };
                        if matched {
                            hits.push((*wait_order, (gid, Some(idx))));
                            break;
                        }
                    }
                }
                _ => {}
            }
        }
    }
    hits.sort_by_key(|(order, _)| *order);
    hits.into_iter().map(|(_, hit)| hit).collect()
}

/// Every goroutine blocked receiving on cid, FIFO by wait_order.
pub(super) fn collect_blocked_receivers(
    goroutines: &[Goroutine],
    cid: u64,
) -> Vec<(usize, Option<usize>)> {
    collect_blocked(goroutines, cid, false)
}

/// Every goroutine blocked sending on cid, FIFO by wait_order.
pub(super) fn collect_blocked_senders(
    goroutines: &[Goroutine],
    cid: u64,
) -> Vec<(usize, Option<usize>)> {
    collect_blocked(goroutines, cid, true)
}
