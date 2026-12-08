# ADR-018 · P5.1b — explore-concurrency（有界调度探索与可回放死锁轨迹）

日期：2026-12-09 · 基线：a8fb593（P5.1a） · 分支：refactor/driver-process-launcher

## 目标与范围

ADR-018 Phase 5 支柱三的探索面：`utiny run --explore-concurrency` 对 IR v2 artifact
做有界调度枚举——重放调度器决策探索备选交错，报告完成/死锁/超预算计数，死锁附
可回放决策序列与全员阻塞点的源码 span。IR v1 artifact 拒绝（E-EXPL-UNSUPPORTED，
Invalid，exit 2）；`--explore-concurrency` 与 `--miri` 互斥（usage 错误，exit 2）。

## 设计决策

- 决策 oracle：VmState 增加 DecisionOracle{replay,cursor,log}。决策点四类——
  ① quantum 切换 switch_to_ready；② 阻塞切换（ready.len()>1 才记录）；③ 唤醒选择
  （多个 blocked 候选时按 FIFO 枚举）；④ select 多就绪臂。replay 命中用回放值，
  否则用默认值并记录 (choice, arity)。探索器用决策日志重放，不克隆 VM 状态。
- 探索器 crates/utiny-ir/src/v2/vm/explore.rs：ExploreConfig{max_schedules=16,
  max_steps=100_000}（对 RunLimitsV2.max_steps 取 min）；DFS frontier 按日志每个
  决策深度构造「前缀+备选」分支并入队去重；结果 ExploreReport{schedules_explored,
  completed, deadlocked: Vec<DeadlockTrace{decisions, blocked: Vec<BlockedSite>}>,
  budget_exhausted, truncated}。
- 语义边界（实测钉死）：VM 采用 Go 语义——入口函数返回即程序终止，遗留 goroutine
  不再推进。因此死锁 fixture 必须让 main 在坏调度里保持阻塞而非提前返回。
- driver：artifact_io/explore_run.rs run_any_explore（镜像 miri_run）；V1 →
  CommandError::Invalid(E-EXPL-UNSUPPORTED)；V2 → explore_concurrency_v2。
- CLI：run_options 解析 --explore-concurrency 与 --explore-max-schedules N；
  输出 explore_report: 与 explore_deadlock[i]: decisions=[..]/blocked file:start:end
  行，确定性排序；报告语义 exit 0。
- explain：diagnostics/expl.rs 注册 E-EXPL-UNSUPPORTED（project_config/project_input）。

## 验收测试（TDD）

- crates/utiny-driver/tests/p51b_explore_concurrency.rs（6 项）：T01 确定性握手完成；
  T02 调度相关死锁被探索（deadlocked 非空、trace decisions 非空、blocked span 指向
  .go 文件、schedules≥2）；T03 无 goroutine 单调度；T04 普通 run 同 fixture 完成；
  T05 IR v1 → Invalid E-EXPL-UNSUPPORTED；T06 explain 有 E-EXPL-UNSUPPORTED。
- crates/utiny-cli/tests/p51b_explore_cli.rs（5 项）：死锁探索 exit 0 且有
  explore_deadlock[0]；--explore-max-schedules 1 封顶（explored=1 deadlocked=0）；
  IR v1 exit 2 + E-EXPL-UNSUPPORTED；干净程序精确行 explored=1 completed=1
  deadlocked=0 budget_exhausted=0 truncated=false；--miri + --explore-concurrency
  互斥 exit 2。
- 红态：RED_EXIT=101 error[E0432] unresolved import run_any_explore
  （/tmp/utiny-p51b-red.log）。

## fixture 迭代（死锁必须真的可触发）

1. cap-1 生产者/消费者：任何调度都完成（直接传递+缓冲总能解套）——探索 7 个调度
   全 completed，不能当死锁 fixture。
2. 值依赖 join（if a==1）：坏调度里 main 提前返回触发入口返回即终止语义，
   schedule=[1] outcome=completed（调试输出实证）——同样不算死锁。
3. 最终形态（两发送者竞争 a 的首槽）：输家卡死在第一条发送；main 的 <-c 要么被
   w2 兑现（完成）要么全体阻塞（E-VM-DEADLOCK，main 保持阻塞不触发终止语义）。
   探索器在该 fixture 上找到死锁，T02/T04 双向钉住调度相关性。

## 绿态

- driver：6 passed / 0 failed（DRIVER_EXIT=0，/tmp/utiny-p51b-driver2.log）。
- CLI：5 passed / 0 failed（CLI_EXIT=0，/tmp/utiny-p51b-cli2.log）。
- cargo fmt --all -- --check：通过（FMT_OK）。

## 门禁

- clippy：全仓 --locked --all-targets -D warnings → EXIT=0（/tmp/utiny-p51b-gate-clippy.log）
- layout：crate_file_layout + frontend_crate_layout → 2+6 passed，EXIT=0（/tmp/utiny-p51b-gate-layout.log）
- full：cargo test --locked --workspace --all-targets → 133 结果块 / 841 passed / 0 failed / 1 ignored，EXIT=0（/tmp/utiny-p51b-gate-full.log）
- self-check：bash scripts/self-check.sh → PASS（/tmp/utiny-p51b-gate-selfcheck.log）

## 提交

- feat：VM oracle + explore + driver/CLI 接线 + 两测试套件（19 文件）
- docs：本证据文档
