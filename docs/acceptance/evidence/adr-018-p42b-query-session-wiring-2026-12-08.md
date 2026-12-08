# ADR-018 P4.2b — Session 管线查询接线（2026-12-08）

## 目标

ADR-018 Phase 4 支柱 6 第三交付物：把 P4.2a 的五层查询门面接到真实 Session 并行编译管线—— analyze→hir 的产出点（publish）与消费点（lookup）在 `utiny-driver` 的并行波次执行内闭环，Default 缓存模式下任意 Hir 模块的暖重编译由查询格守门；Full 模式与查询路径互斥，保证 `--full` 语义不变。验收前提：门面契约新增 expected-dep 断言（防欠记录 publish），四个端到端行为（暖重跑全复用、私有体编辑只重算本模块、Full=暖字节级一致、接口变更传染依赖方）由集成测试钉死。

## 实现（八个落点）

1. `crates/utiny-query/src/db.rs`：新增 `verify_with_expected(key, expected: &[(String, u64)])`——只有「cell 记录的依赖戳与生产点此刻声称的 expected 完全一致」且各输入仍绿才返回 Green；接线后的 lookup 用它替代裸 `verify`。
2. `crates/utiny-driver/src/query_layers.rs`：`lookup` 重写——先按 expected 逐项收集 `input_fingerprint`（任一依赖输入未登记 → 直接 Stale，不进格子判定），再调 `verify_with_expected`；新增 `pub(crate) fn query_toolchain_id(input: &ProjectInput) -> String`（包版本 | BUILD_ID | 数据模型 / 类型规则 / 数值语义版本 | profile | target 组合）；补 `Debug` 实现（Session derive Debug 所需）。
3. `crates/utiny-driver/src/cache/default_max_cache_bytes.rs`：`CacheAccess` 增加 `queries: Option<&QueryLayers>`（pub(super)）。
4. `crates/utiny-driver/src/cache/cache_access.rs`：`with_jobs` 增加第五参 queries；新增访问器 `queries()` 与 `project_input()`。
5. `crates/utiny-driver/src/session.rs`：Session 持有 `queries: QueryLayers`（Default 初始化）；新增 `query_stats()` 暴露统计；两处 `CacheAccess::with_jobs` 调用点传 `Some(&self.queries)`。
6. `crates/utiny-driver/src/parallel/compile.rs`：模式解析后注册全局依赖——`set_toolchain(query_toolchain_id(project_input))` + 工作区快照逐文件 `set_source(logical_path, bytes)`；`WaveInputs` 初始化携带 `queries: cache.queries()`。
7. `crates/utiny-driver/src/parallel/wave.rs`：`WaveInputs` / `UnitCompiler` 增加 queries 字段并逐层透传。
8. `crates/utiny-driver/src/parallel/unit.rs`：`compile_one` 在缓存键之后插查询门——仅当 `Some(queries)` 且 `mode == Default` 且非 collect_facts 时激活；expected = 模块快照文件（Source）+ 依赖模块接口摘要（Layer(Hir, dep)）+ Toolchain；Reuse 命中 → `UnitOutcome { hit: true, reason: "query_hit" }`。`finish_outcome` 增加第五参，在 Ok(vm) 臂内 `publish(QueryLayer::Hir, module_id, QueryValue::Hir { module, content_fingerprint: fingerprint_str(iface_digest) }, &expected)`。

## 设计决策

- **expected-dep 断言防欠记录 publish**：门面 lookup 不再只信格子自己记录的依赖戳，还要求生产点此刻声称的依赖集合与格子记录一致。publish 少记依赖的格子在下一次 lookup 即被判 Stale（测试 T07）——接线后契约从「格子认为绿」升级为「生产点与格子一致地绿」。
- **接口摘要作 Hir content_fingerprint**：publish 指纹取模块接口摘要（导出符号 + 签名）而非整模块哈希。私有函数体编辑不改接口摘要 → 本模块格子重算（源戳变了）、依赖方格子保持绿——失效面精确到接口，这正是 T02 (1,1,1) 与 T04 (2,0,2) 差异的机制。
- **混合工作区路径本轮不接线**：queries=None 时查询门完全旁路，行为与 P4.2a 之前逐字节一致；接线留给后续批次。

## 红态

- 门面 T07 `test_p42b_07_expected_deps_catch_unrecorded_publish_gaps` FAILED（crates/utiny-driver/tests/p42_query_layers.rs:262，断言 an expected-but-unrecorded dep change must stale the cell；FACADE_EXIT=101，/tmp/utiny-p42b-red-facade.log）。
- e2e 编译红：`E0599 no method named `query_stats` found for struct `Session``（共 7 errors 含 E0432；E2E_EXIT=101，/tmp/utiny-p42b-red-e2e.log）。

## 绿态

- 门面 **7 passed / 0 failed**（T01–T06 + 新 T07；FACADE_EXIT=0，/tmp/utiny-p42b-green-facade.log）。
- e2e **4 passed / 0 failed**（E2E_EXIT=0，/tmp/utiny-p42b-green-e2e2.log；首跑 E0432 unresolved `utiny_compiler`——driver 不依赖该 crate，改用 `utiny_core::project::ProjectInput` 后重跑，失败版保留 /tmp/utiny-p42b-green-e2e.log）。
- fmt EXIT=0（/tmp/utiny-p42b-green-fmt.log）。

集成测试 `crates/utiny-driver/tests/p42b_session_query_wiring.rs`（4 项，双 c11 模块 app+lib）：

1. 暖重跑全复用：第二次 check 的 stats 增量 (0,2,0)——两模块 Hir 格全部 reuse。
2. 私有体编辑只重算 lib：加 static 函数（签名不变）后增量 (1,1,1)——接口摘要未变，app 复用。
3. Full 模式与暖跑输出一致：快照与诊断码逐项相同——查询路径不改变 Full 语义。
4. 接口变更传染依赖方：lib_op 签名 (void)→(int) 后增量 (2,0,2)——两模块都重算。

## 门禁

- fmt：EXIT=0（/tmp/utiny-p42b-green-fmt.log）。
- clippy `--locked --workspace --all-targets -- -D warnings`：EXIT=0（4m23s，/tmp/utiny-p42b-clippy.log）。
- crate_file_layout + frontend_crate_layout：EXIT=0（6 passed / 0 failed，/tmp/utiny-p42b-layout.log；接线文件行数均低于 300 行上限——query_layers.rs 242、session.rs 283、unit.rs 250、p42_query_layers.rs 269、p42b_session_query_wiring.rs 222、db.rs 155，无需登记 cap）。
- 全量 `cargo test --locked --workspace --all-targets`：FULL_EXIT=0，125 结果块 / 800 passed / 0 failed / 1 ignored（/tmp/utiny-p42b-full.log；p42 门面 7 项与 p42b e2e 4 项均含于全量，逐项 ok）。
- self-check：PASS（EXIT=0，/tmp/utiny-p42b-selfcheck.log，`PASS: documentation and pure diagnostic-json schema checks` / `PASS: self-check`）。

## 提交

feat a5a4405 `feat(driver): wire query layers into session compile pipeline (P4.2b)`（10 files changed, 430 insertions(+), 9 deletions(-)）：utiny-query/src/db.rs、utiny-driver/src/query_layers.rs、src/session.rs、src/cache/cache_access.rs、src/cache/default_max_cache_bytes.rs、src/parallel/compile.rs、src/parallel/wave.rs、src/parallel/unit.rs、tests/p42_query_layers.rs、tests/p42b_session_query_wiring.rs（新增）。docs 本文件随 docs 提交入库。
