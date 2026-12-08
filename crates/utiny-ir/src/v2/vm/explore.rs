//! P5.1b bounded concurrency exploration: enumerates alternative goroutine
//! schedules of an IR v2 program by replaying scheduler decisions and
//! reports which schedules complete, deadlock or exhaust the step budget.

use std::cell::RefCell;
use std::collections::{HashSet, VecDeque};
use std::rc::Rc;

use super::limits::RunLimitsV2;
use super::run_function_v2::run_function_v2_with_oracle;
use super::*;

/// Bound for one exploration pass.
#[derive(Debug, Clone, Copy)]
pub struct ExploreConfig {
    /// Maximum number of schedules to run before stopping.
    pub max_schedules: usize,
    /// Per-schedule step budget cap (clamped against RunLimitsV2.max_steps).
    pub max_steps: u64,
}

impl Default for ExploreConfig {
    fn default() -> Self {
        Self {
            max_schedules: 16,
            max_steps: 100_000,
        }
    }
}

/// One goroutine span pinned at the moment every goroutine is asleep.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlockedSite {
    pub file: String,
    pub start: usize,
    pub end: usize,
}

/// A replayable schedule that deadlocks: the scheduler decisions to force,
/// and the spans of the goroutines that were asleep at the trap.
#[derive(Debug, Clone, Default)]
pub struct DeadlockTrace {
    pub decisions: Vec<u64>,
    pub blocked: Vec<BlockedSite>,
}

/// Aggregate outcome of a bounded schedule exploration.
#[derive(Debug, Clone, Default)]
pub struct ExploreReport {
    pub schedules_explored: usize,
    pub completed: usize,
    pub deadlocked: Vec<DeadlockTrace>,
    pub budget_exhausted: usize,
    pub truncated: bool,
}

fn blocked_sites(diag: &Diagnostic) -> Vec<BlockedSite> {
    let mut sites = Vec::new();
    if let Some(primary) = &diag.primary {
        sites.push(BlockedSite {
            file: primary.file.clone(),
            start: primary.start,
            end: primary.end,
        });
    }
    for rel in diag.related.iter() {
        sites.push(BlockedSite {
            file: rel.file.clone(),
            start: rel.start,
            end: rel.end,
        });
    }
    sites
}

/// Explores goroutine schedules of the entry function within config bounds.
/// The first run replays the deterministic default schedule; every explored
/// schedule is then branched at each recorded decision point (breadth-first,
/// deduplicated) until the schedule budget is exhausted or the frontier
/// empties.
pub fn explore_concurrency_v2(
    verified: &VerifiedIrV2,
    entry: usize,
    arguments: &[VmValue],
    limits: RunLimitsV2,
    config: ExploreConfig,
) -> ExploreReport {
    let mut report = ExploreReport::default();
    let mut frontier: VecDeque<Vec<u64>> = VecDeque::from([Vec::new()]);
    let mut visited: HashSet<Vec<u64>> = HashSet::from([Vec::new()]);
    let mut per_run = limits;
    per_run.max_steps = per_run.max_steps.min(config.max_steps);
    while let Some(schedule) = frontier.pop_front() {
        if report.schedules_explored >= config.max_schedules {
            report.truncated = true;
            break;
        }
        let decisions: Rc<RefCell<Vec<(u64, u64)>>> = Rc::new(RefCell::new(Vec::new()));
        let outcome = run_function_v2_with_oracle(
            verified,
            entry,
            arguments,
            per_run,
            schedule.clone(),
            decisions.clone(),
        );
        report.schedules_explored += 1;
        let log = decisions.borrow().clone();
        match outcome {
            Ok(_) => report.completed += 1,
            Err(diag) if diag.code == "E-VM-DEADLOCK" => {
                report.deadlocked.push(DeadlockTrace {
                    decisions: log.iter().map(|(choice, _)| *choice).collect(),
                    blocked: blocked_sites(&diag),
                });
            }
            Err(diag) if diag.code == "E-VM-BUDGET" => report.budget_exhausted += 1,
            Err(_) => report.completed += 1,
        }
        if report.schedules_explored + frontier.len() < config.max_schedules {
            for (depth, entry) in log.iter().enumerate() {
                let (_, arity) = *entry;
                if arity > 1 {
                    for alt in 0..arity {
                        if alt != log[depth].0 {
                            let mut branch: Vec<u64> =
                                log[..depth].iter().map(|(choice, _)| *choice).collect();
                            branch.push(alt);
                            if visited.insert(branch.clone()) {
                                frontier.push_back(branch);
                            }
                        }
                    }
                }
            }
        }
    }
    report
}
