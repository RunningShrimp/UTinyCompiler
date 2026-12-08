//! TEST-ABI-EXPLAIN (`SPEC-ABI-001` §9/§10): every diagnostic code listed in the
//! §9 code table resolves through `Session::explain` with a summary, a rule, and
//! one bad/good example pair (positive and negative example, SPEC §9 quality
//! bar), the rendered text is deterministic, and `utiny --explain CODE` prints
//! exactly the registry rendering.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::OnceLock;

use utiny_compiler::Session;

/// The frozen §9 code table (SPEC-ABI-001 draft.20): (code, category, stage).
/// Every row must stay in sync with §9; this list is the TEST-ABI-EXPLAIN snapshot.
const ABI_SPEC9_CODES: &[(&str, &str, &str)] = &[
    ("E-ABI-TARGET-UNSUPPORTED", "project_config", "codegen"),
    ("E-ABI-IDENT-MISMATCH", "project_config", "link"),
    ("E-ABI-VERSION-MISMATCH", "project_config", "module_load"),
    ("E-ABI-VERSION-MISSING", "project_config", "module_load"),
    ("E-ABI-MIXED-UNSUPPORTED", "project_config", "module_load"),
    ("E-ABI-LAYOUT-MISMATCH", "user_source", "link"),
    ("E-ABI-SIGNATURE-MISMATCH", "user_source", "link"),
    ("E-ABI-NOMINAL-MISMATCH", "user_source", "check"),
    ("E-ABI-CC-MISMATCH", "user_source", "link"),
    ("E-ABI-CC-ATTRIBUTE-MISSING", "user_source", "codegen"),
    ("E-ABI-CC-UNSUPPORTED", "project_config", "codegen"),
    ("E-ABI-HEADER-UNSUPPORTED", "project_config", "codegen"),
    ("E-ABI-MANIFEST-UNSUPPORTED", "project_config", "codegen"),
    ("E-ABI-ENTRY-MISMATCH", "user_source", "check"),
    ("E-ABI-TYPE-UNSUPPORTED", "user_source", "link"),
    ("E-ABI-HANDLE-ESCAPE", "user_source", "link"),
    ("E-ABI-SYMBOL-INVALID", "user_source", "link"),
    ("E-ABI-SYMBOL-RESERVED", "project_config", "link"),
    ("E-ABI-SYMBOL-COLLISION", "project_config", "link"),
    ("E-ABI-SYMBOL-NOT-EXPORTED", "user_source", "link"),
    ("E-ABI-SYMBOL-IMPLICIT", "user_source", "check"),
    ("E-ABI-OWNERSHIP-VIOLATION", "user_source", "link"),
    ("E-ABI-LIFETIME-ESCAPE", "user_source", "link"),
    ("E-ABI-VARARGS-UNSUPPORTED", "user_source", "link"),
    ("E-ABI-UNWIND-UNSUPPORTED", "user_source", "check"),
    ("E-ABI-SLICE-CAP", "user_source", "check"),
    ("W-ABI-UNSTABLE-LAYOUT", "user_source", "check"),
    ("W-ABI-IMPLICIT-CONVERSION", "user_source", "check"),
    ("W-ABI-DEPRECATED", "user_source", "check"),
];

fn utiny_bin() -> &'static Path {
    static BIN: OnceLock<PathBuf> = OnceLock::new();
    BIN.get_or_init(|| {
        if let Some(p) = option_env!("CARGO_BIN_EXE_utiny") {
            return PathBuf::from(p);
        }
        let exe = std::env::current_exe().expect("current_exe");
        let profile_dir = exe
            .parent()
            .and_then(Path::parent)
            .expect("target profile dir");
        let bin_name = if cfg!(windows) { "utiny.exe" } else { "utiny" };
        let candidate = profile_dir.join(bin_name);
        let needs_build = match (fs::metadata(&candidate), fs::metadata(&exe)) {
            (Ok(bm), Ok(em)) => match (bm.modified().ok(), em.modified().ok()) {
                (Some(b), Some(e)) => b < e,
                _ => true,
            },
            _ => true,
        };
        if needs_build {
            let status = Command::new("cargo")
                .current_dir(env!("CARGO_MANIFEST_DIR"))
                .args(["build", "--locked", "-p", "utiny-cli", "--bin", "utiny"])
                .status()
                .expect("build utiny");
            assert!(status.success(), "cargo build --bin utiny failed");
        }
        candidate
    })
}

fn run_cli(args: &[&str]) -> Output {
    Command::new(utiny_bin())
        .args(args)
        .output()
        .expect("spawn utiny")
}

/// TEST-ABI-EXPLAIN 01: every §9 code resolves with (category, stage) exactly as
/// frozen above, a non-empty summary + rule, and one example carrying both a
/// bad (negative) and a good (positive) snippet — the §9 quality bar.
#[test]
fn abi_explain_01_spec9_codes_resolve_with_examples() {
    let session = Session::new();
    let mut missing = Vec::new();
    for (code, category, stage) in ABI_SPEC9_CODES {
        let Some(rule) = session.explain(code, None) else {
            missing.push(*code);
            continue;
        };
        assert_eq!(rule.code, *code, "registry code mismatch for {code}");
        assert_eq!(rule.category, *category, "category drift for {code}");
        assert_eq!(rule.stage, *stage, "stage drift for {code}");
        assert!(!rule.summary.trim().is_empty(), "empty summary for {code}");
        assert!(!rule.rule.trim().is_empty(), "empty rule for {code}");
        assert!(
            !rule.applicable_profiles.is_empty(),
            "no applicable profiles for {code}"
        );
        assert!(
            !rule.examples.is_empty()
                && !rule.examples[0].bad.trim().is_empty()
                && !rule.examples[0].good.trim().is_empty(),
            "{code} must carry one negative (bad) and one positive (good) example"
        );
        let rendered = rule.render_human();
        assert!(
            rendered.contains("Rule:")
                && rendered.contains("Erroneous code:")
                && rendered.contains("Fixed code:"),
            "rendered --explain output for {code} misses the rule/example sections"
        );
    }
    assert!(
        missing.is_empty(),
        "codes missing from --explain registry ({}/{}): {missing:?}",
        missing.len(),
        ABI_SPEC9_CODES.len()
    );
}

/// TEST-ABI-EXPLAIN 02: rendering is deterministic — two lookups of the same
/// code yield byte-identical rules and byte-identical rendered text, and the
/// rendered text never changes with the profile argument the CLI defaults to.
#[test]
fn abi_explain_02_rendering_is_deterministic() {
    let session = Session::new();
    for (code, _, _) in ABI_SPEC9_CODES {
        let first = session
            .explain(code, None)
            .unwrap_or_else(|| panic!("{code} missing from registry"));
        let second = session.explain(code, None).expect("second lookup");
        assert_eq!(
            first, second,
            "registry returned different rules for {code}"
        );
        let a = first.render_human();
        let b = second.render_human();
        assert_eq!(a, b, "render_human output drifted between calls for {code}");
        assert!(a.contains(code), "rendered text does not name {code}");
    }
}

/// TEST-ABI-EXPLAIN 03: the real CLI `utiny --explain CODE` resolves every §9
/// code, and its stdout is byte-for-byte the registry rendering (snapshot
/// equivalence), repeated runs included.
#[test]
fn abi_explain_03_cli_explain_matches_registry() {
    let session = Session::new();
    for (code, _, _) in ABI_SPEC9_CODES {
        let rule = session
            .explain(code, None)
            .unwrap_or_else(|| panic!("{code} missing from registry"));
        let out = run_cli(&["--explain", code]);
        assert_eq!(out.status.code(), Some(0), "CLI --explain {code} failed");
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert_eq!(
            stdout,
            rule.render_human(),
            "CLI --explain {code} output diverges from the registry rendering"
        );
    }
    // Determinism across processes: two runs must be byte-identical.
    for code in [
        "E-ABI-VERSION-MISSING",
        "E-ABI-SYMBOL-COLLISION",
        "W-ABI-DEPRECATED",
    ] {
        let a = run_cli(&["--explain", code]);
        let b = run_cli(&["--explain", code]);
        assert_eq!(
            a.stdout, b.stdout,
            "CLI --explain {code} is not deterministic"
        );
    }
}
