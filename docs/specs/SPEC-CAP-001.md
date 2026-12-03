<!-- SuperProject template v0.1.0 -->
# [DEPRECATED 2026-12-03] SPEC-CAP-001：能力发现与项目检查

| 字段 | 值 |
|---|---|
| 需求 ID | P0-CAP |
| 状态 | G2 已确认，2026-12-01 |
| 验收人 | 用户与 Harness 维护者 |
| 来源 | docs/product/prd/capabilities-and-inspect.md |
| OMTM | 两语言确定性闭环通过率 |
| 技术约束 | Rust 2024、Rust 1.85、CLI + Rust 库、JSON v1 |

## EARS

- AC-CAP-01：WHEN 请求 capabilities 且语言 profile、目标和操作筛选有效，THEN 系统 SHALL 返回支持状态、版本、特性 ID、限制和解释。
- AC-CAP-02：WHEN 请求 project.inspect 且清单含显式有效文件，THEN 系统 SHALL 捕获输入并返回快照、文件和有效约束，且 SHALL NOT 生成 IR。
- AC-CAP-03：WHEN 语言、目标、路径或清单无效，THEN 系统 SHALL 返回分类诊断、输入范围和修复方向。
- AC-CAP-04：WHEN 请求来自隐式目录扫描或环境覆盖，THEN 系统 SHALL NOT 接受未列入清单的输入。

## Given-When-Then

### CAP-01 有效能力查询

- Given 已知 c0-safe/0.1 与 utiny-vm32-v1
- When 调用 capabilities
- Then 返回 supported 和版本化能力 ID
- And 不创建 IR

### CAP-02 无效清单

- Given 清单含缺失文件或路径穿越
- When 调用 project.inspect
- Then 返回 project_config 诊断并不产生可执行产物

## 五层规格

- 战略层：支撑 OMTM 的发现步骤。
- 范围层：能力查询、清单捕获和约束来源。只读检查、不做隐式扫描。
- 结构层：Request → capture → constraints → response。
- 框架层：CLI 与库共用 Driver，机器输出为单响应 JSON。
- 表现层：N/A（无 UI）。

## 验收与追溯

验证命令：cargo test --locked --workspace --all-targets。证据绑定输入快照。未知用户行为证据见 ../research/unknowns.md。

## 0.3 修订草案（待人工批准，2026-12-03）

- **AC-CAP-04 兼容扩展**：`0.1`（`c0-safe/0.1`、`go0/0.1`）与 `0.2`（`c11/0.2`、`go1/0.2`）继续严格遵守原 `AC-CAP-04`（仅接受显式 `files` 清单，拒绝隐式目录扫描与环境覆盖）。在 `c11/0.3` / `go1/0.3`（见 `SPEC-MOD-001` 与 `ADR-009`）中，允许经由显式调用的生态配置适配器（`--root` 解析 `go.mod`、`--compile-commands` 解析 `compile_commands.json` 或扩展清单 `discovery` 字段）离线扫描项目根内源码与头文件并冻结为不可变 `SnapshotId`；仍严格禁止隐式环境变量覆盖、越出项目根的路径访问、符号链接逃逸与编译器本体联网。
