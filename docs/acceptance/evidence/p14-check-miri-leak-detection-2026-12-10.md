# check --miri 内存泄漏检测（E-UB-LEAK）证据

- 日期：2026-12-10
- 分支：refactor/driver-process-launcher
- 范围：crates/utiny-ir/src/v2/verify/ub_lifetime/{mod,errors,trace,summary}.rs + crates/utiny-driver/tests/p51d_check_miri.rs + crates/utiny-cli/tests/p51d_check_miri_cli.rs
- 关联：post-adr-018 AI 优化路线图 P1-4（`utiny check --miri` 五类 UB 检测）

## 交付

`check --miri` 在既有三类（E-UB-USE-AFTER-FREE / E-UB-DOUBLE-FREE / E-UB-UNINITIALIZED-READ）之上新增**确定性内存泄漏**检测（E-UB-LEAK），完成 P1-4 口径五类中的第四类（越界类由 VM 运行时 E-VM-PTR-BOUNDS 覆盖）。

## 语义（definite-only，与既有生命周期分析一致）

- `BlockState` 新增 `escaped` 集合：分配点在任一路径上离开函数即记逃逸（并集语义）。
- 逃逸通道四处：CallDirect 实参、CallExtern 非 free 实参、CallIndirectAt 弹出值、Return 时栈上残余；StorePtrAt 经未知目标或已逃逸目标的存储连带逃逸。
- 报告条件：本函数分配的 site 在**所有** Return 路径上均未释放（freed 交集语义）且**任一路径**未逃逸（escaped 并集语义）→ `E-UB-LEAK`，诊断携带分配点 span（HeapAllocAt 自身 source；malloc 等 CallExtern 锚定 import 声明位置）。
- 返回给调用方（`return p`）不算泄漏；经被调方释放（free 摘要）不算泄漏；definite-only——任何未知 provenance 不产生 finding。

## 红绿证据

- 红态：`cargo test --locked --test p51d_check_miri --test p51d_check_miri_cli` → `t05_check_miri_rejects_leaked_allocation_with_exit_1` FAILED（1 failed / 5 passed），其余为反例守护（泄漏返回反例、经被调释放反例当时通过）。
- 绿态：同一命令 → driver 层 `7 passed; 0 failed`（t01 UAF / t02 double-free / t04 uninit / t06 leak / t07 escape 等全绿）+ CLI 层全绿，exit 0。
- 门禁：`cargo fmt --all -- --check` OK；`cargo clippy --locked --workspace --all-targets` 无警告。
- 全仓回归：后台运行中（结果见提交信息与日志）。

## 边界

- 泄漏判定对象是显式堆生命周期（malloc/calloc/realloc/aligned_alloc/strdup/utiny_rt_* 分配族与 HeapAllocAt）；托管语义分配（SliceBacking 等运行时簿记）不进入该判定面。
- 静态越界（常量索引越界的 check 期报告）不在本次范围；VM 运行时已有 E-VM-PTR-BOUNDS。
- P1-4 容器化门禁（Dockerfile.verify + llvm-cov ≥80%）未含：本机无 cargo-llvm-cov，留待容器环境。
