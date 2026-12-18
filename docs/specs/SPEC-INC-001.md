<!-- SuperProject template v0.1.0 -->
# SPEC-INC-001：增量结果等价与缓存

| 字段 | 值 |
|---|---|
| 需求 ID | P0-INC |
| 状态 | G2 已确认，2026-12-01 |
| 验收人 | 编译器维护者 |
| 来源 | docs/product/prd/incremental-and-impact.md、docs/architecture/07-incremental-analysis.md |
| OMTM | 两语言确定性闭环通过率 |

## EARS

- AC-INC-01：WHEN 当前输入与基线满足缓存键和声明环境要求，THEN 系统 SHALL 报告命中阶段及来源。
- AC-INC-02：WHEN 文件字节、profile、目标、声明环境或依赖失效，THEN 系统 SHALL 失效受影响阶段并报告原因。
- AC-INC-03：WHEN 执行增量检查，THEN 规范化诊断、事实、IR、运行值和证据 SHALL 与强制全量结果逐步等价。
- AC-INC-04：WHEN 缓存条目损坏、并发不可读或版本不符，THEN 系统 SHALL 按 miss 回退且不得发布未完成条目。
- AC-INC-05（W5-U，2026-12-19）：WHEN 缓存条目由不同编译器构建产出，THEN 系统 SHALL 不得命中该条目并按 miss 重算。编译器构建身份 = 当前可执行文件的字节长度与修改时间（一次 stat，不读取文件内容；进程内 OnceLock 计算一次，仅 Default 缓存模式访问；与 ccache 默认的 compiler_check = mtime 同一折中。不采用整文件内容摘要：2026-12-19 编排者实测 debug 构建（52 MB）每次进程启动多约 750 毫秒——同一微小 TU 的热缓存 check 从 3 毫秒涨到 757 毫秒，拉起 utiny 的测试目标 frontend_spi_contract 从 1 秒内涨到 5 秒——且随二进制体积线性增长；W5-U 首版即如此，W5-U2 更正），SHALL 混入 lex 键、声明环境、v3 mod/iface/body 全部磁盘缓存键以及原生模块化管线的键控模块对象缓存键（`cached_module_object`：module_ir_digest|backend|triple|opt|debug|safety|toolchain|身份）。按输出字节内容寻址的产物（`stage_object`/`link` 暂存 `.o`：相同字节即相同产物）不在此约束内。残余风险：内容不同但字节长度与修改时间都相同的两个可执行文件会被当作同一构建（需要人为伪造时间戳才会出现）；可执行文件无法 stat 的病态场景下身份对单个进程唯一（进程号加首次调用时刻），即一律不命中。v4/rt 运行时对象缓存不在此约束内：其键 runtime_cache_key 已含内嵌运行时 C 源的 SHA-256（src_digest），按内容寻址（2026-12-19 编排者审计）。

## Given-When-Then

### INC-01 错误后修复

- Given 一个先有错误后被修复的编辑序列
- When 逐步执行增量与全量对照
- Then 每步结果等价
- And 输出重算和复用原因

### INC-02 缓存损坏

- Given 一个截断缓存条目
- When 再次执行检查
- Then 回退到全量并产生新有效条目

### INC-05 编译器身份隔离（W5-U，2026-12-19）

- Given 同一工程先后由两个内容不同的编译器可执行文件构建或检查（复制二进制并末尾追加 1 字节构造内容不同、行为等价的第二编译器；默认缓存目录不变），或同一模块 IR 由两个编译器身份经模块化原生管线构建
- When 第二个编译器执行增量 `build` 或 `check`，或模块化管线构建相同模块 IR
- Then 不命中第一个编译器的缓存条目（`.utiny` 缓存条目集合与 `v4/obj/mod_*.o` 键集合出现新条目），产物与第一个编译器全量产物字节一致；同一二进制重复构建仍命中
- 验证：TEST-C-CACHE-ID-01/02/03/04/05/06（`tests/cache_compiler_identity.rs`；05/06（W5-U2）针对 `executable_identity(path)`：内容相同、修改时间更晚的副本必须得到不同身份，整文件摘要实现在此失败；对 64 MiB 稀疏文件取身份必须在 250 毫秒内返回，整文件摘要实现在 debug 构建超时（红态 `fix/w5u2/red.txt`，绿态 `fix/w5u2/green.txt`）；01/03 红 2 失败/1 通过 → 绿；04 在 backend 键未含身份时按机制必败（同键同名 `mod_*.o`、集合不变，W5-S2 实测同型）→ 修复后绿 4 通过；2026-12-19，`/home/admi/utiny-work/fix/w5u/red.txt`、`green.txt`）；来源：2026-12-19 编排者复现——旧编译器构建后的 `.utiny` 缓存被新编译器增量命中并回发陈旧模块 IR（`v3/mod/<hex>.utmod` 键不含编译器身份），`check` 诊断同样被旧条目命中，W5-S2 卡实测 `--emit obj` 命中旧 `.o`

## 五层规格

- 战略层：支持连续 Agent 修改并保持正确性。
- 范围层：文件级解析缓存和 Rust Session 复用。不做未经基准证明的持久化语义缓存。
- 结构层：snapshot → keys → invalidation → reuse/recompute → parity.
- 框架层：原子发布、大小上限、确定性淘汰、命中和回退轨迹。
- 表现层：N/A（无 UI）。

## 验收与追溯

验证命令：cargo test --locked --workspace --all-targets。每语言至少 100 步编辑序列，按 M5/M6 记录。

## 0.3 修订草案（待人工批准，2026-12-03）

- 承接并扩展为跨进程细粒度持久化增量缓存（见 `SPEC-GRAPH-001` 与 `ADR-011`）：磁盘缓存扩展至预处理快照、`InterfaceDigest`、经校验的 `.utmod` 模块 IR 与预编译虚拟标准库 `.utlib`；实现依赖图 Early Cutoff 早截断；默认磁盘配额由 `64 MiB` 提升至 `512 MiB`（可配置）并解除单快照 4096 函数体硬上限；并发写入采用原子临时文件重命名，确保任意 `--jobs N` 与 `--full --jobs 1` 字节级等价。`0.1`/`0.2` 原有缓存行为与测试零回归。
