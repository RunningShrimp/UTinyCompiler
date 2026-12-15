//! GNU `__attribute__((...))` in declaration positions beyond the
//! declaration-specifier loop must parse transparently: kernel headers
//! (linux/init.h, compiler_attributes.h) declare
//! `void __init fn(void);` (attribute after the type),
//! `extern char __initdata buf[];` and trailing `} __packed;` struct
//! attributes. The attribute carries no lowering semantics here, so the
//! tokens are skipped without interpretation.

use std::fs;
use std::path::PathBuf;

use utiny_compiler::ir::v2::vm::{RunLimitsV2, execute_v2_with_output};
use utiny_compiler::{BuildOutcome, CompiledProgram, ProjectInput, Session};

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str) -> Self {
        let path =
            std::env::temp_dir().join(format!("utiny-gnu-attr-{tag}-{}", std::process::id()));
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

fn build(p: &TempProject, profile: &str, src: &str) -> Result<BuildOutcome, String> {
    p.write("main.c", src);
    let manifest = format!(
        "{{\"language_profile\":\"{profile}\",\"target\":\"utiny-vm64-v2\",\"files\":[\"main.c\"],\"stdlib\":true}}"
    );
    p.write("project.json", &manifest);
    let input = ProjectInput::from_manifest_file(p.0.join("project.json")).expect("load manifest");
    Session::new().build(&input).map_err(|e| format!("{e:?}"))
}

fn run_expect_stdout(p: &TempProject, profile: &str, src: &str, expected: &str) {
    let outcome = build(p, profile, src)
        .unwrap_or_else(|e| panic!("declaration-position attributes must build: {e}"));
    let verified = match &outcome.program {
        CompiledProgram::V2(v) => v,
        _ => panic!("expected a V2 program"),
    };
    let exec = execute_v2_with_output(verified, RunLimitsV2::default()).expect("VM must run");
    let stdout = String::from_utf8(exec.stdout).expect("stdout must be utf-8");
    assert_eq!(stdout, expected);
}

/// `void __attribute__((section("..."))) fn(void);` — attribute between the
/// return type and the declarator (init.h:144 `void __init fn(void);`).
#[test]
fn attribute_between_return_type_and_declarator() {
    let p = TempProject::new("retty");
    let src = [
        "#include <stdio.h>",
        "void __attribute__((section(\".init.text\"))) mark(int v);",
        "void __attribute__((section(\".init.text\"))) mark(int v) { (void)v; }",
        "int main(void) { mark(1); printf(\"%d\\n\", 7); return 0; }",
    ]
    .join("\n");
    run_expect_stdout(&p, "c11/0.3", &src, "7\n");
}

/// `extern char __attribute__((section("..."))) buf[];` — attribute on an
/// extern array declarator (init.h:136 `extern char __initdata buf[];`).
#[test]
fn attribute_on_extern_array() {
    let p = TempProject::new("earray");
    let src = [
        "#include <stdio.h>",
        "extern char __attribute__((section(\".init.data\"))) boot_line[];",
        "int main(void) { printf(\"%d\\n\", 7); return 0; }",
    ]
    .join("\n");
    run_expect_stdout(&p, "c11/0.3", &src, "7\n");
}

/// `struct S { int a; } __attribute__((packed));` — trailing struct
/// attribute (alternative.h:52 `} __packed;`).
#[test]
fn trailing_struct_attribute() {
    let p = TempProject::new("trail");
    let src = [
        "#include <stdio.h>",
        "struct S1 { int a; } __attribute__((packed));",
        "typedef struct { short b; } __attribute__((packed)) PackedT;",
        "int main(void) { struct S1 s; s.a = 3; PackedT t; t.b = 4; printf(\"%d\\n\", s.a + t.b == 7 ? 7 : 1); return 0; }",
    ]
    .join("\n");
    run_expect_stdout(&p, "c11/0.3", &src, "7\n");
}

/// `typedef struct { int __aligned(sizeof(int)) counter; } atomic_t;` —
/// attribute between the member type and the member name (linux/types.h
/// atomic_t). The member specifier loop must skip it transparently.
#[test]
fn attribute_between_member_type_and_name() {
    let p = TempProject::new("member");
    let src = [
        "#include <stdio.h>",
        "#define __aligned(x) __attribute__((aligned(x)))",
        "typedef struct { int __aligned(sizeof(int)) counter; } AtomicT;",
        "int main(void) { AtomicT a; a.counter = 5; printf(\"%d\\n\", a.counter == 5 ? 7 : 1); return 0; }",
    ]
    .join("\n");
    run_expect_stdout(&p, "c11/0.3", &src, "7\n");
}

/// `void panic(const char *fmt, ...) __attribute__((noreturn))` — GNU
/// attributes may trail the complete declarator before `;` (linux/panic.h
/// panic, linux/irqnr.h irq_get_nr_irqs).
#[test]
fn trailing_attributes_after_function_declarator() {
    let p = TempProject::new("trailing");
    let src = [
        "#include <stdio.h>",
        "// Variadic definitions hit the E-ABI-VARARGS-UNSUPPORTED gate, so",
        "// the variadic function is declared only, matching how the kernel",
        "// probes see panic.h.",
        "void boom(const char *fmt, ...) __attribute__((noreturn)) __attribute__((cold));",
        "unsigned int pick(void) __attribute__((pure));",
        "unsigned int pick(void) { return 7; }",
        "int main(void) { printf(\"%d\\n\", (int)pick()); return 0; }",
    ]
    .join("\n");
    run_expect_stdout(&p, "c11/0.3", &src, "7\n");
}

/// `void * __attribute__((must_check)) fn(...)` — attribute between the
/// pointer stars and the function name (linux/err.h ERR_PTR).
#[test]
fn attribute_between_pointer_stars_and_name() {
    let p = TempProject::new("starry");
    let src = [
        "#include <stdio.h>",
        "static void * __attribute__((must_check)) grab(long e) { return (void *)(long)e; }",
        "int main(void) { long v = (long)grab(7); printf(\"%d\\n\", v == 7 ? 7 : 1); return 0; }",
    ]
    .join("\n");
    run_expect_stdout(&p, "c11/0.3", &src, "7\n");
}

/// `enum E { ... } __attribute__((packed));` — GNU attribute trailing a
/// complete enum body (asm/cpuid/types.h `} __packed;`).
#[test]
fn trailing_enum_attribute() {
    let p = TempProject::new("enumattr");
    let src = [
        "#include <stdio.h>",
        "#define __packed __attribute__((__packed__))",
        "#define TLB_BEGIN (CACHE_L3 + 1)",
        "enum cache { CACHE_L2 = 4, CACHE_L3 = 8 };",
        "enum _tlb_table_type { TLB_INST_4K = TLB_BEGIN, TLB_DATA_4K } __packed;",
        "int main(void) { printf(\"%d\\n\", (int)sizeof(enum _tlb_table_type)); return 0; }",
    ]
    .join("\n");
    run_expect_stdout(&p, "c11-native/0.5", &src, "1\n");
}

/// `struct kioctx { ... };` — a plain struct definition may carry a
/// trailing GNU attribute and no declarator
/// (arch/x86/include/asm/text-patching.h patched_insn).
#[test]
fn trailing_struct_attribute_without_declarator() {
    let p = TempProject::new("barestruct");
    let src = [
        "#include <stdio.h>",
        "#define __packed __attribute__((packed))",
        "struct patched { unsigned char off; unsigned char len; } __packed;",
        "int main(void) { printf(\"%d\\n\", (int)sizeof(struct patched)); return 0; }",
    ]
    .join("\n");
    run_expect_stdout(&p, "c11-native/0.5", &src, "2\n");
}

/// `struct kioctx *table[] __counted_by(nr);` — a struct member declarator
/// may trail GNU attributes before the `;` (fs/aio.c flexible array,
/// crypto/sha2.h `u8 buf[N] __aligned(__alignof__(__be64))`).
#[test]
fn member_trailing_attribute_after_array() {
    let p = TempProject::new("memattr");
    let src = [
        "#include <stdio.h>",
        "#define __aligned(x) __attribute__((aligned(x)))",
        "#define __counted_by(n) __attribute__((counted_by(n)))",
        "struct table { int nr; long *items[] __counted_by(nr); };",
        "struct buf { unsigned char data[64] __aligned(8); };",
        "int main(void) { printf(\"%d\\n\", (int)(sizeof(struct buf) + sizeof(struct table))); return 0; }",
    ]
    .join("\n");
    run_expect_stdout(&p, "c11-native/0.5", &src, "72\n");
}
/// `union { ... { u8 op; s32 d; } __attribute__((packed)); };` — GNU
/// attribute trailing an anonymous nested struct member
/// (asm/text-patching.h text_poke_insn).
#[test]
fn anonymous_member_trailing_attribute() {
    let p = TempProject::new("anonattr");
    let src = [
        "#include <stdio.h>",
        "union poke { unsigned char text[4]; struct { unsigned char op; int disp; } __attribute__((packed)); };",
        "int main(void) { printf(\"%d\\n\", (int)sizeof(union poke)); return 0; }",
    ]
    .join("\n");
    run_expect_stdout(&p, "c11-native/0.5", &src, "5\n");
}

/// `typedef struct { char a; int b; } __attribute__((packed)) P;` — packed
/// changes the layout: sizeof must be 5, not 8 (kernel __packed structs).
#[test]
fn packed_struct_layout_shrinks_size() {
    let p = TempProject::new("packedsize");
    let src = [
        "#include <stdio.h>",
        "typedef struct { char a; int b; } __attribute__((packed)) P;",
        "struct Q { char a; int b; } __attribute__((__packed__));",
        "int main(void) { printf(\"%d\\n\", (int)(sizeof(P) * 10 + sizeof(struct Q))); return 0; }",
    ]
    .join("\n");
    run_expect_stdout(&p, "c11-native/0.5", &src, "55\n");
}
/// File-scope declaration attributes before the initializer
/// (`static initcall_t call __used __attribute__((__section__("x"))) = fn;`,
/// linux/init.h ____define_initcall / movsl_mask shapes).
#[test]
fn attribute_on_file_scope_variable_before_initializer() {
    let p = TempProject::new("attr-var");
    let src = [
        "typedef int (*initcall_t)(void);\n",
        "static int aio_setup(void) { return 0; }\n",
        "#define __used __attribute__((__used__))\n",
        "static initcall_t the_call __used __attribute__((__section__(\".initcall6.init\"))) = aio_setup;\n",
        "int main(void) { return 0; }\n",
    ].concat();
    build(&p, "c11-native/0.5", &src).expect("attribute before initializer must parse");
}

#[test]
fn attribute_between_static_and_inline_keyword_is_accepted() {
    let src = [
        "#define __must_check __attribute__((__must_check__))",
        "#define __always_inline inline __attribute__((__always_inline__))",
        "typedef _Bool bool;",
        "static __must_check __always_inline bool f(const void *p, unsigned long n) { return n != 0; }",
        "int main(void) { return f(0, 1) ? 0 : 1; }",
    ]
    .join("\n");
    let p = TempProject::new("attr-inline");
    let outcome = build(&p, "c11-native/0.5", &src);
    assert!(
        outcome.is_ok(),
        "attribute between static and inline should parse: {:?}",
        outcome.err(),
    );
}
