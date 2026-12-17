use crate::diagnostic::{Diagnostic, DiagnosticResult};
use crate::source::{CapturedFile, Snapshot, digest_bytes};
use crate::workspace::{
    WorkspaceConfig, WorkspaceSnapshot, capture_workspace, discover_auto_root, discover_cargo_root,
    discover_cmake_root, discover_compile_commands, discover_go_mod_root, discover_pyproject_root,
    load_manifest_file,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::sync::{OnceLock, RwLock};

mod c0_profile;
mod project_input;

pub use c0_profile::{
    ASM_CPP_PROFILE, C0_PROFILE, C11_NATIVE_V5_PROFILE, C11_PROFILE, C11_V3_PROFILE,
    C23_V4_PROFILE, CPP20_PROFILE, EntrySignaturePolicy, GO0_PROFILE, GO1_27_V4_PROFILE,
    GO1_PROFILE, GO1_V3_PROFILE, IrVersion, PY3_PROFILE, ProfileDescriptor, RUST2024_PROFILE,
    TARGET, TARGET_VM64_V2, all_registered_profiles, is_c11_profile, is_c23_profile,
    is_go1_profile, is_go127_profile, is_v2_profile, is_v3_profile, lookup_profile,
    register_profile_descriptor,
};
pub use project_input::{Manifest, ProjectInput};
pub(crate) use project_input::{physical_file_key, read_stable_file};
pub use project_input::{
    validate_logical_path, validate_profile, validate_profile_target_pair, validate_target,
};
