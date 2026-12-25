//! r19-c3 C3-07: the freestanding entry-less lane adds `-ffreestanding` to
//! the fixed C flag set (before any `--cc-arg`) and never duplicates a
//! caller-supplied `-ffreestanding`; the hosted lane stays unchanged.

use super::*;
use std::path::PathBuf;

fn driver_with(cc_args: &[&str], freestanding: bool) -> ToolchainDriver {
    ToolchainDriver {
        cc_path: PathBuf::from("/usr/bin/clang"),
        linker_path: PathBuf::from("/usr/bin/clang"),
        cc_version: "utiny-test".to_owned(),
        target_triple: "x86_64-unknown-linux-gnu".to_owned(),
        explicit_target: true,
        fingerprint: "test-fingerprint".to_owned(),
        offline_only: false,
        extra_cc_args: cc_args.iter().map(|arg| (*arg).to_owned()).collect(),
        freestanding,
    }
}

fn line(command: &ToolchainCommand) -> String {
    command
        .argv()
        .iter()
        .map(|arg| arg.to_str().expect("utf8 argv"))
        .collect::<Vec<_>>()
        .join(" ")
}

#[test]
fn test_c3_07a_freestanding_flag_precedes_cc_args() {
    let command = driver_with(&["-mno-red-zone"], true).c_compile_command("-O0", false);
    assert_eq!(
        line(&command),
        "-target x86_64-unknown-linux-gnu -x c -std=c11 -c -O0 \
         -fno-strict-aliasing -fwrapv -ffreestanding -o - - -mno-red-zone"
    );
}

#[test]
fn test_c3_07b_caller_ffreestanding_is_not_duplicated() {
    let command =
        driver_with(&["-ffreestanding", "-mno-red-zone"], true).c_compile_command("-O0", false);
    let rendered = line(&command);
    assert_eq!(rendered.matches("-ffreestanding").count(), 1, "{rendered}");
    assert_eq!(
        rendered,
        "-target x86_64-unknown-linux-gnu -x c -std=c11 -c -O0 \
         -fno-strict-aliasing -fwrapv -o - - -ffreestanding -mno-red-zone"
    );
}

#[test]
fn test_c3_07c_hosted_command_has_no_freestanding_flag() {
    let command = driver_with(&["-mno-red-zone"], false).c_compile_command("-O2", false);
    assert_eq!(
        line(&command),
        "-target x86_64-unknown-linux-gnu -x c -std=c11 -c -O2 \
         -fno-strict-aliasing -fwrapv -o - - -mno-red-zone"
    );
}

#[test]
fn test_c3_07d_freestanding_flag_stays_in_fixed_set_before_debug() {
    let command = driver_with(&["-mno-red-zone"], true).c_compile_command("-O0", true);
    assert_eq!(
        line(&command),
        "-target x86_64-unknown-linux-gnu -x c -std=c11 -c -O0 \
         -fno-strict-aliasing -fwrapv -ffreestanding -g -o - - -mno-red-zone"
    );
}
