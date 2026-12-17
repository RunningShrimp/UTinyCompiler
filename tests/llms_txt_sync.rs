//! TEST-LLMS-SYNC (OPT-10 · Wave 3 · T23): machine-readable single-source docs.
//!
//! `llms.txt` (<= 3,000 chars navigation) and `llms-full.txt` (full CLI/schema/
//! profile/mixed-build coverage) must stay in sync with the real CLI: every
//! documented flag exists in some subcommand help, every profile/triple/backend
//! matches the `utiny info --format json` registry, and the forbidden-word list
//! keeps agent-orchestration vocabulary out of the compiler docs. The sync test
//! itself is wired into `scripts/self-check.sh` so CI enforces the gate.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::OnceLock;

const NAV_MAX_CHARS: usize = 3_000;
const SUBCOMMANDS: [&str; 8] = [
    "check", "build", "run", "graph", "abi", "explain", "info", "query",
];
const FORBIDDEN: [&str; 6] = [
    "harness",
    "orchestration",
    "agent session",
    "agent-loop",
    "--plan ",
    "--task-id",
];
const MIXED_LANGS: [&str; 3] = ["go", "rust", "cpp"];

fn workspace_root() -> &'static Path {
    static ROOT: OnceLock<PathBuf> = OnceLock::new();
    // The root package's manifest is the workspace manifest, so the package
    // manifest dir IS the repository root.
    ROOT.get_or_init(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")))
}

fn utiny_bin() -> &'static Path {
    static BIN: OnceLock<PathBuf> = OnceLock::new();
    BIN.get_or_init(|| {
        if let Some(p) = option_env!("CARGO_BIN_EXE_utiny") {
            return PathBuf::from(p);
        }
        let exe = std::env::current_exe().expect("current_exe");
        let profile_dir = exe.parent().and_then(Path::parent).expect("profile dir");
        let bin_name = if cfg!(windows) { "utiny.exe" } else { "utiny" };
        profile_dir.join(bin_name)
    })
}

fn run_cli(args: &[&str]) -> Output {
    Command::new(utiny_bin())
        .args(args)
        .current_dir(workspace_root())
        .output()
        .expect("spawn utiny binary")
}

fn nav() -> String {
    std::fs::read_to_string(workspace_root().join("llms.txt"))
        .expect("llms.txt must exist at the repository root")
}

fn full() -> String {
    std::fs::read_to_string(workspace_root().join("llms-full.txt"))
        .expect("llms-full.txt must exist at the repository root")
}

#[test]
fn llms_navigates_within_budget_without_forbidden_vocabulary() {
    let nav = nav();
    let chars = nav.chars().count();
    assert!(
        chars <= NAV_MAX_CHARS,
        "TEST-LLMS-SYNC: llms.txt must stay under {NAV_MAX_CHARS} chars, got {chars}"
    );
    for name in SUBCOMMANDS {
        assert!(
            nav.contains(&format!("`{name}`")) || nav.contains(&format!("{name} ")),
            "TEST-LLMS-SYNC: llms.txt must navigate the `{name}` subcommand"
        );
    }
    for word in FORBIDDEN {
        assert!(
            !nav.contains(word) && !full().contains(word),
            "TEST-LLMS-SYNC: agent-orchestration vocabulary `{word}` is banned from llms docs"
        );
    }
}

#[test]
fn llms_full_matches_the_cli_and_info_registry() {
    let full = full();

    let help = run_cli(&["--help"]);
    assert!(help.status.success(), "utiny --help must succeed");
    let help = String::from_utf8_lossy(&help.stdout).to_string();
    for name in SUBCOMMANDS {
        assert!(
            help.contains(name),
            "TEST-LLMS-SYNC: CLI advertises `{name}` so llms-full.txt must document it"
        );
        assert!(
            full.contains(name),
            "TEST-LLMS-SYNC: llms-full.txt must document the `{name}` subcommand"
        );
    }

    let info = run_cli(&["info", "--format", "json"]);
    assert!(
        info.status.success(),
        "utiny info --format json must succeed"
    );
    let info = String::from_utf8_lossy(&info.stdout).to_string();
    let value: serde_json::Value =
        serde_json::from_str(&info).expect("info --format json parses as one JSON doc");

    let profiles = value["profiles"].as_array().expect("profiles array");
    assert_eq!(
        profiles.len(),
        14,
        "TEST-LLMS-SYNC: the registry exposes 14 profiles"
    );
    for profile in profiles {
        let id = profile.as_str().expect("profile id string");
        assert!(
            full.contains(id),
            "TEST-LLMS-SYNC: llms-full.txt must document profile {id}"
        );
    }
    let triples = value["target_triples"].as_array().expect("triples array");
    for triple in triples {
        let id = triple.as_str().expect("triple string");
        assert!(
            full.contains(id),
            "TEST-LLMS-SYNC: llms-full.txt must document target triple {id}"
        );
    }
    let backends = value["backends"].as_array().expect("backends array");
    for backend in backends {
        let id = backend.as_str().expect("backend id string");
        assert!(
            full.contains(id),
            "TEST-LLMS-SYNC: llms-full.txt must document backend {id}"
        );
    }
    for emit in ["exe", "obj", "staticlib", "cdylib", "llvm-ir", "c11", "asm"] {
        assert!(
            full.contains(emit),
            "TEST-LLMS-SYNC: llms-full.txt must document --emit form {emit}"
        );
    }
}

#[test]
fn llms_full_documents_schema_error_formats_and_mixed_examples() {
    let full = full();
    for field in ["code", "level", "stage", "rendered", "json-compact"] {
        assert!(
            full.contains(field),
            "TEST-LLMS-SYNC: llms-full.txt must document diagnostic-json field/format `{field}`"
        );
    }
    for flag in ["--error-format", "--limit", "--jobs", "--target"] {
        assert!(
            full.contains(flag),
            "TEST-LLMS-SYNC: llms-full.txt must document the {flag} flag"
        );
    }
    for lang in MIXED_LANGS {
        let section = format!("mixed {lang}");
        assert!(
            full.to_ascii_lowercase().contains(&section),
            "TEST-LLMS-SYNC: llms-full.txt must carry a `mixed {lang}` build example section"
        );
    }
}

#[test]
fn llms_full_flags_all_exist_in_some_cli_help() {
    let full = full();
    let mut help_corpus = {
        let help = run_cli(&["--help"]);
        String::from_utf8_lossy(&help.stdout).to_string()
    };
    for name in SUBCOMMANDS {
        let help = run_cli(&[name, "--help"]);
        assert!(
            help.status.success(),
            "utiny {name} --help must succeed for the flag corpus"
        );
        help_corpus.push('\n');
        help_corpus.push_str(&String::from_utf8_lossy(&help.stdout));
    }

    let mut flags: Vec<String> = Vec::new();
    for word in full.split_whitespace() {
        let Some(flag) = word.strip_prefix("--") else {
            continue;
        };
        let flag = flag
            .trim_end_matches(|c: char| !c.is_ascii_lowercase() && !c.is_ascii_digit() && c != '-')
            .trim_end_matches('-');
        if !flag.is_empty() && !flags.iter().any(|seen| seen == flag) {
            flags.push(flag.to_owned());
        }
    }
    assert!(
        flags.len() >= 8,
        "TEST-LLMS-SYNC: llms-full.txt should document at least 8 long flags, found {flags:?}"
    );
    for flag in &flags {
        assert!(
            help_corpus.contains(&format!("--{flag}")),
            "TEST-LLMS-SYNC: documented flag --{flag} does not exist in any CLI help output"
        );
    }
}

#[test]
fn self_check_enforces_the_llms_sync_gate() {
    let script = std::fs::read_to_string(workspace_root().join("scripts/self-check.sh"))
        .expect("scripts/self-check.sh must exist");
    assert!(
        script.contains("llms_txt_sync"),
        "TEST-LLMS-SYNC: scripts/self-check.sh must run the llms_txt_sync gate for CI"
    );
}
