# 证据 · T20 全工作区 Crate 依赖白名单 + self-check 纯 Rust 化（OPT-07 · Wave 2）

- 日期：2026-12-10 · 分支 refactor/driver-process-launcher · 任务：docs/tasks.md T20（前置 T14/T15 均已闭）
- 契约：写入边界 `tests/crate_file_layout.rs`、`tests/schema_self_check.rs`、`scripts/self-check.sh`；验收 = 全工作区 crate 依赖白名单全绿 + 无 node 环境 `bash scripts/self-check.sh` exit 0。

## 红态（实现前，/tmp/t20_red.log，RED_EXIT=101）

- TEST-LAYOUT-09 红：`utiny-query: crate is not in the dependency whitelist`（故意漏登记，证明「新增 crate 必须登记」路径可拦）；07/08 存量绿。
- TEST-SCHEMA-02 红：`scripts/self-check.sh still depends on node`（改前脚本含 node heredoc）；TEST-SCHEMA-03 红：ci.yml 布局门缺 schema_self_check；01/04 绿。

## 实现（四文件）

1. `tests/crate_file_layout.rs`（169→266 行）：TEST-LAYOUT-09 —— `ALLOWED_DEPENDENCIES` 19 条（根包 `.` 含 dev serde_json；`utiny-query` 空表＝隔离层无依赖；第三方全集 rayon/serde/serde_json/sha2）。段解析器显式枚举 `[dependencies]`/`[dev-dependencies]`/`[build-dependencies]`/`[target.*.dependencies]`，**排除 `[workspace.dependencies]` 集中表**（首版 `ends_with("dependencies]")` 误把集中表全量算进根包，实跑暴露后修正）。双向集合相等：未登记 crate 拦截 + 多余依赖拦截 + 声明缺失拦截。
2. `tests/schema_self_check.rs`（新建 120 行）：TEST-SCHEMA-01 diagnostic-json Schema 纯编译器形状（6 必需键 + 9 个 Agent/Harness 禁用字段 + additionalProperties==false，原 node 断言逐条等价移植）；02 self-check.sh 零 `node` 字样；03 ci.yml 布局门含 crate_file_layout/frontend_crate_layout/schema_self_check 四目标；04 INSTANCE.md ≤80 行。
3. `scripts/self-check.sh`：node heredoc → `cargo test --locked --workspace --test schema_self_check`（注释措辞避免字面 node，TEST-SCHEMA-02 会拦）。
4. `.github/workflows/ci.yml` L55：布局门补 `--test schema_self_check`。

## 绿态（实测）

- 契约命令三套：crate_file_layout **3 passed**（07/08/09）、frontend_crate_layout **6 passed**、schema_self_check **4 passed**（01–04）。
- `bash scripts/self-check.sh` → `PASS: self-check`，exit 0（内嵌 cargo test schema_self_check）。
- cargo fmt --all --check OK；cargo clippy --workspace --all-targets -D warnings OK（7.27s）；文件行数 266/120 均在 300 行棘轮内。
- 全仓回归（tee 实测）：**144 块 905 passed / 0 failed / 1 ignored**（基线 143 块 900 passed + T20 新契约 5：TEST-LAYOUT-09 与 TEST-SCHEMA-01..04）。

## 边界与留痕

- 无 lib/ 改动、零新增第三方依赖（R5）；写边界内四文件 + docs/tasks.md 勾选行 + 本证据文档。
- 教训：bash 双引号 heredoc 内 python `"\\n"` 落盘为字面反斜杠导致 169 行语法错——文件拼接用真实换行；fmt 对超宽数组强制竖排，格式化后再跑验证链。
