# ADR-009：工作区生态发现、C11 预处理器与 Go 多包导入架构

- 状态：M0 已批准（2026-12-03）
- 日期：2026-12-03
- 关联规格：`SPEC-MOD-001`、`SPEC-CAP-001`

## 背景与问题
当前 `utiny-core::project::Manifest` 仅支持显式扁平 `files: Vec<String>`（`#[serde(deny_unknown_fields)]`），且 `c11/mod.rs` 遇到 `#`、`go1/mod.rs` 遇到 `import` 均直接报 `E-UNSUPPORTED-FEATURE`。这使真实多目录/多头文件/多包 C11 与 Go 项目无法直接编译，也阻碍构建模块级依赖图与增量复用。

## 决策

### 1. 向后兼容的工作区输入与自动发现模型
- **保留 `Manifest`（`0.1` / `0.2`）不变**：`c0-safe/0.1`、`go0/0.1`、`c11/0.2`、`go1/0.2` 继续严格要求显式 `files`，保持 `AC-CAP-04` 与所有既有测试 100% 兼容。
- **新增 `WorkspaceManifest` 与 `WorkspaceSnapshot`（用于 `c11/0.3`、`go1/0.3`）**：
  - 入口形态支持 3 种显式来源（严禁隐式读环境变量或跨出项目根）：
    1. **扩展 `project.json`**：支持可选字段 `discovery`（`"explicit" | "go_mod" | "compile_commands"`）、`include_dirs: Vec<String>`、`defines: BTreeMap<String, String>`、`modules: Vec<ModuleSpec>`、`stdlib: bool`（默认 `true`）、`entry_module: Option<String>`。
    2. **Go `go.mod` 适配器**（`--root <dir>` 或 `discovery: "go_mod"`）：解析 `module <path>` 与 `go <ver>`，离线递归扫描项目根下非隐藏、非 `vendor`/非 `testdata` 目录的 `.go` 源文件（默认跳过 `*_test.go` 与不符合当前虚拟目标 `//go:build` 约束的文件），按相对目录分组为规范化包 `PackageSpec { import_path, dir, files }`。
    3. **C `compile_commands.json` 适配器**（`--compile-commands <path>` 或 `discovery: "compile_commands"`）：解析 JSON 数组中的 `directory`/`file`/`arguments`（或 `command`），提取根内翻译单元路径、`-I` 包含目录与 `-D`/`-U` 宏定义，忽略优化/警告类非语义标志并在 `project.inspect` 中透明报告。
  - **冻结不可变 `WorkspaceSnapshot`**：
    - 捕获所有参与编译的源文件、可被包含的根内头文件、包元数据与编译参数；
    - 全部路径规范化为根相对 POSIX 路径并按字典序排序；
    - `SnapshotId = sha256(profile || target || data_model_version || stdlib_digest || sorted(modules, files, defines, include_dirs))`；
    - 严格拒绝符号链接逃逸与根外路径（`E-PROJECT-PATH-ESCAPE` / `E-PROJECT-NONREGULAR-FILE`）。

### 2. C11 预处理器架构（`crates/utiny-frontends/src/c11/preproc.rs`）
- 独立于词法/语法分析的前置阶段，产出 `PreprocessedUnit { tokens, source_map, included_headers, used_macros }`：
  - **指令覆盖**：`#include "..."`（当前目录 → `-I` → 虚拟标准库）、`#include <...>`（`-I` → 虚拟标准库）、`#define`（对象宏与带参函数宏、变参 `__VA_ARGS__`、`#` 字符串化、`##` 粘贴、防自递归蓝染 hide-set 算法）、`#undef`、`#if`/`#ifdef`/`#ifndef`/`#elif`/`#else`/`#endif`（完整 C 常量表达式求值与 `defined(X)`）、`#pragma once`、行拼接 `\\\n`、标准预定义宏（`__STDC__=1`、`__STDC_VERSION__=201112L`、`__UTINY_VM64__=1`、`__LINE__`、`__FILE__`）。
  - **双重源映射**：每个展开后 token 记录 `expansion_span`（宏调用点）与 `origin_span`（宏定义或头文件原位置），错误诊断自动附加 `related` 指向原始定义处。
  - **确定性预算**：最大包含深度 64、最大宏展开深度 64、单 TU 预处理输出上限 16 MiB（可配置），超限返回 `E-PP-DEPTH` / `E-PP-BUDGET`。

### 3. Go 多包导入与 `init()` 确定性拓扑（`crates/utiny-frontends/src/go1/packages.rs`）
- **导入解析顺序**：
  1. 虚拟标准库精确匹配（如 `"fmt"`、`"strings"`、`"sort"`、`"unicode/utf8"` 等）；
  2. 当前 `go.mod` 模块前缀匹配（如 `"github.com/TheAlgorithms/Go/constraints"` → 映射到工作区内目录 `constraints/`）；
  3. 其余未本地化的外部包明确返回 `E-IMPORT-EXTERNAL-UNSUPPORTED`（绝不隐式联网下载）。
- **语义规则**：
  - 支持 `import "p"`、`import alias "p"`、`import . "p"`、`import _ "p"` 及分组 `import (...)`；
  - 跨包标识符解析仅允许访问首字母大写的导出符号（函数、类型、结构体字段、方法、常量、包级变量），否则报 `E-IMPORT-UNEXPORTED`；
  - 支持包级 `var` 初始化（按依赖拓扑序收集入包级 synthetic `__pkg_init$<pkg>` 函数）与用户声明的多个 `init()` 函数（同包内按文件名字典序与出现序执行，跨包按导入 DAG 确定性拓扑序在 `main.main()` 前执行）；
  - 环检测在解析全部包 `import` 头后立即通过 Tarjan SCC 执行，有环时报 `E-DEP-CYCLE`。

## 备选方案与权衡
- 曾考虑在预处理阶段调用外部 `clang -E`：放弃，因为会引入宿主平台头文件（macOS SDK vs glibc）非确定性与宿主机环境依赖，破坏 C4 确定性原则。自研纯 `std` C11 预处理器 + 虚拟标准库头文件可保证跨主机 100% 比特级一致。
