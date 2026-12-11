//! TEST-LAYOUT-07 … TEST-LAYOUT-08: the 300-line rule in every other crate.
//!
//! `ADR-019` limits the files of the ten frontend crates to 300 lines
//! (TEST-LAYOUT-05, `tests/frontend_crate_layout.rs`). These two tests
//! extend the rule to the `src/` tree of every other member of the workspace
//! (`docs/coding/style-and-naming.md`, rule L6). They read the workspace
//! manifest and the source tree directly; no subprocess is spawned and no
//! file is written.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

/// TEST-LAYOUT-07, the files registered as exceptions: each with the line
/// count it had when it was registered, and the reason it is over the limit.
mod crate_file_oversize;

/// The 300-line rule of `docs/coding/style-and-naming.md` (L6).
const LIMIT: usize = 300;

/// The crates TEST-LAYOUT-05 covers. Their files are not reported here a
/// second time. A name that is misspelled here leaves its crate in this
/// scan, where its registered files show up as violations.
const FRONTEND_CRATES: [&str; 11] = [
    "utiny-frontends",
    "utiny-frontends-common",
    "utiny-frontend-c",
    "utiny-frontend-cpp",
    "utiny-frontend-cpreproc",
    "utiny-frontend-go",
    "utiny-frontend-minilang",
    "utiny-frontend-python",
    "utiny-frontend-rust",
    "utiny-frontend-spi",
    "utiny-stdlib",
];

fn workspace_root() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

/// Entries of the `members = [ … ]` array of the workspace manifest.
fn workspace_members(root: &Path) -> Vec<String> {
    let manifest = fs::read_to_string(root.join("Cargo.toml")).expect("read workspace manifest");
    let mut entries = Vec::new();
    let mut inside = false;
    for line in manifest.lines() {
        let line = line.trim();
        if !inside {
            if line == "members = [" {
                inside = true;
            }
            continue;
        }
        if line == "]" {
            break;
        }
        if let Some(entry) = line.trim_matches(',').trim().strip_prefix('"') {
            if let Some(entry) = entry.strip_suffix('"') {
                entries.push(entry.to_owned());
            }
        }
    }
    entries
}

/// (path from the workspace root, lines) of every `.rs` file below `dir`.
fn rust_files(dir: &Path, root: &Path, out: &mut BTreeMap<String, usize>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            rust_files(&path, root, out);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            let lines = fs::read_to_string(&path)
                .map(|text| text.lines().count())
                .unwrap_or(0);
            let shown = path.strip_prefix(root).unwrap_or(&path);
            out.insert(shown.to_string_lossy().into_owned(), lines);
        }
    }
}

/// The `src/` files of every member outside the frontend crates, and what
/// keeps either test from passing because the scan looked at nothing: a
/// member without a single `.rs` file.
fn other_crates(root: &Path) -> (BTreeMap<String, usize>, Vec<String>) {
    let mut files = BTreeMap::new();
    let mut violations = Vec::new();
    for member in workspace_members(root) {
        if FRONTEND_CRATES
            .iter()
            .any(|name| member == format!("crates/{name}"))
        {
            continue;
        }
        let before = files.len();
        rust_files(&root.join(&member).join("src"), root, &mut files);
        if files.len() == before {
            violations.push(format!("{member}: no `.rs` file under src/"));
        }
    }
    (files, violations)
}

#[test]
fn test_layout_07_other_crates_files_stay_within_300_lines() {
    let root = workspace_root();
    let (files, mut violations) = other_crates(root);
    let registered = crate_file_oversize::OVERSIZE_FILES;
    for (path, lines) in &files {
        match registered.iter().find(|(exempt, _, _)| exempt == path) {
            None if *lines > LIMIT => violations.push(format!("{path}: {lines} lines")),
            Some((_, cap, _)) if *lines > *cap => {
                violations.push(format!("{path}: {lines} lines, registered for {cap}"));
            }
            Some(_) if *lines <= LIMIT => {
                violations.push(format!("{path}: {lines} lines, so it fits; drop the entry"));
            }
            _ => {}
        }
    }
    assert!(
        violations.is_empty(),
        "TEST-LAYOUT-07: files outside the frontend crates stay within {LIMIT} lines unless registered:\n  {}",
        violations.join("\n  ")
    );
}

#[test]
fn test_layout_08_registrations_cannot_get_looser() {
    let root = workspace_root();
    let (files, mut violations) = other_crates(root);
    let table = crate_file_oversize::OVERSIZE_FILES;
    for pair in table.windows(2) {
        if pair[0].0 >= pair[1].0 {
            violations.push(format!("{} is not listed before {}", pair[0].0, pair[1].0));
        }
    }
    for (path, cap, reason) in table {
        match files.get(path) {
            None => violations.push(format!(
                "{path}: registered, but no such file is checked here"
            )),
            Some(lines) => {
                if cap <= LIMIT {
                    violations.push(format!(
                        "{path}: registered for {cap} lines, which is within the limit"
                    ));
                }
                if cap != *lines {
                    violations.push(format!(
                        "{path}: registered for {cap} lines, the file has {lines}"
                    ));
                }
            }
        }
        if reason.trim().is_empty() {
            violations.push(format!("{path}: registered without a reason"));
        }
    }
    assert!(
        violations.is_empty(),
        "TEST-LAYOUT-08: a registration is the file's own line count, over the limit, with a reason:\n  {}",
        violations.join("\n  ")
    );
}

/// TEST-LAYOUT-09, the approved dependency edges of every workspace member
/// (ADR-019 section 2 and 2.1, ADR-020; tasks.md T20). Third-party entries
/// were each approved under `R5`; a new edge needs a registration here, a
/// dropped edge needs the manifest to drop it. The `utiny` entry is the
/// root package (`.` in `members`).
const ALLOWED_DEPENDENCIES: &[(&str, &[&str])] = &[
    (
        "utiny",
        &[
            "serde_json",
            "utiny-backend",
            "utiny-core",
            "utiny-driver",
            "utiny-frontends",
            "utiny-ir",
            "utiny-lir",
        ],
    ),
    (
        "utiny-backend",
        &[
            "serde",
            "serde_json",
            "sha2",
            "utiny-core",
            "utiny-ir",
            "utiny-lir",
        ],
    ),
    (
        "utiny-cli",
        &["serde_json", "utiny-backend", "utiny-core", "utiny-driver"],
    ),
    ("utiny-core", &["serde", "serde_json", "sha2"]),
    (
        "utiny-driver",
        &[
            "rayon",
            "serde",
            "serde_json",
            "utiny-backend",
            "utiny-core",
            "utiny-frontends",
            "utiny-ir",
            "utiny-lir",
            "utiny-query",
        ],
    ),
    (
        "utiny-frontend-c",
        &[
            "utiny-core",
            "utiny-frontend-cpreproc",
            "utiny-frontend-spi",
            "utiny-ir",
            "utiny-stdlib",
        ],
    ),
    (
        "utiny-frontend-cpp",
        &[
            "utiny-core",
            "utiny-frontend-cpreproc",
            "utiny-frontend-spi",
            "utiny-frontends-common",
            "utiny-ir",
            "utiny-stdlib",
        ],
    ),
    (
        "utiny-frontend-cpreproc",
        &["utiny-core", "utiny-frontend-spi", "utiny-stdlib"],
    ),
    (
        "utiny-frontend-go",
        &[
            "utiny-core",
            "utiny-frontend-spi",
            "utiny-frontends-common",
            "utiny-ir",
            "utiny-stdlib",
        ],
    ),
    (
        "utiny-frontend-minilang",
        &[
            "utiny-core",
            "utiny-frontend-spi",
            "utiny-frontends-common",
            "utiny-ir",
            "utiny-stdlib",
        ],
    ),
    (
        "utiny-frontend-python",
        &[
            "utiny-core",
            "utiny-frontend-spi",
            "utiny-frontends-common",
            "utiny-ir",
            "utiny-stdlib",
        ],
    ),
    (
        "utiny-frontend-rust",
        &[
            "utiny-core",
            "utiny-frontend-spi",
            "utiny-frontends-common",
            "utiny-ir",
            "utiny-stdlib",
        ],
    ),
    ("utiny-frontend-spi", &["serde", "utiny-core", "utiny-ir"]),
    (
        "utiny-frontends",
        &[
            "utiny-core",
            "utiny-frontend-c",
            "utiny-frontend-cpp",
            "utiny-frontend-cpreproc",
            "utiny-frontend-go",
            "utiny-frontend-minilang",
            "utiny-frontend-python",
            "utiny-frontend-rust",
            "utiny-frontend-spi",
            "utiny-ir",
            "utiny-stdlib",
        ],
    ),
    ("utiny-frontends-common", &["utiny-core"]),
    ("utiny-ir", &["serde", "serde_json", "sha2", "utiny-core"]),
    (
        "utiny-lir",
        &["serde", "serde_json", "utiny-core", "utiny-ir"],
    ),
    ("utiny-query", &[]),
    ("utiny-stdlib", &["utiny-core", "utiny-ir"]),
];

/// Every dependency name a member manifest declares, in any
/// `…dependencies` section (including `build-` and target-specific ones,
/// so an edge cannot hide in a gated section). The workspace-level
/// `[workspace.dependencies]` table is shared infrastructure, not an edge.
fn declared_dependencies(manifest: &Path) -> Vec<String> {
    let text = fs::read_to_string(manifest).expect("read member manifest");
    let mut names = Vec::new();
    let mut in_dependencies = false;
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            in_dependencies = line == "[dependencies]"
                || line == "[dev-dependencies]"
                || line == "[build-dependencies]"
                || (line.starts_with("[target.") && line.ends_with("dependencies]"));
            continue;
        }
        if !in_dependencies || line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some(eq) = line.find('=') else { continue };
        let name = line[..eq].trim().trim_end_matches(".workspace");
        if !name.is_empty() {
            names.push(name.to_owned());
        }
    }
    names
}

/// TEST-LAYOUT-09: every member's declared dependency set equals the
/// whitelist entry, and every member has an entry at all.
#[test]
fn test_layout_09_crate_dependencies_match_the_whitelist() {
    let root = workspace_root();
    let mut violations = Vec::new();
    for member in workspace_members(root) {
        let crate_name = if member == "." {
            "utiny".to_owned()
        } else {
            member.rsplit('/').next().unwrap_or(&member).to_owned()
        };
        let Some((_, allowed)) = ALLOWED_DEPENDENCIES
            .iter()
            .find(|(name, _)| *name == crate_name)
        else {
            violations.push(format!(
                "{crate_name}: crate is not in the dependency whitelist"
            ));
            continue;
        };
        let declared = declared_dependencies(&root.join(&member).join("Cargo.toml"));
        let mut actual: Vec<&str> = declared.iter().map(String::as_str).collect();
        actual.sort_unstable();
        actual.dedup();
        for dep in &actual {
            if !allowed.contains(dep) {
                violations.push(format!(
                    "{crate_name}: depends on {dep}, which the whitelist does not allow"
                ));
            }
        }
        for dep in *allowed {
            if !actual.contains(dep) {
                violations.push(format!(
                    "{crate_name}: whitelist lists {dep}, but the manifest does not declare it"
                ));
            }
        }
    }
    assert!(
        violations.is_empty(),
        "TEST-LAYOUT-09: workspace crate dependencies must match the whitelist:\n  {}",
        violations.join("\n  ")
    );
}
