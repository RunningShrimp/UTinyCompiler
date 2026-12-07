# c11-emit 覆盖缺口盘点（P0.5）

| 项 | 值 |
| --- | --- |
| 日期 | 2026-12-07 |
| 仓库 / HEAD | `/Users/rs/Desktop/project/UTinyCompiler` @ `b9b9546` |
| 工作树 | 脏：并发 P2.1a 改了 `crates/utiny-lir/src/{model,lib,lower}.rs`、`lower/{inst,inst_const,memory,types}.rs`、`crates/utiny-backend/src/driver.rs`、`tests/crate_file_oversize/mod.rs`；`crates/utiny-backend/src/c11/` 本身干净。**本文件中 `lower/` 与 `utiny-lir/src/model.rs` 的行号一律指 HEAD**（`git show HEAD:<path>`），工作树增量见 §1.3 |
| 方法 | 只读。源码按 HEAD 与工作树分别读；测试在 `git archive HEAD` 解出的 `/tmp/c11-head-cov` 干净副本跑（当前工作树因 9 个 `E0004` 无法编译） |
| 写入范围 | 仅本文件 |

> 前提修正：任务写「Dyn 尚未加入」。该判断对 HEAD `b9b9546` 成立；但工作树已有未提交的 P2.1a 增量把 `Dyn` / `ConstDyn` 加进 `model.rs`。本文件以 HEAD 为「现状」，工作树增量单列 §1.3。

## 0. 结论摘要

1. c11-emit 对 HEAD 的 12 个 `LirType`、14 个 `LirInst`、5 个 terminator **都有实现臂，没有隐式 fallback**；不能表达的形态在生成任何文本前被 `crates/utiny-backend/src/c11/emit/analysis.rs:40-46` 拒绝为 `E-NATIVE-UNSUPPORTED-INST`。
2. 覆盖只到「标量 + Ptr」：聚合值在 LIR lowering 已降成栈内存 + `Ptr`（`crates/utiny-lir/src/lower/inst_aggregate.rs:12-48`），bitfield 更早被拒（`crates/utiny-lir/src/lower/types.rs:86-90`），c11-emit 看不到这两种类型。
3. 测试面薄：`tests/backend_c11_emit.rs` 只有 2 个手写 LIR 合同测试；`tests/backend_p2_4_c11_differential.rs` 用 24 个语料程序（17 返回 + 7 trap）做 VM/native 差分。`PtrDiff`、`Bitcast`、多值返回正例、`Unreachable`、正运行时 VLA 没有测试。
4. 8 个已能 lower 的 profile 中，c11/c23/minilang 的标量夹具已有端到端 c11-emit 路径；go1×3/cpp20 的代表程序卡在 LIR lowering 的 `SliceMakeAt`，**不在 c11-emit**。P2.3 不应把 Slice/Dyn 塞进 c11-emit。
5. 职责边界与 ADR-018 一致但事实有偏差：llvm-ir 是默认后端（`crates/utiny-backend/src/pipeline/native_build_options.rs:53`），也是唯一有 DWARF 源码行号与动态语言覆盖的路径；c11-emit 当前等价于「标量 LIR 的可移植 C11 兜底 + 差分 oracle」。

## 1. LirType（Q1）

HEAD `crates/utiny-lir/src/model.rs:10-22` 恰好 12 个变体；`c_type`（`crates/utiny-backend/src/c11/emit/types.rs:11-26`）逐个映射、**没有通配臂**：新增变体会让 c11-emit 编译失败，而不是悄悄 fallback。

| LirType | 生成的 C 类型 | 支持程度 | 证据 |
| --- | --- | --- | --- |
| Bool | `bool` | 完整 | `types.rs:13` |
| I8 / I16 / I32 / I64 | `int8_t` / `int16_t` / `int32_t` / `int64_t` | 完整 | `types.rs:14-17` |
| U8 / U16 / U32 / U64 | `uint8_t` / `uint16_t` / `uint32_t` / `uint64_t` | 完整 | `types.rs:18-21` |
| F32 / F64 | `float` / `double` | 完整 | `types.rs:22-23` |
| Ptr | `void *` | 完整 | `types.rs:24` |

配套的位宽、掩码、符号扩展、零值、C 运算符拼写、寄存器定义表都是 12 变体穷举：`types.rs:36-66`、`:90-97`、`:100-112`、`:114-123`、`:127-163`。

**12/12 都能生成，没有一个被 c11-emit 显式拒绝。**被拒绝发生在更早的 LIR lowering：

| 形态 | 位置 | 结果 | 证据 |
| --- | --- | --- | --- |
| Struct / Union / Array / Func / Pointer 值 | LIR lowering | 一律降为 `Ptr`，聚合落栈 | `crates/utiny-lir/src/lower/types.rs:26-30`；`lower/inst_aggregate.rs:12-48` |
| bitfield 字段 | LIR lowering | `bitfield struct fields are not yet lowerable to LIR` | `lower/types.rs:86-90` |
| 聚合返回值 | LIR lowering | `function ... returns an aggregate value, which would point into the callee frame` | `lower/program.rs:49-56` |
| String / Slice / DynValue 等 | LIR lowering | `type ... is not yet lowerable to LIR` | `lower/types.rs:31-33` |

### 1.3 Dyn 现状与工作树增量（重要）

- HEAD 无 `Dyn`：`git show HEAD:crates/utiny-lir/src/model.rs` 的 `LirType` 只到 `Ptr`（12 个），`LirInst` 无 `ConstDyn`。
- 工作树 `model.rs:23-27` 已加 `Dyn`（opaque 8-byte dynamic-value handle），`model.rs:112-118` 已加 `LirInst::ConstDyn`；这是未提交的 P2.1a 改动。
- 工作树 `lower/types.rs:28` 已把 `String | DynValue` 映射为 `LirType::Dyn`（HEAD 该行为 `unsupported_type`，`lower/types.rs:31-33`）。
- c11-emit 侧 `grep -rn 'Dyn\|ConstDyn' crates/utiny-backend/src/c11` **0 命中**；`types.rs:11-26`、`instgen.rs:57-101`、`fnctx.rs:102-127` 都是 12/14 变体穷举，无 `_` 臂。
- 后果：该增量合并后，`cargo check -p utiny-backend` 先在 `crates/utiny-lir/src/passes/sccp/numeric.rs:235` 等处报 9 个 `E0004`；补完 LIR 侧后，c11-emit 还会在 `types.rs:12` 继续报错，直到补臂。**P2.3 第一件事应是加显式拒绝臂，不是实现 Dyn 语义。**

## 2. LirInst 与 terminator（Q2）

分派在 `crates/utiny-backend/src/c11/emit/instgen.rs:57-101`，14 个 `LirInst` 全部有臂（`Phi` 是空操作，由块首解析）。

| LirInst | 支持程度 | 实现要点 | 证据 |
| --- | --- | --- | --- |
| ConstInt | 完整 | 掩码 + 符号扩展；I64 MIN 特判 | `instgen.rs:30-46`、`:107-111` |
| ConstBool | 完整 | 输出 `true` / `false` | `instgen.rs:107-121` |
| ConstFloat | 完整 | 位模式经 `utiny_f32_bits` / `utiny_f64_bits` 还原，NaN 位保留 | `instgen.rs:113-119`；`prelude.rs:45-57` |
| Alloca | 完整（三分支） | 正常数→`_Alignas(16)` 数组；非正常数→safety 下 trap，否则 1 元素；运行时→`utiny_dyn_alloca` | `instgen.rs:206-245`；`fnctx.rs:22-33`、`:134-145` |
| BinOp | 部分 | 整数 10 个 op 全；float 仅 Add/Sub/Mul/Div/Rem；Bool 仅 And/Or/Xor；其余显式拒绝 | `arith.rs:61-103`、`:117-196` |
| UnOp | 部分 | 整数 Neg/Not；float 仅 Neg；Bool 仅 Not；其余拒绝 | `arith.rs:199-253` |
| Cmp | 完整 | 6 种 op 直接映射 C 运算符，不做类型检查 | `arith.rs:255-259` |
| Cast | 完整 | 7/7 `CastKind`；Bitcast 仅同宽；FloatToInt 先截断再按边界守卫 | `cast.rs:31-148` |
| Gep | 完整 | `uintptr_t` 加法/乘法，无回绕检查 | `instgen.rs:150-159` |
| PtrDiff | 完整 | `(uintptr_t)` 差值除 scale；scale==0 返回 0 | `instgen.rs:161-173` |
| Load | 完整 | safety 下判 NULL；Ptr 读取丢弃 const | `instgen.rs:175-189` |
| Store | 完整 | safety 下判 NULL | `instgen.rs:175-199` |
| Call | 部分 | 仅直接调用；内部校验实参个数与单结果；外部名须 C 标识符；heap 重定向 shim；无间接调用、无 varargs | `call.rs:20-32`、`:90-113`、`:125-156` |
| Phi | 完整 | 两阶段拷贝（入边写临时、块首复制）；缺 predecessor 拒绝 | `control.rs:56-98` |

| LirTerminator | 支持程度 | 实现要点 | 证据 |
| --- | --- | --- | --- |
| Jump | 完整 | phi 拷贝 + `goto` | `control.rs:100-111` |
| Branch | 完整 | 两臂各自 phi 拷贝；同目标折叠 | `control.rs:100-125`、`:127-151` |
| Return | 完整 | Void/Scalar/Struct 三态；先释放 dyn alloca；值数不符拒绝 | `control.rs:153-179` |
| Trap | 完整 | `utiny_trap(code)` | `control.rs:118` |
| Unreachable | 完整 | `for (;;) {}` | `control.rs:118-122` |

## 3. 已知语义边界（Q3）

| 边界 | 现状 | 证据 | 测试 |
| --- | --- | --- | --- |
| aggregate / 多值返回 | LIR 无聚合类型；多结果函数用 `typedef struct { T f0; ... } utiny_ret_N;` 表达。但 `LirInst::Call` 只有一个 `dst: Option<Reg>`，且内部调用要求 `results.len()==1`，所以多结果函数只能按副作用调用；`main` 多结果直接拒绝 | `funcgen.rs:24-28`、`:41-51`；`emit.rs:76-85`、`:163-169`；`call.rs:90-113` | `test_backend_p2_4_14_...` 断言两结果 callee 只能 `utiny_fn0();`（`tests/backend_c11_emit.rs:179-185`）；**无 `utiny_ret_N` 文本断言**（grep tests 0 命中） |
| bitfield | LIR lowering 拒绝，c11-emit 不可达 | `lower/types.rs:86-90` | c11-emit 无；仅前端/IR/llvm-ir：`tests/m2_aggregates.rs:75`、`tests/native_m2_c_llvm_ir.rs:199`、`:1450` |
| dynamic alloca → calloc | 运行时 count 走 `utiny_dyn_alloca`：`calloc` 零填充、按帧链登记、每次 `Return` 前 `utiny_dyn_release` | `prelude.rs:139-162`；`instgen.rs:231-243`；`control.rs:159-161` | `test_backend_p2_4_15_...` 断言 `v1 = utiny_dyn_alloca((int64_t)v0, 4ULL, &utiny_dyn);` 且 helper 定义恰好一次（`tests/backend_c11_emit.rs:241-250`）；**正运行时 VLA 的执行结果无测试** |
| `--debug` | 只在 `c11_compile_command` 追加 `-g`；C 文本经 stdin 编译（`-o - -`）；全仓 c11 emit 无 `#line`；`sources` 只被 llvm-ir codegen 使用 | `driver.rs:173-203`、`:211-241`（`-g` 在 `:226-227`，stdin 在 `:229`）；`codegen/emit_function.rs:159`、`:202` | c11-emit 无；DWARF 测试只在 llvm-ir：`test_native_m2_08_dwarf_line_table`（`tests/native_m2_c_llvm_ir.rs:417`）、`test_native_m4_a04_debug_dwarf`（`tests/native_m4_cli_target.rs:172-196`） |
| zero runtime | 后端报告 `zero_runtime: true`、`runtime_archives` 空、`toolchain_fingerprint` 空；含义是**不链外部运行时归档**，生成的 C 里仍有 trap/heap/dyn 助手 | `tests/backend_spi_contract.rs:117-157`；`pipeline/native_build_options.rs:196-198` | `test_backend_p2_4_04_c11_emit_is_pure_offline_and_deterministic` 断言 `info.zero_runtime` 为 true、archives 为空、cc_override 不存在仍能 emit |
| varargs | LIR `Call` 实参个数固定；C 前端在 lowering 前把 printf/sprintf/sscanf 特判成定参 helper（`utiny_printf_0` 等） | `crates/utiny-frontend-c/src/c11/body/lower_logical.rs:165-230`；`call.rs:125-156` 的已知外部函数表 | c11-emit 无；`variadic` 仅见于 Go 前端语法测试 `tests/v06_go_core_127_standards.rs:174` |
| 指针 provenance / alignment | LIR 只有裸地址 `Ptr`，无 provenance 字段；Gep 用 `uintptr_t` 算术；Load/Store 直接强转，未对齐访问在 C 中为 UB；fixed alloca 用 `_Alignas(16)`，heap 依赖 calloc 对齐 | `model.rs:10-28`（无 provenance）；`instgen.rs:150-159`、`:175-199`；`funcgen.rs:135-140` | 无任何 c11-emit 测试 |

## 4. 现有测试的实际覆盖（Q4）

### 4.1 `tests/backend_c11_emit.rs`（251 行，2 个测试）

| 测试 | 覆盖 | 断言 |
| --- | --- | --- |
| `test_backend_p2_4_14_refuses_what_it_cannot_lower_before_any_text`（`:84-186`） | 拒绝 4 例：float `Not`、void callee 取结果、缺实参、两结果 callee 取单结果；接受 4 例：float `Neg`、用返回值、丢弃返回值、两结果只借副作用调用 | 拒绝例 `code == E-NATIVE-UNSUPPORTED-INST` 且 message 含关键字（`:138-144`）；接受例逐行文本：`v1 = utiny_canon_f32(-v0);`、`v1 = (int32_t)utiny_fn0(v0);`、`utiny_fn0(v0);`、`utiny_fn0();`（`:149-185`） |
| `test_backend_p2_4_15_folded_non_positive_alloca_is_classified_once`（`:193-251`） | alloca 四分类：count 0、count -1（u64::MAX）、count 3、运行时 count | 0/-1 safety on→必含 `utiny_trap("index out of bounds", "E-VM-ARRAY-BOUNDS");` 且无 `utiny_dyn`；safety off→`_Alignas(16) uint8_t utiny_s1[4];` + `memset(utiny_s1, 0, (size_t)4);`；3→`[12]`；运行时→`v1 = utiny_dyn_alloca((int64_t)v0, 4ULL, &utiny_dyn);` 且 helper 定义一次 |

### 4.2 `tests/backend_p2_4_c11_differential.rs`（130 行，4 个测试）

| 测试 | 规模 | 断言 |
| --- | --- | --- |
| `test_backend_p2_4_10_vm_equals_native_o0_equals_native_o2`（`:46-62`） | 17 个 RETURNING × O0/O2，safety on | `exit_code == exit & 0xff`、stdout 逐字节、stderr 无 `utiny runtime trap` |
| `test_backend_p2_4_11_vm_faults_equal_native_faults`（`:67-88`） | 7 个 TRAPPING × O0/O2 | 原生 stderr 提取的 `E-VM-*` code == VM code；退出码 == `NATIVE_TRAP_EXIT`（1） |
| `test_backend_p2_4_12_safety_off_keeps_results_for_safe_programs`（`:93-108`） | 17 个 RETURNING × O0/O2，safety off | 同 p2_4_10 |
| `test_backend_p2_4_13_both_backends_agree_on_the_c_core`（`:113-129`） | 3 个 DUAL_TAGS × 2 后端 × O0/O2 | llvm-ir 与 c11-emit 都与 VM 一致 |

### 4.3 24 个语料程序的形态

- RETURNING 17 个（`tests/common/lir_corpus.rs:7-99`）：scalar-loop、branch-phi、ptr-return、switch、do-while、unsigned、float、string-stdio、recursion、void-fn、file-scope-var、char-widening、goto、ternary-logic、heap-realloc、mutual-recursion、int-to-f32-rounding。
- TRAPPING 7 个（`:102-138`）：trap-oob、trap-div-zero、trap-shl-overflow、trap-float-to-int、trap-null-deref、trap-negative-shift、trap-vla-zero。
- 差分链路：`build_c11` 走 C 前端 build（`tests/common/lir_testkit.rs:44-48`），原生侧 `native_for(..., C11_BACKEND, ...)` 由 pipeline 走 c11-emit（`tests/common/native_testkit.rs:20`、`:60-72`）。

### 4.4 构造覆盖与缺口

| 构造 | 覆盖来源 | 说明 |
| --- | --- | --- |
| 整数 Add/Sub/Mul/Div/Rem、Cmp、Branch、Phi | scalar-loop、branch-phi、recursion、do-while、switch | 有差分 |
| Shl/Shr（有/无符号、负计数） | unsigned、trap-negative-shift、trap-shl-overflow | 有差分 |
| F32/F64 算术、Float↔Int、int→f32 双舍入 | float、int-to-f32-rounding | 有差分 |
| Trunc / Sext / Zext | char-widening、unsigned、ternary-logic | 有差分，但 Bitcast 无 |
| Bool 逻辑（And/Or/Xor、Not） | ternary-logic | 有差分 |
| Gep / Load / Store / Call / malloc / realloc | ptr-return、heap-realloc、string-stdio、void-fn | 有差分 |
| fixed alloca / 非正 alloca trap / 运行时 alloca | trap-vla-zero（n=0 trap）、p2_4_15 合同测试 | 运行时正 VLA 无执行测试 |
| 运行期守卫（越界、除零、移位、float→int、空指针） | 7 个 TRAPPING | 有差分 |
| PtrDiff、Bitcast、ConstBool 直接构造、Unreachable | 无 | 无测试 |
| 多值返回定义侧 `utiny_ret_N` | 无 | 无测试 |
| varargs、bitfield、对齐/provenance | 无 | 上游已拒绝或不可达 |

## 5. P2.3 最小切口（Q5）

### 5.1 8 个已能 lower 的 profile 的 c11-emit 现状

证据：`docs/acceptance/evidence/phase2-lowering-matrix.md:17-19`、`:24-25`；`tests/phase2_exit_matrix.rs:15-20`、`:398-405`。

| profile | c11-emit 现状 | 卡点 |
| --- | --- | --- |
| c11-v2、c11-v3、c23-v4 | 标量夹具 build→lower→`emit_lir_module_to_c11` 全通（19548B / 19553B / 19553B） | 无 |
| minilang | 全通（3042B） | 无 |
| go1-v2、go1-v3、go1.27-v4、cpp20 | 标量回退程序可通；代表程序首个错误 `E-LIR-UNSUPPORTED-INST: SliceMakeAt` | LIR lowering，与 c11-emit 无关 |

### 5.2 切口排序（先解锁什么、要什么测试、是否改变现有 C 输出）

| 顺序 | 切口 | 需要的新测试 | 改变现有 C 输出？ |
| --- | --- | --- | --- |
| 1 | 表驱动合同测试：12 个 `LirType` 各一条可生成断言，14 个 `LirInst` 各一条接受 + 一条拒绝 | 新增 `tests/backend_c11_emit_coverage.rs`；补 `PtrDiff`、`Bitcast`、`ConstBool`、`Unreachable`、多值返回定义侧 | 否 |
| 2 | 给 `Dyn` / `ConstDyn` 加显式拒绝臂（先让 P2.1a 合并后可编译） | 断言 code `E-NATIVE-UNSUPPORTED-INST`、消息含 `Dyn` / `ConstDyn`、不落任何 C 文本 | 否（只新增不可达路径的拒绝） |
| 3 | 多值返回的消费侧缺口：`Call` 只有一个 dst，无法绑定多结果 | 定义两结果函数 + 按副作用调用的运行差分；若将来扩 `Call`，需 ABI 设计 | 否 |
| 4 | `--debug`：加 `#line` + `sources` + `-ffile-prefix-map`，或明确标注不支持源码级调试 | `--debug` 下 DWARF 行表指回 .c 源行（对照 `native_m2_c_llvm_ir.rs:417`） | 仅 debug 输出 |
| 5 | Slice（go/cpp）：三值 `{ptr,len,cap}` ABI | 需 P2.1 定义 Slice LirType + P2.2 lowering + c11-emit 新类型/调用约定 + 差分 | 是（新 typedef/调用约定，仅用到 Slice 的模块） |
| 6 | Dyn/String 语义（py3/rust） | 需要运行时装箱、字符串表、GC 级生命周期 | 是；**不应由 c11-emit 承担** |

排序理由：1-4 都是「零语义变化」或「只在 debug 下变」的收口，风险最低；5 改动 LIR 与 ABI，跨 P2.1/P2.2，不能算 P2.3 的最小切口；6 超出「纯 C11 直链系统 libc」的边界。

### 5.3 不应由 c11-emit 承担

- **Py3**：代表程序 lower 首个错误 `DynConst`，每程序注入 421 个函数 / 68 个类型（`phase2-lowering-matrix.md:19`）；需要 DynValue 运行时、字符串/容器与堆生命周期，属于 llvm-ir + runtime 的职责。
- **Rust2024**：`type String` 不可 lower，最小程序也带 9 个 `__rust_prelude__` 函数（同上）；TaggedEnum/闭包/prelude 都需要 llvm-ir 的完整 C-family 覆盖（`crates/utiny-backend/src/llvm_ir.rs:1-5`）。
- 异常/unwind、精确 DWARF、过程间分析：ADR-018 已把前两者划给 llvm-ir（`ADR-018:131-133`）。

## 6. c11-emit 与 llvm-ir 的职责边界（Q6）

ADR-018 的原始定位：llvm-ir（.ll）→ clang/ld 是**主力**，c11-emit（.c）→ cc/gcc/ld 是**兜底**（`docs/design/adr/ADR-018-native-compiler-infrastructure-and-six-pillars.md:61-62`）；Phase 2 才补齐 c11-emit（`:75`、`:120`）；方案 A 选 `llvm_ir_then_c11`，因为 llvm-ir 能精确表达溢出/位宽/对齐/unwind/DWARF 且无 C UB 风险（`:131`）。

| 维度 | c11-emit | llvm-ir |
| --- | --- | --- |
| 输入 | `PipelineInput::Lir`（`c11/mod.rs:58-60`）；只接受 `EmitKind::C11`，IR v2 直接拒绝（`c11/mod.rs:40-56`） | 已验证 IR v2（`llvm_ir.rs:28-80`） |
| 默认后端 | 否（`native_build_options.rs:53` 为 `llvm-ir`） | 是 |
| 源码级调试 | 只有 `-g`，无 `#line`（`driver.rs:226-229`） | `.ll` 携带 DWARF（`ADR-018:75`；`tests/native_m2_c_llvm_ir.rs:415-417`） |
| 覆盖 | 标量 + Ptr 的 C-family 子集；聚合已降栈 | 完整 C-family，含闭包 trampoline（`llvm_ir.rs:1-5` 注释） |
| 运行时 | 生成 C 内置 trap/heap/dyn 助手；不链归档（`backend_spi_contract.rs:117-157`） | 可能链 runtime 归档（由 pipeline 决定） |
| 定位 | 纯 gcc 环境的可移植兜底 + 标量 LIR 的差分 oracle | 主力与动态语言出口 |

**建议**：维持「llvm-ir 主力、c11-emit 兜底」，但把 c11-emit 的承诺收敛为「12 标量类型 + 14 指令 + 5 terminator 的 LIR 子集」；不要承诺与 llvm-ir 等覆盖。P2.3 只做该子集的合同化与测试补齐。

## 7. UNKNOWN

- c11-emit 经 stdin 编译时 DWARF 的 `DW_AT_name` 具体值（未实测；只能确定没有 `#line` 指向用户源文件）。
- 24 个语料中是否有程序实际产生 `LirTerminator::Trap` / `Unreachable`（未逐程序 dump LIR 核对）。
- 未对齐 Load/Store 在本机 clang 下的实际行为与被优化掉的可能性（无测试，理论上 C UB）。
- c11-emit 的行覆盖率数字（未跑 `cargo llvm-cov`）。
- P2.1a 最终是否会在 c11-emit 内补 `Dyn` 语义（工作树仍在变动，本文只记录当前快照）。
- 正运行时 VLA（count>0 且非编译期常量）的执行结果（只有 count=0 的 trap 测试与合同文本测试）。

## 8. 建议（可执行）

1. **P2.3 第一步**：在 `types.rs:12`、`instgen.rs:57-101`、`fnctx.rs:102-127` 补 `Dyn` / `ConstDyn` 的显式拒绝臂，并加「拒绝且不落文本」测试；否则 P2.1a 合并后 c11-emit 直接编译失败。
2. 新增 `tests/backend_c11_emit_coverage.rs`：表驱动覆盖 12 个 `LirType` 与 14 个 `LirInst` 的接受/拒绝边界，优先补 `PtrDiff`、`Bitcast`、`ConstBool`、`Unreachable`。
3. 补多值返回的定义侧测试：断言 `utiny_ret_N` typedef 与 `return` 的结构体构造；现有测试只证明「不能消费第二个结果」。
4. 把 `tests/common/lir_corpus.rs` 从 24 扩到 32 左右：加入指针差、bitcast、bool 运算、无符号比较、正运行时 VLA；差分仍按 VM == native -O0 == -O2 断言。
5. 对 `--debug` 做二选一：要么实现 `#line` + `sources` 映射并加 DWARF 行表测试，要么在 CLI help 与规格里明确「c11-emit 不支持源码级调试」；不要让 `-g` 成为无承诺的装饰。
6. 在 SPEC-ABI-001 里先定义 Slice/Dyn 的 ABI，再决定 c11-emit 是否承接；P2.3 期间不要给 c11-emit 新增 `LirType`，避免半成品 ABI 扩散。
7. 在 ADR-018 或 README 固化一句话分工：**llvm-ir 是默认与全语言出口；c11-emit 只承诺标量 LIR 子集的纯 C11 可移植生成与差分 oracle。**
8. 把 §3 的 zero runtime 语义写进规格：`zero_runtime=true` 表示不链外部运行时归档，不表示生成的 C 没有运行时代码。

## 9. 复现命令与真实输出

```bash
# 干净 HEAD 副本（当前工作树有并发 P2.1a 改动，不能直接跑）
git archive HEAD | tar -x -C /tmp/c11-head-cov
cd /tmp/c11-head-cov
CARGO_TARGET_DIR=/tmp/c11-head-cov-target cargo test --locked --offline \
  --test backend_c11_emit --test backend_p2_4_c11_differential
```

真实输出摘要（2026-12-07）：

- `backend_c11_emit`：`2 passed; 0 failed; 0 ignored`（p2_4_14、p2_4_15 均 ok）。
- `backend_p2_4_c11_differential`：`4 passed; 0 failed; 0 ignored; finished in 16.41s`（p2_4_10/11/12/13 均 ok）。
- 当前共享工作树：`cargo check --locked -p utiny-backend --lib` 失败，9 个 `E0004`，示例 `crates/utiny-lir/src/passes/sccp/numeric.rs:235` 未覆盖 `LirType::Dyn`；原因是未提交的 P2.1a 增量，不是 c11-emit 回归。
- `grep -rn 'Dyn\|ConstDyn' crates/utiny-backend/src/c11`：0 命中；`grep -rn '#line' crates/utiny-backend/src/c11`：0 命中。
