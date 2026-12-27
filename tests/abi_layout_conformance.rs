//! utiny.abi.v1 layout conformance (SPEC-ABI-001 section 10, TEST-ABI-LAYOUT-01/02/03).
//!
//! The C frontend computes struct/union layout while parsing a translation
//! unit. This suite takes the layout numbers out of the verified IR v2 type
//! table and feeds them back to clang as C11 _Static_assert probes: if utiny
//! and clang disagree on sizeof, _Alignof or any field offset the probe stops
//! compiling. The LP64 triples are checked against utiny's VM64 numbers in one
//! probe; wasm32's ILP32 C data model (`long` is 4 bytes) disagrees with the
//! VM64 type table by design, so it gets its own clang probe while a
//! target-aware utiny layout stays future work (P5.1c evidence).

use std::fs;
use std::path::Path;
use std::path::PathBuf;
use std::process::Command;

/// The rust:1.85 container runs on aarch64-linux and only ships the host
/// multiarch sysroot; cross-target fixtures that need another sysroot are
/// skipped there instead of failing on missing glibc headers.
fn sysroot_available(triple: &str) -> bool {
    if cfg!(target_os = "macos") {
        return true;
    }
    if triple == "aarch64-unknown-linux-gnu" {
        return true;
    }
    !Path::new("/usr/include").exists()
}

use utiny_abi::TargetSpec;
use utiny_compiler::c_v2::{RecordKind, TagId, parse_and_check};
use utiny_compiler::preproc::CStandard;
use utiny_compiler::{BuildOutcome, CompiledProgram, ProjectInput, Session};

const SOURCE: &str = r#"
struct Mixed {
    signed char a;
    long b;
    short c;
};

struct Nested {
    struct Mixed m;
    int tail;
};

union Wide {
    int i;
    double d;
};

int probe(void) {
    struct Mixed x;
    struct Nested n;
    union Wide w;
    x.a = 1;
    x.b = 2;
    x.c = 3;
    n.m.a = x.a;
    n.m.b = x.b;
    n.m.c = x.c;
    n.tail = 4;
    w.i = 5;
    return (int)(x.b + n.tail + w.i + n.m.b);
}

int main(void) {
    return probe() & 0x7f;
}
"#;

const DECLARATIONS: &str = r#"
struct Mixed {
    signed char a;
    long b;
    short c;
};

struct Nested {
    struct Mixed m;
    int tail;
};

union Wide {
    int i;
    double d;
};
"#;

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str) -> Self {
        let path =
            std::env::temp_dir().join(format!("utiny-abi-layout-{tag}-{}", std::process::id()));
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

fn fixture(tag: &str) -> (TempProject, BuildOutcome) {
    let project = TempProject::new(tag);
    project.write("main.c", SOURCE);
    project.write(
        "project.json",
        r#"{"language_profile":"c11/0.3","target":"native","files":["main.c"],"stdlib":true}"#,
    );
    let session = Session::new();
    let input = ProjectInput::from_manifest_file(project.0.join("project.json"))
        .expect("project manifest must load");
    let outcome = session.build(&input).expect("c11/0.3 build must succeed");
    assert!(
        matches!(outcome.program, CompiledProgram::V3 { .. }),
        "expected V3 SSA module from C frontend"
    );
    (project, outcome)
}

/// One aggregate as the ABI sees it: keyword, name, size, align and the named
/// struct fields (unions have no per-field offsets).
struct Agg {
    keyword: &'static str,
    name: String,
    size: u64,
    align: u64,
    fields: Vec<(String, u64)>,
}

fn checked_for_triple(triple: &str) -> utiny_compiler::c_v2::CheckedUnit {
    let target = TargetSpec::from_triple(triple).expect("known target triple");
    let checked = parse_and_check("layout.c", SOURCE, target, CStandard::C11);
    assert!(
        !checked.diagnostics.has_errors(),
        "c_v2 parse_and_check failed for {triple}: {:?}",
        checked.diagnostics.items()
    );
    checked
}

fn aggregate(checked: &utiny_compiler::c_v2::CheckedUnit, needle: &str) -> Agg {
    let Some(TagId::Record(rid)) = checked.file_tags.get(needle).copied() else {
        panic!(
            "checked unit has no aggregate named {needle:?}; saw {:?}",
            checked.file_tags.keys().collect::<Vec<_>>()
        );
    };
    let rec = checked.types.record(rid);
    let keyword = match rec.kind {
        RecordKind::Struct => "struct",
        RecordKind::Union => "union",
    };
    let fields = if rec.kind == RecordKind::Struct {
        rec.fields
            .iter()
            .filter(|f| f.bit_width.is_none())
            .filter_map(|f| f.name.as_ref().map(|n| (n.clone(), f.byte_offset)))
            .collect()
    } else {
        Vec::new()
    };
    Agg {
        keyword,
        name: rec.tag.clone().unwrap_or_else(|| needle.to_owned()),
        size: rec.size,
        align: rec.align,
        fields,
    }
}

fn clang_available() -> bool {
    Command::new("clang")
        .arg("--version")
        .output()
        .map(|out| out.status.success())
        .unwrap_or(false)
}

/// The LP64 identity-table triples; utiny's type table is VM64, so these are
/// the only triples the VM64 probe can be diffed against.
const LP64_TRIPLES: [&str; 2] = ["aarch64-apple-darwin", "x86_64-unknown-linux-gnu"];
const WASM32_TRIPLE: &str = "wasm32-unknown-unknown";

fn assert_clang_accepts(project: &TempProject, probe: &str, triples: &[&str]) {
    if !clang_available() {
        eprintln!("skipping clang layout differential: clang is not on PATH");
        return;
    }
    let path = project.0.join("layout_probe.c");
    fs::write(&path, probe).expect("write clang probe");
    for &triple in triples {
        if !sysroot_available(triple) {
            eprintln!("skip {triple}: no multiarch sysroot in this environment");
            continue;
        }
        let output = Command::new("clang")
            .args(["-std=c11", "-fsyntax-only", "-target", triple])
            .arg(&path)
            .output()
            .expect("run clang");
        assert!(
            output.status.success(),
            "clang rejected the utiny layout for {triple}:\n{probe}\nstderr:\n{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

fn size_align_probe(checked: &utiny_compiler::c_v2::CheckedUnit) -> String {
    let mut probe = String::from(DECLARATIONS);
    let mut asserts = 0;
    for (needle, size, align) in [("Mixed", 24u64, 8u64), ("Nested", 32, 8), ("Wide", 8, 8)] {
        let agg = aggregate(checked, needle);
        assert_eq!(
            (agg.size, agg.align),
            (size, align),
            "utiny layout for {needle} must match the clang baseline"
        );
        probe.push_str(&format!(
            "_Static_assert(sizeof({kw} {name}) == {size}, \"sizeof {name}\");\n",
            kw = agg.keyword,
            name = agg.name,
            size = agg.size
        ));
        probe.push_str(&format!(
            "_Static_assert(_Alignof({kw} {name}) == {align}, \"alignof {name}\");\n",
            kw = agg.keyword,
            name = agg.name,
            align = agg.align
        ));
        asserts += 2;
    }
    probe.push_str("\nint main(void) { return 0; }\n");
    assert_eq!(
        asserts, 6,
        "every fixture aggregate must contribute two asserts"
    );
    probe
}

fn offset_probe(checked: &utiny_compiler::c_v2::CheckedUnit) -> String {
    let mut probe = String::from(DECLARATIONS);
    let mut asserts = 0;
    let expected: [(&str, Vec<(String, u64)>); 2] = [
        (
            "Mixed",
            vec![
                ("a".to_owned(), 0),
                ("b".to_owned(), 8),
                ("c".to_owned(), 16),
            ],
        ),
        ("Nested", vec![("m".to_owned(), 0), ("tail".to_owned(), 24)]),
    ];
    for (needle, offsets) in expected {
        let agg = aggregate(checked, needle);
        assert_eq!(agg.keyword, "struct", "offset probe needs a struct");
        assert_eq!(
            agg.fields, offsets,
            "utiny field offsets for {needle} must match the clang baseline"
        );
        for (field, offset) in &agg.fields {
            probe.push_str(&format!(
                "_Static_assert(__builtin_offsetof(struct {name}, {field}) == {offset}, \"offset {name}.{field}\");\n",
                name = agg.name,
                field = field,
                offset = offset
            ));
            asserts += 1;
        }
    }
    probe.push_str("\nint main(void) { return 0; }\n");
    assert!(
        asserts == 5,
        "the fixture must expose exactly five named field offsets (Mixed a/b/c, Nested m/tail), saw {asserts}"
    );
    probe
}

/// clang wasm32 is ILP32 (`long` is 4 bytes), verified against both c_v2 and clang.
const WASM32_SIZE_ALIGN_PROBE: &str = r#"
struct Mixed { signed char a; long b; short c; };
struct Nested { struct Mixed m; int tail; };
union Wide { int i; double d; };
_Static_assert(sizeof(struct Mixed) == 12, "sizeof Mixed");
_Static_assert(_Alignof(struct Mixed) == 4, "alignof Mixed");
_Static_assert(sizeof(struct Nested) == 16, "sizeof Nested");
_Static_assert(_Alignof(struct Nested) == 4, "alignof Nested");
_Static_assert(sizeof(union Wide) == 8, "sizeof Wide");
_Static_assert(_Alignof(union Wide) == 8, "alignof Wide");
int main(void) { return 0; }
"#;

const WASM32_OFFSET_PROBE: &str = r#"
struct Mixed { signed char a; long b; short c; };
struct Nested { struct Mixed m; int tail; };
_Static_assert(__builtin_offsetof(struct Mixed, a) == 0, "offset Mixed.a");
_Static_assert(__builtin_offsetof(struct Mixed, b) == 4, "offset Mixed.b");
_Static_assert(__builtin_offsetof(struct Mixed, c) == 8, "offset Mixed.c");
_Static_assert(__builtin_offsetof(struct Nested, m) == 0, "offset Nested.m");
_Static_assert(__builtin_offsetof(struct Nested, tail) == 12, "offset Nested.tail");
int main(void) { return 0; }
"#;

// TEST-ABI-LAYOUT-01: sizeof and alignof agree with clang on the LP64
// targets and wasm32 ILP32 in c_v2, plus Session::build V3 smoke check.
#[test]
fn test_abi_layout_01_size_and_align_match_clang() {
    let (project, _outcome) = fixture("size-align");
    for triple in LP64_TRIPLES {
        let checked = checked_for_triple(triple);
        assert_clang_accepts(&project, &size_align_probe(&checked), &[triple]);
    }
    let wasm = checked_for_triple(WASM32_TRIPLE);
    assert_eq!(
        (
            aggregate(&wasm, "Mixed").size,
            aggregate(&wasm, "Mixed").align
        ),
        (12, 4)
    );
    assert_eq!(
        (
            aggregate(&wasm, "Nested").size,
            aggregate(&wasm, "Nested").align
        ),
        (16, 4)
    );
    assert_eq!(
        (
            aggregate(&wasm, "Wide").size,
            aggregate(&wasm, "Wide").align
        ),
        (8, 8)
    );
    assert_clang_accepts(&project, WASM32_SIZE_ALIGN_PROBE, &[WASM32_TRIPLE]);
}

// TEST-ABI-LAYOUT-02: every field offset agrees with clang on the LP64
// targets and wasm32 ILP32 in c_v2.
#[test]
fn test_abi_layout_02_field_offsets_match_clang() {
    let (project, _outcome) = fixture("offsets");
    for triple in LP64_TRIPLES {
        let checked = checked_for_triple(triple);
        assert_clang_accepts(&project, &offset_probe(&checked), &[triple]);
    }
    let wasm = checked_for_triple(WASM32_TRIPLE);
    assert_eq!(
        aggregate(&wasm, "Mixed").fields,
        vec![
            ("a".to_owned(), 0),
            ("b".to_owned(), 4),
            ("c".to_owned(), 8)
        ]
    );
    assert_eq!(
        aggregate(&wasm, "Nested").fields,
        vec![("m".to_owned(), 0), ("tail".to_owned(), 12)]
    );
    assert_clang_accepts(&project, WASM32_OFFSET_PROBE, &[WASM32_TRIPLE]);
}

// TEST-ABI-LAYOUT-03: size is always a multiple of align.
#[test]
fn test_abi_layout_03_size_is_a_multiple_of_align() {
    let (_project, _outcome) = fixture("multiple");
    for triple in [LP64_TRIPLES[0], LP64_TRIPLES[1], WASM32_TRIPLE] {
        let checked = checked_for_triple(triple);
        let mut checked_count = 0;
        for name in ["Mixed", "Nested", "Wide"] {
            let agg = aggregate(&checked, name);
            assert!(agg.align > 0, "aggregate alignment must be positive");
            assert_eq!(
                agg.size % agg.align,
                0,
                "aggregate {name} size {} is not a multiple of align {} on {triple}",
                agg.size,
                agg.align
            );
            checked_count += 1;
        }
        assert_eq!(checked_count, 3);
    }
}

// TEST-V2-ABI-01: unified TargetSpec + classify_aggregate handles SysV64 eightbyte
// float/int classification, AAPCS64 HFA, WasmAbi single-scalar vs indirect, and
// over-aligned rejection, cross-checked with host clang.
#[test]
fn test_v2_abi_01_target_spec_hfa_and_overaligned_differential() {
    use utiny_abi::{
        AbiClass, AbiError, ArgPassMode, CcId, FieldLayout, ScalarAbiKind, TargetSpec, TypeLayout,
        classify_aggregate,
    };

    let sysv = TargetSpec::from_triple("x86_64-unknown-linux-gnu").expect("sysv");
    let aapcs = TargetSpec::from_triple("aarch64-unknown-linux-gnu").expect("aapcs");
    let wasm = TargetSpec::from_triple("wasm32-unknown-unknown").expect("wasm");
    assert_eq!(sysv.cc_id, CcId::Sysv64);
    assert_eq!(aapcs.cc_id, CcId::Aapcs64);
    assert_eq!(wasm.cc_id, CcId::WasmAbi);
    assert_eq!(wasm.pointer_width, 4);
    assert!(TargetSpec::from_triple("mips64-unknown-linux-gnu").is_none());

    let hfa2_f64 = TypeLayout {
        size: 16,
        align: 8,
        fields: vec![
            FieldLayout {
                offset: 0,
                size: 8,
                kind: ScalarAbiKind::Float(64),
            },
            FieldLayout {
                offset: 8,
                size: 8,
                kind: ScalarAbiKind::Float(64),
            },
        ],
    };
    let sysv_plan = classify_aggregate(&sysv, &hfa2_f64).expect("sysv f64x2");
    assert_eq!(
        sysv_plan.mode,
        ArgPassMode::Direct(vec![AbiClass::Float, AbiClass::Float])
    );
    let aapcs_plan = classify_aggregate(&aapcs, &hfa2_f64).expect("aapcs hfa");
    assert_eq!(
        aapcs_plan.mode,
        ArgPassMode::Hfa {
            elem: ScalarAbiKind::Float(64),
            count: 2
        }
    );
    assert_eq!(
        classify_aggregate(&wasm, &hfa2_f64)
            .expect("wasm f64x2")
            .mode,
        ArgPassMode::Indirect
    );

    let over = TypeLayout {
        size: 32,
        align: 32,
        fields: vec![FieldLayout {
            offset: 0,
            size: 8,
            kind: ScalarAbiKind::Int(64),
        }],
    };
    assert!(matches!(
        classify_aggregate(&sysv, &over),
        Err(AbiError::OverAligned { align: 32 })
    ));

    // Differential check against host clang for { double a; double b; } size/align.
    let project = TempProject::new("v2-abi-01");
    let probe = r#"
struct Hfa2 { double a; double b; };
_Static_assert(sizeof(struct Hfa2) == 16, "sizeof Hfa2");
_Static_assert(_Alignof(struct Hfa2) == 8, "alignof Hfa2");
"#;
    assert_clang_accepts(&project, probe, &LP64_TRIPLES);
}
