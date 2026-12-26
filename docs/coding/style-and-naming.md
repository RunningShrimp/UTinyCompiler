<!-- SuperProject template v0.1.0 -->
# Rust 风格与命名

- 变量和类型名表达语义。布尔值使用 is_、has_、should_ 或 can_ 前缀。
- 函数名使用动作和对象，避免 data、temp、common、helper 等空泛名称。
- 遵循宪法 v2.0 C7/C11（「每一行代码都是负担」）：废除固定 50 行函数 / 300 行单文件机械拆分阈值，改以领域内聚、单一职责与阅读局部性组织模块，复杂函数以 `clippy` 复杂度诊断（如 `clippy::cognitive_complexity`）与清晰职责边界为准；禁止机械切分 `*_fn.rs`、`*_pub_fn.rs`、`*_2.rs` 等碎片文件，禁止泛滥 `use super::*;`（目标 `< 5%`，由 `TEST-ARCH-03` 与 `TEST-ARCH-04` 棘轮守护）。
- 注释只说明约束、原因或陷阱，不复述代码。魔法数、预算和重试次数必须有规格或决策 ID 来源。
- 面向 CLI 的错误信息包含失败动作、原因和下一步。内部日志不暴露路径之外的敏感内容。
- 格式统一由 cargo fmt 处理，导入按标准库、第三方、本项目分组。

验证：cargo fmt --all -- --check、cargo clippy --locked --workspace --all-targets -- -D warnings。
