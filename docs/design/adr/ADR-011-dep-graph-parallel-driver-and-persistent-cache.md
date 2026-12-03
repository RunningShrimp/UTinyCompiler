# ADR-011：一等公民依赖图、并行编译调度、跨进程缓存与真实 GitHub 项目验收方案

- 状态：M0 已批准（2026-12-03；用户书面批准 M5 引入 `rayon`）
- 日期：2026-12-03
- 关联规格：`SPEC-GRAPH-001`、`SPEC-INC-001`、`SPEC-SEM-001`

## 1. 一等公民依赖分析图（`crates/utiny-driver/src/graph.rs`）
- **数据模型（`utiny.graph.v1`）**：
  - `nodes: Vec<GraphNode>`：`{ id, kind: "module"|"file"|"header"|"symbol", label, path, module_id }`（按 `(kind, id)` 字典序排序）
  - `edges: Vec<GraphEdge>`：`{ from, to, kind: "includes"|"imports"|"calls"|"defines"|"links_stdlib", source }`（按 `(from, to, kind, source)` 字典序排序）
  - `cycles: Vec<Vec<String>>`：Tarjan 强连通分量算法求出的全部环（每环旋转至字典序最小节点为首，环列表按字典序排序）
  - `topo_layers: Vec<Vec<String>>`：无环模块按入度分层（Kahn 分层拓扑序），直接驱动并行波次调度。
- **查询与导出**：
  - `utiny --format json graph --manifest/--root ...` 返回 JSON v1 封装；
  - `utiny graph --format dot ...` 输出稳定排序的 Graphviz DOT；
  - `impact --transitive` 沿反向依赖边做 BFS，输出 `changed`、`direct_affected`、`transitive_affected` 与最短影响路径。

## 2. 并行编译调度与第三方并发 Crate 评估（`std::thread::scope` vs `rayon`）

| 评估维度 | 方案 A：纯 `std::thread::scope` 有界工作池（推荐） | 方案 B：引入 `rayon` (`1.10+`) |
|---|---|---|
| 第三方依赖增量 | **0**（维持 `serde`/`serde_json`/`sha2` 极简 3 依赖） | 新增 `rayon` 及约 5–6 个传递 crate，须修改 `Cargo.toml`/`Cargo.lock` |
| `--jobs N` 隔离与控制 | 每次调度按 `N.min(wave.len())` 精确创建作用域线程，无全局线程池污染测试会话 | 需按 `Session` 构建局部 `ThreadPoolBuilder` 或共享全局池 |
| 确定性归并保证 | 每个任务写入预分配索引槽 `Vec<Mutex<Option<...>>>` 或 `scope` 分片，最终按 `module_id` 顺序合并，**任意 N 字节级一致** | 同样可配合 `collect()` 保序归并 |
| 实现复杂度与覆盖率 | ~70 行安全纯 Rust，无 `unsafe`，易于单元测试覆盖 | 外部封装略简洁，但需人工书面批准锁文件变更 |

**架构建议**：默认采用 **方案 A（纯 `std::thread::scope` 有界波次并行池）**，零新增依赖即可完整达成 DAG 波次并行、模块内函数体并行与 `--jobs 1/2/4/8` 字节级一致；若用户偏好引入 `rayon`，则在 M0 对话框获书面批准后再修改 `Cargo.toml`/`Cargo.lock`。

## 3. 跨进程细粒度持久化缓存与 Early Cutoff（`crates/utiny-driver/src/cache.rs`）
- **磁盘布局（`<cache-dir>/v3/`）**：
  - `lex/<key>.json`：词法与 C11 预处理快照（键含源文件摘要 + 全部传递包含头文件摘要 + `-D`/`-I` 规范摘要）
  - `iface/<key>.json`：模块 `InterfaceDigest` 与导出符号摘要
  - `mod/<key>.utmod`：经校验单模块 IR（键含模块自身内容摘要 + 直接依赖模块的 `InterfaceDigest` 集合 + 编译器/数据模型/规则版本）
  - `lib/<key>.utlib`：预编译虚拟标准库归档（按标准库源码摘要一次性编译、跨项目跨进程持久化复用）
- **Early Cutoff 机制**：
  1. 波次 `L` 的模块 `M` 若源码改变则重编，产出新 `M.interface_digest`；
  2. 波次 `L+1` 的下游模块 `D` 以其直接依赖的最新 `InterfaceDigest` 计算缓存键；
  3. 若 `M.interface_digest` 未变，则 `D` 的缓存键不变，直接命中 `mod/<key>.utmod`，零重编！
- **并发与容量治理**：
  - 写入一律采用 `<path>.tmp.<pid>.<tid>.<seq>` + `fsync`/原子 `rename`，损坏/截断/摘要失配回退为 miss；
  - 默认总磁盘配额 **512 MiB**（可通过 `--cache-max-bytes` 配置），超限时按确定性 LRU/世代与键字典序淘汰；解除原单快照 4096 函数体硬上限。

## 4. 真实 GitHub 开源项目验收清单（M6，2026-12-03 实时校验 SHA）

所有外部仓库均由独立验收脚本 `scripts/acceptance/github-real-projects.sh` 浅克隆至独立临时/外部缓存目录（不入库）并强制校验锁定 `commit SHA`；克隆完成后 `utiny` 全程离线编译、链接与运行。

| 编号 | 语言 | 仓库 URL | 锁定 `commit SHA` | 许可证 | 入口与差分对照设计 |
|---|---|---|---|---|---|
| **C-1** | C11 | `https://github.com/jibsen/tinf.git` | `57ffa1f1d5e3dde19011b2127bd26d01689b694b` | zlib | 6 个 `.c` 翻译单元（`tinflate.c`/`tinfzlib.c`/`tinfgzip.c`/`adler32.c`/`crc32.c`）+ `src/tinf.h`；校验 CRC32、Adler32 与 zlib/gzip 解压黄金样本，与 `clang -std=c11` 逐字节对照 |
| **C-2** | C11 | `https://github.com/kokke/tiny-AES-c.git` | `23856752fbd139da0b8ca6e471a13d5bcc99a08d` | Unlicense | `aes.h` + `aes.c` + 确定性驱动，测试 `-DCBC=1 -DECB=1 -DCTR=1` 条件宏编译与 AES-128 ECB/CBC/CTR 加解密往返输出，与 `clang -std=c11` 对照 |
| **C-3** | C11 | `https://github.com/DaveGamble/cJSON.git` | `6d9f2443ab071f86e5d9b43025a40929ec41c46c` | MIT | ~3,200 行 `cJSON.h` + `cJSON.c`（含 `compile_commands.json` 发现），测试 JSON 解析/字段提取/重构与 `cJSON_PrintUnformatted` 输出，与 `clang -std=c11` 对照 |
| **Go-1** | Go | `https://github.com/TheAlgorithms/Go.git` | `5ba447ec5ff3d1213de65b92e726ee74c5d5cc19` | MIT | 零外部依赖大型多包 `go.mod` 仓库；构建并运行跨包调用 `constraints` + `sort`（QuickSort/MergeSort）+ `search`（BinarySearch）+ `math` 的确定性驱动，与 `go build` 对照 |
| **Go-2** | Go | `https://github.com/tidwall/match.git` | `afc69bce52e08c02e78156a7697bd808fc868ec5` | MIT | 零外部依赖 `go.mod` 通配符匹配引擎（`unicode/utf8`）；运行多组 ASCII/UTF-8 通配符与 `MatchLimit` 用例，与 `go build` 对照 |
| **Go-3** | Go | `https://github.com/emirpasic/gods.git` | `1d83d5ae39fbb0de45a60365791ff1c8b9bae953` | BSD-2-Clause | 零外部依赖多包泛型容器库（`containers`/`lists`/`lists/arraylist`/`stacks/arraystack` 等子包，避开宿主时钟函数）；验证跨包泛型容器增删排序与 `String()` 输出，与 `go build` 对照 |

## 5. M6 外部工具链前置检测与自动安装映射

当前宿主机（macOS arm64，2026-12-03 实测）状态：`git`、`clang`、`gcc`、`rustup`、`cargo` 已就绪；`go`、`cmake`、`bear`、`cargo-llvm-cov`、`llvm-tools-preview`、`brew` 缺失。M6 验收脚本将按 OS 自动检测并非交互安装缺失外部工具（绝不改动本仓库 `Cargo.toml`/`Cargo.lock`）：

| 工具 | 用途 | macOS 自动安装路径 | Linux (Debian/Ubuntu) 自动安装路径 |
|---|---|---|---|
| `git` | 拉取与锁定 GitHub 仓库 | `xcode-select` / `brew install git` | `apt-get install -y git` |
| `clang` / `gcc` | C11 原生参考对照编译 | 系统自带 / `brew install llvm` | `apt-get install -y clang` |
| `go` | Go 原生参考对照编译 | 优先 `brew install go`，无 `brew` 时从 `https://go.dev/dl/` 下载官方 arm64/amd64 tarball 解压至用户局部目录（如 `~/.local/utiny-tools/go`）并注入 `PATH` | `apt-get install -y golang-go` 或官方 tarball |
| `cmake` / `bear` | 生成/验证真实项目 `compile_commands.json` | `brew install cmake bear` 或使用脚本内置确定性 `compile_commands.json` 生成器回退 | `apt-get install -y cmake bear` |
| `llvm-tools-preview` + `cargo-llvm-cov` | 仓库标准覆盖率命令 | `rustup component add llvm-tools-preview` + `cargo install cargo-llvm-cov --locked`（保留安装日志与版本号） | 同左 |
