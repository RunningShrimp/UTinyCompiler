//! Canonical compilation units: one unit per file, or one per module.

use std::collections::{BTreeMap, BTreeSet};

use utiny_base::diagnostic::Diagnostic;
use utiny_base::diagnostic_bag::DiagnosticBag;
use utiny_base::workspace_model::{ModuleSnapshot, WorkspaceSnapshot};
use utiny_frontends::graph::{find_cycles, topo_layers_deps_first};
use utiny_frontends::spi::{FrontendDependencyGraph, LanguageFrontend, UnitGranularity};

pub(super) type UnitSchedule = (
    BTreeMap<String, ModuleSnapshot>,
    Vec<Vec<String>>,
    BTreeMap<String, Vec<String>>,
);

/// Builds the unit table and its dependency waves. A cycle in the module graph
/// is reported into `total_bag` and yields `None` (the caller stops there).
pub(super) fn build_unit_schedule(
    frontend: &dyn LanguageFrontend,
    ws: &WorkspaceSnapshot,
    dep_graph: FrontendDependencyGraph,
    total_bag: &mut DiagnosticBag,
) -> Option<UnitSchedule> {
    // Build canonical compilation units according to frontend granularity (`PerModule` vs `PerFile`)
    match frontend.unit_granularity() {
        UnitGranularity::PerFile => Some(per_file_schedule(ws)),
        UnitGranularity::PerModule => per_module_schedule(ws, dep_graph, total_bag),
    }
}

fn per_file_schedule(ws: &WorkspaceSnapshot) -> UnitSchedule {
    let mut map = BTreeMap::new();
    let mut wave = Vec::new();
    for f in &ws.snapshot.files {
        let mut inc_dirs = ws.include_dirs.clone();
        let mut defines = ws.defines.clone();
        let parent = ws
            .modules
            .iter()
            .find(|m| m.files.contains(&f.logical_path));
        if let Some(parent) = parent {
            inc_dirs.extend(parent.include_dirs.iter().cloned());
            defines.extend(parent.defines.clone());
        }
        map.insert(
            f.logical_path.clone(),
            ModuleSnapshot {
                module_id: f.logical_path.clone(),
                language_profile: parent
                    .map(|m| m.language_profile.clone())
                    .unwrap_or_default(),
                dir: None,
                files: vec![f.logical_path.clone()],
                include_dirs: inc_dirs,
                defines,
            },
        );
        wave.push(f.logical_path.clone());
    }
    wave.sort();
    let waves = if wave.is_empty() {
        Vec::new()
    } else {
        vec![wave]
    };
    (map, waves, BTreeMap::new())
}

fn per_module_schedule(
    ws: &WorkspaceSnapshot,
    dep_graph: FrontendDependencyGraph,
    total_bag: &mut DiagnosticBag,
) -> Option<UnitSchedule> {
    let mut map = BTreeMap::new();
    let mut mod_nodes = BTreeSet::new();
    for m in &ws.modules {
        mod_nodes.insert(m.module_id.clone());
        map.insert(m.module_id.clone(), m.clone());
    }
    let cycles = find_cycles(&mod_nodes, &dep_graph.module_deps);
    if !cycles.is_empty() {
        for cyc in &cycles {
            let mut diag = Diagnostic::project_config(
                "E-DEP-CYCLE",
                format!("circular module dependency detected: {}", cyc.join(" -> ")),
                "break the circular import between the listed modules",
            );
            diag.stage = "import".to_owned();
            diag.anchor = Some(format!("cycle:{}", cyc.join("->")));
            total_bag.push_boxed(diag);
        }
        return None;
    }
    let layers = topo_layers_deps_first(&mod_nodes, &dep_graph.module_deps);
    Some((map, layers, dep_graph.module_deps))
}
