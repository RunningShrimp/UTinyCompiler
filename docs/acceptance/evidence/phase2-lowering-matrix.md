# Phase 2 P0.3 · 逐 profile LIR lowering 缺口矩阵

- 任务：task-2（ADR-018 P0.3）。
- 仓库与基线：/Users/rs/Desktop/project/UTinyCompiler，main。全部实跑与代码行号测量于 b9b9546（本矩阵基线）；写报告期间 main 推进到 936bb78（ADR-018 DAG 与 P0.2/P0.4/P0.6/P0.8 的文档/CLI 变更，未触及 utiny-lir 或 c11 emitter 的 lowering 源码）。之后工作树出现并行任务的未提交改动（crates/utiny-backend/src/driver.rs 与新增 crates/utiny-backend/src/driver/），不在本矩阵证据范围内。
- 复核提示：所有 lower/emit 结论对应的源码状态是 b9b9546；若 P2.1a 等改动触及 crates/utiny-lir 或 crates/utiny-backend/src/c11，需重跑第 2、10 节命令后再引用。
- 日期：2026-12-07（Asia/Shanghai）。
- 写入范围：仅本文件 docs/acceptance/evidence/phase2-lowering-matrix.md；未改源码、测试、Cargo 或其他文档，未 commit/push。
- 证据性质：全部结论来自本机实际运行（3 个测试 target、临时探针 23 个 case、CLI build 探针）；代码行号只用于解释“为什么”。无法实跑或未覆盖的格子显式写 UNKNOWN / NOT_RUN，不猜测。

## 0. 结论速览

12 个 profile 分成四组：

| 组 | profile | 状态 |
| --- | --- | --- |
| V1 边界 | c0-safe/0.1、go0/0.1 | 前端产出 utiny.ir.v1，不进入 lower_to_lir；--target native 在 CLI 入口即被拒绝（E-NATIVE-TARGET-MISMATCH） |
| 代表程序已打通 | c11/0.2、c11/0.3、c23/0.4、minilang/0.1 | build → lower_to_lir → c11-emit 全通（探针实测，字节数见矩阵） |
| 同一缺口：Slice 家族 | go1/0.2、go1/0.3、go1.27/0.4、cpp20/0.1 | 代表程序（Go 切片 / std::vector）首个错误均为 E-LIR-UNSUPPORTED-INST: instruction SliceMakeAt is not yet lowerable to LIR；这些 profile 的标量程序可以打通 |
| 前端注入物阻塞 | py3/0.1、rust2024/0.1 | py3 首个错误 DynConst（IR 含 421 函数/68 类型）；rust 首个错误 type String（最小程序 IR 也含 9 个 __rust_prelude__ 函数） |

最关键的 3 个阻塞点（详见第 7 节）：

1. Rust 的最小程序也过不了 lowering，根因不是用户代码，而是无条件注入的 prelude。fn main(){let a=1;let b=2;let c=a+b;} 的 IR 有 10 个函数、38 个类型，用户 main 只含标量指令，但 9 个 __rust_prelude__ 函数带 String 参数，lower_function_to_lir 在参数类型映射阶段先报 E-LIR-UNSUPPORTED-TYPE: type String。先做 prelude 按需注入或按可达性 lowering，比直接补 String lowering 便宜得多。
2. Slice 家族一次能解锁 4 个 profile。Go 的 SliceMakeAt/SliceSetAt 和 std::vector 的 SliceMakeAt 都已在 IR v2 中，缺的是 LirType 的 Slice 表示与 crates/utiny-lir/src/lower/ 的分派；C++/Go 前端本身不需要改源码。
3. py3 没有“标量入口”可退。最小 x = 1 + 2; print(x) 也会注入整套运行时，IR 是 421 个函数、68 个类型，首个不支持指令为 DynConst；这不是补一两条指令能解决的，必须同时裁剪 runtime 注入面 + 补 DynValue 家族。

## 1. 判定口径

- IR 版本：lower_to_lir 的签名只接受 &VerifiedIrV2（crates/utiny-driver/src/lower_to_lir.rs:8）。V1 程序在编译阶段走 CompiledProgram::V1（crates/utiny-driver/src/compile.rs:33-51），没有 LIR lowering 路径。因此 C0/Go0 的“lower_to_lir 结果”记 NOT_APPLICABLE，而不是失败。
- frontend build 结果：指 Session::build(&ProjectInput) 成功，并记录产物 artifact_format（utiny.ir.v1 / utiny.ir.v2）与 IR 函数数（成功 lowering 时）或 IR dump 函数数。
- lower_to_lir 结果：指 utiny_compiler::driver::lower_to_lir(&VerifiedIrV2)。成功时函数数由返回值给出；失败时记录 DiagnosticReport.diagnostics[0].code: message。探针只打印首个诊断。
- c11-emit 可用性：探针在 lower 成功后直接调用 utiny_backend::c11::emit_lir_module_to_c11(&fns, &CodegenOptions::default())，不经过 passes::optimize；这只证明 emitter 接受该 LIR。端到端 CLI 路径（lower → optimize → verify → emit）只对 c11/0.3 标量夹具实跑，矩阵中单独标注。
- NOT_RUN 与 UNKNOWN：lower 已失败导致不可能进入 emit 的格写 NOT_RUN（并给出原因）；没有实际运行、也没有代码证据的格写 UNKNOWN。两者都不等同于“通过”。
- 非 native build 不触发 lowering：utiny build --manifest ... --out x.utir 退出 0，只打印 target/snapshot_id/artifact_digest 并写 .utir，不进入 lower_to_lir；因此“非 native build 成功”不能当作 lowering 证据（CLI 实测见第 6 节）。

## 2. 实跑命令与结果

### 2.1 既有验收测试（3 个 target，全绿）

命令：

    cargo test --locked --test lir_p2_2_hir_lower --test lir_p2_2b_c_core --test frontend_spi_contract

实际输出摘要：

    Running tests/frontend_spi_contract.rs
    running 4 tests
    test result: ok. 4 passed; 0 failed; 0 ignored
    Running tests/lir_p2_2_hir_lower.rs
    running 3 tests
    test result: ok. 3 passed; 0 failed; 0 ignored
    Running tests/lir_p2_2b_c_core.rs
    running 12 tests
    test result: ok. 12 passed; 0 failed; 0 ignored

其中 tests/lir_p2_2b_c_core.rs:264-292 的 test_lir_p2_2b_08_driver_facade_lowers_and_reports_unsupported 是现有测试里唯一直接断言“Go 切片进入 lower_to_lir 后返回 E-LIR-*”的用例：C 标量程序 lower 成功，Go 切片程序 lower 返回 code 以 E-LIR- 开头的报告。它只断言前缀，不锁定具体 code；本文探针把它锁定为 E-LIR-UNSUPPORTED-INST: instruction SliceMakeAt ...。

### 2.2 临时探针（23 个 case，逐 profile 实跑）

探针位置：/tmp/utiny-lowering-probe（Cargo 项目，path 依赖本仓 utiny-compiler / utiny-lir / utiny-backend；未入仓）。运行命令：

    cd /tmp/utiny-lowering-probe
    CARGO_TARGET_DIR=/Users/rs/Desktop/project/UTinyCompiler/target cargo run -q --offline

探针为每个 case 在临时目录写 project.json + 源文件，依次执行：ProjectInput::from_manifest_file → Session::build → 若 CompiledProgram::V2 则 driver::lower_to_lir → 若成功则 c11::emit_lir_module_to_c11，每行输出 CASE|profile|label|BUILD|...|IR|...|FUNCS|...|LOWER|...|C11|...。PROBE_DUMP=<label 子串> 会额外打印 IR 的函数、参数/结果类型、指令直方图；后文的类型/指令清单都来自这些 dump。

覆盖：12 个 profile 全部至少 1 个代表程序；对失败的 profile 追加 1 个标量/最小回退程序，用来区分“整个 profile 不可用”与“只有某类构造不可用”。共 23 个 case。

### 2.3 CLI 探针

二进制：/Users/rs/Desktop/project/UTinyCompiler/target/debug/utiny（55370232 字节）。夹具目录 /tmp/utiny-cli-probe。命令与真实结果见第 6 节。

### 2.4 交叉核对（非本任务产物）

并行任务的 tests/phase2_exit_matrix.rs（当前未跟踪）默认套件实跑：13 tests，9 passed / 4 ignored；被 ignored 的 4 个 target 及 reason 与本文一致：c0-safe/0.1、go0/0.1（IR v1）、py3/0.1（DynConst）、rust2024/0.1（String）。该文件不属本任务交付物，只作为独立交叉核对，不替代本文证据。

## 3. 12 profile 总矩阵

列说明：IR 为产物 IR 版本；build 为 frontend build；lower 为 lower_to_lir；首个诊断只写实际观察到的首个错误；缺失 LirType/LirInst 只列代表程序实际触发或 dump 中实际出现的项；c11-emit 的“探针”指直接调用 emitter，“CLI”指端到端 native build。

| # | profile | 代表程序 | IR | build | lower | 首个诊断 | 缺失 LirType / LirInst | c11-emit | 最小修复节点 |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| 1 | c0-safe/0.1 | int main(void){return 6;} | V1 | OK（utiny.ir.v1） | N/A（V1 不进） | — | — | N/A；CLI native → E-NATIVE-TARGET-MISMATCH（exit 2） | —（V1 边界） |
| 2 | go0/0.1 | package main; func main(){} | V1 | OK（utiny.ir.v1） | N/A（V1 不进） | — | — | N/A（同上） | —（V1 边界） |
| 3 | c11/0.2 | 循环函数 + 结构体字段 + 数组下标 + 直接调用（2 函数） | V2 | OK | OK（2 函数） | — | 代表程序无 | OK（探针，19548 B） | — |
| 4 | go1/0.2 | s := []int{1,2,3}; _ = s | V2 | OK | ERR | E-LIR-UNSUPPORTED-INST: instruction SliceMakeAt is not yet lowerable to LIR | TypeKind::Slice；SliceMakeAt、SliceSetAt（同族 SliceAppendAt 未在本程序触发） | 标量回退 OK（探针，2430 B）；切片 NOT_RUN（lower 失败） | P2.1 → P2.3（P2.2 只加测试） |
| 5 | c11/0.3 | 同 c11/0.2 | V2 | OK | OK（2 函数） | — | 代表程序无 | OK（探针 19553 B；CLI 标量夹具 5116 B） | — |
| 6 | go1/0.3 | 同 go1/0.2 | V2 | OK | ERR | 同上 SliceMakeAt | 同上 | 标量回退 OK（2430 B）；切片 NOT_RUN | P2.1 → P2.3 |
| 7 | c23/0.4 | 同 c11/0.2 | V2 | OK | OK（2 函数） | — | 代表程序无 | OK（探针，19553 B） | — |
| 8 | go1.27/0.4 | 同 go1 切片（显式 manifest） | V2 | OK | ERR | 同上 SliceMakeAt | 同上 | 标量 OK（2430 B）；空 main OK（628 B）；切片 NOT_RUN | P2.1 → P2.3 |
| 9 | minilang/0.1 | add(a,b) + main 调用（2 函数） | V2 | OK | OK（2 函数） | — | 代表程序无 | OK（探针，3042 B） | — |
| 10 | py3/0.1 | x = 1 + 2; print(x) | V2 | OK（IR dump：421 函数 / 68 类型） | ERR | E-LIR-UNSUPPORTED-INST: instruction DynConst is not yet lowerable to LIR | DynValue、String、Slice<u8>；DynConst 及 Dyn 家族 | NOT_RUN（lower 失败） | P2.2（裁 runtime 注入）+ P2.1（Dyn）+ P2.3 |
| 11 | cpp20/0.1 | std::vector<int> v{1,2,3} + 循环（A）；int main(){int a=1;int b=2;return a+b;}（B） | V2 | OK | A ERR；B OK（1 函数） | A：E-LIR-UNSUPPORTED-INST: instruction SliceMakeAt ...；B：无 | A：SliceMakeAt（elem 类型未 dump，其余 UNKNOWN） | B OK（探针，3858 B）；A NOT_RUN | P2.1 → P2.3；P2.2 复核 vector 是否还需其他 API |
| 12 | rust2024/0.1 | fn main(){ let a:i32=1; let b:i32=2; let c:i32=a+b; let _=c; }（A）；数组 + 函数（B） | V2 | OK（IR dump：10 函数 / 38 类型，含 9 个注入 prelude 函数） | A、B 均 ERR | E-LIR-UNSUPPORTED-TYPE: type String is not yet lowerable to LIR | String、Slice<String>、TaggedEnum、闭包 Func；CallIndirectAt、MakeClosure、StringSliceAt、StringLen、StringConcatAt、SliceAppendAt、MakeTaggedEnum、TaggedEnumTag、TaggedEnumPayloadAt、FieldPtr | NOT_RUN（lower 失败） | P2.2（prelude 按需注入）→ P2.1 → P2.3 |

## 4. 逐 profile 证据

### 4.1 c0-safe/0.1（V1，排除）

- 代表程序：int main(void) { return 6; }；build 成功，artifact_format = "utiny.ir.v1"，IR 版本 V1。
- 代码依据（逐行核对）：crates/utiny-frontend-c/src/adapters/c11_header_map_fn.rs:146-210，其中 descriptor 在 :154 写 ir_version: IrVersion::V1，:166-168 返回 CompilationMode::WholeProjectV1，:193-194 把成功产物包成 FrontendProgram::V1。
- CLI：--target native --backend c11-emit --emit c11 直接失败，exit 2，E-NATIVE-TARGET-MISMATCH: --target native requires a v2 IR language profile，help 明确列出 c11/go1/c23/go1.27/py3/cpp20/rust2024 为可 native 的 v2 profile。
- 结论：不是 lowering 缺口，是 V1 边界。修复节点：无（除非未来决定给 V1 增加 LIR 路径，本矩阵不建议）。

### 4.2 go0/0.1（V1，排除）

- 代表程序：package main 的空 main；build 成功，utiny.ir.v1，V1。
- 代码依据：crates/utiny-frontend-go/src/adapters/extract_go1_dependencies_fn.rs:118-212，其中 :126 写 ir_version: IrVersion::V1，:138-140 返回 CompilationMode::WholeProjectV1，:165-166 包成 FrontendProgram::V1。
- 结论同 4.1：V1 边界，N/A。

### 4.3 c11/0.2（已通）

- 代表程序：sum_to 循环函数 + struct P { int x; int y; } 字段访问 + int a[3] 下标 + 直接调用；build OK，IR V2，lower OK，2 个 LIR 函数。
- c11-emit 探针 OK，19548 字节。
- 缺失：代表程序范围内无可观测缺口。注意 struct_fields 对位域仍会拒绝（crates/utiny-lir/src/lower/types.rs:86-90），本程序未使用位域；这是潜在缺口，不在本矩阵的实跑范围内（UNKNOWN）。

### 4.4 go1/0.2（Slice 阻塞）

- 代表程序（与 tests/lir_p2_2b_c_core.rs:272-291 相同）：

    package main

    func main() {
        s := []int{1, 2, 3}
        _ = s
    }

- build OK，IR V2；lower 失败，首个诊断 E-LIR-UNSUPPORTED-INST: instruction SliceMakeAt is not yet lowerable to LIR。
- IR dump：1 个函数 main，18 个类型；相关类型 Slice { elem: TypeId(8) }（TypeId 17，elem 为 i64），String（14），Interface Error 方法（16）。main 指令直方图：ConstInt 7, Drop 1, LoadLocal 5, Local 2, SliceMakeAt 1, SliceSetAt 3, StoreLocal 2。即同一函数内 SliceMakeAt 与 SliceSetAt 都会触发缺口，只是首个是 SliceMakeAt。
- 回退程序：add(a,b int) int + main 调用 add(1,2)；lower OK，2 函数；c11-emit 探针 OK，2430 字节。说明该 profile 的标量/直接调用子集已可用。
- 结论：P2.1 补 Slice 表示与 Slice 指令分派，P2.3 补 emitter；P2.2 只需为 go1/0.2 增加显式 manifest 的回归测试（go.mod 发现路径见 4.6 与 6.4）。

### 4.5 c11/0.3（已通）

- 代表程序同 4.3；build OK、lower OK（2 函数）、c11-emit 探针 OK（19553 字节）。
- 端到端 CLI：同一 profile 的标量夹具（sum_to 循环 + main）走 --target native --backend c11-emit --emit c11，exit 0，输出 target: native、snapshot_id: sha256:85b36aa4...、artifact_digest: sha256:e77762a8...，产出 5116 字节的自包含 C11 文本（开头含 #include <stdbool.h> ... <limits.h> 与 utiny_trap）。这是本矩阵唯一用 CLI 端到端确认的 profile。

### 4.6 go1/0.3（Slice 阻塞）

- 代表程序、IR dump、错误与 4.4 完全一致（同一 Go 切片程序）。
- 回退标量程序 lower OK，2 函数，c11-emit 探针 2430 字节。
- 注意：go.mod 自动发现总是选 go1/0.3（crates/utiny-core/src/workspace/discover_go_mod_root_fn.rs:58-64 写死 GO1_V3_PROFILE 与 TARGET_VM64_V2，:71 设 stdlib: true），所以 CLI --root 的 Go 路径实际就是本 profile；实测同样报 SliceMakeAt（6.4）。

### 4.7 c23/0.4（已通）

- 代表程序同 4.3（C23 是 C 超集）；build OK、lower OK（2 函数）、c11-emit 探针 OK（19553 字节，与 c11/0.3 相同）。
- 说明 C 家族现有 lowering 对结构体/数组/调用已闭环；C23 新增语法不在本代表程序内（UNKNOWN）。

### 4.8 go1.27/0.4（Slice 阻塞，标量已通）

- 代表程序：同 4.4 的 Go 切片程序，但必须用显式 project.json 选 profile。原因：go.mod 发现写死 go1/0.3（见 4.6），--root 无法选到 go1.27/0.4。
- build OK，lower 失败，SliceMakeAt。回退：add + main 调用 lower OK（2 函数，c11-emit 2430 B）；空 func main(){} lower OK（1 函数，628 B）。
- 结论：与 go1/0.2、go1/0.3 同缺口，P2.1 一次修复覆盖三个 Go profile。

### 4.9 minilang/0.1（已通）

- 代表程序：

    module main;

    fn add(a: i32, b: i32) -> i32 { return a + b; }

    pub fn main() -> i32 {
        let a: i32 = 40;
        let b: i32 = 2;
        return add(a, b);
    }

- build OK、lower OK（2 函数）、c11-emit 探针 OK（3042 字节）。另有常量回退 return 42：1 函数、675 字节。
- 结论：无需修改。

### 4.10 py3/0.1（Dyn 阻塞）

- 代表程序：x = 1 + 2 与 print(x)；build OK。IR dump：421 个函数、68 个类型；类型表包含 DynValue（TypeId 15）、String（14）、Slice<u8>（17）、py_exc_packet 结构体与一批 py_env_N 结构体。
- lower 失败，首个诊断 E-LIR-UNSUPPORTED-INST: instruction DynConst is not yet lowerable to LIR。注意：首个错误是指令而不是类型，说明先被遍历到的函数在参数上未直接暴露 DynValue（或已用 Ptr 包装），但 IR 中确实存在 DynValue/String/Slice 类型（dump 证据）。
- 机制：crates/utiny-frontend-python/src/lower/lower_program_fn.rs:51 无条件调用 emit_all_intrinsics(&types, &mut functions)（定义在 crates/utiny-frontend-python/src/runtime/emit_all_intrinsics_fn.rs:23），把整套运行时函数追加进每个程序；因此不存在“只编译用户 1 个函数”的标量入口。421 这个数字是该机制的实跑结果，不是估算。
- c11-emit：NOT_RUN（lower 失败）。
- 结论：最大缺口。需要 P2.2 先裁 runtime 注入面（至少让纯标量子集可编译），P2.1 再补 DynValue/DynConst 家族，P2.3 最后补 emitter。

### 4.11 cpp20/0.1（Slice 阻塞，标量已通）

- A（代表程序）：#include <vector> + std::vector<int> v{1,2,3} + 范围 for 循环；build OK，lower 失败，E-LIR-UNSUPPORTED-INST: instruction SliceMakeAt is not yet lowerable to LIR。未采集该 case 的 IR dump，所以除 SliceMakeAt 外还缺哪些指令记 UNKNOWN。
- B（回退）：int main() { int a = 1; int b = 2; return a + b; }；lower OK（1 函数），c11-emit 探针 OK（3858 字节）。
- 结论：C++ 的 vector lowers 到与 Go 相同的 SliceMakeAt（前端侧复用同一 IR 指令），P2.1 的 Slice 修复应同时覆盖；修完后 vector 是否还触发别的缺口，需重跑后才知道（UNKNOWN，不预判）。

### 4.12 rust2024/0.1（String/预注入阻塞）

- A（最小标量程序）：

    fn main() {
        let a: i32 = 1;
        let b: i32 = 2;
        let c: i32 = a + b;
        let _ = c;
    }

- build OK。IR dump：10 个函数、38 个类型。用户 main 的指令只有 ConstInt / IntOpAt / LoadLocal / LoadPtrAt / Local / Scope* / StackAllocAt / Store* 这一类标量集合；另外 9 个函数是注入的 __rust_prelude__ 函数：__std_str_trim、__std_str_starts_with、__std_str_ends_with、__std_str_contains、__std_str_replace、__std_str_split、__std_str_to_string、__iter_str_chars_next、__iter_enumerate_6。
- 类型表里有 String（14）、Pointer<String>（16）、Slice<String>（17）、TaggedEnum __option22/__option6、闭包 Func、__iterenv_* 结构体。lower 在把函数参数映射成 LirType 时（crates/utiny-lir/src/lower/program.rs:39-48）遇到 prelude 函数的 String 参数，报 E-LIR-UNSUPPORTED-TYPE: type String is not yet lowerable to LIR；不是用户 main 触发的。
- B（数组 + 函数调用）同样首个错误为 String。
- 注入点（逐行核对）：crates/utiny-frontend-rust/src/compile_rust_project_fn.rs:43-46 无条件 files.push(RustSourceFile { logical_path: "__prelude__/std.rs", text: prelude::RUST2024_PRELUDE_SRC })；:56-61 又把 __rust_prelude__ 作为独立 crate root 加入。prelude 源在 crates/utiny-frontend-rust/src/prelude.rs:7（常量），例如 :66 的 pub fn __std_str_trim(s: &str) -> &str。
- prelude 中实际出现、当前 LIR 不支持的指令（dump 证据）：CallIndirectAt、MakeClosure、StringSliceAt、StringLen、StringConcatAt、SliceAppendAt、MakeTaggedEnum、TaggedEnumTag、TaggedEnumPayloadAt、FieldPtr。
- 结论：直接补 String 类型/指令不是最短路径——补完后仍会依次撞上 closure/tagged-enum/FieldPtr。最短路径是先让 prelude 按需注入（P2.2）或只 lower 可达函数（P2.1 的 program.rs:9-16），把“最小 Rust 程序”拉进标量集合；全量 Rust 支持再按 String → TaggedEnum/closure 顺序推进。

## 5. 缺口聚类与代码坐标

### 5.1 LirType 现状

crates/utiny-lir/src/model.rs:10-23：

    LirType = Bool, I8, I16, I32, I64, U8, U16, U32, U64, F32, F64, Ptr

只有标量 + 一个不透明 Ptr。IR v2 的 String / Slice / TaggedEnum / DynValue / Map / Interface / Chan / Func(closure) 都没有对应表示。

lir_ty 的映射在 crates/utiny-lir/src/lower/types.rs:8-40：Bool/Int/Float 映射标量；Pointer | Func | Array | Struct | Union 一律映射 LirType::Ptr；其余 Some(other) 在 :31-33 返回 E-LIR-UNSUPPORTED-TYPE。这就是 rust 的 String、py3 的 DynValue/Slice 在类型层被拒的位置。

### 5.2 LirInst 现状与分派

crates/utiny-lir/src/model.rs:77-168 的 LirInst 只有 14 个变体：ConstInt, ConstBool, ConstFloat, Alloca, BinOp, UnOp, Cmp, Cast, Gep, PtrDiff, Load, Store, Call, Phi；LirTerminator 在 model.rs:173-186 只有 Jump, Branch, Return, Trap, Unreachable。

crates/utiny-lir/src/lower/inst.rs:7-62 的 lower_inst 分派覆盖：常量、局部变量、数组/结构体/联合体构造与访问、指针内存、整数/浮点运算、比较、cast、直接/外部调用、BuiltinAt、Drop；其余全部落到 :59 的 lower_inst_unsupported（crates/utiny-lir/src/lower/inst_other.rs:25），产出 E-LIR-UNSUPPORTED-INST。

诊断构造函数：crates/utiny-lir/src/lower/support.rs:98-104（E-LIR-UNSUPPORTED-TYPE，help 列出 string/slice/map/interface/channel/closure/dynamic/Rc/RefCell/tagged-enum/complex），:106-112（E-LIR-UNSUPPORTED-INST，help 列出 slices/strings/maps/closures/interfaces/channels/goroutines/defer/panic/exceptions/dynamic）。crates/utiny-lir/src/explain.rs:124-137 的 --explain 文案与这两个边界一致，并直接以 SliceMakeAt / MapMake / DynContainerAt 为例。

### 5.3 家族 → profile → 目标节点

| 家族 | 实际触发 profile | IR 证据 | 当前拒绝点 | 目标节点 |
| --- | --- | --- | --- | --- |
| Slice 值/指令 | go1/0.2、go1/0.3、go1.27/0.4、cpp20/0.1（vector）、rust（prelude 的 Slice<String>） | TypeKind::Slice；SliceMakeAt、SliceSetAt | types.rs:31-33（类型）；inst.rs:59（指令） | P2.1 + P2.3 |
| String | rust2024（prelude 参数/返回） | TypeKind::String；StringLen、StringSliceAt、StringConcatAt | 同上 | P2.1 + P2.3 |
| TaggedEnum | rust2024（prelude 的 Option 相关） | MakeTaggedEnum、TaggedEnumTag、TaggedEnumPayloadAt | 同上 | P2.1 + P2.3 |
| Closure / 间接调用 | rust2024（prelude 迭代器） | MakeClosure、CallIndirectAt、FieldPtr | 同上 | P2.1 + P2.3 |
| DynValue | py3/0.1 | TypeKind::DynValue；DynConst 及 Dyn 家族 | 同上 | P2.2（注入面）+ P2.1 + P2.3 |
| 位域 | 未在代表程序触发 | StructFieldDef.bitfield | crates/utiny-lir/src/lower/types.rs:86-90 显式拒绝 | 未排期（UNKNOWN 影响面） |

## 6. CLI 实测（非 native 不 lower；native 的三种结局）

### 6.1 非 native build 只产出 .utir

    utiny build --manifest c11/project.json --out /tmp/utiny-cli-probe/c11/out.utir

exit 0，stdout 仅：

    target: utiny-vm64-v2
    snapshot_id: sha256:85b36aa426e84f6196c232d5045ba2252ef827f2ea7e74aa8494f5e59db44422
    artifact_digest: sha256:8d8dfab7b72a380e0c8432b04097803e6ba884eec25819a524f6c5bbd1bef1e5

没有 lower_to_lir 参与。因此“utiny build 成功”不能证明 lowering 可用。

### 6.2 c11/0.3 native c11-emit 成功（端到端）

    utiny build --manifest c11/project.json --out /tmp/utiny-cli-probe/c11/out.c \
      --target native --backend c11-emit --emit c11

exit 0；target: native、同一 snapshot_id、artifact_digest: sha256:e77762a860cae098052936dd235c8de361818df4977b792a4ba2c91845769d9a；out.c 为 5116 字节自包含 C11 文本。

### 6.3 Go 切片 native 失败（首个 E-LIR）

    utiny build --manifest go/project.json --out /tmp/utiny-cli-probe/go/out.c \
      --target native --backend c11-emit --emit c11

exit 1：

    error[E-LIR-UNSUPPORTED-INST]: instruction SliceMakeAt is not yet lowerable to LIR
      = help: slices, strings, maps, closures, interfaces, channels, goroutines, defer/panic, exceptions and dynamic values land with the Go and polyglot lowering

    error: aborting due to 1 previous error
    For more information about an error, try utiny --explain E-LIR-UNSUPPORTED-INST.

### 6.4 Go go.mod 发现路径同样失败

    utiny build --root gomod --out /tmp/utiny-cli-probe/gomod/out.c \
      --target native --backend c11-emit --emit c11

exit 1，错误与 6.3 完全相同（SliceMakeAt）。结合 crates/utiny-core/src/workspace/discover_go_mod_root_fn.rs:58-64 的写死 profile，说明 --root 的 Go 路径无法选 go1/0.2 或 go1.27/0.4；后两者必须用显式 project.json（本矩阵即如此）。

### 6.5 c0 native 被入口拒绝

    utiny build --manifest c0/project.json --out /tmp/utiny-cli-probe/c0/out.c \
      --target native --backend c11-emit --emit c11

exit 2：

    error[E-NATIVE-TARGET-MISMATCH]: --target native requires a v2 IR language profile
      = help: use a c11/go1/c23/go1.27/py3/cpp20/rust2024 v2 profile for native builds

## 7. c11-emit 端侧现状（P2.3 的落点）

- 类型拼写：crates/utiny-backend/src/c11/emit/types.rs:10-26 的 c_type(ty: LirType) -> &'static str 是对 12 个 LirType 变体的穷尽 match；:36-44 的 bits_of 也是穷尽 match。新增 LirType 变体会直接造成编译错误，这是 P2.3 的第一处必改点。
- 指令分派：crates/utiny-backend/src/c11/emit/instgen.rs:49-103 的 emit_inst 对 LirInst 穷尽 match（14 变体；Phi 在 :100 为 no-op）。新增 LirInst 变体会强制在 emitter 里补实现。
- 不支持诊断：crates/utiny-backend/src/c11/emit/analysis.rs:40-46 的 unsupported 产出 E-NATIVE-UNSUPPORTED-INST（backend c11-emit cannot lower ... in function ...）；analyze_module 在 :49-100 预扫描全部函数/寄存器形状，FuncCtx::build 在 crates/utiny-backend/src/c11/emit/fnctx.rs:62-100 建立 reg_ty/alloca/phi 表。
- c11-emit 对现有 5 个家族已可用（探针）：c11/0.2（19548 B）、c11/0.3（19553 B）、c23/0.4（19553 B）、minilang/0.1（3042 B）、go 标量（2430 B）、cpp20 标量（3858 B）。native 端到端只对 c11/0.3 标量做了 CLI 验证（6.2）。
- 结论：P2.3 不是“从零写 emitter”，而是把新 LIR 类型/指令映射到 C11 的小型运行时表示；工作量和 P2.1 的表示选择强耦合。

## 8. UNKNOWN / 未覆盖清单

1. VM ↔ native 运行时等价性：本矩阵只验证 build/lower/emit，不执行产物；三方差分属 P2.4，全部 UNKNOWN。
2. cpp20 在 Slice 修复后的下一个缺口：未 dump A 的 IR，除 SliceMakeAt 外的缺失指令 UNKNOWN。
3. go1.27 切片 IR dump：只捕获首个诊断，未单独 dump；类型/指令清单与 go1.3 同源程序一致属推断，未实测。
4. rust 在 prelude 裁剪后的下一个缺口：未做裁剪实验，UNKNOWN。
5. py3 在 runtime 裁剪后的可行子集：未做裁剪实验；目前不存在标量入口。
6. c11/0.2、c11/0.3、c23 的位域/枚举/复杂声明：代表程序未覆盖；位域在 types.rs:86-90 有显式拒绝路径，影响面 UNKNOWN。
7. CLI 端到端只覆盖 c11/0.3 标量；其他 profile 的 c11-emit 结论来自探针直接调用 emitter，不经过 passes::optimize。
8. go1/0.2、go1.27/0.4 的 go.mod 发现路径：代码写死 go1/0.3，无法通过 --root 选择；矩阵用显式 manifest，未验证其他入口。

## 9. P2.1 / P2.2 / P2.3 最小改动清单（按依赖排序）

排序原则：先定 LIR 表示，再补指令与分派/verifier，然后做前端注入面裁剪与 profile 测试，最后补 c11-emit。每条给最小落点；标注“提案”的是需要设计确认的表示选择，不是已批准实现。

### P2.1（crates/utiny-lir/，阻塞面最大）

1. P2.1-a 定表示（提案，先于一切）：决定 Slice / String / TaggedEnum / DynValue / Closure 在 LIR 中如何表示。两个候选：
   - 方案 A：扩展 LirType（crates/utiny-lir/src/model.rs:10-23），新增变体。代价：verify_ssa.rs:162-260、passes、c11 emitter 的所有穷尽 match 都要补，且 LirType 若携带 elem 会失去 Copy，波及面大。
   - 方案 B（推荐为最小垂直切片）：保持 LirType 为标量 + Ptr，把这些值表示为指向 16 字节描述符的 LirType::Ptr；由指令字段携带 elem 宽度/长度。改动集中在 lower/types.rs:26-33（允许这些 TypeKind 映射为 Ptr）与新增指令的 lowering，不动 LirType 定义。
2. P2.1-b 扩指令集（依赖 P2.1-a）：在 crates/utiny-lir/src/model.rs:77-168 增加最小家族，按 profile 收益排序：
   - Slice：SliceMake、SliceSet、SliceAppend、SliceLen（对应 IR 的 InstructionV2::SliceMakeAt 等，定义见 crates/utiny-ir/src/v2/inst.rs:310/326/330；VM 语义已存在于 crates/utiny-ir/src/v2/vm/step_slice.rs:16/181/209，可对齐）。
   - String：StringLen、StringSlice、StringConcat（rust prelude 需要）。
   - TaggedEnum / closure：MakeTaggedEnum、TaggedEnumTag、TaggedEnumPayload、MakeClosure、CallIndirect、FieldPtr（rust prelude 需要）。
   - Dyn：DynConst 起，按 py3 runtime 实际用到的指令逐条补（当前未做完整清单，UNKNOWN）。
3. P2.1-c 分派（依赖 P2.1-b）：crates/utiny-lir/src/lower/inst.rs:7-62 增加新 InstructionV2 分支，落到新文件（如 crates/utiny-lir/src/lower/inst_slice.rs、inst_dyn.rs）；:59 的 catch-all 保留作为兜底。inst_other.rs:25 的错误路径不变。
4. P2.1-d verifier（依赖 P2.1-c）：crates/utiny-lir/src/verify_ssa.rs:162-260 的寄存器类型规则补新指令的操作数/结果约束；program.rs:64-69 的 InstructionV2::Local 预扫描需要识别新值类型的 alloca 大小。
5. P2.1-e Rust 的最短路径（可与 P2.1-b 并行）：crates/utiny-lir/src/lower/program.rs:9-16 现在无条件 lower ir.functions 的每个函数。若改为只 lower 从 entry 可达的函数（或跳过 __rust_prelude__ 且未被用户代码引用的函数），最小 Rust 程序无需先补 String 即可通过；这比全量 String 便宜。该改动在 utiny-lir，属 P2.1；若选择在前端解决，则见 P2.2-a，二选一即可。

### P2.2（前端注入面与 profile 测试）

1. P2.2-a Rust prelude 按需注入（与 P2.1-e 二选一，建议先做这个）：crates/utiny-frontend-rust/src/compile_rust_project_fn.rs:43-46 无条件 push __prelude__/std.rs；:56-61 无条件把 __rust_prelude__ 加为 crate root。最小改法：只注入用户代码实际引用的 prelude 函数所在模块/特性组，或把 prelude 拆成按特性分组的多个 crate root，按需 join。验收：4.12 的最小程序 lower 成功，且 IR 不再包含 9 个未引用 prelude 函数。
2. P2.2-b Go 三个 profile 的回归测试：前端不需要改源码（Slice IR 已由 Go 前端产出）。在 tests/ 增加/扩展用例，用显式 manifest 覆盖 go1/0.2、go1/0.3、go1.27/0.4；测试形态可复用 tests/lir_p2_2b_c_core.rs:264-292 的 TempProject + Session::build + lower_to_lir。注意 go1/0.2 与 go1.27/0.4 不能用 go.mod 发现（6.4）。
3. P2.2-c C++ vector 复核：当前 std::vector 落到 SliceMakeAt；P2.1 完成后重跑 4.11 A，确认下一个缺口（UNKNOWN），再决定是否需要在 cpp 前端补 lowering 或补 LIR 指令。
4. P2.2-d Python runtime 注入裁剪：crates/utiny-frontend-python/src/lower/lower_program_fn.rs:51 无条件 emit_all_intrinsics(&types, &mut functions)（crates/utiny-frontend-python/src/runtime/emit_all_intrinsics_fn.rs:23）。最小改法：先按“用户程序实际引用的 intrinsic”裁剪，至少让纯标量/纯算术用户程序不携带 421 个函数；然后再谈 Dyn 家族。验收：4.10 的最小程序 lower 首个错误从 DynConst 后退（或直接成功），并记录 421 的下降值。
5. P2.2-e C/C23/minilang：无源码改动，只在现有 tests/lir_p2_2b_c_core.rs 之外补 c11/0.2、c23/0.4、minilang/0.1 的矩阵回归（防止 P2.1 扩指令时回归）。

### P2.3（c11-emit 覆盖，依赖 P2.1-a/b 稳定）

1. P2.3-a 类型拼写：crates/utiny-backend/src/c11/emit/types.rs:10-26 的 c_type 与 :36-44 的 bits_of 补新表示（若采用方案 B，则新增描述符 struct/typedef 与 Ptr 打印规则，不改 LirType）。
2. P2.3-b 指令发射：crates/utiny-backend/src/c11/emit/instgen.rs:49-103 的 emit_inst 补新指令分支，按家族拆到新文件（如 crates/utiny-backend/src/c11/emit/inst_slice.rs、inst_dyn.rs）；新增的运行时支持函数放 crates/utiny-backend/src/c11/emit/prelude.rs。
3. P2.3-c 预扫描与寄存器形状：crates/utiny-backend/src/c11/emit/analysis.rs:131-163 的 Needs 扫描补新指令；crates/utiny-backend/src/c11/emit/fnctx.rs:62-100 的 FuncCtx::build / scan_inst 补新值类型的寄存器尺寸与 alloca 分类；无法支持的形状继续走 analysis.rs:40-46 的 E-NATIVE-UNSUPPORTED-INST，不要 panic。
4. P2.3-d 差分：P2.4 的三方差分（VM / native -O0 / native -O2）依赖 P2.2 + P2.3；本矩阵不覆盖。

### 依赖图（文字版）

    P2.1-a 表示
      └─ P2.1-b 指令
           ├─ P2.1-c 分派
           │    └─ P2.1-d verifier
           ├─ P2.1-e 可达性 lower（Rust 最短路径，与 P2.2-a 二选一）
           └─ P2.3-a 类型拼写 → P2.3-b 指令发射 → P2.3-c 预扫描
    P2.2-a Rust prelude gating（可与 P2.1 并行；先做可把 rust 拉进标量集）
    P2.2-b Go 测试（依赖 P2.1-c）
    P2.2-c C++ 复核（依赖 P2.1-c）
    P2.2-d Python runtime 裁剪（与 P2.1 并行；Dyn 指令依赖 P2.1-b）
    P2.2-e C/C23/minilang 回归（依赖 P2.1-c）
    P2.3-d / P2.4 差分（依赖 P2.2 + P2.3）

## 10. 复现附录

### 10.1 三个测试 target

    cd /Users/rs/Desktop/project/UTinyCompiler
    cargo test --locked --test lir_p2_2_hir_lower --test lir_p2_2b_c_core --test frontend_spi_contract

### 10.2 探针

    cd /tmp/utiny-lowering-probe
    CARGO_TARGET_DIR=/Users/rs/Desktop/project/UTinyCompiler/target cargo run -q --offline
    # 需要 IR dump 时：
    PROBE_DUMP=py-min CARGO_TARGET_DIR=/Users/rs/Desktop/project/UTinyCompiler/target cargo run -q --offline

探针源码在 /tmp/utiny-lowering-probe/src/main.rs（临时目录，未入仓）；本报告第 4 节已内嵌判定所需的代表程序/最小程序，IR dump 的类型与指令清单为实际输出摘录。

### 10.3 CLI

    BIN=/Users/rs/Desktop/project/UTinyCompiler/target/debug/utiny
    cd /tmp/utiny-cli-probe

    # 6.1 非 native：只产出 .utir，不 lower
    "$BIN" build --manifest c11/project.json --out c11/out.utir

    # 6.2 c11/0.3 端到端 native
    "$BIN" build --manifest c11/project.json --out c11/out.c \
      --target native --backend c11-emit --emit c11

    # 6.3 Go 切片 native：E-LIR-UNSUPPORTED-INST
    "$BIN" build --manifest go/project.json --out go/out.c \
      --target native --backend c11-emit --emit c11

    # 6.4 go.mod 发现路径：同一错误
    "$BIN" build --root gomod --out gomod/out.c \
      --target native --backend c11-emit --emit c11

    # 6.5 C0：E-NATIVE-TARGET-MISMATCH
    "$BIN" build --manifest c0/project.json --out c0/out.c \
      --target native --backend c11-emit --emit c11

夹具：c11/project.json（c11/0.3 + utiny-vm64-v2 + files:["main.c"]，main.c 为 sum_to 循环 + main）、go/project.json（go1/0.3 + files:["main.go"]，切片程序）、c0/project.json（c0-safe/0.1 + utiny-vm32-v1 + files:["main.c0"]，int main(void){return 6;}）、gomod/go.mod + main.go（切片程序）。

## 11. 备注：ADR-018 的边界风险

ADR-018（docs/design/adr-018-work-dag.md）把 P2.2 定义为“各前端 lowering 与测试”，但实际的 HIR→LIR 分派全部在 crates/utiny-lir/src/lower/（P2.1 的 crate）。前端 crate 负责的是 HIR/IR 的产出与注入面（如 rust prelude、py runtime），并不持有 InstructionV2 -> LirInst 的 lowering 代码。建议排期时明确：
- P2.1 负责“LIR 表示 + 指令 + 分派 + verifier”；
- P2.2 负责“前端注入面裁剪 + 各 profile 的端到端测试”；
- P2.3 负责“c11-emit 对新 LIR 的覆盖”；
否则 P2.2 会被误排成“改前端 crate 就能 lower”，实际做不到。
