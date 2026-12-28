//! Filesystem workspace discovery, source capture, and IO ports (`utiny-driver`).
//!
//! All `std::fs` project loading and build-system discovery lives here instead
//! of `utiny-base`.

use serde::Deserialize;
use std::collections::BTreeMap;
use std::collections::BTreeSet;
use utiny_abi::ABI_ID;
use utiny_abi::SUPPORTED_TARGET_TRIPLES;
use utiny_base::hash::Sha256Builder;
use utiny_frontends::profiles::LANG_C;
use utiny_frontends::profiles::LANG_CPP;
use utiny_frontends::profiles::LANG_GO;
use utiny_frontends::profiles::LANG_PYTHON;
use utiny_frontends::profiles::LANG_RUST;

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
                    stdlib: false,
                    entry_module: None,
                    schema_version: None,
                    abi: None,
                    target_triple: None,
                    std: Some(std_value),
                    freestanding: false,
                    unsigned_char: false,
                    short_wchar: false,
                    undefs: Vec::new(),
                    codegen_flags: Vec::new(),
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

// --- capture ---
// Stable workspace file capture and transitive header include closure.

/// Captures every header a workspace actually reaches: the include closure
/// of its translation units and forced includes, plus the include-dir
/// surface (direct children of the include dirs).
pub(crate) fn capture_workspace_headers(
    canon_root: &Path,
    files: &[CapturedFile],
    cfg: &WorkspaceConfig,
    header_exts: &[String],
) -> DiagnosticResult<Vec<CapturedFile>> {
    let mut universe = BTreeSet::new();
    walk_headers_by_ext(canon_root, canon_root, header_exts, &mut universe)?;
    let mut seeds = Vec::new();
    for f in files {
        seeds.push((
            f.logical_path.clone(),
            String::from_utf8_lossy(&f.bytes).into_owned(),
        ));
    }
    universe.extend(seeds.iter().map(|(n, _)| n.clone()));
    let dirs = workspace_include_dirs(cfg);
    extend_seeds_with_forced_includes(
        canon_root,
        &universe,
        &mut seeds,
        &cfg.forced_includes,
        &dirs,
    );
    let mut captured = include_closure(canon_root, &universe, &seeds, header_exts, &dirs)?;
    captured.extend(include_dir_surface(canon_root, &dirs, header_exts));
    let mut headers = Vec::new();
    let mut seen_physical = BTreeSet::new();
    for rel in captured {
        headers.push(capture_regular_file(canon_root, &rel, &mut seen_physical)?);
    }
    headers.sort_by(|a, b| a.logical_path.as_bytes().cmp(b.logical_path.as_bytes()));
    Ok(headers)
}

pub(crate) fn capture_workspace_with_registry(
    input: &ProjectInput,
    registry: &FrontendRegistry,
) -> DiagnosticResult<WorkspaceSnapshot> {
    let Some(cfg) = &input.workspace else {
        let snapshot = input.capture_explicit_with_registry(registry)?;
        let files: Vec<String> = snapshot
            .files
            .iter()
            .map(|f| f.logical_path.clone())
            .collect();
        return Ok(WorkspaceSnapshot {
            snapshot,
            discovery: DiscoveryMode::Explicit,
            module_path: None,
            modules: vec![ModuleSnapshot {
                module_id: "main".to_owned(),
                language_profile: input.manifest.language_profile.clone(),
                dir: None,
                files,
                include_dirs: Vec::new(),
                defines: BTreeMap::new(),
            }],
            headers: Vec::new(),
            include_dirs: Vec::new(),
            defines: BTreeMap::new(),
            stdlib: false,
            entry_module: None,
            forced_includes: Vec::new(),
            language_standard: None,
            freestanding: false,
            unsigned_char: false,
            short_wchar: false,
            undefs: Vec::new(),
            codegen_flags: Vec::new(),
            root_dir: input
                .root
                .canonicalize()
                .ok()
                .map(|p| p.to_string_lossy().into_owned()),
        });
    };

    validate_profile_with_registry(&input.manifest.language_profile, registry)?;
    validate_target(&input.manifest.target)?;
    validate_profile_target_pair_with_registry(
        &input.manifest.language_profile,
        &input.manifest.target,
        registry,
    )?;
    if let Some(std_flag) = cfg.std.as_deref() {
        validate_language_standard(&input.manifest.language_profile, std_flag)?;
    }

    let canon_root = input.root.canonicalize().map_err(|error| {
        Diagnostic::project_config(
            "E-PROJECT-ROOT",
            format!("project root cannot be read: {error}"),
            "provide an existing project directory",
        )
    })?;

    // Capture all listed source files safely
    let mut seen_logical = BTreeSet::new();
    let mut seen_physical = BTreeSet::new();
    let mut files = Vec::new();
    for logical_path in &input.manifest.files {
        validate_logical_path(logical_path)?;
        if !seen_logical.insert(logical_path.clone()) {
            return Err(Diagnostic::project_config(
                "E-PROJECT-DUPLICATE-FILE",
                format!("manifest lists file more than once: {logical_path}"),
                "remove duplicate entries",
            ));
        }
        files.push(capture_regular_file(
            &canon_root,
            logical_path,
            &mut seen_physical,
        )?);
    }
    files.sort_by(|a, b| a.logical_path.as_bytes().cmp(b.logical_path.as_bytes()));

    // Capture the union of header extensions of every module profile: a mixed
    // schema_version 2 workspace may combine C and C++ headers.
    let workspace_profile = input.manifest.language_profile.clone();
    let mut module_profiles = BTreeSet::new();
    module_profiles.insert(workspace_profile.clone());
    for m in &cfg.modules {
        if !m.language_profile.is_empty() {
            module_profiles.insert(m.language_profile.clone());
        }
    }
    let mut header_exts = BTreeSet::new();
    for profile in &module_profiles {
        if let Some(descriptor) = registry.lookup_descriptor(profile) {
            header_exts.extend(descriptor.header_extensions);
        }
    }
    let header_exts: Vec<String> = header_exts.into_iter().collect();
    let mut headers = Vec::new();
    if !header_exts.is_empty() {
        headers = capture_workspace_headers(&canon_root, &files, cfg, &header_exts)?;
    }

    let mut modules: Vec<ModuleSnapshot> = cfg
        .modules
        .iter()
        .map(|m| -> DiagnosticResult<ModuleSnapshot> {
            let profile = if m.language_profile.is_empty() {
                workspace_profile.clone()
            } else {
                m.language_profile.clone()
            };
            validate_profile_with_registry(&profile, registry)?;
            validate_profile_target_pair_with_registry(&profile, &input.manifest.target, registry)?;
            let mut mfiles = m.files.clone();
            mfiles.sort();
            let mut mincs = m.include_dirs.clone();
            dedup_preserve_order(&mut mincs);
            Ok(ModuleSnapshot {
                module_id: m.id.clone(),
                language_profile: profile,
                dir: m.dir.clone(),
                files: mfiles,
                include_dirs: mincs,
                defines: m.defines.clone(),
            })
        })
        .collect::<DiagnosticResult<Vec<_>>>()?;
    modules.sort_by(|a, b| a.module_id.cmp(&b.module_id));

    let mut inc_dirs = cfg.include_dirs.clone();
    dedup_preserve_order(&mut inc_dirs);

    // Compute canonical workspace SnapshotId covering sources + headers + modules + defines + includes
    let mut hasher = Sha256Builder::new();
    hasher.field("utiny.workspace.snapshot.v3");
    hasher.field(&input.manifest.language_profile);
    hasher.field(&input.manifest.target);
    hasher.field(cfg.module_path.as_deref().unwrap_or(""));
    hasher.field(if cfg.stdlib {
        "stdlib:on"
    } else {
        "stdlib:off"
    });
    hasher.field(cfg.entry_module.as_deref().unwrap_or(""));
    if let Some(std_flag) = &cfg.std {
        hasher.field("std");
        hasher.field(std_flag);
    }
    for f in &files {
        hasher.field("src");
        hasher.field(&f.logical_path);
        hasher.field(&f.digest);
    }
    for h in &headers {
        hasher.field("hdr");
        hasher.field(&h.logical_path);
        hasher.field(&h.digest);
    }
    for inc in &inc_dirs {
        hasher.field("inc");
        hasher.field(inc);
    }
    for (k, v) in &cfg.defines {
        hasher.field("def");
        hasher.field(k);
        hasher.field(v);
    }
    for fi in &cfg.forced_includes {
        hasher.field("fi");
        hasher.field(fi);
    }
    for m in &modules {
        hasher.field("mod");
        hasher.field(&m.module_id);
        hasher.field(&m.language_profile);
        for mf in &m.files {
            hasher.field(mf);
        }
        for mi in &m.include_dirs {
            hasher.field(mi);
        }
        for (dk, dv) in &m.defines {
            hasher.field(dk);
            hasher.field(dv);
        }
    }
    if cfg.freestanding {
        hasher.field("freestanding=1");
    }
    if cfg.unsigned_char {
        hasher.field("unsigned_char=1");
    }
    if cfg.short_wchar {
        hasher.field("short_wchar=1");
    }
    for u in &cfg.undefs {
        hasher.field("-U");
        hasher.field(u);
    }
    for f in &cfg.codegen_flags {
        hasher.field("cg");
        hasher.field(f);
    }
    let id = hasher.finish_prefixed();

    let diagnostics = files
        .iter()
        .chain(&headers)
        .filter(|file| std::str::from_utf8(&file.bytes).is_err())
        .map(|file| {
            *Diagnostic::project_config(
                "E-INPUT-UTF8",
                format!("source file is not valid UTF-8: {}", file.logical_path),
                "save the listed source files as UTF-8 and retry",
            )
        })
        .collect();

    Ok(WorkspaceSnapshot {
        snapshot: Snapshot {
            id,
            files,
            diagnostics,
        },
        discovery: cfg.discovery,
        module_path: cfg.module_path.clone(),
        modules,
        headers,
        include_dirs: inc_dirs,
        defines: cfg.defines.clone(),
        stdlib: cfg.stdlib,
        entry_module: cfg.entry_module.clone(),
        forced_includes: cfg.forced_includes.clone(),
        language_standard: cfg.std.clone(),
        freestanding: cfg.freestanding,
        unsigned_char: cfg.unsigned_char,
        short_wchar: cfg.short_wchar,
        undefs: cfg.undefs.clone(),
        codegen_flags: cfg.codegen_flags.clone(),
        root_dir: Some(canon_root.to_string_lossy().into_owned()),
    })
}

pub(crate) fn capture_regular_file(
    canon_root: &Path,
    logical_path: &str,
    seen_physical: &mut BTreeSet<String>,
) -> DiagnosticResult<CapturedFile> {
    let path = canon_root.join(logical_path);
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
    if !physical.starts_with(canon_root) {
        return Err(Diagnostic::project_config(
            "E-PROJECT-PATH-ESCAPE",
            format!("listed file escapes the project root: {logical_path}"),
            "use a root-relative path inside the project",
        ));
    }
    let pkey = physical_file_key(&metadata, &physical);
    if !seen_physical.insert(pkey) {
        return Err(Diagnostic::project_config(
            "E-PROJECT-DUPLICATE-PHYSICAL-FILE",
            format!("manifest entries resolve to the same file: {logical_path}"),
            "list each physical source file once",
        ));
    }
    let bytes = read_stable_file(&path, logical_path)?;
    let digest = digest_bytes(&bytes);
    Ok(CapturedFile {
        logical_path: logical_path.to_owned(),
        bytes,
        digest,
    })
}

pub(crate) fn canonical_relative_file(
    canon_root: &Path,
    candidate: &Path,
) -> DiagnosticResult<String> {
    let meta = fs::symlink_metadata(candidate).map_err(|error| {
        Diagnostic::project_config(
            "E-PROJECT-MISSING-FILE",
            format!("file {} cannot be read: {error}", candidate.display()),
            "ensure all files in compile_commands.json exist within the project root",
        )
    })?;
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Err(Diagnostic::project_config(
            "E-PROJECT-NONREGULAR-FILE",
            format!("path is not a regular file: {}", candidate.display()),
            "avoid symlinks and non-regular files in workspace inputs",
        ));
    }
    let phys = candidate.canonicalize().map_err(|error| {
        Diagnostic::project_config(
            "E-PROJECT-FILE-REALPATH",
            format!("file {} cannot be resolved: {error}", candidate.display()),
            "provide files inside the project root",
        )
    })?;
    let rel = phys.strip_prefix(canon_root).map_err(|_| {
        Diagnostic::project_config(
            "E-PROJECT-PATH-ESCAPE",
            format!("file escapes the project root: {}", candidate.display()),
            "keep all source files inside the project root",
        )
    })?;
    let logical = rel
        .components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join("/");
    validate_logical_path(&logical)?;
    Ok(logical)
}

/// Union of workspace and module include directories, in resolution order.
/// The C frontend resolves per module as `[workspace, module]`; one merged
/// list keeps the prefix order, so every hit is identical for any module
/// prefix and the tail only over-approximates (extra captures are inert).
pub(crate) fn workspace_include_dirs(cfg: &WorkspaceConfig) -> Vec<String> {
    let mut dirs = cfg.include_dirs.clone();
    for m in &cfg.modules {
        dirs.extend(m.include_dirs.iter().cloned());
    }
    dirs
}

/// Deduplicates `dirs` in place while preserving first-occurrence left-to-right precedence.
fn dedup_preserve_order(dirs: &mut Vec<String>) {
    let mut seen = BTreeSet::new();
    dirs.retain(|d| seen.insert(d.clone()));
}

/// Strict workspace-contained normalization: drops `.`, pops on `..` (rejecting
/// any escape past root), and rejects absolute/prefixed or empty paths.
fn normalize_rel_contained(path: &Path) -> Option<String> {
    let mut parts: Vec<String> = Vec::new();
    for comp in path.components() {
        match comp {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                parts.pop()?;
            }
            std::path::Component::Normal(s) => {
                parts.push(s.to_string_lossy().into_owned());
            }
            std::path::Component::RootDir | std::path::Component::Prefix(_) => {
                return None;
            }
        }
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join("/"))
    }
}

/// Headers that sit directly inside a configured include directory are part
/// of the public interface surface even when nothing includes them yet.
pub(crate) fn include_dir_surface(
    canon_root: &Path,
    dirs: &[String],
    header_exts: &[String],
) -> BTreeSet<String> {
    let mut surface = BTreeSet::new();
    for dir in dirs {
        let trimmed = dir.trim();
        let (dir_path, norm_prefix) = if trimmed.is_empty() || trimmed == "." {
            (canon_root.to_path_buf(), None)
        } else {
            let Some(norm_dir) = normalize_rel_contained(Path::new(trimmed)) else {
                continue;
            };
            (canon_root.join(&norm_dir), Some(norm_dir))
        };
        let Ok(entries) = std::fs::read_dir(&dir_path) else {
            continue;
        };
        for entry in entries.flatten() {
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            if file_type.is_symlink() || !file_type.is_file() {
                continue;
            };
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name.starts_with('.') {
                continue;
            };
            let Some(dot) = name.rfind('.') else {
                continue;
            };
            if !header_exts.iter().any(|ext| {
                let bare = ext.trim_start_matches('.');
                name[dot + 1..].eq_ignore_ascii_case(bare)
            }) {
                continue;
            };
            let rel = match &norm_prefix {
                None => name.into_owned(),
                Some(prefix) => format!("{prefix}/{name}"),
            };
            if let Some(norm) = normalize_rel_contained(Path::new(&rel)) {
                surface.insert(norm);
            }
        }
    }
    surface
}

/// Lexical `#include` operands in `text` as `(target, is_angle)`, per line,
/// with line and block comments stripped first (the preprocessor sees
/// directives only outside comments). Unterminated operands are skipped;
/// the real preprocessor reports them and the closure is irrelevant there.
fn scan_include_operands(text: &str) -> Vec<(String, bool)> {
    let mut out = Vec::new();
    let mut in_block = false;
    for raw in text.lines() {
        let mut line = String::with_capacity(raw.len());
        let mut rest = raw;
        loop {
            if in_block {
                match rest.find("*/") {
                    Some(i) => {
                        in_block = false;
                        rest = &rest[i + 2..];
                    }
                    None => {
                        break;
                    }
                }
                continue;
            }
            match (rest.find("//"), rest.find("/*")) {
                (Some(c), _) if rest.find("/*").is_none_or(|b| c < b) => {
                    line.push_str(&rest[..c]);
                    break;
                }
                (_, Some(b)) => {
                    line.push_str(&rest[..b]);
                    rest = &rest[b + 2..];
                    in_block = true;
                }
                _ => {
                    line.push_str(rest);
                    rest = "";
                }
            }
            if rest.is_empty() {
                break;
            }
        }
        let trimmed = line.trim_start();
        let Some(after_hash) = trimmed.strip_prefix('#') else {
            continue;
        };
        let after_hash = after_hash.trim_start();
        let Some(after_kw) = after_hash.strip_prefix("include") else {
            continue;
        };
        let after_kw = after_kw.trim_start();
        if let Some(body) = after_kw.strip_prefix('<') {
            if let Some(end) = body.find('>') {
                out.push((body[..end].trim().to_owned(), true));
            }
        } else if let Some(body) = after_kw.strip_prefix('"') {
            if let Some(end) = body.find('"') {
                out.push((body[..end].trim().to_owned(), false));
            }
        }
    }
    out
}

/// Mirror of `Preprocessor::resolve_header` (quoted form tries the including
/// file's directory first, then the include dirs in order; angled form only the
/// include dirs; a dir of "." or "" resolves against the root). Step 3 of the
/// original (bare and `<virtual>` stdlib keys) resolves only keys the C frontend
/// injects from virtual headers, never workspace files, so it is absent here.
fn resolve_operand(
    universe: &BTreeSet<String>,
    dirs: &[String],
    current: &str,
    target: &str,
    is_angle: bool,
) -> Option<String> {
    if !is_angle {
        if let Some(parent) = Path::new(current).parent() {
            if let Some(p) = normalize_rel_contained(&parent.join(target)) {
                if universe.contains(&p) {
                    return Some(p);
                }
            }
        }
    }
    for dir in dirs {
        let joined = if dir == "." || dir.is_empty() {
            Path::new(target).to_path_buf()
        } else {
            let Some(norm_dir) = normalize_rel_contained(Path::new(dir)) else {
                continue;
            };
            Path::new(&norm_dir).join(target)
        };
        if let Some(norm) = normalize_rel_contained(&joined) {
            if universe.contains(&norm) {
                return Some(norm);
            }
        }
    }
    None
}

fn resolve_operand_on_disk(
    canon_root: &Path,
    universe: &BTreeSet<String>,
    dirs: &[String],
    current: &str,
    target: &str,
    is_angle: bool,
) -> Option<String> {
    if let Some(hit) = resolve_operand(universe, dirs, current, target, is_angle) {
        return Some(hit);
    }
    if target.starts_with('/') {
        return None;
    }
    let check_candidate = |rel: PathBuf| -> Option<String> {
        let norm = normalize_rel_contained(&rel)?;
        let full = canon_root.join(&norm);
        let meta = fs::symlink_metadata(&full).ok()?;
        if meta.file_type().is_symlink() || !meta.is_file() {
            return None;
        }
        let phys = full.canonicalize().ok()?;
        if !phys.starts_with(canon_root) {
            return None;
        }
        Some(norm)
    };
    if !is_angle {
        if let Some(parent) = Path::new(current).parent() {
            if let Some(hit) = check_candidate(parent.join(target)) {
                return Some(hit);
            }
        }
    }
    for dir in dirs {
        let joined = if dir == "." || dir.is_empty() {
            Path::new(target).to_path_buf()
        } else {
            let Some(norm_dir) = normalize_rel_contained(Path::new(dir)) else {
                continue;
            };
            Path::new(&norm_dir).join(target)
        };
        if let Some(hit) = check_candidate(joined) {
            return Some(hit);
        }
    }
    None
}

/// Lexical include closure of `seeds` over `universe` (workspace-relative
/// header paths plus the seed files themselves). Sound because the C/C++
/// preprocessor never macro-expands an include operand (such forms are
/// rejected outright), so the reachable set is exactly this fixed point.
/// Unresolvable operands are skipped: they map to frontend
/// E-PP-INCLUDE-NOT-FOUND diagnostics and cannot affect passing builds.
pub(crate) fn include_closure(
    canon_root: &Path,
    universe: &BTreeSet<String>,
    seeds: &[(String, String)],
    header_exts: &[String],
    dirs: &[String],
) -> DiagnosticResult<BTreeSet<String>> {
    let mut closure: BTreeSet<String> = BTreeSet::new();
    // Seeds that are themselves headers (forced includes) are captured too:
    // the frontend must find them even when nothing includes them.
    for (name, _) in seeds {
        let Some(dot) = name.rfind('.') else {
            continue;
        };
        let bare = &name[dot + 1..];
        if header_exts
            .iter()
            .any(|ext| bare.eq_ignore_ascii_case(ext.trim_start_matches('.')))
        {
            closure.insert(name.clone());
        }
    }
    let mut queued: BTreeSet<String> = seeds.iter().map(|(n, _)| n.clone()).collect();
    let mut queue: Vec<(String, String)> = seeds.to_vec();
    while let Some((logical, text)) = queue.pop() {
        for (target, is_angle) in scan_include_operands(&text) {
            let Some(next) =
                resolve_operand_on_disk(canon_root, universe, dirs, &logical, &target, is_angle)
            else {
                continue;
            };
            if !closure.contains(&next) && queued.insert(next.clone()) {
                closure.insert(next.clone());
                if let Some((_, seed_text)) = seeds.iter().find(|(n, _)| n == &next) {
                    queue.push((next, seed_text.clone()));
                    continue;
                }
                let bytes = fs::read(canon_root.join(&next)).map_err(|error| {
                    Diagnostic::project_config(
                        "E-PROJECT-DISCOVERY",
                        format!("cannot read header {next}: {error}"),
                        "ensure workspace headers are readable",
                    )
                })?;
                queue.push((next, String::from_utf8_lossy(&bytes).into_owned()));
            }
        }
    }
    Ok(closure)
}

/// Forced includes are build inputs, not discovered includes: resolve each
/// operand root-relative (the `-include` convention) or through the include
/// dirs, and seed the closure with its own include tree.
pub(crate) fn extend_seeds_with_forced_includes(
    canon_root: &Path,
    universe: &BTreeSet<String>,
    seeds: &mut Vec<(String, String)>,
    forced: &[String],
    dirs: &[String],
) {
    for inc in forced {
        let trimmed = inc.trim();
        let Some(rel) = normalize_rel_contained(Path::new(trimmed)) else {
            continue;
        };
        let mut resolved = None;
        if universe.contains(&rel) {
            resolved = Some(rel);
        } else {
            for dir in dirs {
                let joined = if dir == "." || dir.is_empty() {
                    Path::new(&rel).to_path_buf()
                } else {
                    let Some(norm_dir) = normalize_rel_contained(Path::new(dir)) else {
                        continue;
                    };
                    Path::new(&norm_dir).join(&rel)
                };
                if let Some(norm) = normalize_rel_contained(&joined) {
                    if universe.contains(&norm) {
                        resolved = Some(norm);
                        break;
                    }
                }
            }
        }
        let Some(rel) = resolved else {
            continue;
        };
        if seeds.iter().any(|(n, _)| *n == rel) {
            continue;
        };
        if let Ok(bytes) = std::fs::read(canon_root.join(&rel)) {
            seeds.push((rel, String::from_utf8_lossy(&bytes).into_owned()));
        }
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
        _physical.to_string_lossy().into_owned()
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
        if before.len() == after.len()
            && before.modified().ok() == after.modified().ok()
            && before.permissions().readonly() == after.permissions().readonly()
        {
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

// --- discovery ---
// Build-system auto-discovery (`go.mod`, `compile_commands.json`, `pyproject.toml`, `CMakeLists.txt`, `Cargo.toml`).

#[derive(Debug, Deserialize)]
struct CompileCommandEntry {
    directory: String,
    file: String,
    #[serde(default)]
    arguments: Vec<String>,
    #[serde(default)]
    command: Option<String>,
}

pub(crate) fn discover_cargo_root(root: PathBuf) -> DiagnosticResult<ProjectInput> {
    let canon_root = root.canonicalize().map_err(|error| {
        Diagnostic::project_config(
            "E-PROJECT-ROOT",
            format!("project root cannot be read: {error}"),
            "provide an existing project directory",
        )
    })?;
    let cargo_path = canon_root.join("Cargo.toml");
    let toml_text = fs::read_to_string(&cargo_path).map_err(|error| {
        Diagnostic::project_config(
            "E-PROJECT-DISCOVERY",
            format!("cannot read Cargo.toml in project root: {error}"),
            "ensure Cargo.toml exists at the workspace root",
        )
    })?;
    let pkg_name = parse_toml_section_string(&toml_text, "package", "name");
    let workspace_members = parse_toml_string_array(&toml_text, "workspace", "members");

    let mut crate_dirs: Vec<(String, PathBuf)> = Vec::new();
    if !workspace_members.is_empty() {
        for member in workspace_members {
            let member_path = canon_root.join(&member);
            if member_path.is_dir() && member_path.join("Cargo.toml").is_file() {
                let member_toml =
                    fs::read_to_string(member_path.join("Cargo.toml")).unwrap_or_default();
                let mname = parse_toml_section_string(&member_toml, "package", "name")
                    .unwrap_or_else(|| member.replace('/', "_"));
                crate_dirs.push((mname, member_path));
            }
        }
    }
    if canon_root.join("src").is_dir() || crate_dirs.is_empty() {
        crate_dirs.push((
            pkg_name.clone().unwrap_or_else(|| "crate".to_owned()),
            canon_root.clone(),
        ));
    }

    let mut all_files_set: BTreeSet<String> = BTreeSet::new();
    let mut modules: Vec<ModuleSpec> = Vec::new();
    let mut seen_ids: BTreeSet<String> = BTreeSet::new();

    for (crate_name, cdir) in crate_dirs {
        let src_dir = cdir.join("src");
        let scan_root = if src_dir.is_dir() {
            src_dir
        } else {
            cdir.clone()
        };
        let mut rs_files = Vec::new();
        walk_files_by_ext(
            &canon_root,
            &scan_root,
            &[".rs"],
            &["target", "tests", "benches", "examples"],
            &mut rs_files,
        )?;
        rs_files.sort();
        if rs_files.is_empty() {
            continue;
        }
        let id = crate_name.clone();
        if seen_ids.insert(id.clone()) {
            for f in &rs_files {
                all_files_set.insert(f.clone());
            }
            let rel_dir = cdir
                .strip_prefix(&canon_root)
                .ok()
                .map(|p| {
                    p.components()
                        .map(|c| c.as_os_str().to_string_lossy().into_owned())
                        .collect::<Vec<_>>()
                        .join("/")
                })
                .filter(|s| !s.is_empty());
            modules.push(ModuleSpec {
                id,
                dir: rel_dir,
                files: rs_files,
                include_dirs: Vec::new(),
                defines: BTreeMap::new(),
                language_profile: String::new(),
                exports: Vec::new(),
                imports: Vec::new(),
                target_triple: None,
                abi: None,
            });
        }
    }

    if all_files_set.is_empty() {
        return Err(Diagnostic::project_config(
            "E-PROJECT-DISCOVERY",
            "no Rust source files discovered under Cargo.toml root",
            "add src/main.rs or src/lib.rs under the Cargo.toml root",
        ));
    }
    modules.sort_by(|a, b| a.id.cmp(&b.id));
    let all_files: Vec<String> = all_files_set.into_iter().collect();

    Ok(ProjectInput {
        root: canon_root,
        manifest: Manifest {
            language_profile: LANG_RUST.to_owned(),
            target: TARGET_NATIVE.to_owned(),
            files: all_files,
        },
        workspace: Some(WorkspaceConfig {
            discovery: DiscoveryMode::CargoToml,
            module_path: pkg_name,
            modules,
            include_dirs: Vec::new(),
            defines: BTreeMap::new(),
            forced_includes: Vec::new(),
            stdlib: true,
            entry_module: None,
            schema_version: None,
            abi: None,
            target_triple: None,
            std: None,
            freestanding: false,
            unsigned_char: false,
            short_wchar: false,
            undefs: Vec::new(),
            codegen_flags: Vec::new(),
        }),
    })
}

pub(crate) fn discover_auto_root(root: PathBuf) -> DiagnosticResult<ProjectInput> {
    let manifest = root.join("project.json");
    if manifest.is_file() {
        return load_manifest_file(&manifest);
    }
    let gomod = root.join("go.mod");
    if gomod.is_file() {
        return discover_go_mod_root(root);
    }
    let cargo = root.join("Cargo.toml");
    if cargo.is_file() {
        return discover_cargo_root(root);
    }
    let pyproject = root.join("pyproject.toml");
    if pyproject.is_file() {
        return discover_pyproject_root(root);
    }
    let ccdb = root.join("compile_commands.json");
    if ccdb.is_file() {
        return discover_compile_commands(root, ccdb);
    }
    let cmake = root.join("CMakeLists.txt");
    if cmake.is_file() {
        return discover_cmake_root(root);
    }
    Err(Diagnostic::project_config(
        "E-PROJECT-DISCOVERY",
        "project root contains none of project.json, go.mod, Cargo.toml, pyproject.toml, compile_commands.json, or CMakeLists.txt",
        "provide --manifest, --compile-commands, or a supported workspace root",
    ))
}

pub(crate) fn discover_go_mod_root(root: PathBuf) -> DiagnosticResult<ProjectInput> {
    let canon_root = root.canonicalize().map_err(|error| {
        Diagnostic::project_config(
            "E-PROJECT-ROOT",
            format!("project root cannot be read: {error}"),
            "provide an existing project directory",
        )
    })?;
    let gomod_path = canon_root.join("go.mod");
    let gomod_text = fs::read_to_string(&gomod_path).map_err(|error| {
        Diagnostic::project_config(
            "E-PROJECT-DISCOVERY",
            format!("cannot read go.mod in project root: {error}"),
            "ensure go.mod exists at the workspace root",
        )
    })?;
    let module_path = parse_go_mod_module_path(&gomod_text).ok_or_else(|| {
        Diagnostic::project_config(
            "E-PROJECT-DISCOVERY",
            "go.mod does not declare a valid module path",
            "add a `module <path>` directive to go.mod",
        )
    })?;

    let mut pkg_files: BTreeMap<String, Vec<String>> = BTreeMap::new();
    walk_go_packages(&canon_root, &canon_root, &mut pkg_files)?;

    if pkg_files.is_empty() {
        return Err(Diagnostic::project_config(
            "E-PROJECT-DISCOVERY",
            "no Go source files discovered under go.mod root",
            "add at least one non-test .go source file",
        ));
    }

    let mut modules = Vec::new();
    let mut all_files = Vec::new();
    for (rel_dir, mut files) in pkg_files {
        files.sort();
        let mod_id = if rel_dir.is_empty() {
            module_path.clone()
        } else {
            format!("{module_path}/{rel_dir}")
        };
        all_files.extend(files.iter().cloned());
        modules.push(ModuleSpec {
            id: mod_id,
            dir: (!rel_dir.is_empty()).then_some(rel_dir),
            files,
            include_dirs: Vec::new(),
            defines: BTreeMap::new(),
            language_profile: String::new(),
            exports: Vec::new(),
            imports: Vec::new(),
            target_triple: None,
            abi: None,
        });
    }
    all_files.sort();

    Ok(ProjectInput {
        root: canon_root,
        manifest: Manifest {
            language_profile: LANG_GO.to_owned(),
            target: TARGET_NATIVE.to_owned(),
            files: all_files,
        },
        workspace: Some(WorkspaceConfig {
            discovery: DiscoveryMode::GoMod,
            module_path: Some(module_path),
            modules,
            include_dirs: Vec::new(),
            defines: BTreeMap::new(),
            forced_includes: Vec::new(),
            stdlib: true,
            entry_module: None,
            schema_version: None,
            abi: None,
            target_triple: None,
            std: None,
            freestanding: false,
            unsigned_char: false,
            short_wchar: false,
            undefs: Vec::new(),
            codegen_flags: Vec::new(),
        }),
    })
}

pub(crate) fn discover_compile_commands(
    root: PathBuf,
    cc_path: PathBuf,
) -> DiagnosticResult<ProjectInput> {
    let canon_root = root.canonicalize().map_err(|error| {
        Diagnostic::project_config(
            "E-PROJECT-ROOT",
            format!("project root cannot be read: {error}"),
            "provide an existing project directory",
        )
    })?;
    let bytes = fs::read(&cc_path).map_err(|error| {
        Diagnostic::project_config(
            "E-PROJECT-DISCOVERY",
            format!("cannot read compile_commands.json: {error}"),
            "provide a valid compile_commands.json file",
        )
    })?;
    let entries: Vec<CompileCommandEntry> = serde_json::from_slice(&bytes).map_err(|error| {
        Diagnostic::project_config(
            "E-PROJECT-DISCOVERY",
            format!("invalid compile_commands.json: {error}"),
            "ensure compile_commands.json is a valid JSON array of compilation database entries",
        )
    })?;
    if entries.is_empty() {
        return Err(Diagnostic::project_config(
            "E-PROJECT-DISCOVERY",
            "compile_commands.json contains no translation units",
            "generate compile_commands.json with at least one C translation unit",
        ));
    }

    let mut modules = Vec::new();
    let mut all_files = Vec::new();
    let mut all_includes = Vec::new();
    let mut seen_all_includes = BTreeSet::new();
    let mut all_defines = BTreeMap::new();
    let mut all_undefs = Vec::new();
    let mut seen_undefs = BTreeSet::new();
    let mut all_forced_includes = Vec::new();
    let mut seen_forced_includes = BTreeSet::new();
    let mut all_codegen_flags = Vec::new();
    let mut seen_codegen_flags = BTreeSet::new();
    let mut stdlib = true;
    let mut freestanding = false;
    let mut unsigned_char = false;
    let mut short_wchar = false;
    let mut seen_mods = BTreeSet::new();
    let mut is_cpp = false;

    for entry in entries {
        let base_dir = PathBuf::from(&entry.directory);
        let raw_file = PathBuf::from(&entry.file);
        let joined = if raw_file.is_absolute() {
            raw_file
        } else {
            base_dir.join(raw_file)
        };
        let logical = canonical_relative_file(&canon_root, &joined)?;
        if is_cpp_source_ext(&logical) {
            is_cpp = true;
        }
        if !seen_mods.insert(logical.clone()) {
            return Err(Diagnostic::project_config(
                "E-PROJECT-MODULE-DUP",
                format!("compile_commands.json lists translation unit more than once: {logical}"),
                "remove duplicate entries for the same translation unit",
            ));
        }

        let argv = if !entry.arguments.is_empty() {
            entry.arguments
        } else if let Some(cmd) = entry.command {
            split_command_line(&cmd)
        } else {
            Vec::new()
        };
        if argv.iter().any(|a| {
            a.starts_with("-std=c++")
                || a.starts_with("-std=gnu++")
                || a.ends_with("clang++")
                || a.ends_with("g++")
                || a == "c++"
        }) {
            is_cpp = true;
        }

        let mut mod_includes = Vec::new();
        let mut mod_defines = BTreeMap::new();
        let mut i = 0;
        while i < argv.len() {
            let arg = &argv[i];
            if arg == "-I" || arg == "-isystem" {
                if let Some(inc) = argv.get(i + 1) {
                    if let Some(rel) = resolve_include_dir(&canon_root, &base_dir, inc)? {
                        if seen_all_includes.insert(rel.clone()) {
                            all_includes.push(rel.clone());
                        }
                        mod_includes.push(rel);
                    }
                    i += 2;
                    continue;
                }
            } else if let Some(rest) = arg.strip_prefix("-I") {
                if !rest.is_empty() {
                    if let Some(rel) = resolve_include_dir(&canon_root, &base_dir, rest)? {
                        if seen_all_includes.insert(rel.clone()) {
                            all_includes.push(rel.clone());
                        }
                        mod_includes.push(rel);
                    }
                }
            } else if let Some(rest) = arg.strip_prefix("-isystem") {
                if !rest.is_empty() {
                    if let Some(rel) = resolve_include_dir(&canon_root, &base_dir, rest)? {
                        if seen_all_includes.insert(rel.clone()) {
                            all_includes.push(rel.clone());
                        }
                        mod_includes.push(rel);
                    }
                }
            } else if arg == "-include" {
                if let Some(hdr) = argv.get(i + 1) {
                    let hpath = PathBuf::from(hdr);
                    let joined_h = if hpath.is_absolute() {
                        hpath
                    } else {
                        base_dir.join(hpath)
                    };
                    if let Ok(rel) = canonical_relative_file(&canon_root, &joined_h) {
                        if seen_forced_includes.insert(rel.clone()) {
                            all_forced_includes.push(rel);
                        }
                    }
                    i += 2;
                    continue;
                }
            } else if let Some(rest) = arg.strip_prefix("-include") {
                if !rest.is_empty() {
                    let hpath = PathBuf::from(rest);
                    let joined_h = if hpath.is_absolute() {
                        hpath
                    } else {
                        base_dir.join(hpath)
                    };
                    if let Ok(rel) = canonical_relative_file(&canon_root, &joined_h) {
                        if seen_forced_includes.insert(rel.clone()) {
                            all_forced_includes.push(rel);
                        }
                    }
                }
            } else if arg == "-nostdinc" {
                stdlib = false;
            } else if arg == "-ffreestanding" {
                freestanding = true;
            } else if arg == "-funsigned-char" {
                unsigned_char = true;
            } else if arg == "-fshort-wchar" {
                short_wchar = true;
            } else if arg == "-D" {
                if let Some(def) = argv.get(i + 1) {
                    let (k, v) = split_define(def);
                    mod_defines.insert(k.clone(), v.clone());
                    all_defines.insert(k, v);
                    i += 2;
                    continue;
                }
            } else if let Some(rest) = arg.strip_prefix("-D") {
                if !rest.is_empty() {
                    let (k, v) = split_define(rest);
                    mod_defines.insert(k.clone(), v.clone());
                    all_defines.insert(k, v);
                }
            } else if arg == "-U" {
                if let Some(name) = argv.get(i + 1) {
                    mod_defines.remove(name);
                    if seen_undefs.insert(name.clone()) {
                        all_undefs.push(name.clone());
                    }
                    i += 2;
                    continue;
                }
            } else if let Some(rest) = arg.strip_prefix("-U") {
                if !rest.is_empty() {
                    mod_defines.remove(rest);
                    if seen_undefs.insert(rest.to_owned()) {
                        all_undefs.push(rest.to_owned());
                    }
                }
            } else if utiny_base::workspace_model::is_allowlisted_codegen_flag(arg)
                && seen_codegen_flags.insert(arg.clone())
            {
                all_codegen_flags.push(arg.clone());
            }
            i += 1;
        }
        dedup_preserve_order(&mut mod_includes);
        all_files.push(logical.clone());
        modules.push(ModuleSpec {
            id: logical.clone(),
            dir: Path::new(&logical)
                .parent()
                .and_then(|p| p.to_str())
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned),
            files: vec![logical],
            include_dirs: mod_includes,
            defines: mod_defines,
            language_profile: String::new(),
            exports: Vec::new(),
            imports: Vec::new(),
            target_triple: None,
            abi: None,
        });
    }

    modules.sort_by(|a, b| a.id.cmp(&b.id));
    all_files.sort();
    let include_dirs: Vec<String> = all_includes;

    Ok(ProjectInput {
        root: canon_root,
        manifest: Manifest {
            language_profile: if is_cpp {
                LANG_CPP.to_owned()
            } else {
                LANG_C.to_owned()
            },
            target: TARGET_NATIVE.to_owned(),
            files: all_files,
        },
        workspace: Some(WorkspaceConfig {
            discovery: DiscoveryMode::CompileCommands,
            module_path: None,
            modules,
            include_dirs,
            defines: all_defines,
            forced_includes: all_forced_includes,
            stdlib,
            entry_module: None,
            schema_version: None,
            abi: None,
            target_triple: None,
            std: None,
            freestanding,
            unsigned_char,
            short_wchar,
            undefs: all_undefs,
            codegen_flags: all_codegen_flags,
        }),
    })
}

pub(crate) fn discover_pyproject_root(root: PathBuf) -> DiagnosticResult<ProjectInput> {
    let canon_root = root.canonicalize().map_err(|error| {
        Diagnostic::project_config(
            "E-PROJECT-ROOT",
            format!("project root cannot be read: {error}"),
            "provide an existing project directory",
        )
    })?;
    let pyproject_path = canon_root.join("pyproject.toml");
    let toml_text = fs::read_to_string(&pyproject_path).map_err(|error| {
        Diagnostic::project_config(
            "E-PROJECT-DISCOVERY",
            format!("cannot read pyproject.toml in project root: {error}"),
            "ensure pyproject.toml exists at the workspace root",
        )
    })?;
    let pkg_name = parse_toml_section_string(&toml_text, "project", "name");

    let mut py_files = Vec::new();
    walk_files_by_ext(
        &canon_root,
        &canon_root,
        &[".py"],
        &[
            "__pycache__",
            "venv",
            ".venv",
            "build",
            "dist",
            "tests",
            "test",
        ],
        &mut py_files,
    )?;
    if py_files.is_empty() {
        return Err(Diagnostic::project_config(
            "E-PROJECT-DISCOVERY",
            "no Python source files discovered under pyproject.toml root",
            "add at least one .py source file",
        ));
    }
    py_files.sort();

    let mut modules = Vec::new();
    let mut seen_ids = BTreeSet::new();
    for rel in &py_files {
        let stripped = rel.strip_prefix("src/").unwrap_or(rel.as_str());
        let without_ext = stripped.strip_suffix(".py").unwrap_or(stripped);
        let mod_id = if let Some(pkg) = without_ext.strip_suffix("/__init__") {
            pkg.replace('/', ".")
        } else if without_ext == "__init__" {
            pkg_name.clone().unwrap_or_else(|| "main".to_owned())
        } else {
            without_ext.replace('/', ".")
        };
        if !seen_ids.insert(mod_id.clone()) {
            return Err(Diagnostic::project_config(
                "E-PROJECT-MODULE-DUP",
                format!("duplicate Python module id discovered: {mod_id}"),
                "ensure each Python module path is unique",
            ));
        }
        modules.push(ModuleSpec {
            id: mod_id,
            dir: Path::new(rel)
                .parent()
                .and_then(|p| p.to_str())
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned),
            files: vec![rel.clone()],
            include_dirs: Vec::new(),
            defines: BTreeMap::new(),
            language_profile: String::new(),
            exports: Vec::new(),
            imports: Vec::new(),
            target_triple: None,
            abi: None,
        });
    }
    modules.sort_by(|a, b| a.id.cmp(&b.id));

    Ok(ProjectInput {
        root: canon_root,
        manifest: Manifest {
            language_profile: LANG_PYTHON.to_owned(),
            target: TARGET_NATIVE.to_owned(),
            files: py_files,
        },
        workspace: Some(WorkspaceConfig {
            discovery: DiscoveryMode::PyProject,
            module_path: pkg_name,
            modules,
            include_dirs: Vec::new(),
            defines: BTreeMap::new(),
            forced_includes: Vec::new(),
            stdlib: true,
            entry_module: None,
            schema_version: None,
            abi: None,
            target_triple: None,
            std: None,
            freestanding: false,
            unsigned_char: false,
            short_wchar: false,
            undefs: Vec::new(),
            codegen_flags: Vec::new(),
        }),
    })
}

pub(crate) fn discover_cmake_root(root: PathBuf) -> DiagnosticResult<ProjectInput> {
    let canon_root = root.canonicalize().map_err(|error| {
        Diagnostic::project_config(
            "E-PROJECT-ROOT",
            format!("project root cannot be read: {error}"),
            "provide an existing project directory",
        )
    })?;
    let cmake_path = canon_root.join("CMakeLists.txt");
    let cmake_text = fs::read_to_string(&cmake_path).map_err(|error| {
        Diagnostic::project_config(
            "E-PROJECT-DISCOVERY",
            format!("cannot read CMakeLists.txt in project root: {error}"),
            "ensure CMakeLists.txt exists at the workspace root",
        )
    })?;

    let mut include_dirs: Vec<String> = Vec::new();
    let mut seen_include_dirs: BTreeSet<String> = BTreeSet::new();
    let mut defines: BTreeMap<String, String> = BTreeMap::new();
    let mut discovered_sources: BTreeSet<String> = BTreeSet::new();

    for (cmd_name, args) in parse_cmake_commands(&cmake_text) {
        let lower = cmd_name.to_ascii_lowercase();
        match lower.as_str() {
            "include_directories" => {
                for a in args {
                    if is_cmake_keyword(&a) {
                        continue;
                    }
                    let cleaned = clean_cmake_path_arg(&a);
                    if let Some(rel) = resolve_include_dir(&canon_root, &canon_root, &cleaned)? {
                        if seen_include_dirs.insert(rel.clone()) {
                            include_dirs.push(rel);
                        }
                    }
                }
            }
            "target_include_directories" => {
                for a in args.into_iter().skip(1) {
                    if is_cmake_keyword(&a) {
                        continue;
                    }
                    let cleaned = clean_cmake_path_arg(&a);
                    if let Some(rel) = resolve_include_dir(&canon_root, &canon_root, &cleaned)? {
                        if seen_include_dirs.insert(rel.clone()) {
                            include_dirs.push(rel);
                        }
                    }
                }
            }
            "add_definitions" | "add_compile_definitions" => {
                for a in args {
                    let def = a.strip_prefix("-D").unwrap_or(&a);
                    if !def.is_empty() && !def.starts_with('-') {
                        let (k, v) = split_define(def);
                        defines.insert(k, v);
                    }
                }
            }
            "target_compile_definitions" => {
                for a in args.into_iter().skip(1) {
                    if is_cmake_keyword(&a) {
                        continue;
                    }
                    let def = a.strip_prefix("-D").unwrap_or(&a);
                    if !def.is_empty() && !def.starts_with('-') {
                        let (k, v) = split_define(def);
                        defines.insert(k, v);
                    }
                }
            }
            "add_executable" | "add_library" => {
                for a in args.into_iter().skip(1) {
                    if is_cmake_keyword(&a) {
                        continue;
                    }
                    let cleaned = clean_cmake_path_arg(&a);
                    if is_cpp_source_ext(&cleaned) {
                        let full = canon_root.join(&cleaned);
                        if full.is_file() {
                            let rel = canonical_relative_file(&canon_root, &full)?;
                            discovered_sources.insert(rel);
                        }
                    }
                }
            }
            _ => {}
        }
    }

    if discovered_sources.is_empty() {
        let mut scanned = Vec::new();
        walk_files_by_ext(
            &canon_root,
            &canon_root,
            &[".cpp", ".cc", ".cxx"],
            &["build", "tests", "test", "examples", "bench"],
            &mut scanned,
        )?;
        for s in scanned {
            discovered_sources.insert(s);
        }
    }
    if discovered_sources.is_empty() {
        return Err(Diagnostic::project_config(
            "E-PROJECT-DISCOVERY",
            "no C++ source files discovered under CMakeLists.txt root",
            "list .cpp/.cc/.cxx sources in CMakeLists.txt or provide a project.json manifest",
        ));
    }

    let all_files: Vec<String> = discovered_sources.into_iter().collect();
    let modules: Vec<ModuleSpec> = all_files
        .iter()
        .map(|f| ModuleSpec {
            id: f.clone(),
            dir: Path::new(f)
                .parent()
                .and_then(|p| p.to_str())
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned),
            files: vec![f.clone()],
            include_dirs: include_dirs.clone(),
            defines: defines.clone(),
            language_profile: String::new(),
            exports: Vec::new(),
            imports: Vec::new(),
            target_triple: None,
            abi: None,
        })
        .collect();

    Ok(ProjectInput {
        root: canon_root,
        manifest: Manifest {
            language_profile: LANG_CPP.to_owned(),
            target: TARGET_NATIVE.to_owned(),
            files: all_files,
        },
        workspace: Some(WorkspaceConfig {
            discovery: DiscoveryMode::CMake,
            module_path: None,
            modules,
            include_dirs,
            defines,
            forced_includes: Vec::new(),
            stdlib: true,
            entry_module: None,
            schema_version: None,
            abi: None,
            target_triple: None,
            std: None,
            freestanding: false,
            unsigned_char: false,
            short_wchar: false,
            undefs: Vec::new(),
            codegen_flags: Vec::new(),
        }),
    })
}

pub(crate) fn resolve_include_dir(
    canon_root: &Path,
    base_dir: &Path,
    inc: &str,
) -> DiagnosticResult<Option<String>> {
    let raw = PathBuf::from(inc);
    let joined = if raw.is_absolute() {
        raw
    } else {
        base_dir.join(raw)
    };
    if !joined.exists() {
        return Ok(None);
    }
    let meta = fs::symlink_metadata(&joined).map_err(|error| {
        Diagnostic::project_config(
            "E-PROJECT-DISCOVERY",
            format!("include dir {inc} cannot be read: {error}"),
            "check -I include directories",
        )
    })?;
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return Err(Diagnostic::project_config(
            "E-PROJECT-NONREGULAR-FILE",
            format!("include path is not a regular directory: {inc}"),
            "avoid symlink include directories",
        ));
    }
    let phys = joined.canonicalize().map_err(|error| {
        Diagnostic::project_config(
            "E-PROJECT-PATH-ESCAPE",
            format!("include dir {inc} cannot be resolved: {error}"),
            "keep include directories within the project root",
        )
    })?;
    let rel = phys.strip_prefix(canon_root).map_err(|_| {
        Diagnostic::project_config(
            "E-PROJECT-PATH-ESCAPE",
            format!("include dir escapes project root: {inc}"),
            "keep all -I include directories within the project root",
        )
    })?;
    let s = rel
        .components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join("/");
    if s.is_empty() {
        Ok(Some(".".to_owned()))
    } else {
        Ok(Some(s))
    }
}

pub(crate) fn parse_go_mod_module_path(text: &str) -> Option<String> {
    for line in text.lines() {
        let trimmed = line.split("//").next().unwrap_or("").trim();
        if let Some(rest) = trimmed.strip_prefix("module") {
            if rest.starts_with(char::is_whitespace) {
                let path = rest.trim().trim_matches('"');
                if !path.is_empty() && !path.contains(char::is_whitespace) {
                    return Some(path.to_owned());
                }
            }
        }
    }
    None
}

pub(crate) fn should_skip_dir_name(name: &str) -> bool {
    name.starts_with('.')
        || name.starts_with('_')
        || matches!(name, "vendor" | "testdata" | "target" | "node_modules")
}

pub(crate) fn walk_go_packages(
    canon_root: &Path,
    dir: &Path,
    out: &mut BTreeMap<String, Vec<String>>,
) -> DiagnosticResult<()> {
    let mut entries: Vec<_> = fs::read_dir(dir)
        .map_err(|error| {
            Diagnostic::project_config(
                "E-PROJECT-DISCOVERY",
                format!("cannot read directory {}: {error}", dir.display()),
                "ensure workspace directories are readable",
            )
        })?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| {
            Diagnostic::project_config(
                "E-PROJECT-DISCOVERY",
                format!("directory iteration failed: {error}"),
                "ensure workspace directories are readable",
            )
        })?;
    entries.sort_by_key(|e| e.file_name());

    for entry in entries {
        let name = entry.file_name().to_string_lossy().into_owned();
        let path = entry.path();
        let meta = fs::symlink_metadata(&path).map_err(|error| {
            Diagnostic::project_config(
                "E-PROJECT-DISCOVERY",
                format!("cannot stat {}: {error}", path.display()),
                "ensure workspace entries are accessible",
            )
        })?;
        if meta.file_type().is_symlink() {
            if name.ends_with(".go") || meta.is_dir() {
                return Err(Diagnostic::project_config(
                    "E-PROJECT-NONREGULAR-FILE",
                    format!("symlink is disallowed in workspace discovery: {name}"),
                    "replace symlinks with regular files inside the project root",
                ));
            }
            continue;
        }
        if meta.is_dir() {
            if should_skip_dir_name(&name) {
                continue;
            }
            walk_go_packages(canon_root, &path, out)?;
        } else if meta.is_file() && name.ends_with(".go") && !name.ends_with("_test.go") {
            let bytes = fs::read(&path).unwrap_or_default();
            if !go_build_tags_compatible(&bytes) {
                continue;
            }
            let rel_path = path
                .strip_prefix(canon_root)
                .expect("under root")
                .components()
                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                .collect::<Vec<_>>()
                .join("/");
            let rel_dir = path
                .parent()
                .and_then(|p| p.strip_prefix(canon_root).ok())
                .map(|p| {
                    p.components()
                        .map(|c| c.as_os_str().to_string_lossy().into_owned())
                        .collect::<Vec<_>>()
                        .join("/")
                })
                .unwrap_or_default();
            out.entry(rel_dir).or_default().push(rel_path);
        }
    }
    Ok(())
}

pub(crate) fn go_build_tags_compatible(bytes: &[u8]) -> bool {
    let Ok(text) = std::str::from_utf8(bytes) else {
        return true;
    };
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("package ") {
            break;
        }
        if let Some(expr) = trimmed.strip_prefix("//go:build ") {
            let e = expr.trim();
            let has_cgo = e
                .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                .any(|tok| tok == "cgo");
            if e == "ignore"
                || e == "!go1.18"
                || e.contains("windows")
                || e.contains("plan9")
                || e.contains("js")
                || e.contains("wasm")
                || has_cgo
            {
                return false;
            }
        }
    }
    true
}

pub(crate) fn walk_headers_by_ext(
    canon_root: &Path,
    dir: &Path,
    header_exts: &[String],
    out: &mut BTreeSet<String>,
) -> DiagnosticResult<()> {
    let mut entries: Vec<_> = fs::read_dir(dir)
        .map_err(|error| {
            Diagnostic::project_config(
                "E-PROJECT-DISCOVERY",
                format!("cannot read directory {}: {error}", dir.display()),
                "ensure workspace directories are readable",
            )
        })?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| {
            Diagnostic::project_config(
                "E-PROJECT-DISCOVERY",
                format!("directory iteration failed: {error}"),
                "ensure workspace directories are readable",
            )
        })?;
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        let name = entry.file_name().to_string_lossy().into_owned();
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.file_type().is_symlink() {
            continue;
        }
        if meta.is_dir() {
            if should_skip_dir_name(&name) {
                continue;
            }
            walk_headers_by_ext(canon_root, &path, header_exts, out)?;
        } else if meta.is_file() && header_exts.iter().any(|ext| name.ends_with(ext.as_str())) {
            let rel = path
                .strip_prefix(canon_root)
                .expect("under root")
                .components()
                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                .collect::<Vec<_>>()
                .join("/");
            out.insert(rel);
        }
    }
    Ok(())
}

pub(crate) fn split_define(raw: &str) -> (String, String) {
    if let Some((k, v)) = raw.split_once('=') {
        (k.to_owned(), v.to_owned())
    } else {
        (raw.to_owned(), "1".to_owned())
    }
}

pub(crate) fn split_command_line(cmd: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    let mut chars = cmd.chars();
    while let Some(c) = chars.next() {
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => {
                if c == '\\' {
                    if let Some(next) = chars.next() {
                        cur.push(next);
                    }
                } else {
                    cur.push(c);
                }
            }
            None if c == '\'' || c == '"' => quote = Some(c),
            None if c.is_whitespace() => {
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
            }
            None => cur.push(c),
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

pub(crate) fn is_cpp_source_ext(path: &str) -> bool {
    path.ends_with(".cpp")
        || path.ends_with(".cc")
        || path.ends_with(".cxx")
        || path.ends_with(".C")
}

pub(crate) fn walk_files_by_ext(
    canon_root: &Path,
    dir: &Path,
    exts: &[&str],
    skip_dirs: &[&str],
    out: &mut Vec<String>,
) -> DiagnosticResult<()> {
    let mut entries: Vec<_> = fs::read_dir(dir)
        .map_err(|error| {
            Diagnostic::project_config(
                "E-PROJECT-DISCOVERY",
                format!("cannot read directory {}: {error}", dir.display()),
                "ensure workspace directories are readable",
            )
        })?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| {
            Diagnostic::project_config(
                "E-PROJECT-DISCOVERY",
                format!("directory iteration failed: {error}"),
                "ensure workspace directories are readable",
            )
        })?;
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        let name = entry.file_name().to_string_lossy().into_owned();
        let path = entry.path();
        let meta = fs::symlink_metadata(&path).map_err(|error| {
            Diagnostic::project_config(
                "E-PROJECT-DISCOVERY",
                format!("cannot stat {}: {error}", path.display()),
                "ensure workspace entries are accessible",
            )
        })?;
        if meta.file_type().is_symlink() {
            if meta.is_dir() || exts.iter().any(|ext| name.ends_with(ext)) {
                return Err(Diagnostic::project_config(
                    "E-PROJECT-NONREGULAR-FILE",
                    format!("symlink is disallowed in workspace discovery: {name}"),
                    "replace symlinks with regular files inside the project root",
                ));
            }
            continue;
        }
        if meta.is_dir() {
            if should_skip_dir_name(&name) || skip_dirs.contains(&name.as_str()) {
                continue;
            }
            walk_files_by_ext(canon_root, &path, exts, skip_dirs, out)?;
        } else if meta.is_file() && exts.iter().any(|ext| name.ends_with(ext)) {
            let rel = path
                .strip_prefix(canon_root)
                .expect("under root")
                .components()
                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                .collect::<Vec<_>>()
                .join("/");
            out.push(rel);
        }
    }
    Ok(())
}

pub(crate) fn parse_toml_section_string(text: &str, section: &str, key: &str) -> Option<String> {
    let mut current_section = String::new();
    for line in text.lines() {
        let trimmed = line.split('#').next().unwrap_or("").trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some(sec) = trimmed.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
            current_section = sec.trim().to_owned();
            continue;
        }
        if current_section == section {
            if let Some((k, v)) = trimmed.split_once('=') {
                if k.trim() == key {
                    let val = v.trim();
                    if let Some(unq) = val
                        .strip_prefix('"')
                        .and_then(|s| s.strip_suffix('"'))
                        .or_else(|| val.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')))
                    {
                        return Some(unq.to_owned());
                    }
                }
            }
        }
    }
    None
}

pub(crate) fn parse_toml_string_array(text: &str, section: &str, key: &str) -> Vec<String> {
    let mut current_section = String::new();
    let mut collecting = false;
    let mut buf = String::new();
    for line in text.lines() {
        let trimmed = line.split('#').next().unwrap_or("").trim();
        if trimmed.is_empty() {
            continue;
        }
        if !collecting {
            if let Some(sec) = trimmed.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
                current_section = sec.trim().to_owned();
                continue;
            }
            if current_section == section {
                if let Some((k, v)) = trimmed.split_once('=') {
                    if k.trim() == key {
                        buf.push_str(v.trim());
                        if v.contains(']') {
                            break;
                        }
                        collecting = true;
                    }
                }
            }
        } else {
            buf.push(' ');
            buf.push_str(trimmed);
            if trimmed.contains(']') {
                break;
            }
        }
    }
    let Some(start) = buf.find('[') else {
        return Vec::new();
    };
    let Some(end) = buf.rfind(']') else {
        return Vec::new();
    };
    buf[start + 1..end]
        .split(',')
        .filter_map(|item| {
            let t = item.trim();
            t.strip_prefix('"')
                .and_then(|s| s.strip_suffix('"'))
                .or_else(|| t.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')))
                .map(ToOwned::to_owned)
        })
        .collect()
}

pub(crate) fn parse_cmake_commands(text: &str) -> Vec<(String, Vec<String>)> {
    let mut cleaned = String::new();
    for line in text.lines() {
        let no_comment = line.split('#').next().unwrap_or("");
        cleaned.push_str(no_comment);
        cleaned.push('\n');
    }
    let mut cmds = Vec::new();
    let bytes = cleaned.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        let name_start = i;
        while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
            i += 1;
        }
        let name = cleaned[name_start..i].to_owned();
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if !name.is_empty() && i < bytes.len() && bytes[i] == b'(' {
            i += 1;
            let arg_start = i;
            let mut depth = 1_usize;
            let mut in_quote = false;
            while i < bytes.len() && depth > 0 {
                let b = bytes[i];
                if b == b'"' && (i == 0 || bytes[i - 1] != b'\\') {
                    in_quote = !in_quote;
                } else if !in_quote {
                    if b == b'(' {
                        depth += 1;
                    } else if b == b')' {
                        depth -= 1;
                        if depth == 0 {
                            break;
                        }
                    }
                }
                i += 1;
            }
            let raw_args = &cleaned[arg_start..i];
            if i < bytes.len() && bytes[i] == b')' {
                i += 1;
            }
            cmds.push((name, split_command_line(raw_args)));
        } else {
            i += 1;
        }
    }
    cmds
}

pub(crate) fn is_cmake_keyword(arg: &str) -> bool {
    matches!(
        arg,
        "PUBLIC"
            | "PRIVATE"
            | "INTERFACE"
            | "STATIC"
            | "SHARED"
            | "MODULE"
            | "OBJECT"
            | "ALIAS"
            | "IMPORTED"
            | "SYSTEM"
            | "BEFORE"
            | "AFTER"
            | "WIN32"
            | "MACOSX_BUNDLE"
            | "EXCLUDE_FROM_ALL"
    )
}

pub(crate) fn clean_cmake_path_arg(arg: &str) -> String {
    let mut s = arg.trim().trim_matches('"').to_owned();
    for prefix in [
        "${CMAKE_CURRENT_SOURCE_DIR}/",
        "${PROJECT_SOURCE_DIR}/",
        "${CMAKE_SOURCE_DIR}/",
        "$<BUILD_INTERFACE:${CMAKE_CURRENT_SOURCE_DIR}/",
        "$<BUILD_INTERFACE:${PROJECT_SOURCE_DIR}/",
    ] {
        if let Some(rest) = s.strip_prefix(prefix) {
            s = rest.trim_end_matches('>').to_owned();
        }
    }
    if matches!(
        s.as_str(),
        "${CMAKE_CURRENT_SOURCE_DIR}" | "${PROJECT_SOURCE_DIR}" | "${CMAKE_SOURCE_DIR}"
    ) {
        return ".".to_owned();
    }
    s
}

// --- manifest ---
// Manifest v1/v2 loading and validation.

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RawWorkspaceManifest {
    pub(crate) language_profile: String,
    pub(crate) target: String,
    #[serde(default)]
    pub(crate) files: Vec<String>,
    #[serde(default)]
    pub(crate) discovery: Option<DiscoveryMode>,
    #[serde(default)]
    pub(crate) module_path: Option<String>,
    #[serde(default)]
    pub(crate) modules: Vec<ModuleSpec>,
    #[serde(default)]
    pub(crate) include_dirs: Vec<String>,
    #[serde(default)]
    pub(crate) defines: BTreeMap<String, String>,
    #[serde(default)]
    pub(crate) forced_includes: Vec<String>,
    #[serde(default)]
    pub(crate) stdlib: Option<bool>,
    #[serde(default)]
    pub(crate) entry_module: Option<String>,
    #[serde(default)]
    pub(crate) schema_version: Option<u32>,
    #[serde(default)]
    pub(crate) abi: Option<String>,
    #[serde(default)]
    pub(crate) target_triple: Option<String>,
    #[serde(default)]
    pub(crate) std: Option<String>,
    #[serde(default)]
    pub(crate) freestanding: bool,
    #[serde(default)]
    pub(crate) unsigned_char: bool,
    #[serde(default)]
    pub(crate) short_wchar: bool,
    #[serde(default)]
    pub(crate) undefs: Vec<String>,
    #[serde(default)]
    pub(crate) codegen_flags: Vec<String>,
}

pub(crate) fn load_manifest_file(path: &Path) -> DiagnosticResult<ProjectInput> {
    load_manifest_file_with_registry(path, FrontendRegistry::builtin())
}

pub(crate) fn load_manifest_file_with_registry(
    path: &Path,
    registry: &FrontendRegistry,
) -> DiagnosticResult<ProjectInput> {
    let bytes = fs::read(path).map_err(|error| {
        Diagnostic::project_config(
            "E-PROJECT-MANIFEST",
            format!("manifest cannot be read: {error}"),
            "provide a readable project.json manifest",
        )
    })?;
    let raw: RawWorkspaceManifest = serde_json::from_slice(&bytes).map_err(|error| {
        Diagnostic::project_config(
            "E-PROJECT-MANIFEST",
            format!("manifest is not valid JSON or contains unknown fields: {error}"),
            "check manifest syntax against the language profile schema",
        )
    })?;
    let root = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
        .to_path_buf();

    let schema_version = raw.schema_version.unwrap_or(1);
    if schema_version == MANIFEST_SCHEMA_VERSION {
        return load_v2(root, raw, registry);
    }
    if schema_version != 1 {
        return Err(version_missing(format!(
            "unsupported workspace manifest schema_version: {schema_version}"
        )));
    }
    load_v1(root, raw, registry)
}

/// Loads a v1 manifest: no schema_version, one language_profile for the whole
/// workspace, byte-identical to the pre-v2 behavior (BOUND-13).
fn validate_language_standard(profile: &str, std_flag: &str) -> DiagnosticResult<()> {
    let std_flag = std_flag.trim();
    let canonical = utiny_frontends::profiles::canonical_profile(profile).0;
    match canonical {
        "c" => match std_flag {
            "c11" | "c23" | "gnu11" | "c11-native" => Ok(()),
            _ => Err(Diagnostic::project_config(
                "E-PROJECT-MANIFEST",
                format!("unsupported `--std {std_flag}` for language profile `{profile}`"),
                "supported C standards are `c11`, `c23`, `gnu11`, or `c11-native`",
            )),
        },
        "cpp" => match std_flag {
            "c++17" | "c++20" | "c++23" | "gnu++17" | "gnu++20" | "gnu++23" => Ok(()),
            _ => Err(Diagnostic::project_config(
                "E-PROJECT-MANIFEST",
                format!("unsupported `--std {std_flag}` for language profile `{profile}`"),
                "supported C++ standards are `c++17`, `c++20`, `c++23`, `gnu++17`, `gnu++20`, or `gnu++23`",
            )),
        },
        "go" => match std_flag {
            "go1.22" | "go122" | "go1.24" | "go124" | "go1.27" | "go127" => Ok(()),
            _ => Err(Diagnostic::project_config(
                "E-PROJECT-MANIFEST",
                format!("unsupported `--std {std_flag}` for language profile `{profile}`"),
                "supported Go standards are `go1.22`, `go122`, `go1.24`, `go124`, `go1.27`, or `go127`",
            )),
        },
        "rust" => match std_flag {
            "2024" | "2021" | "2018" | "rust2024" | "rust2021" => Ok(()),
            _ => Err(Diagnostic::project_config(
                "E-PROJECT-MANIFEST",
                format!("unsupported `--std {std_flag}` for language profile `{profile}`"),
                "supported Rust editions are `2024`, `2021`, `2018`, `rust2024`, or `rust2021`",
            )),
        },
        _ => Err(Diagnostic::project_config(
            "E-PROJECT-MANIFEST",
            format!("language profile `{profile}` does not support `--std {std_flag}`"),
            "omit `--std` for this language profile",
        )),
    }
}

fn load_v1(
    root: PathBuf,
    raw: RawWorkspaceManifest,
    registry: &FrontendRegistry,
) -> DiagnosticResult<ProjectInput> {
    let ws_canonical = utiny_frontends::profiles::canonical_profile(&raw.language_profile).0;
    let mixed_profiles = raw.modules.iter().any(|m| {
        !m.language_profile.is_empty()
            && utiny_frontends::profiles::canonical_profile(&m.language_profile).0 != ws_canonical
    });
    if mixed_profiles {
        return Err(version_missing(format!(
            "modules of this {} workspace use more than one language_profile; mixed-language workspaces require schema_version 2",
            raw.language_profile
        )));
    }
    let v2_only_fields = raw.abi.is_some()
        || raw.target_triple.is_some()
        || raw.modules.iter().any(|m| {
            !m.exports.is_empty()
                || !m.imports.is_empty()
                || m.target_triple.is_some()
                || m.abi.is_some()
        });
    if v2_only_fields {
        return Err(version_missing(
            "workspace manifest uses schema_version 2 ABI fields without declaring schema_version 2"
                .to_owned(),
        ));
    }

    let has_v3_fields = raw.discovery.is_some()
        || raw.module_path.is_some()
        || !raw.modules.is_empty()
        || !raw.include_dirs.is_empty()
        || !raw.defines.is_empty()
        || raw.stdlib.is_some()
        || raw.entry_module.is_some()
        || raw.std.is_some();

    let supports_ws = registry
        .lookup_descriptor(&raw.language_profile)
        .is_some_and(|d| d.supports_workspace_manifest);
    if !supports_ws {
        if has_v3_fields {
            return Err(Diagnostic::project_config(
                "E-PROJECT-MANIFEST",
                format!(
                    "0.3 workspace fields are not allowed in {} manifest",
                    raw.language_profile
                ),
                "use c11/0.3 or go1/0.3 for extended workspace fields, or remove them for 0.1/0.2",
            ));
        }
        return Ok(ProjectInput::from_manifest(
            root,
            Manifest {
                language_profile: raw.language_profile,
                target: raw.target,
                files: raw.files,
            },
        ));
    }

    validate_profile_with_registry(&raw.language_profile, registry)?;
    validate_target(&raw.target)?;
    validate_profile_target_pair_with_registry(&raw.language_profile, &raw.target, registry)?;
    if let Some(std_flag) = raw.std.as_deref() {
        validate_language_standard(&raw.language_profile, std_flag)?;
    }

    let std_override = raw.std;
    match raw.discovery.unwrap_or(DiscoveryMode::Explicit) {
        DiscoveryMode::GoMod => {
            discover_go_mod_root(root).map(|i| i.with_language_standard(std_override))
        }
        DiscoveryMode::CompileCommands => {
            let cc = root.join("compile_commands.json");
            discover_compile_commands(root, cc).map(|i| i.with_language_standard(std_override))
        }
        DiscoveryMode::PyProject => {
            discover_pyproject_root(root).map(|i| i.with_language_standard(std_override))
        }
        DiscoveryMode::CMake => {
            discover_cmake_root(root).map(|i| i.with_language_standard(std_override))
        }
        DiscoveryMode::CargoToml => {
            discover_cargo_root(root).map(|i| i.with_language_standard(std_override))
        }
        DiscoveryMode::Explicit => {
            let mut seen_ids = BTreeSet::new();
            let mut modules = raw.modules;
            if modules.is_empty() && !raw.files.is_empty() {
                modules.push(ModuleSpec {
                    id: raw.module_path.clone().unwrap_or_else(|| "main".to_owned()),
                    dir: None,
                    files: raw.files.clone(),
                    include_dirs: raw.include_dirs.clone(),
                    defines: raw.defines.clone(),
                    language_profile: raw.language_profile.clone(),
                    exports: Vec::new(),
                    imports: Vec::new(),
                    target_triple: None,
                    abi: None,
                });
            }
            let mut all_files = Vec::new();
            for m in &modules {
                if !seen_ids.insert(m.id.clone()) {
                    return Err(Diagnostic::project_config(
                        "E-PROJECT-MODULE-DUP",
                        format!("duplicate module id in workspace manifest: {}", m.id),
                        "assign each module a unique id",
                    ));
                }
                for f in &m.files {
                    validate_logical_path(f)?;
                    all_files.push(f.clone());
                }
                for inc in &m.include_dirs {
                    validate_logical_path(inc)?;
                }
            }
            for inc in &raw.include_dirs {
                validate_logical_path(inc)?;
            }
            for inc in &raw.forced_includes {
                validate_logical_path(inc)?;
            }
            if all_files.is_empty() {
                return Err(Diagnostic::project_config(
                    "E-PROJECT-EMPTY-MANIFEST",
                    "workspace manifest contains no source files",
                    "list source files in 'files' or 'modules'",
                ));
            }
            let codegen_flags =
                utiny_base::workspace_model::validate_codegen_flags(&raw.codegen_flags)?;
            let cfg = WorkspaceConfig {
                discovery: DiscoveryMode::Explicit,
                module_path: raw.module_path,
                modules,
                include_dirs: raw.include_dirs,
                defines: raw.defines,
                forced_includes: raw.forced_includes,
                stdlib: raw.stdlib.unwrap_or(true),
                entry_module: raw.entry_module,
                schema_version: None,
                abi: None,
                target_triple: None,
                std: std_override,
                freestanding: raw.freestanding,
                unsigned_char: raw.unsigned_char,
                short_wchar: raw.short_wchar,
                undefs: raw.undefs,
                codegen_flags,
            };
            Ok(ProjectInput {
                root,
                manifest: Manifest {
                    language_profile: raw.language_profile,
                    target: raw.target,
                    files: all_files,
                },
                workspace: Some(cfg),
            })
        }
    }
}

/// Workspace manifest schema that carries per-module language profiles.
pub(crate) const MANIFEST_SCHEMA_VERSION: u32 = 2;

pub(crate) fn abi_manifest_error(
    code: &str,
    stage: &str,
    message: String,
    help: String,
) -> Box<Diagnostic> {
    let mut diag = Diagnostic::project_config(code, message, help);
    diag.stage = stage.to_owned();
    diag
}

pub(crate) fn version_missing(message: String) -> Box<Diagnostic> {
    abi_manifest_error(
        "E-ABI-VERSION-MISSING",
        "module_load",
        message,
        "declare \"schema_version\": 2 and give every module an explicit language_profile for a mixed-language workspace (SPEC-ABI-001 7.5)"
            .to_owned(),
    )
}

fn ident_mismatch(message: String) -> Box<Diagnostic> {
    abi_manifest_error(
        "E-ABI-IDENT-MISMATCH",
        "link",
        message,
        "one workspace shares a single abi id and target triple; remove the per-module override (ABI-BOUND-15)"
            .to_owned(),
    )
}

pub(crate) fn manifest_error(message: String, help: &str) -> Box<Diagnostic> {
    Diagnostic::project_config("E-PROJECT-MANIFEST", message, help)
}

fn validate_target_triple(triple: &str) -> DiagnosticResult<()> {
    if SUPPORTED_TARGET_TRIPLES.contains(&triple) {
        return Ok(());
    }
    Err(abi_manifest_error(
        "E-ABI-TARGET-UNSUPPORTED",
        "link",
        format!("unsupported target triple in workspace manifest: {triple}"),
        format!("use one of: {}", SUPPORTED_TARGET_TRIPLES.join(", ")),
    ))
}

/// Builds the project input of a schema_version 2 mixed-language manifest.
///
/// Two shapes are legal (SPEC-ABI-001 7.5): an explicit `modules` list where
/// every module carries its own language_profile, or a `go_mod` /
/// `compile_commands` discovery whose discovered packages and translation
/// units become modules of the discovered profile under the workspace abi
/// identity. Other discovery modes keep the v1 single-profile shape.
pub(crate) fn load_v2(
    root: PathBuf,
    mut raw: RawWorkspaceManifest,
    registry: &FrontendRegistry,
) -> DiagnosticResult<ProjectInput> {
    let abi = raw.abi.clone().unwrap_or_else(|| ABI_ID.to_owned());
    if abi != ABI_ID {
        return Err(version_missing(format!(
            "unsupported abi id in workspace manifest: {abi:?}; this toolchain implements {ABI_ID}"
        )));
    }
    let workspace_triple = raw.target_triple.clone();
    let target = if raw.target == "native" {
        let triple = workspace_triple.as_deref().ok_or_else(|| {
            manifest_error(
                "target native requires a target_triple in a schema_version 2 manifest".to_owned(),
                &format!(
                    "add \"target_triple\": one of {}",
                    SUPPORTED_TARGET_TRIPLES.join(", ")
                ),
            )
        })?;
        validate_target_triple(triple)?;
        TARGET_NATIVE.to_owned()
    } else {
        validate_target(&raw.target)?;
        if let Some(triple) = workspace_triple.as_deref() {
            validate_target_triple(triple)?;
        }
        raw.target.clone()
    };
    validate_profile_with_registry(&raw.language_profile, registry)?;
    validate_profile_target_pair_with_registry(&raw.language_profile, &target, registry)?;

    match raw.discovery {
        Some(mode @ (DiscoveryMode::GoMod | DiscoveryMode::CompileCommands)) => {
            return load_v2_discovered(root, raw, mode, abi, target, workspace_triple, registry);
        }
        Some(DiscoveryMode::Explicit) | None => {}
        Some(mode) => {
            return Err(manifest_error(
                format!(
                    "schema_version 2 discovery supports \"go_mod\" and \"compile_commands\", not {mode:?}; other discovery modes stay on schema_version 1"
                ),
                "set discovery \"go_mod\" or \"compile_commands\" under schema_version 2, or drop schema_version for pyproject/cmake/cargo_toml discovery",
            ));
        }
    }

    if raw.modules.is_empty() && !raw.files.is_empty() {
        raw.modules.push(ModuleSpec {
            id: raw.module_path.clone().unwrap_or_else(|| "main".to_owned()),
            dir: None,
            files: raw.files.clone(),
            include_dirs: raw.include_dirs.clone(),
            defines: raw.defines.clone(),
            language_profile: raw.language_profile.clone(),
            exports: Vec::new(),
            imports: Vec::new(),
            target_triple: None,
            abi: None,
        });
    }
    if raw.modules.is_empty() {
        return Err(Diagnostic::project_config(
            "E-PROJECT-EMPTY-MANIFEST",
            "workspace manifest contains no modules or source files",
            "list modules with their files, or list source files in 'files'",
        ));
    }

    let mut profiles = Vec::with_capacity(raw.modules.len());
    for m in &raw.modules {
        let profile = if m.language_profile.is_empty() {
            raw.language_profile.clone()
        } else {
            m.language_profile.clone()
        };
        validate_profile_with_registry(&profile, registry)?;
        validate_profile_target_pair_with_registry(&profile, &target, registry)?;
        if let Some(triple) = m.target_triple.as_deref() {
            validate_target_triple(triple)?;
            if workspace_triple.as_deref() != Some(triple) {
                return Err(ident_mismatch(format!(
                    "module {:?} overrides target_triple {triple:?}, but the workspace shares {workspace_triple:?}",
                    m.id
                )));
            }
        }
        if let Some(module_abi) = m.abi.as_deref() {
            if module_abi != abi {
                return Err(ident_mismatch(format!(
                    "module {:?} overrides abi {module_abi:?}, but the workspace shares {abi:?}",
                    m.id
                )));
            }
        }
        profiles.push(profile);
    }

    let mut seen_ids = BTreeSet::new();
    let mut all_files = Vec::new();
    for (m, profile) in raw.modules.iter_mut().zip(profiles) {
        m.language_profile = profile;
        if !seen_ids.insert(m.id.clone()) {
            return Err(Diagnostic::project_config(
                "E-PROJECT-MODULE-DUP",
                format!("duplicate module id in workspace manifest: {}", m.id),
                "assign each module a unique id",
            ));
        }
        for f in &m.files {
            validate_logical_path(f)?;
            all_files.push(f.clone());
        }
        for inc in &m.include_dirs {
            validate_logical_path(inc)?;
        }
    }
    for inc in &raw.include_dirs {
        validate_logical_path(inc)?;
    }
    for inc in &raw.forced_includes {
        validate_logical_path(inc)?;
    }
    if all_files.is_empty() {
        return Err(Diagnostic::project_config(
            "E-PROJECT-EMPTY-MANIFEST",
            "workspace manifest contains no source files",
            "list source files in 'files' or 'modules'",
        ));
    }

    let entry_index = match raw.entry_module.as_deref() {
        Some(id) => raw.modules.iter().position(|m| m.id == id).ok_or_else(|| {
            manifest_error(
                format!("entry_module {id:?} does not name a listed module"),
                "set entry_module to one of the module ids in this manifest",
            )
        })?,
        None => 0,
    };
    let entry_profile = raw.modules[entry_index].language_profile.clone();
    if let Some(std_flag) = raw.std.as_deref() {
        validate_language_standard(&entry_profile, std_flag)?;
    }
    let codegen_flags = utiny_base::workspace_model::validate_codegen_flags(&raw.codegen_flags)?;
    let cfg = WorkspaceConfig {
        discovery: DiscoveryMode::Explicit,
        module_path: raw.module_path,
        modules: raw.modules,
        include_dirs: raw.include_dirs,
        defines: raw.defines,
        forced_includes: raw.forced_includes,
        stdlib: raw.stdlib.unwrap_or(true),
        entry_module: raw.entry_module,
        schema_version: Some(MANIFEST_SCHEMA_VERSION),
        abi: Some(abi),
        target_triple: workspace_triple,
        std: raw.std,
        freestanding: raw.freestanding,
        unsigned_char: raw.unsigned_char,
        short_wchar: raw.short_wchar,
        undefs: raw.undefs,
        codegen_flags,
    };
    Ok(ProjectInput {
        root,
        manifest: Manifest {
            language_profile: entry_profile,
            target,
            files: all_files,
        },
        workspace: Some(cfg),
    })
}

/// Upgrades a v1-shaped discovery result into the schema_version 2 shape:
/// the discovered packages or translation units all adopt the discovered
/// profile, and the workspace carries the v2 abi identity (SPEC-ABI-001 7.5).
pub(crate) fn load_v2_discovered(
    root: PathBuf,
    raw: RawWorkspaceManifest,
    mode: DiscoveryMode,
    abi: String,
    target: String,
    workspace_triple: Option<String>,
    registry: &FrontendRegistry,
) -> DiagnosticResult<ProjectInput> {
    if !raw.modules.is_empty() {
        return Err(manifest_error(
            "schema_version 2 discovery and explicit modules cannot be combined".to_owned(),
            "list modules explicitly and drop discovery, or keep discovery and drop \"modules\"",
        ));
    }
    if !raw.files.is_empty()
        || !raw.include_dirs.is_empty()
        || !raw.defines.is_empty()
        || !raw.forced_includes.is_empty()
    {
        return Err(manifest_error(
            "discovery scans the source tree; \"files\", \"include_dirs\", \"defines\" and \"forced_includes\" cannot be combined with it".to_owned(),
            "remove the explicit file lists, or list modules explicitly without discovery",
        ));
    }
    let mut input = if mode == DiscoveryMode::GoMod {
        discover_go_mod_root(root)
    } else {
        let cc_path = root.join("compile_commands.json");
        discover_compile_commands(root, cc_path)
    }?;
    let discovered_profile = input.manifest.language_profile.clone();
    validate_profile_with_registry(&discovered_profile, registry)?;
    validate_profile_target_pair_with_registry(&discovered_profile, &target, registry)?;
    if !raw.language_profile.is_empty()
        && utiny_frontends::profiles::canonical_profile(&raw.language_profile).0
            != utiny_frontends::profiles::canonical_profile(&discovered_profile).0
    {
        return Err(manifest_error(
            format!(
                "workspace language_profile {:?} does not match the {:?} profile that discovery produces",
                raw.language_profile, discovered_profile
            ),
            &format!(
                "declare \"language_profile\": {discovered_profile:?}, or drop the field to inherit the discovered profile"
            ),
        ));
    }
    let discovered_target = input.manifest.target.clone();
    if discovered_target != target {
        return Err(manifest_error(
            format!(
                "workspace target {target:?} does not match the {discovered_target:?} target that discovery produces"
            ),
            &format!(
                "drop \"target\" and \"target_triple\", or set \"target\": {discovered_target:?}"
            ),
        ));
    }
    let cfg = input
        .workspace
        .as_mut()
        .expect("discovery adapters always build a workspace config");
    for module in &mut cfg.modules {
        module.language_profile = discovered_profile.clone();
    }
    if let Some(entry) = raw.entry_module {
        if !cfg.modules.iter().any(|module| module.id == entry) {
            let ids = cfg
                .modules
                .iter()
                .map(|module| module.id.as_str())
                .collect::<Vec<_>>()
                .join(", ");
            return Err(manifest_error(
                format!("entry_module {entry:?} does not name a discovered module"),
                &format!("set entry_module to one of the discovered modules: {ids}"),
            ));
        }
        cfg.entry_module = Some(entry);
    }
    if let Some(std_flag) = raw.std.as_deref() {
        validate_language_standard(&discovered_profile, std_flag)?;
    }
    cfg.stdlib = raw.stdlib.unwrap_or(true);
    cfg.schema_version = Some(MANIFEST_SCHEMA_VERSION);
    cfg.abi = Some(abi);
    cfg.target_triple = workspace_triple;
    cfg.std = raw.std;
    cfg.freestanding |= raw.freestanding;
    cfg.unsigned_char |= raw.unsigned_char;
    cfg.short_wchar |= raw.short_wchar;
    for u in raw.undefs {
        if !cfg.undefs.contains(&u) {
            cfg.undefs.push(u);
        }
    }
    let extra_cg = utiny_base::workspace_model::validate_codegen_flags(&raw.codegen_flags)?;
    for f in extra_cg {
        if !cfg.codegen_flags.contains(&f) {
            cfg.codegen_flags.push(f);
        }
    }
    Ok(input)
}

#[cfg(test)]
mod tests {
    use crate::workspace::normalize_rel_contained;
    use std::path::Path;

    #[test]
    fn test_v2_m4_p1_03_normalize_rel_contained_rejects_escapes() {
        assert_eq!(normalize_rel_contained(Path::new("../root.h")), None);
        assert_eq!(normalize_rel_contained(Path::new("a/../../root.h")), None);
        assert_eq!(normalize_rel_contained(Path::new("/root.h")), None);
        assert_eq!(normalize_rel_contained(Path::new(".")), None);
        assert_eq!(normalize_rel_contained(Path::new("")), None);
        assert_eq!(
            normalize_rel_contained(Path::new("src/sub/../inc/a.h")),
            Some("src/inc/a.h".to_owned())
        );
    }

    #[test]
    fn test_v2_3a4_06_compile_commands_kernel_flags_and_allowlist() {
        let dir = std::env::temp_dir().join(format!("utiny-3a4-06-cc-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("inc")).expect("mkdir inc");
        std::fs::create_dir_all(dir.join("sysinc")).expect("mkdir sysinc");
        std::fs::write(dir.join("inc/pre.h"), "#define PRE_H 1\n").expect("write pre.h");
        std::fs::write(dir.join("a.c"), "int x = PRE_H;\n").expect("write a.c");
        let cc = serde_json::json!([{
            "directory": dir.to_string_lossy(),
            "file": "a.c",
            "arguments": [
                "clang", "-nostdinc", "-Iinc", "-isystem", "sysinc",
                "-include", "inc/pre.h", "-DFOO=1", "-UBAR",
                "-ffreestanding", "-funsigned-char", "-fshort-wchar",
                "-mcmodel=kernel", "-mno-red-zone", "-mno-sse", "-mno-mmx",
                "-mno-sse2", "-mno-80387", "-fno-PIE", "-c", "a.c"
            ]
        }]);
        let cc_path = dir.join("compile_commands.json");
        std::fs::write(&cc_path, cc.to_string()).expect("write cc");
        let input =
            crate::workspace::ProjectInput::from_compile_commands(dir.clone(), cc_path.clone())
                .expect("from_compile_commands ok");
        let ws = input.workspace.expect("workspace config");
        assert!(!ws.stdlib, "-nostdinc must set stdlib=false");
        assert!(ws.freestanding, "-ffreestanding must set freestanding=true");
        assert!(
            ws.unsigned_char,
            "-funsigned-char must set unsigned_char=true"
        );
        assert!(ws.short_wchar, "-fshort-wchar must set short_wchar=true");
        assert_eq!(ws.forced_includes, vec!["inc/pre.h".to_owned()]);
        assert!(ws.include_dirs.contains(&"sysinc".to_owned()));
        assert_eq!(ws.undefs, vec!["BAR".to_owned()]);
        for f in [
            "-mcmodel=kernel",
            "-mno-red-zone",
            "-mno-sse",
            "-mno-mmx",
            "-mno-sse2",
            "-mno-80387",
            "-fno-PIE",
        ] {
            assert!(
                ws.codegen_flags.iter().any(|x| x == f),
                "missing codegen flag {f}, got {:?}",
                ws.codegen_flags
            );
        }

        // Manifest rejects non-allowlisted codegen_flags.
        let bad_manifest = serde_json::json!({
            "language_profile": "c11-native/0.5",
            "target": "native",
            "files": ["a.c"],
            "codegen_flags": ["-fplugin=evil.so"]
        });
        let bad_path = dir.join("bad.json");
        std::fs::write(&bad_path, bad_manifest.to_string()).expect("write bad.json");
        assert!(
            crate::workspace::ProjectInput::from_manifest_file(bad_path).is_err(),
            "disallowed codegen flag in manifest must fail"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn validate_language_standard_trims_whitespace() {
        assert!(crate::workspace::validate_language_standard("cpp", " c++20 ").is_ok());
    }
}
