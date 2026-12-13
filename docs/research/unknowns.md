<!-- SuperProject template v0.1.0 -->
# G1 证据缺项

记录日期为 2026-12-01。

| ID | 当前状态 | 来源 | 补证时机与记录 |
|---|---|---|---|
| U1 | UNKNOWN，真实使用场景和首批用户可访问性 | 轮 2 访谈 | 以首次闭环试用采集任务规模、参与者、日期与可复验输入。 |
| U2 | UNKNOWN，实际采用的直接工具、人工替代、触发频次与当前耗时 | 轮 1 材料、轮 2 访谈 | 在首批试用前记录现行流程，采集痛点的次数与计数时间窗。 |
| U3 | UNKNOWN，日历发布日期、外部市场窗口、发布渠道和项目止损条件 | 轮 1 与轮 3 | 在对外发布计划中由负责人确认。有日期承诺时记录来源。 |
| U4 | UNKNOWN，M8 产品对照实验的失败阈值和实测基线 | [产品需求 M8](../product/01-product-requirements.md) | 在执行试验前确定阈值、停止规则、比较样本和模型预算。 |
| U5 | UNKNOWN，语法适配率、实际增量性能和证据契约通过率 | [风险评审](../architecture/09-risks-and-open-decisions.md) | 用固定样本运行 Compiler oracle 与 Harness contract，并按 M6 记录性能。 |
| U6 | UNKNOWN，跨宿主（macOS arm64 vs Linux x86_64）`f32`/`f64`/`complex64`/`complex128` 舍入与 NaN 规范化实测一致率（macOS arm64 黄金位模式向量已通过，Linux x86_64 实测待多宿主 CI） | M0–M6（2026-12-02），`ADR-006` | 已在 macOS arm64 完成黄金向量验证（`tests/m1_scalars.rs`），Linux x86_64 待远端多宿主 CI 实跑补证。 |
| U7 | UNKNOWN，C11 宏预处理器（`#define`/`#include`）与显式 manifest 模型结合的产品边界与需求强度 | M0–M6（2026-12-02），`SPEC-TYPE-002` | 当前明确排除隐式头文件发现；后续仅在出现真实用户样本时立项评估。 |
| U8 | UNKNOWN，纯 `std` 句柄内存、标记-清除 GC、`BTreeMap` 映射与单线程调度器在大规模真实项目下的时间/空间开销（200 步全类型增量回归在本地 <0.3s，生产级大规模基准待采集） | M0–M6（2026-12-02），`ADR-008` | 已在 `RunLimitsV2` 预算内通过 M3–M6 功能与 200 步回归验证；大规模生产级性能基准待后续实测归档。 |
| U9 | UNKNOWN，真实外部用户对 C11/Go 全量类型（尤其位域、VLA、泛型、通道）的实际使用分布与故障修复收益 | M0 架构冻结（2026-12-02），承接 U1/U2 | 仍无外部访谈证据，不用于伪造范围结论；待首批试用采集。 |
| U10 | UNKNOWN，大项目（≥50 模块 / ≥200 文件 / ≥2000 函数）下 `--jobs 1/2/4/8` 的实测并行加速比与跨进程 Early Cutoff 实际耗时降幅 | 0.3 M0 草案（2026-12-03），`ADR-011` | M5–M6 合成大项目压测与真实 GitHub 项目实测后归档真实数据。 |
| U11 | UNKNOWN，真实 GitHub 开源仓库（`tinf`/`tiny-AES-c`/`cJSON`/`TheAlgorithms/Go`/`tidwall/match`/`emirpasic/gods`）中特定 GNU C 扩展或 Go 高级语法（如 `goto`/变参/`defer`/内联汇编）对虚拟标准库和前端的边界覆盖缺口 | 0.3 M0 草案（2026-12-03），`ADR-011` | M6 实际拉取并编译运行 6 个锁定 SHA 仓库后逐项记录通过情况与显式 `recognized_unsupported` 边界。 |
| U12 | UNKNOWN，本机无 `brew` 时自动安装 `go` / `cargo-llvm-cov` / `llvm-tools-preview` 在离线或受限网络环境下的安装耗时与回退行为 | 0.3 M0 草案（2026-12-03），环境探测 | M6 运行 `scripts/acceptance/github-real-projects.sh` 时完整记录安装命令与实测版本。 |
| U13 | UNKNOWN，真实外部 AI Agent / Loop Engine 接入 `overlay`、`loop_delta` 震荡截断与 `action_plan` 后的平均迭代轮次降幅与 token 成本节约基线 | 0.4 M0 草案（2026-12-03），`SPEC-LOOP-001` | 缺乏外部生产 Agent 遥测证据，待与真实 Harness 对照实验采集后补证。 |
| U14 | UNKNOWN，外部第三方语言作者基于 `LanguageFrontend` SPI 接入非类 C/Go 语法语言（如函数式/缩进敏感语言）时的接口人体工学与缺失扩展点 | 0.4 M0 草案（2026-12-03），`SPEC-SPI-001` | 本轮以参考第三语言完成内部零侵入验证；外部语言生态适配待后续实测。 |
| U15 | UNKNOWN，极端非结构化/受损大型 C11/Go1 真实代码库上多错误恢复的误报率与级联抑制召回率分布 | 0.4 M0 草案（2026-12-03），`SPEC-FEEDBACK-001` | 本轮通过 `rustc_diagnostics_parity` 与病态对抗用例验证有界不死循环与确定性；大样本真实误报统计待后续采集。 |
| U16 | **已补证（2026-12-04，M4 实测）**：9 个锁定 SHA 仓库的真实代码能力边界已实测归档——Python 确定性算法模块（bubble/merge/shell/heap/counting sort）5/5 原生差分通过；Rust 泛型模块（bubble/selection sort）2/2 通过；C++ 具体 STL/简单模板/虚函数/RAII 4/4 通过。实测发现并登记的前端缺口：`py3 quick_sort`（`random` 宿主熵源正当排除）、`py3 insertion/selection_sort`（IR 超 16 MiB）、`rust merge/quick/heap/insertion_sort`（高级泛型/借用）、`cpp20 json11`/`utfcpp`（超前语法）、`cpp20` 模板跨类模板/指针形参推导缺口。Python 动态元编程、datetime、C++ SFINAE/ADL、Rust HRTB 等仍属 `recognized_unsupported` 边界（见 `INSTANCE.md` 第二十二节）。 | 0.7 M0 草案（2026-12-03），`ADR-017`、`SPEC-{PY,CPP,RUST}-001` | M4 已执行 `scripts/acceptance/polyglot-real-projects.sh`（RESULT: PASS，24 通过 / 0 失败 / 5 recognized_unsupported）。 |
| U18 | UNKNOWN，`ADR-017` 新增 `DetBigInt`/`DynValue`/结构化异常展开/`Rc`/`RefCell` 原语在 Linux x86_64 宿主上的跨平台二进制摘要一致性与大规模多语言项目性能基准 | 0.7 M0 草案（2026-12-03），`ADR-017` | M1/M4 先在 macOS arm64 完成全量 TDD 与差分验证；Linux x86_64 待远端多宿主 CI 实跑补证。 |
| U19 | UNKNOWN，`SPEC-NATIVE-001` 的 `llvm-ir`（`.ll` → `clang`/`ld`）与 `c11-emit`（`.c` → `cc`/`ld`，2026-12-05 已落地，见 `INSTANCE.md` 第三十六节）在 Linux x86_64 / aarch64（上游 LLVM `clang`、GNU `gcc`、`ld.bfd`/`lld`）上的端到端兼容性与 ABI 细节差异；`c11-emit` 另依赖编译器内建 `__builtin_add/sub/mul_overflow` 与 POSIX `/usr/bin/env`，二者在 Linux 各编译器上未实测 | 0.8 M0 草案（2026-12-03），`ADR-018`、`SPEC-NATIVE-001`；`c11-emit` 实测 2026-12-05 | Darwin arm64 已实测：`llvm-ir`（Apple clang 21.0.0 + `ld-27106.1`）；`c11-emit` 24 个差分程序 × `-O0`/`-O2`（`tests/backend_p2_4_c11_differential.rs`）。Linux ELF 生态 2026-12-10 经 Linux aarch64 容器（rust:1.85 + clang 15.0.6）实跑补证：`llvm-ir`/`c11-emit` 管线在 `aarch64-unknown-linux-gnu` 上端到端通过（含 `--emit obj` 符号表与混编 native 链，容器门禁 `scripts/verify-container.sh` 全绿），`aarch64-unknown-linux-gnu` 加入 `SUPPORTED_TARGET_TRIPLES`。剩余 UNKNOWN 收窄为：`x86_64-unknown-linux-gnu` 的同深度实跑与 `__builtin_add/sub/mul_overflow` 在 GNU gcc（非 clang）路径上的行为。 |
| U20 | UNKNOWN，原生 `llvm-ir` 后端产出的二进制在 `-O0`/`-O2` 下对比原生 `clang -O2` / `go build` 的吞吐、冷编译耗时与二进制体积基准 | 0.8 M0 草案（2026-12-03），`ADR-018`、`SPEC-NATIVE-001` | Phase 1 M4 跑完 6 个锁定 SHA GitHub 仓库原生构建后归档实测耗时、产物大小与运行性能数据。 |
| U21 | UNKNOWN，`--debug` 发射的 DWARF 元数据在 `gdb`（Linux）与多版本 `lldb`（macOS）上的源码单步与变量查看兼容边界 | 0.8 M0 草案（2026-12-03），`SPEC-NATIVE-001` | Phase 1 M4 先用本机 `lldb-2103.0.34.407` 实测行号断点；`gdb` 行为待 Linux 环境补证。 |
| U22 | UNKNOWN，Phase 2–5 中 `ADR-017` Python `DynValue`/`DetBigInt` 经 `libutiny_rt_poly.a` 静态链接后的原生运行开销，以及 Phase 4 Query 微粒度增量的实测编译提速比 | 0.8 M0 草案（2026-12-03），`ADR-018` | 待 0.7 合流与 Phase 1/4 分别落地后通过基准套件采集真实数据。 |
| U23 | UNKNOWN，`--safety-checks off` 下故障运算（有符号溢出、除零等）的结果语义：`SPEC-NATIVE-001` AC-NATIVE-07 只要求 `W-NATIVE-SAFETY-DISABLED` 与 `-O0`/`-O2` 计算语义一致，未定义故障运算的回退值。现状（2026-12-05）：`c11-emit` 对算术类故障发射确定的回退（溢出回绕、移位越界得 0、除数为 0 得 0、浮点转整数越界得 0；`-O0`/`-O2` 一致），这是实现约定而非规格，访存类为未定义行为；既有 `llvm-ir` 后端发射无守卫 IR，本机（Darwin arm64）`-O0` 碰巧得到相同结果，`-O2` 则 `SIGTRAP`（退出码 133）。待人裁决：回退值是否入规格、是否要求跨后端一致、VM 在 safety off 下的结果是否对齐 | 0.8 Phase 2 P2-4（2026-12-05），`ADR-018` 支柱 3、`SPEC-NATIVE-001` AC-NATIVE-07 | 样本与实测记录：`docs/acceptance/evidence/lir-p2-4-cli-safety-off-sample.log`、`INSTANCE.md` 第三十六节；语义由人确认后补规格与差分用例。 |
| U24 | UNKNOWN，MSRV Rust 1.85 上的可构建性：本机只装了 1.99.1（现行）与 1.98.1，`cargo +1.98.1 check --locked --workspace --all-targets` 通过（2026-12-05，exit 0），但 1.85 未实际构建；0.8 Phase 2 新增的内部依赖 `utiny-backend → utiny-lir` 的 1.85 兼容性因此只有旁证。ADR-019 的前端拆分（2026-12-06）新增九个 workspace 内部 crate，彼此之间与其余 crate 之间只有路径依赖、没有新的第三方 crate；同一命令在拆分后的最终提交 `b223d23` 的导出树上重跑通过（exit 0、0 警告），1.85 上仍然未构建，结论不变。2026-12-06 用户裁决「安装 1.85 并实测」，安装失败：`rustup toolchain install 1.85.0 --profile minimal` 五次（09:14 三次、09:52、10:04）都停在获取官方渠道清单 `channel-rust-1.85.0.toml.sha256`（`tls handshake eof`）；探测显示 `static.rust-lang.org` 解析到本机 TUN 代理的 `198.18.0.32`，经代理端口 `127.0.0.1:7890` 与 S3 源站访问同样失败；USTC、TUNA 镜像对 1.85.0 渠道返回 404，只有 `rsproxy.cn` 返回 200。没有从镜像安装：是否信任第三方镜像由用户决定，当时尚未给出；其后（2026-12-06）用户在对话框裁决「这个版本过低了，不在做了」——不再实测 1.85，也不从任何镜像安装，本项**不再计划补证** | `AGENTS.md` 工具链声明、`docs/coding/implementation-contract.md` IC-5（2026-12-05、2026-12-06）；`INSTANCE.md` 第三十八节第 7 项、第 12 项与 `docs/acceptance/evidence/frontend-split-followup-toolchain-1-85.log`（2026-12-06） | **不再补证**（2026-12-06 用户裁决）：不重试安装，不从镜像安装，`cargo +1.85 …` 不再执行。清单里的 `rust-version = "1.85"` 没有改动（用户没有裁决修改它）。将来若重新要求 MSRV 证据，由用户发起并指定可接受的下载来源。 |

U1–U4 限制用户行为和市场结论。U5 由实现与验收补证。G1 已确认的范围包括现有证据、候选方案和缺项记录。

## SPEC-ABI-001 M0 登记（2026-12-09，对应规格 §15.4 U-ABI-01..11）

| ID | 当前状态 | 来源 | 补证时机与记录 |
|---|---|---|---|
| U25 | UNKNOWN，`long double` 布局与 ABI（U-ABI-01） | SPEC-ABI-001 §3.4 / M0（2026-12-09） | v1 显式排除；纳入更宽浮点时差分实测。 |
| U26 | UNKNOWN，`TaggedEnum` 跨语言布局（U-ABI-02） | SPEC-ABI-001 §4.5-07 / M0（2026-12-09） | 定义 C 等价布局或永久 utiny-only；当前 ABI-LAYOUT-07 按值拒绝。 |
| U27 | UNKNOWN，大端位域布局（U-ABI-03） | SPEC-ABI-001 BF-04 / M0（2026-12-09） | 大端目标纳入时差分实测。 |
| U28 | UNKNOWN，变参与 `va_list` ABI（U-ABI-04） | SPEC-ABI-001 §5.7 / M0（2026-12-09） | IR 增 `is_variadic` + 默认实参提升 + 实测；当前 ABI-CC-07 显式拒绝变参越界。 |
| U29 | UNKNOWN，`x86_64-apple-darwin` / `aarch64-linux` 实测（U-ABI-05） | SPEC-ABI-001 §3.2 / M0（2026-12-09） | 加目标时差分实测。 |
| U30 | UNKNOWN，aapcs64 HFA 退化为内存的边界细节（U-ABI-06） | SPEC-ABI-001 §5.5 / M0（2026-12-09） | 差分实测（>4 HFA / 混合类）；当前浮点寄存器类按值显式拒绝。 |
| U31 | UNKNOWN，TLS / weak / ifunc 边界语义（U-ABI-07） | SPEC-ABI-001 §6.4 / M0（2026-12-09） | 纳入 v2 时裁决。 |
| U32 | UNKNOWN，Python C shim 的 GIL/异常映射（U-ABI-08） | SPEC-ABI-001 §12 / M0（2026-12-09） | `py3` 真实混编时。 |
| U33 | UNKNOWN，运行期所有权守卫的成本与形态（U-ABI-09） | SPEC-ABI-001 §7.4 / M0（2026-12-09） | 静态面已落地（abi_lifetime 与 check --miri UB 溯源，P3.1v / P5.1d–f）；运行期守卫待设计评审。 |
| U34 | UNKNOWN，`.utiny.abi` note 的格式与解析（U-ABI-10） | SPEC-ABI-001 §3.3-04 / M0（2026-12-09） | `.utmod`/`.utlib` 头记录已落地（P3.1w）；ELF note 面待 P3.1 设计评审。 |
| U35 | UNKNOWN，`AnyScalarOrUnit` 入口策略语义（U-ABI-11） | SPEC-ABI-001 §5.8 / M0（2026-12-09） | 有 profile 启用时实测。 |
