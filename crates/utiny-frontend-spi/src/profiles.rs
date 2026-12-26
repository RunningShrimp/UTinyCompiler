//! Built-in language profile constants and pure descriptors (zero global `RwLock`).

use utiny_base::workspace_model::{
    EntrySignaturePolicy, IrVersion, ProfileDescriptor, TARGET_NATIVE,
};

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

pub fn is_builtin_profile(profile: &str) -> bool {
    BUILTIN_PROFILES.contains(&profile)
}

pub fn default_entry_policy(profile: &str) -> EntrySignaturePolicy {
    if profile.starts_with("go") || profile.starts_with("py") || profile.starts_with("rust") {
        EntrySignaturePolicy::UnitReturn
    } else {
        EntrySignaturePolicy::I32Return
    }
}

pub fn builtin_descriptor(profile: &str) -> Option<ProfileDescriptor> {
    match profile {
        C11_PROFILE => Some(ProfileDescriptor {
            profile: C11_PROFILE.to_owned(),
            language_family: "c".to_owned(),
            target: TARGET_NATIVE.to_owned(),
            ir_version: IrVersion::V2,
            supports_workspace_manifest: false,
            allow_inserted_lex_spans: false,
            header_extensions: Vec::new(),
            source_extensions: vec![".c".to_owned()],
            entry_policy: EntrySignaturePolicy::I32Return,
            supports_stdlib: false,
            supports_parallel_modules: false,
            supports_multi_error_recovery: true,
        }),
        GO1_PROFILE => Some(ProfileDescriptor {
            profile: GO1_PROFILE.to_owned(),
            language_family: "go".to_owned(),
            target: TARGET_NATIVE.to_owned(),
            ir_version: IrVersion::V2,
            supports_workspace_manifest: false,
            allow_inserted_lex_spans: true,
            header_extensions: Vec::new(),
            source_extensions: vec![".go".to_owned()],
            entry_policy: EntrySignaturePolicy::UnitReturn,
            supports_stdlib: false,
            supports_parallel_modules: false,
            supports_multi_error_recovery: true,
        }),
        C11_V3_PROFILE => Some(ProfileDescriptor {
            profile: C11_V3_PROFILE.to_owned(),
            language_family: "c".to_owned(),
            target: TARGET_NATIVE.to_owned(),
            ir_version: IrVersion::V2,
            supports_workspace_manifest: true,
            allow_inserted_lex_spans: false,
            header_extensions: vec![".h".to_owned()],
            source_extensions: vec![".c".to_owned()],
            entry_policy: EntrySignaturePolicy::I32Return,
            supports_stdlib: true,
            supports_parallel_modules: true,
            supports_multi_error_recovery: true,
        }),
        GO1_V3_PROFILE => Some(ProfileDescriptor {
            profile: GO1_V3_PROFILE.to_owned(),
            language_family: "go".to_owned(),
            target: TARGET_NATIVE.to_owned(),
            ir_version: IrVersion::V2,
            supports_workspace_manifest: true,
            allow_inserted_lex_spans: true,
            header_extensions: Vec::new(),
            source_extensions: vec![".go".to_owned()],
            entry_policy: EntrySignaturePolicy::UnitReturn,
            supports_stdlib: true,
            supports_parallel_modules: true,
            supports_multi_error_recovery: true,
        }),
        C23_V4_PROFILE => Some(ProfileDescriptor {
            profile: C23_V4_PROFILE.to_owned(),
            language_family: "c".to_owned(),
            target: TARGET_NATIVE.to_owned(),
            ir_version: IrVersion::V2,
            supports_workspace_manifest: true,
            allow_inserted_lex_spans: false,
            header_extensions: vec![".h".to_owned()],
            source_extensions: vec![".c".to_owned()],
            entry_policy: EntrySignaturePolicy::I32Return,
            supports_stdlib: true,
            supports_parallel_modules: true,
            supports_multi_error_recovery: true,
        }),
        C11_NATIVE_V5_PROFILE => Some(ProfileDescriptor {
            profile: C11_NATIVE_V5_PROFILE.to_owned(),
            language_family: "c".to_owned(),
            target: TARGET_NATIVE.to_owned(),
            ir_version: IrVersion::V2,
            supports_workspace_manifest: true,
            allow_inserted_lex_spans: false,
            header_extensions: vec![".h".to_owned()],
            source_extensions: vec![".c".to_owned()],
            entry_policy: EntrySignaturePolicy::I32Return,
            supports_stdlib: true,
            supports_parallel_modules: true,
            supports_multi_error_recovery: true,
        }),
        GO1_27_V4_PROFILE => Some(ProfileDescriptor {
            profile: GO1_27_V4_PROFILE.to_owned(),
            language_family: "go".to_owned(),
            target: TARGET_NATIVE.to_owned(),
            ir_version: IrVersion::V2,
            supports_workspace_manifest: true,
            allow_inserted_lex_spans: true,
            header_extensions: Vec::new(),
            source_extensions: vec![".go".to_owned()],
            entry_policy: EntrySignaturePolicy::UnitReturn,
            supports_stdlib: true,
            supports_parallel_modules: true,
            supports_multi_error_recovery: true,
        }),
        PY3_PROFILE => Some(ProfileDescriptor {
            profile: PY3_PROFILE.to_owned(),
            language_family: "python".to_owned(),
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
        CPP20_PROFILE => Some(ProfileDescriptor {
            profile: CPP20_PROFILE.to_owned(),
            language_family: "cpp".to_owned(),
            target: TARGET_NATIVE.to_owned(),
            ir_version: IrVersion::V2,
            supports_workspace_manifest: true,
            allow_inserted_lex_spans: false,
            header_extensions: vec![".h".to_owned(), ".hpp".to_owned(), ".hh".to_owned()],
            source_extensions: vec![".cpp".to_owned(), ".cc".to_owned(), ".cxx".to_owned()],
            entry_policy: EntrySignaturePolicy::I32Return,
            supports_stdlib: true,
            supports_parallel_modules: true,
            supports_multi_error_recovery: true,
        }),
        RUST2024_PROFILE => Some(ProfileDescriptor {
            profile: RUST2024_PROFILE.to_owned(),
            language_family: "rust".to_owned(),
            target: TARGET_NATIVE.to_owned(),
            ir_version: IrVersion::V2,
            supports_workspace_manifest: true,
            allow_inserted_lex_spans: false,
            header_extensions: Vec::new(),
            source_extensions: vec![".rs".to_owned()],
            entry_policy: EntrySignaturePolicy::UnitReturn,
            supports_stdlib: true,
            supports_parallel_modules: true,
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
