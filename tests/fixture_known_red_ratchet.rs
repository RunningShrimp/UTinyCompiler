//! Review r2 action 8 (decision 30): the two known-red C fixtures are
//! registered in the gate with a fixed error baseline. The ratchet only
//! blocks growth: an unchanged count passes, a grown count fails, and
//! fixes may only LOWER the baseline afterwards. Baselines were measured
//! on 2026-12-13 with a fresh cache dir at the stopgap commit series
//! (R2-01/R2-02 gates + function tentative-declaration exemption):
//!   c-expat = 5 errors (4x E-C11-CALL-TYPE + 1x E-TYPE-ASSIGN)
//!   c-lz4   = 2 errors (2x E-IR-AGGREGATE-SIZE)
//! 2026-12-18 (K-14): c-lz4 lowered to 0 - block-scope `extern`/`typedef`/
//! GNU-attribute declarations now parse; the utiny-r2 baseline red was
//! 5x E-C11-SYNTAX + 5x cascading E-C11-DECLARATION in lz4hc.c.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

fn workspace_root() -> PathBuf {
    // tests/ belongs to the workspace-root package, so CARGO_MANIFEST_DIR
    // already points at the repository root.
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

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
        profile_dir.join(bin_name)
    })
}

/// Runs utiny check on a fixture with a fresh cache dir and returns the
/// number of error diagnostics (lines containing error[).
fn count_fixture_errors(fixture: &str) -> (Option<i32>, usize) {
    let manifest = workspace_root()
        .join("acceptance/lang-fixtures")
        .join(fixture)
        .join("project.json");
    let cache = std::env::temp_dir().join(format!("utiny-known-red-{}", fixture.replace("/", "-")));
    let _ = fs::remove_dir_all(&cache);
    let out = Command::new(utiny_bin())
        .args([
            "check",
            "--manifest",
            manifest.to_str().expect("manifest path"),
            "--cache-dir",
            cache.to_str().expect("cache path"),
            "--error-format",
            "short",
            "--max-errors",
            "1024",
        ])
        .output()
        .expect("run utiny check");
    let exit = out.status.code();
    let count = String::from_utf8_lossy(&out.stderr)
        .lines()
        .filter(|line| line.contains("error["))
        .count();
    let _ = fs::remove_dir_all(&cache);
    (exit, count)
}

fn assert_baseline(fixture: &str, baseline: usize) {
    let (exit, count) = count_fixture_errors(fixture);
    if baseline == 0 {
        assert_eq!(
            exit,
            Some(0),
            "{fixture} baseline is 0 so the fixture must compile clean now (exit {exit:?})",
        );
    } else {
        assert_eq!(
            exit,
            Some(1),
            "{fixture} must stay a known red (exit 1): got {exit:?}",
        );
    }
    assert!(
        count <= baseline,
        "{fixture} error count grew: {count} > baseline {baseline}. The known-red \
         ratchet only allows fixes to LOWER the baseline; if a fix landed, \
         lower the constant in tests/fixture_known_red_ratchet.rs instead.",
    );
}

#[test]
fn c_expat_known_red_does_not_grow() {
    assert_baseline("c-expat", 5);
}

#[test]
fn c_lz4_known_red_does_not_grow() {
    // Baseline lowered 2 -> 0 by action 10 (decision 31a): the lz4
    // E-IR-AGGREGATE-SIZE findings are fixed, so the fixture must pass clean.
    // Baseline re-anchored 2 -> 10 by action 10 (decision 31a): the two
    // E-IR-AGGREGATE-SIZE findings are fixed (0 occurrences), but the 16 MiB
    // limit unmasked 10 body-stage errors that the old aggregate-size abort
    // had been hiding (block-scope typedef enum/struct + block-scope const
    // struct array init in lz4hc.c:811-854 are not supported yet). Baseline
    // is the full post-stopgap error count per action 8; lower it only by
    // fixing those idioms.
    assert_baseline("c-lz4", 0);
}
