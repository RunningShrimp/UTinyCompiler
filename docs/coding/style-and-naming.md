<!-- SuperProject template v0.1.0 -->
# Rust 风格与命名

- 变量和类型名表达语义。布尔值使用 is_、has_、should_ 或 can_ 前缀。
- 函数名使用动作和对象，避免 data、temp、common、helper 等空泛名称。
- 函数体超过 50 行或单文件超过 300 行时拆分，并在任务中登记边界理由。
- 注释只说明约束、原因或陷阱，不复述代码。魔法数、预算和重试次数必须有规格或决策 ID 来源。
- 面向 CLI 的错误信息包含失败动作、原因和下一步。内部日志不暴露路径之外的敏感内容。
- 格式统一由 cargo fmt 处理，导入按标准库、第三方、本项目分组。

验证：cargo fmt --all -- --check、cargo clippy --locked --workspace --all-targets -- -D warnings。
