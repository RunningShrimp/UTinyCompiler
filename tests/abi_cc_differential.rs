//! TEST-ABI-CC-02: the ABI-required attribute sets of utiny's emitted
//! declarations and call sites must equal the ones clang produces for the
//! equivalent C declarations, on both supported targets.
//!
//! ABI-CC-02 (SPEC-ABI-001 draft.5) compares only the set of ABI-relevant
//! attributes: signext, zeroext, sret, byval and align. clang also emits
//! noundef, noalias, writable, dead_on_unwind and dso_local; those do not
//! change the calling convention and the comparator ignores them.
//!
//! The comparison runs on the extern boundary because that is where
//! utiny.abi.v1 applies: utiny-defined functions use the internal lowering,
//! while imports are declared and called with the C calling convention.
//! Struct field types are erased from sret/byval attributes, so utiny's
//! {i64, i64, i64} and clang's %struct.S24 compare equal.
//!
//! The third test proves the comparator can fail: it removes an extension
//! attribute from one utiny declaration and requires the differential to
//! report that symbol.

use std::collections::BTreeMap;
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

const TRIPLES: [&str; 2] = ["x86_64-unknown-linux-gnu", "aarch64-apple-darwin"];

const EXT_C: &str = concat!(
    "struct S24 { long a; long b; long c; };\n",
    "signed char utiny_ext_i8(signed char a);\n",
    "unsigned char utiny_ext_u8(unsigned char a);\n",
    "short utiny_ext_i16(short a);\n",
    "unsigned short utiny_ext_u16(unsigned short a);\n",
    "_Bool utiny_ext_b(_Bool a);\n",
    "int utiny_ext_i32(int a);\n",
    "struct S24 utiny_ext_s24(struct S24 s);\n",
    "int run(void) {\n",
    "  struct S24 s = {1, 2, 3};\n",
    "  unsigned char u = utiny_ext_u8(2);\n",
    "  s = utiny_ext_s24(s);\n",
    "  return utiny_ext_i32(s.a) + utiny_ext_i8(1) + u + utiny_ext_i16(3)\n",
    "      + utiny_ext_u16(4) + utiny_ext_b(1);\n",
    "}\n",
);

const SYMBOLS: [&str; 7] = [
    "utiny_ext_b",
    "utiny_ext_i16",
    "utiny_ext_i32",
    "utiny_ext_i8",
    "utiny_ext_s24",
    "utiny_ext_u16",
    "utiny_ext_u8",
];

#[derive(Debug, PartialEq, Eq)]
struct Sig {
    ret: Vec<String>,
    params: Vec<Vec<String>>,
}

fn attrs(segment: &str) -> Vec<String> {
    let tokens: Vec<&str> = segment.split_whitespace().collect();
    let mut out: Vec<String> = Vec::new();
    let mut index = 0;
    while index < tokens.len() {
        let token = tokens[index].trim_start_matches('(');
        if token.starts_with("sret") {
            out.push("sret".to_owned());
        } else if token.starts_with("byval") {
            out.push("byval".to_owned());
        } else if token.starts_with("signext") {
            out.push("signext".to_owned());
        } else if token.starts_with("zeroext") {
            out.push("zeroext".to_owned());
        } else if token == "align" {
            if let Some(value) = tokens.get(index + 1) {
                out.push(format!("align {}", value.trim_end_matches(',')));
                index += 1;
            }
        }
        index += 1;
    }
    out.sort();
    out.dedup();
    out
}

fn split_params(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut depth = 0i32;
    let mut current = String::new();
    for ch in text.chars() {
        match ch {
            '(' => {
                depth += 1;
                current.push(ch);
            }
            ')' => {
                depth -= 1;
                current.push(ch);
            }
            ',' if depth == 0 => {
                let piece = current.trim().to_owned();
                if !piece.is_empty() {
                    out.push(piece);
                }
                current.clear();
            }
            _ => current.push(ch),
        }
    }
    let piece = current.trim().to_owned();
    if !piece.is_empty() {
        out.push(piece);
    }
    out
}

fn parse(ll: &str) -> (BTreeMap<String, Sig>, BTreeMap<String, Vec<Sig>>) {
    let mut declares: BTreeMap<String, Sig> = BTreeMap::new();
    let mut calls: BTreeMap<String, Vec<Sig>> = BTreeMap::new();
    for line in ll.lines() {
        let trimmed = line.trim_start();
        let (kind, rest) = if let Some(rest) = trimmed.strip_prefix("define ") {
            ("define", rest)
        } else if let Some(rest) = trimmed.strip_prefix("declare ") {
            ("declare", rest)
        } else if let Some(pos) = trimmed.find(" call ") {
            ("call", &trimmed[pos + " call ".len()..])
        } else if let Some(rest) = trimmed.strip_prefix("call ") {
            ("call", rest)
        } else {
            continue;
        };
        let Some(at) = rest.find('@') else { continue };
        let after_at = &rest[at + 1..];
        let Some(paren) = after_at.find('(') else {
            continue;
        };
        let name = after_at[..paren].to_owned();
        if !SYMBOLS.contains(&name.as_str()) {
            continue;
        }
        let ret = attrs(&rest[..at]);
        let args = &after_at[paren + 1..];
        let params: Vec<Vec<String>> = split_params(args).iter().map(|p| attrs(p)).collect();
        let sig = Sig { ret, params };
        if kind == "call" {
            calls.entry(name).or_default().push(sig);
        } else {
            declares.insert(name, sig);
        }
    }
    (declares, calls)
}

fn differences(triple: &str, clang_text: &str, utiny_text: &str) -> Vec<String> {
    let (clang_declares, clang_calls) = parse(clang_text);
    let (utiny_declares, utiny_calls) = parse(utiny_text);
    let mut diffs: Vec<String> = Vec::new();
    if clang_declares.len() != SYMBOLS.len() {
        diffs.push(format!(
            "clang declares {} of {} imports",
            clang_declares.len(),
            SYMBOLS.len()
        ));
    }
    if utiny_declares.len() != SYMBOLS.len() {
        diffs.push(format!(
            "utiny declares {} of {} imports",
            utiny_declares.len(),
            SYMBOLS.len()
        ));
    }
    for symbol in SYMBOLS {
        match (clang_declares.get(symbol), utiny_declares.get(symbol)) {
            (Some(expected), Some(actual)) if actual == expected => {}
            pair => diffs.push(format!(
                "declare of {symbol} for {triple}: clang/utiny {pair:?}"
            )),
        }
        match (clang_calls.get(symbol), utiny_calls.get(symbol)) {
            (Some(expected), Some(actual)) if actual == expected => {}
            pair => diffs.push(format!(
                "call site of {symbol} for {triple}: clang/utiny {pair:?}"
            )),
        }
    }
    diffs
}

fn emit_utiny(triple: &str) -> String {
    use utiny_core::diagnostic::SourceSpan;
    use utiny_core::numerics::{DATA_MODEL_VERSION, NUMERIC_SEMANTICS_VERSION, TYPE_RULES_VERSION};
    use utiny_core::project::{
        EntrySignaturePolicy, IrVersion, ProfileDescriptor, TARGET_VM64_V2,
        register_profile_descriptor,
    };
    use utiny_ir::v2::module::{ExportFunc, ImportFunc, ModuleIrV2, verify_module_ir_v2};
    use utiny_ir::v2::types::{NominalId, StructFieldDef, TypeId, TypeKind, TypeTable};
    use utiny_ir::v2::{BlockIrV2, FunctionIrV2, InstructionV2, TerminatorV2};

    let profile = format!("minilang/0.1-abi-{}", triple.replace('-', "_"));
    register_profile_descriptor(ProfileDescriptor {
        profile: profile.clone(),
        language_family: "minilang".to_owned(),
        target: TARGET_VM64_V2.to_owned(),
        ir_version: IrVersion::V2,
        supports_workspace_manifest: true,
        allow_inserted_lex_spans: false,
        header_extensions: Vec::new(),
        source_extensions: vec![".mlang".to_owned()],
        entry_policy: EntrySignaturePolicy::I32Return,
        supports_stdlib: false,
        supports_parallel_modules: true,
        supports_multi_error_recovery: true,
    });

    let bool_ty = TypeId(1);
    let i8_ty = TypeId(2);
    let u8_ty = TypeId(3);
    let i16_ty = TypeId(4);
    let u16_ty = TypeId(5);
    let i32_ty = TypeId(6);
    let i64_ty = TypeId(8);

    let mut table = TypeTable::new_v2();
    let s24 = table.push_raw(TypeKind::Struct {
        nominal_id: NominalId {
            profile: profile.clone(),
            file: "m.mlang".to_owned(),
            name: "S24".to_owned(),
            def_digest: "sha256:s24".to_owned(),
        },
        fields: vec![
            StructFieldDef {
                name: "a".to_owned(),
                ty: i64_ty,
                byte_offset: 0,
                bitfield: None,
                embedded: false,
            },
            StructFieldDef {
                name: "b".to_owned(),
                ty: i64_ty,
                byte_offset: 8,
                bitfield: None,
                embedded: false,
            },
            StructFieldDef {
                name: "c".to_owned(),
                ty: i64_ty,
                byte_offset: 16,
                bitfield: None,
                embedded: false,
            },
        ],
        size: 24,
        align: 8,
        has_flex_array: false,
        flex_member: None,
    });

    let span = SourceSpan {
        file: "m.mlang".to_owned(),
        start: 0,
        end: 1,
    };
    let signatures: [(TypeId, TypeId); 7] = [
        (i8_ty, i8_ty),
        (u8_ty, u8_ty),
        (i16_ty, i16_ty),
        (u16_ty, u16_ty),
        (bool_ty, bool_ty),
        (i32_ty, i32_ty),
        (s24, s24),
    ];
    let names = [
        "utiny_ext_i8",
        "utiny_ext_u8",
        "utiny_ext_i16",
        "utiny_ext_u16",
        "utiny_ext_b",
        "utiny_ext_i32",
        "utiny_ext_s24",
    ];
    let mut imports: Vec<ImportFunc> = Vec::new();
    for (index, name) in names.iter().enumerate() {
        let (param, result) = signatures[index];
        imports.push(ImportFunc {
            symbol: (*name).to_owned(),
            params: vec![param],
            results: vec![result],
            source: span.clone(),
        });
    }

    let mut body: Vec<InstructionV2> = Vec::new();
    for (import_idx, import) in imports.iter().enumerate() {
        if import.symbol == "utiny_ext_s24" {
            for bits in [1u64, 2, 3] {
                body.push(InstructionV2::ConstInt { ty: i64_ty, bits });
            }
            body.push(InstructionV2::MakeStruct { ty: s24 });
        } else if import.params[0] == bool_ty {
            body.push(InstructionV2::ConstBool(true));
        } else {
            body.push(InstructionV2::ConstInt {
                ty: import.params[0],
                bits: 1,
            });
        }
        body.push(InstructionV2::CallExtern { import_idx });
        body.push(InstructionV2::Drop);
    }
    body.push(InstructionV2::ConstInt {
        ty: i32_ty,
        bits: 0,
    });

    let mut module = ModuleIrV2 {
        module_id: "main".to_owned(),
        language_profile: profile.clone(),
        target: TARGET_VM64_V2.to_owned(),
        snapshot_id: "sha256:abi-cc".to_owned(),
        data_model_version: DATA_MODEL_VERSION.to_owned(),
        type_rules_version: TYPE_RULES_VERSION.to_owned(),
        numeric_semantics_version: NUMERIC_SEMANTICS_VERSION.to_owned(),
        interface_digest: String::new(),
        local_type_table: table,
        exports: vec![ExportFunc {
            symbol: "run".to_owned(),
            local_fn_idx: 0,
            params: vec![],
            results: vec![i32_ty],
            is_public: true,
            is_hidden: false,
            source: None,
        }],
        imports,
        functions: vec![FunctionIrV2 {
            name: "run".to_owned(),
            params: vec![],
            results: vec![i32_ty],
            entry: 0,
            blocks: vec![BlockIrV2 {
                instructions: body,
                terminator: TerminatorV2::Return { count: 1 },
            }],
        }],
        init_functions: vec![],
        itables: vec![],
        data_exports: Vec::new(),
        asm_units: Vec::new(),
    };
    module.interface_digest = module.compute_interface_digest();
    let verified = verify_module_ir_v2(module).expect("module must verify");
    let opts = utiny_backend::spi::CodegenOptions {
        target_triple: Some(triple.to_owned()),
        ..utiny_backend::spi::CodegenOptions::default()
    };
    utiny_backend::codegen::emit_module(&verified, &opts).expect("module emission must succeed")
}

struct Scratch(PathBuf);

impl Scratch {
    fn new(tag: &str) -> Self {
        static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let seq = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir =
            std::env::temp_dir().join(format!("utiny-abi-cc-{}-{}-{seq}", tag, std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("scratch dir");
        Scratch(dir)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn clang_available() -> bool {
    Command::new("clang")
        .arg("--version")
        .output()
        .is_ok_and(|out| out.status.success())
}

fn clang_ir(triple: &str) -> Option<String> {
    if !clang_available() {
        println!("clang is not available; skipping the ABI-CC-02 differential");
        return None;
    }
    let scratch = Scratch::new(&triple.replace('-', "_"));
    fs::write(scratch.0.join("ext.c"), EXT_C).expect("write fixture");
    let clang = Command::new("clang")
        .args([
            "-target",
            triple,
            "-S",
            "-emit-llvm",
            "-O0",
            "-x",
            "c",
            "ext.c",
            "-o",
            "clang.ll",
        ])
        .current_dir(&scratch.0)
        .output()
        .expect("clang must run");
    assert!(
        clang.status.success(),
        "clang rejected the reference fixture for {triple}: {}",
        String::from_utf8_lossy(&clang.stderr)
    );
    Some(fs::read_to_string(scratch.0.join("clang.ll")).expect("read clang ir"))
}

fn compare_triple(triple: &str) {
    if !sysroot_available(triple) {
        eprintln!("skip {triple}: no multiarch sysroot in this environment");
        return;
    }
    let Some(clang_text) = clang_ir(triple) else {
        return;
    };
    let utiny_text = emit_utiny(triple);
    let diffs = differences(triple, &clang_text, &utiny_text);
    assert!(
        diffs.is_empty(),
        "ABI-CC-02 differential for {triple} failed:\n{}\nutiny:\n{utiny_text}\nclang:\n{clang_text}",
        diffs.join("\n")
    );
}

#[test]
fn test_abi_cc_02_x86_64_attribute_sets_match_clang() {
    compare_triple(TRIPLES[0]);
}

#[test]
fn test_abi_cc_02_aarch64_attribute_sets_match_clang() {
    compare_triple(TRIPLES[1]);
}

#[test]
fn test_abi_cc_02_comparator_reports_a_removed_extension() {
    let Some(clang_text) = clang_ir(TRIPLES[0]) else {
        return;
    };
    let utiny_text = emit_utiny(TRIPLES[0]);
    assert!(
        differences(TRIPLES[0], &clang_text, &utiny_text).is_empty(),
        "the baseline fixture must compare equal before the mutation"
    );
    let mutated: String = utiny_text
        .lines()
        .map(|line| {
            if line.starts_with("declare ") && line.contains("@utiny_ext_i8") {
                line.replace("signext", "")
            } else {
                line.to_owned()
            }
        })
        .collect::<Vec<_>>()
        .join("\n");
    let diffs = differences(TRIPLES[0], &clang_text, &mutated);
    assert!(
        diffs.iter().any(|d| d.contains("utiny_ext_i8")),
        "the comparator must report the mutated declaration, got: {diffs:?}"
    );
}
