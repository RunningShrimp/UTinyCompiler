# AI 友好度 6 指标对照评测报告 · 首期基线（T26 / OPT-13）

- 日期：2026-12-10
- 仓库基线：`147d2f8`（分支 `refactor/driver-process-launcher`）
- 依据：`docs/tasks.md` T26 块、`docs/reviews/ai-friendly-optimization-roadmap-2026-12-08.md` P3-3、AGENTS.md R6。
- 结论先行：**6 指标本机均无实测采集通道，全部按 R6 标 `UNKNOWN` 并写明采集方法**；两项可立即复现的配套交付（快照 JSONL 与 24 例三态基准）已落盘并可一键校验。

## 1. 质量趋势快照（可复现）

- 脚本：`benchmarks/ai-eval/collect_snapshot.sh`（幂等，追加一行 JSONL）。
- 台账：`docs/verification/quality-snapshots.jsonl`。首行样例：

```json
{"ts": "...", "sha": "147d2f8", "tests_total": 918, "tests_failed": 0, "line_coverage": "UNKNOWN", "oversize_count": 0, "cold_build_secs": 8, "warm_build_secs": 0, "incremental_cache_hit_rate": "UNKNOWN"}
```

- 字段说明：`cold_build_secs` = `touch crates/utiny-cli/src/main.rs` 后全链增量重编译计时；`warm_build_secs` = no-op rebuild 计时；`oversize_count` = 超 300 行登记表条数（`tests/crate_file_oversize.rs` 行数近似）。
- 已知偏差（留痕，R6）：本机无 `cargo-llvm-cov`（`cargo llvm-cov --summary-only` 报 `no such command: llvm-cov`），`line_coverage` 记 `UNKNOWN`；AGENTS.md 命令区声称的覆盖率门（`--fail-under-lines 80`）在 `scripts/self-check.sh` 中无对应行，**覆盖率门在本机从未执行过**。安装工具链属环境变更，须人工批准后另行处理。`incremental_cache_hit_rate` 无采集通道，记 `UNKNOWN`。

## 2. 跨语言三态评测基准（可一键校验）

- 生成器：`benchmarks/ai-eval/gen_cases.py` → 24 case（c11 / cpp20 / go1 / py3 / rust2024 / minilang 各 4），每 case 含 `broken/`（故障态）+ `fixed/`（参考修复态）+ `meta.json`（`expected_code` 等）。
- 校验器：`bash benchmarks/ai-eval/run_baseline.sh` 三态断言——① broken `utiny check` 非零退出且诊断含 `meta.expected_code`；② 参考补丁可干净应用（case 目录内 `diff -ruN broken fixed` + `patch -p1`）；③ fixed `check` 通过。
- 首期运行结果：**24 passed, 0 failed**（utiny `147d2f8`）。
- 各语言实测故障码（与 meta 记录一致）：c11 `E-C11-DECLARATION`/`E-TYPE-ASSIGN`/`E-C11-CALL-TYPE`/`E-LINK-SIGNATURE-MISMATCH`；cpp20 `E-CPP-BIND`/`E-IR-TYPE`/`E-CPP-OVERLOAD-NO-MATCH`/`E-CPP-REDEF`；go1 `E-GO1-CALL-ARITY`/`E-GO1-BIND`/`E-CHECK-CONST-OVERFLOW`/`E-GO1-UNUSED-LOCAL`；py3 `E-PY-BIND`/`E-PY-TYPE`/`E-PY-CALL-ARGS`；rust2024 `E-RUST-TYPE`/`E-RUST-BIND`；minilang `E-MINILANG-SYNTAX`/`E-MINILANG-BIND`/`E-MINILANG-TYPE-ARG`。入口规则：go1/rust2024 `main` 不得有返回值（`E-IR-ENTRY`）。

## 3. 6 指标基线（R6：无实测一律 UNKNOWN）

| 指标 | 首期值 | 采集方法（待人工批准后落地） |
| --- | --- | --- |
| Pass@1（AI 一次修复成功率） | UNKNOWN | 对 24 例 baseline 跑 agent 修复轮，记录一次通过比例；需 agent 运行环境授权。 |
| 任务解决率（含多轮修复） | UNKNOWN | 同上，放宽为多轮；与 `docs/coding/self-repair.md` CIVCE 闭环对齐。 |
| 代码翻修率（返工比例） | UNKNOWN | 统计修复轮中 `git diff --stat` 相对首稿的追加改动量。 |
| 验证税（验证开销/任务时长） | UNKNOWN | 快照脚本已能测 cold/warm build 计时；任务级计时需 agent 环境埋点。 |
| 底座约束效应 | UNKNOWN | 对照「有/无 worktree 隔离与 Doer-Reviewer 协议」两组基准得分；协议已由 T25 文档化，对照实验待跑。 |
| 缺陷逃逸率（漏检 bug/上线缺陷） | UNKNOWN | 需上线周期数据；当前以全仓测试 918/0 与四道纯编译器门作为代理指标。 |

## 4. 边界与留痕

- 本任务全部写入均在 T26 边界内：`docs/verification/`、`benchmarks/ai-eval/`、`docs/tasks.md`。
- `gen_cases.py` 修正史（防回潮教训）：python 注解必须用 `int`（`i32` 会被前端宽松跳过导致 broken 不红）；minilang 只收 `return` 语句形态（裸尾表达式报 `E-MINILANG-SYNTAX`）；`broken/manifest.json` 只列 broken 文件、`fixed/manifest.json` 列并集（链接需要全部源文件）；`diff` 必须在 case 目录内执行（`-p1` 剥层）。
