<!-- SuperProject template v0.1.0 -->
# 安全编码底线

- 所有 manifest、路径、源码字节、JSON 请求和 .utir 产物都在边界处校验类型、长度、编码、摘要和版本。
- 拒绝路径穿越、符号链接、重复物理文件、隐式目录扫描和未列入 manifest 的输入。
- 诊断、日志和测试夹具不得写入密钥、令牌或真实用户数据。日志保留 snapshot、request 和 diagnostic ID，不保留完整源码正文。
- 新增依赖必须记录需求、替代方案、兼容 Rust 1.85 的证据并获得人工批准。Cargo.lock 由 Hook 保护。
- 只执行经 verify_ir 校验的 IR。篡改、版本不符、快照不符和截断产物拒绝运行。
- 编译失败、运行故障、资源耗尽和内部错误分别记录，不把工具错误算作语言故障通过。

验证：bash scripts/self-check.sh、cargo test --locked --workspace --test ir_vm、cargo test --locked --workspace --test compiler_oracle。

本项目没有服务端、鉴权、数据库迁移或 UI。对应检查在 G5 记录为 N/A。
