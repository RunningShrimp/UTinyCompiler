//! TEST-LAYOUT-01 … TEST-LAYOUT-06: crate and file layout of the frontends.
//!
//! The frontends are ten workspace-internal crates behind the
//! `utiny-frontends` facade (`ADR-019`). These tests pin that layout by
//! reading the workspace manifests and the source tree directly; no
//! subprocess is spawned and no file is written.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::marker::PhantomData;
use std::path::Path;

use utiny_frontends::graph::{find_cycles, topo_layers_deps_first};
use utiny_frontends::registry::FrontendRegistry;

/// TEST-LAYOUT-05, the 300-line rule of the files, with the files registered
/// as exceptions.
mod frontend_oversize;

/// Crates the frontends are split into. Each entry lists every crate it may
/// depend on besides `utiny-core` and `utiny-ir` (IC-5: no third-party crate
/// other than `serde`, no dependency on the aggregator or on the layers above
/// it, language crates never depend on each other).
const FRONTEND_CRATES: [(&str, &[&str]); 10] = [
    ("utiny-frontend-spi", &["serde"]),
    ("utiny-stdlib", &[]),
    ("utiny-frontends-common", &[]),
    (
        "utiny-frontend-cpreproc",
        &["utiny-frontend-spi", "utiny-stdlib"],
    ),
    (
        "utiny-frontend-c",
        &[
            "utiny-frontend-cpreproc",
            "utiny-frontend-spi",
            "utiny-stdlib",
        ],
    ),
    (
        "utiny-frontend-go",
        &[
            "utiny-frontend-spi",
            "utiny-stdlib",
            "utiny-frontends-common",
        ],
    ),
    (
        "utiny-frontend-minilang",
        &[
            "utiny-frontend-spi",
            "utiny-stdlib",
            "utiny-frontends-common",
        ],
    ),
    (
        "utiny-frontend-python",
        &[
            "utiny-frontend-spi",
            "utiny-stdlib",
            "utiny-frontends-common",
        ],
    ),
    (
        "utiny-frontend-cpp",
        &[
            "utiny-frontend-cpreproc",
            "utiny-frontend-spi",
            "utiny-frontends-common",
            "utiny-stdlib",
        ],
    ),
    (
        "utiny-frontend-rust",
        &[
            "utiny-frontend-spi",
            "utiny-stdlib",
            "utiny-frontends-common",
        ],
    ),
];

/// The facade may depend on the ten crates above and nothing else beyond
/// `utiny-core` and `utiny-ir`.
const FACADE_CRATE: &str = "utiny-frontends";

/// Files the facade crate keeps: the re-export root, the registry mechanism
/// and the virtual-stdlib facade.
const FACADE_SRC_FILES: [&str; 3] = ["lib.rs", "registry.rs", "stdlib.rs"];

/// Profiles registered by `FrontendRegistry::builtin()`, in registration order
/// (the registry reports them sorted).
const BUILTIN_PROFILES: [&str; 14] = [
    "c0-safe/0.1",
    "go0/0.1",
    "c11/0.2",
    "go1/0.2",
    "c11/0.3",
    "go1/0.3",
    "c23/0.4",
    "c11-native/0.5",
    "go1.27/0.4",
    "asm-cpp/0.1",
    "minilang/0.1",
    "py3/0.1",
    "cpp20/0.1",
    "rust2024/0.1",
];

fn workspace_root() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

/// Entries of the `members = [ … ]` (or `default-members`) array of the
/// workspace manifest.
fn workspace_array(root: &Path, key: &str) -> Vec<String> {
    let manifest = fs::read_to_string(root.join("Cargo.toml")).expect("read workspace manifest");
    let opener = format!("{key} = [");
    let mut entries = Vec::new();
    let mut inside = false;
    for line in manifest.lines() {
        let line = line.trim();
        if !inside {
            if line == opener {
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

/// Names declared in the `[dependencies]`, `[dev-dependencies]` and
/// `[build-dependencies]` tables of a manifest, in both the `name = …` and the
/// `[dependencies.name]` form.
fn declared_dependencies(manifest: &str) -> BTreeSet<String> {
    const TABLES: [&str; 3] = ["dependencies", "dev-dependencies", "build-dependencies"];
    let mut deps = BTreeSet::new();
    let mut in_dependency_table = false;
    for line in manifest.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            in_dependency_table = false;
            for table in TABLES {
                if line == format!("[{table}]") {
                    in_dependency_table = true;
                }
                if let Some(name) = line
                    .strip_prefix(&format!("[{table}."))
                    .and_then(|rest| rest.strip_suffix(']'))
                {
                    deps.insert(name.to_owned());
                }
            }
        } else if in_dependency_table {
            if let Some((key, _)) = line.split_once('=') {
                // `name.workspace = true` and `name.features = […]` keep the
                // dependency name in the first dotted segment.
                let name = key.split('.').next().unwrap_or(key);
                deps.insert(name.trim().to_owned());
            }
        }
    }
    deps
}

fn crate_manifest(root: &Path, name: &str) -> Option<String> {
    fs::read_to_string(root.join("crates").join(name).join("Cargo.toml")).ok()
}

fn unexpected_dependencies(root: &Path, name: &str, allowed: &[&str]) -> BTreeSet<String> {
    let allowed: BTreeSet<&str> = allowed
        .iter()
        .copied()
        .chain(["utiny-core", "utiny-ir"])
        .collect();
    let Some(manifest) = crate_manifest(root, name) else {
        return BTreeSet::from([format!("<missing crates/{name}/Cargo.toml>")]);
    };
    declared_dependencies(&manifest)
        .into_iter()
        .filter(|dep| !allowed.contains(dep.as_str()))
        .collect()
}

#[test]
fn test_layout_01_workspace_members_include_the_frontend_crates() {
    let root = workspace_root();
    let members = workspace_array(root, "members");
    let default_members = workspace_array(root, "default-members");
    let mut missing = Vec::new();
    for (name, _) in FRONTEND_CRATES {
        let dir = format!("crates/{name}");
        if !members.contains(&dir) {
            missing.push(format!("{dir} not in members"));
        }
        if !default_members.contains(&dir) {
            missing.push(format!("{dir} not in default-members"));
        }
        if crate_manifest(root, name).is_none() {
            missing.push(format!("{dir}/Cargo.toml is missing"));
        }
    }
    assert!(
        missing.is_empty(),
        "TEST-LAYOUT-01: workspace must contain the nine frontend crates:\n  {}",
        missing.join("\n  ")
    );
}

#[test]
fn test_layout_02_no_forbidden_dependency_edges() {
    let root = workspace_root();
    let facade_allowed: Vec<&str> = FRONTEND_CRATES.iter().map(|(name, _)| *name).collect();
    let mut violations = Vec::new();
    for (name, allowed) in FRONTEND_CRATES {
        for dep in unexpected_dependencies(root, name, allowed) {
            violations.push(format!("{name} -> {dep}"));
        }
    }
    for dep in unexpected_dependencies(root, FACADE_CRATE, &facade_allowed) {
        violations.push(format!("{FACADE_CRATE} -> {dep}"));
    }
    assert!(
        violations.is_empty(),
        "TEST-LAYOUT-02: forbidden dependency edges:\n  {}",
        violations.join("\n  ")
    );
}

#[test]
fn test_layout_03_facade_keeps_only_the_composition_root() {
    let src = workspace_root()
        .join("crates")
        .join(FACADE_CRATE)
        .join("src");
    let mut entries: BTreeSet<String> = BTreeSet::new();
    for entry in fs::read_dir(&src).expect("read facade src directory") {
        let entry = entry.expect("read facade src entry");
        entries.insert(entry.file_name().to_string_lossy().into_owned());
    }
    let expected: BTreeSet<String> = FACADE_SRC_FILES.iter().map(|s| (*s).to_owned()).collect();
    assert_eq!(
        entries, expected,
        "TEST-LAYOUT-03: crates/{FACADE_CRATE}/src must hold exactly lib.rs, registry.rs and stdlib.rs"
    );
}

#[test]
fn test_layout_04_facade_paths_used_by_consumers_stay_resolvable() {
    // Types reached through the facade by src/lib.rs, the driver and the tests.
    let _ = PhantomData::<(
        Box<dyn utiny_compiler::utiny_frontends::spi::LanguageFrontend>,
        utiny_frontends::spi::CompilationMode,
        utiny_frontends::spi::FrontendProgram,
        utiny_frontends::spi::ProjectCompileContext<'static>,
        utiny_frontends::spi::UnitCompileContext<'static>,
        utiny_frontends::spi::UnitGranularity,
        utiny_compiler::utiny_frontends::facts::AnalysisFacts,
        utiny_compiler::utiny_frontends::facts::ReferenceTarget,
        utiny_frontends::TokenSpans,
        utiny_frontends::CachedBody,
        utiny_frontends::CachedBodyV2,
        Box<dyn utiny_frontends::BodyCache>,
        Box<dyn utiny_frontends::BodyCacheV2>,
        Box<dyn utiny_frontends::LexCache>,
        utiny_frontends::registry::C0Frontend,
    )>;
    // Functions and modules reached through the same paths.
    let _ = (
        utiny_compiler::utiny_frontends::registry::FrontendRegistry::new,
        utiny_frontends::registry::ensure_builtin_registered,
        utiny_compiler::utiny_frontends::stdlib::c11_stdlib_archive,
        utiny_compiler::utiny_frontends::stdlib::go1_stdlib_archive_digest,
        utiny_frontends::c11::compile_single_tu_module,
        utiny_frontends::c11::compile_single_tu_module_bag,
        utiny_frontends::c11::compile_with_cache_bag,
        utiny_frontends::go1::compile_with_cache_bag,
        utiny_compiler::c0::analyze_project,
        utiny_compiler::c0::compile_project,
        utiny_compiler::c0::lower_main,
        utiny_compiler::go0::compile_project,
        utiny_compiler::go0::lower_main,
    );
    // The dependency-graph algorithms the driver imports from the facade.
    let nodes: BTreeSet<String> = ["a", "b"].into_iter().map(str::to_owned).collect();
    let edges = BTreeMap::from([("a".to_owned(), vec!["b".to_owned()])]);
    assert!(find_cycles(&nodes, &edges).is_empty());
    assert_eq!(
        topo_layers_deps_first(&nodes, &edges),
        vec![vec!["b".to_owned()], vec!["a".to_owned()]],
        "TEST-LAYOUT-04: utiny_frontends::graph must expose the driver's graph helpers"
    );
}

#[test]
fn test_layout_06_builtin_profiles_are_unchanged() {
    let registry = FrontendRegistry::builtin();
    let mut expected: Vec<&str> = BUILTIN_PROFILES.to_vec();
    expected.sort_unstable();
    assert_eq!(
        registry.profiles(),
        expected,
        "TEST-LAYOUT-06: the built-in profiles and their order must not change"
    );
    for profile in BUILTIN_PROFILES {
        assert!(
            registry.get(profile).is_some(),
            "TEST-LAYOUT-06: built-in profile {profile} must be registered"
        );
    }
}
