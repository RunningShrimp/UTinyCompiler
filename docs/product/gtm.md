<!-- SuperProject template v0.1.0 -->
# GTM 与对外叙事

> 2026-12-03 修订：对齐 [宪法 C3 / C8.5–C8.7](../specs/constitution.md)、[ADR-015](../decisions/adr/ADR-015-pure-compiler-boundary-and-strict-diagnostics.md) 与 [ADR-018](../decisions/adr/ADR-018-native-compiler-infrastructure-and-six-pillars.md) 确立的**原生多语言编译器基础设施**定位。

## 一句话叙事

UTinyCompiler 是一款用 Rust 2024 打造的**纯粹原生多语言编译器基础设施**：提供统一的 `rustc` 级多语言严格静态检查、分层 HIR / SSA LIR 中端优化、跨语言统一 ABI 链接与微粒度增量构建，并通过可插拔后端驱动本机 `clang`/`cc`/`ld` 直接产出独立原生二进制与库，同时内置 Miri/Loom 级确定性验证与差分审计引擎。

## 首批目标对象

- 希望在多语言工程中获得统一严格静态检查、跨语言静态 ABI 校验与原生编译性能的系统/基础库开发者；
- 需要轻量、零 C++ FFI 依赖、模块清晰的 Rust 编译器基础设施以扩展新前端、优化 Pass 或后端的编译器工程师；
- 需要稳定、确定性、纯标准 CLI + `diagnostic-json.schema.json` 诊断反馈的 CI 团队与外部编码工具调用方。

## 对外发布证据与红线

- 发布渠道、对外市场窗口与具体日历发布日期当前仍为 `UNKNOWN`（来源日期：2026-12-01 / 2026-12-03，见 [未知项清单](../research/unknowns.md) `U3`）。
- 任何对外发布材料须**以真实已验收门禁证据为上限**：当前已实证范围为 `0.1–0.6`（9 个内置 profile、纯编译器四道发布门、6 个真实 GitHub C11/Go 仓库差分、总行覆盖率 ≥ 80%）；`0.7`（Python/C++20/Rust 2024）标明为开发中；`0.8+`（`ADR-018` 原生后端与六大支柱）在 Phase 1–5 实际通过 Native Backend Oracle 前不得宣称已交付。

## 定价与商业模式

`UNKNOWN`（2026-12-03）。当前产品形态为本地单机纯编译器 CLI 与可嵌入 Rust 库，不据此推断商业模式。

## 发布风险

真实外部用户采用分布、跨宿主 Linux x86_64/ELF 工具链兼容性、原生性能与体积基准以及市场窗口均记录为 `UNKNOWN`（`U1`–`U3`、`U19`–`U22`）。未补证前不夸大跨平台兼容承诺或发布日期。
