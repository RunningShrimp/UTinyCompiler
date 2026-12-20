use crate::diagnostic::{Diagnostic, DiagnosticResult};
use crate::project::{
    C11_V3_PROFILE, CPP20_PROFILE, GO1_V3_PROFILE, Manifest, PY3_PROFILE, ProjectInput,
    RUST2024_PROFILE, TARGET_VM64_V2, is_v3_profile, lookup_profile, physical_file_key,
    read_stable_file, validate_logical_path, validate_profile, validate_profile_target_pair,
    validate_target,
};
use crate::source::{CapturedFile, Snapshot, digest_bytes};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

mod capture_headers_fn;
mod capture_workspace_fn;
mod discover_cargo_root_fn;
mod discover_go_mod_root_fn;
mod discover_pyproject_root_fn;
mod discovery_mode;
mod include_closure_fn;
mod load_v2_discovered_fn;
mod manifest_loader;
mod manifest_v2;
mod resolve_include_dir_fn;
mod walk_files_by_ext_fn;

use capture_headers_fn::capture_workspace_headers;
use capture_workspace_fn::canonical_relative_file;
pub(crate) use capture_workspace_fn::capture_workspace;
pub(crate) use discover_cargo_root_fn::{discover_auto_root, discover_cargo_root};
pub(crate) use discover_go_mod_root_fn::{discover_compile_commands, discover_go_mod_root};
pub(crate) use discover_pyproject_root_fn::{discover_cmake_root, discover_pyproject_root};
use discovery_mode::CompileCommandEntry;
pub use discovery_mode::{
    DiscoveryMode, ModuleImportSpec, ModuleSnapshot, ModuleSpec, WorkspaceConfig, WorkspaceSnapshot,
};
use include_closure_fn::{
    extend_seeds_with_forced_includes, include_closure, include_dir_surface, workspace_include_dirs,
};
use load_v2_discovered_fn::load_v2_discovered;
pub(crate) use manifest_loader::load_manifest_file;
use resolve_include_dir_fn::{
    hash_str, is_cpp_source_ext, parse_go_mod_module_path, resolve_include_dir,
    should_skip_dir_name, split_command_line, split_define, validate_include_dir_path,
    walk_all_regular_files, walk_go_packages,
};
use walk_files_by_ext_fn::{
    clean_cmake_path_arg, is_cmake_keyword, parse_cmake_commands, parse_toml_section_string,
    parse_toml_string_array, walk_files_by_ext,
};
