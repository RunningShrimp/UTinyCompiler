//! Thread-safe `FrontendRegistry`: the built-in frontends registered by profile
//! with zero global mutable `RwLock` state.

use std::collections::BTreeMap;
use std::fmt;
use std::sync::{Arc, OnceLock};

use utiny_base::diagnostic::{Diagnostic, DiagnosticResult};
use utiny_base::diagnostic_explain::ExplainRule;
use utiny_base::workspace_model::ProfileDescriptor;

pub use utiny_frontend_c::adapters::{
    C11NativeFrontend, C11V2Frontend, C11V3Frontend, C23V4Frontend,
};
pub use utiny_frontend_go::adapters::{Go1V2Frontend, Go1V3Frontend, Go127V4Frontend};
use utiny_frontend_spi::spi::LanguageFrontend;

pub struct FrontendRegistry {
    frontends: BTreeMap<String, Arc<dyn LanguageFrontend>>,
}

impl Default for FrontendRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Debug for FrontendRegistry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let keys: Vec<&str> = self.frontends.keys().map(String::as_str).collect();
        f.debug_struct("FrontendRegistry")
            .field("profiles", &keys)
            .finish()
    }
}

impl FrontendRegistry {
    pub fn new() -> Self {
        Self {
            frontends: BTreeMap::new(),
        }
    }

    pub fn register(&mut self, frontend: Arc<dyn LanguageFrontend>) -> DiagnosticResult<()> {
        let desc = frontend.descriptor();
        if self.frontends.contains_key(&desc.profile) {
            return Err(Diagnostic::project_config(
                "E-SPI-DUPLICATE-PROFILE",
                format!("language profile is already registered: {}", desc.profile),
                "register each language profile with a unique profile identifier",
            ));
        }
        self.frontends.insert(desc.profile, frontend);
        Ok(())
    }

    pub fn get(&self, profile: &str) -> Option<&Arc<dyn LanguageFrontend>> {
        self.frontends.get(profile)
    }

    pub fn lookup_descriptor(&self, profile: &str) -> Option<ProfileDescriptor> {
        self.frontends.get(profile).map(|f| f.descriptor())
    }

    pub fn profiles(&self) -> Vec<&str> {
        self.frontends.keys().map(String::as_str).collect()
    }

    pub fn all_explain_rules(&self) -> Vec<ExplainRule> {
        let mut by_id: BTreeMap<String, ExplainRule> = BTreeMap::new();
        for frontend in self.frontends.values() {
            for rule in frontend.explain_rules() {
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

    /// Returns a fresh owned registry populated with all built-in frontends.
    pub fn builtin_copy() -> Self {
        let mut reg = FrontendRegistry::new();
        let builtins: Vec<Arc<dyn LanguageFrontend>> = vec![
            Arc::new(C11V2Frontend),
            Arc::new(Go1V2Frontend),
            Arc::new(C11V3Frontend),
            Arc::new(Go1V3Frontend),
            Arc::new(C23V4Frontend),
            Arc::new(C11NativeFrontend),
            Arc::new(Go127V4Frontend),
            Arc::new(utiny_frontend_python::Py3Frontend),
            Arc::new(utiny_frontend_cpp::Cpp20Frontend),
            Arc::new(utiny_frontend_rust::Rust2024Frontend),
        ];
        for frontend in builtins {
            reg.register(frontend)
                .expect("built-in profiles must have unique identifiers");
        }
        reg
    }

    pub fn builtin() -> &'static Self {
        static BUILTIN: OnceLock<FrontendRegistry> = OnceLock::new();
        BUILTIN.get_or_init(Self::builtin_copy)
    }
}

pub fn ensure_builtin_registered() {
    let _ = FrontendRegistry::builtin();
}
