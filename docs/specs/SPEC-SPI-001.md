<!-- SuperProject template v0.1.0 -->
# SPEC-SPI-001：通用多语言前端 SPI（`LanguageFrontend`）与第三语言零侵入证明

| 字段 | 值 |
|---|---|
| 需求 ID | P4-SPI（M0–M4） |
| 状态 | M0 已批准（2026-12-03） |
| 验收人 | 用户与编译器架构师 |
| 来源 | 0.4 平台化升级需求、`ADR-014` |
| OMTM | 两语言确定性闭环通过率（2/2 零回归）+ `frontend_spi_contract` 门 |
| 技术约束 | 零侵入核心（第三语言不得修改 `utiny-core`/`utiny-ir`/`utiny-driver`/`utiny-cli` 业务代码）、`Send + Sync` 线程安全、零新增第三方依赖 |

> **路径注记（2026-12-06，[ADR-019](../decisions/adr/ADR-019-frontend-crate-split-and-module-boundaries.md)）**：`crates/utiny-frontends` 已按职责拆成九个 workspace 内部 crate，本规格的验收条款与所述行为不变。下文的 `crates/utiny-frontends/src/minilang/` 现为 `crates/utiny-frontend-minilang/src/`，由组合根 `utiny-frontends` 以 `pub use utiny_frontend_minilang as minilang;` 回导出；`utiny_frontends::spi::*`、`utiny_frontends::registry::FrontendRegistry` 等路径照旧有效。此后新增语言的做法：实现放进自己的 `utiny-frontend-<lang>` crate（只依赖 `utiny-frontend-spi`、`utiny-stdlib`、`utiny-ir`、`utiny-core`），在组合根回导出并在 `FrontendRegistry::builtin()` 注册 1 行；`crates/utiny-frontends/src/` 只留 `lib.rs`、`registry.rs`、`stdlib.rs`（`TEST-LAYOUT-03`）。

## EARS

- **AC-SPI-01（统一 `LanguageFrontend` Trait 与 `ProfileDescriptor`）**：WHEN 任意语言前端接入 `UTinyCompiler`，THEN 该前端只需实现 `utiny_frontends::spi::LanguageFrontend` Trait 并提供 `ProfileDescriptor`、`FrontendCapabilities`、依赖提取、单元/项目编译（支持多错误 `DiagnosticBag` 与 `AnalysisFacts`）、诊断规则 `explain_rules` 与 `build_suggestions`，即可注册到 `FrontendRegistry`。
- **AC-SPI-02（消除核心 crate 语言硬编码分发）**：WHEN `utiny-core`、`utiny-ir`、`utiny-driver` 与 `utiny-cli` 处理 profile 校验、目标配对、工作区头文件捕获、依赖图构建、波次并行调度、早截断缓存、IR v2 校验、语义查询、验证计划与能力矩阵时，THEN 系统 SHALL 通过 `ProfileDescriptor` 与 `FrontendRegistry` 元数据驱动分发，消除 `project.rs`/`workspace.rs`/`driver/lib.rs`/`graph.rs`/`parallel.rs`/`cache.rs`/`ir/v2/{verify,module,artifact}.rs` 中封闭的 6-profile 硬编码枚举分发。
- **AC-SPI-03（既有 6 Profile 零回归迁移）**：WHEN `c0-safe/0.1`、`go0/0.1`、`c11/0.2`、`go1/0.2`、`c11/0.3`、`go1/0.3` 全部迁移注册到 `FrontendRegistry::builtin()`，THEN 全部既有 `0.1`/`0.2`/`0.3` 测试（含 `compiler_cli`、`compiler_oracle`、`ir_vm`、`incremental_parity`、`verification`、`harness`、`m6_cli`、`v03_m1..m6`）SHALL 100% 零回归通过；未注册 profile（如 `c0-unknown/0.1`、`future/0.1`）继续被确定性拒绝（`E-PROJECT-UNKNOWN-PROFILE` / `E-ARTIFACT-PROFILE`）。
- **AC-SPI-04（参考第三语言零侵入端到端证明）**：WHEN 新增参考第三语言 `minilang/0.1` 仅在 `crates/utiny-frontends/src/minilang/` 实现 `LanguageFrontend` 并在 `FrontendRegistry::builtin()` 添加 1 行注册项，且**零改动 `utiny-core`、`utiny-ir`、`utiny-driver`、`utiny-cli` 业务代码**，THEN `minilang/0.1` SHALL 自动通过 `frontend_spi_contract` 套件验证以下全套能力：
  1. `capabilities` 与 `project.inspect`（含多模块工作区清单）；
  2. `rustc` 级多错误恢复、毒化级联抑制、稳定 `fingerprint`、`location`、全量 `diagnostic.explain` 与 `machine_applicable` 补丁建议；
  3. `graph`（JSON + DOT）、Tarjan SCC 循环依赖检测（`E-DEP-CYCLE`）与 `impact --transitive`；
  4. 波次并行 `--jobs 1 == 2 == 4 == 8` 产物与诊断字节级一致；
  5. 跨进程持久化 `.utmod` 缓存与私有实现改动 Early Cutoff（零重编下游模块，与 `--full` 等价）；
  6. 确定性 IR v2 链接、`verify_ir_v2`、`.utir` 落盘与脱离源码在 `utiny-vm64-v2` 运行及 `verify` 证据绑定；
  7. `query`（`symbol`/`type`/`references`/`calls`/`dependencies`）语义查询；
  8. 内存 `overlay` 预检、`loop_delta` 进展/震荡检测、`action_plan` 与 `--format jsonl` 事件流。
- **AC-SPI-05（注册表唯一性与确定性）**：WHEN 向 `FrontendRegistry` 重复注册同一 `profile` ID，THEN `register()` SHALL 返回确定性错误 `E-SPI-DUPLICATE-PROFILE`；`FrontendRegistry::profiles()` 与 `all_explain_rules()` SHALL 按规范字典序返回。

## Given-When-Then

### SPI-01：第三语言零核心修改全链路编译与运行
- Given 多模块 `minilang/0.1` 项目（`util` 导出 `pub fn double(x: i32) -> i32` + 私有 `fn bias() -> i32`；`app` 导入 `util` 并定义 `fn main() -> i32`）
- When 通过通用 `utiny` CLI 依次执行 `capabilities`、`project inspect`、`graph`、`build --jobs 4`、`run --artifact`
- Then 无须任何 `minilang` 特化分支存在于 `utiny-driver`/`utiny-ir`/`utiny-cli`，全程成功并在 `utiny-vm64-v2` 返回精确 `i32` 结果；仅修改 `util` 私有函数体时 `app` 触发 Early Cutoff 磁盘命中。

### SPI-02：第三语言开箱享有 `rustc` 诊断 + Overlay + Loop Delta
- Given 含 2 处独立类型错误与 1 处毒化级联语句的 `minilang/0.1` 源码
- When 调用 `check`、`diagnostic explain` 与 `check --overlay`
- Then 正确返回 2 条根因诊断、`suppressed_cascade_count == 1`、`machine_applicable` 补丁，并在不改写磁盘的前提下通过 `--overlay` 验证补丁使 `loop_status == "progressing"`。

## 五层规格

- 战略层：将 `UTinyCompiler` 从“双语言硬编码编译器”升级为“语言无关的确定性编译与 Agent 反馈平台”，使任意新语言实现前端 SPI 即获全栈红利。
- 范围层：`ProfileDescriptor`、`LanguageFrontend`、`FrontendRegistry`、C0/Go0/C11/Go1 全迁移、通用 `ModularV2` 并行与链接管道、参考第三语言 `minilang/0.1` 与统一契约套件；不做动态 `.so`/`.dylib` ABI 插件热加载或 FFI 跨语言互调。
- 结构层：`LanguageFrontend (C0 | Go0 | C11 | Go1 | MiniLang | ...) -> FrontendRegistry -> utiny-core ProfileCatalog -> Generic Driver (Graph / Wave Parallel / Early Cutoff Cache / Linker / Verify / Overlay / LoopEngine) -> utiny-ir / utiny-vm / utiny-cli`。
- 框架层：静态 Rust Trait 对象注册表（`Arc<dyn LanguageFrontend>`），无 `unsafe`，全线程安全（`Send + Sync`）。
- 表现层：N/A（Rust SPI 与通用 CLI）。

## 验收与追溯

- 验证命令：`cargo test --locked --workspace --test frontend_spi_contract`、`cargo test --locked --workspace --all-targets`、以及 `git diff` 核验波次 2 零改动核心 crate。
- 验收测试 ID：`TEST-SPI-REG-01`、`TEST-SPI-MIGRATE-01`、`TEST-SPI-MINILANG-E2E-01`、`TEST-SPI-MINILANG-DIAG-01`、`TEST-SPI-MINILANG-GRAPH-PAR-01`、`TEST-SPI-MINILANG-LOOP-01`。
