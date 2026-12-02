use std::collections::HashSet;
use std::fs;
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::diagnostic::{Diagnostic, DiagnosticResult};
use crate::source::{CapturedFile, Snapshot, digest_bytes};

pub const C0_PROFILE: &str = "c0-safe/0.1";
pub const GO0_PROFILE: &str = "go0/0.1";
pub const C11_PROFILE: &str = "c11/0.2";
pub const GO1_PROFILE: &str = "go1/0.2";
pub const TARGET: &str = "utiny-vm32-v1";
pub const TARGET_VM64_V2: &str = "utiny-vm64-v2";

pub fn is_v2_profile(profile: &str) -> bool {
    matches!(profile, C11_PROFILE | GO1_PROFILE)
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
}

impl ProjectInput {
    pub fn from_manifest(root: PathBuf, manifest: Manifest) -> Self {
        Self { root, manifest }
    }

    pub fn capture(&self) -> DiagnosticResult<Snapshot> {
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

fn physical_file_key(metadata: &fs::Metadata, _physical: &Path) -> String {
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

fn read_stable_file(path: &Path, logical_path: &str) -> DiagnosticResult<Vec<u8>> {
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
    match profile {
        C0_PROFILE | GO0_PROFILE | C11_PROFILE | GO1_PROFILE => Ok(()),
        _ => Err(Diagnostic::project_config(
            "E-PROJECT-UNKNOWN-PROFILE",
            format!("unsupported language profile: {profile}"),
            "use c0-safe/0.1, go0/0.1, c11/0.2 or go1/0.2",
        )),
    }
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
    let compatible = match profile {
        C0_PROFILE | GO0_PROFILE => target == TARGET,
        C11_PROFILE | GO1_PROFILE => target == TARGET_VM64_V2,
        _ => false,
    };
    if compatible {
        Ok(())
    } else {
        Err(Diagnostic::target_limitation(
            "E-TARGET-PROFILE-MISMATCH",
            format!("language profile {profile} is incompatible with target {target}"),
            "pair 0.1 profiles with utiny-vm32-v1 and 0.2 profiles with utiny-vm64-v2",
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
