<!-- SuperProject template v0.1.0 -->
# UTinyCompiler 测试设计

## 验收标准到测试 ID

| 验收标准 | 测试 ID | 覆盖状态 | 失败测试证据 |
|---|---|---|---|
| SPEC-CAP-001#AC-CAP-01 | TEST-CAP-01 | pending | G3.5 确认后先写失败测试 |
| SPEC-CAP-001#AC-CAP-02 | TEST-CAP-02 | pending | G3.5 确认后先写失败测试 |
| SPEC-CAP-001#AC-CAP-03 | TEST-CAP-03 | pending | G3.5 确认后先写失败测试 |
| SPEC-CAP-001#AC-CAP-04 | TEST-CAP-04 | pending | G3.5 确认后先写失败测试 |
| SPEC-DIAG-001#AC-DIAG-01 | TEST-DIAG-01 | pending | G3.5 确认后先写失败测试 |
| SPEC-DIAG-001#AC-DIAG-02 | TEST-DIAG-02 | pending | G3.5 确认后先写失败测试 |
| SPEC-DIAG-001#AC-DIAG-03 | TEST-DIAG-03 | pending | G3.5 确认后先写失败测试 |
| SPEC-DIAG-001#AC-DIAG-04 | TEST-DIAG-04 | pending | G3.5 确认后先写失败测试 |
| SPEC-IR-001#AC-IR-01 | TEST-IR-01 | pending | G3.5 确认后先写失败测试 |
| SPEC-IR-001#AC-IR-02 | TEST-IR-02 | pending | G3.5 确认后先写失败测试 |
| SPEC-IR-001#AC-IR-03 | TEST-IR-03 | pending | G3.5 确认后先写失败测试 |
| SPEC-IR-001#AC-IR-04 | TEST-IR-04 | pending | G3.5 确认后先写失败测试 |
| SPEC-IR-001#AC-IR-05 | TEST-IR-05 | pending | G3.5 确认后先写失败测试 |
| SPEC-IR-001#AC-IR-06 | TEST-IR-06 | pending | G3.5 确认后先写失败测试 |
| SPEC-EVID-001#AC-EVID-02 | TEST-EVID-02 | pending | G3.5 确认后先写失败测试 |
| SPEC-EVID-001#AC-EVID-03 | TEST-EVID-03 | pending | G3.5 确认后先写失败测试 |
| SPEC-EVID-001#AC-EVID-04 | TEST-EVID-04 | pending | G3.5 确认后先写失败测试 |
| SPEC-EVID-001#AC-EVID-01 | TEST-EVID-01 | pending | G3.5 确认后先写失败测试 |
| SPEC-SEM-001#AC-SEM-01 | TEST-SEM-01 | pending | G3.5 确认后先写失败测试 |
| SPEC-SEM-001#AC-SEM-02 | TEST-SEM-02 | pending | G3.5 确认后先写失败测试 |
| SPEC-SEM-001#AC-SEM-03 | TEST-SEM-03 | pending | G3.5 确认后先写失败测试 |
| SPEC-SEM-001#AC-SEM-04 | TEST-SEM-04 | pending | G3.5 确认后先写失败测试 |
| SPEC-INC-001#AC-INC-01 | TEST-INC-01 | pending | G3.5 确认后先写失败测试 |
| SPEC-INC-001#AC-INC-02 | TEST-INC-02 | pending | G3.5 确认后先写失败测试 |
| SPEC-INC-001#AC-INC-03 | TEST-INC-03 | pending | G3.5 确认后先写失败测试 |
| SPEC-INC-001#AC-INC-04 | TEST-INC-04 | pending | G3.5 确认后先写失败测试 |
| SPEC-HARNESS-001#AC-HARNESS-01 | TEST-HARNESS-01 | pending | G3.5 确认后先写失败测试 |
| SPEC-HARNESS-001#AC-HARNESS-02 | TEST-HARNESS-02 | pending | G3.5 确认后先写失败测试 |
| SPEC-HARNESS-001#AC-HARNESS-03 | TEST-HARNESS-03 | pending | G3.5 确认后先写失败测试 |
| SPEC-HARNESS-001#AC-HARNESS-04 | TEST-HARNESS-04 | pending | G3.5 确认后先写失败测试 |
| SPEC-METRIC-001#AC-METRIC-01 | TEST-METRIC-01 | pending | G3.5 确认后先写失败测试 |
| SPEC-METRIC-001#AC-METRIC-02 | TEST-METRIC-02 | pending | G3.5 确认后先写失败测试 |
| SPEC-METRIC-001#AC-METRIC-03 | TEST-METRIC-03 | pending | G3.5 确认后先写失败测试 |
| SPEC-METRIC-001#AC-METRIC-04 | TEST-METRIC-04 | pending | G3.5 确认后先写失败测试 |
| response-v1 canonical envelope | TEST-PROTOCOL-01 | pending | schema 正例/负例及 CLI 单对象解析待实现 |
| response-v1 library/CLI parity | TEST-PROTOCOL-02 | pending | 同输入规范化字段比较待实现 |

测试命名：TEST-<上下文>-<编号>；每条 AC 使用唯一测试 ID，跨语言场景在同一测试目标中分 fixture 断言；夹具只在 tests/fixtures/ 中定义一次。表格保留 G3.5 设计时的 pending 初始状态，实际运行状态以 [P0 验收报告](../acceptance/p0.md)、`docs/tasks/tasks.md` 和对应日志为准。2026-12-02 的 workspace 运行结果为 208/208，Compiler oracle 33/33，Harness 3/3，覆盖率 94.75%。

## 先测后码

每项测试先提交失败测试并运行 cargo test --locked --workspace --all-targets，记录失败输出。实现完成后重复运行同一测试到通过。不得跳过测试、降低断言或用 --no-verify。

## 生产级场景

- 场景 TDD-01：Given 有效 C0 和 Go0 固定夹具，When 执行对应测试，Then 断言快照、诊断、IR、证据和 OMTM 字段。
- 场景 TDD-00：Given 空缓存和 C0、Go0 各一个普通 CLI 示例，When 分别 build 和 run，Then 断言 `.utir`、`utiny-vm32-v1`、预期程序值、CLI 成功退出以及可重复结果。Given 各语言的语法或类型错误，When build，Then 断言失败诊断、失败退出和无可运行新产物。该 Compiler oracle 在 Harness contract 前执行。
- 场景 TDD-02：Given 100 步编辑序列和同输入全量基线，When 执行增量对照，Then 每一步规范化结果等价并存在非零复用。
- 场景 TDD-03：Given 工作区源代码和覆盖工具，When 运行覆盖命令，Then 总行覆盖率至少 80%。
- 场景 TDD-04：Given 截断或并发写入缓存，When 读取缓存，Then 只接受完整摘要匹配条目并按 miss 重算。
- 场景 TDD-05：Given 非法 IR、旧快照产物和 verify 状态组合，When 调用校验或聚合，Then 拒绝不可运行输入并区分 failed、not_run、blocked 和 error。

覆盖率阈值：80%；测试代码同受 Clippy 和 rustfmt 约束。验证：cargo llvm-cov --locked --all-features --workspace --lcov --output-path lcov.info --fail-under-lines 80。
