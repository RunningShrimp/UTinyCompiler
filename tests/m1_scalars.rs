use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::{Value, json};
use utiny_compiler::diagnostic::SourceSpan;
use utiny_compiler::driver::CacheMode;
use utiny_compiler::driver::evidence::VerificationPlan;
use utiny_compiler::ir::v2::artifact::ArtifactV2;
use utiny_compiler::ir::v2::inst::{
    BlockIrV2, CastMode, CompareOpV2, FloatOp, FunctionIrV2, InstructionV2, IntOp, OverflowMode,
    ProgramIrV2, TerminatorV2,
};
use utiny_compiler::ir::v2::types::{
    FloatWidth, IntWidth, NominalId, StructFieldDef, TypeId, TypeKind, TypeTable,
};
use utiny_compiler::ir::v2::verify::verify_ir_v2;
use utiny_compiler::ir::v2::vm::{RunLimitsV2, VmValue, execute_v2, execute_v2_function};
use utiny_compiler::numerics::{
    CANONICAL_F32_QNAN, CANONICAL_F64_QNAN, DATA_MODEL_VERSION, ExactFloat, FloatClass,
    NUMERIC_SEMANTICS_VERSION, classify_f32, classify_f64,
};
use utiny_compiler::{
    CapabilitiesQuery, Manifest, ProjectInput, Request, Response, Session, Status,
};

struct TempProject(PathBuf);

impl TempProject {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let path = std::env::temp_dir().join(format!(
            "utiny-m1-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&path).expect("create temp project dir");
        Self(path)
    }

    fn write(&self, rel: &str, contents: &str) {
        let full = self.0.join(rel);
        if let Some(parent) = full.parent() {
            fs::create_dir_all(parent).expect("create parent dir");
        }
        fs::write(full, contents).expect("write source");
    }

    fn project(&self, profile: &str, target: &str, files: &[&str]) -> ProjectInput {
        ProjectInput::from_manifest(
            self.0.clone(),
            Manifest {
                language_profile: profile.to_owned(),
                target: target.to_owned(),
                files: files.iter().map(|f| (*f).to_owned()).collect(),
            },
        )
    }
}

impl Drop for TempProject {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn verify_run(input: &ProjectInput, plan: Value) -> Response {
    let plan: VerificationPlan = serde_json::from_value(plan).expect("valid plan");
    Session::new().execute(Request::Verify(input.clone(), plan))
}

// TEST-M1-CAP: capabilities reports LP64-det data model, M1 supported, M2-M5 recognized_unsupported
#[test]
fn test_m1_cap_capabilities_and_profile_target_isolation() {
    let session = Session::new();

    for profile in ["c11/0.2", "go1/0.2"] {
        let resp = session.execute(Request::Capabilities(CapabilitiesQuery {
            language_profile: Some(profile.to_owned()),
            target: Some("utiny-vm64-v2".to_owned()),
            operation: None,
        }));
        assert_eq!(resp.status, Status::Ok, "{profile}: {:?}", resp.diagnostics);
        assert_eq!(resp.result["supported"], true);
        assert_eq!(resp.result["data_model"]["version"], DATA_MODEL_VERSION);
        assert_eq!(
            resp.result["data_model"]["numeric_semantics_version"],
            NUMERIC_SEMANTICS_VERSION
        );
        assert_eq!(resp.result["data_model"]["c11_long_double_width"], 64);
        assert_eq!(resp.result["data_model"]["endianness"], "little");

        let caps = resp.result["type_capabilities"]
            .as_array()
            .expect("type_capabilities array");
        let status_of = |id: &str| {
            caps.iter()
                .find(|c| c["id"] == id)
                .unwrap_or_else(|| panic!("missing capability {id}"))["status"]
                .as_str()
                .expect("status str")
                .to_owned()
        };
        assert_eq!(status_of("type.scalar.f32"), "supported");
        assert_eq!(status_of("type.scalar.f64"), "supported");
        assert_eq!(status_of("type.scalar.int_widths"), "supported");
        assert_eq!(status_of("type.scalar.complex"), "supported");
        if profile == "c11/0.2" {
            assert_eq!(status_of("type.chan.go"), "outside_profile");
            assert_eq!(status_of("type.generics.go"), "outside_profile");
        }
    }

    // Mismatched profile/target must be rejected
    let project = TempProject::new();
    project.write("main.c", "int main(void) { return 0; }\n");
    let bad = project.project("c11/0.2", "utiny-vm32-v1", &["main.c"]);
    let resp = session.execute(Request::Check(bad));
    assert_eq!(resp.status, Status::Failed);
    assert_eq!(resp.diagnostics[0].code, "E-TARGET-PROFILE-MISMATCH");

    let bad2 = project.project("c0-safe/0.1", "utiny-vm64-v2", &["main.c"]);
    let resp2 = session.execute(Request::Check(bad2));
    assert_eq!(resp2.status, Status::Failed);
    assert_eq!(resp2.diagnostics[0].code, "E-TARGET-PROFILE-MISMATCH");
}

// TEST-M1-GOLD: cross-host deterministic bit-pattern golden vectors
#[test]
fn test_m1_gold_exact_decimal_rounding_and_special_ieee_values() {
    // Decimal exact single-rounding to binary32 & binary64
    assert_eq!(
        ExactFloat::parse_decimal("0.1")
            .unwrap()
            .to_f32_bits()
            .unwrap(),
        0x3dcc_cccd_u32
    );
    assert_eq!(
        ExactFloat::parse_decimal("0.1")
            .unwrap()
            .to_f64_bits()
            .unwrap(),
        0x3fb9_9999_9999_999a_u64
    );
    assert_eq!(
        ExactFloat::parse_decimal("-0.0")
            .unwrap()
            .to_f32_bits()
            .unwrap(),
        0x8000_0000_u32
    );
    assert_eq!(
        ExactFloat::parse_decimal("-0.0")
            .unwrap()
            .to_f64_bits()
            .unwrap(),
        0x8000_0000_0000_0000_u64
    );
    // Smallest positive f32 subnormal: 2^-149 ≈ 1.401298464324817e-45
    assert_eq!(
        ExactFloat::parse_decimal("1.401298464324817e-45")
            .unwrap()
            .to_f32_bits()
            .unwrap(),
        0x0000_0001_u32
    );
    // Exact ties-to-even: 16777217 (2^24 + 1) rounds to 2^24 (even), 16777219 (2^24 + 3) rounds to 2^24 + 4
    assert_eq!(
        ExactFloat::parse_decimal("16777217")
            .unwrap()
            .to_f32_bits()
            .unwrap(),
        0x4b80_0000_u32
    );
    assert_eq!(
        ExactFloat::parse_decimal("16777219")
            .unwrap()
            .to_f32_bits()
            .unwrap(),
        0x4b80_0002_u32
    );
    // Hex float literal: 0x1.8p+1 = 3.0
    assert_eq!(
        ExactFloat::parse_hex("0x1.8p+1")
            .unwrap()
            .to_f64_bits()
            .unwrap(),
        0x4008_0000_0000_0000_u64
    );
    assert_eq!(classify_f32(CANONICAL_F32_QNAN), FloatClass::Nan);
    assert_eq!(classify_f64(CANONICAL_F64_QNAN), FloatClass::Nan);
    assert_eq!(classify_f32(0x8000_0000), FloatClass::NegZero);
    assert_eq!(classify_f64(0x7ff0_0000_0000_0000), FloatClass::PosInf);
    assert_eq!(classify_f64(0xfff0_0000_0000_0000), FloatClass::NegInf);
}

// TEST-M1-C11-CONV & TEST-M1-C11-SCALARS: C11 full scalars, UAC, sizeof, complex, deterministic traps
#[test]
fn test_m1_c11_scalars_uac_complex_and_deterministic_traps() {
    let project = TempProject::new();
    project.write(
        "main.c",
        r#"
double uac_example(void) {
    unsigned int u = 1u;
    int s = -2;
    double r = u + s;
    return r;
}

float div_by_zero_inf(void) {
    float a = 1.0f;
    float z = -0.0f;
    return a / z;
}

float div_by_zero_nan(void) {
    float z = 0.0f;
    return z / z;
}

int nan_comparisons(void) {
    double n = 0.0 / 0.0;
    int eq = (n == n);
    int ne = (n != n);
    int lt = (n < 1.0);
    int zeq = (+0.0 == -0.0);
    return (eq << 3) | (ne << 2) | (lt << 1) | zeq;
}

long long sizes_and_promotions(void) {
    _Bool b = 42;
    char c = -1;
    unsigned char uc = 250;
    short sh = -3;
    unsigned short ush = 5;
    long l = 100L;
    unsigned long ul = 200UL;
    long long ll = 300LL;
    unsigned long long ull = 400ULL;
    long double ld = 1.5L;
    long long sum = (long long)b + c + uc + sh + ush + l + (long long)ul + ll + (long long)ull + (long long)(ld * 2.0L);
    long long sz = (long long)(sizeof(_Bool) * 10000 + sizeof(char) * 1000 + sizeof(short) * 100
        + sizeof(int) * 10 + sizeof(long) + sizeof(long double));
    return sum * 100000 + sz;
}

double complex_div_real(void) {
    double _Complex a = 1.0 + 2.0i;
    double _Complex b = 3.0 - 4.0i;
    double _Complex q = a / b;
    return __real__ q;
}

int signed_overflow_trap(int x) {
    return x + 1;
}

int bad_shift_trap(int x) {
    return 1 << x;
}

int bad_float_to_int_trap(double d) {
    return (int)d;
}

int main(void) {
    return nan_comparisons();
}
"#,
    );

    let input = project.project("c11/0.2", "utiny-vm64-v2", &["main.c"]);
    let resp = verify_run(
        &input,
        json!({
            "checks": [
                {"id": "check", "required": true, "kind": "check"},
                {"id": "main", "required": true, "dependencies": ["check"], "kind": "run",
                 "expected": {"kind": "i32", "value": 5}},
                {"id": "uac", "required": true, "dependencies": ["check"], "kind": "run",
                 "entry": "uac_example",
                 "expected": {"kind": "f64", "bits": 0x41ef_ffff_ffe0_0000_u64}},
                {"id": "neg_inf", "required": true, "dependencies": ["check"], "kind": "run",
                 "entry": "div_by_zero_inf",
                 "expected": {"kind": "f32", "bits": 0xff80_0000_u32}},
                {"id": "qnan", "required": true, "dependencies": ["check"], "kind": "run",
                 "entry": "div_by_zero_nan",
                 "expected": {"kind": "f32", "bits": CANONICAL_F32_QNAN}},
                {"id": "sizes", "required": true, "dependencies": ["check"], "kind": "run",
                 "entry": "sizes_and_promotions",
                 "expected": {"kind": "i64", "value": 125511256_i64}},
                {"id": "cdiv", "required": true, "dependencies": ["check"], "kind": "run",
                 "entry": "complex_div_real",
                 "expected": {"kind": "f64", "bits": (-0.2_f64).to_bits()}},
                {"id": "ovf", "required": true, "dependencies": ["check"], "kind": "run",
                 "entry": "signed_overflow_trap",
                 "args": [{"kind": "i32", "value": i32::MAX}],
                 "expected": {"kind": "fault", "code": "E-VM-OVERFLOW"}},
                {"id": "shf", "required": true, "dependencies": ["check"], "kind": "run",
                 "entry": "bad_shift_trap",
                 "args": [{"kind": "i32", "value": 32}],
                 "expected": {"kind": "fault", "code": "E-VM-SHIFT-OVERFLOW"}},
                {"id": "f2i", "required": true, "dependencies": ["check"], "kind": "run",
                 "entry": "bad_float_to_int_trap",
                 "args": [{"kind": "f64", "bits": 1e30_f64.to_bits()}],
                 "expected": {"kind": "fault", "code": "E-VM-FLOAT-TO-INT"}}
            ]
        }),
    );
    assert_eq!(resp.status, Status::Ok, "verify failed: {:#?}", resp);
    assert_eq!(resp.result["overall_status"], "complete_pass");
}

// TEST-M1-GO-CONV & TEST-M1-GO-SCALARS: Go strong typing, untyped constants, complex, explicit conversions
#[test]
fn test_m1_go1_scalars_untyped_constants_and_strict_no_implicit_conversion() {
    let project = TempProject::new();
    // Negative test: Go MUST reject implicit conversion int32 -> float32
    project.write(
        "bad.go",
        "package main\nfunc main() {\n\tvar a int32 = 1\n\tvar b float32 = a\n\t_ = b\n}\n",
    );
    let bad_input = project.project("go1/0.2", "utiny-vm64-v2", &["bad.go"]);
    let bad_resp = Session::new().execute(Request::Check(bad_input));
    assert_eq!(bad_resp.status, Status::Failed);
    let diag = &bad_resp.diagnostics[0];
    assert_eq!(diag.code, "E-TYPE-ASSIGN");
    assert_eq!(diag.expected.as_deref(), Some(&json!("float32")));
    assert_eq!(diag.actual.as_deref(), Some(&json!("int32")));
    assert!(diag.primary.is_some());
    assert!(diag.constraint_id.is_some());
    assert!(diag.suggestions.is_empty());

    // Positive test: full scalar widths, untyped constants > i64::MAX, rune/byte, complex, saturation
    project.write(
        "main.go",
        r#"package main

const huge = 1000000000000000000000000000000
const reduced = huge - 999999999999999999999999999958
const piQuarter = 3.14159265358979323846264338327950288 / 4.0

func main() {}

func untypedCheck() int64 {
	var r rune = 'A'
	var b byte = 200
	return int64(reduced) + int64(r) + int64(b)
}

func wrapInt8(a int8, b int8) int8 {
	return a + b
}

func zeroValues() int {
	var i int
	var u uint
	var p uintptr
	var f float64
	var ok bool
	if !ok && i == 0 && u == 0 && p == 0 && f == 0.0 {
		return 1
	}
	return 0
}

func complexCalc() float64 {
	c1 := complex(1.0, 2.0)
	c2 := 3.0 + 4.0i
	prod := c1 * c2
	return real(prod) + imag(prod)
}

func floatToIntSat(x float64) int32 {
	return int32(x)
}

func negShift(n int) int {
	return 1 << n
}
"#,
    );
    let ok_input = project.project("go1/0.2", "utiny-vm64-v2", &["main.go"]);
    let resp = verify_run(
        &ok_input,
        json!({
            "checks": [
                {"id": "check", "required": true, "kind": "check"},
                {"id": "main", "required": true, "dependencies": ["check"], "kind": "run",
                 "expected": {"kind": "unit"}},
                {"id": "untyped", "required": true, "dependencies": ["check"], "kind": "run",
                 "entry": "untypedCheck",
                 "expected": {"kind": "i64", "value": 42 + 65 + 200}},
                {"id": "wrap", "required": true, "dependencies": ["check"], "kind": "run",
                 "entry": "wrapInt8",
                 "args": [{"kind": "i8", "value": 127}, {"kind": "i8", "value": 1}],
                 "expected": {"kind": "i8", "value": -128}},
                {"id": "zero", "required": true, "dependencies": ["check"], "kind": "run",
                 "entry": "zeroValues",
                 "expected": {"kind": "i64", "value": 1}},
                {"id": "cplx", "required": true, "dependencies": ["check"], "kind": "run",
                 "entry": "complexCalc",
                 "expected": {"kind": "f64", "bits": 5.0_f64.to_bits()}},
                {"id": "sat_hi", "required": true, "dependencies": ["check"], "kind": "run",
                 "entry": "floatToIntSat",
                 "args": [{"kind": "f64", "bits": 1e30_f64.to_bits()}],
                 "expected": {"kind": "i32", "value": i32::MAX}},
                {"id": "sat_nan", "required": true, "dependencies": ["check"], "kind": "run",
                 "entry": "floatToIntSat",
                 "args": [{"kind": "f64", "bits": CANONICAL_F64_QNAN}],
                 "expected": {"kind": "i32", "value": 0}},
                {"id": "neg_shift", "required": true, "dependencies": ["check"], "kind": "run",
                 "entry": "negShift",
                 "args": [{"kind": "i64", "value": -1}],
                 "expected": {"kind": "fault", "code": "E-VM-NEGATIVE-SHIFT"}}
            ]
        }),
    );
    assert_eq!(resp.status, Status::Ok, "go1 verify failed: {:#?}", resp);
    assert_eq!(resp.result["overall_status"], "complete_pass");
}

// TEST-M1-IRV2: IR v2 verifier negative tests & ArtifactV2 digest tampering
#[test]
fn test_m1_irv2_verifier_rejects_malformed_types_and_instructions() {
    let table = TypeTable::new_v2();
    let i32_id = table.i32_id();
    let f32_id = table.f32_id();
    let bool_id = table.bool_id();

    let valid_span = SourceSpan {
        file: "main.c".to_owned(),
        start: 0,
        end: 1,
    };

    let make_program = |table: TypeTable, instructions: Vec<InstructionV2>| {
        let type_table_digest = table.digest();
        let aggregate_layout_digest = table.aggregate_layout_digest();
        ProgramIrV2 {
            target: "utiny-vm64-v2".to_owned(),
            snapshot_id: "sha256:test".to_owned(),
            data_model_version: DATA_MODEL_VERSION.to_owned(),
            type_rules_version: "type-rules-v2".to_owned(),
            numeric_semantics_version: NUMERIC_SEMANTICS_VERSION.to_owned(),
            type_table_digest,
            aggregate_layout_digest,
            type_table: table,
            functions: vec![FunctionIrV2 {
                name: "main".to_owned(),
                params: Vec::new(),
                results: vec![i32_id],
                entry: 0,
                blocks: vec![BlockIrV2 {
                    instructions,
                    terminator: TerminatorV2::Return { count: 1 },
                }],
            }],
            itables: Vec::new(),
        }
    };

    // Valid baseline verifies and executes
    let ok = verify_ir_v2(
        make_program(
            table.clone(),
            vec![InstructionV2::ConstInt {
                ty: i32_id,
                bits: 7,
            }],
        ),
        "c11/0.2",
    )
    .expect("valid v2 program must verify");
    assert_eq!(
        execute_v2(&ok, RunLimitsV2::default()).unwrap(),
        vec![VmValue::Int {
            width: IntWidth::I32,
            signed: true,
            bits: 7,
        }]
    );

    // 1. Out-of-bounds TypeId
    let bad_ty = make_program(
        table.clone(),
        vec![InstructionV2::ConstInt {
            ty: TypeId(9999),
            bits: 1,
        }],
    );
    assert_eq!(
        verify_ir_v2(bad_ty, "c11/0.2").unwrap_err().code,
        "E-IR-TYPE-ID"
    );

    // 2. Direct by-value cycle in TypeTable
    let mut cyclic = TypeTable::new_v2();
    let self_id = TypeId(cyclic.len() as u32);
    cyclic.push_raw(TypeKind::Struct {
        nominal_id: NominalId {
            profile: "c11/0.2".to_owned(),
            file: "main.c".to_owned(),
            name: "Cycle".to_owned(),
            def_digest: "sha256:cycle".to_owned(),
        },
        fields: vec![StructFieldDef {
            name: "next".to_owned(),
            ty: self_id,
            byte_offset: 0,
            bitfield: None,
            embedded: false,
        }],
        size: 8,
        align: 8,
        has_flex_array: false,
    });
    let cyclic_prog = make_program(
        cyclic,
        vec![InstructionV2::ConstInt {
            ty: i32_id,
            bits: 0,
        }],
    );
    assert_eq!(
        verify_ir_v2(cyclic_prog, "c11/0.2").unwrap_err().code,
        "E-IR-TYPE-CYCLE"
    );

    // 3. Oversized by-value aggregate (> 64 KiB)
    let mut big = TypeTable::new_v2();
    big.push_raw(TypeKind::Array {
        elem: i32_id,
        len: 20_000, // 80 KiB > 64 KiB
    });
    let big_prog = make_program(
        big,
        vec![InstructionV2::ConstInt {
            ty: i32_id,
            bits: 0,
        }],
    );
    assert_eq!(
        verify_ir_v2(big_prog, "c11/0.2").unwrap_err().code,
        "E-IR-AGGREGATE-SIZE"
    );

    // 4. Wrong operand type for FloatOpAt
    let bad_fp = make_program(
        table.clone(),
        vec![
            InstructionV2::ConstInt {
                ty: i32_id,
                bits: 1,
            },
            InstructionV2::ConstInt {
                ty: i32_id,
                bits: 2,
            },
            InstructionV2::FloatOpAt {
                ty: f32_id,
                op: FloatOp::Add,
                source: valid_span.clone(),
            },
            InstructionV2::Drop,
            InstructionV2::ConstInt {
                ty: i32_id,
                bits: 0,
            },
        ],
    );
    assert_eq!(
        verify_ir_v2(bad_fp, "c11/0.2").unwrap_err().code,
        "E-IR-TYPE"
    );

    // 5. Invalid CastAt (bool -> f32 directly disallowed)
    let bad_cast = make_program(
        table.clone(),
        vec![
            InstructionV2::ConstBool(true),
            InstructionV2::CastAt {
                from: bool_id,
                to: f32_id,
                mode: CastMode::FloatToFloat,
                source: valid_span.clone(),
            },
            InstructionV2::Drop,
            InstructionV2::ConstInt {
                ty: i32_id,
                bits: 0,
            },
        ],
    );
    assert_eq!(
        verify_ir_v2(bad_cast, "c11/0.2").unwrap_err().code,
        "E-IR-CAST"
    );

    // 6. Invalid source span on IntOpAt
    let bad_span = make_program(
        table.clone(),
        vec![
            InstructionV2::ConstInt {
                ty: i32_id,
                bits: 1,
            },
            InstructionV2::ConstInt {
                ty: i32_id,
                bits: 2,
            },
            InstructionV2::IntOpAt {
                ty: i32_id,
                op: IntOp::Add,
                overflow: OverflowMode::Checked,
                source: SourceSpan {
                    file: "../escape.c".to_owned(),
                    start: 5,
                    end: 2,
                },
            },
        ],
    );
    assert_eq!(
        verify_ir_v2(bad_span, "c11/0.2").unwrap_err().code,
        "E-IR-SOURCE-SPAN"
    );

    // 7. ArtifactV2 round-trip & tamper rejection
    let artifact = ArtifactV2::from_verified("c11/0.2", &ok).expect("create v2 artifact");
    let mut encoded = artifact.encode().expect("encode v2 artifact");
    let decoded = ArtifactV2::decode_and_verify(&encoded).expect("decode v2 artifact");
    assert_eq!(decoded.target(), "utiny-vm64-v2");
    assert_eq!(decoded.language_profile(), "c11/0.2");
    assert_eq!(
        execute_v2_function(decoded.verified(), "main", &[], RunLimitsV2::default()).unwrap(),
        vec![VmValue::Int {
            width: IntWidth::I32,
            signed: true,
            bits: 7,
        }]
    );

    let needle = b"\"bits\": 7";
    let pos = encoded
        .windows(needle.len())
        .position(|w| w == needle)
        .expect("bits field present");
    encoded[pos + needle.len() - 1] = b'8';
    assert_eq!(
        ArtifactV2::decode_and_verify(&encoded).unwrap_err().code,
        "E-ARTIFACT-DIGEST"
    );

    let _ = (FloatWidth::F32, CompareOpV2::Eq);
}

// TEST-M1-INC-PARITY: incremental vs forced full parity on scalar type changes
#[test]
fn test_m1_incremental_parity_on_scalar_type_changes() {
    let project = TempProject::new();
    let session = Session::new();
    let full = Session::new().with_cache_mode(CacheMode::Full);

    // C11 edit sequence: int -> double -> type error -> fixed -> unsigned long
    let c11_steps = [
        (
            "int helper(void) { return 3; }\n",
            "int helper(void);\nint main(void) { return helper(); }\n",
        ),
        (
            "double helper(void) { return 3.5; }\n",
            "double helper(void);\nint main(void) { return (int)(helper() * 2.0); }\n",
        ),
        (
            "double helper(void) { return 3.5; }\n",
            "int helper(void);\nint main(void) { return helper(); }\n",
        ),
        (
            "unsigned long helper(void) { return 9UL; }\n",
            "unsigned long helper(void);\nint main(void) { return (int)helper(); }\n",
        ),
    ];
    for (idx, (helper, main)) in c11_steps.iter().enumerate() {
        project.write("helper.c", helper);
        project.write("main.c", main);
        let input = project.project("c11/0.2", "utiny-vm64-v2", &["main.c", "helper.c"]);
        let inc = session.execute(Request::Build(input.clone()));
        let fl = full.execute(Request::Build(input));
        assert_eq!(inc.status, fl.status, "c11 step {idx}");
        assert_eq!(inc.snapshot_id, fl.snapshot_id, "c11 step {idx}");
        assert_eq!(
            serde_json::to_value(&inc.diagnostics).unwrap(),
            serde_json::to_value(&fl.diagnostics).unwrap(),
            "c11 step {idx}"
        );
        let mut inc_res = inc.result.clone();
        let mut fl_res = fl.result.clone();
        if let Some(o) = inc_res.as_object_mut() {
            o.remove("reuse");
        }
        if let Some(o) = fl_res.as_object_mut() {
            o.remove("reuse");
        }
        assert_eq!(inc_res, fl_res, "c11 step {idx}");
    }

    // Go1 edit sequence: int32 -> float64 -> type mismatch error -> fixed
    let go1_steps = [
        (
            "package main\nfunc helper() int32 { return 4 }\n",
            "package main\nfunc main() { var x int32 = helper(); _ = x }\n",
        ),
        (
            "package main\nfunc helper() float64 { return 4.5 }\n",
            "package main\nfunc main() { var x int32 = helper(); _ = x }\n",
        ),
        (
            "package main\nfunc helper() float64 { return 4.5 }\n",
            "package main\nfunc main() { var x int32 = int32(helper()); _ = x }\n",
        ),
    ];
    for (idx, (helper, main)) in go1_steps.iter().enumerate() {
        project.write("helper.go", helper);
        project.write("main.go", main);
        let input = project.project("go1/0.2", "utiny-vm64-v2", &["main.go", "helper.go"]);
        let inc = session.execute(Request::Build(input.clone()));
        let fl = full.execute(Request::Build(input));
        assert_eq!(inc.status, fl.status, "go1 step {idx}");
        assert_eq!(inc.snapshot_id, fl.snapshot_id, "go1 step {idx}");
        assert_eq!(
            serde_json::to_value(&inc.diagnostics).unwrap(),
            serde_json::to_value(&fl.diagnostics).unwrap(),
            "go1 step {idx}"
        );
    }
}

// TEST-M1-EXHAUSTIVE-C11: loops, bitwise, compound assign, ternary, complex64, casts, diagnostics
#[test]
fn test_m1_c11_control_flow_operators_casts_and_diagnostics() {
    let project = TempProject::new();
    project.write(
        "main.c",
        r#"
float _Complex c64_ops(float _Complex a, float _Complex b) {
    float _Complex s = a + b;
    float _Complex d = s - b;
    float _Complex p = d * b;
    float _Complex q = p / b;
    return -q;
}

float c64_parts(float _Complex z) {
    return __real__ z + __imag__ z;
}

int control_and_bitwise(int n) {
    int acc = 0;
    int i = 0;
    while (i < n) {
        i += 1;
        if (i == 2) continue;
        if (i == 6) break;
        acc += i;
    }
    for (int k = 0; k < 4; k += 1) {
        acc = (acc ^ k) | (k & 1);
    }
    int mask = ~0;
    int neg = -acc;
    int logic = (!0 && (1 || 0)) ? (neg + mask) : 0;
    unsigned int u = 0x10u;
    u >>= 1;
    u <<= 1;
    unsigned long al = _Alignof(double) + _Alignof(float _Complex);
    int ch = 'A' + '\n' + '\x01' + '\0';
    int bin = 0b1010 + 012;
    return logic + (int)u + (int)al + ch + bin;
}

double all_casts(void) {
    _Bool b1 = 1.5;
    _Bool b2 = 0.0 + 1.0i;
    float f = (float)b1 + (float)b2 + 0x1.8p+1f;
    double _Complex dc = (double _Complex)b1 + (double _Complex)f;
    float _Complex fc = (float _Complex)dc;
    int from_c = (int)fc;
    float from_dc = (float)dc;
    unsigned char uc = (unsigned char)from_c;
    return (double)uc + (double)from_dc + (double)(1.5f == 1.5f) + (double)(1.0f < 2.0f);
}

void helper_void(void) {
    return;
}

int main(void) {
    helper_void();
    float _Complex z = c64_ops(1.0f + 2.0fi, 3.0f + 4.0fi);
    float parts = c64_parts(z);
    double c = all_casts();
    return control_and_bitwise(10) + (int)parts + (int)c;
}
"#,
    );
    let input = project.project("c11/0.2", "utiny-vm64-v2", &["main.c"]);
    let resp = verify_run(
        &input,
        json!({
            "checks": [
                {"id": "check", "required": true, "kind": "check"},
                {"id": "build", "required": true, "dependencies": ["check"], "kind": "build"},
                {"id": "unreach", "required": true, "dependencies": ["build"], "kind": "unreachable"},
                {"id": "c64", "required": true, "dependencies": ["build"], "kind": "run",
                 "entry": "c64_parts",
                 "args": [{"kind": "complex64", "re_bits": 1.5_f32.to_bits(), "im_bits": 2.5_f32.to_bits()}],
                 "expected": {"kind": "f32", "bits": 4.0_f32.to_bits()}},
                {"id": "main", "required": true, "dependencies": ["build"], "kind": "run",
                 "expected": {"kind": "i32", "value": 121}}
            ]
        }),
    );
    assert_eq!(resp.status, Status::Ok, "{:#?}", resp);

    for (src, expected_code) in [
        (
            "#include <stdio.h>\nint main(void) { return 0; }",
            "E-UNSUPPORTED-FEATURE",
        ),
        (
            "int main(void) { signed unsigned int x = 0; return x; }",
            "E-C11-TYPE",
        ),
        (
            "int main(void) { long long long x = 0; return 0; }",
            "E-C11-SYNTAX",
        ),
        (
            "int main(void) { int x = sizeof(void); return x; }",
            "E-TYPE-INCOMPLETE",
        ),
        ("int main(void) { break; return 0; }", "E-C11-LOOP-CONTROL"),
        (
            "int main(void) { continue; return 0; }",
            "E-C11-LOOP-CONTROL",
        ),
        (
            "int f(void) { int x = 1; } int main(void) { return f(); }",
            "E-C11-RETURN",
        ),
        (
            "void f(void) { return 1; } int main(void) { f(); return 0; }",
            "E-TYPE-RETURN",
        ),
        (
            "int main(void) { double _Complex a = 1.0i; return a < a; }",
            "E-TYPE-OPERATOR",
        ),
    ] {
        project.write("err.c", src);
        let inp = project.project("c11/0.2", "utiny-vm64-v2", &["err.c"]);
        let r = Session::new().execute(Request::Check(inp));
        assert_eq!(r.status, Status::Failed, "expected failure for {src}");
        assert_eq!(r.diagnostics[0].code, expected_code, "src={src}");
    }
}

// TEST-M1-EXHAUSTIVE-GO1: const blocks with iota, multi-return, loops, bitwise, complex64, errors
#[test]
fn test_m1_go1_const_iota_multireturn_loops_and_diagnostics() {
    let project = TempProject::new();
    project.write(
        "main.go",
        r#"package main

const (
	c0 = iota
	c1
	c2 = iota * 10
	cHex = 0x10
	cBin = 0b1010
	cOct = 0o12
	cFloat = 0x1.8p+1
	cImag = 2i + 1
)

func swap(a, b int64) (int64, int64) {
	return b, a
}

func ops(x uint32, y uint32) uint32 {
	var acc uint32 = (x & y) | (x ^ y) | (x &^ y)
	acc += 1
	acc -= 1
	acc *= 2
	acc /= 2
	acc %= 100
	acc ^= 3
	acc |= 1
	acc &= 0xff
	acc <<= 1
	acc >>= 1
	acc++
	acc--
	return ^acc ^ ^acc
}

func loopsAndShortCircuit(n int) int {
	const local = 5
	sum := 0
	for i := 0; i < n; i++ {
		if i == 1 {
			continue
		} else if i == 5 {
			break
		} else {
			sum += i
		}
	}
	a, b := swap(int64(sum), int64(local))
	_, c := swap(a, b)
	ok := (a > 0 && b > 0) || !(c == 0)
	if ok {
		return int(a + b + c) + c0 + c1 + c2 + cHex + cBin + cOct + int(cFloat) + int(real(cImag)) + int(imag(cImag))
	}
	return 0
}

func c64(r float32, i float32) float32 {
	z := complex(r, i)
	w := complex64(complex128(z))
	d := (w + w - w) * w / w
	neg := -d
	if neg == -w && neg != w {
		return real(w) + imag(w)
	}
	return 0
}

func castsAll(u uint64) float32 {
	i16 := int16(u)
	u16 := uint16(i16)
	u8 := uint8(u16)
	f64 := float64(u8)
	f32 := float32(f64)
	back := uint64(f32)
	return float32(back)
}

func main() {
	_ = ops(12, 5)
	_ = loopsAndShortCircuit(10)
	_ = c64(1.5, 2.5)
	_ = castsAll(42)
}
"#,
    );
    let input = project.project("go1/0.2", "utiny-vm64-v2", &["main.go"]);
    let resp = verify_run(
        &input,
        json!({
            "checks": [
                {"id": "check", "required": true, "kind": "check"},
                {"id": "build", "required": true, "dependencies": ["check"], "kind": "build"},
                {"id": "unreach", "required": true, "dependencies": ["build"], "kind": "unreachable"},
                {"id": "ops", "required": true, "dependencies": ["build"], "kind": "run",
                 "entry": "ops",
                 "args": [{"kind": "u32", "value": 12}, {"kind": "u32", "value": 5}],
                 "expected": {"kind": "u32", "value": 0}},
                {"id": "loops", "required": true, "dependencies": ["build"], "kind": "run",
                 "entry": "loopsAndShortCircuit",
                 "args": [{"kind": "i64", "value": 10}],
                 "expected": {"kind": "i64", "value": 82}},
                {"id": "c64", "required": true, "dependencies": ["build"], "kind": "run",
                 "entry": "c64",
                 "args": [{"kind": "f32", "bits": 2.0_f32.to_bits()}, {"kind": "f32", "bits": 2.0_f32.to_bits()}],
                 "expected": {"kind": "f32", "bits": 4.0_f32.to_bits()}},
                {"id": "casts", "required": true, "dependencies": ["build"], "kind": "run",
                 "entry": "castsAll",
                 "args": [{"kind": "u64", "value": 42}],
                 "expected": {"kind": "f32", "bits": 42.0_f32.to_bits()}}
            ]
        }),
    );
    assert_eq!(resp.status, Status::Ok, "{:#?}", resp);

    let session = Session::new();
    for kind in ["symbol", "type", "calls", "references"] {
        let q = session.execute(Request::Query(utiny_compiler::QueryRequest {
            input: input.clone(),
            kind: kind.to_owned(),
            at: None,
            symbol: None,
        }));
        assert_eq!(q.status, Status::Ok, "query {kind}");
    }
    let expl = session.execute(Request::DiagnosticExplain(
        utiny_compiler::DiagnosticExplainQuery {
            id: "type.assign.exact".to_owned(),
            language_profile: Some("go1/0.2".to_owned()),
        },
    ));
    assert_eq!(expl.status, Status::Ok);

    for (src, expected_code) in [
        (
            "package main\nimport \"fmt\"\nfunc main() {}",
            "E-UNSUPPORTED-FEATURE",
        ),
        (
            "package main\nvar g int = 1\nfunc main() {}",
            "E-UNSUPPORTED-FEATURE",
        ),
        (
            "package main\nfunc main() { var x int = 1; var y int64 = x; _ = y }",
            "E-TYPE-ASSIGN",
        ),
        (
            "package main\nfunc main() { var x bool = true; _ = int(x) }",
            "E-TYPE-CONVERSION",
        ),
        (
            "package main\nfunc main() { var x int8 = 300; _ = x }",
            "E-TYPE-CONST-OVERFLOW",
        ),
        (
            "package main\nfunc main() { var x int = 1 / 0; _ = x }",
            "E-GO1-DIV-ZERO",
        ),
        ("package main\nfunc main() { break }", "E-GO1-LOOP-CONTROL"),
        (
            "package main\nfunc f() int { x := 1; _ = x }\nfunc main() {}",
            "E-GO1-RETURN",
        ),
        (
            "package main\nfunc f(a int) {}\nfunc main() { f(1, 2) }",
            "E-GO1-CALL-ARITY",
        ),
    ] {
        project.write("bad.go", src);
        let inp = project.project("go1/0.2", "utiny-vm64-v2", &["bad.go"]);
        let r = Session::new().execute(Request::Check(inp));
        assert_eq!(r.status, Status::Failed, "expected failure for {src}");
        assert_eq!(r.diagnostics[0].code, expected_code, "src={src}");
    }
}

// TEST-M1-NUMERICS-AND-ARTIFACTV2: direct unit coverage for BigInt/ExactFloat/VmValue/ArtifactV2
#[test]
fn test_m1_numerics_edge_cases_and_artifact_v2_checks() {
    use utiny_compiler::numerics::{
        BigInt, IntOverflowPolicy, NumericComplexOp, NumericFloatOp, NumericIntOp,
        eval_complex128_op, eval_f32_op, eval_f64_op, eval_float_to_int_c11, eval_float_to_int_go,
        eval_int_op,
    };

    let a = BigInt::from_u128(u128::MAX);
    let b = BigInt::from_u64(10);
    let (q, r) = a.div_rem(&b).unwrap();
    assert_eq!(q.mul(&b).add(&r), a);
    assert_eq!(BigInt::from_i64(-16).shr(2), BigInt::from_i64(-4));
    assert!(BigInt::from_i64(-5) < BigInt::from_i64(5));
    assert!(BigInt::from_i64(-10) < BigInt::from_i64(-2));
    assert!(BigInt::from_i64(0).div_rem(&BigInt::zero()).is_none());

    let f1 = ExactFloat::parse_decimal("1e500").unwrap();
    let f2 = ExactFloat::parse_decimal("1e499").unwrap();
    assert_eq!(
        f1.div(&f2).unwrap().to_f64_bits().unwrap(),
        10.0_f64.to_bits()
    );
    assert!(
        ExactFloat::parse_decimal("1e2000")
            .unwrap()
            .to_f64_bits()
            .is_err()
    );
    assert_eq!(
        ExactFloat::parse_decimal("-1e-2000")
            .unwrap()
            .to_f64_bits()
            .unwrap(),
        0x8000_0000_0000_0000
    );
    assert_eq!(
        ExactFloat::parse_decimal("1.5")
            .unwrap()
            .add(&ExactFloat::parse_decimal("2.5").unwrap())
            .to_exact_bigint(),
        Some(BigInt::from_i64(4))
    );

    let big = 1e300_f64.to_bits();
    let (re, im) = eval_complex128_op(NumericComplexOp::Div, (big, big), (big, big));
    assert_eq!(re, 1.0_f64.to_bits());
    assert_eq!(im, 0.0_f64.to_bits());
    let (re2, im2) = eval_complex128_op(NumericComplexOp::Div, (0, big), (0, big));
    assert_eq!(re2, 1.0_f64.to_bits());
    assert_eq!(im2, 0.0_f64.to_bits());
    assert_eq!(eval_f32_op(NumericFloatOp::Div, 0, 0), CANONICAL_F32_QNAN);
    assert_eq!(eval_f64_op(NumericFloatOp::Div, 0, 0), CANONICAL_F64_QNAN);

    for width in [8_u8, 16, 32, 64] {
        assert!(eval_float_to_int_c11(f64::NAN, width, true).is_err());
        assert!(eval_float_to_int_c11(-1.0, width, false).is_err());
        assert_eq!(eval_float_to_int_go(f64::NAN, width, true), 0);
        assert_eq!(eval_float_to_int_go(-1e30, width, false), 0);
        assert_eq!(
            eval_float_to_int_go(1e30, width, false),
            utiny_compiler::numerics::mask_for_bits(width)
        );
    }

    assert_eq!(
        eval_int_op(
            32,
            true,
            NumericIntOp::Div,
            IntOverflowPolicy::GoWrapping,
            i32::MIN as u32 as u64,
            (-1_i32) as u32 as u64,
        )
        .unwrap(),
        i32::MIN as u32 as u64
    );
    assert_eq!(
        eval_int_op(
            32,
            true,
            NumericIntOp::Rem,
            IntOverflowPolicy::GoWrapping,
            i32::MIN as u32 as u64,
            (-1_i32) as u32 as u64,
        )
        .unwrap(),
        0
    );
    assert_eq!(
        eval_int_op(
            32,
            true,
            NumericIntOp::Shr,
            IntOverflowPolicy::GoWrapping,
            (-1_i32) as u32 as u64,
            64,
        )
        .unwrap(),
        0xffff_ffff
    );

    for v in [
        VmValue::Bool { value: true },
        VmValue::Int {
            width: IntWidth::I8,
            signed: true,
            bits: 0xff,
        },
        VmValue::Int {
            width: IntWidth::I8,
            signed: false,
            bits: 200,
        },
        VmValue::Int {
            width: IntWidth::I16,
            signed: true,
            bits: 10,
        },
        VmValue::Int {
            width: IntWidth::I16,
            signed: false,
            bits: 10,
        },
        VmValue::Int {
            width: IntWidth::I32,
            signed: false,
            bits: 10,
        },
        VmValue::Int {
            width: IntWidth::I64,
            signed: true,
            bits: 10,
        },
        VmValue::Int {
            width: IntWidth::I64,
            signed: false,
            bits: 10,
        },
        VmValue::Float32 {
            bits: 1.5_f32.to_bits(),
        },
        VmValue::Float64 {
            bits: 2.5_f64.to_bits(),
        },
        VmValue::Complex64 {
            re_bits: 1.0_f32.to_bits(),
            im_bits: 2.0_f32.to_bits(),
        },
        VmValue::Complex128 {
            re_bits: 1.0_f64.to_bits(),
            im_bits: 2.0_f64.to_bits(),
        },
    ] {
        let _ = (v.display_cli(), v.to_json_value());
    }
}
