//! TEST-C-NESTED-FAM: by-value nesting of a struct with a flexible array
//! member under the GNU dialect (`c11-native/0.5`).
//!
//! linux-7.3.8 `arch/x86/include/asm/setup_data.h:10` embeds
//! `struct setup_data` — whose last member is the flexible array
//! `__u8 data[]` (`arch/x86/include/uapi/asm/setup_data.h:27-32`) — by value
//! into `struct pci_setup_rom`. ISO C11 6.7.2.1p18 has no such construct, but
//! GNU C (gcc/clang) accepts it and treats the nested member as if the
//! flexible array were a zero-length array, so its size contribution ends at
//! the first byte after the last non-flexible member. The frontend used to
//! reject the shape unconditionally (`E-TYPE-FLEX-ARRAY` at
//! `parse_struct_specifier_fn/fields.rs`), which broke the kernel probe on
//! `arch/x86/boot/cmdline.c`.
//!
//! Fix contract:
//! - `c11-native/0.5` accepts the shape; the nested member contributes the
//!   bytes before the flexible array (zero-length-array semantics), alignment
//!   is unchanged, and sizeof/offsetof match `clang -std=gnu11` on the same
//!   source (asserted here against the real clang on x86_64-linux);
//! - strict ISO profiles (`c11/0.2`, `c11/0.3`) keep rejecting it with
//!   `E-TYPE-FLEX-ARRAY` (SPEC-STD-001 pins them to the ISO baseline; the
//!   nesting acceptance is a GNU-only relaxation like the profile's other
//!   extensions).

mod common;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use common::native_testkit::run_cli;
use utiny_compiler::{CompiledProgram, Diagnostic, ProjectInput, Session};

/// Kernel-shaped source (see module docs). The VM run and both native builds
/// compile this exact text.
const KERNEL_SHAPE_SRC: &str = r#"#include <stdio.h>
#include <stddef.h>

/* linux-7.3.8 arch/x86/include/uapi/asm/setup_data.h:27-32 */
struct setup_data {
    unsigned long long next;
    unsigned int type;
    unsigned int len;
    unsigned char data[];
};

/* linux-7.3.8 arch/x86/include/asm/setup_data.h:9-19 */
struct pci_setup_rom {
    struct setup_data data;
    unsigned short vendor;
    unsigned short devid;
    unsigned long long pcilen;
    unsigned long segment;
    unsigned long bus;
    unsigned long device;
    unsigned long function;
    unsigned char romdata[];
};

/* packed outer struct holding a FAM struct by value */
struct packed_setup {
    struct setup_data data;
    unsigned char tag;
} __attribute__((packed));

int main(void) {
    struct pci_setup_rom rom;
    struct setup_data sd = {0, 0, 0};
    struct packed_setup packed = {{0, 0, 0}, 7};
    rom.data = sd;
    printf("%d\n", (int)sizeof(struct setup_data));
    printf("%d\n", (int)offsetof(struct setup_data, data));
    printf("%d\n", (int)sizeof(struct pci_setup_rom));
    printf("%d\n", (int)offsetof(struct pci_setup_rom, data));
    printf("%d\n", (int)offsetof(struct pci_setup_rom, vendor));
    printf("%d\n", (int)offsetof(struct pci_setup_rom, devid));
    printf("%d\n", (int)offsetof(struct pci_setup_rom, pcilen));
    printf("%d\n", (int)offsetof(struct pci_setup_rom, segment));
    printf("%d\n", (int)offsetof(struct pci_setup_rom, function));
    printf("%d\n", (int)offsetof(struct pci_setup_rom, romdata));
    printf("%d\n", (int)sizeof(struct packed_setup));
    printf("%d\n", (int)offsetof(struct packed_setup, tag));
    printf("%d\n", (int)offsetof(struct packed_setup, tag) + (int)packed.tag + (int)rom.data.len);
    return 0;
}
"#;

/// The `clang -std=gnu11` reference output for `KERNEL_SHAPE_SRC`, measured on
/// x86_64-linux (clang 21.1.8): the last line is the packed tag/len probe
/// (offsetof(tag) 16 + packed.tag 7 + rom.data.len 0).
const GNU_LAYOUT_LINES: [&str; 13] = [
    "16", "16", "64", "0", "16", "18", "24", "32", "56", "64", "17", "16", "23",
];

/// Minimal nesting shape without any GNU attribute or stdio use: exactly what
/// the strict ISO profiles must keep rejecting (C11 6.7.2.1p18 has no by-value
/// nesting of a flexible-array struct; the acceptance is GNU-only).
const NESTED_MIN_SRC: &str = r#"struct setup_data {
    unsigned long long next;
    unsigned int type;
    unsigned int len;
    unsigned char data[];
};
struct pci_setup_rom {
    struct setup_data data;
    unsigned short vendor;
};
int main(void) { return 0; }
"#;

struct TempProbe(PathBuf);

impl TempProbe {
    fn new(tag: &str) -> Self {
        let path =
            std::env::temp_dir().join(format!("utiny-nested-fam-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("create temp dir");
        Self(path)
    }

    fn write(&self, rel: &str, contents: &str) {
        fs::write(self.0.join(rel), contents).expect("write file");
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempProbe {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn manifest(profile: &str) -> String {
    // `stdlib` is a 0.3+ workspace field; c11/0.2 manifests reject it.
    let stdlib = if profile == "c11/0.2" {
        ""
    } else {
        ",\"stdlib\":true"
    };
    format!(
        "{{\"language_profile\":\"{profile}\",\"target\":\"utiny-vm64-v2\",\"files\":[\"main.c\"]{stdlib}}}"
    )
}

fn vm_build(p: &TempProbe, profile: &str, src: &str) -> Result<String, Vec<Diagnostic>> {
    p.write("main.c", src);
    p.write("project.json", &manifest(profile));
    let input = ProjectInput::from_manifest_file(p.0.join("project.json")).expect("load manifest");
    match Session::new().build(&input) {
        Ok(outcome) => {
            let verified = match &outcome.program {
                CompiledProgram::V2(v) => v,
                _ => panic!("expected a V2 program"),
            };
            let exec = utiny_compiler::ir::v2::vm::execute_v2_with_output(
                verified,
                utiny_compiler::ir::v2::vm::RunLimitsV2::default(),
            )
            .expect("VM must run the program");
            Ok(String::from_utf8(exec.stdout).expect("stdout must be utf-8"))
        }
        Err(report) => Err(report.diagnostics),
    }
}

fn flex_diag(diags: &[Diagnostic]) -> Option<&Diagnostic> {
    diags.iter().find(|d| d.code == "E-TYPE-FLEX-ARRAY")
}

fn clang_available() -> bool {
    Command::new("clang")
        .arg("--version")
        .output()
        .map(|out| out.status.success())
        .unwrap_or(false)
}

/// Runs the utiny CLI (`build --target native --target-triple …`) and returns
/// (stdout-of-app.bin, build stderr tail on failure).
fn native_build_and_run(p: &TempProbe, backend: &str) -> Result<String, String> {
    p.write("main.c", KERNEL_SHAPE_SRC);
    p.write("project.json", &manifest("c11-native/0.5"));
    let out = run_cli(
        p.path(),
        &[
            "build",
            "--manifest",
            "project.json",
            "--target",
            "native",
            "--target-triple",
            "x86_64-unknown-linux-gnu",
            "--backend",
            backend,
            "--emit",
            "exe",
            "--out",
            "app.bin",
        ],
    );
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
        return Err(stderr);
    }
    let bin = p.0.join("app.bin");
    let run = Command::new("/usr/bin/env")
        .arg(&bin)
        .output()
        .expect("run the native binary");
    Ok(String::from_utf8(run.stdout).expect("stdout must be utf-8"))
}

fn parse_lines(stdout: &str) -> Vec<&str> {
    stdout.lines().map(str::trim).collect()
}

/// TEST-C-NESTED-FAM-01: the kernel shape compiles and runs on the
/// `c11-native/0.5` profile and its VM layout numbers equal the GNU ones.
/// Before the fix the build stopped with E-TYPE-FLEX-ARRAY
/// ("struct with flexible array member cannot be nested by value").
#[test]
fn test_c_nested_fam_01_gnu_profile_accepts_kernel_shape() {
    let p = TempProbe::new("vm");
    let stdout = vm_build(&p, "c11-native/0.5", KERNEL_SHAPE_SRC).unwrap_or_else(|diags| {
        let codes: Vec<&str> = diags.iter().map(|d| d.code.as_str()).collect();
        panic!("c11-native/0.5 must accept the kernel shape; diagnostics: {codes:?}")
    });
    assert_eq!(parse_lines(&stdout), GNU_LAYOUT_LINES, "VM layout numbers");
}

/// TEST-C-NESTED-FAM-02: the native emission (`--target native
/// --target-triple x86_64-unknown-linux-gnu`) through both supported backends
/// produces the same sizeof/offsetof numbers as a `clang -std=gnu11` build of
/// the same source (GNU zero-length-array semantics, layout bit-identical).
#[test]
fn test_c_nested_fam_02_native_layout_matches_clang() {
    if !clang_available() {
        eprintln!("skipping: clang is not on PATH");
        return;
    }
    if !(cfg!(all(target_os = "linux", target_arch = "x86_64"))) {
        eprintln!("skipping: the GNU layout differential is pinned to x86_64-linux");
        return;
    }
    // The clang reference on the exact same source text.
    let ref_dir = TempProbe::new("clang-ref");
    ref_dir.write("main.c", KERNEL_SHAPE_SRC);
    let clang_out = ref_dir.0.join("clang_ref.bin");
    let compiled = Command::new("clang")
        .args(["-std=gnu11", "main.c", "-o"])
        .arg(&clang_out)
        .current_dir(ref_dir.path())
        .output()
        .expect("run clang");
    assert!(
        compiled.status.success(),
        "clang -std=gnu11 must compile the reference: {}",
        String::from_utf8_lossy(&compiled.stderr)
    );
    let clang_run = Command::new("/usr/bin/env")
        .arg(&clang_out)
        .output()
        .expect("run the clang reference binary");
    let clang_stdout = String::from_utf8(clang_run.stdout).expect("clang stdout utf-8");
    assert_eq!(
        parse_lines(&clang_stdout),
        GNU_LAYOUT_LINES,
        "clang reference"
    );

    let p = TempProbe::new("native");
    for backend in ["c11-emit", "llvm-ir"] {
        let utiny_stdout = native_build_and_run(&p, backend).unwrap_or_else(|stderr| {
            panic!("native build ({backend}) must succeed; stderr tail:\n{stderr}")
        });
        assert_eq!(
            parse_lines(&utiny_stdout),
            parse_lines(&clang_stdout),
            "utiny ({backend}) layout numbers must equal clang -std=gnu11"
        );
    }
}

/// TEST-C-NESTED-FAM-03: strict ISO profiles keep rejecting the by-value
/// nesting with E-TYPE-FLEX-ARRAY (SPEC-STD-001 pins c11/0.2 and c11/0.3 to
/// the ISO baseline; only the GNU dialect accepts the extension).
#[test]
fn test_c_nested_fam_03_strict_profiles_still_reject_nested_fam() {
    for profile in ["c11/0.2", "c11/0.3"] {
        let p = TempProbe::new("strict");
        let diags = vm_build(&p, profile, NESTED_MIN_SRC)
            .err()
            .unwrap_or_else(|| panic!("{profile} must still reject the nested FAM struct"));
        let found = flex_diag(&diags).expect("E-TYPE-FLEX-ARRAY diagnostic");
        assert!(
            found.message.contains("cannot be nested by value"),
            "the diagnostic must name the nesting rule: {}",
            found.message
        );
    }
}

/// TEST-C-NESTED-FAM-04: the other ISO invariants of flexible array members
/// stay enforced even on the GNU profile (misplaced FAM is not silently
/// accepted by the relaxation).
#[test]
fn test_c_nested_fam_04_gnu_profile_keeps_fam_place_rules() {
    for (src, message) in [
        (
            "struct Bad1 { int x; int data[]; int y; }; int main(void) { return 0; }",
            "must be the last member",
        ),
        (
            "struct Bad2 { int data[]; }; int main(void) { return 0; }",
            "cannot be the sole member",
        ),
    ] {
        let p = TempProbe::new("place");
        let diags = vm_build(&p, "c11-native/0.5", src)
            .err()
            .unwrap_or_else(|| panic!("c11-native/0.5 must reject: {message}"));
        let found = flex_diag(&diags).expect("E-TYPE-FLEX-ARRAY diagnostic");
        assert!(
            found.message.contains(message),
            "unexpected message: {}",
            found.message
        );
    }
}
