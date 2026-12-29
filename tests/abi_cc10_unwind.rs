//! P3.1aa — ABI-CC-10: unwinding must not cross a C ABI export boundary.
//!
//! SPEC-ABI-001 7.6 (ABI-CC-10): an exception that statically escapes a
//! public export must be rejected with E-ABI-UNWIND-UNSUPPORTED — at module
//! verify/link time for mixed modular workspaces (check face) and at
//! whole-program link time (link face). The compiler's own rethrow tail for
//! unmatched catch types is NOT statically decidable at the IR level (the
//! thrown payload type is erased into the exception box), so a bare rethrow
//! inside an active handler stays accepted by the static check (pinned by
//! test 04), while the runtime `std::terminate()` guard is now implemented
//! in `utiny-bridge-cpp` for C++ `extern "C"` exports (verified below).

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use utiny_compiler::ProjectInput;
use utiny_driver::Session;

// ---------------------------------------------------------------------------
// Program face: a hand-built synthetic/0.1 module whose probe function throws.
// The module face rejects the exported thrower at verify; the link face keeps
// the same rule for archive-sourced exports. Red today: the exported thrower
// passes module verify and links silently.
// ---------------------------------------------------------------------------

// ---------------------------------------------------------------------------
// Module face: a real c11/0.3 + cpp20/0.1 mixed workspace (schema_version 2)
// checked through the driver. Red today: a C++ export that throws verifies
// and links silently.
// ---------------------------------------------------------------------------

const E2E_MODULES: &str = r#"[{"id":"app","language_profile":"c11/0.3","files":["src/main.c"]},{"id":"plugin","language_profile":"cpp20/0.1","files":["src/impl.cpp"]}]"#;

const HOST_TRIPLE: &str = match (cfg!(target_os = "macos"), cfg!(target_arch = "aarch64")) {
    (true, true) => "arm64-apple-darwin",
    (true, false) => "x86_64-apple-darwin",
    (false, true) => "aarch64-unknown-linux-gnu",
    (false, false) => "x86_64-unknown-linux-gnu",
};

fn e2e_manifest() -> String {
    format!(
        r#"{{"schema_version":2,"abi":"utiny.abi.v1","language_profile":"c11/0.3","target":"native","target_triple":"{HOST_TRIPLE}","entry_module":"app","include_dirs":["include"],"stdlib":true,"modules":{}}}"#,
        E2E_MODULES
    )
}

const MAIN_C: &str = r#"extern int plugin_op(void);

int main(void) {
    return plugin_op();
}
"#;

const IMPL_BARE_THROW: &str = r#"extern "C" int plugin_op(void) {
    throw 42;
    return 0;
}
"#;

const IMPL_TRY_CATCH: &str = r#"extern "C" int plugin_op(void) {
    try {
        throw 42;
    } catch (int) {
        return 7;
    }
    return 0;
}
"#;

const IMPL_INTERNAL_THROW: &str = r#"static int hidden_thrower(void) {
    throw 42;
}

extern "C" int plugin_op(void) {
    try {
        (void)hidden_thrower();
    } catch (...) {
        return 7;
    }
    return 0;
}
"#;

const IMPL_UNMATCHED_CATCH: &str = r#"extern "C" int plugin_op(void) {
    try {
        throw 42;
    } catch (long) {
        return 7;
    }
    return 0;
}
"#;

fn ensure_profiles() {}

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str, impl_cpp: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let root = std::env::temp_dir().join(format!(
            "utiny-abi-cc10-{tag}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("src")).expect("create src dir");
        fs::write(root.join("src/main.c"), MAIN_C).expect("write main.c");
        fs::write(root.join("src/impl.cpp"), impl_cpp).expect("write impl.cpp");
        fs::write(root.join("project.json"), e2e_manifest()).expect("write project.json");
        Self(root)
    }

    fn load(&self) -> ProjectInput {
        ProjectInput::from_manifest_file(self.0.join("project.json")).expect("manifest must load")
    }
}

impl Drop for TempProject {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn check_workspace(tag: &str, impl_cpp: &str) -> utiny_driver::CheckOutcome {
    ensure_profiles();
    let project = TempProject::new(tag, impl_cpp);
    let input = project.load();
    Session::new().check(&input)
}

#[test]
fn test_abi_cc10_01_exported_bare_throw_is_rejected() {
    let out = check_workspace("01", IMPL_BARE_THROW);
    assert!(
        !out.ok,
        "an export that throws across the C ABI must fail check"
    );
    let diagnostic = out
        .diagnostics
        .iter()
        .find(|d| d.code == "E-ABI-UNWIND-UNSUPPORTED")
        .expect("ABI-CC-10 must reject the exported thrower");
    assert_eq!(diagnostic.stage, "link");
    assert!(
        diagnostic.message.contains("ABI-CC-10"),
        "message must cite ABI-CC-10: {}",
        diagnostic.message
    );
}

#[test]
fn test_abi_cc10_02_exported_try_catch_links() {
    let out = check_workspace("02", IMPL_TRY_CATCH);
    assert!(
        out.ok,
        "a try/catch that keeps every throw inside its own handler must check clean: {:?}",
        out.diagnostics
    );
    assert!(
        !out.diagnostics
            .iter()
            .any(|d| d.code == "E-ABI-UNWIND-UNSUPPORTED"),
        "no unwind diagnostic may fire for a contained try/catch"
    );
}

#[test]
fn test_abi_cc10_03_internal_throw_with_clean_export_links() {
    let out = check_workspace("03", IMPL_INTERNAL_THROW);
    assert!(
        out.ok,
        "an internal thrower behind a clean export must check clean: {:?}",
        out.diagnostics
    );
}

#[test]
fn test_abi_cc10_04_unmatched_catch_rethrow_tail_is_conservative_gap() {
    // The rethrow tail for an unmatched catch is emitted inside an active
    // handler (depth >= 1), and catch-match reachability is not statically
    // decidable at the IR level. Pinned: the static IR check remains
    // conservative and accepts it, while the runtime std::terminate() guard
    // is implemented in utiny-bridge-cpp for C++ extern "C" exports.
    let out = check_workspace("04", IMPL_UNMATCHED_CATCH);
    assert!(
        out.ok,
        "the conservative static IR check must stay accepted for unmatched catches inside try: {:?}",
        out.diagnostics
    );
}

fn build_and_run_cc10(
    tag: &str,
    main_c: &str,
    impl_cpp: &str,
    opt_level: u8,
    lto: bool,
) -> std::process::Output {
    use utiny_backend_llvm::spi::EmitKind;
    use utiny_driver::artifact_io::NativeBuildRequest;

    let project = TempProject::new(tag, impl_cpp);
    fs::write(project.0.join("src/main.c"), main_c).expect("write custom main.c");
    let input = project.load();
    let exe = project.0.join("app.bin");
    let req = NativeBuildRequest {
        emit: EmitKind::Executable,
        target_triple: Some(HOST_TRIPLE.to_owned()),
        opt_level,
        lto,
        cache_dir: Some(project.0.join(".cache")),
        ..NativeBuildRequest::default()
    };
    Session::new()
        .build_native_artifact(&input, &exe, &req)
        .unwrap_or_else(|e| panic!("{tag} (O{opt_level}, lto={lto}) build failed: {e:?}"));
    std::process::Command::new(&exe)
        .output()
        .unwrap_or_else(|e| panic!("{tag} failed to spawn exe: {e}"))
}

#[test]
fn test_v2_w4_unwind_01_runtime_guard_traps_unmatched_catch_and_helper_throw() {
    use std::os::unix::process::ExitStatusExt;
    use utiny_backend_llvm::spi::EmitKind;
    use utiny_driver::artifact_io::NativeBuildRequest;

    // 1. Contained try { throw 1; } catch (int) { return 42; } returns 42 cleanly across -O0/-O2/--lto.
    let contained_cpp = r#"extern "C" int plugin_op(void) {
    try {
        throw 1;
    } catch (int) {
        return 42;
    }
    return 0;
}
"#;
    let contained_main = r#"extern int plugin_op(void);
int main(void) {
    return plugin_op() == 42 ? 0 : 1;
}
"#;
    for (opt, lto) in [(0, false), (2, false), (2, true)] {
        let out = build_and_run_cc10(
            &format!("w4-ok-o{opt}-l{lto}"),
            contained_main,
            contained_cpp,
            opt,
            lto,
        );
        assert_eq!(
            out.status.code(),
            Some(0),
            "contained try/catch must return 42 (O{opt}, lto={lto}): {:?}",
            out
        );
    }

    // 2. Unmatched try { throw 1; } catch (long) { return 2; } must deterministically abort via std::terminate().
    let unmatched_cpp = r#"extern "C" int plugin_op(void) {
    try {
        throw 1;
    } catch (long) {
        return 2;
    }
    return 0;
}
"#;
    let abort_main = r#"#include <stdio.h>
extern int plugin_op(void);
int main(void) {
    int r = plugin_op();
    printf("ESCAPED:%d\n", r);
    return 0;
}
"#;
    for (opt, lto) in [(0, false), (2, false), (2, true)] {
        let out = build_and_run_cc10(
            &format!("w4-unmatched-o{opt}-l{lto}"),
            abort_main,
            unmatched_cpp,
            opt,
            lto,
        );
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(
            !stdout.contains("ESCAPED"),
            "unmatched catch must never return to C caller (O{opt}, lto={lto}): stdout={stdout}"
        );
        assert!(
            !out.status.success(),
            "unmatched catch must terminate abnormally (O{opt}, lto={lto}): status={:?}",
            out.status
        );
        assert_eq!(
            out.status.signal(),
            Some(6),
            "unmatched catch must abort with SIGABRT via std::terminate() (O{opt}, lto={lto}): status={:?}, stderr={}",
            out.status,
            String::from_utf8_lossy(&out.stderr)
        );
    }

    // 3. Export calling an internal throwing C++ helper (no local try/catch) must abort via std::terminate().
    let helper_cpp = r#"static int internal_throw(int v) {
    if (v > 0) {
        throw v;
    }
    return 9;
}

extern "C" int plugin_op(void) {
    return internal_throw(1);
}
"#;
    for (opt, lto) in [(0, false), (2, false), (2, true)] {
        let out = build_and_run_cc10(
            &format!("w4-helper-o{opt}-l{lto}"),
            abort_main,
            helper_cpp,
            opt,
            lto,
        );
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(
            !stdout.contains("ESCAPED"),
            "helper throw must never return to C caller (O{opt}, lto={lto}): stdout={stdout}"
        );
        assert_eq!(
            out.status.signal(),
            Some(6),
            "helper throw must abort with SIGABRT via std::terminate() (O{opt}, lto={lto}): status={:?}, stderr={}",
            out.status,
            String::from_utf8_lossy(&out.stderr)
        );
    }

    // 1b. Verify the emitted LLVM-18 IR actually contains the ABI-CC-10 terminate guard wrapper
    // (not merely relying on C frames lacking unwind tables).
    let ir_project = TempProject::new("w4-ir-guard", unmatched_cpp);
    let ir_path = ir_project.0.join("plugin.ll");
    let ir_req = NativeBuildRequest {
        emit: EmitKind::LlvmIr,
        target_triple: Some(HOST_TRIPLE.to_owned()),
        opt_level: 0,
        lto: false,
        cache_dir: Some(ir_project.0.join(".cache")),
        ..NativeBuildRequest::default()
    };
    let ir_only_manifest = format!(
        r#"{{"schema_version":2,"abi":"utiny.abi.v1","language_profile":"cpp20/0.1","target":"native","target_triple":"{HOST_TRIPLE}","entry_module":"plugin","stdlib":true,"modules":[{{"id":"plugin","language_profile":"cpp20/0.1","files":["src/impl.cpp"]}}]}}"#
    );
    fs::write(ir_project.0.join("project.json"), ir_only_manifest).expect("write ir manifest");
    Session::new()
        .build_native_artifact(&ir_project.load(), &ir_path, &ir_req)
        .expect("emit LLVM IR for unmatched C++ export");
    let ir_text = fs::read_to_string(&ir_path).expect("read plugin.ll");
    for needle in [
        "define internal i32 @__utiny_cc10_impl_plugin_op(",
        "invoke i32 @__utiny_cc10_impl_plugin_op(",
        "landingpad { ptr, i32 }",
        "call ptr @__cxa_begin_catch(",
        "call void @_ZSt9terminatev()",
    ] {
        assert!(
            ir_text.contains(needle),
            "expected `{needle}` in guarded LLVM IR:\n{ir_text}"
        );
    }

    // 4. Void return with non-trivial struct pointer & narrow scalar (signext/zeroext) forwarding.
    let sig_cpp = r#"#include <cstdint>
struct Payload {
    int64_t a;
    int64_t b;
    int64_t c;
    int64_t d;
    Payload(int64_t a_, int64_t b_, int64_t c_, int64_t d_) : a(a_), b(b_), c(c_), d(d_) {}
    ~Payload() {}
};

static void maybe_fail(int flag) {
    if (flag < 0) {
        throw flag;
    }
}

extern "C" void plugin_void_fwd(const Payload *p, int x, signed char sc, unsigned short us, int *out) {
    maybe_fail(x);
    *out = static_cast<int>(p->a + p->b + p->c + p->d) + x + static_cast<int>(sc) + static_cast<int>(us);
}
"#;
    let sig_main = r#"#include <stdint.h>
struct Payload {
    int64_t a;
    int64_t b;
    int64_t c;
    int64_t d;
};
extern void plugin_void_fwd(const struct Payload *p, int x, signed char sc, unsigned short us, int *out);

int main(void) {
    struct Payload p = {10, 20, 30, 40};
    int out = 0;
    plugin_void_fwd(&p, 5, -3, 10, &out);
    if (out != 112) {
        return 1;
    }
    return 0;
}
"#;
    for (opt, lto) in [(0, false), (2, false), (2, true)] {
        let out = build_and_run_cc10(
            &format!("w4-sig-o{opt}-l{lto}"),
            sig_main,
            sig_cpp,
            opt,
            lto,
        );
        assert_eq!(
            out.status.code(),
            Some(0),
            "void/struct/scalar wrapper forwarding failed (O{opt}, lto={lto}): {:?}",
            out
        );
    }

    // 4b. Void export throwing through helper aborts via SIGABRT too.
    let sig_abort_main = r#"#include <stdint.h>
struct Payload { int64_t a, b, c, d; };
extern void plugin_void_fwd(const struct Payload *p, int x, signed char sc, unsigned short us, int *out);
int main(void) {
    struct Payload p = {1, 2, 3, 4};
    int out = 0;
    plugin_void_fwd(&p, -1, 0, 0, &out);
    return 0;
}
"#;
    let out_void_abort = build_and_run_cc10("w4-void-abort", sig_abort_main, sig_cpp, 0, false);
    assert_eq!(
        out_void_abort.status.signal(),
        Some(6),
        "void export throw must abort with SIGABRT: {:?}",
        out_void_abort.status
    );

    // 4c. Standalone C++ `byval` / `sret` / `signext` / `zeroext` compile + run parity via clang++-18.
    let agg_cpp = r#"#include <cstdint>
struct Big { int64_t a, b, c, d; };
static void maybe_throw(int x) { if (x < 0) throw x; }
extern "C" void take_big(Big b, int x, signed char sc, unsigned short us, int *out) {
    maybe_throw(x);
    *out = static_cast<int>(b.a + b.b + b.c + b.d) + x + static_cast<int>(sc) + static_cast<int>(us);
}
extern "C" Big ret_big(int seed) {
    maybe_throw(seed);
    return Big{seed, seed + 1, seed + 2, seed + 3};
}
"#;
    let agg_proj = TempProject::new("w4-agg", agg_cpp);
    let agg_manifest = format!(
        r#"{{"schema_version":2,"abi":"utiny.abi.v1","language_profile":"cpp20/0.1","target":"native","target_triple":"{HOST_TRIPLE}","entry_module":"plugin","stdlib":true,"modules":[{{"id":"plugin","language_profile":"cpp20/0.1","files":["src/impl.cpp"]}}]}}"#
    );
    fs::write(agg_proj.0.join("project.json"), agg_manifest).expect("write agg manifest");
    let agg_ll = agg_proj.0.join("agg.ll");
    Session::new()
        .build_native_artifact(
            &agg_proj.load(),
            &agg_ll,
            &NativeBuildRequest {
                emit: EmitKind::LlvmIr,
                target_triple: Some(HOST_TRIPLE.to_owned()),
                opt_level: 0,
                cache_dir: Some(agg_proj.0.join(".cache")),
                ..NativeBuildRequest::default()
            },
        )
        .expect("emit guarded agg.ll");
    let agg_ir = fs::read_to_string(&agg_ll).expect("read agg.ll");
    assert!(agg_ir.contains("@__utiny_cc10_impl_take_big("));
    assert!(agg_ir.contains("@__utiny_cc10_impl_ret_big("));
    let agg_driver = agg_proj.0.join("driver.c");
    fs::write(
        &agg_driver,
        r#"#include <stdint.h>
struct Big { int64_t a, b, c, d; };
extern void take_big(struct Big b, int x, signed char sc, unsigned short us, int *out);
extern struct Big ret_big(int seed);
int main(void) {
    struct Big b = {10, 20, 30, 40};
    int out = 0;
    take_big(b, 5, -3, 10, &out);
    if (out != 112) return 1;
    struct Big r = ret_big(7);
    if (r.a != 7 || r.b != 8 || r.c != 9 || r.d != 10) return 2;
    return 0;
}
"#,
    )
    .expect("write driver.c");
    let agg_exe = agg_proj.0.join("agg.bin");
    let link = std::process::Command::new("clang++-18")
        .args(["-O2", "-Wno-override-module"])
        .arg(&agg_ll)
        .args(["-x", "c"])
        .arg(&agg_driver)
        .args(["-x", "none"])
        .arg("-o")
        .arg(&agg_exe)
        .output()
        .expect("link guarded agg.ll with C driver");
    assert!(
        link.status.success(),
        "failed linking guarded byval/sret IR: {}",
        String::from_utf8_lossy(&link.stderr)
    );
    let run_agg = std::process::Command::new(&agg_exe)
        .output()
        .expect("run agg.bin");
    assert_eq!(run_agg.status.code(), Some(0));

    // 4d. Even an outer C++ `try { ret_big(-1); } catch (...) {}` MUST NOT catch the exception:
    // the ABI-CC-10 guard traps it with std::terminate() (SIGABRT) at the C boundary.
    let catcher_cpp = agg_proj.0.join("catcher.cpp");
    fs::write(
        &catcher_cpp,
        r#"#include <cstdint>
#include <cstdio>
struct Big { int64_t a, b, c, d; };
extern "C" Big ret_big(int seed);
int main() {
    try {
        (void)ret_big(-1);
    } catch (...) {
        std::printf("ESCAPED_TO_OUTER_CATCH\n");
        return 0;
    }
    return 0;
}
"#,
    )
    .expect("write catcher.cpp");
    let catcher_exe = agg_proj.0.join("catcher.bin");
    let link_catch = std::process::Command::new("clang++-18")
        .args(["-std=c++20", "-O2", "-Wno-override-module"])
        .arg(&agg_ll)
        .arg(&catcher_cpp)
        .arg("-o")
        .arg(&catcher_exe)
        .output()
        .expect("link guarded agg.ll with C++ catcher");
    assert!(
        link_catch.status.success(),
        "failed linking catcher: {}",
        String::from_utf8_lossy(&link_catch.stderr)
    );
    let run_catch = std::process::Command::new(&catcher_exe)
        .output()
        .expect("run catcher.bin");
    assert!(
        !String::from_utf8_lossy(&run_catch.stdout).contains("ESCAPED_TO_OUTER_CATCH"),
        "exception escaped across ABI-CC-10 boundary into outer C++ catch!"
    );
    assert_eq!(
        run_catch.status.signal(),
        Some(6),
        "expected SIGABRT even with outer C++ catch(...): status={:?}",
        run_catch.status
    );

    // 5. Rust `extern "C-unwind"` / `extern "system-unwind"` public export rejected with E-ABI-UNWIND-UNSUPPORTED.
    for (tag, abi_kw) in [("c-unwind", "C-unwind"), ("sys-unwind", "system-unwind")] {
        let root =
            std::env::temp_dir().join(format!("utiny-abi-cc10-rs-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("src")).expect("create src dir");
        fs::write(
            root.join("src/main.c"),
            "extern int rust_uw(int x);\nint main(void) { return rust_uw(1); }\n",
        )
        .expect("write main.c");
        fs::write(
            root.join("src/lib.rs"),
            format!("#[unsafe(no_mangle)]\npub extern \"{abi_kw}\" fn rust_uw(x: i32) -> i32 {{ x + 1 }}\n"),
        )
        .expect("write lib.rs");
        fs::write(
            root.join("project.json"),
            format!(
                r#"{{"schema_version":2,"abi":"utiny.abi.v1","language_profile":"c11/0.3","target":"native","target_triple":"{HOST_TRIPLE}","entry_module":"app","stdlib":true,"modules":[{{"id":"app","language_profile":"c11/0.3","files":["src/main.c"]}},{{"id":"rs","language_profile":"rust2024/0.1","files":["src/lib.rs"]}}]}}"#
            ),
        )
        .expect("write project.json");
        let input = ProjectInput::from_manifest_file(root.join("project.json")).expect("manifest");
        let chk = Session::new().check(&input);
        assert!(
            !chk.ok
                && chk
                    .diagnostics
                    .iter()
                    .any(|d| d.code == "E-ABI-UNWIND-UNSUPPORTED"),
            "Rust extern \"{abi_kw}\" export must fail check with E-ABI-UNWIND-UNSUPPORTED, got: {:?}",
            chk.diagnostics
        );
        let exe = root.join("rs.bin");
        let req = NativeBuildRequest {
            emit: EmitKind::Executable,
            target_triple: Some(HOST_TRIPLE.to_owned()),
            cache_dir: Some(root.join(".cache")),
            ..NativeBuildRequest::default()
        };
        let bld = Session::new().build_native_artifact(&input, &exe, &req);
        assert!(bld.is_err() && !exe.exists());
        let _ = fs::remove_dir_all(&root);
    }
}

#[test]
fn test_v2_w4_unwind_02_weak_override_and_dual_tu_inline_linkage() {
    use std::os::unix::process::ExitStatusExt;
    use utiny_backend_llvm::spi::EmitKind;
    use utiny_driver::artifact_io::NativeBuildRequest;

    // 1. Weak C++ export overridden by a strong C definition must link cleanly and call override (99).
    let weak_cpp = r#"extern "C" __attribute__((weak)) int wf(void) { return 1; }
extern "C" int call_wf(void) { return wf(); }
"#;
    let strong_main_c = r#"extern int wf(void);
extern int call_wf(void);
int wf(void) { return 99; }
int main(void) {
    return (wf() == 99 && call_wf() == 99) ? 0 : 1;
}
"#;
    for opt in [0, 2] {
        let out = build_and_run_cc10(
            &format!("w4-weak-o{opt}"),
            strong_main_c,
            weak_cpp,
            opt,
            false,
        );
        assert_eq!(
            out.status.code(),
            Some(0),
            "weak C++ export overridden by strong C must return 99 (O{opt}): stdout={}, stderr={}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }

    // 2. Same `extern "C" inline` throwing function (via unmatched catch so it passes static
    // ABI-CC-10 check; bare throw is intentionally rejected by test_abi_cc10_01) compiled in
    // TWO separate C++ TUs must link cleanly without duplicate symbols, return 42 on normal
    // path, and trap SIGABRT on throw.
    let inline_tu1 = r#"extern "C" inline __attribute__((noinline, used)) int inl_add(int x) {
    try {
        if (x < 0) throw x;
    } catch (long) {
        return -99;
    }
    return x + 1;
}
extern "C" int call_tu1(int x) { return inl_add(x); }
"#;
    let inline_tu2 = r#"extern "C" inline __attribute__((noinline, used)) int inl_add(int x) {
    try {
        if (x < 0) throw x;
    } catch (long) {
        return -99;
    }
    return x + 1;
}
extern "C" int call_tu2(int x) { return inl_add(x); }
"#;
    let inline_main_c = r#"#include <string.h>
extern int inl_add(int x);
extern int call_tu1(int x);
extern int call_tu2(int x);
int main(int argc, char **argv) {
    if (argc > 1 && strcmp(argv[1], "throw") == 0) {
        return inl_add(-1);
    }
    if (call_tu1(41) != 42 || call_tu2(41) != 42 || inl_add(41) != 42) {
        return 1;
    }
    return 0;
}
"#;
    for opt in [0, 2] {
        let proj1 = TempProject::new(&format!("w4-inl1-o{opt}"), inline_tu1);
        let proj2 = TempProject::new(&format!("w4-inl2-o{opt}"), inline_tu2);
        for (p, fname) in [(&proj1, "src/impl.cpp"), (&proj2, "src/impl.cpp")] {
            let manifest = format!(
                r#"{{"schema_version":2,"abi":"utiny.abi.v1","language_profile":"cpp20/0.1","target":"native","target_triple":"{HOST_TRIPLE}","entry_module":"plugin","stdlib":true,"modules":[{{"id":"plugin","language_profile":"cpp20/0.1","files":["{fname}"]}}]}}"#
            );
            fs::write(p.0.join("project.json"), manifest).expect("write single-TU manifest");
        }
        let ll1 = proj1.0.join("tu1.ll");
        let ll2 = proj2.0.join("tu2.ll");
        for (p, ll) in [(&proj1, &ll1), (&proj2, &ll2)] {
            let req = NativeBuildRequest {
                emit: EmitKind::LlvmIr,
                target_triple: Some(HOST_TRIPLE.to_owned()),
                opt_level: opt,
                lto: false,
                cache_dir: Some(p.0.join(".cache")),
                ..NativeBuildRequest::default()
            };
            Session::new()
                .build_native_artifact(&p.load(), ll, &req)
                .unwrap_or_else(|e| panic!("emit inline TU failed (O{opt}): {e:?}"));
        }
        let ir1 = fs::read_to_string(&ll1).expect("read tu1.ll");
        let ir2 = fs::read_to_string(&ll2).expect("read tu2.ll");
        for (label, ir) in [("tu1", &ir1), ("tu2", &ir2)] {
            assert!(
                ir.contains("define internal i32 @__utiny_cc10_impl_inl_add("),
                "expected internal impl in {label} (O{opt}):\n{ir}"
            );
            let impl_line = ir
                .lines()
                .find(|l| l.contains("define internal i32 @__utiny_cc10_impl_inl_add("))
                .expect("impl line");
            assert!(
                !impl_line.contains("comdat") && !impl_line.contains("linkonce_odr"),
                "impl must be strictly internal without comdat/linkonce_odr in {label}:\n{impl_line}"
            );
            assert!(
                ir.lines().any(|l| {
                    l.starts_with("define linkonce_odr ")
                        && l.contains("@inl_add(")
                        && l.contains("comdat")
                        && l.contains("personality ptr @__gxx_personality_v0")
                }),
                "wrapper must preserve linkonce_odr + comdat in {label} (O{opt}):\n{ir}"
            );
        }
        let main_c = proj1.0.join("main.c");
        fs::write(&main_c, inline_main_c).expect("write main.c");
        let obj1 = proj1.0.join("tu1.o");
        let obj2 = proj2.0.join("tu2.o");
        let main_o = proj1.0.join("main.o");
        for (ll, obj) in [(&ll1, &obj1), (&ll2, &obj2)] {
            let c_out = std::process::Command::new("clang++-18")
                .args([
                    "-x",
                    "ir",
                    "-c",
                    "-Wno-override-module",
                    &format!("-O{opt}"),
                ])
                .arg(ll)
                .arg("-o")
                .arg(obj)
                .output()
                .expect("compile inline TU .ll");
            assert!(
                c_out.status.success(),
                "compile .ll failed (O{opt}): {}",
                String::from_utf8_lossy(&c_out.stderr)
            );
        }
        let mc_out = std::process::Command::new("clang-18")
            .args(["-c", "-std=c11"])
            .arg(&main_c)
            .arg("-o")
            .arg(&main_o)
            .output()
            .expect("compile main.c");
        assert!(
            mc_out.status.success(),
            "compile main.c failed: {}",
            String::from_utf8_lossy(&mc_out.stderr)
        );
        let exe = proj1.0.join("inl.bin");
        let link = std::process::Command::new("clang++-18")
            .arg(&main_o)
            .arg(&obj1)
            .arg(&obj2)
            .arg("-o")
            .arg(&exe)
            .output()
            .expect("link dual-TU inline objs");
        assert!(
            link.status.success(),
            "dual-TU inline link failed (O{opt}): {}",
            String::from_utf8_lossy(&link.stderr)
        );
        let ok_out = std::process::Command::new(&exe)
            .output()
            .expect("run inl.bin ok");
        assert_eq!(
            ok_out.status.code(),
            Some(0),
            "inl.bin normal path (O{opt})"
        );
        let trap_out = std::process::Command::new(&exe)
            .arg("throw")
            .output()
            .expect("run inl.bin throw");
        assert_eq!(
            trap_out.status.signal(),
            Some(6),
            "inl_add(-1) must abort with SIGABRT via std::terminate() (O{opt}): {:?}",
            trap_out.status
        );
    }
}
