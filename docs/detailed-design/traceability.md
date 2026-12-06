<!-- SuperProject template v0.1.0 -->
# UTinyCompiler 四列可追溯矩阵

| 需求 ID | spec 验收 | 设计元素 | 测试 ID |
|---|---|---|---|
| P0-CAP | SPEC-CAP-001#AC-CAP-01 | MC-01 ProjectInput / ResponseEnvelope | TEST-CAP-01 |
| P0-CAP | SPEC-CAP-001#AC-CAP-02 | MC-01 Snapshot / ResponseEnvelope | TEST-CAP-02 |
| P0-CAP | SPEC-CAP-001#AC-CAP-03 | MC-01 ProjectInput / Diagnostic | TEST-CAP-03 |
| P0-CAP | SPEC-CAP-001#AC-CAP-04 | MC-01 ProjectInput / manifest boundary | TEST-CAP-04 |
| P0-DIAG | SPEC-DIAG-001#AC-DIAG-01 | MC-02 Frontends / ResponseEnvelope | TEST-DIAG-01 |
| P0-DIAG | SPEC-DIAG-001#AC-DIAG-02 | MC-02 Diagnostic / suggestion | TEST-DIAG-02 |
| P0-DIAG | SPEC-DIAG-001#AC-DIAG-03 | MC-05 Driver / diagnostic explain | TEST-DIAG-03 |
| P0-DIAG | SPEC-DIAG-001#AC-DIAG-04 | MC-05 Driver / artifact gate | TEST-DIAG-04 |
| P0-IR | SPEC-IR-001#AC-IR-01 | MC-04 IrVerifier / Interpreter | TEST-IR-01 |
| P0-IR | SPEC-IR-001#AC-IR-02 | MC-04 IrVerifier | TEST-IR-02 |
| P0-IR | SPEC-IR-001#AC-IR-03 | MC-04 Interpreter | TEST-IR-03 |
| P0-IR | SPEC-IR-001#AC-IR-04 | MC-04 Interpreter / profile semantics | TEST-IR-04 |
| P0-IR | SPEC-IR-001#AC-IR-05 | MC-05 Driver / CLI compiler oracle | TEST-IR-05 |
| P0-IR | SPEC-IR-001#AC-IR-06 | MC-05 Driver / diagnostics and artifact gate | TEST-IR-06 |
| P0-EVID | SPEC-EVID-001#AC-EVID-01 | MC-07 VerificationRunner / EvidenceStore | TEST-EVID-01 |
| P0-EVID | SPEC-EVID-001#AC-EVID-02 | MC-07 VerificationRunner / status aggregate | TEST-EVID-02 |
| P0-EVID | SPEC-EVID-001#AC-EVID-03 | MC-07 EvidenceStore / artifact gate | TEST-EVID-03 |
| P0-EVID | SPEC-EVID-001#AC-EVID-04 | MC-07 VerificationRunner / expected fault | TEST-EVID-04 |
| P0-SEM | SPEC-SEM-001#AC-SEM-01 | MC-03 FactIndex / query projection | TEST-SEM-01 |
| P0-SEM | SPEC-SEM-001#AC-SEM-02 | MC-03 FactIndex / coverage states | TEST-SEM-02 |
| P0-SEM | SPEC-SEM-001#AC-SEM-03 | MC-03 FactIndex / ImpactAnalyzer | TEST-SEM-03 |
| P0-SEM | SPEC-SEM-001#AC-SEM-04 | MC-03 ImpactAnalyzer / baseline | TEST-SEM-04 |
| P0-INC | SPEC-INC-001#AC-INC-01 | MC-06 CacheStore / hit trace | TEST-INC-01 |
| P0-INC | SPEC-INC-001#AC-INC-02 | MC-06 IncrementalCoordinator / invalidation | TEST-INC-02 |
| P0-INC | SPEC-INC-001#AC-INC-03 | MC-06 CacheStore / IncrementalCoordinator | TEST-INC-03 |
| P0-INC | SPEC-INC-001#AC-INC-04 | MC-06 CacheStore / fallback | TEST-INC-04 |
| P0-HARNESS | SPEC-HARNESS-001#AC-HARNESS-01 | MC-05 Driver / C0 fixture | TEST-HARNESS-01 |
| P0-HARNESS | SPEC-HARNESS-001#AC-HARNESS-02 | MC-05 Driver / Go0 fixture | TEST-HARNESS-02 |
| P0-HARNESS | SPEC-HARNESS-001#AC-HARNESS-03 | MC-07 EvidenceStore / harness failure | TEST-HARNESS-03 |
| P0-HARNESS | SPEC-HARNESS-001#AC-HARNESS-04 | MC-05 Driver / Harness fixtures | TEST-HARNESS-04 |
| P0-OMTM | SPEC-METRIC-001#AC-METRIC-01 | metrics-tree / EvidenceStore | TEST-METRIC-01 |
| P0-OMTM | SPEC-METRIC-001#AC-METRIC-02 | metrics-tree / EvidenceStore | TEST-METRIC-02 |
| P0-OMTM | SPEC-METRIC-001#AC-METRIC-03 | metrics-tree / release decision | TEST-METRIC-03 |
| P0-OMTM | SPEC-METRIC-001#AC-METRIC-04 | metrics-tree / guardrails | TEST-METRIC-04 |
| P0-PROTOCOL | response-v1 canonical envelope | MC-05 ResponseEnvelope / schema | TEST-PROTOCOL-01 |
| P0-PROTOCOL | response-v1 library/CLI parity | MC-05 Driver / ResponseEnvelope | TEST-PROTOCOL-02 |
| P0-TYPE | SPEC-TYPE-001#AC-TYPE-01 | MC-05 Driver / capabilities type matrix | TEST-TYPE-CAP-01 |
| P0-TYPE | SPEC-TYPE-001#AC-TYPE-02 | MC-02 Frontends / compatibility profiles | TEST-TYPE-BASE-01 |
| P0-TYPE | SPEC-TYPE-001#AC-TYPE-03 | MC-02 Frontends / Diagnostic | TEST-TYPE-DIAG-01 |
| P0-TYPE | SPEC-TYPE-001#AC-TYPE-04 | MC-06 IncrementalCoordinator / type invalidation | TEST-TYPE-INC-01 |
| P1-TYPE | SPEC-TYPE-001#AC-TYPE-05 | MC-04 IrVerifier / TypeTable and aggregate checks | TEST-TYPE-IR-01 |
| P1-TYPE | SPEC-TYPE-001#AC-TYPE-06 | MC-04 Interpreter / numeric semantics evidence | TEST-TYPE-F32-01 |
| P4-FEEDBACK | SPEC-FEEDBACK-001#AC-FB-01..07 | MC-02/MC-05 DiagnosticBag / ExplainRegistry / Pure-ASCII rustc Renderer | TEST-FB-BAG-01..TEST-FB-ADVERSARIAL-01 |
| P4-LOOP | SPEC-LOOP-001#AC-LOOP-01..07 | MC-05 Overlay / LoopDelta / ActionPlan / BudgetTrimmer / Events v1 | TEST-LOOP-OVERLAY-01..TEST-LOOP-JSONL-PARITY-01 |
| P4-SPI | SPEC-SPI-001#AC-SPI-01..05 | MC-01/MC-02/MC-05 ProfileDescriptor / LanguageFrontend / FrontendRegistry / minilang | TEST-SPI-REG-01..TEST-SPI-MINILANG-LOOP-01 |
| ADR-019 | SPEC-SPI-001#AC-SPI-01..05（路径与注册顺序不变；2026-12-06） | MC-02 Frontends：九个前端 crate、组合根 `utiny-frontends`、禁止的依赖边 | TEST-LAYOUT-01..TEST-LAYOUT-04、TEST-LAYOUT-06 |
| ADR-019 | docs/coding/style-and-naming.md L6（`.rs` 文件 ≤ 300 行；2026-12-06） | MC-02 Frontends：登记豁免表 `tests/frontend_oversize/mod.rs` | TEST-LAYOUT-05 |
| ADR-020 | docs/coding/style-and-naming.md L6（非前端 crate 的 `.rs` 文件 ≤ 300 行；2026-12-06） | 其余 crate 的 `src/`：超长文件拆分与 `foo.rs` + `foo/` 布局 | TEST-LAYOUT-07 |
| ADR-020 | docs/coding/style-and-naming.md L6（登记只能变短；2026-12-06） | 登记豁免表 `tests/crate_file_oversize/mod.rs`：行数、路径与理由 | TEST-LAYOUT-08 |
| P7-POLYGLOT-RUST | SPEC-RUST-001#AC-RUST-07（`Option::map`/`and_then` 与 `Result::map` 的 `Some`/`Ok` 分支；2026-12-06） | MC-02 Frontends：`utiny-frontend-rust` 的 `lower_option_combine`、`lower_result_combine` | TEST-RUST-OPTION-COMBINE-01、TEST-RUST-OPTION-COMBINE-02、TEST-RUST-RESULT-MAP-01 |

字段均来自 G2 规格、G3 限界上下文和本目录测试设计。验证命令：grep -q SPEC- ./traceability.md。
