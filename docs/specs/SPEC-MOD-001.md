<!-- SuperProject template v0.1.0 -->
# SPEC-MOD-001：大项目生态自动发现、C11 预处理与 Go 多包导入

| 字段 | 值 |
|---|---|
| 需求 ID | P3-MOD（M0–M6） |
| 状态 | M0 已批准，2026-12-03 |
| 验收人 | 用户、编译器架构师与 Harness 维护者 |
| 来源 | 用户工程化升级需求、ADR-009 |
| OMTM | 两语言确定性闭环通过率（含大项目与真实开源仓库对照） |
| 技术约束 | Rust 2024（≥ 1.85）、严格隔离 `0.1`/`0.2` 基线、离线确定性、`SnapshotId` 不可变冻结 |

## 1. Profile 隔离与向后兼容边界

- 既有 `c0-safe/0.1`、`go0/0.1`（`utiny-vm32-v1` / `utiny.ir.v1`）与 `c11/0.2`、`go1/0.2`（`utiny-vm64-v2` / `utiny.ir.v2`）单包显式 manifest 行为**永久冻结、零变化**。
- 新能力通过 **`c11/0.3`** 与 **`go1/0.3`** profile（或扩展工作区清单 schema `manifest_version: 2`）启用，目标虚拟机仍为确定性 `utiny-vm64-v2`（扩展 stdout/stderr 确定性缓冲与标准库原语，见 `SPEC-LINK-001`）。

## 2. EARS 验收需求

- **AC-MOD-01（工作区清单与生态自动发现）**：WHEN 用户提供扩展 `project.json`（含 `modules`/`include_dirs`/`defines`/`stdlib`/`discovery` 字段）或指向含 `go.mod` / `compile_commands.json` 的项目根目录，THEN `utiny-core` 与 `utiny-driver` SHALL 在本地离线模式下确定性发现全部源码文件、头文件、包目录与编译参数，按规范化相对路径字典序冻结为单一不可变 `SnapshotId`。
- **AC-MOD-02（路径安全与离线红线）**：WHEN 自动发现或显式配置遇到逃逸项目根目录的路径、非法符号链接、重复物理文件、缺失文件、重复模块名或未知远程模块依赖，THEN 系统 SHALL 拒绝编译并返回确定性 `E-PROJECT-*` / `E-IMPORT-*` 诊断，严禁编译器本体发起网络请求或读取项目根外文件。
- **AC-MOD-03（C11 预处理器）**：WHEN 编译 `c11/0.3` 翻译单元且源码包含 `#include "..."`/`<...>`、`#define`（对象宏、函数宏、`#` 字符串化、`##` 粘贴）、`#undef`、`#if`/`#ifdef`/`#ifndef`/`#elif`/`#else`/`#endif`（含 `defined(...)`、整型常量表达式）或 `#pragma once`，THEN 预处理器 SHALL 按确定性搜索序（当前目录 → `-I` 路径 → 确定性虚拟标准库头文件）展开并保留**宏展开点 + 原始定义点**双重源映射；发生语法或类型错误时诊断 SHALL 同时携带调用点 `primary` 与宏定义/头文件 `related` 范围。
- **AC-MOD-04（Go 多包导入与初始化序）**：WHEN 编译含多个包目录的 `go1/0.3` 工作区（基于 `go.mod` 模块路径或扩展清单），THEN 前端 SHALL 支持跨包标准导入、别名导入（`import a "p"`）、点导入（`import . "p"`）与空白导入（`import _ "p"`），强制执行 Go 大小写导出可见性规则（`E-IMPORT-UNEXPORTED`），并按确定性依赖拓扑序安排包级 `var` 初始化与 `init()` 函数执行。
- **AC-MOD-05（循环导入静态拦截）**：WHEN Go 包依赖图存在有向环（含自环与多跳环），THEN 编译器 SHALL 在链接前静态拒绝并返回 `E-DEP-CYCLE` 诊断，包含按规范顺序排列的完整环路径与引入点源范围。
- **AC-MOD-06（宏/导入保护上限）**：WHEN C 头文件包含深度 > `64`、宏展开深度 > `64` 或预处理展开字节数超过预算，THEN 预处理器 SHALL 返回确定性 `E-PP-DEPTH` / `E-PP-CYCLE` / `E-PP-BUDGET` 诊断，不得栈溢出或无限循环。

## 3. Given-When-Then 核心场景

### MOD-01：Go `go.mod` 自动发现与多包跨导入
- Given 含 `go.mod`（`module example.com/app`）与 `cmd/main.go`、`pkg/mathx/add.go`、`pkg/fmtutil/fmt.go` 的本地目录
- When 运行 `utiny --format json project inspect --root <dir>` 与 `utiny build --root <dir> --out app.utir`
- Then 自动发现 3 个包并冻结确定性 `SnapshotId`；跨包调用导出符号成功，访问未导出小写符号报 `E-IMPORT-UNEXPORTED`；重复调用产生字节级一致的 `SnapshotId` 与 `.utir`。

### MOD-02：C11 `compile_commands.json` 发现与宏展开诊断
- Given 含 `compile_commands.json`（指定 `-I include -D MODE=2`）与 `include/cfg.h`、`src/a.c`、`src/b.c` 的项目
- When 使用 `utiny build --compile-commands compile_commands.json --out out.utir`
- Then 正确按 `-I` 与 `-D` 预处理并编译链接；当宏展开体内触发类型错误时，诊断 `primary` 指向宏展开调用点，`related` 指向宏定义位置。

## 4. 新增稳定错误码（M1–M2）

- `E-PROJECT-DISCOVERY`：生态配置文件（`go.mod` / `compile_commands.json`）解析失败或无合法编译单元。
- `E-PROJECT-MODULE-DUP`：工作区内存在重复模块/包路径。
- `E-PP-INCLUDE-NOT-FOUND`：`#include` 头文件在当前目录、`-I` 与虚拟标准库中均不存在。
- `E-PP-DIRECTIVE` / `E-PP-EXPR` / `E-PP-DEPTH` / `E-PP-CYCLE`：C11 预处理指令语法、条件表达式、嵌套深度或循环包含错误。
- `E-IMPORT-NOT-FOUND` / `E-IMPORT-UNEXPORTED` / `E-IMPORT-EXTERNAL-UNSUPPORTED`：Go 导入包不存在、访问未导出符号或引用未本地化的外部远程模块。
- `E-DEP-CYCLE`：包/模块级循环依赖（附完整 SCC 环路径）。

## 5. 五层规格与追溯

- 战略层：打通真实多文件/多包 C11 与 Go 工程进入 `UTinyCompiler` 的入口瓶颈。
- 范围层：生态自动发现、离线快照冻结、C11 预处理器、Go 多包导入与 `init()` 拓扑序；本期不做在线拉取外部 Go/C 包管理器（`go get`/Conan/vcpkg）。
- 结构层：`Workspace Discovery (project.json | go.mod | compile_commands.json) → Immutable WorkspaceSnapshot → C11 Preprocessor / Go Package Loader → Module AST/HIR`。
- 框架层：保持 `0.1`/`0.2` 既有接口与 `Snapshot` 零破坏，新增 `WorkspaceManifest` 与 `WorkspaceSnapshot`。
- 表现层：N/A（无 UI；CLI + JSON v1）。
- 验收 ID：`TEST-M1-DISCOVERY-*`、`TEST-M2-C11-PP-*`、`TEST-M2-GO1-IMPORT-*`。
