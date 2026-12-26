//! Filesystem workspace discovery, source capture, and IO ports (`utiny-driver`).
//!
//! All `std::fs` project loading and build-system discovery lives here instead
//! of `utiny-base`.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use utiny_base::diagnostic::{Diagnostic, DiagnosticResult};
use utiny_base::source::{CapturedFile, Snapshot, digest_bytes};
pub use utiny_base::workspace_model::{
    DiscoveryMode, EntrySignaturePolicy, IrVersion, Manifest, ModuleImportSpec, ModuleSnapshot,
    ModuleSpec, ProfileDescriptor, TARGET_NATIVE, WorkspaceConfig, WorkspaceSnapshot,
    validate_logical_path, validate_target,
};
use utiny_frontends::registry::FrontendRegistry;

mod capture;
mod discovery;
mod manifest;

use capture::{capture_workspace_with_registry, physical_file_key, read_stable_file};
use discovery::{
    discover_auto_root, discover_cargo_root, discover_cmake_root, discover_compile_commands,
    discover_go_mod_root, discover_pyproject_root,
};
use manifest::{load_manifest_file, load_manifest_file_with_registry};

/// Port abstracting source file reads for decoupled drivers and tests.
pub trait SourceStore: Send + Sync {
    fn read_bytes(&self, path: &Path) -> std::io::Result<Vec<u8>>;
    fn exists(&self, path: &Path) -> bool;
}

/// Default host-filesystem [`SourceStore`].
#[derive(Debug, Default, Clone, Copy)]
pub struct FsSourceStore;

impl SourceStore for FsSourceStore {
    fn read_bytes(&self, path: &Path) -> std::io::Result<Vec<u8>> {
        fs::read(path)
    }
    fn exists(&self, path: &Path) -> bool {
        path.exists()
    }
}

/// Port abstracting atomic artifact publication.
pub trait ArtifactSink: Send + Sync {
    fn write_atomic(&self, dest: &Path, bytes: &[u8]) -> std::io::Result<()>;
}

/// Default host-filesystem [`ArtifactSink`].
#[derive(Debug, Default, Clone, Copy)]
pub struct FsArtifactSink;

impl ArtifactSink for FsArtifactSink {
    fn write_atomic(&self, dest: &Path, bytes: &[u8]) -> std::io::Result<()> {
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent)?;
        }
        let tmp = dest.with_extension(format!("utiny.{}.tmp", std::process::id()));
        if let Err(e) = fs::write(&tmp, bytes) {
            let _ = fs::remove_file(&tmp);
            return Err(e);
        }
        fs::rename(&tmp, dest).inspect_err(|_| {
            let _ = fs::remove_file(&tmp);
        })
    }
}

/// Discovers a project root using registered frontends' workspace conventions.
pub fn discover_root(
    registry: &FrontendRegistry,
    root: &Path,
) -> Option<DiagnosticResult<ProjectInput>> {
    let has_profile = |p: &str| registry.get(p).is_some();
    if has_profile(utiny_frontends::profiles::LANG_C) {
        let cc = root.join("compile_commands.json");
        if cc.is_file() {
            return Some(ProjectInput::from_compile_commands(root.to_path_buf(), cc));
        }
    }
    if has_profile(utiny_frontends::profiles::LANG_CPP) {
        if root.join("CMakeLists.txt").is_file() {
            return Some(ProjectInput::from_cmake_root(root.to_path_buf()));
        }
        let cc = root.join("compile_commands.json");
        if cc.is_file() {
            return Some(ProjectInput::from_compile_commands(root.to_path_buf(), cc));
        }
    }
    if has_profile(utiny_frontends::profiles::LANG_GO) && root.join("go.mod").is_file() {
        return Some(ProjectInput::from_go_mod_root(root.to_path_buf()));
    }
    if has_profile(utiny_frontends::profiles::LANG_PYTHON) && root.join("pyproject.toml").is_file()
    {
        return Some(ProjectInput::from_pyproject_root(root.to_path_buf()));
    }
    if has_profile(utiny_frontends::profiles::LANG_RUST) && root.join("Cargo.toml").is_file() {
        return Some(ProjectInput::from_cargo_root(root.to_path_buf()));
    }
    None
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

    pub fn with_language_standard(mut self, std_flag: Option<String>) -> Self {
        if let Some(std_value) = std_flag {
            if let Some(cfg) = self.workspace.as_mut() {
                cfg.std = Some(std_value);
            } else {
                let module = ModuleSpec {
                    id: "main".to_owned(),
                    dir: None,
                    files: self.manifest.files.clone(),
                    include_dirs: Vec::new(),
                    defines: std::collections::BTreeMap::new(),
                    language_profile: self.manifest.language_profile.clone(),
                    exports: Vec::new(),
                    imports: Vec::new(),
                    target_triple: None,
                    abi: None,
                };
                self.workspace = Some(WorkspaceConfig {
                    discovery: DiscoveryMode::Explicit,
                    module_path: None,
                    modules: vec![module],
                    include_dirs: Vec::new(),
                    defines: std::collections::BTreeMap::new(),
                    forced_includes: Vec::new(),
                    stdlib: true,
                    entry_module: None,
                    schema_version: None,
                    abi: None,
                    target_triple: None,
                    std: Some(std_value),
                });
            }
        }
        self
    }

    pub fn from_manifest_file(path: impl AsRef<Path>) -> DiagnosticResult<Self> {
        load_manifest_file(path.as_ref())
    }

    pub fn from_manifest_file_with_registry(
        path: impl AsRef<Path>,
        registry: &FrontendRegistry,
    ) -> DiagnosticResult<Self> {
        load_manifest_file_with_registry(path.as_ref(), registry)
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
        capture_workspace_with_registry(self, FrontendRegistry::builtin())
    }

    pub fn capture_workspace_with_registry(
        &self,
        registry: &FrontendRegistry,
    ) -> DiagnosticResult<WorkspaceSnapshot> {
        capture_workspace_with_registry(self, registry)
    }

    pub fn capture(&self) -> DiagnosticResult<Snapshot> {
        self.capture_with_registry(FrontendRegistry::builtin())
    }

    pub fn capture_with_registry(&self, registry: &FrontendRegistry) -> DiagnosticResult<Snapshot> {
        if self.workspace.is_some() {
            return Ok(capture_workspace_with_registry(self, registry)?.snapshot);
        }
        self.capture_explicit_with_registry(registry)
    }

    pub(crate) fn capture_explicit_with_registry(
        &self,
        registry: &FrontendRegistry,
    ) -> DiagnosticResult<Snapshot> {
        validate_profile_with_registry(&self.manifest.language_profile, registry)?;
        validate_target(&self.manifest.target)?;
        validate_profile_target_pair_with_registry(
            &self.manifest.language_profile,
            &self.manifest.target,
            registry,
        )?;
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

pub fn validate_profile(profile: &str) -> DiagnosticResult<()> {
    validate_profile_with_registry(profile, FrontendRegistry::builtin())
}

pub fn validate_profile_with_registry(
    profile: &str,
    registry: &FrontendRegistry,
) -> DiagnosticResult<()> {
    if registry.lookup_descriptor(profile).is_some() {
        return Ok(());
    }
    Err(Diagnostic::project_config(
        "E-PROJECT-UNKNOWN-PROFILE",
        format!("unsupported language profile: {profile}"),
        format!(
            "use one of the registered profiles: {}",
            registry.profiles().join(", ")
        ),
    ))
}

pub fn validate_profile_target_pair(profile: &str, target: &str) -> DiagnosticResult<()> {
    validate_profile_target_pair_with_registry(profile, target, FrontendRegistry::builtin())
}

pub fn validate_profile_target_pair_with_registry(
    profile: &str,
    target: &str,
    registry: &FrontendRegistry,
) -> DiagnosticResult<()> {
    if registry
        .lookup_descriptor(profile)
        .is_some_and(|d| d.target == target)
    {
        Ok(())
    } else {
        Err(Diagnostic::target_limitation(
            "E-TARGET-PROFILE-MISMATCH",
            format!("language profile {profile} is incompatible with target {target}"),
            "pair each language profile with its declared target",
        ))
    }
}
