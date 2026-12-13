# ADR-010：独立模块 IR（`.utmod`/`.utlib`）、确定性链接器与虚拟标准库架构

- 状态：M0 已批准（2026-12-03）
- 日期：2026-12-03
- 关联规格：`SPEC-LINK-001`、`SPEC-TYPE-002`

## 背景与问题
在 `0.2` 基线中，C11 与 Go1 前端将所有文件在单次调用内直接降级为整程序 `ProgramIrV2`，没有模块级中间表示，无法独立编译缓存单个翻译单元/包，也无法预编译链接可复用的标准库归档。

## 决策

### 1. 模块中间产物 `.utmod`（`utiny.mod.v1`）与归档 `.utlib`（`utiny.lib.v1`）
在 `crates/utiny-ir/src/v2/module.rs`（新增）定义：
- **`ModuleIrV2`（`.utmod` 载荷）**：
  - `module_id: String`（C 翻译单元规范路径 / Go 包完整 import path）
  - `language_profile: String`（`c11/0.3` / `go1/0.3`）
  - `interface_digest: String`（**仅**对导出符号名、规范化导出类型签名、导出结构体/接口布局、导出常量与导出泛型模板摘要求 SHA-256，**不包含**私有函数体与私有符号，作为 M5 Early Cutoff 判据）
  - `local_type_table: TypeTable`
  - `exports: Vec<ExportSymbol>`（函数、全局变量、类型、方法、接口、常量、泛型模板）
  - `imports: Vec<ImportSymbol>`（外部函数/全局变量引用，带期望签名 `TypeId` 与源范围）
  - `functions: Vec<FunctionIrV2>`（函数内外部调用使用 `CallExtern { import_idx }` / `LoadGlobal` / `StoreGlobal`）
  - `globals: Vec<GlobalDef>`（包级/文件级静态全局变量，支持初始值与只读标记）
  - `init_functions: Vec<usize>`（Go 包 `init()` 及包级 `var` 初始化入口索引）
  - `itables: Vec<ITableDef>`（模块内已解析虚表）
- **`.utmod` 校验前置**：模块写入磁盘缓存或进入链接器前，必须经过 `verify_module_ir_v2` 校验（局部 `TypeTable`、指令类型、栈形、导入/导出签名一致性与源范围）。
- **`.utlib` 归档**：将多个经校验的 `VerifiedModuleIrV2` 按 `module_id` 字典序打包，附 `stdlib_version`（若为标准库）与整体 `archive_digest`。

### 2. 确定性 IR 链接器（`crates/utiny-ir/src/v2/linker.rs`）
输入：按依赖图拓扑排序的模块集合 + 按需抽取的 `.utlib` 成员模块。
执行确定性 5 步链接流水线：
1. **符号表归并与冲突检测**：建立全局 `symbol_map: BTreeMap<String, (mod_idx, export)>`；重复强外部定义报 `E-LINK-DUPLICATE-SYMBOL`。
2. **外部引用解析与签名核对**：逐模块校验每个 `ImportSymbol` 在 `symbol_map` 中存在（否则 `E-LINK-UNRESOLVED-SYMBOL`）且规范化类型签名兼容（否则 `E-LINK-SIGNATURE-MISMATCH`），同时将所需标准库模块按传递闭包拉入链接集（Dead-Module Elimination 仅拉取可达模块）。
3. **跨模块 `TypeTable` 归一化合并与 `TypeId` 重映射**：从空 `TypeTable::new_v2()` 起，按模块拓扑序与局部 `TypeId` 顺序将每个局部类型递归重映射到全局 `TypeId`（对 `NominalId` 按 `(profile, module_id, name, def_digest)` 唯一去重），产出每个模块的 `type_remap: Vec<TypeId>`。
4. **指令重定位与全局合并**：
   - 将所有模块的 `globals`、`functions`、`itables` 映射到全局索引；
   - 重写每条指令中的 `TypeId`、`CallDirect`、`CallExtern` → `CallDirect(global_fn_idx)`、`LoadGlobal`/`StoreGlobal`、`ConstFunc`/`MakeClosure`/`MakeInterface`；
   - 若存在 Go `init_functions`（或 C 静态初始化），合成入口包装 `__utiny_entry` 按依赖拓扑序依次调用各包初始化函数，再调用 `main`（保持 `0.1`/`0.2` 直接以 `main` 为 `functions[0]` 不受影响）。
5. **整程序强校验**：调用既有 `verify_ir_v2(linked_program, profile)` 全面复验，通过后才封装发布 `.utir`。

### 3. 可编译链接的确定性虚拟标准库（`crates/utiny-frontends/src/stdlib/`）
- **分层实现**：
  - **底层 VM 确定性原语指令（`InstructionV2::BuiltinAt { op, source }`）**：仅覆盖无法纯源码高效/确定性表达的极少数原语：
    - `WriteStdout` / `WriteStderr`（写入 `VmOutputBuffer`，受 `max_output_bytes` 约束）；
    - `AllocBytes` / `ReallocBytes` / `FreeBytes`（直接路由到既有确定性 `MemoryStore` 句柄堆，支持 C `malloc`/`calloc`/`realloc`/`free`）；
    - `MathSqrt` / `MathFloor` / `MathCeil` / `MathPow` / `MathFmod` / `MathSin` / `MathCos`（规范化 NaN 输出，零平台差异）；
    - `FormatFloat` / `ParseFloat`（复用 `utiny-core::numerics::ExactFloat` 保证跨平台精确舍入与一致格式）。
  - **上层标准库源码（内嵌于编译器并在编译期/缓存中通过本编译器自编译为 `.utlib`）**：
    - C11：`<stddef.h>`、`<stdint.h>`、`<stdbool.h>`、`<limits.h>`、`<float.h>`、`<stdarg.h>`、`<ctype.h>`、`<string.h>`、`<stdlib.h>`、`<math.h>`、`<stdio.h>` 对应 `.h` 头文件与 `.c` 实现，编译归档为 `libc-utiny-v1.utlib`；
    - Go：`errors`、`math`、`strings`、`bytes`、`strconv`、`sort`、`slices`、`maps`、`unicode/utf8`、`fmt` 纯 Go 实现，编译归档为 `libgo-utiny-v1.utlib`。
- **VM 运行结果扩展**：`RunOutcome` 与 `VerificationPlan` 扩展可选 `stdout: String` / `stderr: String`（保持既有 `0.1`/`0.2` 仅在非空或显式请求时附加，零破坏既有 JSON schema 与断言）。

## 备选方案与权衡
- 曾考虑在 VM 内用 Rust 硬编码全部标准库函数而不生成 `.utlib`：放弃，因为无法验证“标准库独立编译、归档与按需链接”的真实链接器路径；采用“极小确定性 VM 原语 + 编译器自编标准库 `.utlib`”既保证了链接器与增量缓存的真实复用，又保持 100% 确定性。
