//! One compilation unit: the Early Cutoff lookup, the SPI compile call and the
//! verification that turns a `FrontendUnitOutput` into a `UnitOutcome`.

use std::collections::BTreeMap;

use utiny_base::diagnostic::DiagnosticLimits;
use utiny_base::diagnostic_bag::DiagnosticBag;
use utiny_base::source::Snapshot;
use utiny_base::workspace_model::{ModuleSnapshot, WorkspaceSnapshot};
use utiny_frontends::facts::AnalysisFacts;
use utiny_frontends::spi::{
    FrontendUnitOutput, UnitCacheInput, UnitCompileContext, UnitCompiler as SpiUnitCompiler,
};
use utiny_ir::v2::{VerifiedModuleIrV2, verify_module_ir_v2};

use crate::cache::{Cache, CacheMode};

pub(super) struct UnitOutcome {
    pub(super) module_id: String,
    pub(super) source_digest: String,
    pub(super) interface_digest: String,
    pub(super) vmod: Option<VerifiedModuleIrV2>,
    pub(super) facts: AnalysisFacts,
    pub(super) diagnostics: DiagnosticBag,
    pub(super) hit: bool,
    pub(super) reason: &'static str,
}

/// The shared state one wave hands to its workers; everything here is
/// read-only, so the workers share it without locks.
pub(super) struct UnitCompiler<'a> {
    pub(super) unit_compiler: &'a dyn SpiUnitCompiler,
    pub(super) ws: &'a WorkspaceSnapshot,
    pub(super) snapshot: &'a Snapshot,
    pub(super) profile: &'a str,
    pub(super) target: &'a str,
    pub(super) limits: DiagnosticLimits,
    pub(super) collect_facts: bool,
    pub(super) shared_cache: &'a Cache,
    pub(super) mode: CacheMode,
    pub(super) units_by_id: &'a BTreeMap<String, ModuleSnapshot>,
    pub(super) module_deps: &'a BTreeMap<String, Vec<String>>,
    pub(super) dep_interfaces: &'a BTreeMap<String, String>,
    pub(super) dep_exports: &'a BTreeMap<String, VerifiedModuleIrV2>,
}

impl UnitCompiler<'_> {
    /// Looks the unit up, builds its Early Cutoff key and returns the cached
    /// module when one valid entry exists; otherwise compiles it fresh.
    pub(super) fn compile_one(&self, mid: String) -> UnitOutcome {
        let Some(mod_snap) = self.units_by_id.get(&mid) else {
            return UnitOutcome {
                module_id: mid,
                source_digest: String::new(),
                interface_digest: String::new(),
                vmod: None,
                facts: AnalysisFacts::default(),
                diagnostics: DiagnosticBag::new(self.limits),
                hit: false,
                reason: "missing_unit",
            };
        };

        // Filter direct dependency interfaces for this unit's Early Cutoff key
        let mut my_dep_ifaces = BTreeMap::new();
        if let Some(deps) = self.module_deps.get(&mid) {
            for dep_id in deps {
                if let Some(iface) = self.dep_interfaces.get(dep_id) {
                    my_dep_ifaces.insert(dep_id.clone(), iface.clone());
                }
            }
        }

        let key_input = match self
            .unit_compiler
            .prepare_unit_key(self.ws, mod_snap, &my_dep_ifaces)
        {
            Ok(k) => k,
            Err(bag) => {
                return UnitOutcome {
                    module_id: mid,
                    source_digest: String::new(),
                    interface_digest: String::new(),
                    vmod: None,
                    facts: AnalysisFacts::default(),
                    diagnostics: bag,
                    hit: false,
                    reason: "prepare_error",
                };
            }
        };

        let mod_key = self.shared_cache.v3_module_key(
            self.profile,
            self.target,
            &mod_snap.module_id,
            &key_input.cache_key_material,
        );

        if self.mode == CacheMode::Default && !self.collect_facts {
            if let Some((vmod, cached_warnings, reason)) =
                self.shared_cache.load_v3_module(&mod_key)
            {
                let iface = vmod.module().interface_digest.clone();
                let mut cached_bag = DiagnosticBag::new(self.limits);
                for w in cached_warnings {
                    cached_bag.push(w);
                }
                return UnitOutcome {
                    module_id: mid,
                    source_digest: key_input.source_digest,
                    interface_digest: iface,
                    vmod: Some(vmod),
                    facts: AnalysisFacts::default(),
                    diagnostics: cached_bag,
                    hit: true,
                    reason,
                };
            }
        }

        let ctx = UnitCompileContext {
            workspace: self.ws,
            module: mod_snap,
            target: self.target,
            snapshot_id: &self.snapshot.id,
            dep_interfaces: &my_dep_ifaces,
            dep_exports: self.dep_exports,
            collect_facts: self.collect_facts,
            limits: self.limits,
        };
        let out = self.unit_compiler.compile_unit(&ctx);
        self.finish_outcome(mid, key_input, mod_key, out)
    }

    /// Verifies the module IR, stores a successful v3 entry and packages the
    /// SPI output into the canonical per-unit record.
    fn finish_outcome(
        &self,
        mid: String,
        key_input: UnitCacheInput,
        mod_key: String,
        out: FrontendUnitOutput,
    ) -> UnitOutcome {
        let mut unit_bag = out.diagnostics;
        let mut vmod_opt = None;
        if !unit_bag.has_errors() {
            if let Some(mod_ir) = out.module_ir {
                match verify_module_ir_v2(mod_ir) {
                    Ok(vm) => {
                        if self.mode == CacheMode::Default {
                            let warnings: Vec<_> = unit_bag
                                .items()
                                .iter()
                                .filter(|d| d.is_warning())
                                .cloned()
                                .collect();
                            self.shared_cache.store_v3_module(&mod_key, &vm, &warnings);
                        }
                        vmod_opt = Some(vm);
                    }
                    Err(diag) => {
                        unit_bag.push_boxed(diag);
                    }
                }
            }
        }

        let iface = vmod_opt
            .as_ref()
            .map(|m| m.module().interface_digest.clone())
            .unwrap_or(out.interface_digest);

        UnitOutcome {
            module_id: mid,
            source_digest: if out.source_digest.is_empty() {
                key_input.source_digest
            } else {
                out.source_digest
            },
            interface_digest: iface,
            vmod: vmod_opt,
            facts: out.facts,
            diagnostics: unit_bag,
            hit: false,
            reason: if self.mode == CacheMode::Full {
                "forced_full"
            } else {
                "new_key"
            },
        }
    }
}
