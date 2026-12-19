<!-- SuperProject template v0.1.0 -->
# SPEC-ABI-001：跨语言统一 ABI 契约（`utiny.abi.v1`）草案

| 字段 | 值 |
|---|---|
| 需求 ID | P0.6-ABI（0.9 Phase 3 前置；P0.6 契约草案） |
| 状态 | **活规格（2026-12-09 draft.27）：M0 已批准（2026-12-09 用户书面批准，§15 三决策取 A，见 [INSTANCE.md 四十一节](../project/INSTANCE.md)）；契约与已实现项分别标注（`utiny abi header`/`utiny abi dump`/`--target-triple`/signext·zeroext/sret·byval/layout 差分/ABI-CC-02 自动差分/ABI-CC-03 聚合强转/ABI-CC-05 导出方向 sret wrapper（模块与整程序）/ABI-CC-07 变参调用与定义（W12-A/W13-A）/ABI-CC-10 导出静态 unwind 校验（模块 verify 与链接双面）/ABI-CC-12 并行字节一致/ABI-SYM-01·02 导出名与保留前缀/ABI-SYM-04 符号可见性/ABI-SYM-06 双 span 冲突（header/manifest 与 codegen emit_module 面）/ABI-LAYOUT-05 over-aligned 按值校验/ABI-BOUND-01·02 跨语言签名与布局分类（双侧 span）/ABI-BOUND-06·09 栈逃逸与分配器混用（值溯源）/导出方向 C ABI 类型面校验（ABI-BOUND-10、SLICE-02、ABI-LAYOUT-07、ABI-CC-06、ABI-LAYOUT-05）、工作区清单 schema v2（BOUND-13/14/15）、混编模块编译引擎（BOUND-16，`examples/abi-cpp-c` 可运行）、ABI-VER-01..07 版本记录与兼容矩阵（ABI-VER-01/02/04/05 + P3.1y 补 ABI-VER-03/06/07：矩阵外默认不兼容由链接器同名类型合并按字段/载荷标量类判定，`.utmod`/`.utlib` 头与 §8.2 矩阵）、编译器生成导出 source span 补齐（P3.1ab）、ABI-CC-05 导出方向互调变体覆盖（P3.1ac）、--explain 全码覆盖（TEST-ABI-EXPLAIN，29 码注册与 CLI 渲染差分）已落地，其余仍按 §10 标 `TODO`）；ABI-CC-02/03/04/05/07/12 与 ABI-LAYOUT-05 已按 clang 实测或实现修订（§16）** |
| 验收人 | 用户与首席编译器架构师（lead 汇总） |
| 日期 | 2026-12-07 |
| 来源 | [ADR-018 支柱 4 / Phase 3](../decisions/adr/ADR-018-native-compiler-infrastructure-and-six-pillars.md)、[ADR-018 Phase 3 工作分解](../architecture/adr-018-work-dag.md)、[ADR-018 合规审计（2026-12-06）](../acceptance/adr-018-compliance-audit-2026-12-06.md)、[SPEC-NATIVE-001](./SPEC-NATIVE-001.md)、[SPEC-LINK-001](./SPEC-LINK-001.md)、[SPEC-TYPE-002](./SPEC-TYPE-002.md) |
| 发布门 | ABI Conformance Oracle（本规格新增）+ Native Backend Oracle + Compiler Oracle + Frontend SPI Contract + Incremental/Parallel Parity |
| 技术约束 | Rust 2024（≥ 1.85）；零新增第三方 Rust crate（R5）；纯编译器边界（ADR-015）；仅 64-bit 目标；无 GC；跨语言边界禁止异常展开；不改变单语言工作区既有行为 |

**文档约定**（全文四类标记，不得混用）：

- `已实现`：当前 HEAD 有代码与测试证据，并给出 `file:line`。
- `TODO`：本规格要求、当前未实现；**不是承诺**，不得对外宣传为已具备能力。
- `UNKNOWN`：无证据可判定，按 R6 记录；实现前不得假设其成立。
- `DECISION-n`：M0 评审决策点（§15）。2026-12-09 用户书面批准全部取推荐 A（批准记录见 [docs/project/INSTANCE.md 四十一节](../project/INSTANCE.md)）。

本文规则编号 `ABI-*` 在 P3.1 校验器中必须一一对应实现与诊断；未实现的规则必须显式拒绝（§9），不得静默放行。

---

## 1. 目标与边界绑定

### 1.1 目标

1. 给出 `utiny.abi.v1` 的**可判定契约**：跨模块/跨语言边界的类型布局、调用约定、符号与链接可见性、所有权与生命周期检查、版本兼容和诊断码。ADR-018 支柱 4 要求「定义 utiny.abi.v1 规范跨语言类型布局与调用契约……链接期执行跨语言静态签名校验与双端源码报错」（[ADR-018:76](../decisions/adr/ADR-018-native-compiler-infrastructure-and-six-pillars.md)）。
2. 为 `P3.1` ABI 校验器提供唯一规则源：每条规则必须有诊断码、可执行断言与测试 ID，禁止「人工约定」式规则。
3. 为 `P3.2` 的三个真实混编工程（C+Go、Rust+C、C+++C）提供统一验收口径（§11、§14）。

### 1.2 范围

- **语言 profile**：`c11/0.3`、`c23/0.4`、`go1/0.3`、`go1.27/0.4`、`rust2024/0.1`、`cpp20/0.1`。`py3/0.1` 仅允许经生成的 C shim 参与（Python 对象模型不进入 ABI，见 §12）。
- **目标平台**：`aarch64-apple-darwin`（`cc_id = aapcs64`）与 `x86_64-unknown-linux-gnu`（`cc_id = sysv64`）；其他三元组按 §3.3 处理。
- **可见边界**：跨模块 import/export、`staticlib`/`cdylib` 导出、`-L DIR` / `-l LIB` 外部库与系统头文件 `extern` 调用。
- **产物与校验对象**：每模块 `.o`、最终二进制的符号表与可见性、ABI manifest（§6、§7.5）、可选的 `utiny_abi.h` 一致性头文件。
- **不校验**：语言内部类型系统、单态化/模板实例化、Go 泛型实例化、语言私有运行时结构；这些由各前端在进入边界前完成。

### 1.3 与 Phase 3 工作分解的依赖

- `P0.6`（本规格）：先冻结契约，再实现校验器。
- `P2.1`：LIR 聚合类型与指令扩展。当前 `LirType`（[crates/utiny-lir/src/model.rs](../../crates/utiny-lir/src/model.rs)）只有 `Bool`、`I8..I64`、`U8..U64`、`F32`、`F64`、`Ptr`；**没有 LIR 聚合类型就不可能有可信的 ABI 校验**（合规审计判据）。因此 P3.1 的聚合校验项在 P2.1 合入前为 `UNKNOWN`。
- `P3.1`：ABI 校验器（归属待 §15-DECISION-2）+ 诊断 + manifest v2 + `utiny_abi.h` 生成。
- `P3.2`：三个混编工程、双目标差分与 `--jobs` 等价验收。
- 依赖链：`P0.6 → P2.1 → P3.1 → P3.2`；本文不承诺其中任何一项已完成。

### 1.4 责任边界

- 本契约只约束**跨模块/跨语言可见的边界**；语言内部布局（C++ `std::vector`、Rust `repr(Rust)` 聚合、Go 接口内部表示）不构成 ABI，也不在 `utiny_abi.h` 中暴露。
- 寄存器分配、栈帧、指令选择由宿主 `clang`/`ld` 决定；utiny 只对**发射的签名、属性、符号与可见性**负责，并以 clang 对等价 C 声明的产物为差分基准。
- 所有失败必须走既有 `Diagnostic`/`--explain` 通道；诊断渲染遵守 ADR-012/ADR-015，零 Agent 控制信封字段。

---

## 2. 现状基线

### 2.1 逐项对照

| 契约项 | 当前实现 | 证据 | 本规格要求 | 状态 |
|---|---|---|---|---|
| 标量/聚合布局计算 | `size_of`/`align_of`/`aggregate_layout_digest` 已实现 | `crates/utiny-ir/src/v2/types/layout.rs` | 与 clang 差分一致、digest 稳定 | 部分（无差分基线） |
| IR 聚合类型 | `TypeKind` 全量（String/Slice/Map/Interface/Closure/TaggedEnum 等） | `crates/utiny-ir/src/v2/types.rs` | 边界规范化（§4） | 已实现（布局未冻结） |
| LIR 聚合类型 | 仅标量 | `crates/utiny-lir/src/model.rs` | P2.1 扩展 | 未实现（`UNKNOWN`） |
| 函数签名元数据 | 仅 name/params/results/entry/blocks | `crates/utiny-ir/src/v2/inst.rs:175-182` | 增 linkage/visibility/varargs/cc | 部分（变参定义以入口块 `MarkVariadic` + `VaStart`/`VaEnd`/`VaCopy`/`VaArg` 表达，W13-A；linkage/visibility 见 §6） |
| 调用属性发射 | extern `declare`/call site 带 `signext`/`zeroext`；聚合按 sret/byval/寄存器类强转发射 | `crates/utiny-backend/src/codegen/abi_cc.rs`、`abi_aggregate/mod.rs`、`export_abi.rs` | §5 全部属性 | 部分（导出方向已实现；c11-emit 变参调用/定义已渲染（W13-A），llvm-ir 仍拒绝变参；浮点寄存器类未实现） |
| 聚合返回 | 导出边界按 ABI-CC-05 发射 sret wrapper 或寄存器类强转（模块对象；整程序在 `exports` 非空时同样发射，P3.1r）；内部 utiny↔utiny 多值仍为 `{...}` 一等聚合，24B slice 用 out-pointer | `crates/utiny-backend/src/codegen/export_abi.rs`、`emit_result.rs:219-231`、`emit_cast.rs:267-269` | ABI-CC-05 统一 sret | 部分（导出方向已对齐；内部调用仍用内部约定） |
| 符号名 | 模块导出验证强制 ABI-SYM-01/02；`is_hidden` 导出从 C ABI 面排除；内部名字符加引号 | `crates/utiny-core/src/abi.rs:99-126`、`crates/utiny-ir/src/v2/module/verified_module_ir_v2.rs:43`、`crates/utiny-ir/src/v2/module/verify_exports.rs`、`crates/utiny-backend/src/codegen/int_bits.rs:93-104` | §6.1 文法；引号仅内部 | 已实现（P3.1m；`tests/abi_symbol_names.rs`） |
| 导出类型面 | 模块验证对 `is_public && !is_hidden` 导出检查 ABI 类型面：多值结果（ABI-CC-06）、句柄逃逸（ABI-BOUND-10）、TaggedEnum 按值（ABI-LAYOUT-07）、Slice 按值（SLICE-02）、over-aligned 按值（ABI-LAYOUT-05）均在 check 阶段报码；hidden/private 导出与指针到标量豁免；C++ 前端把非 `extern "C"` 的修饰名（`_Z...`）导出标为 hidden，只有 `main` 与 `extern "C"` 保持可见 | `crates/utiny-ir/src/v2/module/verify_exports.rs`、`crates/utiny-ir/src/v2/types/abi_surface.rs`、`crates/utiny-ir/src/v2/module/verified_module_ir_v2.rs:43` | §4/§5/§7.3/§7.4 | 已实现（P3.1u；`tests/abi_export_surface.rs`） |
| 可见性 | `ExportFunc::is_hidden` 语义（P3.1m）+ 模块对象可见性（P3.1n）与整程序 exports 可见性（P3.1r）：非导出定义发 LLVM `hidden`（ELF `.hidden`/Mach-O `private_extern`），itable/idesc 等模块级常量发 `private`；整程序在 `ProgramIrV2::exports` 非空时同样启用，空导出程序保持 default（序列化与 `.ll` 字节不变） | `crates/utiny-ir/src/v2/module/module_format_v1.rs:18`、`crates/utiny-backend/src/codegen/emitter.rs:109-121`、`crates/utiny-backend/src/codegen/export_abi.rs:21-30`、`crates/utiny-backend/src/abi_header/modules.rs:20`、`crates/utiny-backend/src/abi_manifest.rs:34` | §6.4 | 已实现（P3.1n；`tests/abi_symbol_visibility.rs` 的 `nm` 集合差分） |
| extern 声明 | `declare` 带 signext/zeroext 与聚合 sret/byval/寄存器类形状 | `crates/utiny-backend/src/codegen/emit_result.rs:31-48`、`abi_aggregate/mod.rs` | §6.5 | 部分（c11-emit 的外部变参原型带 `, ...`，W13-A；llvm-ir 变参调用/定义仍拒绝） |
| 可变参数 | 变参调用（W12-A；2026-12-19 用户裁决）：固定参数按声明类型定型，尾实参按 C11 6.5.2.2p7 缺省实参提升后随 IR v2 的 `CallDirectVariadic`/`CallExternVariadic`/`CallIndirectVariadic`（`tail` 计数）传递，聚合尾实参在下降前报 `E-ABI-VARARGS-UNSUPPORTED`；`...` 函数指针可声明与调用；无尾实参的调用保持定长指令（VM 可执行）。变参定义（W13-A，2026-12-20）：`__builtin_va_list` 建模为 x86-64 SysV `struct __va_list_tag[1]`（24 字节/8 对齐），`__builtin_va_start`/`__builtin_va_end`/`__builtin_va_copy`/`__builtin_va_arg` 降为 `MarkVariadic` + `VaStart`/`VaEnd`/`VaCopy`/`VaArg`，不触碰尾部的定义保持合法（内核 fallback stub）；聚合 `va_arg` 类型在下降前报 `E-ABI-VARARGS-UNSUPPORTED`；VM 遇变参调用指令与 va_list 内建报 `E-UNSUPPORTED-FEATURE`，忽略 `MarkVariadic`；llvm-ir 拒绝变参调用与定义（`E-NATIVE-UNSUPPORTED-INST`）；c11-emit 声明/定义带 `...`、外部变参原型只列固定参数并带 `, ...`、内建渲染为 clang `__builtin_va_*` | `crates/utiny-frontend-c/src/c11/body/lower_varargs_call_fn.rs`、`crates/utiny-frontend-c/src/c11/body/lower_va_builtin_fn.rs`、`crates/utiny-frontend-c/src/c11/c11_va_list_type.rs`、`crates/utiny-ir/src/v2/verify/block_calls.rs`、`crates/utiny-ir/src/v2/verify/block_va.rs`、`crates/utiny-backend/src/c11/emit/instgen.rs` | ABI-CC-07 | 已实现（W12-A 调用、W13-A 定义；`tests/c_varargs_calls.rs`、`tests/c_variadic_defs.rs`、`tests/ir_va_builtins.rs`、`tests/abi_cc07_varargs.rs`、`tests/ir_varargs_signature.rs`；聚合尾实参/聚合 va_arg 仍拒绝） |
| 混编清单 | schema v2：`schema_version: 2` + 每模块 `language_profile`/`exports`/`imports`/`target_triple`/`abi`；工作区共享单一 `abi` id 与 `target_triple`，模块级覆盖 → `E-ABI-IDENT-MISMATCH`；v1 清单保持 `deny_unknown_fields` 与单 profile 路径 | `crates/utiny-core/src/workspace/manifest_loader.rs`、`manifest_v2.rs`、`discovery_mode.rs`、`capture_workspace_fn.rs` | §7.5 BOUND-13/14/15 | 已实现（P3.2a；`tests/abi_manifest_v2.rs` 六项） |
| 运行时归档 | core/go/poly 按需链接 | `crates/utiny-backend/src/runtime.rs:30-33` | §5.9 | 已实现 |
| 入口包装 | `I32Return` 原样；`UnitReturn` 生成 `utiny_user_main` + `i32 @main()` | `crates/utiny-ir/src/v2/verify/ir.rs:65-95`、`crates/utiny-backend/src/codegen/emit_dyn_call_dispatch.rs:248-269` | ABI-CC-08 | 已实现 |

### 2.2 结论

- Phase 1/2 基线（历史结论，已被 §16 draft.2 起的实现替代）：当时链路足以生成纯语言内原生代码并对 C 符号做 `-L`/`-l` 调用，但**不存在任何 ABI 属性发射**；`signext`/`zeroext`/`sret`/`byval` 早已由 P3.1b/P3.1e/P3.1i 落地，现按 §10 状态行判定。
- 合规审计判据成立：`P3.1` 的聚合校验依赖 `P2.1`；在此之前校验器只能覆盖标量签名与符号，聚合相关范围记为 `UNKNOWN`（见 §15.4）。
- 本文与实现冲突时**以本文为准**；某规则尚无实现时，校验器必须按 §9 显式诊断拒绝该边界，**不得静默放行**。

---

## 3. ABI 身份

### 3.1 身份记录

```text
abi_id             = "utiny.abi.v1"
abi_version        = 1.0                    # 仅 1.0；任何布局/CC 变更升 v2
data_model_version = "lp64-det-v2"           # crates/utiny-core/src/numerics/data_model_version.rs
type_rules_version = "type-rules-v2"
numeric_semantics  = "ieee754-det-v2"
target_triple      = clang -dumpmachine 的规范化值（§3.2）
cc_id              = "sysv64" | "aapcs64"
endianness         = "little"
pointer_width      = 64
layout_digest      = sha256(canonical_layout_table)
```

### 3.2 目标矩阵

| target_triple（规范化） | `cc_id` | 指针 | `long` | 状态 |
|---|---|---|---|---|
| `aarch64-apple-darwin` | `aapcs64` | 64 | 64 | 已支持（Phase 1 实测） |
| `x86_64-unknown-linux-gnu` | `sysv64` | 64 | 64 | 已支持（Phase 1 实测） |
| `x86_64-apple-darwin` | `sysv64` | 64 | 64 | `UNKNOWN`（未实测） |
| `aarch64-unknown-linux-gnu` | `aapcs64` | 64 | 64 | 已支持（修订 2026-12-10：容器实测 clang 15.0.6 闭环 [unknowns U19](../research/unknowns.md)，datalayout 实测值入 `abi_codegen_profile`） |
| `*-windows-*` | `win64` | — | — | 非目标（§12） |
| 任意 32-bit 三元组 | — | 32 | 32 | 非目标（`utiny-vm32-v1` 仅 VM） |

### 3.3 规则

- **ABI-IDENT-01**：跨模块链接要求两侧 `abi_id`、`abi_version` 主次版本、`cc_id`、`endianness`、`pointer_width` 完全相等；否则 `E-ABI-IDENT-MISMATCH`（link 阶段，双侧源码 span）。验证：`TEST-ABI-IDENT-01`。
- **ABI-IDENT-02**：`layout_digest` 相等是 by-value 聚合可交换的**必要条件**；不相等即 `E-ABI-LAYOUT-MISMATCH`，即使标量签名相同。
- **ABI-IDENT-03**：`layout_digest` 由 `type_table` 的规范化 JSON（键排序、无空白歧义）计算 SHA-256；同一 IR 在 `--jobs 1` 与 `--jobs 4` 下必须字节一致。验证：`TEST-ABI-IDENT-03`。
- **ABI-IDENT-04**：ABI 记录必须写入 `.utmod` 模块头与 `.utlib` 库头（`abi_id`、`abi_version`、`abi_digest`）；缺失按 `E-ABI-VERSION-MISSING` 处理。`staticlib`/`cdylib` 的 `.utiny.abi` 只读 note 仍为 `TODO`。
- **已实现（P3.1w）**：`ModuleIrV2::compute_abi_digest` 计算 `ABI_ID|ABI_VERSION|target|interface_digest|aggregate_layout_digest` 的 SHA-256；`module_artifact.rs` 的 `ModuleEnvelope` 与 `library_artifact.rs` 的 `LibraryEnvelope` 写入 `abi_id`/`abi_version`/`abi_digest`（serde 默认，旧产物解码即得空字段），`decode_and_verify` 统一调用 `check_abi_record`：三字段任一为空 → `E-ABI-VERSION-MISSING`（message 含 ABI-VER-04、把旧产物视为 `utiny.abi.v0`），`abi_id` 不等 → `E-ABI-IDENT-MISMATCH`，`abi_version` 不等 → `E-ABI-VERSION-MISMATCH`（ABI-VER-01），`abi_digest` 与重算值不等 → `E-ABI-VERSION-MISMATCH`（ABI-VER-02）。库头 `library_abi_digest` 绑定成员模块的 `module_id:module_abi_digest` 序列，成员模块重命名/篡改同样被拒。验证：`TEST-ABI-VER-01/02/04/05`（`tests/abi_version_record.rs` 八项）。
- **ABI-IDENT-05**：`_BitInt(N)`（C23）等非 8/16/32/64 宽度整数只能存在于语言内部；越过边界即 `E-ABI-TYPE-UNSUPPORTED`。
- **ABI-IDENT-06**：目标三元组不在 §3.2「已支持」行内时，在任何代码生成前报 `E-ABI-TARGET-UNSUPPORTED`，且不创建任何产物。

### 3.4 LP64 数据模型

| C 类型 | 字节 | 对齐 | ABI 类别 |
|---|---|---|---|
| `char` / `_Bool` | 1 | 1 | INTEGER（`i1` 需 `zeroext`） |
| `short` | 2 | 2 | INTEGER（`signext`） |
| `int` | 4 | 4 | INTEGER |
| `long` / `long long` / `size_t` / `ptrdiff_t` | 8 | 8 | INTEGER |
| `float` / `double` | 4 / 8 | 4 / 8 | SSE（x86_64）/ FP（aapcs64） |
| `float _Complex` / `double _Complex` | 8 / 16 | 4 / 8 | HFA（aapcs64）/ SSE 对（x86_64） |
| 指针 / 函数指针 | 8 | 8 | INTEGER |
| `long double` | — | — | `UNKNOWN`：x86_64 为 80-bit，aarch64 为 128-bit；v1 不允许越边界（U-ABI-01） |

---

## 4. 可移植类型布局

### 4.1 标量与指针

| `TypeKind` | `size_of` | `align_of` | C 等价 | 边界规则 |
|---|---|---|---|---|
| `Unit` | 0 | 1 | `void` | 仅作返回值/无值；不得作参数 |
| `Bool` | 1 | 1 | `_Bool` / `bool` | `i1 zeroext` |
| `Int{8,16,32,64}` | 1/2/4/8 | 同 size | `intN_t` / `uintN_t` | < 32 位必须 `signext`/`zeroext` |
| `Float{32,64}` | 4/8 | 4/8 | `float` / `double` | 按值 |
| `Pointer{..}` | 8 | 8 | `void *` / `T *` | `const`/`mut` 不入 ABI（§7.1） |
| `Func{is_closure:false}` | 8 | 8 | 函数指针 | 同 CC（ABI-CC-11） |
| `Func{is_closure:true}` | 16 | 8 | 无 | utiny-only（§7.4，BOUND-10） |

### 4.2 聚合与运行时对象

| `TypeKind` | `size_of` | `align_of` | 边界表示 | 规则 |
|---|---|---|---|---|
| `Array{elem,len}` | `elem*len` | `elem` | C 数组 | ≤16B 按值；>16B 间接 |
| `Struct` | 声明 `size` | 声明 `align` | C struct | 字段序 + 尾填充（§4.5-02） |
| `Union` | 声明 `size` | 声明 `align` | C union | 按目标 ABI 聚合分类，不整体强制内存类（ABI-CC-04） |
| `Enum` / `Named` | underlying | underlying | 固定底层 C enum | 按 underlying |
| `TaggedEnum` | `align_up_8(4 + max_payload)`（实现定义） | 8 | 无 C 等价 | 禁止按值跨语言（§4.5-07） |
| `String` | 16 | 8 | `{ const char *ptr; uint64_t len; }` | 按值（2 寄存器） |
| `Slice` | 24 | 8 | `{ T *ptr; uint64_t len; uint64_t cap; }` | 跨语言降为 `{ptr,len}` 或指针 |
| `Interface` | 16 | 8 | 无 | utiny-only 句柄 |
| `Map` / `Chan` / `Rc` / `RefCell` / `DynValue` | 8 | 8 | 无 | utiny-only 句柄 |
| `Closure` | 16 | 8 | 无 | utiny-only 句柄 |

### 4.3 字符串与切片

- **STRING-01**：`String` 是 16 字节 `{ptr,len}`；UTF-8 由前端保证；**不以 NUL 结尾**。跨语言时对端必须按显式 `(ptr,len)` 使用。
- **STRING-02**：禁止 `char *` 与 `String` 隐式互转；需要时用显式边界函数（`utiny_cstr_to_str` / `utiny_str_to_cstr`，`TODO`）或拒绝（`E-ABI-TYPE-UNSUPPORTED`）。
- **SLICE-01**：`cap` 仅对 Go 有意义；跨入非 Go 代码前调用方必须保证 `cap == len`，被调用方不得写越 `len`。静态可知的违反报 `E-ABI-SLICE-CAP`；运行期守卫 `TODO`。
- **SLICE-02**：非 utiny 边界上的 slice 表示为 16 字节 `{ptr,len}`（Go 侧由 shim 拆包）；24 字节布局不得越过非 utiny 边界。
- 验证：`TEST-ABI-STRING-01`、`TEST-ABI-SLICE-01`。

### 4.4 位域

- **BF-01**：分配顺序 = 声明顺序；小端下第一个字段占最低位；`storage_unit_offset`/`storage_unit_bytes` 指定存储单元；字段不得跨存储单元（放不下则新起单元）。
- **BF-02**：含位域的聚合一律按内存类传递（`byval`/`sret`），不得进入寄存器分类。
- **BF-03**：跨语言位域仅在 clang 对等价 C 声明产生相同布局时允许；差分断言失败 → `E-ABI-LAYOUT-MISMATCH`。
- **BF-04**：大端位域布局 `UNKNOWN`；v1 大端非目标（§12）。

### 4.5 布局规则

- **ABI-LAYOUT-01**：对 §3.2 两个已支持目标，C 等价类型的 `sizeof`/`alignof` 必须与 clang 一致；以 `_Static_assert` 差分断言（§10）。验证：`TEST-ABI-LAYOUT-01`。
- **ABI-LAYOUT-02**：结构体字段按声明顺序排列，`byte_offset` = 前一字段结束向上对齐；尾部填充计入 `size`。
- **ABI-LAYOUT-03**：`size % align == 0`；违反即为前端/布局实现缺陷。
- **ABI-LAYOUT-04**：`Unit`/空结构体只允许作返回值或 utiny 内部；C++ 空类按值越界需在头文件显式声明尺寸，否则 `E-ABI-LAYOUT-MISMATCH`（P3.1，`TODO`）。
- **ABI-LAYOUT-05**：`align > 8` 的 over-aligned 类型**并非 C ABI 禁止按值**：clang 实测（2026-12-07，证据见 `docs/acceptance/evidence/abi-clang-baseline-2026-12-07.md` 例 e）两目标均按值传递——16 字节 `aligned(16)` 结构在 aarch64 coerce 为 `i128`、在 x86_64 为 `i64`，签名无 `byval`/`align`。v1 出于跨目标一致性保留保守限制：该形态不得按值跨边界，只能经指针；违反报 `E-ABI-TYPE-UNSUPPORTED`（P3.1o 已接入：模块验证对 public export 的按值参数/结果、链接期对 extern import 的按值参数/结果都在 ABI 校验阶段拒绝并给出 align/size；指向该类型的指针与 `is_hidden` 编译器 helper 豁免，2026-12-08）。旧稿称其为 C ABI 要求并以 `W-ABI-ALIGN-DOWNGRADE` 报错，该依据与该码位已作废（2026-12-07 留痕）。
 - **ABI-LAYOUT-06**：`MAX_BY_VALUE_AGGREGATE_BYTES = 65_536`（`crates/utiny-ir/src/v2/types.rs`；2026-12-13 裁决 31(a) 由 64 KiB 上调）是内部健全性上限，**不是 ABI 许可**；边界按值上限为 16 字节，超过必须间接（ABI-CC-03）。
- **ABI-LAYOUT-07**：`TaggedEnum` 的 `align_up_8(4 + max_payload)` 是当前实现公式，未在 C ABI 中定义；跨语言按值传递在 U-ABI-02 解决前一律 `E-ABI-TYPE-UNSUPPORTED`。
- **ABI-LAYOUT-08**：生成的 `utiny_abi.h` 必须字节确定：同一 IR 在任意 `--jobs`、任意缓存状态下输出相同 SHA-256。验证：`TEST-ABI-LAYOUT-08`。
- **ABI-LAYOUT-09**：`String`/`Slice`/`Interface` 的尺寸与字段偏移属于 ABI 明文；任何变更都是 v2 不兼容变更（§8）。

### 4.6 生成头文件（片段）

```c
/* utiny_abi.h：由 utiny abi header 生成（P3.1f 已实现） */
typedef struct utiny_string { const char *ptr; uint64_t len; } utiny_string;
typedef struct utiny_slice  { void *ptr; uint64_t len; uint64_t cap; } utiny_slice;
/* 仅暴露 ABI 稳定类型；utiny-only 句柄不得出现在此头文件中 */
```

---

## 5. 调用约定

- **ABI-CC-01**：跨语言调用一律使用宿主 C ABI（x86_64 SysV / aarch64 AAPCS64）；utiny 不自定义寄存器分配。
- **ABI-CC-02**：宽度 < 32 位的整数参数与返回值必须在 `define`/`declare` 与每个 call site 带 `signext`（有符号）或 `zeroext`（无符号/`_Bool`）；缺失或错误 → `E-ABI-CC-ATTRIBUTE-MISSING`。差分断言只比较 **ABI 必需属性集合**（`signext`/`zeroext`/`sret`/`byval`/`align`），不要求与 clang 逐 token 全集相等：实测 clang 另在参数与返回上发 `noundef`（define 与 call site 均有），而 coerce 后的聚合参数无 `noundef`；这类不改变 ABI 的属性允许存在（旧稿“逐属性一致”作废，2026-12-07 留痕）。验证：`TEST-ABI-CC-02`（clang `-S -emit-llvm` 差分）。
- **ABI-CC-03**：≤ 16 字节聚合按寄存器类传递（x86_64：最多 2 个 eightbyte，INTEGER/SSE 分类；aapcs64：≤ 4 个 HFA 或 2 个 GP）；> 16 字节一律内存类（参数栈拷贝、返回隐藏指针）。整型类聚合按实测强转（2026-12-08，clang 21.0.0，P3.1j）：aapcs64 ≤8 字节参数为 `i64`、返回按字节宽度 `i8`/`i16`/`i24`/`i32`/`i64`，9..16 字节参数与返回均为 `[2 x i64]`；x86_64 ≤8 字节参数与返回同宽度，9..16 字节按 eightbyte 拆成参数 `(i64, iN)`、返回 `{ i64, iN }`，`N` 为第二个 eightbyte 实际占用的字节宽度（如 `long+char` 为 `i8`、三个 `int` 为 `i32`）。含浮点字段的寄存器类聚合（HFA/SSE）强转尚未实现，越边界 → `E-ABI-CC-UNSUPPORTED`；over-aligned（align > 8）按值同样拒绝（ABI-LAYOUT-05；ABI 校验阶段由 P3.1o 拦截，codegen 的 `E-ABI-CC-UNSUPPORTED` 仅作纵深防御）。验证：`TEST-ABI-CC-03`。
- **ABI-CC-04**：含位域或 packed/未对齐成员的聚合强制内存类：参数 `byval`（x86_64）或 caller 拷贝后传指针（aapcs64），返回 `sret`。**union 不整体强制内存类**：按目标 ABI 的聚合分类规则判定；clang 实测（2026-12-07 例 f）8 字节 `union{int,double}` 在两目标均为 `i64` 寄存器类（旧稿“union 一律内存类”作废）。位域与 packed 未实测，保持 `UNKNOWN`。
- **ABI-CC-05**：sret 规则：聚合返回 > 16 字节或非 HFA 时，签名必须为显式隐藏指针参数 `ptr sret(<type>) align N`，**callee 返回 `void`**（写满 `%out` 后 `ret void`），caller 分配该存储并保证 `align`；`align` 等于结构体 `align`。clang 实测（2026-12-07 例 d，两目标）：`define void @f_s24(ptr dead_on_unwind noalias writable sret(%struct.S24) align 8 %0)`；旧稿“callee 返回该指针”被实测证伪，已作废。导出方向已实现（P3.1l，2026-12-08）：每个 `is_public` 且非 `main` 的 export 发射 C ABI wrapper（`crates/utiny-backend/src/codegen/export_abi.rs`），>16 字节返回用 `ptr sret(<type>) align N` 且 `ret void`，wrapper 调用原始实现（内部名 `<symbol>.utiny_internal`）后写回 `%sret`；≤16 字节按 ABI-CC-03 强转；再入参数按 byval/裸指针传递。utiny↔utiny 内部调用仍用内部约定（`emit_cast.rs:267-269` 的 out-pointer 不跨边界）。整程序路径（P3.1r，2026-12-08）：linker 把 `is_public && !is_hidden` 的导出填入 `ProgramIrV2::exports`（`BTreeMap<symbol, fn_idx>`，空表不序列化），`emit_program` 在 `exports` 非空时按同一 `export_abi` 规则发射 wrapper 并启用可见性；导出表指向缺失函数 → `E-ABI-CC-UNSUPPORTED`。验证：`TEST-ABI-CC-05`、`TEST-ABI-CC-12`。
- **ABI-CC-06**：多值返回（`results.len() > 1`）合成为字段按结果顺序排列的结构体，布局遵循 §4；规范名 `utiny.tuple.<n>.<digest8>`，仅 utiny↔utiny；跨语言 → `E-ABI-TYPE-UNSUPPORTED`。
- **ABI-CC-07**：变参调用与变参函数指针已支持（**2026-12-19 用户裁决 ②**：变参函数的调用和定义都支持；W12-A）；变参定义自 W13-A（2026-12-20）起亦支持。IR v2 以三条调用指令表达变参调用：`CallDirectVariadic { function, tail }`、`CallExternVariadic { import_idx, tail }`、`CallIndirectVariadic { func_ty, tail, source }`（`tail` 为尾实参个数；固定参数仍按签名弹栈，尾实参位于其上的 `tail` 个操作数，每个必须是标量或指针）。C 前端（`body/lower_varargs_call_fn.rs`，W12-A 切片 B）：固定参数按声明类型定型；尾实参按 C11 6.5.2.2p7 缺省实参提升（char/short→int、float→double、数组先退化）；聚合尾实参在下降任何实参前报 `E-ABI-VARARGS-UNSUPPORTED`；固定参数缺失报 `E-C11-CALL-TYPE`；无尾实参的调用（含内核空体 stub、freestanding `sprintf(buf, fmt)`）保持普通定长调用指令（VM 可执行）；`...` 函数指针（`int (*gp)(const char *, ...)`）可声明、赋值并按 `CallIndirectVariadic` 调用（`C11Type::FuncPtr.is_variadic`，函数类型兼容性比较该位）。定义侧（W13-A，`reject_variadic_definitions` 退役）：`__builtin_va_list` 在所有 C profile 中建模为 x86-64 SysV `struct __va_list_tag[1]`（24 字节、8 对齐，字段 gp_offset/fp_offset/overflow_arg_area/reg_save_area；`c11_va_list_type.rs`），因此数组退化、`&ap`、`va_list *` 成员与 `va_list` 形参的指针调整沿用既有数组规则；`__builtin_va_start(ap, last)`（仅变参函数内、第二实参必须是最右具名形参，否则 `E-C11-TYPE`）、`__builtin_va_end`、`__builtin_va_copy` 与 `__builtin_va_arg(ap, type-name)`（第二实参按类型名解析为 `Expr::VaArg`；仅标量/指针，聚合类型在下降前报 `E-ABI-VARARGS-UNSUPPORTED`）降为 IR v2 的 `MarkVariadic`（入口块无栈效应标记）与 `VaStart { ptr_ty, last_param, source }` / `VaEnd { ptr_ty, source }` / `VaCopy { ptr_ty, source }` / `VaArg { ptr_ty, ty, source }`（`verify/block_va.rs`：`ptr_ty` 必须是指针、`last_param` 在形参个数内、`VaArg` 结果仅标量/指针；LIR 同名指令；内联永不复制造变参定义；VM 遇四个内建报 `E-UNSUPPORTED-FEATURE`、忽略 `MarkVariadic`，不 panic；llvm-ir 拒绝变参定义与内建 `E-NATIVE-UNSUPPORTED-INST`）。c11-emit：变参定义的声明/前向声明/定义以 `, ...` 结尾，带尾实参的外部调用原型只列固定参数并追加 `, ...`（切片 C），四个内建渲染为 clang `__builtin_va_start/va_end/va_copy/va_arg(*(__builtin_va_list *)vN, ...)`。验证：`TEST-ABI-CC-07`、`tests/c_varargs_calls.rs`、`tests/c_variadic_defs.rs`（12 项，含原生 clang 运行值对照与 `--deny-warnings`）、`tests/ir_va_builtins.rs`（10 项）、`tests/ir_varargs_signature.rs`、`tests/abi_cc07_varargs.rs`（03/05 翻转为接受）、`tests/c_variadic_prototypes.rs`。
- **ABI-CC-08**：入口：`I32Return` 导出必须是 `i32 @main(i32, ptr)` 或 `i32 @main()`；`UnitReturn` 导出为 `<ret> @utiny_user_main(...)` 加编译器生成的 `i32 @main()` 包装（`emit_dyn_call_dispatch.rs:248-269`）；`AnyScalarOrUnit` 语义 `UNKNOWN`（内置 profile 未使用）。违反 → `E-ABI-ENTRY-MISMATCH`。
- **ABI-CC-09**：禁止内联汇编、自定义帧、跨边界 `setjmp`/`longjmp`；`--safety-checks on` 的陷阱函数标记 `noreturn`/`cold`，且不得改变公开签名。
- **ABI-CC-10**：v1 不允许异常/panic 跨越边界；可静态判定的导出出口 → `E-ABI-UNWIND-UNSUPPORTED`。**已接入（P3.1aa，2026-12-08）**：模块 verify 对每个 `is_public && !is_hidden` 导出做 CFG handler 深度传播扫描（`crates/utiny-ir/src/v2/unwind_scan.rs`：`TryPush` 经异常边把提升后的深度带进 `catch_block`（handler 在 catch 体内仍活跃），`TryPop` 递减，块入口深度合并取 max（保守少报方向）），`ThrowAt`/`RethrowAt` 在 handler 深度 0 可达 → 拒绝（`verify_exports.rs::check_export_unwind_surface`）；链接面 `abi_boundary.rs::check_export_unwind` 保留同一规则，作为档案来源导出的纵深防御。编译器自身未匹配 catch 的 rethrow 尾在活跃 handler 内运行、静态不可判定，保持接受并留在 `TODO`（运行期守卫）路径，由测试钉住该保守缺口。验证：`TEST-ABI-CC-10`。
- **ABI-CC-11**：函数指针调用使用相同 CC；闭包（16 字节 `{fn,env}`）**不是**函数指针，不得转换为 `void (*)(...)`。
- **ABI-CC-12**：同一 IR 在 `--jobs 1` 与 `--jobs 4` 下发射的签名与属性必须逐字节一致（整程序与模块对象同规则）。门禁覆盖：`c11/0.3` 多模块工程的 `.ll` SHA-256、`--emit obj` 的 `.o` SHA-256、`nm -gU`/`nm -D --defined-only` 符号集合在两 jobs 下相等；`exports` 用 `BTreeMap` 保证 wrapper 发射顺序稳定，模块顺序按 `module_id` 规范排序。验证：`TEST-ABI-CC-12`。

目标签名形态（P3.1 必须发射成此形态，当前 `TODO`）：

```llvm
; C: int32_t f(int8_t a, _Bool b);
define i32 @f(i8 signext %a, i1 zeroext %b) { ... }

; C: struct S { int64_t a; int64_t b; int64_t c; };  struct S g(void);
define void @g(ptr sret(%struct.S) align 8 %out) { ... }
```

注：clang 另发 `noundef`、`dead_on_unwind`、`noalias`、`writable` 等不影响 ABI 的属性；上例只列 ABI 必需属性，比较器按 ABI-CC-02 忽略其余属性。

### 5.9 运行时归档与边界

| 归档 | 提供内容 | 跨语言可见性 |
|---|---|---|
| `libutiny_rt_core.a` | safety checks、`StdlibBuiltinOp`、陷阱 | 仅陷阱符号；内部结构不可见 |
| `libutiny_rt_go.a` | Slice/String/Map/Interface/Chan/Spawn/Defer/Panic | 仅 ABI 稳定入口（`utiny_string`/`utiny_slice`） |
| `libutiny_rt_poly.a` | Rc/RefCell/TryPush/ThrowAt/CleanupPush/DynValue/DetBigInt | utiny-only，不暴露给 C |

---

## 6. 符号修饰与链接可见性

### 6.1 导出名文法

- **ABI-SYM-01**：导出符号必须匹配 `[A-Za-z_][A-Za-z0-9_]{0,254}`；超长或非法 → `E-ABI-SYMBOL-INVALID`。
- 内部符号可含任意字节（`llvm_name` 以引号转义，`crates/utiny-backend/src/codegen/int_bits.rs:93-104`），但**不得**作为导出名。
- **已实现（P3.1m）**：文法常量与判定集中在 `crates/utiny-core/src/abi.rs:99-114`（`MAX_SYMBOL_LEN`、`is_valid_c_symbol`），链接期 `extern` 导入与模块导出共用同一函数；模块导出校验在 `crates/utiny-ir/src/v2/module/verified_module_ir_v2.rs:54-61`，只检查 `is_public && !is_hidden` 的导出，诊断 `stage = "link"`。

### 6.2 保留名

- **ABI-SYM-02**：前缀 `utiny_`、`utiny_rt_`、`llvm.` 保留给编译器/运行时；用户导出使用 → `E-ABI-SYMBOL-RESERVED`。编译器生成的 helper 使用 `utiny_` 前缀并默认 hidden（§6.4）。
- **已实现（P3.1m）**：`reserved_export_prefix`（`crates/utiny-core/src/abi.rs:116-126`）按最长前缀优先匹配 `utiny_rt_` → `utiny_` → `llvm.`；`is_public && !is_hidden` 的用户导出命中即报 `E-ABI-SYMBOL-RESERVED`（`verified_module_ir_v2.rs:44-53`）。helper 用 `ExportFunc::is_hidden = true` 声明（`crates/utiny-ir/src/v2/module/module_format_v1.rs:18`），stdlib 的 `utiny_isnan`/`utiny_isinf` 已按此标记（`crates/utiny-stdlib/src/c11_stdlib/build_libc_builtins_module_fn.rs:33,53`）；libc C 源里的 `utiny_print_int`/`utiny_sprintf_*`/`utiny_sscanf_d` 等 helper 在 `c11_stdlib_archive` 编译后统一标记 hidden；P3.1r 起改为 `hide_stdlib_surface`，把整个 libc-utiny 归档（含 `ceil`/`malloc`/`putchar` 等 libc 同名函数）的导出全部置 hidden（`crates/utiny-frontend-c/src/c11/stdlib_archive.rs`），理由见 §6.4。

### 6.3 符号修饰与各语言导出写法

| 语言 | 合法导出写法 | 说明 |
|---|---|---|
| C | 普通外部函数名 | 默认 external/default |
| C++ | `extern "C"` 函数 | 未加 `extern "C"` 的 `_Z...` 名字不构成 ABI；若仍出现在 IR → `E-ABI-SYMBOL-INVALID` |
| Rust | `#[no_mangle] pub extern "C"` | `repr(Rust)` 聚合不得按值越界（§7.4） |
| Go | cgo `//export Name` 或 utiny pragma（`TODO`） | Go 内部名（包路径/`·`）不是 ABI |
| Python | 生成的 C shim | 无 Python 对象 ABI（§12） |

- **ABI-SYM-03**：v1 **不采用** Itanium/Rust legacy mangle 作为跨语言契约。未显式标注 C 名的导出按 §15-DECISION-3 处理：选 A（推荐）则直接报 `E-ABI-SYMBOL-IMPLICIT`；选 B 则生成 `utiny_x_<sha256(module_id:name) 前 16 hex>` 并登记进 ABI manifest（`TODO`）。

### 6.4 可见性

- **hidden helper 与 C ABI 面（P3.1m/P3.1r）**：`is_hidden = true` 的导出不进入 `utiny_abi.h`（`crates/utiny-backend/src/abi_header/modules.rs:20`）、不进入 ABI manifest（`crates/utiny-backend/src/abi_manifest.rs:34`）、不生成导出 wrapper（`crates/utiny-backend/src/codegen/export_abi.rs:23,39`），只保留模块间链接名。旧口径「所有 public 导出都必须满足用户文法的保留前缀限制」就此作废：编译器 helper 需要 `utiny_` 前缀，若强制拒绝会打断 stdlib 归档。libc-utiny 支持代码（`libc.string`/`libc.ctype`/`libc.stdlib_core`/`libc.builtins`，含 `crates/utiny-stdlib/resources/libc_stdlib_core_src.c`）的全部导出由 `crates/utiny-frontend-c/src/c11/stdlib_archive.rs` 的 `hide_stdlib_surface` 在 verify 前统一标记 hidden——不只是保留前缀 helper，`ceil`/`malloc`/`putchar` 等 libc 同名函数也一律隐藏：整程序导出面（P3.1r）会把 public 导出包成 C ABI wrapper，而 `ceil` 等 utiny 层函数的体内调用的正是同名宿主符号，包装后会既重定义宿主声明又让内部调用递归到 wrapper（P3.1r 首次全量门禁的 `backend_spi_contract` 以 `invalid redefinition of function 'ceil'` 抓到）。整个归档隐藏后，header/manifest/wrapper 三面都不含标准库符号，与 `utiny abi header` 只基于用户模块的既有行为一致。该回归链由 P3.1m 全量的 `m6_cli` 与 P3.1r 全量的 `backend_spi_contract` 两次抓到。P3.1r 第二轮全量还暴露了同类问题的第二处归档：cpp20 的 `libcpp20-utiny` 归档（`crates/utiny-stdlib/src/cpp20_stdlib/cpp20_stdlib_archive_fn.rs`）由 `build_cpp20_builtins_module` 构造、不经过 frontend-c 的 `hide_stdlib_surface`，其 `putchar` 被整程序导出面包成 wrapper 后重定义宿主声明（`native_m3_go_poly_parallel` 的 `test_native_m3c_08_cpp_exceptions_raii`，clang `<stdin>:2124:13 invalid redefinition of function 'putchar'`）；修复方式是在该文件内新增同语义的 `hide_stdlib_surface`，对 `libcpp20-utiny` 的全部导出置 hidden。同一轮全量还暴露了第二类 hidden：minilang 的模块限定导出名（`util::double_with_bias`、`util::Vec2`）是**内部链接**，不是程序 C ABI 面，因此 `crates/utiny-frontend-minilang/src/check_lower/compile_module_fn/assembly.rs` 对不满足 C 文法的 canonical name 置 `is_hidden = true`；它们仍参与模块间链接，但不进 header/manifest/wrapper。
- **ABI-SYM-04**：导出符号可见性 `default`；其余用 ELF `.hidden` / Mach-O `private_extern`（保留 external linkage 以便跨模块静态链接，但不进动态符号表）。验证：`nm -gU`（darwin）或 `nm -D --defined-only`（linux）与 `utiny abi dump` 的导出集合完全一致；`TEST-ABI-SYM-04`。
- **已实现（P3.1n/P3.1r）**：可见性在独立模块对象（`emit_module`）与整程序 exports 路径（`emit_program` 且 `ProgramIrV2::exports` 非空）都施加；空导出整程序仍全部 default，避免既有无 exports 夹具与 oracle 腐化。整程序 wrapper 与可见性由 P3.1r 接入（`export_abi.rs` 的 `plan_program_export_wrappers`/`emit_program_export_wrappers`，内部定义改名 `<symbol>.utiny_internal`）。`Emitter::fn_visibility`（`crates/utiny-backend/src/codegen/emitter.rs:109-121`）对 `abi_module && name != "main" && !visible_export_symbols.contains(name)` 返回 `hidden `，`table_visibility` 对模块级 itable/idesc 常量返回 `private `；`plan_export_wrappers` 把每个将发 wrapper 的 public、非 hidden 导出登记进 `visible_export_symbols`（`export_abi.rs:21-30`），`emit_module` 在函数循环前置 `abi_module = true`（`emit_result.rs`）。函数定义点在 `emit_function.rs`、`emit_itables.rs`、`emit_dyn_call_dispatch.rs`、`fn_ref_name.rs`（含闭包 impl、`__imthunk`、`utiny_dyn_call_dispatch`、`utiny_iface_deep_eq`、`__eq_N`、spawn stub、`__gostart_N`）；wrapper 本身（`@<symbol>`）保持 default。`tests/abi_symbol_visibility.rs` 两项：IR 形状（wrapper default，`.utiny_internal`/private/hidden/内部 helper 均 hidden，hidden 导出不产 wrapper）与链接后 `nm` 集合等于 manifest。验证在链接后的 dylib/so 上做——对象级 `nm -gU` 仍会列出 hidden 定义，不能用于该断言。
- **ABI-SYM-05**：v1 允许的 linkage 仅 `external`/`internal`/`private`；禁止 `weak`、`linkonce`、COMDAT、`ifunc`。TLS 变量越边界 → `E-ABI-TYPE-UNSUPPORTED`（TLS ABI `UNKNOWN`，U-ABI-07）。
- **ABI-SYM-06**：同一声明面出现两个同名 public 导出（跨模块或同模块重复声明）→ `E-ABI-SYMBOL-COLLISION`，诊断必须带两侧源文件与 span。codegen 面（`emit_module`）在规划导出 wrapper 前执行同一检查（P3.1z）。验证：`TEST-ABI-SYM-06`。
- **已实现（P3.1s）**：冲突检查在 `crates/utiny-backend/src/abi_symbol_collision.rs` 的 `ensure_unique_public_exports`，由 `emit_abi_header`（单模块）、`emit_abi_header_for_modules` 与 `emit_abi_manifest` 在合并前调用；`is_public && !is_hidden` 才进入 C ABI 面，hidden/private 同名不冲突。span 来源是 `ExportFunc::source: Option<SourceSpan>`（`module_format_v1.rs`，serde 默认、`None` 跳过）：C 模组前端填声明 span，minilang 填函数名 span；编译器生成导出（cpp/stdlib helper 等）曾为 `None`（当时诊断的 `related` 只含可用的一侧或空，message 始终含两侧 module id；P3.1ab 起该口径作废）：P3.1ab 补齐 libc builtins（`utiny_isnan`/`utiny_isinf` 等）、cpp20 builtins 与 C++ 前端公开导出的定义 span，仅 `is_public:false` 的私有 helper 保持 `None`，`related` 在编译器生成符号上同样可得。旧口径作废：此前同名导出只在 header/manifest 合并处用 `windows(2)`/`insert` 以 `E-ABI-SYMBOL-INVALID` 报错且不带 span；现在统一为带 `related` 双 span 的 `E-ABI-SYMBOL-COLLISION`，并要求 IR 侧记录导出声明位置。P3.1z 补齐 codegen 面：`emit_module` 在 `plan_export_wrappers` 前调用同一 `ensure_unique_public_exports`（`crates/utiny-backend/src/codegen/emit_result.rs:98-102`）——此前同模块同名双导出会被 `plan_export_wrappers` 静默发成两个同名 `<symbol>.utiny_internal` 定义与两个同名 wrapper（非法 LLVM IR、无诊断）。

### 6.5 外部符号与 manifest

- **ABI-SYM-07**：`extern` 导入符号名精确匹配（不做平台下划线补丁；macOS 的 `_` 前缀由汇编器层处理，不出现在 IR/符号表面）。被导入符号在定义产物中必须 `default` 可见，否则 `E-ABI-SYMBOL-NOT-EXPORTED`。v1 不支持 ELF symbol version（`foo@GLIBC_2.2.5`）与 weak import（`UNKNOWN`）。
- **ABI-SYM-08**：`cdylib` 导出使用平台默认可见性；Windows `.def`/`dllexport` 非目标（§12）。
- **ABI-SYM-09**：ABI manifest 是符号名、签名、`layout_digest` 的**唯一事实源**；`utiny abi dump [--out PATH]`（P3.1h 已实现）输出确定 JSON（`abi`/`abi_version`/`symbols`，符号按名排序，`params`/`results` 用 §7 规范键，`layout_digest = sha256("utiny.abi.v1|params|results")`），供 `nm` 差分与 `-L`/`-l` 解析使用。

---

## 7. 跨语言边界检查

### 7.1 签名

- **BOUND-01**：每个跨模块 import 与导出比对参数/结果个数、规范化类型键（`TypeKind` 递归规范化，`NominalId` 按 §7.2）、`layout_digest`、CC 属性集；全等才通过。仅 `Pointer` 的 `const`/`mut` 可不同。失败报 `E-ABI-SIGNATURE-MISMATCH`（跨语言）或既有 `E-LINK-SIGNATURE-MISMATCH`（同语言），诊断必须同时携带 importer 与 exporter 的源码 span。
- **已实现（P3.1t）**：链接器在 `crates/utiny-ir/src/v2/linker/imports.rs` 解析 import 时比对两侧规范化签名（`canonical_sig_key`）。签名完全相等、或只有 opaque 句柄/匿名聚合可 `needs_cast` 的既有路径不变；新增 `pointer_qualifier_compat`（`type_compat.rs`）允许仅 `Pointer` 的 `is_const` 不同（`target`、`allow_arithmetic`、`volatile`/`restrict`/`atomic` 必须相同），命中后调用点插 `PtrToPtr` 转换。其余不匹配按 `layout_compat::signature_layout_only_mismatch` 分两类：纯布局差异（同名结构/联合字段类型相同但 `(offset,size,align)` 不同）→ `E-ABI-LAYOUT-MISMATCH`；跨语言（`language_profile` 不同）→ `E-ABI-SIGNATURE-MISMATCH`；同语言 → 既有 `E-LINK-SIGNATURE-MISMATCH`。三类诊断的 primary 都是 importer 声明 span，exporter `ExportFunc::source` 可用时追加一条 `related`（label「definition of <symbol> exported here」）；不可用时 message 仍含两侧 module id。exporter 的 `language_profile`/`module_id`/`source` 由 `GlobalExport` 携带（`symbols.rs`）。`E-ABI-SIGNATURE-MISMATCH` 与 `E-ABI-LAYOUT-MISMATCH` 的 ExplainRule 在 `crates/utiny-driver/src/diagnostics/abi.rs`。验证：`TEST-ABI-BOUND-01`。

### 7.2 布局与名义类型

- **BOUND-02**：by-value 聚合额外要求逐字段 `(offset, size, align, scalar class)` 相等，不仅 `layout_digest` 相等。
- **已实现（P3.1t）**：`layout_compat::layout_only_mismatch` 递归比较 `Struct`/`Union`：名义名必须相同、字段名与 bitfield 相同、字段类型相同或递归布局等价，且 `(size, align, field offset)` 至少一处不同；`Array` 与非聚合类型不参与布局分类（会落到签名/链接错误码）。该分类只用于选择诊断码，不放松链接条件：布局不等仍必须链接失败。
- **BOUND-03**：`NominalId{profile,file,name,def_digest}` 是 profile 本地身份，**不跨语言可移植**；跨语言类型必须在共享 ABI 类型块（`utiny_abi.h` 或 manifest `types`）中以稳定名声明；否则 `E-ABI-NOMINAL-MISMATCH`。
- **BOUND-04**：C++ 非 POD（虚函数/用户构造析构/引用成员/继承）与 Rust `repr(Rust)` 聚合不得按值越界；静态判定报 `W-ABI-UNSTABLE-LAYOUT`（默认警告，`--deny-warnings` 下为错误），且「按值」形态直接 `E-ABI-TYPE-UNSUPPORTED`（v1 只允许指针）。

### 7.3 生命周期

- **BOUND-05**：借用指针（无 `own` 标注）只在调用期间有效；被调用方不得存储、返回或在调用返回后使用。
- **BOUND-06**：返回指向栈/临时对象的指针 → `E-ABI-LIFETIME-ESCAPE`（check 阶段）。
- **已实现（P3.1v）**：模块验证期新增 `verify/abi_lifetime/`（`mod.rs` 数据流、`trace.rs` 逐指令值溯源、`errors.rs` 诊断）——对每个 `is_public && !is_hidden` 导出重放已验证块，栈槽与局部变量携带 `Origin`（`Stack`/`UtinyHeap`/`Malloc`/未知）；`StackAllocAt` 产生 `Stack`，经 `StoreLocal`/`LoadLocal`、`PtrAddAt`、`FieldPtr`、`WrapNamed`/`UnwrapNamed` 传播；跨块按前驱合并（仅两侧相同才保留），`Return` 的任一结果值为 `Stack` 即报错，诊断锚点 `link:abi:lifetime:<symbol>:<result>`。仅检查本函数栈：被调内部函数返回其自身栈指针不在本检查范围（调用结果按未知处理）。
- **BOUND-07**：`String`/`Slice` 是借用视图；不隐含所有权转移。

### 7.4 所有权

- **BOUND-08**：`own` 标注表示所有权转移（注解语法 `TODO`，随 DECISION-3 一并拍板）；接收方必须用同一分配器释放，否则运行期 `E-ABI-OWNERSHIP-VIOLATION`（`TODO` 运行期守卫）。
- **BOUND-09**：分配器纪律：`libutiny_rt_*` 分配的内存只能由同一运行时释放；`malloc` 分配只能由 `free` 释放；静态可知的混用 → `E-ABI-OWNERSHIP-VIOLATION`。
- **已实现（P3.1v）**：同一遍值溯源静态检查两类混用：`HeapFreeAt` 收到 `Malloc` 来源 → 报「utiny-runtime free」；`CallExtern` 符号 `free` 收到 `UtinyHeap` 来源 → 报「C free」。`malloc`/`calloc`/`realloc`/`aligned_alloc`/`strdup` 产生 `Malloc`，`utiny_rt_*`（名含 alloc/new）与 `utiny_alloc*` 产生 `UtinyHeap`，诊断锚点 `link:abi:ownership:<symbol>`。未建模的释放路径（其他运行时释放函数、经内部函数间接释放）不在此检查范围。
- **BOUND-10**：`Map`/`Chan`/`Interface`/`Closure`/`DynValue`/`Rc`/`RefCell` 句柄不得进入非 utiny 代码 → `E-ABI-HANDLE-ESCAPE`。
- **已实现（P3.1u）**：模块验证期（`verify_module_ir_v2`）对每个 `is_public && !is_hidden` 导出调用 `module/verify_exports.rs::check_export_surface`，顺序为符号名（ABI-SYM-01/02，保留前缀先于文法）→ 多值结果（`E-ABI-TYPE-UNSUPPORTED`，ABI-CC-06）→ 参数/结果句柄逃逸（`E-ABI-HANDLE-ESCAPE`，ABI-BOUND-10）→ TaggedEnum 按值（`E-ABI-TYPE-UNSUPPORTED`，ABI-LAYOUT-07）→ Slice 按值（`E-ABI-TYPE-UNSUPPORTED`，SLICE-02）→ over-aligned 按值（`E-ABI-TYPE-UNSUPPORTED`，ABI-LAYOUT-05）。类型谓词集中到 `types/abi_surface.rs`（`handle_escape`/`slice_by_value`/`tagged_by_value`，visited 集合防递归），链接期 `linker/abi_boundary.rs` 复用同一组谓词，导入/导出两侧判定不再各写一份。指针到句柄仍按逃逸拒绝（与导入侧一致：指针目标在对方内存里仍是句柄）；指针到标量、按值 `String`、hidden 与 private 导出豁免。验证：`TEST-ABI-EXPORT-SURFACE`（`tests/abi_export_surface.rs` 八项）。
- **BOUND-11**：见 SLICE-01/SLICE-02（Go cap 规则）。
- **BOUND-12**：C `char *`（NUL 终止）与 utiny `String`（长度定界）禁止隐式互转；跨语言必须显式 shim（`TODO`）或 `E-ABI-TYPE-UNSUPPORTED`。

### 7.5 混编工作区清单（schema v2）

已实现（P3.2a）：`manifest_loader.rs::load_manifest_file` 解析后按 `schema_version` 分派，v1 分支（`load_v1`）保持原有 `deny_unknown_fields` 单 profile 行为；`schema_version: 2` 交由 `manifest_v2.rs::load_v2` 解析——`target: native` 必须带属 §3.2 的 `target_triple`，`abi` 缺省 `utiny.abi.v1`，模块级 `target_triple`/`abi` 覆盖必须等于工作区值（否则 `E-ABI-IDENT-MISMATCH`），`entries`/`exports`/`imports` 允许逐模块声明。`capture_workspace_fn.rs` 逐模块解析 profile 并做 profile/target pair 校验，header 扩展名取所有模块 profile 的并集，模块快照与快照哈希都携带 `language_profile`。v1 清单出现混合 `modules[].language_profile` 或 v2 专属字段（`target_triple`/`abi`/`exports`/`imports`）→ `E-ABI-VERSION-MISSING`（stage `module_load`）；`schema_version` 非 1/2 同样报该码。下列 JSON 为 v2 形状示例：

```json
{
  "schema_version": 2,
  "abi": "utiny.abi.v1",
  "target": "native",
  "target_triple": "aarch64-apple-darwin",
  "modules": [
    {
      "name": "math",
      "language_profile": "c11/0.3",
      "files": ["c/scale.c"],
      "exports": ["utiny_c_scale"]
    },
    {
      "name": "app",
      "language_profile": "go1.27/0.4",
      "files": ["go/main.go"],
      "imports": [{ "symbol": "utiny_c_scale", "module": "math" }]
    }
  ]
}
```

- **BOUND-13**：v1 清单（无 `schema_version`、单 `language_profile`）必须保持字节级行为兼容：`deny_unknown_fields` 不得放宽，v2 字段仅在 `schema_version: 2` 下合法。验证：`TEST-ABI-MANIFEST-01`。
- **已实现（P3.2a）**：v1 分支保留 `ProjectInput{workspace: None}` 与既有 capture 路径；`test_abi_manifest_01` 验证 v1 单 profile 在 capture 后仍得到 `c11/0.2` 模块，`test_abi_manifest_03` 验证 v1 出现 `target_triple`/`abi` 即报 `E-ABI-VERSION-MISSING`。
- **BOUND-14**：v1 单语言清单缺省 `abi = "utiny.abi.v1"` 且不产生跨语言边界；若出现不同 `modules[].language_profile` 而清单仍为 v1 → `project_config` 阶段 `E-ABI-VERSION-MISSING`（引导升级 v2）。
- **已实现（P3.2a）**：`load_v1` 先比对混合 profile、再检查 v2 专属字段，两处都返回 `E-ABI-VERSION-MISSING`（message 指向 `schema_version 2`，help 说明每模块必须有显式 `language_profile`）；v2 的 `abi` 缺省 `utiny.abi.v1`。`test_abi_manifest_02` 覆盖混合 profile，`test_abi_manifest_03` 覆盖 v2 专属字段。
- **BOUND-15**：同一工作区所有模块共享同一 `target_triple` 与 `abi_id`；模块级覆盖 → `E-ABI-IDENT-MISMATCH`。
- **已实现（P3.2a）**：`load_v2` 对模块级 `target_triple`/`abi` 逐项比对工作区值，不等即报 `E-ABI-IDENT-MISMATCH`（stage `link`，help 引 ABI-BOUND-15）；模块级 triple 还需在 `SUPPORTED_TARGET_TRIPLES` 内。`test_abi_manifest_06` 覆盖两条覆盖路径。
- **BOUND-16**：v2 工作区的每个模块 SHALL 由其声明的 `language_profile` 前端编译；只有 `compilation_mode() == ModularV2` 的 profile 能参与混编，其余（`WholeProject`/`WholeProjectV2`）→ `E-ABI-MIXED-UNSUPPORTED`（stage `module_load`），不得静默地由一个前端编译全部文件。
- **已实现（P3.2b）**：`crates/utiny-driver/src/parallel/mixed.rs` 的 `compile_mixed_modular_v2_parallel` 按解析后的 profile 分组：空 `language_profile` 继承入口 profile，其余各自取 `FrontendRegistry` 中对应前端并校验 `compilation_mode() == ModularV2`；每组用过滤后的文件子快照调用既有 `compile_modular_v2_parallel`（PerFile/PerModule 只看到自己的文件），合并后按 `module_id` 排序以保证 `--jobs` 确定性；stdlib 归档取入口与各模块 profile 的并集、按 `(name, archive_digest)` 去重。任一组失败即返回空模块集与 `E-ABI-MIXED-UNSUPPORTED`（非模块化）或 `E-PROJECT-UNKNOWN-PROFILE`（未知 profile）。`examples/abi-cpp-c`（C11 入口 + C++20 `extern "C"` 模块）在 VM 与 native 两路都可构建运行；`tests/abi_mixed_cpp_c.rs` 另以 C11+C23 的 `constexpr` 模块证明逐模块前端分派（C11 前端会拒绝 `constexpr`）。验证：`TEST-ABI-MIXED-CPP-C`。
- **边界（P3.2b）**：`go0/go1.*`、`rust2024/0.1` 仍是 `WholeProject`/`WholeProjectV2` 前端，C+Go 与 Rust+C 混编继续报 `E-ABI-MIXED-UNSUPPORTED`；`minilang/0.1` 虽是 `ModularV2`，但其非 `main` 函数的 canonical name 为 `module::fn`，不满足 §6.1 符号文法而落在 `is_hidden` 导出面之外，因此暂时不能作为 C ABI 提供方（模块间 IR 链接不受影响）。

---

## 8. 版本与兼容规则

- **ABI-VER-01**：`abi_version` 仅接受 `1.0`；任何布局/CC 语义变更升为 `utiny.abi.v2`，不做 minor 漂移。
- **ABI-VER-02**：即使 `abi_id` 相同，`layout_digest` 不等也拒绝（纵深防御）。
- **ABI-VER-03**：兼容判定以 §8.2 矩阵为准；矩阵外的新变更默认**不兼容**，需评审后补行。
- **ABI-VER-04**：旧工具链产物缺少 ABI 记录 → `E-ABI-VERSION-MISSING`（`module_load` 阶段）。
- **ABI-VER-05**：`.utmod` 模块头新增 `abi_id`/`abi_version`/`abi_digest`（`TODO`）；缺失字段视为 `utiny.abi.v0`，链接期拒绝。
- **ABI-VER-06**：v1 无运行期协商、无 ELF symbol version、不支持同一二进制混链 v1 与 v2 模块。
- **ABI-VER-07**：规则从 `TODO` 转为强制必须随工具链 minor 发布并在 §16 变更记录登记；删除或收紧视为不兼容变更，走 v2 加至少一个 minor 的 `W-ABI-DEPRECATED` 过渡期。
- **已实现（P3.1w，ABI-VER-01/02/04/05）**：`.utmod`/`.utlib` 解码一律走 `decode_and_verify`（先 ABI 记录、再归档摘要、再逐模块 `verify_module_ir_v2`）；`.utmod` 与 `.utlib` 的 ABI 记录缺失/版本不符/摘要篡改分别报 `E-ABI-VERSION-MISSING`、`E-ABI-VERSION-MISMATCH`，成员模块身份篡改报同一码。链接器在解析 import 时若符号只匹配到 `is_public=false` 的定义，报 `E-ABI-SYMBOL-NOT-EXPORTED`（ABI-SYM-07，诊断带私有定义行 span）；同一符号多个 default 导出仍报 `E-LINK-DUPLICATE-SYMBOL`，message 追加 `ABI-VER-08`（v1 无函数重载）。§8.2 矩阵由 `tests/abi_ver_matrix.rs` 十一项逐行覆盖，布局分类中 Struct 的字段偏移按字段名比较（字段重排即使偏移多重集不变也判 `E-ABI-LAYOUT-MISMATCH`）。P3.1y 补 ABI-VER-03/06/07 的链接面与规则文本：链接器同名 `Struct`/`TaggedEnum` 去重改为比较字段/载荷类型（`linker/type_compat.rs` 的 `struct_fields_unify`/`tagged_variants_unify`），同名同布局但标量类不同的类型不再被静默统一，落同语言 `E-LINK-SIGNATURE-MISMATCH` 且 message/help 带 `ABI-VER-03` 锚；VER-06 的运行前拒绝（工作区/模块 `abi` 不等 → `E-ABI-IDENT-MISMATCH`、`abi_version` 不等 → `E-ABI-VERSION-MISMATCH`、data model 版本校验）与 VER-07 的 `W-ABI-DEPRECATED` 过渡期规则文本已在 P3.1w/P3.1x 落地。

### 8.2 兼容矩阵

| 变更 | 判定 | 依据 | 测试 |
|---|---|---|---|
| 新增导出符号 | 兼容 | 不改变既有布局/签名 | `TEST-ABI-VER-01` |
| 删除导出符号 | 不兼容 | `E-ABI-SYMBOL-NOT-EXPORTED` | `TEST-ABI-VER-02` |
| by-value struct 增字段 | 不兼容 | `layout_digest` 变化 | `TEST-ABI-VER-03` |
| 仅经指针使用的 struct 增字段 | 兼容，需 opaque 标注 | 布局不被观察；标注 `TODO` | `TEST-ABI-VER-04` |
| 字段重排 | 不兼容 | offset 变化 | `TEST-ABI-VER-05` |
| 位宽/符号改变 | 不兼容 | 标量类变化 | `TEST-ABI-VER-06` |
| enum 增变体 | v1 保守判不兼容 | 穷尽匹配风险 | `TEST-ABI-VER-07` |
| 函数重载 | 禁止 | C ABI 无重载 | `TEST-ABI-VER-08` |
| `const` ↔ `mut` 指针 | ABI 兼容、源码不兼容 | qualifiers 不入 ABI | `TEST-ABI-VER-09` |
| 函数改名 | 不兼容 | 符号变化 | `TEST-ABI-VER-10` |
| 改变 sret 阈值 | 不兼容 | CC 变化 | `TEST-ABI-VER-11` |

以上十一行由 `tests/abi_ver_matrix.rs` 每行一个 fixture 锁定（P3.1w，11 项全绿）；P3.1y 另以测试 12/13 锁定矩阵外默认不兼容（同名 struct 字段 i64→f64 标量类翻转、同名 tagged enum 载荷翻转——后者经指针字段过 C 边界），均报 `E-LINK-SIGNATURE-MISMATCH` 且 message 含 `ABI-VER-03` 锚，共 13 项全绿；「仅经指针使用的 struct 增字段」当前按指针 opaque 句柄兼容处理，显式的 opaque 标注语法仍为 `TODO`。

---

## 9. 诊断码表

阶段取值与既有规格一致：`project_config`、`module_load`、`check`、`codegen`、`link`。所有 `E-ABI-*` 默认 error；`W-ABI-*` 默认 warning，`--deny-warnings` 下升为 error。

| 诊断码 | 默认级别 | `--deny-warnings` | 阶段 | 触发条件 |
|---|---|---|---|---|
| `E-ABI-TARGET-UNSUPPORTED` | error | — | `project_config` | target_triple 不在 §3.2 已支持行 |
| `E-ABI-IDENT-MISMATCH` | error | — | `link` | abi_id/cc_id/endianness/pointer_width 不一致 |
| `E-ABI-VERSION-MISMATCH` | error | — | `module_load`/`link` | abi_version 主次版本不一致，或 abi_digest 与重算值不一致（ABI-VER-01/02） |
| `E-ABI-VERSION-MISSING` | error | — | `module_load` | `.utmod`/`.utlib` 头或工作区清单缺 ABI 记录（ABI-VER-04、BOUND-13） |
| `E-ABI-MIXED-UNSUPPORTED` | error | — | `module_load` | v2 混编工作区里的模块 profile 不是 `ModularV2`（ABI-BOUND-16） |
| `E-ABI-LAYOUT-MISMATCH` | error | — | `check`/`link` | layout_digest 或逐字段布局不一致 |
| `E-ABI-SIGNATURE-MISMATCH` | error | — | `check`/`link` | 跨语言参数/结果/属性不匹配 |
| `E-ABI-NOMINAL-MISMATCH` | error | — | `check` | 跨语言名义类型未在共享类型块声明 |
| `E-ABI-CC-MISMATCH` | error | — | `link` | 两侧调用约定属性集合不同 |
| `E-ABI-CC-ATTRIBUTE-MISSING` | error | — | `codegen` | <32 位整数缺 signext/zeroext，或 sret/byval 缺失 |
| `E-ABI-CC-UNSUPPORTED` | error | — | `check`/`codegen` | 当前无法表达的 CC/头文件形态（sret/byval 已于 P3.1e 实现；剩余如按值聚合的 C 侧结构定义） |
| `E-ABI-HEADER-UNSUPPORTED` | error | — | `project_config` | profile 以整程序编译、无逐模块导出表，无法生成 `utiny_abi.h` |
| `E-ABI-MANIFEST-UNSUPPORTED` | error | — | `project_config` | profile 以整程序编译、无逐模块导出表，无法生成 ABI manifest |
| `E-ABI-ENTRY-MISMATCH` | error | — | `check` | 入口签名与 EntrySignaturePolicy 不符 |
| `E-ABI-TYPE-UNSUPPORTED` | error | — | `check` | 类型不许跨边界（long double、TaggedEnum 按值、over-aligned 按值、TLS、句柄等） |
| `E-ABI-HANDLE-ESCAPE` | error | — | `check` | utiny 运行时句柄进入非 utiny 边界 |
| `E-ABI-SYMBOL-INVALID` | error | — | `codegen`/`link` | 导出名不满足 §6.1 文法 |
| `E-ABI-SYMBOL-RESERVED` | error | — | `codegen` | 导出名使用保留前缀 |
| `E-ABI-SYMBOL-COLLISION` | error | — | `link` | 两模块导出同名符号 |
| `E-ABI-SYMBOL-NOT-EXPORTED` | error | — | `link` | import 指向的符号只匹配到非 public 定义（ABI-SYM-07） |
| `E-ABI-SYMBOL-IMPLICIT` | error | — | `check` | 未显式 C 名的导出（仅 DECISION-3 选严格模式时启用） |
| `E-ABI-OWNERSHIP-VIOLATION` | error | — | `check`（静态）/运行期 | 分配器混用或 own 转移违约 |
| `E-ABI-LIFETIME-ESCAPE` | error | — | `check` | 借用指针/栈对象引用逃逸调用期 |
| `E-ABI-VARARGS-UNSUPPORTED` | error | — | `link`（lowering 期） | 变参聚合尾实参，或聚合类型的 `__builtin_va_arg`（ABI-CC-07） |
| `E-ABI-UNWIND-UNSUPPORTED` | error | — | `link` | 异常/panic/longjmp 可静态判定为跨导出边界（ABI-CC-10） |
| `E-ABI-SLICE-CAP` | error | — | `check` | 跨非 Go 边界时 `cap != len` |
| `W-ABI-UNSTABLE-LAYOUT` | warning | error | `check` | 非 POD/repr(Rust) 聚合参与边界 |
| `W-ABI-IMPLICIT-CONVERSION` | warning | error | `check` | C 字符串与 utiny String 隐式适配 |
| `W-ABI-DEPRECATED` | warning | error | 任意 | 使用过渡期内的旧 ABI 形态 |

质量要求：§9 每个码在 `--explain` 中必须有正例、反例与修复建议；ExplainRegistry 覆盖率 100%（`TEST-ABI-EXPLAIN`）。

---

## 10. 验证断言与测试矩阵

| 规则 | 可执行断言 | 测试 ID | 状态 |
|---|---|---|---|
| ABI-LAYOUT-01/02/03 | 生成含 `_Static_assert(sizeof(struct X) == N, "")` 的 C 头，`clang -std=c11 -fsyntax-only` 通过；utiny 侧对 `type_table` 断言同值；两目标各跑 | `TEST-ABI-LAYOUT-01` | 已实现（P3.1g，`tests/abi_layout_conformance.rs`；clang 21 两目标差分通过，2026-12-08） |
| ABI-LAYOUT-05 | 构造 over-aligned 结构按值导出/导入，期望 `E-ABI-TYPE-UNSUPPORTED`；指针与 hidden helper 豁免 | `TEST-ABI-LAYOUT-05` | 已实现（P3.1o，`tests/abi_layout05_overaligned.rs`；导出/导入各 2 个负例 + 2 个豁免正例，红 4/6 → 绿 6/6，2026-12-08） |
| ABI-LAYOUT-08 | 同 IR 两次 `utiny abi header --out`，两次 SHA-256 相等 | `TEST-ABI-LAYOUT-08` | 已实现（P3.1f，`tests/abi_header_cli.rs`） |
| ABI-CC-02 | `clang -S -emit-llvm -O0` 与 utiny 发射的 `declare`/call site 比较 ABI 必需属性集合（忽略 `noundef` 等 ABI 中性属性）；边界为 extern（`utiny.abi.v1` 生效处） | `TEST-ABI-CC-02` | 已实现（P3.1i，`tests/abi_cc_differential.rs`；两目标与 clang 21 差分相等，含变异自检，2026-12-08） |
| ABI-CC-03 | 小整型类聚合按实测寄存器类强转：clang 编译的 provider 与 utiny consumer 互调 11 个 1..16 字节结构；两目标 `--emit llvm-ir` 的 declare/call 形状与 clang 一致；含浮点字段聚合按值拒绝 `E-ABI-CC-UNSUPPORTED` | `TEST-ABI-CC-03` | 已实现（P3.1j，`tests/native_p31j_abi_coerce.rs`；clang 21.0.0 两目标基线，2026-12-08） |
| ABI-CC-05 | 导出 24 字节结构返回，检查 `sret` 属性、caller 分配与对齐；与 clang 产物互调 | `TEST-ABI-CC-05` | 已实现（P3.1l，`tests/abi_export_cc05.rs`；两目标导出形状 + clang 链接运行；整程序 exports wrapper 由 P3.1r 覆盖；P3.1ac 补导出方向变体：≤8B 聚合（SysV 参数宽度=返回宽度、AAPCS 参数一律 i64）、不对称 9..16B（SysV `{ i64, iN }`/AAPCS `[2 x i64]`）、标量 signext/zeroext 与 host 真实互调往返，共 6 项，2026-12-08） |
| ABI-CC-07 | 变参调用受支持（W12-A，2026-12-19 用户裁决）：外部/直接/函数指针变参调用与缺省实参提升的 IR 形状、聚合尾实参先于下降被拒、无尾实参保持定长指令；变参定义（W13-A，2026-12-20）经 `__builtin_va_list`（24 字节/8 对齐）、四个 C11 7.16 内建与 `MarkVariadic`/`VaStart`/`VaEnd`/`VaCopy`/`VaArg` 下降，原生 c11-emit 运行值对照通过，VM 报 `E-UNSUPPORTED-FEATURE`、llvm-ir 报 `E-NATIVE-UNSUPPORTED-INST` | `TEST-ABI-CC-07` | 已实现（W12-A 调用 + W13-A 定义：`tests/c_varargs_calls.rs` 8 项、`tests/c_variadic_defs.rs` 12 项、`tests/ir_va_builtins.rs` 10 项、`tests/abi_cc07_varargs.rs` 5 项（01/02/03/05 翻转为接受）、`tests/ir_varargs_signature.rs`、`tests/c_variadic_prototypes.rs`） |
| ABI-CC-10 | 导出函数体含 handler 深度 0 可达的 `ThrowAt`/`RethrowAt` → `E-ABI-UNWIND-UNSUPPORTED`（模块 verify 拒绝）；try/catch 包裹的导出、仅内部 throw + 干净导出、未匹配 catch rethrow 尾均不误报；无导出的内部 throw 程序正常链接 | `TEST-ABI-CC-10` | 已实现（P3.1aa，`tests/abi_cc10_unwind.rs`；6 项，红 4/6 → 绿 6/6，2026-12-08） |
| ABI-CC-12 | 同 IR `--jobs 1` 与 `--jobs 4` 的 `.ll` 与 `.o` 符号表 SHA-256 相等；两目标各跑，`.o` 含 `abi_export_*` C ABI 符号，且不含 libc-utiny 运行时符号（`ceil`/`pow`/`malloc`/`putchar`/`puts` 无 wrapper、无导出） | `TEST-ABI-CC-12` | 已实现（P3.1r，`tests/abi_cc12_parallel_determinism.rs`；2 项，红 0/2 → 绿 2/2，2026-12-08；负向断言在 `backend_spi_contract` 的 `ceil` 重定义回归后追加） |
| ABI-SYM-01/02 | 非法名/保留前缀导出，期望 `E-ABI-SYMBOL-INVALID`/`E-ABI-SYMBOL-RESERVED`；hidden helper 与 private 导出豁免；hidden 不进 header/manifest | `TEST-ABI-SYM-01` | 已实现（P3.1m，`tests/abi_symbol_names.rs`；5 项，红 3/5 → 绿 5/5） |
| ABI-SYM-04 | `nm -gU`（darwin）或 `nm -D --defined-only`（linux）导出集合与 `utiny abi dump` 完全相等；非导出定义在模块对象里为 hidden，模块级常量表为 private | `TEST-ABI-SYM-04` | 已实现（P3.1n，`tests/abi_symbol_visibility.rs`；2 项，红 0/2 → 绿 2/2） |
| ABI-SYM-09 | `utiny abi dump` 的 `symbols` 按名排序、`params`/`results` 为规范键、`layout_digest` 前缀 `sha256:`；同 IR 两次 stdout/`--out` 字节相等 | `TEST-ABI-SYM-09` | 已实现（P3.1h，`tests/abi_manifest.rs`、`tests/abi_dump_cli.rs`） |
| ABI-SYM-06 | 两模块或同模块同名导出，期望 `E-ABI-SYMBOL-COLLISION` 且 JSON 诊断含两个 span；`emit_module` codegen 面同样拒绝（`tests/abi_sym06_codegen.rs` 3 项，红 2/3 → 绿 3/3） | `TEST-ABI-SYM-06` | 已实现（P3.1s + P3.1z） |
| BOUND-01/02 | 构造签名/布局不等对，期望对应 `E-ABI-*` 且诊断有 importer/exporter 两侧 span | `TEST-ABI-BOUND-01` | 已实现（P3.1t，`tests/abi_bound_01.rs`；6 项：跨语言双 span、同语言 exporter span、纯布局分类、pointer const/mut 允许、跨语言相同签名通过、exporter 无 span 时保留两 module id；红 3/6 → 绿 6/6，2026-12-08） |
| BOUND-13/14/15 | v1 单 profile 路径字节不变；v1 混合 profile 或 v2 专属字段 → `E-ABI-VERSION-MISSING`；v2 混编清单加载并逐模块保留 profile、header 取并集；模块级 `target_triple`/`abi` 覆盖 → `E-ABI-IDENT-MISMATCH` | `TEST-ABI-MANIFEST-01` | 已实现（P3.2a，`tests/abi_manifest_v2.rs`；6 项，红 3/6 → 绿 6/6，2026-12-08；v1 行为由既有 manifest 测试与全量套件兜底） |
| BOUND-16 | v2 混编工作区逐模块前端分派：C11 入口 + C++20 `extern "C"` 模块 native 构建并运行；C11+C23 的 `constexpr` 模块证明不是单一前端编译全部文件；非 `ModularV2` profile → `E-ABI-MIXED-UNSUPPORTED`；`--jobs 1/4` 的 `.ll` 字节相等 | `TEST-ABI-MIXED-CPP-C` | 已实现（P3.2b，`tests/abi_mixed_cpp_c.rs`；4 项，红 0/4 → 绿 4/4；`examples/abi-cpp-c` 可 `check`/VM `build`/native `build` 并运行，2026-12-08） |
| 导出面（ABI-BOUND-10/SLICE-02/ABI-LAYOUT-07/ABI-CC-06/ABI-LAYOUT-05） | 构造含 Map/Chan/Closure 参数或结果、Slice/TaggedEnum 按值、多值结果、over-aligned 按值的 public 导出，模块验证期报对应码；指针到标量与 String 按值、hidden/private 导出保持通过 | `TEST-ABI-EXPORT-SURFACE` | 已实现（P3.1u，`tests/abi_export_surface.rs`；8 项，红 1/8 → 绿 8/8，2026-12-08） |
| BOUND-06/09/10 | 借用逃逸、分配器混用、句柄外泄负例，期望对应 `E-ABI-*` | `TEST-ABI-BOUND-NEG` | 已实现（BOUND-06/09 值溯源，P3.1v，`tests/abi_bound_neg.rs` 八项；BOUND-10 导出方向 P3.1u，`tests/abi_export_surface.rs`；BOUND-10 导入方向 `tests/abi_boundary.rs`） |
| ABI-VER-01..07 | §8.2 矩阵每行一个 fixture，断言接受/拒绝与诊断码；`.utmod`/`.utlib` ABI 记录往返与缺失/版本/摘要/成员篡改拒绝 | `TEST-ABI-VER-MATRIX` | 已实现（P3.1w `tests/abi_ver_matrix.rs` 11 项 + P3.1y 增至 13 项（测试 12/13 矩阵外默认不兼容）+ `tests/abi_version_record.rs` 8 项全绿；红态为临时短路 `check_abi_record` 与布局分类（P3.1w，6/8 与 3/11 失败）及同名 struct 类翻转被静默链接（P3.1y，11 passed/1 failed），2026-12-08） |
| §9 全部码 | 每码一个正例与一个反例，`--explain <code>` 输出与快照一致 | `TEST-ABI-EXPLAIN` | 已实现（P3.1x，`tests/abi_explain_matrix.rs`；3 项：29 码 `(code,category,stage)` 快照逐码命中且示例三段齐全、注册与渲染确定性、CLI stdout 与 `render_human()` 字节相等（含跨进程确定性）；红 0/3（10 个 §9 规划码未注册）→ 绿 3/3，2026-12-08；规划码经 `diagnostics/abi_planned.rs` 先行注册，发射器落地时收紧为精确示例） |
| §11 三工程 | 双目标构建 + 运行 + `nm` 断言 | `TEST-ABI-MIXED-*` | 部分实现：C+++C（P3.2b，`tests/abi_mixed_cpp_c.rs` + `examples/abi-cpp-c`）可构建运行；C+Go 与 Rust+C 仍 `TODO`（Go/Rust 前端为整程序模式，ABI-BOUND-16） |

测试文件（P3.1/P3.2 交付；已建者逐项标注，其余为计划）：

- `tests/abi_header.rs` 已建（P3.1c）
- `tests/abi_manifest.rs` 已建（P3.1h）
- `tests/abi_symbol_names.rs` 已建（P3.1m）
- `tests/abi_cc07_varargs.rs` 已建（P3.1q）
- `tests/abi_bound_01.rs` 已建（P3.1t）
- `tests/abi_manifest_v2.rs` 已建（P3.2a）
- `tests/abi_mixed_cpp_c.rs` 已建（P3.2b）
- `tests/abi_version_record.rs` 已建（P3.1w）
- `tests/abi_ver_matrix.rs` 已建（P3.1w）
- `tests/abi_export_surface.rs` 已建（P3.1u）
- `tests/abi_dump_cli.rs` 已建（P3.1h）
- `tests/abi_layout_conformance.rs` 已建（P3.1g）
- `tests/native_p31j_abi_coerce.rs` 已建（P3.1j）
- `tests/abi_calling_convention.rs`
- `tests/abi_symbols.rs`
- `tests/abi_diagnostics_explain.rs`
- `tests/abi_mixed_c_go.rs`
- `tests/abi_mixed_rust_c.rs`

差分命令基线（任一断言必须可直接复制执行）：

```bash
clang -std=c11 -fsyntax-only -I include utiny_abi_layout_probe.c
clang -S -emit-llvm -O0 -o /tmp/probe.ll utiny_abi_cc_probe.c
utiny build --target native --emit llvm-ir --out /tmp/utiny --jobs 1
nm -gU /tmp/utiny  # darwin
nm -D --defined-only /tmp/utiny  # linux
```

注意：`utiny abi header --out PATH` 已实现（P3.1f），只接受模块化 v2 profile；整程序 profile 报 `E-ABI-HEADER-UNSUPPORTED`。`utiny abi dump [--out PATH]` 已实现（P3.1h），manifest 写 stdout 或文件，整程序 profile 报 `E-ABI-MANIFEST-UNSUPPORTED`；`nm` 差分的自动断言仍为 `TODO`。

修订（2026-12-09，OPT-05 Wave 2 T19，`docs/architecture/post-adr-018-ai-optimization-dag.md`）：`utiny abi header` 的 `--out PATH` 改为可选（`[--out PATH]`），缺省时把头文件原样写 stdout（与 `abi dump` 同形态）；`TEST-ABI-HEADER-04` 断言 stdout 形态与 `--out` 文件形态字节相同。原「缺 `--out` 报错」行为作废，以本条为准。

---

## 11. 三个混编例子（P3.2；C++ + C 已可运行，C + Go / Rust + C 待前端模块化）

三个工程都在 `examples/` 下新建。C++ + C 已随 P3.2b 落地并可在 VM 与 native 两路运行（`examples/abi-cpp-c/`）；C + Go 与 Rust + C 仍为计划，阻塞点不再是混编清单或布局校验，而是 Go/Rust 前端只有整程序模式（`WholeProject`/`WholeProjectV2`），v2 混编会按 ABI-BOUND-16 报 `E-ABI-MIXED-UNSUPPORTED`。

### 11.1 C + Go：`examples/abi-c-go/`

```c
/* c/scale.c */
#include <stdint.h>
int32_t utiny_c_scale(int32_t v, int32_t k) { return v * k; }
```

```go
// go/main.go（pragma 语法为提案，TODO）
package main

import "fmt"

//utiny:extern symbol="utiny_c_scale"
func cScale(v int32, k int32) int32

func main() {
    fmt.Println(cScale(6, 7))
}
```

- 期望 stdout：`42`；退出码 `0`。
- 断言：`utiny build --manifest examples/abi-c-go/utiny.workspace.json --out bin` 成功；`./bin` 输出 `42`；`nm -g bin` 含 `utiny_c_scale`；`--jobs 1` 与 `--jobs 4` 输出一致。
- 阻塞项（`TODO`）：Go 前端需先具备 `ModularV2` 模块编译模式（否则 ABI-BOUND-16 直接拒绝），再补 Go extern pragma（ABI-SYM-03 之外的新前端能力）；`int32` 参数无属性差异（`i32` 无需 signext）。

### 11.2 Rust + C：`examples/abi-rust-c/`

```rust
// rust/lib.rs
#[no_mangle]
pub extern "C" fn utiny_rust_checksum(data: *const u8, len: usize) -> u32 {
    let mut h: u32 = 2166136261;
    let mut i: usize = 0;
    while i < len {
        unsafe { h ^= *data.add(i) as u32; }
        h = h.wrapping_mul(16777619);
        i += 1;
    }
    h
}
```

```c
/* c/main.c */
#include <stdint.h>
#include <stdio.h>
uint32_t utiny_rust_checksum(const uint8_t *data, size_t len);
int main(void) {
    const uint8_t xs[] = {1, 2, 3};
    printf("%u", (unsigned)utiny_rust_checksum(xs, sizeof xs));
    return 0;
}
```

- 期望 stdout：`1456420779`（FNV-1a 32 对 `{1,2,3}`，已独立核算）；退出码 `0`。
- 断言：Rust 符号名保持 `utiny_rust_checksum`（无 `_ZN`/`_R` 前缀）；`nm` 可见且 default；C 侧 `main` 为入口（`I32Return`）。
- 阻塞项（`TODO`）：Rust 前端需先具备 `ModularV2` 模块编译模式（否则 ABI-BOUND-16 直接拒绝）；`*const u8` 与 `size_t` 跨边界布局（Pointer/Int64）、`cdylib` 可见性、`repr(Rust)` 不参与边界（本例仅指针，满足 §7.4）。

### 11.3 C++ + C：`examples/abi-cpp-c/`（已实现，P3.2b）

已交付的最小工程（`examples/abi-cpp-c/`）：

```c
/* include/api.h */
int cpp_twice(int value);
```

```c
/* src/main.c —— app 模块，language_profile c11/0.3 */
#include "api.h"
int main(void) {
    if (cpp_twice(21) != 42) { return 1; }
    return 0;
}
```

```cpp
/* src/impl.cpp —— plugin 模块，language_profile cpp20/0.1 */
namespace {
int twice(int value) { return value * 2; }
}  // namespace
extern "C" int cpp_twice(int value) { return twice(value); }
```

`project.json` 用 schema v2 声明两个模块的 `language_profile`，入口 `app` 为 C11、`plugin` 为 C++20；C++ 的辅助函数留在匿名 namespace 内，只有 `extern "C"` 符号越过边界。

- 断言（`tests/abi_mixed_cpp_c.rs`，4 项）：native 构建产物运行退出码 `0`；C11 入口 + C23 模块的 `constexpr` 用例证明逐模块前端分派（C11 前端拒绝 `constexpr`）；Go 模块混编报 `E-ABI-MIXED-UNSUPPORTED`（ABI-BOUND-16）；`--jobs 1/4` 的 `.ll` 字节相等，且含 `cpp_twice` 的 C ABI wrapper 与 `cpp_twice.utiny_internal` 隐藏内部定义。
- 可运行命令见 `examples/abi-cpp-c/README.md`：`utiny check --root examples/abi-cpp-c`、VM 的 `utiny build` + `utiny run`、native 的 `--target native --target-triple`。
- 边界（`TODO`）：本工程未使用 `std::vector`/`std::size_t`，因此「内部使用 STL、边界仅 POD」这一形态只有设计约束、尚无示例；把 `std::vector<int32_t>` 按值放入 `extern "C"` 的负例（期望 `E-ABI-TYPE-UNSUPPORTED`）留待 C++ 前端导出语义补齐时落地。

---

## 12. 显式排除边界

- 无跨语言异常流：C++ `throw`、Rust `panic`、`longjmp` 不得跨边界（ABI-CC-10）；`catch`/`recover` 只在语言内部。
- 变参调用（W12-A）与定义（W13-A，x86-64 SysV `va_list`）已支持于原生 c11-emit 通道；聚合尾实参与聚合 `__builtin_va_arg` 仍拒绝（`E-ABI-VARARGS-UNSUPPORTED`）；VM 不执行变参调用与 va_list 内建（`E-UNSUPPORTED-FEATURE`）；llvm-ir 拒绝变参调用与定义；Windows/MSABI `va_list` 布局不在范围内。
- 无 Windows、32-bit、大端目标；无跨编译（Phase 1 已排除，[SPEC-NATIVE-001](./SPEC-NATIVE-001.md)）。
- 无 C++ 模板/重载跨边界；无 Rust 泛型单态化跨边界；无 Go 泛型实例化跨边界。
- 无 Python 对象 ABI：`py3/0.1` 只能经生成的 C shim 参与，GIL/异常映射不在 v1。
- 无动态加载/插件 ABI（`dlopen`/`dlsym`）；无稳定 runtime 内部结构 ABI。
- 无 GC 引用与跨语言托管堆；无跨语言线程安全保证（调用方负责同步）。
- 无 ELF symbol version、无 weak/COMDAT/ifunc 边界语义。
- 无 ABI 运行期协商；无 `utiny.abi.v1` 与 v2 混链。
- 不承诺 `long double`、`_BitInt(N)`、TLS、`setjmp` 缓冲区的跨边界语义。

---

## 13. 五层规格

- **战略层**：把「能生成原生代码」推进为「能与其他语言按同一契约互操作」，使 ADR-018 的混编支柱可验收、可诊断、可回归。
- **范围层**：`utiny.abi.v1` 规则、P3.1 校验器与诊断、manifest v2、`utiny_abi.h`、P3.2 三个混编工程；不做语言内部 ABI、动态插件、跨编译。
- **结构层**：`Frontend → IR v2 TypeTable/FunctionIrV2 → ABI 规范化（layout_digest + 签名键）→ 校验器/诊断 → CodegenBackend（LLVM 属性发射）→ 链接（nm 差分）`。
- **框架层**：纯 Rust 2024 `std`，零新增第三方 crate；诊断复用 `Diagnostic`/`ExplainRegistry`；清单复用现有 loader 并新增 schema v2 分支；`clang` 仅作为差分与链接工具。
- **表现层**：`utiny check/build` 的 `E-ABI-*`/`W-ABI-*` 诊断（`short`/`human`/`json`）、`utiny abi header`（P3.1f 已实现）与 `utiny abi dump`（P3.1h 已实现）、ABI manifest。

---

## 14. 验收与追溯

### 14.1 EARS 验收需求

- **AC-ABI-01（布局差分）**：WHEN 任一 profile 的 IR 含 §4 类型按值越界，THEN 校验器 SHALL 以 clang 等价声明做差分并输出不一致项；差异 → `E-ABI-LAYOUT-MISMATCH`。
- **AC-ABI-02（调用约定）**：WHEN 生成跨语言调用，THEN 发射的签名 SHALL 携带 clang 对等价 C 声明所需的 ABI 属性（`signext`/`zeroext`/`sret`/`byval`/`align`），且 `define`/`declare` 与每个 call site 一致；比较器只比较该必需集合，`noundef` 等 ABI 中性属性允许存在（ABI-CC-02）。
- **AC-ABI-03（符号与可见性）**：WHEN 产出 `staticlib`/`cdylib`/`exe`，THEN 导出集合 SHALL 等于 manifest 导出集合且全部 `default` 可见，其余 `hidden`/`internal`。
- **AC-ABI-04（边界诊断）**：WHEN 签名/布局/所有权任一不匹配，THEN 诊断 SHALL 为对应 `E-ABI-*` 并同时携带两侧源码 span，`--error-format json` 可机读。
- **AC-ABI-05（混编）**：WHEN 构建 §11 三工程，THEN 双目标 SHALL 产出可脱离 `utiny` 运行的原生二进制，stdout 与退出码符合期望。
- **AC-ABI-06（版本兼容）**：WHEN 链接 ABI 记录缺失/不匹配的模块，THEN SHALL 按 §8.2 判定拒绝或接受并给 `E-ABI-VERSION-*`。
- **AC-ABI-07（所有权与生命周期）**：WHEN 静态可判定的借用逃逸、分配器混用、句柄外泄，THEN SHALL 报对应 `E-ABI-*`，不得降级为警告。
- **AC-ABI-08（诊断质量）**：WHEN `--explain E-ABI-*`，THEN 每码 SHALL 有正例、反例与修复建议，ExplainRegistry 覆盖率 100%。
- **AC-ABI-09（确定性/并行）**：WHEN 同 IR 以 `--jobs 1` 与 `--jobs 4` 构建，THEN `.ll`、签名、`.o` 符号表 SHA-256 相等。
- **AC-ABI-10（零回归/零新依赖）**：WHEN 合入 P3.1/P3.2，THEN 既有单语言工作区行为字节级不变，`Cargo.toml`/`Cargo.lock` 无新增条目，全部门禁绿。

### 14.2 里程碑

- **M0**：本规格批准；§15 三决策拍板，UNKNOWN 清单登记到 [docs/research/unknowns.md](../research/unknowns.md)（本规格不改该文件）。✅ 2026-12-09 达成：用户书面批准三决策全部取 A（INSTANCE.md 四十一节），U-ABI-01..11 以 U25–U35 登记 unknowns.md。
- **M1（P3.1）**：校验器 + manifest v2 + `utiny_abi.h` + 诊断 explain + 单测；DoD：AC-ABI-01/02/03/04/07/08。
- **M2（P3.2）**：三混编工程 + 双目标 + 差分；DoD：AC-ABI-05/06/09。
- **M3（封板）**：全量门禁与覆盖率；DoD：AC-ABI-10。

### 14.3 验证命令

```bash
cargo fmt --all -- --check
cargo build --locked --workspace
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked --workspace --all-targets
cargo llvm-cov --locked --all-features --workspace --lcov --output-path lcov.info --fail-under-lines 80
bash scripts/self-check.sh
```

P3.1/P3.2 新增测试（当前文件不存在，命令在交付前会失败，属 `TODO`）：

```bash
cargo test --locked --workspace --test abi_layout_conformance
cargo test --locked --workspace --test abi_calling_convention
cargo test --locked --workspace --test abi_symbols
cargo test --locked --workspace --test abi_version_matrix
cargo test --locked --workspace --test abi_diagnostics_explain
cargo test --locked --workspace --test abi_mixed_c_go
cargo test --locked --workspace --test abi_mixed_rust_c
cargo test --locked --workspace --test abi_mixed_cpp_c
```

### 14.4 追溯表

| AC | 规则 | 测试 ID | 交付里程碑 |
|---|---|---|---|
| AC-ABI-01 | ABI-LAYOUT-01..09 | `TEST-ABI-LAYOUT-*` | M1 |
| AC-ABI-02 | ABI-CC-01..12 | `TEST-ABI-CC-*` | M1 |
| AC-ABI-03 | ABI-SYM-01..09 | `TEST-ABI-SYM-*` | M1 |
| AC-ABI-04 | BOUND-01..15 + §9 | `TEST-ABI-BOUND-*`、`TEST-ABI-EXPLAIN` | M1 |
| AC-ABI-05 | §11 三工程 | `TEST-ABI-MIXED-*` | M2 |
| AC-ABI-06 | ABI-VER-01..07 | `TEST-ABI-VER-MATRIX` | M1/M2 |
| AC-ABI-07 | BOUND-05..10 | `TEST-ABI-BOUND-NEG` | M1 |
| AC-ABI-08 | §9 全部码 | `TEST-ABI-EXPLAIN` | M1 |
| AC-ABI-09 | ABI-CC-12 / ABI-IDENT-03 | `TEST-ABI-CC-12` | M1 |
| AC-ABI-10 | 全量门禁 | 工作区全套命令 | M3 |

---

## 15. M0 评审决策点

### DECISION-1：布局与调用约定的判定基准

- **A（推荐）**：以宿主 `clang` 为唯一事实源，全部布局/CC 规则用「等价 C 声明 + clang 差分」验证。与真实 ABI 一致，可直接与系统库/外部 C 库互操作；代价是测试依赖本机 clang（Phase 1 已依赖）。
- **B**：纯规则表 + 自定义 shim，不依赖 clang。跨平台可控，但与系统 C 库互操作需额外 shim，ADR-018 的「真实 libc/POSIX 调用」验收风险高。
- 推荐 A；影响 §4.5-01、§5-02、§10 全部差分断言。
- **✅ 2026-12-09 M0 批准：取 A**（用户对话框书面批准）。

### DECISION-2：校验器归属与混编清单格式

- **A（推荐）**：校验器作为 `utiny-driver` 子模块（复用诊断与 `-L`/`-l` 解析），清单沿用 `project.json` 升 `schema_version: 2`；无新 crate、CLI 一致；代价是 driver 体积增大。
- **B**：新建 `crates/utiny-abi` + 独立 `utiny.workspace.json`；边界清晰，但需新 crate 评审、与现有 manifest loader 双轨维护。
- 推荐 A；影响 §7.5 字段名与 §6.5 manifest 命令。
- **✅ 2026-12-09 M0 批准：取 A**（用户对话框书面批准；2026-12-08 已按用户「先按照默认选择进行」的指示先行落地 P3.2a/P3.2b，本批准追认该实现路线）。

### DECISION-3：导出符号策略

- **A（推荐）**：仅显式 C 名可导出；未标注 → 编译错误 `E-ABI-SYMBOL-IMPLICIT`。可预测、可审计。
- **B**：未标注自动生成 `utiny_x_<hash>` 并登记 manifest；迁移平滑，但符号不可读且必须依赖 manifest 才能链接。
- **C**：沿用各前端 mangle（不推荐）：C++ `_Z`、Rust legacy、Go 内部名互不兼容，违反跨语言可移植性。
- 推荐 A；影响 §6.3 与 §10 `TEST-ABI-SYM-01`。
- **✅ 2026-12-09 M0 批准：取 A**（用户对话框书面批准；P3.1m 已按此落地符号名与保留前缀校验，本批准追认）。

### 15.4 未决 UNKNOWN 汇总（待登记到 docs/research/unknowns.md）

| 编号 | 未决项 | 影响 | 解除条件 |
|---|---|---|---|
| U-ABI-01 | `long double` 布局与 ABI | §3.4 | v1 显式排除或补规则 |
| U-ABI-02 | `TaggedEnum` 跨语言布局 | §4.5-07 | 定义 C 等价布局或永久 utiny-only |
| U-ABI-03 | 大端位域布局 | BF-04 | 大端目标纳入时 |
| U-ABI-04 | 变参与 `va_list` ABI | §5.7 | x86-64 SysV 已落地（W12-A 调用、W13-A 定义与 `struct __va_list_tag[1]` 建模，2026-12-20）；其余目标/ABI（Windows/MSABI 等）加目标时实测 |
| U-ABI-05 | `x86_64-apple-darwin` / `aarch64-linux` 实测 | §3.2 | 加目标时差分实测 |
| U-ABI-06 | aapcs64 HFA 退化为内存的边界细节 | §5.5 | 差分实测（>4 HFA / 混合类） |
| U-ABI-07 | TLS / weak / ifunc 边界语义 | §6.4 | 纳入 v2 时 |
| U-ABI-08 | Python C shim 的 GIL/异常映射 | §12 | `py3` 真实混编时 |
| U-ABI-09 | 运行期所有权守卫的成本与形态 | §7.4 | P3.1 设计评审 |
| U-ABI-10 | `.utiny.abi` note 的格式与解析 | §3.3-04 | P3.1 设计 |
| U-ABI-11 | `AnyScalarOrUnit` 入口策略语义 | §5.8 | 有 profile 启用时 |

---

## 16. 变更记录

| 版本 | 日期 | 变更 |
|---|---|---|
| v1.0-draft.1 | 2026-12-07 | 首次草案（P0.6）；未实现项全部标 `TODO`/`UNKNOWN`；待 M0 评审 DECISION-1..3 |
| v1.0-draft.2 | 2026-12-07 | 按 clang 实测（`docs/acceptance/evidence/abi-clang-baseline-2026-12-07.md`，16 次 `-S -emit-llvm`，两目标 rc=0）修订四条：ABI-CC-05（sret callee 返回 `void`，旧稿“返回该指针”作废）、ABI-CC-04（union 按目标 ABI 分类，旧稿“一律内存类”作废）、ABI-LAYOUT-05（clang 允许 over-aligned 按值，旧稿的 C ABI 依据与 `W-ABI-ALIGN-DOWNGRADE` 码位作废；v1 保留显式拒绝 `E-ABI-TYPE-UNSUPPORTED`）、ABI-CC-02（允许 `noundef` 等 ABI 中性属性，比较 ABI 必需集合）。位域/packed、HFA 等未测项仍为 `UNKNOWN`。 |
| v1.0-draft.3 | 2026-12-08 | `utiny abi header` 落地（P3.1f）：CLI 子命令、单模块生成与多模块按符号合并、同 IR 字节确定性；新增 `E-ABI-HEADER-UNSUPPORTED`（整程序 profile 无逐模块导出表）。同时改写 `E-ABI-CC-UNSUPPORTED` 触发条件——sret/byval 自 P3.1e 已实现，旧稿“sret 未实现”表述作废留痕。 |
| v1.0-draft.4 | 2026-12-08 | ABI-LAYOUT-01/02/03 差分落地（P3.1g）：`tests/abi_layout_conformance.rs` 从已验证 IR v2 类型表取 C 前端的 sizeof/alignof/字段偏移，回写成 `_Static_assert`/`__builtin_offsetof` 探针，对 §3.2 两目标跑 `clang -std=c11 -fsyntax-only`；`struct Mixed` 24/8（a=0,b=8,c=16）、`struct Nested` 32/8（m=0,tail=24）、`union Wide` 8/8 全部通过。§10 对应行状态更新。 |
| v1.0-draft.6 | 2026-12-08 | ABI-CC-02 自动差分包（P3.1i）：`tests/abi_cc_differential.rs` 以 clang `-S -emit-llvm -O0` 为参考，按符号比较 `declare` 与全部 call site 的 ABI 必需属性集合（signext/zeroext/sret/byval/align，忽略 `noundef` 等）；两个支持目标各一例，并含“删掉 signext 必须报错”的比较器自检。范围限定 extern 边界——utiny 自定义函数仍用内部约定。§10 行状态更新。 |
| v1.0-draft.5 | 2026-12-08 | `utiny abi dump` 落地（P3.1h）：确定性 ABI manifest JSON（`abi`/`abi_version`/`symbols`，符号按名排序，`params`/`results` 复用 §7 规范键，`layout_digest = sha256("utiny.abi.v1|params|results")`），stdout 与 `--out` 字节一致；多模块合并、跨模块同名导出按 `ABI-SYM-06` 拒绝；新增 `E-ABI-MANIFEST-UNSUPPORTED`（整程序 profile）。ABI-SYM-09、ABI-SYM-04 与 §10 行状态更新。 |
| v1.0-draft.7 | 2026-12-08 | 小整型类聚合寄存器类强转落地（P3.1j）：`tests/native_p31j_abi_coerce.rs` 三项——clang 编译的 provider 与 utiny consumer 互调 11 个 1..16 字节结构（修复 16 字节混合字段返回字段错误与 3 字节返回错误）、两目标 `--emit llvm-ir` 的 declare/call 形状断言（含禁止裸聚合 declare 的负向断言）、含浮点字段聚合按值拒绝 `E-ABI-CC-UNSUPPORTED`。实现：`abi_aggregate` 的 `ExternSig` 增加 `ArgAbi`/`RetAbi` 强转规则，SysV 第二 eightbyte 宽度按字段布局占用计算；over-aligned 与浮点寄存器类仍拒绝。ABI-CC-03 规则文本按实测细化，§10 新增 `TEST-ABI-CC-03` 行。 |
| v1.0-draft.8 | 2026-12-08 | 导出方向 ABI-CC-05 落地（P3.1l）：`tests/abi_export_cc05.rs` 三项——SysV/AAPCS64 导出 wrapper 形状（sret、byval/裸指针、寄存器类拆分）、`<symbol>.utiny_internal` 内部重命名、clang 编出的 provider 与 utiny 导出互调（结构体字段往返）。新增 `crates/utiny-backend/src/codegen/export_abi.rs`，对每个 public export 生成 wrapper；§4 表格「调用属性发射」「聚合返回」与 §10 `TEST-ABI-CC-05` 状态更新。旧口径「导出符号直接使用 IR 符号、无 wrapper」作废（emit_module 原先根本不发射 export 符号，链接期 undefined）。 |
| v1.0-draft.9 | 2026-12-08 | 导出符号名与保留前缀校验落地（P3.1m）：`tests/abi_symbol_names.rs` 五项——合法名（含 255 字节与 C 关键字形）、非法名（空/数字/连字符/点/空格/非 ASCII/256 字节）→ `E-ABI-SYMBOL-INVALID`、保留前缀（`utiny_rt_` 优先于 `utiny_`）→ `E-ABI-SYMBOL-RESERVED`、core helper 边界与 private 豁免、hidden helper 不进 `utiny_abi.h` 与 manifest。实现：`utiny_core::abi` 单一文法源，模块验证对 `is_public && !is_hidden` 导出执行；header/manifest/export wrapper 三处统一过滤 `is_hidden`。旧口径「全部 public 导出都受保留前缀拒绝」作废（stdlib helper 例外，§6.4）；libc C 源 helper 在 `c11_stdlib_archive` 编译后统一标记 hidden（`hide_stdlib_helpers`；P3.1r 改名 `hide_stdlib_surface` 并扩展为全归档隐藏），修复首次全量门禁暴露的 `m6_cli` 回归；minilang 模块限定名（`util::double_with_bias`）作为内部链接同样置 hidden，修复 `frontend_spi_contract` 两项回归。 |
| v1.0-draft.10 | 2026-12-08 | 模块对象可见性 ABI-SYM-04 落地（P3.1n）：`tests/abi_symbol_visibility.rs` 两项——IR 形状（可见导出 wrapper 为 default，`.utiny_internal`/private/hidden/内部 helper 均为 `hidden`，hidden 导出不产 wrapper；无 `@<hidden symbol>`）与链接后 `nm -gU`/`nm -D --defined-only` 集合等于 `utiny abi dump` manifest 符号集。实现：`Emitter::fn_visibility`/`table_visibility`（`emitter.rs:109-121`），`emit_module` 置 `abi_module` 并登记 `visible_export_symbols`（`export_abi.rs:21-30`），全部函数定义点与模块级 itable/idesc 常量套用；`emit_program` 保持 default。旧口径「导出可见性直接用 `internal`/`private`、且未限定发作范围」作废：改发 `hidden` 以保留跨模块静态链接，且仅在独立模块对象发射。 |
| v1.0-draft.11 | 2026-12-08 | ABI-LAYOUT-05 over-aligned 按值校验落地（P3.1o）：`tests/abi_layout05_overaligned.rs` 六项——extern import 的按值参数/结果、public export 的按值参数/结果各报 `E-ABI-TYPE-UNSUPPORTED`（诊断含 align/size 与 ABI-LAYOUT-05），指向该类型的指针与 `is_hidden` helper 保持接受；红 4/6 → 绿 6/6。实现：`TypeTable::over_aligned_by_value`（layout.rs：解析 Named 后取 align/size，仅 Struct/Union/Array 且 align > 8）、模块验证与链接期边界检查共用。旧口径「校验器接入为 TODO」作废；codegen 的 `E-ABI-CC-UNSUPPORTED` over-aligned 分支保留为纵深防御，ABI 校验阶段先拒绝。§4/§5/§10 状态更新。 |
| v1.0-draft.12 | 2026-12-08 | 变参越边界 ABI-CC-07 落地（P3.1q）：`tests/abi_cc07_varargs.rs` 五项——变参 import 调用、多传实参优先 ABI 码而非 arity 码、整项目（`c11/0.2`）与模组（`c11/0.3`）两条装配路径的变参定义拒绝、未被引用的变参声明保持合法；红 1/5 → 绿 5/5。实现：`crates/utiny-frontend-c/src/c11/body/lower_call.rs:40` 在 stdio 特例之后、arity 检查之前拒绝变参调用；新增 `crates/utiny-frontend-c/src/c11/variadic_guard_fn.rs` 的 `reject_variadic_definitions`，在 `compile_with_cache_bag_fn.rs`（ProgramIrV2）与 `compile_tu_module_with_mode_bag_fn.rs`（ModuleIrV2）两条装配路径的 definitions 排序后调用并提前返回；`crates/utiny-driver/src/diagnostics/abi.rs` 新增 `E-ABI-VARARGS-UNSUPPORTED` ExplainRule。旧口径「C 前端解析 `is_variadic` 后丢弃、校验器无接入点」作废：只在模块装配路径拦截会让 `c11/0.2` 的整项目 check 静默放行，因此两条路径都必须落。§2.1/§5/§9/§10 状态更新。 |
| v1.0-draft.28 | 2026-12-15 | ABI-CC-07 细化（内核验证驱动，UTinyCompiler L1 探针）：`reject_variadic_definitions` 只拒绝函数体消费变参尾部（`va_start`/`va_arg`/`va_copy`）的定义；不触碰尾部的定义（内核 fallback stub，如 `linux/printk.h`）语义等同固定 arity，保持合法。动机：L2 全树报告 `docs/acceptance/kernel-l2-tree-report.md` 显示内核头以空体变参 stub 声明 printk 家族，全量拒绝使每个内核 TU 不可编译。`tests/abi_cc07_varargs.rs` 03/05 两条装配路径用例改用消费尾部形状保持拒绝断言；`tests/c_variadic_prototypes.rs` 覆盖豁免面（原型/空体 stub/无 va_start 定义/va_start 定义仍拒）。§2.1/§14 状态更新。 |
| v1.0-draft.13 | 2026-12-08 | 整程序 C ABI 导出面与 ABI-CC-12 并行确定性落地（P3.1r）：`ProgramIrV2` 新增 `exports: BTreeMap<String, usize>`（serde 默认、空表跳过；linker 从非 hidden 的 public 导出填充），`emit_program` 在 exports 非空时发射与模块路径相同的 C ABI wrapper（sret/byval/寄存器类强转，内部名 `<symbol>.utiny_internal`）并启用 `hidden`/`private` 可见性，缺失函数索引 → `E-ABI-CC-UNSUPPORTED`。`tests/abi_cc12_parallel_determinism.rs` 两项——同一 `c11/0.3` 多模块工程在 `--jobs 1/4` 下两目标的 `.ll` 与 `.o` SHA-256 相等、`nm` 符号集合相等且含 `abi_export_s24`/`abi_export_sum`；红 0/2 → 绿 2/2。旧口径「ABI-CC-12 只需模块对象测试、整程序不需要 exports」作废：整程序构建此前根本不发 C ABI 导出面，链接 C 调用方会 undefined。libc-utiny 归档（四个 `libc.*` 模块）导出全部置 `is_hidden`（`hide_stdlib_surface`），使整程序导出面不含 `ceil`/`malloc`/`putchar` 等编译器支持符号——否则其体内同名宿主调用会被 wrapper 重定义并自递归，`backend_spi_contract` 以 `invalid redefinition of function 'ceil'` 抓到；测试 01/02 相应追加「无 `@ceil`/`@malloc`/`@putchar` wrapper、无这些导出」的负向断言。cpp20 的 `libcpp20-utiny` 归档同样全部导出置 hidden（`cpp20_stdlib_archive_fn.rs` 的 `hide_stdlib_surface`），修复 `native_m3_go_poly_parallel` 的 `putchar` 重定义回归。§2.1/§5/§6.4/§10 状态更新。 |
| v1.0-draft.14 | 2026-12-08 | ABI-SYM-06 同名导出双 span 冲突落地（P3.1s）：`ExportFunc` 新增 `source: Option<SourceSpan>`（serde 默认、`None` 跳过；C 模组前端填声明 span，minilang 填函数名 span，编译器生成导出为 `None`）。新增 `crates/utiny-backend/src/abi_symbol_collision.rs` 的 `ensure_unique_public_exports`，由 `emit_abi_header`、`emit_abi_header_for_modules` 与 `emit_abi_manifest` 在合并前调用：`is_public && !is_hidden` 的同名符号报 `E-ABI-SYMBOL-COLLISION`，message 带两侧 module id，`related` 带两侧源文件/span（可用时），primary 指向第二处声明；hidden/private 同名豁免。`tests/abi_symbol_collision.rs` 四项（跨模块 header+manifest 双 span 与 JSON `related` 长度 2、hidden/private 豁免、同模块重复导出双 span、不同符号通过），红 2/4 → 绿 4/4；`abi_header`/`abi_manifest` 旧断言改为新码。旧口径作废：同名导出此前只在 header/manifest 合并处用 `windows(2)`/`insert` 报 `E-ABI-SYMBOL-INVALID` 且不带 span。§4/§6.4/§10 状态更新。 |
| v1.0-draft.15 | 2026-12-08 | BOUND-01/02 双侧 span 与跨语言/布局分类落地（P3.1t）：`GlobalExport` 新增 exporter 的 `language_profile`/`module_id`/`source`；`imports.rs` 在签名不匹配分支按 `layout_compat::signature_layout_only_mismatch` 选 `E-ABI-LAYOUT-MISMATCH`、按 profile 差异选 `E-ABI-SIGNATURE-MISMATCH`，否则保留 `E-LINK-SIGNATURE-MISMATCH`；三类诊断都把 exporter `source` 挂到 `related`。新增 `pointer_qualifier_compat`：仅允许 `Pointer` 的 `is_const` 不同（其余 qualifier/target 必须相同），命中后经 `PtrToPtr` 转换。`tests/abi_bound_01.rs` 六项，红 3/6 → 绿 6/6。旧口径作废：此前签名不匹配一律报 `E-LINK-SIGNATURE-MISMATCH`、不带 exporter span，且 pointer 的 `const`/`mut` 差异会被误拒。§7.1/§7.2/§10 状态更新。 |
| v1.0-draft.16 | 2026-12-08 | 导出方向 C ABI 类型面校验落地（P3.1u）：模块验证期新增 `module/verify_exports.rs::check_export_surface`，对 `is_public && !is_hidden` 导出依次校验符号名、多值结果（ABI-CC-06）、句柄逃逸（ABI-BOUND-10）、TaggedEnum 按值（ABI-LAYOUT-07）、Slice 按值（SLICE-02）、over-aligned 按值（ABI-LAYOUT-05）；类型谓词抽到 `types/abi_surface.rs`（`handle_escape`/`slice_by_value`/`tagged_by_value`）供模块验证与链接期 `linker/abi_boundary.rs` 共用。`tests/abi_export_surface.rs` 八项，红 1/8 → 绿 8/8。旧口径作废：导出侧此前只校验符号名与 over-aligned 按值，Slice/TaggedEnum/多值结果/handle 逃逸只在 header 生成或链接器 import 侧被拒，check 阶段可静默通过；`abi_header`/`abi_manifest` 夹具相应拆出 raw/verified 两层，因为类型面拒绝现在发生在模块验证期。首次全量还暴露 cpp20 前端把全部 C++ 修饰名导出当公开面（`_Z9find_even...` 返回 tagged enum 被拒），已在 `lowerer.rs` 的 `register_functions` 按 `main`/`extern "C"` 判定 `is_hidden`（其余 C++ 修饰名 hidden），`cpp20_frontend` 12 passed。§2.1/§4/§7.3/§7.4/§10 状态更新。 |
| v1.0-draft.17 | 2026-12-08 | BOUND-06/09 值溯源负例落地（P3.1v）：模块验证期新增 `verify/abi_lifetime/{mod,trace,errors}.rs`——对每个 `is_public && !is_hidden` 导出重放已验证块（`verify_block_with_trace` 记录每条指令栈深 before/after），栈槽与局部变量携带 `Origin{Stack,UtinyHeap,Malloc}`；跨块不动点合并（仅两侧相同保留），`Return` 结果含 `Stack` → `E-ABI-LIFETIME-ESCAPE`（ABI-BOUND-06），`HeapFreeAt` 释放 `Malloc` 来源或 `CallExtern free` 释放 `UtinyHeap` 来源 → `E-ABI-OWNERSHIP-VIOLATION`（ABI-BOUND-09）。未建模指令按栈深净变化弹/压未知值，深度不变时清空全部来源（保守防空报）。`tests/abi_bound_neg.rs` 八项，红 4/8 → 绿 8/8。新增 `E-ABI-LIFETIME-ESCAPE`/`E-ABI-OWNERSHIP-VIOLATION` ExplainRule 两条。边界：只检查本函数栈（被调内部函数自身栈指针不追踪）、未建模的释放路径不判定。§7.3/§7.4/§10 状态更新。 |
| v1.0-draft.18 | 2026-12-08 | 混编工作区清单 schema v2 落地（P3.2a，BOUND-13/14/15）：`RawWorkspaceManifest` 新增 `schema_version`/`abi`/`target_triple` 字段，`load_manifest_file` 按 `schema_version` 分派——v1 保持 `deny_unknown_fields` 单 profile 路径不变，`schema_version: 2` 交由新模块 `manifest_v2.rs::load_v2`（`target: native` 必须带受支持 `target_triple`；模块级 `target_triple`/`abi` 必须等于工作区值否则 `E-ABI-IDENT-MISMATCH`；`abi` 缺省 `utiny.abi.v1`）。`ModuleSpec` 新增 `language_profile`/`exports`/`imports`/`target_triple`/`abi`，`ModuleSnapshot` 新增 `language_profile`；`WorkspaceConfig` 新增 `schema_version`/`abi`/`target_triple`；`capture_workspace_fn.rs` 逐模块校验 profile/target pair、header 扩展名取模块 profile 并集、快照哈希纳入模块 profile；`parallel/schedule.rs` 与各 discovery 字面量同步。v1 清单出现混合模块 profile 或 v2 专属字段报 `E-ABI-VERSION-MISSING`（`module_load`）。新增 ExplainRule `E-ABI-VERSION-MISSING`、`E-ABI-IDENT-MISMATCH`。`tests/abi_manifest_v2.rs` 六项（v1 单 profile 不变、v1 混合 profile 拒绝、v1 v2 专属字段拒绝、v2 混编加载、capture 保留模块 profile 且 header 并集、模块级 target_triple/abi 覆盖拒绝），红 3/6 → 绿 6/6。旧口径「schema v2 清单为 TODO、混编工作区无法表达」作废；v2 只支持显式 `modules`（discovery 模式仍限 v1 单 profile），Go extern pragma 等 §11 混编工程阻塞项不变。§2.1/§7.5/§9/§10 状态更新。 |
| v1.0-draft.19 | 2026-12-08 | 混编模块编译引擎落地（P3.2b，BOUND-16）：新增 `crates/utiny-driver/src/parallel/mixed.rs`——`is_mixed_workspace` 判定模块 profile 与入口不同，`compile_mixed_modular_v2_parallel` 按解析 profile 分组（空 profile 继承入口）、逐组取 `FrontendRegistry` 前端并校验 `compilation_mode() == ModularV2`，用按 `modules[].files` 过滤的子快照调用 `compile_modular_v2_parallel`（PerFile/PerModule 不会看到别组文件），合并后按 `module_id` 排序保证 `--jobs` 确定性，`mixed_stdlib_archives` 取入口+模块 profile 并集并按 `(name, archive_digest)` 去重；`analyze.rs` 的 `ModularV2` 分支对混编工作区分派到该路径，非模块化 profile（Go/Rust 整程序、`c11/0.2`）报 `E-ABI-MIXED-UNSUPPORTED`（stage `module_load`，新增 ExplainRule）。CLI `main.rs` 在解析清单前注册内置 frontend profiles（`utiny_driver::RegisteredFrontends::builtin()`），修复 `cpp20/0.1`/`minilang/0.1`/`rust2024/0.1` 等清单在 CLI 报 `E-PROJECT-UNKNOWN-PROFILE` 的既有限制。新增 `examples/abi-cpp-c/`（C11 入口 + C++20 `extern "C"` 模块，VM `check`/`build`/`run` 与 native `build` 均可运行）与 `tests/abi_mixed_cpp_c.rs` 四项：native 运行退出 0、C11+C23 `constexpr` 证明逐模块前端分派、Go 模块报 `E-ABI-MIXED-UNSUPPORTED`、`--jobs 1/4` 的 `.ll` 字节相等且含 C ABI wrapper 与内部隐藏定义；红 0/4 → 绿 4/4。旧口径作废：①「混编清单可加载但编译引擎仍只用一个前端」——已按模块 profile 分派；②「CLI 只识别 C/Go profile」——改为注册全部内置 profile；③「minilang 模块可作 C ABI 提供方」——其 canonical name 为 `module::fn`，不满足 ABI-SYM-01，导出恒为 `is_hidden`、无 C ABI 面。边界：Go/Rust 前端仍只有整程序模式，C+Go 与 Rust+C 两工程继续 TODO。§2.1/§7.5/§9/§10/§11 状态更新。 |
| v1.0-draft.20 | 2026-12-08 | ABI-VER 矩阵记录（P3.1w，`tests/abi_ver_matrix.rs` 11 项 + `tests/abi_version_record.rs` 8 项；§8.2 兼容矩阵落表）。补录：该版本行随 31d181b 提交时遗漏，此处补写，无规格语义变化。 |
| v1.0-draft.21 | 2026-12-08 | TEST-ABI-EXPLAIN 全码覆盖落地（P3.1x）：`tests/abi_explain_matrix.rs` 三项——§9 全部 29 码的 `(code,category,stage)` 快照逐码断言 `Session::explain` 命中且 summary/rule/示例三段非空、同码两次 `ExplainRule` 与 `render_human()` 字节确定性、CLI `--explain` stdout 与注册表渲染字节相等（3 码跨进程双跑差分）。10 个尚无发射器的 §9 规划码（`E-ABI-NOMINAL-MISMATCH` 等 7 E + 3 W）经新模块 `crates/utiny-driver/src/diagnostics/abi_planned.rs` 先行注册计划期规则（头注释标注「发射器后续落地」），`diagnostics/support.rs` 的 `default_example_for_code` 新增 E-ABI/W-ABI 臂生成边界主题示例；发射器落地时将规划规则收紧为精确示例。§9 尾质量要求与 §10 行状态更新。 |
| v1.0-draft.22 | 2026-12-08 | ABI-VER-03/06/07 规则文本与矩阵外默认落地（P3.1y）：链接器同名 `Struct`/`TaggedEnum` 去重谓词补字段/载荷类型比较（`linker/type_compat.rs` 新增 `struct_fields_unify`/`tagged_variants_unify`；`merge.rs` 命中臂先绑定 memo 再克隆候选条目比较，碰撞则保留两个独立全局条目），修复同名 struct 字段 i64→f64 翻转被静默链接的 VER-03 违规；同语言签名不匹配诊断（`imports.rs`）message/help 追加 `ABI-VER-03` 矩阵语义锚。`tests/abi_ver_matrix.rs` 新增测试 12（struct 类翻转走 import 路径）与 13（tagged 载荷翻转经指针字段过边界；首版按值 struct 被 fixture verify 的 ABI-LAYOUT-07 拒绝后改为指针字段），红 11 passed/1 failed → 绿 13 passed。旧口径作废：同名同形状类型仅比 nominal_id/size/align/字段数即合并。§8.1/§8.2/§10 状态更新。 |
| v1.0-draft.26 | 2026-12-08 | ABI-CC-05 导出方向互调变体覆盖（P3.1ac）：`tests/abi_export_cc05.rs` 从 3 项扩到 6 项——新增 SysV/AAPCS ≤8B 聚合（A3 3×i8：SysV 参数宽度=返回宽度 i24、AAPCS 参数一律 i64）、不对称 9..16B（A9：SysV `{ i64, i8 }` 参数对、AAPCS `[2 x i64]`）、标量 signext/zeroext 导出形状与 hidden internal define 属性断言、host 真实互调（clang -x ir -c + C main 往返 A3/A9/u8）。零实现改动：导出 wrapper 自 P3.1l/P3.1r 起复用 `abi_aggregate::extern_sig`，与导入方向共享同一套寄存器强转。红态留痕：首轮 5/6，缺 needle 根因是测试期望误把 aarch64「≤8B 参数一律 i64」用于 SysV（正确为参数宽度=返回宽度 i24，见 P3.1j clang 基线与互调实测），作废并修正。§10 TEST-ABI-CC-05 状态同步。 |
| v1.0-draft.25 | 2026-12-08 | 编译器生成导出 source span 补齐（P3.1ab）：libc builtins 模块（`crates/utiny-stdlib/src/c11_stdlib/build_libc_builtins_module_fn.rs` 的 `add_fn` 导出）、cpp20 builtins（`build_cpp20_builtins_module_fn/context.rs` 的 `add_fn`/`add_blocks`）与 C++ 前端公开导出（`crates/utiny-frontend-cpp/src/lower/lowerer.rs::register_functions`）统一填充 `ExportFunc.source` 定义 span；仅私有 helper（`is_public:false`）保持 `None`。`tests/abi_export_source_spans.rs` 三项（红 2/3 → 绿 3/3，producer 回退复现真实红）。§6.4 口径同步（P3.1s 时代「编译器生成导出为 None」作废并留痕）。 |
| v1.0-draft.24 | 2026-12-08 | ABI-CC-10 静态 unwind 校验落地（P3.1aa）：新增 `crates/utiny-ir/src/v2/unwind_scan.rs`（CFG handler 深度传播：`TryPush` 经异常边把提升后的深度带进 `catch_block`、`TryPop` 递减、块入口合并取 max 保守少报）；模块 verify 对每个公开导出检查 `ThrowAt`/`RethrowAt`@depth0（`verify_exports.rs::check_export_unwind_surface` → `E-ABI-UNWIND-UNSUPPORTED`，stage `link`）；链接面 `abi_boundary.rs::check_export_unwind` 保留同一规则作档案导出纵深防御。诊断注册从 abi_planned 兜底迁入精确注册（rule 文本修正为引用 ABI-CC-10 而非 CC-08）。编译器自身未匹配 catch 的 rethrow 尾在活跃 handler 内运行、静态不可判定，保持接受并留 TODO（运行期守卫），测试钉住该保守缺口。`tests/abi_cc10_unwind.rs` 六项：真实红 4/6 → 绿 6/6。§7.6/§9/§10/诊断表状态同步。 |
| v1.0-draft.27 | 2026-12-09 | M0 批准（用户对话框书面批准）：§15 DECISION-1/2/3 全部取推荐 A（DECISION-1 宿主 clang 为唯一事实源；DECISION-2 校验器留 `utiny-driver` 子模块、`project.json` 升 `schema_version: 2`、无新 crate；DECISION-3 仅显式 C 名可导出）。U-ABI-01..11 以 U25–U35 登记 `docs/research/unknowns.md`；批准记录见 INSTANCE.md 四十一节。本规格由「草案待批准」转为活规格。 |
| v1.0-draft.23 | 2026-12-08 | ABI-SYM-06 codegen 面落地（P3.1z）：`emit_module` 在 `plan_export_wrappers` 前调用 `ensure_unique_public_exports`（`emit_result.rs`），同模块 public 导出重复声明同一 C 符号时按 `E-ABI-SYMBOL-COLLISION` 拒绝（双 span/双 module id 与 header/manifest 面同语义），修复此前静默发射两个同名 `<symbol>.utiny_internal` 定义与两个同名 wrapper 的缺陷。`tests/abi_sym06_codegen.rs` 三项（重复拒绝+双 span、唯一符号通过、hidden 重复豁免），红 2/3 → 绿 3/3。§6.4/§10 状态更新。 |
| v1.0-draft.29 | 2026-12-19 | ABI-CC-07 翻转（W12-A，用户裁决 2026-12-19：变参函数的调用和定义都支持）：IR v2 新增 `CallDirectVariadic`/`CallExternVariadic`/`CallIndirectVariadic` 与 `verify/block_calls_tail.rs`（尾实参只许标量/指针）、VM 遇变参调用报 `E-UNSUPPORTED-FEATURE`；C 前端 `body/lower_varargs_call_fn.rs` 实现固定参数定型、尾实参 C11 6.5.2.2p7 缺省提升、聚合尾实参先于下降被拒、无尾实参保持定长指令、`...` 函数指针（`C11Type::FuncPtr.is_variadic`）与 `CallIndirectVariadic`；导入压缩同时匹配 `CallExternVariadic`。定义侧仍拒消费尾部的定义。`tests/c_varargs_calls.rs` 8 项、`tests/ir_varargs_signature.rs`、`tests/abi_cc07_varargs.rs`（01/02 翻转）、`tests/c_freestanding_libcalls.rs`（freestanding_variadic_tail 翻转）。§ABI-CC-07/§9/§10 状态同步；c11-emit 变参原型与 va_list ABI 留 `TODO`。 |
| v1.0-draft.30 | 2026-12-20 | ABI-CC-07 变参定义落地（W13-A，用户裁决 ②）：`__builtin_va_list` 在全部 C profile 建模为 x86-64 SysV `struct __va_list_tag[1]`（24 字节/8 对齐，`c11_va_list_type.rs`；虚拟 `<stdarg.h>` 改为 `typedef __builtin_va_list va_list;`）；`__builtin_va_start/va_end/va_copy`（`E-C11-TYPE` 校验变参函数与最右具名形参）与 `__builtin_va_arg(ap, type-name)`（`Expr::VaArg`，聚合报 `E-ABI-VARARGS-UNSUPPORTED`）降为 IR v2 的 `MarkVariadic` + `VaStart`/`VaEnd`/`VaCopy`/`VaArg`（`verify/block_va.rs`、LIR 同名指令、内联不复制变参定义、VM 报 `E-UNSUPPORTED-FEATURE`、llvm-ir 报 `E-NATIVE-UNSUPPORTED-INST`）；c11-emit 渲染 `, ...` 签名（定义/前向/外部变参原型）与 clang `__builtin_va_*`（切片 C）；`reject_variadic_definitions` 退役。`tests/c_variadic_defs.rs` 12 项、`tests/ir_va_builtins.rs` 10 项，`tests/abi_cc07_varargs.rs` 03/05 与 `tests/c_variadic_prototypes.rs` 翻转为接受。§2.1/§5.7/§9/§10/§12/§15.4 同步。 |
