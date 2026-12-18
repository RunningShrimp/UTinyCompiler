//! W5-U 缓存键编译器身份黑盒测试（默认缓存目录、默认增量行为）。
//!
//! TEST-C-CACHE-ID-01 — 不同编译器构建不得互相命中缓存条目（build）。
//! TEST-C-CACHE-ID-02 — 同一二进制重复构建仍然命中（增量行为不变）。
//! TEST-C-CACHE-ID-03 — check 的诊断缓存同样按编译器身份区分。
//! TEST-C-CACHE-ID-04 — 原生模块化管线的键控对象缓存（`v4/obj/mod_*.o`，
//!   `cached_module_object`）同样按编译器身份区分：抓住“提升器/后端变了但
//!   模块 IR 字节不变仍命中旧 `.o`”的场景（W5-S2）。带 `main` 的单 TU
//!   `--emit obj` 走的是 `stage_object` 内容寻址（相同字节即相同产物，本就
//!   不会跨构建误用），键控缓存只能经模块化管线触达，故本用例在库级调用
//!   `build_native_modular`，并以“测试二进制 +1 字节”的副本经子进程提供第
//!   二个编译器身份。
//! TEST-C-CACHE-ID-05 — 编译器身份的规则是“可执行文件的字节长度 + 修改时间”，不是内容摘要。
//! TEST-C-CACHE-ID-06 — 取身份不读取文件内容（对 64 MiB 文件的时限）。
//!
//! 观测方式：复制可执行文件并在末尾追加 1 字节，得到“内容不同但行为等价”
//! 的第二个编译器；比较两次构建后缓存目录的条目集合（相对路径+字节）。行为
//! 等价 ⇒ 产物字节必然一致，因此“未命中”的唯一可观测差异是缓存条目集合出
//! 现新条目；错误实现（键不含编译器身份）不会产生新条目，断言失败。

use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::Command;

use utiny_backend::pipeline::{NativeBuildOptions, build_native_modular};
use utiny_core::diagnostic::SourceSpan;
use utiny_core::numerics::{DATA_MODEL_VERSION, NUMERIC_SEMANTICS_VERSION, TYPE_RULES_VERSION};
use utiny_core::project::{
    EntrySignaturePolicy, IrVersion, ProfileDescriptor, TARGET_VM64_V2, register_profile_descriptor,
};
use utiny_ir::v2::module::{ExportFunc, ImportFunc, ModuleIrV2, verify_module_ir_v2};
use utiny_ir::v2::types::{TypeId, TypeTable};
use utiny_ir::v2::{BlockIrV2, FunctionIrV2, InstructionV2, TerminatorV2, VerifiedModuleIrV2};

const MANIFEST: &str = r#"{"language_profile":"c11-native/0.5","target":"utiny-vm64-v2","files":["snip/cc1.c"],"include_dirs":[],"defines":{},"forced_includes":[],"stdlib":false}"#;
const SOURCE: &str = "int main(void) { const char s[] = \"ab\" \"cde\"; return sizeof(s); }\n";

/// TEST-C-CACHE-ID-04 子模式：由“+1 字节的测试二进制副本”执行同一模块化
/// 原生构建，向该缓存目录写入第二个编译器身份的模块对象。
const CHILD_CACHE_ENV: &str = "W5U_MODULAR_CACHE_DIR";

struct Project(PathBuf);

impl Project {
    fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "utiny-w5u-{}-{}-{}",
            std::process::id(),
            tag,
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("system clock is after epoch")
                .as_nanos()
        ));
        fs::create_dir_all(dir.join("snip")).expect("create project dir");
        fs::write(dir.join("m.json"), MANIFEST).expect("write manifest");
        fs::write(dir.join("snip/cc1.c"), SOURCE).expect("write source");
        Self(dir)
    }
}

impl Drop for Project {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn utiny_bin() -> PathBuf {
    if let Some(path) = option_env!("CARGO_BIN_EXE_utiny") {
        return PathBuf::from(path);
    }
    // 工作区根测试：回退到 cargo 目标目录中的 utiny 二进制（测试前由脚本构建）。
    let dir = std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("target"));
    dir.join("debug").join("utiny")
}

/// 复制可执行文件并追加 1 字节：内容不同（编译器身份不同）、仍是可运行 ELF。
fn variant_compiler(exe: &Path, dest: &Path) {
    let mut bytes = fs::read(exe).expect("read utiny binary");
    bytes.push(b'\n');
    let mut file = fs::File::create(dest).expect("create variant binary");
    file.write_all(&bytes).expect("write variant binary");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perm = fs::metadata(exe).expect("stat utiny binary").permissions();
        perm.set_mode(0o755);
        fs::set_permissions(dest, perm).expect("set variant permissions");
    }
}

fn run(project: &Path, exe: &Path, args: &[&str]) -> String {
    let output = Command::new(exe)
        .args(args)
        .current_dir(project)
        .output()
        .unwrap_or_else(|error| panic!("spawn utiny {:?} failed: {error}", args));
    assert!(
        output.status.success(),
        "utiny {:?} failed rc={:?}: {}",
        args,
        output.status.code(),
        String::from_utf8_lossy(&output.stderr),
    );
    String::from_utf8_lossy(&output.stdout).to_string()
}

/// 缓存目录的确定性快照：排序后的 (相对路径, 文件字节) 列表。
fn cache_state_at(root: &Path) -> Vec<(String, Vec<u8>)> {
    fn walk(dir: &Path, rel: &str, state: &mut Vec<(String, Vec<u8>)>) {
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            let child_rel = format!("{rel}/{name}");
            let path = entry.path();
            if path.is_dir() {
                walk(&path, &child_rel, state);
            } else if let Ok(bytes) = fs::read(&path) {
                state.push((child_rel, bytes));
            }
        }
    }
    let mut state = Vec::new();
    walk(root, &format!("{}", root.display()), &mut state);
    state.sort();
    state
}

fn cache_state(project: &Path) -> Vec<(String, Vec<u8>)> {
    cache_state_at(&project.join(".utiny"))
}

fn build(project: &Path, exe: &Path, out: &str) {
    run(
        project,
        exe,
        &["build", "--manifest", "m.json", "--out", out],
    );
}

fn language_result(stdout: &str) -> &str {
    stdout
        .lines()
        .find_map(|line| line.strip_prefix("language_result: "))
        .map(str::trim)
        .expect("language_result line present in utiny run stdout")
}

// ---- TEST-C-CACHE-ID-04 的模块化构建夹具（复用 tests/native_m3e_modular_obj_cache.rs 的形状）----

fn ensure_modular_profile() {
    register_profile_descriptor(ProfileDescriptor {
        profile: "minilang/0.1".to_owned(),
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
}

fn span() -> SourceSpan {
    SourceSpan {
        file: "m.mlang".to_owned(),
        start: 0,
        end: 1,
    }
}

fn i32_ty() -> TypeId {
    TypeId(6)
}

/// helper module: `pub fn add(a: i32, b: i32) -> i32 { a + b }`。
fn helper_module() -> VerifiedModuleIrV2 {
    ensure_modular_profile();
    let table = TypeTable::new_v2();
    let i32 = i32_ty();
    let add_fn = FunctionIrV2 {
        name: "add".to_owned(),
        params: vec![i32, i32],
        results: vec![i32],
        entry: 0,
        blocks: vec![BlockIrV2 {
            instructions: vec![
                InstructionV2::LoadLocal(0),
                InstructionV2::LoadLocal(1),
                InstructionV2::IntOpAt {
                    ty: i32,
                    op: utiny_ir::v2::inst::IntOp::Add,
                    overflow: utiny_ir::v2::inst::OverflowMode::Wrapping,
                    source: span(),
                },
            ],
            terminator: TerminatorV2::Return { count: 1 },
        }],
    };
    let mut m = ModuleIrV2 {
        module_id: "helper".to_owned(),
        language_profile: "minilang/0.1".to_owned(),
        target: TARGET_VM64_V2.to_owned(),
        snapshot_id: "sha256:helper".to_owned(),
        data_model_version: DATA_MODEL_VERSION.to_owned(),
        type_rules_version: TYPE_RULES_VERSION.to_owned(),
        numeric_semantics_version: NUMERIC_SEMANTICS_VERSION.to_owned(),
        interface_digest: String::new(),
        local_type_table: table,
        exports: vec![ExportFunc {
            symbol: "add".to_owned(),
            local_fn_idx: 0,
            params: vec![i32, i32],
            results: vec![i32],
            is_public: true,
            is_hidden: false,
            source: None,
        }],
        imports: vec![],
        functions: vec![add_fn],
        init_functions: vec![],
        itables: vec![],
        data_exports: Vec::new(),
        asm_units: Vec::new(),
    };
    m.interface_digest = m.compute_interface_digest();
    verify_module_ir_v2(m).expect("valid helper module")
}

/// main module: `pub fn main() -> i32 { add(40, 2) }` importing `add`。
fn main_module() -> VerifiedModuleIrV2 {
    let table = TypeTable::new_v2();
    let i32 = i32_ty();
    let main_fn = FunctionIrV2 {
        name: "main".to_owned(),
        params: vec![],
        results: vec![i32],
        entry: 0,
        blocks: vec![BlockIrV2 {
            instructions: vec![
                InstructionV2::ConstInt { ty: i32, bits: 40 },
                InstructionV2::ConstInt { ty: i32, bits: 2 },
                InstructionV2::CallExtern { import_idx: 0 },
            ],
            terminator: TerminatorV2::Return { count: 1 },
        }],
    };
    let mut m = ModuleIrV2 {
        module_id: "main".to_owned(),
        language_profile: "minilang/0.1".to_owned(),
        target: TARGET_VM64_V2.to_owned(),
        snapshot_id: "sha256:main".to_owned(),
        data_model_version: DATA_MODEL_VERSION.to_owned(),
        type_rules_version: TYPE_RULES_VERSION.to_owned(),
        numeric_semantics_version: NUMERIC_SEMANTICS_VERSION.to_owned(),
        interface_digest: String::new(),
        local_type_table: table,
        exports: vec![ExportFunc {
            symbol: "main".to_owned(),
            local_fn_idx: 0,
            params: vec![],
            results: vec![i32],
            is_public: true,
            is_hidden: false,
            source: None,
        }],
        imports: vec![ImportFunc {
            symbol: "add".to_owned(),
            params: vec![i32, i32],
            results: vec![i32],
            source: span(),
        }],
        functions: vec![main_fn],
        init_functions: vec![],
        itables: vec![],
        data_exports: Vec::new(),
        asm_units: Vec::new(),
    };
    m.interface_digest = m.compute_interface_digest();
    verify_module_ir_v2(m).expect("valid main module")
}

/// 以当前进程的编译器身份执行一次模块化原生构建（写 `mod_*.o` 到 cache_dir）。
fn modular_build_to(cache_dir: &Path) {
    ensure_modular_profile();
    let modules = vec![helper_module(), main_module()];
    let out = cache_dir.parent().unwrap().join("app.bin");
    let opts = NativeBuildOptions {
        cache_dir: cache_dir.to_path_buf(),
        ..NativeBuildOptions::default()
    };
    build_native_modular(&modules, "main", &out, &opts).expect("modular native build");
}

#[test]
fn test_cache_id_01_different_compiler_build_never_hits_prior_cache() {
    let exe = utiny_bin();
    let project = Project::new("01");
    build(&project.0, &exe, "a.utir");
    let first = cache_state(&project.0);
    assert!(
        !first.is_empty(),
        "default build must persist cache entries under .utiny"
    );
    let variant = project.0.join("utiny-variant");
    variant_compiler(&exe, &variant);
    build(&project.0, &variant, "b.utir");
    let second = cache_state(&project.0);
    assert_ne!(
        first, second,
        "a different compiler build must not hit entries produced by another build"
    );
    // 追加字节不改变行为：第二个编译器全量重算的产物与原编译器字节一致。
    assert_eq!(
        fs::read(project.0.join("a.utir")).expect("read a.utir"),
        fs::read(project.0.join("b.utir")).expect("read b.utir"),
    );
    // 两个编译器是同一代码的字节变体：产物可运行且运行结果一致。
    // （不硬编码具体常量——它取决于当前编译器对该语言构造的求解结果。）
    let stdout_a = run(&project.0, &exe, &["run", "--artifact", "a.utir"]);
    let stdout_b = run(&project.0, &exe, &["run", "--artifact", "b.utir"]);
    assert_eq!(language_result(&stdout_a), language_result(&stdout_b));
}

#[test]
fn test_cache_id_02_same_binary_rebuild_still_hits() {
    let exe = utiny_bin();
    let project = Project::new("02");
    build(&project.0, &exe, "a.utir");
    let first = cache_state(&project.0);
    assert!(!first.is_empty(), "cold build must persist cache entries");
    build(&project.0, &exe, "b.utir");
    let second = cache_state(&project.0);
    assert_eq!(
        first, second,
        "same binary rebuild must keep the same cache entries"
    );
    assert_eq!(
        fs::read(project.0.join("a.utir")).expect("read a.utir"),
        fs::read(project.0.join("b.utir")).expect("read b.utir"),
    );
}

#[test]
fn test_cache_id_03_check_diagnostics_cache_keyed_by_compiler_identity() {
    let exe = utiny_bin();
    let project = Project::new("03");
    run(&project.0, &exe, &["check", "--manifest", "m.json"]);
    let first = cache_state(&project.0);
    assert!(!first.is_empty(), "check must persist cache entries");
    let variant = project.0.join("utiny-variant");
    variant_compiler(&exe, &variant);
    run(&project.0, &variant, &["check", "--manifest", "m.json"]);
    let second = cache_state(&project.0);
    assert_ne!(
        first, second,
        "check cache entries must not be shared across compiler builds"
    );
}

#[test]
fn test_cache_id_04_native_object_cache_keyed_by_compiler_identity() {
    // 子模式：以 +1 字节的测试二进制副本身份执行同一模块化构建。
    if let Ok(dir) = std::env::var(CHILD_CACHE_ENV) {
        modular_build_to(Path::new(&dir));
        return;
    }
    // 原生通道需要本机 cc/ld（与既有 native 测试同一环境约束）。
    let cc_ok = Command::new("cc")
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success());
    assert!(cc_ok, "TEST-C-CACHE-ID-04 requires a native toolchain (cc)");
    let cache = std::env::temp_dir().join(format!(
        "utiny-w5u-04-cache-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("system clock is after epoch")
            .as_nanos()
    ));
    fs::create_dir_all(&cache).expect("create cache dir");
    modular_build_to(&cache);
    let obj_dir = cache.join("v4").join("obj");
    // 只比较键控的 `mod_*.o`：链接暂存的 `link_*.o` 按输出字节内容寻址
    // （相同字节即相同产物），不在对象缓存键的缺陷面内。
    let mod_objs = |state: &[(String, Vec<u8>)]| -> Vec<(String, Vec<u8>)> {
        state
            .iter()
            .filter(|(name, _)| {
                Path::new(name)
                    .file_name()
                    .is_some_and(|n| n.to_string_lossy().starts_with("mod_"))
            })
            .cloned()
            .collect()
    };
    let first = mod_objs(&cache_state_at(&obj_dir));
    assert!(
        !first.is_empty(),
        "the keyed per-module cache entries must be present"
    );
    // 以 +1 字节的测试二进制副本为第二编译器身份，重复同一构建（相同模块 IR）。
    let self_exe = std::env::current_exe().expect("test harness path");
    let variant = cache.join("harness-variant");
    variant_compiler(&self_exe, &variant);
    let child = Command::new(&variant)
        .env(CHILD_CACHE_ENV, &cache)
        .output()
        .expect("spawn variant harness");
    assert!(
        child.status.success(),
        "variant harness failed: {}",
        String::from_utf8_lossy(&child.stderr),
    );
    let second = mod_objs(&cache_state_at(&obj_dir));
    assert_ne!(
        first, second,
        "the same module IR built by a different compiler build must not reuse \
         the cached per-module objects"
    );
    let _ = fs::remove_dir_all(&cache);
}

/// TEST-C-CACHE-ID-05 — 编译器身份的规则是“可执行文件的字节长度 + 修改时间”，不是文件内容摘要。
///
/// 对测试程序自身的副本验证（`executable_identity` 接受路径，不必改动正在运行的程序）：
/// (a) 同一文件两次取身份相同；(b) 内容相同、修改时间更晚的副本得到不同身份，对应“重建或替换后的
/// 可执行文件必然有新的身份”——整文件摘要实现在这里失败；(c) 长度不同的副本得到不同身份。
#[test]
fn test_cache_id_05_identity_follows_length_and_mtime_not_content() {
    let exe = std::env::current_exe().expect("test harness path");
    let dir = std::env::temp_dir().join(format!("utiny-w5u2-05-{}", std::process::id()));
    fs::create_dir_all(&dir).expect("create temp dir");
    let first = dir.join("exe-a");
    fs::copy(&exe, &first).expect("copy the harness");
    let later = dir.join("exe-b");
    fs::copy(&exe, &later).expect("copy the harness again");
    fs::OpenOptions::new()
        .write(true)
        .open(&later)
        .expect("open the copy for writing")
        .set_modified(
            std::time::SystemTime::now()
                .checked_add(std::time::Duration::from_secs(2))
                .expect("system clock far from the end of time"),
        )
        .expect("set a later modification time");
    let longer = dir.join("exe-c");
    let mut bytes = fs::read(&exe).expect("read the harness");
    bytes.push(b'\n');
    fs::write(&longer, bytes).expect("write a longer copy");

    let a = utiny_core::source::executable_identity(&first).expect("identity of the first copy");
    assert_eq!(
        a,
        utiny_core::source::executable_identity(&first).expect("identity again"),
        "the identity of an unchanged file is stable"
    );
    assert_ne!(
        a,
        utiny_core::source::executable_identity(&later).expect("identity of the later copy"),
        "same content with a later modification time is a new compiler build"
    );
    assert_ne!(
        a,
        utiny_core::source::executable_identity(&longer).expect("identity of the longer copy"),
        "a different length is a new compiler build"
    );
    let _ = fs::remove_dir_all(&dir);
}

/// TEST-C-CACHE-ID-06 — 取身份不读取文件内容：对 64 MiB 的文件也必须在 250 毫秒内返回。
///
/// 整文件摘要实现在 debug 构建里约 0.9 秒（52 MB 的 utiny 实测 750 毫秒，2026-12-19），在这里
/// 失败；一次 stat 在微秒量级，余量三个数量级以上。文件是稀疏文件，不占磁盘。时限只在 debug
/// 测试 profile 下有约束力（发布构建里整文件摘要约 30 毫秒，同样在时限内）。
#[test]
fn test_cache_id_06_identity_does_not_read_the_file() {
    let dir = std::env::temp_dir().join(format!("utiny-w5u2-06-{}", std::process::id()));
    fs::create_dir_all(&dir).expect("create temp dir");
    let big = dir.join("big");
    fs::File::create(&big)
        .expect("create the big file")
        .set_len(64 << 20)
        .expect("size the big file");
    let started = std::time::Instant::now();
    let identity = utiny_core::source::executable_identity(&big).expect("identity of the big file");
    let elapsed = started.elapsed();
    let _ = fs::remove_dir_all(&dir);
    assert!(
        elapsed < std::time::Duration::from_millis(250),
        "the identity must not read the file: took {elapsed:?} ({identity})"
    );
}
