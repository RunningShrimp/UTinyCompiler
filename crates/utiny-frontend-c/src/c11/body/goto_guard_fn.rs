//! Forward-`goto` guard snapshots: a jump out of a shadowing block must
//! carry the outer state that the block's scope exit would restore, and the
//! labeled statement keeps a guard only when every reaching path has it.

use super::predicate_label_fn::LabelMergeCtx;
use super::predicate_path_fn::PathFacts;
use super::shadow_save_fn::ShadowLocalRef;
use super::*;

#[derive(Clone)]
pub(super) struct GotoEdgeSnap {
    pub(super) snap: InitSnap,
    pub(super) guards: Vec<BTreeMap<String, Vec<String>>>,
    pub(super) path_facts: PathFacts,
    pub(super) depth: usize,
    pub(super) locals: Vec<BTreeMap<String, ShadowLocalRef>>,
    pub(super) shadow_saves: Vec<BTreeMap<String, ShadowSave>>,
}

impl<'a> BodyLowerer<'a, '_, '_> {
    pub(super) fn snapshot_goto_edge(&self) -> GotoEdgeSnap {
        let locals = self
            .scopes
            .iter()
            .map(|sc| {
                sc.iter()
                    .map(|(name, loc)| {
                        (
                            name.clone(),
                            ShadowLocalRef {
                                name: name.clone(),
                                declaration: loc.declaration.clone(),
                                write_count: loc.write_count,
                                init: loc.init,
                            },
                        )
                    })
                    .collect()
            })
            .collect();
        GotoEdgeSnap {
            snap: self.snapshot_inits(),
            guards: self.snapshot_guards(),
            path_facts: self.snapshot_path_facts(),
            depth: self.scopes.len(),
            locals,
            shadow_saves: self.shadow_saves.clone(),
        }
    }

    fn edge_guards_at_depth(
        &self,
        edge: &GotoEdgeSnap,
        target_depth: usize,
    ) -> Vec<BTreeMap<String, Vec<String>>> {
        let mut guards: Vec<BTreeMap<String, Vec<String>>> =
            edge.guards.iter().take(target_depth).cloned().collect();
        while guards.len() < target_depth {
            guards.push(BTreeMap::new());
        }
        if edge.depth <= target_depth {
            return guards;
        }
        let escaped = self.escaped_names();
        for layer in (target_depth..edge.depth).rev() {
            let Some(saves) = edge.shadow_saves.get(layer) else {
                continue;
            };
            for name in saves.keys() {
                for map in &mut guards {
                    for list in map.values_mut() {
                        list.retain(|g| !guard_mentions(g, name));
                    }
                }
            }
            let active = &edge.locals[..layer.min(edge.locals.len())];
            for save in saves.values() {
                if !edge_ref_unchanged(&save.outer, active, &escaped, &self.addressed) {
                    continue;
                }
                for g in &save.guards {
                    if g.cond_unresolved
                        || escaped.blocks_guard(&g.guard)
                        || !g
                            .cond_locals
                            .iter()
                            .all(|r| edge_ref_unchanged(r, active, &escaped, &self.addressed))
                    {
                        continue;
                    }
                    if self.addressed.contains(&g.local_name)
                        || escaped.contains_name(&g.local_name)
                    {
                        continue;
                    }
                    let Some(snapshot) = &edge.locals.get(..target_depth) else {
                        continue;
                    };
                    let Some((scope_idx, loc)) = edge_local(snapshot, &g.local_name) else {
                        continue;
                    };
                    if loc.declaration != g.local_decl
                        || loc.write_count != g.local_write_count
                        || loc.init != g.local_init
                    {
                        continue;
                    }
                    let list = guards[scope_idx].entry(g.local_name.clone()).or_default();
                    if !list.iter().any(|x| x == &g.guard) {
                        list.push(g.guard.clone());
                    }
                }
            }
        }
        guards
    }

    pub(super) fn merge_label_inits(
        &mut self,
        edges: &[GotoEdgeSnap],
        include_fall_through: bool,
        branch_span: &Range<usize>,
        fallthrough_facts: Option<PathFacts>,
    ) {
        let target_depth = self.scopes.len();
        let mut guard_paths = Vec::new();
        let mut path_facts = Vec::new();
        let mut snaps = Vec::with_capacity(edges.len());
        if include_fall_through {
            guard_paths.push(self.snapshot_guards());
            path_facts.push(fallthrough_facts.unwrap_or_default());
        }
        for edge in edges {
            guard_paths.push(self.aligned_edge_guards(edge, target_depth));
            path_facts.push(edge.path_facts.clone());
            snaps.push(self.aligned_edge_init_snap(edge));
        }
        let label_ctx = self.predicate_paths_enabled.then(|| LabelMergeCtx {
            facts: &path_facts,
            guards: &guard_paths,
        });
        self.merge_break_inits(
            &snaps,
            include_fall_through,
            branch_span,
            true,
            &[],
            label_ctx.as_ref(),
        );
        if guard_paths.is_empty() {
            return;
        }
        let escaped = self.escaped_names();
        for (idx, sc) in self.scopes.iter_mut().enumerate() {
            for (name, loc) in sc.iter_mut() {
                if loc.init != InitState::MaybeInit {
                    continue;
                }
                let mut common: Option<Vec<String>> = None;
                for path in &guard_paths {
                    let list = path
                        .get(idx)
                        .and_then(|m| m.get(name))
                        .cloned()
                        .unwrap_or_default();
                    common = Some(match common {
                        None => list,
                        Some(prev) => prev.into_iter().filter(|g| list.contains(g)).collect(),
                    });
                    if common.as_ref().is_some_and(|c| c.is_empty()) {
                        break;
                    }
                }
                for g in common.unwrap_or_default() {
                    if !escaped.blocks_guard(&g) && !loc.init_guard.iter().any(|x| x == &g) {
                        loc.init_guard.push(g);
                    }
                }
            }
        }
    }

    /// The edge snapshot entry belonging to this exact binding identity
    /// (declaration span), not merely the same name in a sibling scope.
    fn edge_binding_state(
        edge: &GotoEdgeSnap,
        name: &str,
        declaration: &Range<usize>,
    ) -> Option<InitSnapEntry> {
        for (layer, locals) in edge.locals.iter().enumerate().rev() {
            let Some(r) = locals.get(name) else {
                continue;
            };
            if r.declaration != *declaration {
                continue;
            }
            return edge.snap.get(layer).and_then(|m| m.get(name)).copied();
        }
        None
    }

    /// Aligns an edge's init snapshots to the target label's current scope
    /// bindings by declaration identity. A binding the edge could not see
    /// (jumping into its block past the declaration) is Uninitialized on
    /// that path; static/global locals and parameters stay initialized.
    fn aligned_edge_init_snap(&self, edge: &GotoEdgeSnap) -> InitSnap {
        let mut out = Vec::with_capacity(self.scopes.len());
        for sc in &self.scopes {
            let mut map = BTreeMap::new();
            for (name, loc) in sc {
                let state = Self::edge_binding_state(edge, name, &loc.declaration)
                    .or_else(|| {
                        (loc.is_static_or_global || loc.is_param).then_some((
                            loc.init,
                            loc.definitely_null,
                            loc.value_fact,
                        ))
                    })
                    .unwrap_or((InitState::Uninitialized, false, ValueFact::Unknown));
                map.insert(name.clone(), state);
            }
            out.push(map);
        }
        out
    }

    /// Drops guard facts attached to a same-named sibling-scope binding the
    /// target label cannot see.
    fn aligned_edge_guards(
        &self,
        edge: &GotoEdgeSnap,
        target_depth: usize,
    ) -> Vec<BTreeMap<String, Vec<String>>> {
        let mut guards = self.edge_guards_at_depth(edge, target_depth);
        for (idx, sc) in self.scopes.iter().enumerate() {
            let Some(map) = guards.get_mut(idx) else {
                continue;
            };
            map.retain(|name, _| {
                sc.get(name).is_some_and(|loc| {
                    edge.locals
                        .get(idx)
                        .and_then(|m| m.get(name))
                        .is_some_and(|r| r.declaration == loc.declaration)
                })
            });
        }
        guards
    }
}

fn edge_local<'a>(
    refs: &'a [BTreeMap<String, ShadowLocalRef>],
    name: &str,
) -> Option<(usize, &'a ShadowLocalRef)> {
    refs.iter()
        .enumerate()
        .rev()
        .find_map(|(idx, map)| map.get(name).map(|r| (idx, r)))
}

fn edge_ref_unchanged(
    r: &ShadowLocalRef,
    refs: &[BTreeMap<String, ShadowLocalRef>],
    escaped: &GuardEscapes,
    addressed: &BTreeSet<String>,
) -> bool {
    if addressed.contains(&r.name) || escaped.contains_name(&r.name) {
        return false;
    }
    edge_local(refs, &r.name).is_some_and(|(_, loc)| {
        loc.declaration == r.declaration && loc.write_count == r.write_count && loc.init == r.init
    })
}
