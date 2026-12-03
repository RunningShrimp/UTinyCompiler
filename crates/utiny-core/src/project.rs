use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::sync::{OnceLock, RwLock};

use serde::{Deserialize, Serialize};

use crate::diagnostic::{Diagnostic, DiagnosticResult};
use crate::source::{CapturedFile, Snapshot, digest_bytes};
use crate::workspace::{
    WorkspaceConfig, WorkspaceSnapshot, capture_workspace, discover_auto_root, discover_cargo_root,
    discover_cmake_root, discover_compile_commands, discover_go_mod_root, discover_pyproject_root,
    load_manifest_file,
};

pub const C0_PROFILE: &str = "c0-safe/0.1";
pub const GO0_PROFILE: &str = "go0/0.1";
pub const C11_PROFILE: &str = "c11/0.2";
pub const GO1_PROFILE: &str = "go1/0.2";
pub const C11_V3_PROFILE: &str = "c11/0.3";
pub const GO1_V3_PROFILE: &str = "go1/0.3";
pub const C23_V4_PROFILE: &str = "c23/0.4";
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

fn profile_catalog() -> &'static RwLock<BTreeMap<String, ProfileDescriptor>> {
    static CATALOG: OnceLock<RwLock<BTreeMap<String, ProfileDescriptor>>> = OnceLock::new();
    CATALOG.get_or_init(|| {
        let mut map = BTreeMap::new();
        for desc in builtin_core_descriptors() {
            map.insert(desc.profile.clone(), desc);
        }
        RwLock::new(map)
    })
}

fn builtin_core_descriptors() -> Vec<ProfileDescriptor> {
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
    matches!(profile, C11_PROFILE | C11_V3_PROFILE | C23_V4_PROFILE)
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

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub language_profile: String,
    pub target: String,
    pub files: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct ProjectInput {
    pub root: PathBuf,
    pub manifest: Manifest,
    pub workspace: Option<WorkspaceConfig>,
}

impl ProjectInput {
    pub fn from_manifest(root: PathBuf, manifest: Manifest) -> Self {
        Self {
            root,
            manifest,
            workspace: None,
        }
    }

    pub fn from_manifest_file(path: impl AsRef<Path>) -> DiagnosticResult<Self> {
        load_manifest_file(path.as_ref())
    }

    pub fn from_go_mod_root(root: PathBuf) -> DiagnosticResult<Self> {
        discover_go_mod_root(root)
    }

    pub fn from_compile_commands(root: PathBuf, cc_path: PathBuf) -> DiagnosticResult<Self> {
        discover_compile_commands(root, cc_path)
    }

    pub fn from_pyproject_root(root: PathBuf) -> DiagnosticResult<Self> {
        discover_pyproject_root(root)
    }

    pub fn from_cmake_root(root: PathBuf) -> DiagnosticResult<Self> {
        discover_cmake_root(root)
    }

    pub fn from_cargo_root(root: PathBuf) -> DiagnosticResult<Self> {
        discover_cargo_root(root)
    }

    pub fn from_auto_root(root: PathBuf) -> DiagnosticResult<Self> {
        discover_auto_root(root)
    }

    pub fn capture_workspace(&self) -> DiagnosticResult<WorkspaceSnapshot> {
        capture_workspace(self)
    }

    pub fn capture(&self) -> DiagnosticResult<Snapshot> {
        if self.workspace.is_some() {
            return Ok(capture_workspace(self)?.snapshot);
        }
        self.capture_explicit()
    }

    pub(crate) fn capture_explicit(&self) -> DiagnosticResult<Snapshot> {
        validate_profile(&self.manifest.language_profile)?;
        validate_target(&self.manifest.target)?;
        validate_profile_target_pair(&self.manifest.language_profile, &self.manifest.target)?;
        if self.manifest.files.is_empty() {
            return Err(Diagnostic::project_config(
                "E-PROJECT-EMPTY-MANIFEST",
                "project manifest contains no source files",
                "list at least one source file explicitly in the manifest",
            ));
        }

        let root = self.root.canonicalize().map_err(|error| {
            Diagnostic::project_config(
                "E-PROJECT-ROOT",
                format!("project root cannot be read: {error}"),
                "provide an existing project directory",
            )
        })?;
        let mut seen_logical = HashSet::new();
        let mut seen_physical = HashSet::new();
        let mut files = Vec::with_capacity(self.manifest.files.len());

        for logical_path in &self.manifest.files {
            validate_logical_path(logical_path)?;
            if !seen_logical.insert(logical_path.clone()) {
                return Err(Diagnostic::project_config(
                    "E-PROJECT-DUPLICATE-FILE",
                    format!("manifest lists file more than once: {logical_path}"),
                    "remove duplicate entries from the explicit file list",
                ));
            }

            let path = root.join(logical_path);
            let metadata = fs::symlink_metadata(&path).map_err(|error| {
                Diagnostic::project_config(
                    "E-PROJECT-MISSING-FILE",
                    format!("listed file {logical_path} cannot be read: {error}"),
                    "list an existing regular source file",
                )
            })?;
            if metadata.file_type().is_symlink() || !metadata.is_file() {
                return Err(Diagnostic::project_config(
                    "E-PROJECT-NONREGULAR-FILE",
                    format!("listed path is not a regular source file: {logical_path}"),
                    "list regular files directly and avoid symlinks or directories",
                ));
            }
            let physical = path.canonicalize().map_err(|error| {
                Diagnostic::project_config(
                    "E-PROJECT-FILE-REALPATH",
                    format!("listed file {logical_path} cannot be resolved: {error}"),
                    "list a file contained within the project root",
                )
            })?;
            if !physical.starts_with(&root) {
                return Err(Diagnostic::project_config(
                    "E-PROJECT-PATH-ESCAPE",
                    format!("listed file escapes the project root: {logical_path}"),
                    "use a root-relative path inside the project",
                ));
            }
            let physical_key = physical_file_key(&metadata, &physical);
            if !seen_physical.insert(physical_key) {
                return Err(Diagnostic::project_config(
                    "E-PROJECT-DUPLICATE-PHYSICAL-FILE",
                    format!("manifest entries resolve to the same file: {logical_path}"),
                    "list each physical source file once",
                ));
            }
            let bytes = read_stable_file(&path, logical_path)?;
            let digest = digest_bytes(&bytes);
            files.push(CapturedFile {
                logical_path: logical_path.clone(),
                bytes,
                digest,
            });
        }

        Snapshot::from_files(
            &self.manifest.language_profile,
            &self.manifest.target,
            files,
        )
    }
}

pub(crate) fn physical_file_key(metadata: &fs::Metadata, _physical: &Path) -> String {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        format!("{}:{}", metadata.dev(), metadata.ino())
    }
    #[cfg(not(unix))]
    {
        physical.to_string_lossy().into_owned()
    }
}

pub(crate) fn read_stable_file(path: &Path, logical_path: &str) -> DiagnosticResult<Vec<u8>> {
    for attempt in 0..2 {
        let before = fs::metadata(path).map_err(|error| {
            Diagnostic::project_config(
                "E-PROJECT-READ-FILE",
                format!("listed file {logical_path} cannot be captured: {error}"),
                "ensure the file is readable and retry",
            )
        })?;
        let bytes = fs::read(path).map_err(|error| {
            Diagnostic::project_config(
                "E-PROJECT-READ-FILE",
                format!("listed file {logical_path} cannot be captured: {error}"),
                "ensure the file is readable and retry",
            )
        })?;
        let after = fs::metadata(path).map_err(|error| {
            Diagnostic::project_config(
                "E-PROJECT-READ-FILE",
                format!("listed file {logical_path} cannot be captured: {error}"),
                "ensure the file is readable and retry",
            )
        })?;
        if metadata_matches(&before, &after) {
            return Ok(bytes);
        }
        if attempt == 1 {
            return Err(Diagnostic::project_config(
                "E-INPUT-UNSTABLE",
                format!("listed file changed while it was being captured: {logical_path}"),
                "retry after the source file has stopped changing",
            ));
        }
    }
    unreachable!("bounded stable file capture must return within two attempts")
}

fn metadata_matches(before: &fs::Metadata, after: &fs::Metadata) -> bool {
    before.len() == after.len()
        && before.modified().ok() == after.modified().ok()
        && before.permissions().readonly() == after.permissions().readonly()
}

pub fn validate_profile(profile: &str) -> DiagnosticResult<()> {
    if lookup_profile(profile).is_some() {
        return Ok(());
    }
    let known: Vec<String> = all_registered_profiles()
        .into_iter()
        .map(|d| d.profile)
        .collect();
    Err(Diagnostic::project_config(
        "E-PROJECT-UNKNOWN-PROFILE",
        format!("unsupported language profile: {profile}"),
        format!("use one of the registered profiles: {}", known.join(", ")),
    ))
}

pub fn validate_target(target: &str) -> DiagnosticResult<()> {
    match target {
        TARGET | TARGET_VM64_V2 => Ok(()),
        _ => Err(Diagnostic::target_limitation(
            "E-TARGET-UNSUPPORTED",
            format!("unsupported execution target: {target}"),
            "use utiny-vm32-v1 or utiny-vm64-v2",
        )),
    }
}

pub fn validate_profile_target_pair(profile: &str, target: &str) -> DiagnosticResult<()> {
    let compatible = lookup_profile(profile).is_some_and(|d| d.target == target);
    if compatible {
        Ok(())
    } else {
        Err(Diagnostic::target_limitation(
            "E-TARGET-PROFILE-MISMATCH",
            format!("language profile {profile} is incompatible with target {target}"),
            "pair each language profile with its declared target",
        ))
    }
}

pub fn validate_logical_path(path: &str) -> DiagnosticResult<()> {
    let candidate = Path::new(path);
    if path.is_empty()
        || path.contains('\\')
        || candidate.is_absolute()
        || path
            .split('/')
            .any(|part| part.is_empty() || part == "." || part == "..")
        || candidate
            .components()
            .any(|component| !matches!(component, Component::Normal(_)))
    {
        return Err(Diagnostic::project_config(
            "E-PROJECT-INVALID-PATH",
            format!("manifest path is not a safe root-relative file path: {path}"),
            "use a non-empty slash-separated path without '.', '..', '\\' or absolute prefixes",
        ));
    }
    Ok(())
}
