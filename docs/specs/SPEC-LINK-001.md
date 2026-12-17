<!-- SuperProject template v0.1.0 -->
# SPEC-LINK-001：模块分离编译（`.utmod`/`.utlib`）、确定性 IR 链接器与虚拟标准库

| 字段 | 值 |
|---|---|
| 需求 ID | P3-LINK（M3–M4） |
| 状态 | M0 已批准，2026-12-03 |
| 验收人 | 用户、编译器架构师 |
| 来源 | 用户工程化升级需求、ADR-010 |
| OMTM | 两语言确定性闭环通过率 |
| 技术约束 | Rust 2024、全链路 IR 校验前置、确定性虚拟标准库（零宿主系统调用泄露） |

## 1. EARS 验收需求

- **AC-LINK-01（独立模块产物 `.utmod`）**：WHEN 单独编译一个 C 翻译单元或 Go 包，THEN 编译器 SHALL 产出经校验的自包含模块产物 `.utmod`（格式 `utiny.mod.v1`），包含规范化 `module_id`、`InterfaceDigest`、局部 `TypeTable`、导出符号表（函数/类型/全局/方法/接口/泛型模板摘要）、导入外部符号引用表、模块内 `FunctionIrV2` 与内容校验摘要。
- **AC-LINK-02（确定性库归档 `.utlib`）**：WHEN 将一组 `.utmod`（含标准库模块或用户多模块库）归档，THEN 系统 SHALL 生成内容寻址、成员按 `module_id` 规范排序的 `.utlib`（格式 `utiny.lib.v1`），重复打包字节级一致。
- **AC-LINK-03（确定性 IR 链接器）**：WHEN 链接多个 `.utmod` 与 `.utlib`（含按需链接的虚拟标准库），THEN IR 链接器 SHALL 按依赖图确定性拓扑序完成：
  1. 跨模块 `TypeTable` 归一化合并与 `TypeId` 重映射；
  2. 跨模块函数索引、全局符号、Go `ITableDef` 与 `init()` 调度链合并；
  3. 链接期完备校验：重复外部符号（`E-LINK-DUPLICATE-SYMBOL`）、未解析符号（`E-LINK-UNRESOLVED-SYMBOL`）、跨模块签名/类型不匹配（`E-LINK-SIGNATURE-MISMATCH`）、缺失/非法入口（`E-LINK-ENTRY`）；（N-01，2026-12-18 澄清：上述链接期校验——含 `E-LINK-ENTRY`——仅在执行 IR 链接时发生；`--emit obj|llvm-ir|c11` 对无入口程序的非链接发射形态不进入链接器，见 `SPEC-NATIVE-001` AC-NATIVE-12。批准状态：编排者依据规格原文裁定，用户裁决待确认）
  4. **强制对链接后的完整 `ProgramIrV2` 执行 `verify_ir_v2` 后方可发布 `.utir`**，绝不跳过整程序校验。
- **AC-LINK-04（可编译链接的确定性虚拟标准库）**：WHEN `c11/0.3` 源码 `#include <...>` 或 `go1/0.3` 源码 `import "..."` 引用核心确定性标准库，THEN 编译器 SHALL 解析到由本编译器自身编译归档为带版本与内容摘要 `.utlib` 的虚拟标准库，并按需链接进入目标 `.utir`；标准库清单如下：
  - **C11 核心虚拟标准库**：`<stddef.h>`、`<stdint.h>`、`<stdbool.h>`、`<limits.h>`、`<float.h>`、`<stdarg.h>`、`<ctype.h>`、`<string.h>`（`memcpy`/`memmove`/`memset`/`memcmp`/`strlen`/`strcmp`/`strncmp`/`strcpy`/`strncpy`/`strchr`/`strstr`）、`<stdlib.h>`（`malloc`/`calloc`/`realloc`/`free`/`abs`/`labs`/`atoi`/`strtol`/`strtod`/`qsort`）、`<math.h>`（`fabs`/`floor`/`ceil`/`sqrt`/`pow`/`fmod`/`isnan`/`isinf`/`sin`/`cos`）、`<stdio.h>`（确定性内存/输出缓冲子集：`snprintf`/`sprintf`/`printf`/`puts`/`putchar`）。
  - **Go 核心虚拟标准库**：`errors`、`math`、`strings`、`bytes`、`strconv`、`sort`、`slices`、`maps`、`unicode/utf8`、`fmt`（确定性输出缓冲子集：`Sprint`/`Sprintf`/`Sprintln`/`Print`/`Printf`/`Println`）。
- **AC-LINK-05（确定性 VM 输出缓冲与宿主隔离）**：WHEN 链接标准库的程序在 `utiny-vm64-v2` 上执行并写入标准输出/标准错误，THEN VM SHALL 将字节捕获到有界确定性缓冲区（受 `max_output_bytes` 约束，默认 1 MiB），作为运行结果 `stdout` / `stderr` 字段与返回值一并绑定快照返回，不依赖宿主终端状态；任何涉及宿主文件系统、网络、环境变量、真实时钟或 OS 进程的标准库包/函数（如 Go `os`/`net`/`http`/`time`/`exec`、C `fopen`/`system`/`time`）SHALL 显式返回 `E-UNSUPPORTED-FEATURE` 并标注 `recognized_unsupported`。

## 2. Given-When-Then 核心场景

### LINK-01：多 TU 分离编译与链接期错误拦截
- Given `a.c` 声明 `extern int add(int, int);` 并调用，`b.c` 定义 `double add(double, double)`
- When 分别编译为 `a.utmod` 与 `b.utmod` 后执行链接
- Then 链接器拒绝发布 `.utir` 并返回 `E-LINK-SIGNATURE-MISMATCH`，附两处声明/定义源范围。

### LINK-02：虚拟标准库端到端确定性输出
- Given Go 程序导入 `"fmt"`、`"strings"`、`"sort"` 并调用 `fmt.Println(strings.Join(xs, ","))`
- When 编译链接为 `.utir` 后在 `utiny-vm64-v2` 连续运行 5 次
- Then 每次运行的 `stdout` 字节与 `.utir` 摘要完全一致，且与原生 `go run` 的 stdout 一致。

## 3. 新增稳定错误码（M3–M4）

- `E-MOD-DECODE` / `E-MOD-DIGEST` / `E-MOD-FORMAT`：`.utmod`/`.utlib` 解码、格式或内容摘要校验失败。
- `E-LINK-UNRESOLVED-SYMBOL` / `E-LINK-DUPLICATE-SYMBOL` / `E-LINK-SIGNATURE-MISMATCH` / `E-LINK-ENTRY` / `E-LINK-TYPE-CONFLICT`：IR 链接器符号与类型冲突诊断。
- `E-VM-OUTPUT-BUDGET`：确定性 `stdout`/`stderr` 缓冲超过 `max_output_bytes` 限制。

## 4. 五层规格与追溯

- 战略层：实现大项目独立编译、库复用与确定性虚拟标准库生态支撑。
- 范围层：`.utmod`/`.utlib`、确定性 IR 链接器、C11/Go 核心计算与文本虚拟标准库、VM 确定性输出缓冲；不做原生 ELF/Mach-O 链接或宿主 POSIX/网络系统调用。
- 结构层：`Module Frontend → Verified .utmod / .utlib → Deterministic IR Linker (TypeRemap + SymResolve + InitMerge) → verify_ir_v2 → .utir → utiny-vm64-v2 (with stdout/stderr buffer)`。
- 框架层：沿用 `utiny.ir.v2` 校验器与 `utiny-vm64-v2` 句柄内存模型，零破坏既有 `.utir` v1/v2 解码。
- 表现层：N/A（无 UI）。
- 验收 ID：`TEST-M3-MOD-*`、`TEST-M3-LINK-*`、`TEST-M4-STDLIB-*`。
