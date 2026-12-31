//! Composition root of the built-in frontends (`SPEC-SPI-001`, `ADR-019`).
//!
//! Every path this crate has always exported resolves here: the language
//! frontends and the SPI live in their own crates and are re-exported
//! unchanged; [`registry`] stays.

pub use utiny_bridge_cpp as cpp20;
pub use utiny_bridge_go as go1;
pub use utiny_bridge_python as py3;
pub use utiny_bridge_rust as rust2024;
pub use utiny_frontend_c::{c_v2, preproc};
pub use utiny_frontend_spi::{graph, profiles, spi};

/// Thread-safe `FrontendRegistry`: registers the 5 canonical languages (`c`,
/// `cpp`, `go`, `python`, `rust`) with zero global mutable `RwLock` state, and
/// resolves legacy versioned profile aliases under Strategy A compatibility.
pub mod registry {
    use std::collections::BTreeMap;
    use std::fmt;
    use std::sync::{Arc, OnceLock};

    use utiny_base::diagnostic::{Diagnostic, DiagnosticResult};
    use utiny_base::diagnostic_explain::ExplainRule;
    use utiny_base::workspace_model::ProfileDescriptor;

    pub use utiny_bridge_cpp::{Cpp20Frontend, CppBridgeFrontend, CppFrontend};
    pub use utiny_bridge_go::{
        Go1V2Frontend, Go1V3Frontend, Go127V4Frontend, GoBridgeFrontend, GoFrontend,
    };
    pub use utiny_bridge_python::{Py3Frontend, PythonBridgeFrontend, PythonFrontend};
    pub use utiny_bridge_rust::{Rust2024Frontend, RustBridgeFrontend, RustFrontend};
    pub use utiny_frontend_c::adapters::{
        C11NativeFrontend, C11V2Frontend, C11V3Frontend, C23V4Frontend, CFrontend,
    };
    use utiny_frontend_spi::profiles::{GO1_PROFILE, canonical_profile};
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
            self.frontends.get(profile).or_else(|| {
                let (canon, _) = canonical_profile(profile);
                self.frontends.get(canon)
            })
        }

        pub fn lookup_descriptor(&self, profile: &str) -> Option<ProfileDescriptor> {
            let mut desc = self.get(profile)?.descriptor();
            if profile == GO1_PROFILE {
                desc.supports_workspace_manifest = false;
                desc.supports_stdlib = false;
                desc.supports_parallel_modules = false;
                desc.header_extensions.clear();
            }
            Some(desc)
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

        /// Returns a fresh owned registry populated with the 5 canonical built-in languages.
        pub fn builtin_copy() -> Self {
            let mut reg = FrontendRegistry::new();
            let builtins: Vec<Arc<dyn LanguageFrontend>> = vec![
                Arc::new(CFrontend),
                Arc::new(CppBridgeFrontend),
                Arc::new(GoBridgeFrontend),
                Arc::new(PythonBridgeFrontend),
                Arc::new(RustBridgeFrontend),
            ];
            for frontend in builtins {
                reg.register(frontend)
                    .expect("built-in languages must have unique identifiers");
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
}
