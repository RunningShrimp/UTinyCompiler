//! Canonical 5-language identifiers, legacy profile alias normalization, and
//! pure profile descriptors (zero global `RwLock`).

use utiny_base::workspace_model::{
    EntrySignaturePolicy, IrVersion, ProfileDescriptor, TARGET_NATIVE,
};

pub const LANG_C: &str = "c";
pub const LANG_CPP: &str = "cpp";
pub const LANG_GO: &str = "go";
pub const LANG_PYTHON: &str = "python";
pub const LANG_RUST: &str = "rust";

pub const BUILTIN_LANGUAGES: [&str; 5] = [LANG_C, LANG_CPP, LANG_GO, LANG_PYTHON, LANG_RUST];

// Legacy versioned profile IDs kept as aliases under Strategy A compatibility.
pub const C11_PROFILE: &str = "c11/0.2";
pub const GO1_PROFILE: &str = "go1/0.2";
pub const C11_V3_PROFILE: &str = "c11/0.3";
pub const GO1_V3_PROFILE: &str = "go1/0.3";
pub const C23_V4_PROFILE: &str = "c23/0.4";
pub const C11_NATIVE_V5_PROFILE: &str = "c11-native/0.5";
pub const GO1_27_V4_PROFILE: &str = "go1.27/0.4";
pub const PY3_PROFILE: &str = "py3/0.1";
pub const CPP20_PROFILE: &str = "cpp20/0.1";
pub const RUST2024_PROFILE: &str = "rust2024/0.1";

pub const BUILTIN_PROFILES: [&str; 10] = [
    C11_PROFILE,
    GO1_PROFILE,
    C11_V3_PROFILE,
    GO1_V3_PROFILE,
    C23_V4_PROFILE,
    C11_NATIVE_V5_PROFILE,
    GO1_27_V4_PROFILE,
    PY3_PROFILE,
    CPP20_PROFILE,
    RUST2024_PROFILE,
];

/// Normalizes a canonical language ID or legacy versioned profile into
/// `(canonical_language, implied_standard)`.
pub fn canonical_profile(profile: &str) -> (&str, Option<&'static str>) {
    match profile {
        LANG_C | C11_PROFILE | C11_V3_PROFILE => (LANG_C, Some("c11")),
        C23_V4_PROFILE => (LANG_C, Some("c23")),
        C11_NATIVE_V5_PROFILE => (LANG_C, Some("gnu11")),
        LANG_CPP | CPP20_PROFILE => (LANG_CPP, Some("c++20")),
        LANG_GO | GO1_PROFILE | GO1_V3_PROFILE => (LANG_GO, Some("go1.22")),
        GO1_27_V4_PROFILE => (LANG_GO, Some("go1.27")),
        LANG_PYTHON | PY3_PROFILE => (LANG_PYTHON, Some("py3.12")),
        LANG_RUST | RUST2024_PROFILE => (LANG_RUST, Some("2024")),
        other => (other, None),
    }
}

pub fn is_builtin_profile(profile: &str) -> bool {
    let (canon, _) = canonical_profile(profile);
    BUILTIN_LANGUAGES.contains(&canon)
}

pub fn builtin_descriptor(profile: &str) -> Option<ProfileDescriptor> {
    let (canon, _) = canonical_profile(profile);
    let legacy_02 = matches!(profile, C11_PROFILE | GO1_PROFILE);
    match canon {
        LANG_C => Some(ProfileDescriptor {
            profile: LANG_C.to_owned(),
            language_family: LANG_C.to_owned(),
            target: TARGET_NATIVE.to_owned(),
            ir_version: IrVersion::V2,
            supports_workspace_manifest: !legacy_02,
            allow_inserted_lex_spans: false,
            header_extensions: if legacy_02 {
                Vec::new()
            } else {
                vec![".h".to_owned()]
            },
            source_extensions: vec![".c".to_owned()],
            entry_policy: EntrySignaturePolicy::I32Return,
            supports_stdlib: !legacy_02,
            supports_parallel_modules: !legacy_02,
            supports_multi_error_recovery: true,
        }),
        LANG_GO => Some(ProfileDescriptor {
            profile: LANG_GO.to_owned(),
            language_family: LANG_GO.to_owned(),
            target: TARGET_NATIVE.to_owned(),
            ir_version: IrVersion::V2,
            supports_workspace_manifest: !legacy_02,
            allow_inserted_lex_spans: true,
            header_extensions: Vec::new(),
            source_extensions: vec![".go".to_owned()],
            entry_policy: EntrySignaturePolicy::UnitReturn,
            supports_stdlib: !legacy_02,
            supports_parallel_modules: !legacy_02,
            supports_multi_error_recovery: true,
        }),
        LANG_PYTHON => Some(ProfileDescriptor {
            profile: LANG_PYTHON.to_owned(),
            language_family: LANG_PYTHON.to_owned(),
            target: TARGET_NATIVE.to_owned(),
            ir_version: IrVersion::V2,
            supports_workspace_manifest: true,
            allow_inserted_lex_spans: false,
            header_extensions: Vec::new(),
            source_extensions: vec![".py".to_owned()],
            entry_policy: EntrySignaturePolicy::UnitReturn,
            supports_stdlib: true,
            supports_parallel_modules: true,
            supports_multi_error_recovery: true,
        }),
        LANG_CPP => Some(ProfileDescriptor {
            profile: LANG_CPP.to_owned(),
            language_family: LANG_CPP.to_owned(),
            target: TARGET_NATIVE.to_owned(),
            ir_version: IrVersion::V2,
            supports_workspace_manifest: true,
            allow_inserted_lex_spans: false,
            header_extensions: vec![
                ".hpp".to_owned(),
                ".hh".to_owned(),
                ".hxx".to_owned(),
                ".h".to_owned(),
            ],
            source_extensions: vec![".cpp".to_owned(), ".cc".to_owned(), ".cxx".to_owned()],
            entry_policy: EntrySignaturePolicy::I32Return,
            supports_stdlib: true,
            supports_parallel_modules: true,
            supports_multi_error_recovery: true,
        }),
        LANG_RUST => Some(ProfileDescriptor {
            profile: LANG_RUST.to_owned(),
            language_family: LANG_RUST.to_owned(),
            target: TARGET_NATIVE.to_owned(),
            ir_version: IrVersion::V2,
            supports_workspace_manifest: true,
            allow_inserted_lex_spans: false,
            header_extensions: Vec::new(),
            source_extensions: vec![".rs".to_owned()],
            entry_policy: EntrySignaturePolicy::UnitReturn,
            supports_stdlib: true,
            supports_parallel_modules: false,
            supports_multi_error_recovery: true,
        }),
        _ => None,
    }
}

pub fn is_v2_profile(profile: &str) -> bool {
    builtin_descriptor(profile).is_some_and(|d| d.ir_version == IrVersion::V2)
}

pub fn is_v3_profile(profile: &str) -> bool {
    builtin_descriptor(profile).is_some_and(|d| d.supports_workspace_manifest)
}

pub fn is_c11_profile(profile: &str) -> bool {
    canonical_profile(profile).0 == LANG_C
}

pub fn is_c23_profile(profile: &str) -> bool {
    profile == C23_V4_PROFILE
}

pub fn is_go1_profile(profile: &str) -> bool {
    canonical_profile(profile).0 == LANG_GO
}

pub fn is_go127_profile(profile: &str) -> bool {
    profile == GO1_27_V4_PROFILE
}
