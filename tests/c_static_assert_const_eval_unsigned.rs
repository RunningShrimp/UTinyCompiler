//! `_Static_assert` constant-expression evaluation of unsigned constructs
//! (K-14, 160 kernel TUs failing `E-C11-STATIC-ASSERT` at
//! `include/linux/mm_types.h:2004`: `static_assert((u64)MMF_INIT_LEGACY_MASK
//! <= (u64)UINT_MAX)`). gcc 15.2.0 and clang 21.1.8 both accept the kernel TU,
//! so the assertion is true and utiny must accept it too. Each case below uses
//! the *post-expansion* token stream (as produced by `clang -E`), with the
//! kernel macro names kept where useful.
//!
//! TEST-C-STATIC-ASSERT-01 — the kernel-shaped minimal form: an `|` chain of
//! `1UL << n` masks, cast through the `u64` typedef, compared `(u64)x <=
//! (u64)(~0U)`.
//! TEST-C-STATIC-ASSERT-02 — generalized unsigned constant forms: `~0U`
//! compared against unsigned literal, `~0UL` against ULLONG_MAX, shift/or
//! chains. `~0U` must fold to 4294967295 (unsigned int, not -1) and `~0UL` to
//! 18446744073709551615.
//! TEST-C-STATIC-ASSERT-03 — negative controls that MUST keep failing:
//! `(u64)8 > (u64)(~0U)` is false (8 > 4294967295 does not hold) and
//! `(u64)0x1FFFFFFFFULL <= (u64)(~0U)` is false. Reference compilers reject
//! both; utiny must keep reporting `E-C11-STATIC-ASSERT` for them.
//! TEST-C-STATIC-ASSERT-04 — the same kernel-shaped form must also be
//! accepted under the strict ISO profile `c11/0.3` (`_Static_assert` is a
//! standard C11 feature; this fix must not be a GNU-only relaxation).

use std::fs;
use std::path::PathBuf;

use utiny_compiler::{ProjectInput, Session};

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str) -> Self {
        let path =
            std::env::temp_dir().join(format!("utiny-static-assert-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("create temp dir");
        Self(path)
    }

    fn write(&self, rel: &str, contents: &str) {
        fs::write(self.0.join(rel), contents).expect("write file");
    }

    fn check_with_profile(self, profile: &str, src: &str) -> utiny_compiler::CheckOutcome {
        self.write("main.c", src);
        let manifest = format!(
            "{{\"language_profile\":\"{profile}\",\"target\":\"utiny-vm64-v2\",\"files\":[\"main.c\"],\"stdlib\":false}}"
        );
        self.write("project.json", &manifest);
        let input =
            ProjectInput::from_manifest_file(self.0.join("project.json")).expect("load manifest");
        Session::new().check(&input)
    }
}

impl Drop for TempProject {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

const KERNEL_SHAPED_SRC: &str = r#"/* TEST-C-STATIC-ASSERT-01 — minimal reproduction of
 * include/linux/mm_types.h:2004 static_assert((u64)MMF_INIT_LEGACY_MASK <=
 * (u64)UINT_MAX) in its clang -E expanded form. The legacy mask is an
 * unsigned-long shift/or chain and must fit in 32 bits. */
typedef unsigned long long u64;
#define UINT_MAX (~0U)
#define MMF_INIT_LEGACY_MASK \
    (((1UL << 9) - 1) << 2 | (1UL << 24) | (1UL << 23) | (1UL << 28) | \
     (1UL << 30) | (1UL << 31))
_Static_assert((u64)MMF_INIT_LEGACY_MASK <= (u64)UINT_MAX,
    "(u64)MMF_INIT_LEGACY_MASK <= (u64)UINT_MAX");
int x;
"#;

#[test]
fn static_assert_kernel_shaped_legacy_mask_fits_uint_max() {
    let p = TempProject::new("kernel-shaped");
    let out = p.check_with_profile("c11-native/0.5", KERNEL_SHAPED_SRC);
    assert!(
        out.ok,
        "kernel mm_types.h:2004 assertion is true (gcc/clang accept); diagnostics: {:?}",
        out.diagnostics
    );
    assert!(
        out.diagnostics.is_empty(),
        "no diagnostics expected, got: {:?}",
        out.diagnostics
    );
}

/// TEST-C-STATIC-ASSERT-02 — generalized unsigned constant-evaluation forms.
#[test]
fn static_assert_unsigned_generalized_forms() {
    let p = TempProject::new("generalized");
    let src = r#"typedef unsigned long long u64;
_Static_assert((u64)(1UL << 31) <= (u64)(~0U), "bit31 fits");
_Static_assert((~0U) == 4294967295U, "UINT_MAX value");
_Static_assert(~0U > 0, "UINT_MAX is unsigned-positive");
_Static_assert((u64)((1UL << 31) | (1UL << 30)) <= (u64)(~0U), "or-chain fits");
_Static_assert(~0UL == 18446744073709551615UL, "ULONG_MAX value");
int x;
"#;
    let out = p.check_with_profile("c11-native/0.5", src);
    assert!(
        out.ok,
        "all five assertions hold under C11 unsigned semantics: {:?}",
        out.diagnostics
    );
    assert!(
        out.diagnostics.is_empty(),
        "no diagnostics expected, got: {:?}",
        out.diagnostics
    );
}

/// TEST-C-STATIC-ASSERT-03 — negative controls: false assertions must keep
/// failing with `E-C11-STATIC-ASSERT` at the assertion site.
#[test]
fn static_assert_false_unsigned_forms_must_keep_failing() {
    let p = TempProject::new("negative");
    let src = r#"typedef unsigned long long u64;
_Static_assert((u64)8 > (u64)(~0U), "8 must not exceed UINT_MAX");
_Static_assert((u64)0x1FFFFFFFFULL <= (u64)(~0U), "33-bit value must not fit 32 bits");
int x;
"#;
    let out = p.check_with_profile("c11-native/0.5", src);
    assert!(
        !out.ok,
        "both assertions are false; reference compilers reject the TU: {:?}",
        out.diagnostics
    );
    let fired: Vec<_> = out
        .diagnostics
        .iter()
        .filter(|d| d.code == "E-C11-STATIC-ASSERT")
        .collect();
    assert!(
        !fired.is_empty(),
        "E-C11-STATIC-ASSERT must fire for false assertions: {:?}",
        out.diagnostics
    );
    let first = fired[0];
    assert!(
        first.message.contains("8 must not exceed UINT_MAX"),
        "first failing assertion must be the (u64)8 > (u64)(~0U) one: {:?}",
        first.message
    );
    let primary = first.primary.as_ref().expect("primary span");
    assert_eq!(primary.file, "main.c");
    // The span points at the assertion condition (same convention as the
    // kernel diagnostic at include/linux/mm_types.h:2000:48), not at the
    // `_Static_assert` keyword.
    let want = src
        .find("(u64)8 > (u64)(~0U)")
        .expect("assertion condition offset");
    assert_eq!(
        primary.start, want,
        "diagnostic must point at the first false assertion"
    );
}

/// TEST-C-STATIC-ASSERT-04 — the same kernel-shaped form must be accepted
/// under the strict ISO profile `c11/0.3` too.
#[test]
fn static_assert_kernel_shaped_accepted_under_strict_iso_profile() {
    let p = TempProject::new("iso-strict");
    let out = p.check_with_profile("c11/0.3", KERNEL_SHAPED_SRC);
    assert!(
        out.ok,
        "strict ISO c11/0.3 must accept the true assertion: {:?}",
        out.diagnostics
    );
    assert!(
        out.diagnostics.is_empty(),
        "no diagnostics expected, got: {:?}",
        out.diagnostics
    );
}
