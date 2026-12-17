use super::*;

pub const C0_PROFILE: &str = "c0-safe/0.1";

pub const GO0_PROFILE: &str = "go0/0.1";

pub const C11_PROFILE: &str = "c11/0.2";

pub const GO1_PROFILE: &str = "go1/0.2";

pub const C11_V3_PROFILE: &str = "c11/0.3";

pub const GO1_V3_PROFILE: &str = "go1/0.3";

pub const C23_V4_PROFILE: &str = "c23/0.4";

pub const C11_NATIVE_V5_PROFILE: &str = "c11-native/0.5";

/// Preprocess-only assembly (`FEAT-F-04`, user ruling 2026-12-16): utiny's C
/// preprocessor runs on `.S` sources and the text is assembled downstream.
pub const ASM_CPP_PROFILE: &str = "asm-cpp/0.1";

pub const GO1_27_V4_PROFILE: &str = "go1.27/0.4";

pub const PY3_PROFILE: &str = "py3/0.1";

pub const CPP20_PROFILE: &str = "cpp20/0.1";

pub const RUST2024_PROFILE: &str = "rust2024/0.1";

pub const TARGET: &str = "utiny-vm32-v1";

pub const TARGET_VM64_V2: &str = "utiny-vm64-v2";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IrVersion {
    V1,
    V2,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EntrySignaturePolicy {
    I32Return,
    UnitReturn,
    AnyScalarOrUnit,
    /// `asm-cpp/0.1`: preprocess-only assembly — the program carries no
    /// functions, only verified preprocessed assembly units (user ruling
    /// 2026-12-16). The VM refuses execution (`E-VM-ASM`).
    AsmUnit,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProfileDescriptor {
    pub profile: String,
    pub language_family: String,
    pub target: String,
    pub ir_version: IrVersion,
    pub supports_workspace_manifest: bool,
    pub allow_inserted_lex_spans: bool,
    pub header_extensions: Vec<String>,
    pub source_extensions: Vec<String>,
    pub entry_policy: EntrySignaturePolicy,
    pub supports_stdlib: bool,
    pub supports_parallel_modules: bool,
    pub supports_multi_error_recovery: bool,
}

pub(super) fn profile_catalog() -> &'static RwLock<BTreeMap<String, ProfileDescriptor>> {
    static CATALOG: OnceLock<RwLock<BTreeMap<String, ProfileDescriptor>>> = OnceLock::new();
    CATALOG.get_or_init(|| {
        let mut map = BTreeMap::new();
        for desc in builtin_core_descriptors() {
            map.insert(desc.profile.clone(), desc);
        }
        RwLock::new(map)
    })
}

pub(super) fn builtin_core_descriptors() -> Vec<ProfileDescriptor> {
    vec![
        ProfileDescriptor {
            profile: C0_PROFILE.to_owned(),
            language_family: "c".to_owned(),
            target: TARGET.to_owned(),
            ir_version: IrVersion::V1,
            supports_workspace_manifest: false,
            allow_inserted_lex_spans: false,
            header_extensions: Vec::new(),
            source_extensions: vec![".c0".to_owned(), ".c".to_owned()],
            entry_policy: EntrySignaturePolicy::I32Return,
            supports_stdlib: false,
            supports_parallel_modules: false,
            supports_multi_error_recovery: false,
        },
        ProfileDescriptor {
            profile: GO0_PROFILE.to_owned(),
            language_family: "go".to_owned(),
            target: TARGET.to_owned(),
            ir_version: IrVersion::V1,
            supports_workspace_manifest: false,
            allow_inserted_lex_spans: true,
            header_extensions: Vec::new(),
            source_extensions: vec![".go0".to_owned(), ".go".to_owned()],
            entry_policy: EntrySignaturePolicy::UnitReturn,
            supports_stdlib: false,
            supports_parallel_modules: false,
            supports_multi_error_recovery: false,
        },
        ProfileDescriptor {
            profile: C11_PROFILE.to_owned(),
            language_family: "c".to_owned(),
            target: TARGET_VM64_V2.to_owned(),
            ir_version: IrVersion::V2,
            supports_workspace_manifest: false,
            allow_inserted_lex_spans: false,
            header_extensions: Vec::new(),
            source_extensions: vec![".c".to_owned()],
            entry_policy: EntrySignaturePolicy::I32Return,
            supports_stdlib: false,
            supports_parallel_modules: false,
            supports_multi_error_recovery: true,
        },
        ProfileDescriptor {
            profile: GO1_PROFILE.to_owned(),
            language_family: "go".to_owned(),
            target: TARGET_VM64_V2.to_owned(),
            ir_version: IrVersion::V2,
            supports_workspace_manifest: false,
            allow_inserted_lex_spans: true,
            header_extensions: Vec::new(),
            source_extensions: vec![".go".to_owned()],
            entry_policy: EntrySignaturePolicy::UnitReturn,
            supports_stdlib: false,
            supports_parallel_modules: false,
            supports_multi_error_recovery: true,
        },
        ProfileDescriptor {
            profile: C11_V3_PROFILE.to_owned(),
            language_family: "c".to_owned(),
            target: TARGET_VM64_V2.to_owned(),
            ir_version: IrVersion::V2,
            supports_workspace_manifest: true,
            allow_inserted_lex_spans: false,
            header_extensions: vec![".h".to_owned()],
            source_extensions: vec![".c".to_owned()],
            entry_policy: EntrySignaturePolicy::I32Return,
            supports_stdlib: true,
            supports_parallel_modules: true,
            supports_multi_error_recovery: true,
        },
        ProfileDescriptor {
            profile: GO1_V3_PROFILE.to_owned(),
            language_family: "go".to_owned(),
            target: TARGET_VM64_V2.to_owned(),
            ir_version: IrVersion::V2,
            supports_workspace_manifest: true,
            allow_inserted_lex_spans: true,
            header_extensions: Vec::new(),
            source_extensions: vec![".go".to_owned()],
            entry_policy: EntrySignaturePolicy::UnitReturn,
            supports_stdlib: true,
            supports_parallel_modules: true,
            supports_multi_error_recovery: true,
        },
        ProfileDescriptor {
            profile: C23_V4_PROFILE.to_owned(),
            language_family: "c".to_owned(),
            target: TARGET_VM64_V2.to_owned(),
            ir_version: IrVersion::V2,
            supports_workspace_manifest: true,
            allow_inserted_lex_spans: false,
            header_extensions: vec![".h".to_owned()],
            source_extensions: vec![".c".to_owned()],
            entry_policy: EntrySignaturePolicy::I32Return,
            supports_stdlib: true,
            supports_parallel_modules: true,
            supports_multi_error_recovery: true,
        },
        // GNU C11 dialect: accepts `asm`/`__asm__` inline assembly as opaque
        // IR leaves (user ruling 2026-12-14). The VM refuses to execute asm,
        // the `c11-emit` backend prints it for the downstream native compiler.
        ProfileDescriptor {
            profile: C11_NATIVE_V5_PROFILE.to_owned(),
            language_family: "c".to_owned(),
            target: TARGET_VM64_V2.to_owned(),
            ir_version: IrVersion::V2,
            supports_workspace_manifest: true,
            allow_inserted_lex_spans: false,
            header_extensions: vec![".h".to_owned()],
            source_extensions: vec![".c".to_owned()],
            entry_policy: EntrySignaturePolicy::I32Return,
            supports_stdlib: true,
            supports_parallel_modules: true,
            supports_multi_error_recovery: true,
        },
        ProfileDescriptor {
            profile: GO1_27_V4_PROFILE.to_owned(),
            language_family: "go".to_owned(),
            target: TARGET_VM64_V2.to_owned(),
            ir_version: IrVersion::V2,
            supports_workspace_manifest: true,
            allow_inserted_lex_spans: true,
            header_extensions: Vec::new(),
            source_extensions: vec![".go".to_owned()],
            entry_policy: EntrySignaturePolicy::UnitReturn,
            supports_stdlib: true,
            supports_parallel_modules: true,
            supports_multi_error_recovery: true,
        },
        // Preprocess-only assembly (`asm-cpp/0.1`, user ruling 2026-12-16):
        // utiny's C preprocessor handles `#include`/`#define`/macro expansion
        // for `.S` sources and the verified text is handed to the downstream
        // assembler through the `asm-emit` backend. The mid end never sees
        // assembly (it cannot be lowered to IR) and a plain `.s` is refused.
        ProfileDescriptor {
            profile: ASM_CPP_PROFILE.to_owned(),
            language_family: "asm".to_owned(),
            target: TARGET_VM64_V2.to_owned(),
            ir_version: IrVersion::V2,
            supports_workspace_manifest: true,
            allow_inserted_lex_spans: false,
            // Quoted includes of assembly fragments (`verify_cpu.S`, `.inc`)
            // resolve includer-dir-first only when captured like `.h` headers.
            header_extensions: vec![".h".to_owned(), ".S".to_owned(), ".inc".to_owned()],
            source_extensions: vec![".S".to_owned()],
            entry_policy: EntrySignaturePolicy::AsmUnit,
            supports_stdlib: false,
            supports_parallel_modules: false,
            supports_multi_error_recovery: true,
        },
    ]
}

pub fn register_profile_descriptor(desc: ProfileDescriptor) {
    if let Ok(mut guard) = profile_catalog().write() {
        guard.insert(desc.profile.clone(), desc);
    }
}

pub fn lookup_profile(profile: &str) -> Option<ProfileDescriptor> {
    profile_catalog()
        .read()
        .ok()
        .and_then(|guard| guard.get(profile).cloned())
}

pub fn all_registered_profiles() -> Vec<ProfileDescriptor> {
    profile_catalog()
        .read()
        .map(|guard| guard.values().cloned().collect())
        .unwrap_or_default()
}

pub fn is_v2_profile(profile: &str) -> bool {
    lookup_profile(profile).is_some_and(|d| d.ir_version == IrVersion::V2)
}

pub fn is_v3_profile(profile: &str) -> bool {
    lookup_profile(profile).is_some_and(|d| d.supports_workspace_manifest)
}

pub fn is_c11_profile(profile: &str) -> bool {
    matches!(
        profile,
        C11_PROFILE | C11_V3_PROFILE | C23_V4_PROFILE | C11_NATIVE_V5_PROFILE
    )
}

pub fn is_c23_profile(profile: &str) -> bool {
    profile == C23_V4_PROFILE
}

pub fn is_go1_profile(profile: &str) -> bool {
    matches!(profile, GO1_PROFILE | GO1_V3_PROFILE | GO1_27_V4_PROFILE)
}

pub fn is_go127_profile(profile: &str) -> bool {
    profile == GO1_27_V4_PROFILE
}
