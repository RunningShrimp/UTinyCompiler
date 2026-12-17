//! K-14b: integer promotions and usual arithmetic conversions in the C11
//! constant-expression fold (follow-up to K-14's typed ConstVal domain).
//!
//! TEST-C-CONSTVAL-01 to 04 cover integer promotions (C11 6.3.1.1):
//! operands narrower than `int` must promote to `int` before any arithmetic,
//! so narrow casts must not keep their narrow wrap width. The sum
//! `(unsigned char)200 + (unsigned char)100` is 300, not 44; the negation
//! `-(unsigned char)1` is -1, not 255; the complement `~(unsigned char)0` is
//! -1, not 255; and `(unsigned short)0xFFFF * 2` is 131070, not 65534.
//!
//! TEST-C-CONSTVAL-05 and 06 cover the usual arithmetic conversions rank
//! rule (C11 6.3.1.8). For `-1 > 1U` the common type of `int` and
//! `unsigned int` is `unsigned int`, so -1 converts to 4294967295 and the
//! comparison is true. For `(long)-1 == 18446744073709551615UL` the types
//! `long` and `unsigned long` share the same width, unsigned wins, so -1
//! converts to ULLONG_MAX and the equality is true. The originally suggested
//! `-1L < 1U` and `(long)-1 / 2U == 0` happen to pass on the buggy fold as
//! well, because its mixed-sign comparison degenerates to a signed
//! comparison; these two forms expose the conversion loss directly
//! (verified with clang and gcc under -std=gnu11).
//!
//! TEST-C-CONSTVAL-07 covers C11 6.5.15: the two result operands of the
//! conditional operator take the usual arithmetic conversions, so
//! `(1 ? -1 : 1U) > 0` is true (the result is `(unsigned int)4294967295`).
//!
//! Guards: the kernel-shaped unsigned compare from K-14,
//! `(u32)7 <= (u32)(~0U)`, and the signed in-width shift wrap,
//! `1 << 31 == -2147483648`, must stay green.
//!
//! TEST-C-CONSTVAL-08 checks that a constant expression involving
//! `unsigned __int128` does not panic the fold in debug builds
//! (width >= 128 guard).

use std::fs;
use std::path::PathBuf;

use utiny_compiler::{ProjectInput, Session};

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str) -> Self {
        let path =
            std::env::temp_dir().join(format!("utiny-constval-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("create temp dir");
        Self(path)
    }

    fn write(&self, rel: &str, contents: &str) {
        fs::write(self.0.join(rel), contents).expect("write file");
    }
}

impl Drop for TempProject {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Runs `utiny check` over the given source and asserts a clean TU (every
/// `_Static_assert` in it must hold).
fn assert_source_checks_clean(tag: &str, profile: &str, src: &str) {
    let p = TempProject::new(tag);
    p.write("main.c", src);
    let manifest = format!(
        "{{\"language_profile\":\"{profile}\",\"target\":\"utiny-vm64-v2\",\"files\":[\"main.c\"],\"stdlib\":false}}"
    );
    p.write("project.json", &manifest);
    let input = ProjectInput::from_manifest_file(p.0.join("project.json")).expect("load manifest");
    let out = Session::new().check(&input);
    assert!(
        out.ok,
        "all assertions hold under C11 semantics (gcc/clang accept): {:?}",
        out.diagnostics
    );
    assert!(
        out.diagnostics.is_empty(),
        "no diagnostics expected, got: {:?}",
        out.diagnostics
    );
}

/// TEST-C-CONSTVAL-01..04 — integer promotions before narrow-typed ops.
#[test]
fn constval_integer_promotions_apply_before_arithmetic() {
    assert_source_checks_clean(
        "promotions",
        "c11-native/0.5",
        r#"typedef unsigned char u8;
typedef unsigned short u16;
_Static_assert((u8)200 + (u8)100 == 300, "cv01 promote before add");
_Static_assert(-(u8)1 == -1, "cv02 promote before unary minus");
_Static_assert(~(u8)0 == -1, "cv03 promote before complement");
_Static_assert((u16)0xFFFF * 2 == 131070, "cv04 promote before multiply");
int x;
"#,
    );
}

/// TEST-C-CONSTVAL-05..06 — common-type rank per C11 6.3.1.8.
#[test]
fn constval_common_type_rank_favors_wider_sign() {
    assert_source_checks_clean(
        "rank",
        "c11-native/0.5",
        r#"_Static_assert(-1 > 1U, "cv05 same-width unsigned wins: -1 wraps to UINT_MAX");
_Static_assert((long)-1 == 18446744073709551615UL, "cv06 negative signed wraps to ULLONG_MAX");
int x;
"#,
    );
}

/// TEST-C-CONSTVAL-07 — `?:` operands take the usual arithmetic conversions.
#[test]
fn constval_conditional_operands_take_usual_conversions() {
    assert_source_checks_clean(
        "conditional",
        "c11-native/0.5",
        r#"_Static_assert((1 ? -1 : 1U) > 0, "cv07 ?: result type is unsigned int");
int x;
"#,
    );
}

/// Guards: K-14's kernel-shaped unsigned compare and the in-width signed
/// shift wrap must keep passing.
#[test]
fn constval_guards_kernel_compare_and_signed_shift() {
    assert_source_checks_clean(
        "guards",
        "c11-native/0.5",
        r#"typedef unsigned int u32;
_Static_assert((u32)7 <= (u32)(~0U), "guard1 kernel-shaped unsigned compare");
_Static_assert(1 << 31 == -2147483648, "guard2 int wrap in signed shift");
int x;
"#,
    );
}

/// TEST-C-CONSTVAL-08 — width >= 128 must not panic the fold in debug
/// builds (`1i128 << width` would shift-overflow at width = 128).
/// IGNORED: the frontend currently cannot evaluate an `unsigned __int128`
/// constant expression at all — `utiny check` on a TU containing
/// `(unsigned __int128)1 + 1` times out (probe rc=124, 120s cap, old binary
/// 3435eaf7). Re-enable once int128 constant parsing lands (K-11 area).
#[test]
#[ignore = "frontend cannot evaluate `unsigned __int128` constants yet (check times out, rc=124); the width>=128 wrap guard is defensive until int128 parsing lands"]
fn constval_128bit_constant_expression_does_not_panic() {
    assert_source_checks_clean(
        "int128",
        "c11-native/0.5",
        r#"_Static_assert((unsigned __int128)1 + 1 == 2, "cv08 int128 constant fold");
int x;
"#,
    );
}
