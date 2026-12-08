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
