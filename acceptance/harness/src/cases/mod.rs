//! Case registry: the ordered list of acceptance groups the harness runs.

pub mod determinism;
pub mod diagnostics;
pub mod functional;
pub mod robustness;
pub mod security;

use crate::env::Context;
use crate::verdict::Verdict;

/// One named group of acceptance cases.
pub struct Group {
    pub name: &'static str,
    pub dimension: &'static str,
    pub run: fn(&Context) -> Vec<Verdict>,
}

/// Every group, in report order.
pub fn groups() -> Vec<Group> {
    vec![
        Group {
            name: "functional",
            dimension: "功能正确性",
            run: functional::run,
        },
        Group {
            name: "diagnostics",
            dimension: "诊断契约与退出码",
            run: diagnostics::run,
        },
        Group {
            name: "determinism",
            dimension: "确定性与缓存",
            run: determinism::run,
        },
        Group {
            name: "security",
            dimension: "安全与信任边界",
            run: security::run,
        },
        Group {
            name: "robustness",
            dimension: "性能基线与健壮性",
            run: robustness::run,
        },
    ]
}

/// Runs every group, or only those whose name appears in `selected`.
pub fn run_all(context: &Context, selected: &[String]) -> Vec<(String, String, Vec<Verdict>)> {
    let mut results = Vec::new();
    for group in groups() {
        if !selected.is_empty() && !selected.iter().any(|name| name == group.name) {
            continue;
        }
        let verdicts = (group.run)(context);
        results.push((group.name.to_owned(), group.dimension.to_owned(), verdicts));
    }
    results
}
