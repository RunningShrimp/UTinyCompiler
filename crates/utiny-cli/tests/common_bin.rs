//! Shared Cargo 1.100-safe `utiny_bin()` resolver for `utiny-cli` integration tests.

#![allow(dead_code)]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

pub fn utiny_bin() -> &'static Path {
    static BIN: OnceLock<PathBuf> = OnceLock::new();
    BIN.get_or_init(|| {
        if let Some(p) = option_env!("CARGO_BIN_EXE_utiny") {
            let pb = PathBuf::from(p);
            if pb.is_file() {
                return pb;
            }
        }
        let bin_name = if cfg!(windows) { "utiny.exe" } else { "utiny" };
        let exe = std::env::current_exe().expect("current_exe");
        let profile_dir = exe
            .ancestors()
            .find(|dir| dir.file_name().is_some_and(|n| n == "deps" || n == "build"))
            .and_then(Path::parent)
            .map(Path::to_path_buf)
            .or_else(|| {
                std::env::var_os("CARGO_TARGET_DIR").map(|d| PathBuf::from(d).join("debug"))
            })
            .unwrap_or_else(|| {
                PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                    .parent()
                    .and_then(Path::parent)
                    .expect("workspace root")
                    .join("target/debug")
            });
        let candidate = profile_dir.join(bin_name);
        if !candidate.is_file() {
            let ws_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .parent()
                .and_then(Path::parent)
                .expect("workspace root")
                .to_path_buf();
            let status = Command::new("/usr/bin/env")
                .current_dir(ws_root)
                .args([
                    "cargo",
                    "build",
                    "--locked",
                    "-p",
                    "utiny-cli",
                    "--bin",
                    "utiny",
                ])
                .status()
                .expect("spawn cargo build --bin utiny");
            assert!(status.success(), "cargo build --bin utiny failed");
        }
        assert!(
            fs::metadata(&candidate).is_ok(),
            "resolved utiny binary missing at {}",
            candidate.display()
        );
        candidate
    })
}
