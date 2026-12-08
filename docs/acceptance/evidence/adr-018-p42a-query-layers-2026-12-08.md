# ADR-018 P4.2a — driver five-layer red-green query facade (2026-12-08)

## 目标

ADR-018 Phase 4（0.9-P4）支柱 6 第二交付物：把 `utiny-query` 红绿核心接进 `utiny-driver`，落五层查询门面（Signature / Body / Hir / Lir / Obj）。P4.2a 锁定门面语义契约——内容寻址失效、跨层依赖传递失效、工具链全局失效、同内容重发布保绿、逐出强制重算、未注册输入哨兵；把门面接到真实 Session 管线（analyze→hir→lir→obj 的产出/消费点）是后续 P4.2b，frontends/common 抽离是 P4.3。验收前提（ADR-018 支柱 6）：任意查询暖编译与 `--full --jobs 1` 字节级等价、外部 CLI 与诊断契约零回归——由 P4.2b 起逐层验证。

## 实现

- `crates/utiny-driver/src/query_layers.rs`（202 行，低于 300 行上限）：
  - `QueryLayer { Signature, Body, Hir, Lir, Obj }`，`kind()` 给出稳定 key 前缀与查询输入命名空间。
  - `QueryDep { Source(path), Layer(layer, id), Toolchain(build_id) }` → 输入 id `src:<path>` / `<kind>:<id>` / 单一稳定槽 `toolchain`（工具链依赖不按 build id 分槽，换工具链一次失效全部层）。
  - `QueryValue { Hir { module: Box<VerifiedModuleIrV2>, content_fingerprint }, Text(String), Bytes(Vec<u8>) }`：Hir 变体 Box 化（clippy large_enum_variant：VerifiedModuleIrV2 344B vs Text/Bytes 24B，Box 后 16B），内容指纹由生产者显式携带（P4.2b 生产点从模块身份计算）；Text/Bytes 按内容 FNV-1a 指纹。
  - `LayerState { Reuse(Arc<QueryValue>), Stale }`；`QueryStats { computed, reused, stale }`。
  - `QueryLayers { Mutex<QueryDb<Arc<QueryValue>>>, Mutex<QueryStats> }` 八方法：`new` / `set_source` / `set_toolchain` / `lookup` / `publish` / `evict_layer` / `stats` + `Default`。
  - `publish` 把未登记的依赖输入预注册为哨兵指纹 0（FNV-1a 空串指纹是 offset basis 0xcbf29ce484222325，永不为 0，无碰撞）——格在依赖输入首次注册前保持绿，注册即失效。
  - `lookup` 的 `expected: &[QueryDep]` 当前为声明式参数（P4.2b 接线时在生产点校验）；绿/红判定完全来自 cell 记录的依赖戳。
- `crates/utiny-driver/src/lib.rs`：注册 `mod query_layers` 并 `pub use`（QueryDep / QueryLayer / QueryLayers / QueryStats / QueryValue / LayerState）。
- `crates/utiny-driver/Cargo.toml`：加 `utiny-query.workspace = true`；`Cargo.lock` 仅追加 1 行依赖记录（路径依赖，零第三方 crate，R5 合规）。

## 红态

`cargo test --locked -p utiny-driver --test p42_query_layers`（/tmp/utiny-p42a-red.log，EXIT=101）：**0 passed / 6 failed**，全部 `not yet implemented: P4.2a`（todo! 存根 panic）。

契约测试 `tests/p42_query_layers.rs`（243 行，6 项）：

1. 首查 stale → publish → reuse，统计 (0,0,1) → (1,1,1)。
2. 源文件修改沿依赖链传递失效：上游 Hir 重发布前下游 Lir 保持绿，重发布后下游变红；无关 b 侧全程绿。
3. 换工具链（稳定槽指纹变化）全部层失效，重发布后恢复绿。
4. 同内容重 `set_source` 不失效（内容寻址），统计 (1,2,0)。
5. `evict_layer` 强制重算（computed==2），二次 evict 返回 false。
6. 未注册源依赖（哨兵 0）在 `set_source` 注册前保持绿、注册后失效。

## 绿态

三轮收敛（每轮真实输出落盘）：

- 第一轮：E0308 编译错——`publish` 的 `collect::<Vec<_>>()` 误带分号使块表达式退化为 `()`（/tmp/utiny-p42a-green.log）。
- 第二轮：5 passed / 1 failed——T06 失败：`QueryDb::verify` 把「输入不存在」判为不匹配，未注册依赖（戳 0）无法与缺失输入配对（/tmp/utiny-p42a-green2.log）。
- 第三轮：**6 passed / 0 failed**（EXIT=0，/tmp/utiny-p42a-green3.log）——`publish` 预注册未登记依赖为哨兵指纹 0 后全绿。

## 门禁

- fmt：`cargo fmt --all -- --check` OK。
- crate_file_layout：2 passed / 0 failed；frontend_crate_layout：6 passed / 0 failed（query_layers.rs 202 行、p42_query_layers.rs 243 行，均低于 300 行上限，无需登记 cap）。
- clippy：首跑 `large_enum_variant` 红（EXIT=101，/tmp/utiny-p42a-clippy.log）；`QueryValue::Hir` Box 化后重跑 OK（EXIT=0，4m16s，/tmp/utiny-p42a-clippy2.log）。
- 全量：`cargo test --locked --workspace --all-targets`（最终树重跑 /tmp/utiny-p42a-full2.log，首跑因 Box 改动作废）：FULL_EXIT=0，124 结果块 / 795 passed / 0 failed / 1 ignored（p42 六项测试含于全量，逐项 ok）。
- self-check：PASS（EXIT=0，/tmp/utiny-p42a-selfcheck.log，`PASS: documentation and pure diagnostic-json schema checks` / `PASS: self-check`）。

## 提交

feat 0675abc `feat(driver): add dependency-tracked query layer facade (P4.2a)`（5 files changed, 449 insertions）：crates/utiny-driver/src/query_layers.rs、src/lib.rs、Cargo.toml、Cargo.lock、tests/p42_query_layers.rs。
