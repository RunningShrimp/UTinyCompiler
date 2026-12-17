//! Thread-safe `BackendRegistry` for downstream `CodegenBackend` SPI
//! (`SPEC-NATIVE-001` AC-NATIVE-01).

use std::collections::BTreeMap;
use std::fmt;
use std::sync::{Arc, OnceLock};

use utiny_core::diagnostic::DiagnosticResult;
use utiny_core::diagnostic_explain::ExplainRule;

use crate::asm_emit::AsmEmitBackend;
use crate::c11::C11EmitBackend;
use crate::llvm_ir::LlvmIrBackend;
use crate::spi::{CodegenBackend, native_config_error};

pub struct BackendRegistry {
    backends: BTreeMap<String, Arc<dyn CodegenBackend>>,
}

impl Default for BackendRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Debug for BackendRegistry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let keys: Vec<&str> = self.backends.keys().map(String::as_str).collect();
        f.debug_struct("BackendRegistry")
            .field("backends", &keys)
            .finish()
    }
}

impl BackendRegistry {
    pub fn new() -> Self {
        Self {
            backends: BTreeMap::new(),
        }
    }

    pub fn register(&mut self, backend: Arc<dyn CodegenBackend>) -> DiagnosticResult<()> {
        let id = backend.descriptor().backend_id;
        if self.backends.contains_key(id) {
            return Err(native_config_error(
                "E-NATIVE-DUPLICATE-BACKEND",
                format!("code generation backend is already registered: {id}"),
                "register each code generation backend with a unique backend identifier",
            ));
        }
        self.backends.insert(id.to_owned(), backend);
        Ok(())
    }

    pub fn get(&self, backend_id: &str) -> DiagnosticResult<&Arc<dyn CodegenBackend>> {
        self.backends.get(backend_id).ok_or_else(|| {
            native_config_error(
                "E-NATIVE-BACKEND-UNKNOWN",
                format!("unknown code generation backend: {backend_id}"),
                "select a registered backend (`llvm-ir`, `c11-emit` or `asm-emit`) or check --backend spelling",
            )
        })
    }

    pub fn backends(&self) -> Vec<&str> {
        self.backends.keys().map(String::as_str).collect()
    }

    pub fn all_explain_rules(&self) -> Vec<ExplainRule> {
        let mut by_id: BTreeMap<String, ExplainRule> = BTreeMap::new();
        for backend in self.backends.values() {
            for rule in backend.explain_rules() {
                by_id
                    .entry(rule.explain_id.clone())
                    .and_modify(|existing| {
                        for p in &rule.applicable_profiles {
                            if !existing.applicable_profiles.contains(p) {
                                existing.applicable_profiles.push(p.clone());
                            }
                        }
                        existing.applicable_profiles.sort();
                    })
                    .or_insert(rule);
            }
        }
        by_id.into_values().collect()
    }

    pub fn builtin() -> &'static Self {
        static BUILTIN: OnceLock<BackendRegistry> = OnceLock::new();
        BUILTIN.get_or_init(|| {
            let mut reg = BackendRegistry::new();
            reg.register(Arc::new(LlvmIrBackend))
                .expect("built-in backends must have unique identifiers");
            reg.register(Arc::new(C11EmitBackend))
                .expect("built-in backends must have unique identifiers");
            reg.register(Arc::new(AsmEmitBackend))
                .expect("built-in backends must have unique identifiers");
            reg
        })
    }
}

pub fn ensure_builtin_registered() {
    let _ = BackendRegistry::builtin();
}
