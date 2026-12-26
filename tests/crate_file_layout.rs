//! TEST-LAYOUT-09, TEST-ARCH-01..05: workspace dependency whitelist and
//! architecture boundary ratchets.
//!
//! `TEST-LAYOUT-07` and `TEST-LAYOUT-08` (the 300-line rule) were repealed
//! under Constitution v2.0 C7/C11. This file now enforces:
//! - `TEST-LAYOUT-09`: every workspace member's declared dependencies match the
//!   approved whitelist.
//! - `TEST-ARCH-01`: `utiny-base` and `utiny-abi` stay pure zero-IO kernels.
//! - `TEST-ARCH-02`: total `crates/*/src/**/*.rs` file count stays `<= 150`.
//! - `TEST-ARCH-03`: cross-file `use super::*;` glob ratio stays `< 5%`.
//! - `TEST-ARCH-04`: zero mechanical split filenames (`*_fn.rs`, `*_pub_fn.rs`,
//!   `*_[0-9].rs`).
//! - `TEST-ARCH-05`: `utiny-frontend-spi/src/**/*.rs` has zero `unreachable!(`
//!   macros in code.
//!
//! They read the workspace manifest and source tree directly; no subprocess is
//! spawned and no file is written.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

/// Constitution v2.0 / Task 2.4 budget for total `crates/*/src/**/*.rs` files
/// after consolidating micro-files (baseline before Task 2.4 was `964`).
const MAX_CRATE_SRC_FILES: usize = 150;

/// Constitution v2.0 `< 5%` ratio ceiling for `crates/*/src/**/*.rs` files
/// containing `use super::*;` / `pub use super::*;` / `pub(super) use super::*;`.
/// Task 2.4 consolidated the workspace from `738 / 948` (`77.8%`) down to `0`.
const USE_SUPER_MAX_PERCENT: usize = 5;

/// Mechanical split filename ceiling (`*_fn.rs`, `*_pub_fn.rs`, `*_[0-9].rs`).
/// Wave 0 baseline was `176`; Task 2.4 eliminated every mechanical split (`0`).
const MECHANICAL_SPLIT_CEILING: usize = 0;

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

/// (path from the workspace root, contents) of every `.rs` file below `dir`.
fn rust_files(dir: &Path, root: &Path, out: &mut BTreeMap<String, String>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            rust_files(&path, root, out);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            let text = fs::read_to_string(&path).expect("read rust source file");
            let shown = path.strip_prefix(root).unwrap_or(&path);
            out.insert(shown.to_string_lossy().into_owned(), text);
        }
    }
}

/// Every `.rs` file under `crates/*/src/**/*.rs` for workspace members.
fn crate_src_files(root: &Path) -> BTreeMap<String, String> {
    let mut files = BTreeMap::new();
    for member in workspace_members(root) {
        if member.starts_with("crates/") {
            rust_files(&root.join(&member).join("src"), root, &mut files);
        }
    }
    files
}

/// Count files containing `use super::*;` / `pub use super::*;` /
/// `pub(super) use super::*;` / `pub(crate) use super::*;` (including trailing
/// `//` comments and `{*}` brace form) versus total files.
fn use_super_glob_ratio(files: &BTreeMap<String, String>) -> (usize, usize) {
    let count = files
        .values()
        .filter(|text| {
            text.lines().any(|line| {
                let code = line.split("//").next().unwrap_or("").trim();
                let compact: String = code.chars().filter(|c| !c.is_whitespace()).collect();
                matches!(
                    compact.as_str(),
                    "usesuper::*;"
                        | "pubusesuper::*;"
                        | "pub(super)usesuper::*;"
                        | "pub(crate)usesuper::*;"
                        | "usesuper::{*};"
                        | "pubusesuper::{*};"
                        | "pub(super)usesuper::{*};"
                        | "pub(crate)usesuper::{*};"
                )
            })
        })
        .count();
    (count, files.len())
}

/// Match mechanical split filenames produced by the repealed 300-line splitter:
/// `*_fn.rs`, `*_pub_fn.rs`, or `*_[0-9]+.rs`.
fn is_mechanical_split_name(file_name: &str) -> bool {
    let Some(stem) = file_name.strip_suffix(".rs") else {
        return false;
    };
    if stem.ends_with("_fn") || stem.ends_with("_pub_fn") {
        return true;
    }
    if let Some((prefix, suffix)) = stem.rsplit_once('_') {
        if !prefix.is_empty()
            && !suffix.is_empty()
            && suffix.bytes().all(|b| b.is_ascii_digit())
            && !matches!(stem, "x86_64" | "aarch_64" | "utf_8")
        {
            return true;
        }
    }
    false
}

/// Strip `//` line comments and `/* ... */` block comments from Rust source.
fn strip_rust_comments(src: &str) -> String {
    let bytes = src.as_bytes();
    let mut out = String::with_capacity(src.len());
    let mut i = 0;
    let mut block_depth = 0usize;
    while i < bytes.len() {
        if block_depth > 0 {
            if bytes[i] == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'*' {
                block_depth += 1;
                i += 2;
            } else if bytes[i] == b'*' && i + 1 < bytes.len() && bytes[i + 1] == b'/' {
                block_depth -= 1;
                i += 2;
            } else {
                if bytes[i] == b'\n' {
                    out.push('\n');
                }
                i += 1;
            }
        } else if bytes[i] == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'/' {
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
        } else if bytes[i] == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'*' {
            block_depth = 1;
            i += 2;
        } else {
            let ch = src[i..].chars().next().expect("valid utf8 boundary");
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    out
}

#[test]
fn test_arch_02_crate_src_file_count_within_budget() {
    let files = crate_src_files(workspace_root());
    let total = files.len();
    println!("TEST-ARCH-02 crate_src_files: total={total} (max={MAX_CRATE_SRC_FILES})");
    assert!(
        total <= MAX_CRATE_SRC_FILES,
        "TEST-ARCH-02: {total} files under crates/*/src/**/*.rs exceed budget MAX_CRATE_SRC_FILES={MAX_CRATE_SRC_FILES}"
    );
}

#[test]
fn test_arch_03_use_super_glob_count_detects_violation() {
    let synthetic = BTreeMap::from([
        (
            "a.rs".to_owned(),
            "  use super::*; // trailing comment\nfn a() {}\n".to_owned(),
        ),
        ("b.rs".to_owned(), "pub(crate) use super::{*};\n".to_owned()),
    ]);
    let (count, total) = use_super_glob_ratio(&synthetic);
    assert_eq!((count, total), (2, 2));
    assert!(count * 100 >= total * USE_SUPER_MAX_PERCENT);

    let clean = BTreeMap::from([
        ("c.rs".to_owned(), "use super::Item;\n".to_owned()),
        ("d.rs".to_owned(), "// use super::*;\n".to_owned()),
        ("e.rs".to_owned(), "pub use super::*;\n".to_owned()),
    ]);
    assert_eq!(use_super_glob_ratio(&clean), (1, 3));
}

#[test]
fn test_arch_03_use_super_glob_ratchet() {
    let files = crate_src_files(workspace_root());
    assert!(
        !files.is_empty(),
        "TEST-ARCH-03: expected crates/*/src/**/*.rs files"
    );
    let (count, total) = use_super_glob_ratio(&files);
    let pct = (count as f64) * 100.0 / (total as f64);
    println!(
        "TEST-ARCH-03 use_super_glob: count={count}, total={total}, pct={pct:.2}% \
         (max_pct=<{USE_SUPER_MAX_PERCENT}%)"
    );
    assert!(
        count * 100 < total * USE_SUPER_MAX_PERCENT,
        "TEST-ARCH-03: use super::*; glob ratio {count}/{total} ({pct:.2}%) must stay < {USE_SUPER_MAX_PERCENT}%"
    );
}

#[test]
fn test_arch_04_is_mechanical_split_name_detects_patterns() {
    for split in [
        "lower_expr_fn.rs",
        "collect_free_paths_pub_fn.rs",
        "foo_2.rs",
        "foo_10.rs",
        "type_entries_1.rs",
        "sema_0.rs",
    ] {
        assert!(
            is_mechanical_split_name(split),
            "{split} must be detected as a mechanical split filename"
        );
    }
    for normal in [
        "lib.rs",
        "mod.rs",
        "x86_64.rs",
        "c11.rs",
        "utf8.rs",
        "fn_utils.rs",
        "foo_2.toml",
    ] {
        assert!(
            !is_mechanical_split_name(normal),
            "{normal} must NOT be flagged as a mechanical split filename"
        );
    }
}

#[test]
fn test_arch_04_no_new_mechanical_split_filenames() {
    let files = crate_src_files(workspace_root());
    assert!(
        !files.is_empty(),
        "TEST-ARCH-04: expected crates/*/src/**/*.rs files"
    );
    let matches: Vec<&str> = files
        .keys()
        .filter(|path| {
            Path::new(path.as_str())
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(is_mechanical_split_name)
        })
        .map(String::as_str)
        .collect();
    let count = matches.len();
    println!(
        "TEST-ARCH-04 mechanical_split: count={count}, total={} \
         (ceiling={MECHANICAL_SPLIT_CEILING})",
        files.len()
    );
    assert!(
        count == MECHANICAL_SPLIT_CEILING,
        "TEST-ARCH-04: {count} mechanical split filenames exceed ratchet ceiling {MECHANICAL_SPLIT_CEILING}:\n  {}",
        matches.join("\n  ")
    );
}

#[test]
fn test_arch_05_frontend_spi_has_zero_unreachable() {
    let root = workspace_root();
    let mut violations = Vec::new();
    for crate_name in ["utiny-frontend-spi", "utiny-frontends"] {
        let src = root.join("crates").join(crate_name).join("src");
        assert!(src.is_dir(), "expected {}", src.display());
        let mut files = BTreeMap::new();
        rust_files(&src, root, &mut files);
        assert!(!files.is_empty(), "expected source files in {crate_name}");
        for (rel, text) in files {
            let cleaned = strip_rust_comments(&text);
            for (idx, line) in cleaned.lines().enumerate() {
                let compact: String = line.chars().filter(|c| !c.is_whitespace()).collect();
                if compact.contains("unreachable!(")
                    || compact.contains("unreachable!{")
                    || compact.contains("unreachable![")
                {
                    violations.push(format!("{rel}:{}: {}", idx + 1, line.trim()));
                }
            }
        }
    }
    assert!(
        violations.is_empty(),
        "TEST-ARCH-05: SPI and facade must contain zero unreachable!() macros:\n  {}",
        violations.join("\n  ")
    );
}

#[test]
fn test_arch_06_single_levenshtein_source_of_truth() {
    let files = crate_src_files(workspace_root());
    let mut violations = Vec::new();
    for (rel, text) in files {
        if rel.ends_with("crates/utiny-base/src/diagnostic.rs") {
            continue;
        }
        let cleaned = strip_rust_comments(&text);
        if cleaned.contains("fn levenshtein(") || cleaned.contains("fn levenshtein_distance(") {
            violations.push(format!("{rel}: defines duplicate levenshtein function"));
        }
        if let Some(pos) = cleaned.find("fn edit_distance(") {
            let tail = &cleaned[pos..cleaned.len().min(pos + 600)];
            if tail.contains("std::mem::swap(&mut prev, &mut cur)") {
                violations.push(format!(
                    "{rel}: re-implements Levenshtein DP loop in edit_distance"
                ));
            }
        }
    }
    assert!(
        violations.is_empty(),
        "TEST-ARCH-06: duplicate Levenshtein implementation(s) found:\n  {}",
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
            "utiny-abi",
            "utiny-backend",
            "utiny-backend-llvm",
            "utiny-base",
            "utiny-db",
            "utiny-driver",
            "utiny-frontends",
            "utiny-ir",
        ],
    ),
    ("utiny-abi", &["serde"]),
    (
        "utiny-backend",
        &[
            "serde",
            "serde_json",
            "sha2",
            "utiny-abi",
            "utiny-backend-llvm",
            "utiny-base",
            "utiny-ir",
        ],
    ),
    (
        "utiny-backend-llvm",
        &["object", "utiny-abi", "utiny-base", "utiny-ir"],
    ),
    ("utiny-base", &["blake3", "serde", "serde_json", "sha2"]),
    (
        "utiny-cli",
        &[
            "clap",
            "serde_json",
            "utiny-abi",
            "utiny-backend",
            "utiny-base",
            "utiny-driver",
        ],
    ),
    (
        "utiny-db",
        &["blake3", "salsa", "serde", "serde_json", "utiny-base"],
    ),
    (
        "utiny-driver",
        &[
            "rayon",
            "serde",
            "serde_json",
            "utiny-abi",
            "utiny-backend",
            "utiny-base",
            "utiny-db",
            "utiny-frontends",
            "utiny-ir",
        ],
    ),
    (
        "utiny-frontend-c",
        &[
            "utiny-base",
            "utiny-frontend-cpreproc",
            "utiny-frontend-kit",
            "utiny-frontend-spi",
            "utiny-ir",
            "utiny-stdlib",
        ],
    ),
    (
        "utiny-frontend-cpp",
        &[
            "utiny-base",
            "utiny-frontend-cpreproc",
            "utiny-frontend-kit",
            "utiny-frontend-spi",
            "utiny-ir",
            "utiny-stdlib",
        ],
    ),
    (
        "utiny-frontend-cpreproc",
        &["utiny-base", "utiny-frontend-spi", "utiny-stdlib"],
    ),
    (
        "utiny-frontend-go",
        &[
            "utiny-base",
            "utiny-frontend-kit",
            "utiny-frontend-spi",
            "utiny-ir",
            "utiny-stdlib",
        ],
    ),
    (
        "utiny-frontend-kit",
        &["utiny-abi", "utiny-base", "utiny-ir"],
    ),
    (
        "utiny-frontend-python",
        &[
            "utiny-base",
            "utiny-frontend-kit",
            "utiny-frontend-spi",
            "utiny-ir",
            "utiny-stdlib",
        ],
    ),
    (
        "utiny-frontend-rust",
        &[
            "utiny-abi",
            "utiny-base",
            "utiny-frontend-kit",
            "utiny-frontend-spi",
            "utiny-ir",
            "utiny-stdlib",
        ],
    ),
    ("utiny-frontend-spi", &["serde", "utiny-base", "utiny-ir"]),
    (
        "utiny-frontends",
        &[
            "utiny-base",
            "utiny-frontend-c",
            "utiny-frontend-cpp",
            "utiny-frontend-cpreproc",
            "utiny-frontend-go",
            "utiny-frontend-python",
            "utiny-frontend-rust",
            "utiny-frontend-spi",
            "utiny-ir",
            "utiny-stdlib",
        ],
    ),
    (
        "utiny-ir",
        &["serde", "serde_json", "sha2", "utiny-abi", "utiny-base"],
    ),
    ("utiny-stdlib", &["utiny-base", "utiny-ir"]),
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

/// TEST-ARCH-01: `utiny-base` and `utiny-abi` stay pure zero-IO kernels with
/// zero `RwLock`, zero process/env/fs access, and zero language profile constants
/// inside `utiny-base`.
#[test]
fn test_arch_01_utiny_base_and_abi_are_pure_zero_io_zero_rwlock_zero_lang_constants() {
    let root = workspace_root();
    let mut violations = Vec::new();
    for crate_name in ["utiny-base", "utiny-abi"] {
        let src_dir = root.join("crates").join(crate_name).join("src");
        assert!(
            src_dir.is_dir(),
            "TEST-ARCH-01: expected pure crate directory {}",
            src_dir.display()
        );
        let mut files = BTreeMap::new();
        rust_files(&src_dir, root, &mut files);
        for (rel, text) in files {
            for line in text.lines() {
                if line.trim_start().starts_with("//") {
                    continue;
                }
                for banned in ["std::fs", "std::process", "std::env", "std::net", "RwLock"] {
                    if line.contains(banned) {
                        violations.push(format!("{rel} contains forbidden `{banned}`"));
                    }
                }
                if crate_name == "utiny-base" {
                    if line.contains("pub use serde_json") {
                        violations.push(format!("{rel} contains forbidden `pub use serde_json`"));
                    }
                    for lang in [
                        "C11_PROFILE",
                        "GO1_PROFILE",
                        "PY3_PROFILE",
                        "CPP20_PROFILE",
                        "RUST2024_PROFILE",
                        "\"c11/",
                        "\"go1/",
                        "\"py3/",
                        "\"cpp20/",
                        "\"rust2024/",
                    ] {
                        if line.contains(lang) {
                            violations.push(format!("{rel} contains language constant `{lang}`"));
                        }
                    }
                }
            }
        }
    }
    assert!(
        violations.is_empty(),
        "TEST-ARCH-01 violations:\n  {}",
        violations.join("\n  ")
    );
}
