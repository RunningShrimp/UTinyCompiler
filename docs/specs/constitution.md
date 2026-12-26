# UTinyCompiler 项目宪法

版本：2.0｜生效日期：2026-12-26（2026-12-26 经用户 G0-v2 签核生效）｜批准人：用户

本宪法是 UTinyCompiler v2.0 的最高架构与治理约束。历史版本 v0.1（2026-12-01 至 2026-12-26，含原 C8.2–C8.8 演进范围）已无损归档至 `docs/archive/constitution-v0.1-2026-12.md`。

## C1 规格是真相源且与代码零漂移

每个功能与重构必须有经确认的规格。规格使用 EARS 或 Given-When-Then，明确范围、显式不做项、验收人与可执行验证命令。规格文档描述的管线与依赖方向必须与实际主干代码 1:1 对齐；严禁长期保留「纸面架构声明经过某中端，实际主干却绕过该中端」的虚假文档。

## C2 人工决策、诚实边界与 UNKNOWN 纪律

产品定位、范围取舍、架构 Gate 与第三方依赖变更一律由用户确认。凡未在真实目标环境验证的平台行为、性能指标或开源工程通过率，必须标注为 `UNKNOWN` 并附来源日期。**反作弊红线**：严禁通过将常见语言特性塞入 `recognized_unsupported`、编写迎合测试夹具的假标准库桩、或修改第三方验收源码来美化通过率。

## C3 纯粹原生多语言狭腰编译器基础设施定位

UTinyCompiler v2.0 定位为**纯粹的本地原生多语言狭腰编译器基础设施（Narrow-Waist Native Compiler Infrastructure）**：
- **上游双轨**：仅自研 **1 个工业级核心前端**（ISO C11/C23 + GNU C 扩展，直读真实目标 sysroot 头文件与系统 `libc`），依次攻克 `libuv` → `TinyCore`（musl + BusyBox）→ `Linux kernel`（`tinyconfig`）；其余语言（Rust / Go / C++ / Python）通过正交前端桥接 SPI 接入真实上游编译器语义（`rustc_codegen_utiny` / Go `go/ssa` / Clang AST / CPython C-API），绝不重复造 5 个残缺玩具前端；
- **中端狭腰**：单一正交 SSA 寄存器 IR（`utiny-ir` v3，Arena + Typed Index + 显式 Def-Use + Typestate 校验）+ 统一跨语言 ABI 层（`utiny.abi.v1`）+ 真正的按需红绿增量查询图（`utiny-db`）；
- **下游原生后端 SPI**：以 `llvm-ir`（含 GNU inline asm / `asm goto` → LLVM `callbr`、完整 DWARF5 与净化可审计的 `ToolchainPort`）为主力后端，保留按需扩展 `cranelift` 直接 `.o` 后端的对称接口。

**三条不可协商红线**：
1. **零虚拟机 / 零内置解释器**：彻底移除 `utiny-vm32-v1`、`utiny-vm64-v2`、`LirInterp`、`.utir` / `.utir.lazy` 产物格式以及模拟动态语言解释器的漏内存运行时（如 `rt_poly.c`）。本项目只产出并验证原生机器码/目标文件/静动态库与规范 IR 文本；
2. **严守纯编译器边界**：不内置任何 Harness Engine、Loop Engine、Agent 专用协议/控制信封、IDE/LSP/MCP 服务或源码自动改写能力。彻底移除违宪的 `tools/utiny-mcp/` 与 `llms*.txt` 复辟通道；
3. **严禁虚假标准库**：原生编译必须消费真实目标 sysroot 头文件、真实系统库（`libc`/`libpthread`/`libstdc++`/`libc++`）或真实上游语言运行时；严禁以硬编码常量、空壳头文件或篡改标准库类型特征（`type_traits` 等）替代真实实现。

## C4 双模式确定性与快照绑定

1. **离线确定性模式**（`check`、`graph`、`--explain`、`--emit ir|llvm-ir`）：严格离线确定、零外部进程调用；相同显式输入、参数与目标产生字节级一致输出。
2. **原生工具链模式**（默认 `build` / `--emit exe|obj|staticlib|cdylib`）：通过显式注入的 `ToolchainPort` 在净化环境（`LC_ALL=C`、`TZ=UTC`、`SOURCE_DATE_EPOCH=0`、路径前缀重映射 `-ffile-prefix-map`）中调用可审计的本机 `clang`/`cc`/`lld`/`ar`。所有代码生成、链接参数与目标符号名必须严格依据 `TargetSpec` / `--target-triple` 决定，**严禁使用宿主编译期 `#[cfg(target_os)]` 泄漏**。失败或存在错误时绝不在 `--out` 发布或覆盖任何产物。

## C5 正确性先于复用

1. **编译期强制校验**：通过 Typestate 模式（`SsaModule<Unverified> -> SsaModule<Verified> -> SsaModule<Optimized>`），在 Rust 类型系统层面禁止任何未校验 IR 进入优化或代码生成后端。
2. **完备增量契约**：增量查询键必须覆盖全部源文件、传递头文件闭包、预定义宏、编译标志、目标三元组与工具链指纹；缓存值必须一并持久化全部诊断（含 `warning`），严禁缓存命中丢失警告并绕过 `--deny-warnings`。
3. **等价性不变量**：任意暖增量与并行构建（`--jobs 1/2/4/8`）必须在产出 IR/对象文件与运行结果上同 `--full --jobs 1` 严格等价；缓存损坏、版本不匹配或失效一律按 miss 保守重算。

## C6 技术栈边界与透明依赖评审（R5 升级）

本项目使用 Rust 2024、Cargo workspace、单机 CLI 与 Rust 库，严禁网络服务。AI 不得擅自修改 `Cargo.toml` 或 `Cargo.lock`。践行 **C11**，当零依赖自研会导致高缺陷率或数千行脆弱轮子（如手写 CLI 参数解析、64 位 FNV-1a 伪查询表、缺符号表的 `ar` 归档器、脆弱的增量依赖追踪或手写目标文件编码）时，应提交一份 **R5 依赖评审卡**（列明：候选 crate、是否纯 Rust 零 C 绑定、替代的自研代码行数、消除的已知缺陷与备选降级方案），经用户书面/对话框批准后方可引入。

## C7 生产级门禁与语义内聚纪律

1. **核心质量门**：严格 TDD（先红后绿并保留证据）、`cargo fmt --all -- --check`、`cargo clippy --locked --workspace --all-targets -- -D warnings`、`cargo test --locked --workspace --all-targets` 以及 `cargo llvm-cov --locked --all-features --workspace --lcov --output-path lcov.info --fail-under-lines 80`。
2. **废除 300 行机械切文件门禁**：彻底废除 `TEST-LAYOUT-05/07` 固定行数阈值与 `scripts/refactor/` 自动切文件工具。模块组织以**领域内聚、单一职责与阅读局部性**为准；改用 **DDD 限界上下文依赖方向白名单 + 零循环依赖 + `clippy::cognitive_complexity` + 跨文件 `use super::*; < 5%` 棘轮监控** 守护代码质量。
3. **仓库纯净纪律**：严禁将第三方开源源码（如 `acceptance/` 22 万行夹具）或原始覆盖率/构建日志（`lcov-final.info`、门禁全量输出 log）提交入主仓库。真实开源验证语料一律由外部拉取脚本按锁定 `commit SHA` 拉取至仓外临时目录运行。

## C8 v2.0 破冰范围与历史退役清单

### 8.1 正式退役并移除的历史遗产
- 全部 3 套解释器/VM：`utiny-vm32-v1`、`utiny-vm64-v2`、`tests/common/lir_interp*`；
- IR v1 及其升降级：`utiny.ir.v1`、`lift_v1`、`.utir` / `.utir.lazy` 产物与 Route A/C 懒分割机制；
- 历史玩具与冗余版本 profile：`c0-safe/0.1`、`go0/0.1`、`minilang/0.1` 及堆叠的 13 个版本化 profile（收敛为按语言标识 + `--std` 标志驱动）；
- 旁路死胡同与伪组件：`utiny-lir`、`c11-emit`、静态 `check --miri`（`ub_lifetime`）、`--explore-concurrency`、`utiny-query`、`driver/query_layers.rs`、复辟的 `utiny info`/`query`/`semantic_index`；
- 虚假标准库与违宪/冗余资产：`utiny-stdlib` 虚拟头与手写 IR 字节码内建、`py_core_rt.py`、`rt_poly.c`（在 3B.4 退场前冻结/隔离）、`tools/utiny-mcp/`、`llms*.txt`、`scripts/refactor/`、`acceptance/` 入库第三方源码与 `docs/acceptance/` 原始日志垃圾。

### 8.2 v2.0 四波次演进范围
- **Wave 0（治理复位）**：落盘本宪法 v2.0、废除 300 行门禁、重构架构边界测试、清理非源码违宪与日志噪音；
- **Wave 1（VM 全线退场与死胡同切除）**：清除全部 VM/IR v1/LIR+C11/玩具 profile/未接线查询代码，切换默认原生构建并修复已知 P0 堆溢出/交叉编译/`--deny-warnings` 漏洞；
- **Wave 2（狭腰重建）**：按 Clean Arch + DDD 重整为 8–9 个高内聚 crate（`utiny-base`、`utiny-abi`、`utiny-ir`、`utiny-db`、`utiny-frontend-kit`、`utiny-backend-llvm`、`utiny-driver`、`utiny-cli` 等），合并微文件、废除假标准库、落地单一正交 SSA IR 与声明式诊断表，源码净减 ≥ 50%；
- **Wave 3（路线 A · 6 大标杆攻坚）**：Track 3A 工业级 C11/C23/GNU11 前端依次攻克 `libuv` → `TinyCore`（musl + BusyBox）→ `Linux kernel`（`tinyconfig`）；Track 3B 薄上游桥接打通 `rustc`（`rustc_codegen_utiny`）→ Go（`go/ssa`）→ C++（Clang AST）→ Python（CPython C-API + 原生热路径扩展，端到端跑通 `FastAPI` 生态）。

## C9 Gate 顺序

严格按 **`G0-v2（宪法 v2.0 与 SPEC-V2-REBUILD 签核）→ Wave 0 出口门 → Wave 1 出口门 → Wave 2 出口门 → Wave 3 分里程碑门（3A-1 libuv / 3A-2 TinyCore / 3A-3 Linux / 3B-1..4 桥接）`** 顺序推进。未通过上一波次出口门并留存真实命令行验证输出前，不得进入下一波次。

## C10 v2.0 五道纯原生编译器发布门

1. **Native Compiler & Upstream Differential Oracle**：`utiny(-O0) == utiny(-O2) == 上游参考编译器（clang / gcc / rustc / go / cpython）` 的运行 stdout/stderr 与退出码逐字节等价；
2. **Diagnostics Quality Oracle**：`rustc` 级精准多错误恢复、毒化防级联、`short`/`human`/`json`/`json-compact` 纯诊断输出（严格遵守 `diagnostic-json.schema.json`，零 Agent 控制字段），以及单一声明式 `ExplainRegistry` 100% 覆盖且零重复 ID；
3. **Incremental & Parallel Parity**：`--jobs 1/2/4/8` 与跨进程暖增量（含头文件闭包、宏与警告缓存）同 `--full --jobs 1` 严格等价；
4. **Narrow-Waist SPI & ABI Contract**：上游前端/桥接 SPI、下游 `NativeEmitter` SPI、`utiny.abi.v1`（含 SysV AMD64 / AAPCS64 HFA、packed 位域、超对齐、变参 `va_list`）及 `utiny-base` 零 IO / 零语言硬编码契约全部由自动化测试强制；
5. **Sanitizer & Real-World Corpus Gate**：原生产物在 `--sanitize=address,undefined,thread` 下零内存/UB/数据竞争报警，并持续通过仓外锁定 SHA 的真实开源工程语料回归。

## C11 每一行代码都是负担（Every Line of Code Is a Liability）

代码不是资产，而是持续产生理解成本、维护成本、缺陷面与重构摩擦的**负债**；能够以更少代码、更高正交性或复用成熟边界解决的问题，绝不通过堆砌代码量解决：
1. **减法优先于加法**：任何新特性或重构优先评估能否通过**删除死路径、合并重复抽象、下沉公共设施或淘汰历史兼容包袱**来抵消或净减少代码行数；新增代码必须证明不可替代的净价值；
2. **禁止指标主义导致的虚假拆分**：严禁为迎合机械行数阈值将高内聚模块打碎为海量 `*_fn.rs` / `*_2.rs` 碎片文件、泛滥 `use super::*;` 或把私有成员暴露为 `pub(super)`/`pub(crate)`；
3. **禁止并行死胡同与纸面架构**：严禁长期并存未被主干消费的旁路子系统、多套重复 IR/缓存/解析器或虚假标准库桩；
4. **复用与边界优先于重复造轮子**：跨模块/前端共性能力必须抽离至公共基础设施；零依赖自研会导致高缺陷率时，按 C6/R5 提请依赖评审。

**量化红线**：Wave 2 出口 `crates/*/src/ ≤ 95,000 LOC`（较 v0.1 基线 201,262 净减 ≥ 52%）、文件数 `≤ 150`、跨文件 `use super::*; < 5%`；Wave 3 桥接替换旧玩具前端后进一步收敛至 `~45,000–65,000 LOC`。
