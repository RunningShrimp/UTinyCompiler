<!-- SuperProject template v0.1.0 -->
# SPEC-GRAPH-001：一等公民依赖分析图、并行编译与跨进程细粒度增量编译

| 字段 | 值 |
|---|---|
| 需求 ID | P3-GRAPH / P3-PAR / P3-INC2（M2、M5、M6） |
| 状态 | M0 已批准，2026-12-03 |
| 验收人 | 用户、编译器架构师与 Harness 维护者 |
| 来源 | 用户工程化升级需求、ADR-011 |
| OMTM | 两语言确定性闭环通过率（含大项目压测与真实开源仓库差分验收） |
| 技术约束 | 任意 `--jobs N` 与 `--jobs 1` 字节级一致、Early Cutoff 等价于 `--full`、并发安全磁盘原子缓存 |

## 1. EARS 验收需求

- **AC-GRAPH-01（一等公民依赖分析图）**：WHEN 用户调用 `utiny graph --manifest/--root ... [--format json|dot]` 或 `query dependencies`，THEN 系统 SHALL 返回绑定当前 `SnapshotId` 的规范化依赖图（`schema_version: "utiny.graph.v1"`），包含稳定排序的节点集合（`module`、`file`、`header`、`symbol`）、有向边集合（`includes`、`imports`、`calls`、`defines`、`links_stdlib`）、强连通分量环列表（`cycles`）以及拓扑分层（`topo_layers`）。
- **AC-GRAPH-02（传递影响分析）**：WHEN 用户调用 `impact --transitive`（或 `ImpactRequest { transitive: true }`）且提供有效基线快照，THEN 系统 SHALL 沿依赖图反向边计算完整传递受影响集合（含直接变化实体、直接依赖方、传递受影响模块/符号、最短依赖路径证据与 `coverage` 声明），按规范顺序稳定输出；当不带 `--transitive` 时保持既有 `SPEC-SEM-001` 直接影响行为零回归。
- **AC-PAR-01（依赖图驱动波次并行与绝对确定性）**：WHEN 用户通过 `--jobs N`（或 `Session::with_jobs(N)`）编译/检查多模块项目，THEN Driver SHALL 按依赖图拓扑分层对同层无依赖模块及模块内独立函数体执行有界并行编译；合并诊断、语义事实、依赖图、`.utmod` 与链接后 `.utir` 时 SHALL 按规范键稳定归并，保证**任意 `N ∈ {1, 2, 4, 8}` 产出的 JSON 响应、诊断列表与 `.utir` 产物字节级完全一致**。
- **AC-INC2-01（跨进程细粒度持久化缓存与 Early Cutoff）**：WHEN 启用 `--cache-dir` 进行跨进程增量编译，THEN 磁盘缓存 SHALL 持久化：
  1. 词法/预处理快照（含头文件依赖闭包摘要）；
  2. 模块接口摘要（`InterfaceDigest`）；
  3. 经校验的单模块产物 `.utmod` 与预编译标准库 `.utlib`。
  WHEN 仅修改模块 M 的私有实现且其规范化 `InterfaceDigest` 保持不变，THEN 下游依赖模块 SHALL 触发**早截断（Early Cutoff）**直接复用磁盘/内存缓存实现零重编译，同时规范化输出与 `--full` 严格等价。
- **AC-INC2-02（容量治理与并发安全）**：WHEN 多个进程并发读写同一缓存目录或缓存条目被截断/版本不符，THEN 缓存层 SHALL 通过原子临时文件 + `rename` 发布与内容摘要校验保证无半成品泄露，并在损坏/锁冲突时安全回退为 miss 重算；磁盘缓存默认容量配额提升至 **512 MiB**（支持 `--cache-max-bytes` 配置与确定性淘汰），解除原单快照 4096 函数体上限。
- **AC-REAL-01（合成大项目压测与真实 GitHub 开源项目差分验收）**：WHEN 运行 M6 压测与真实项目验收套件，THEN：
  1. 合成大项目（C11 与 Go 各 ≥ 50 模块/包、≥ 200 源文件、≥ 2000 函数、依赖深度 ≥ 6 层）在 `--jobs 1/2/4/8` 下产物字节级一致，私有实现改动命中 Early Cutoff 且与 `--full` 等价；
  2. 多份锁定 `commit SHA` 的 GitHub 真实 C11 与 Go 开源仓库（见 `ADR-011` 清单）在离线本地编译链接运行后，其退出状态、返回值与捕获的 `stdout`/`stderr` 与原生参考工具链（`clang -std=c11` / `go build`）100% 一致，且冷全量、并行（`--jobs 4`）与跨进程暖增量等价。

## 2. Given-When-Then 核心场景

### GRAPH-01：DOT 与 JSON 依赖图与传递影响
- Given 依赖链 `app -> service -> core`（3 模块）
- When 修改 `core` 导出函数签名并调用 `impact --transitive`
- Then 返回 `core`（changed）、`service`（direct）、`app`（transitive）及最短路径 `app -> service -> core`；`graph --format dot` 产出确定性 Graphviz DOT 文本。

### PAR-01：早截断与多核一致性
- Given 50 模块项目，修改底层模块私有函数体（不改导出签名与布局）
- When 跨进程执行 `utiny --cache-dir <dir> build --jobs 4` 与 `utiny --cache-dir <dir> build --full --jobs 1`
- Then 暖增量仅重编 1 个模块、其余 ≥ 49 个下游模块触发 `early_cutoff` 命中，且两次生成的 `.utir` SHA-256 完全相同。

## 3. 五层规格与追溯

- 战略层：使 `UTinyCompiler` 从单包教学/原型编译器升级为可支撑真实中大型工程与 Agent 精准定位的工程化编译器。
- 范围层：依赖图、传递影响、DAG 波次并行、跨进程 `.utmod`/`.utlib` 持久化缓存与 Early Cutoff、大项目压测与 GitHub 真实项目验收；不做分布式远程缓存服务或常驻后台守护进程。
- 结构层：`WorkspaceSnapshot → DependencyGraph (SCC + TopoLayers) → Wave Parallel Scheduler (jobs=N) → Module Cache (Early Cutoff) → Deterministic Linker → Verified .utir`。
- 框架层：CLI 新增 `graph`、`--jobs N`、`--cache-max-bytes`、`--root`/`--compile-commands`、`impact --transitive`；严格保持既有命令与 JSON v1 兼容。
- 表现层：N/A（无 UI；JSON v1 + Graphviz DOT 文本）。
- 验收 ID：`TEST-M2-GRAPH-*`、`TEST-M5-PAR-*`、`TEST-M5-EARLY-CUTOFF-*`、`TEST-M6-LARGE-*`、`TEST-M6-GITHUB-REAL-*`。
