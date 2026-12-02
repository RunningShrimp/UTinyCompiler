<!-- SuperProject template v0.1.0 -->
# Rust 2024 与语言前端约定

语言：Rust 2024，最低 Rust 1.85。前端目标：C0 与 Go0。

## 推荐

| 场景 | 约定 |
|---|---|
| 错误处理 | 使用类型化 Result 和稳定诊断，不用 panic 表达用户输入错误 |
| 公开契约 | 共享 Driver、明确结构体和版本化 schema |
| 不可变输入 | 先捕获 Snapshot，再把快照摘要传入阶段 |
| IR 执行 | VM 只接收 VerifiedIr |
| 并发状态 | 用明确状态迁移和原子缓存发布表达并发边界 |
| 迭代器和集合 | 使用标准库集合与迭代器，保持排序稳定 |

## 禁止

- 用 unwrap 或 expect 处理可由输入触发的错误。
- 从前端直接调用 CLI，或让 VM 依赖源语言 AST。
- 混用 C0 与 Go0 的算术、入口和分号规则。
- 用字符串拼接代替结构化诊断或 JSON schema。
- 为了通过测试关闭警告、放宽断言或引入未经批准的依赖。
- 用全局可变状态绕过 Session 和缓存状态迁移。

验证：cargo clippy --locked --workspace --all-targets -- -D warnings、cargo test --locked --workspace --all-targets。
