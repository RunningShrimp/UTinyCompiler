//! Scratch projects for negative and boundary cases.
//!
//! Positive cases run against `acceptance/app`, which is a real polyglot
//! application. Negative cases need sources that must be rejected or must
//! behave in a specific way, so they are generated into a scratch directory
//! and never touch the checked-in application.

use std::path::{Path, PathBuf};

use crate::env::Context;

/// A generated project rooted in a scratch directory.
pub struct Fixture {
    pub root: PathBuf,
}

impl Fixture {
    /// Creates an empty fixture directory under the run work dir.
    pub fn new(context: &Context, name: &str) -> Result<Self, String> {
        let root = context.work_dir.join(format!("fixture-{name}"));
        if root.exists() {
            std::fs::remove_dir_all(&root)
                .map_err(|error| format!("cannot clear {}: {error}", root.display()))?;
        }
        std::fs::create_dir_all(root.join("src"))
            .map_err(|error| format!("cannot create {}: {error}", root.display()))?;
        std::fs::create_dir_all(root.join("include"))
            .map_err(|error| format!("cannot create include dir: {error}"))?;
        Ok(Self { root })
    }

    pub fn write(&self, relative: &str, contents: &str) -> Result<(), String> {
        let path = self.root.join(relative);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|error| format!("cannot create {}: {error}", parent.display()))?;
        }
        std::fs::write(&path, contents)
            .map_err(|error| format!("cannot write {}: {error}", path.display()))
    }

    /// Writes a single-module `c11/0.3` manifest.
    pub fn write_c11_manifest(&self) -> Result<(), String> {
        self.write(
            "project.json",
            r#"{
  "schema_version": 2,
  "abi": "utiny.abi.v1",
  "language_profile": "c11/0.3",
  "target": "utiny-vm64-v2",
  "entry_module": "app",
  "include_dirs": ["include"],
  "stdlib": true,
  "modules": [
    { "id": "app", "language_profile": "c11/0.3", "files": ["src/main.c"] }
  ]
}
"#,
        )
    }

    /// Writes a two-module manifest: a C entry plus one extra module.
    pub fn write_two_module_manifest(&self, profile: &str, file: &str) -> Result<(), String> {
        self.write(
            "project.json",
            &format!(
                r#"{{
  "schema_version": 2,
  "abi": "utiny.abi.v1",
  "language_profile": "c11/0.3",
  "target": "utiny-vm64-v2",
  "entry_module": "app",
  "include_dirs": ["include"],
  "stdlib": true,
  "modules": [
    {{ "id": "app", "language_profile": "c11/0.3", "files": ["src/main.c"] }},
    {{ "id": "extra", "language_profile": "{profile}", "files": ["{file}"] }}
  ]
}}
"#
            ),
        )
    }

    pub fn path(&self, relative: &str) -> PathBuf {
        self.root.join(relative)
    }
}

/// Convenience: a fixture with a manifest and one C source already written.
pub fn c11_project(context: &Context, name: &str, source: &str) -> Result<Fixture, String> {
    let fixture = Fixture::new(context, name)?;
    fixture.write_c11_manifest()?;
    fixture.write("src/main.c", source)?;
    Ok(fixture)
}

/// Writes a file only when it does not exist yet.
pub fn write_if_absent(path: &Path, contents: &str) -> Result<(), String> {
    if path.exists() {
        return Ok(());
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|error| format!("cannot create {}: {error}", parent.display()))?;
    }
    std::fs::write(path, contents)
        .map_err(|error| format!("cannot write {}: {error}", path.display()))
}
