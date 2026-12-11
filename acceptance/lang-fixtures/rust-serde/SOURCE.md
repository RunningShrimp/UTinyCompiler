# rust-serde —— serde v1.0.219

- 上游：https://github.com/serde-rs/serde ，tag `v1.0.219`
- 许可证：MIT OR Apache-2.0（`LICENSE-MIT` / `LICENSE-APACHE`）
- 收录范围：`serde/src/` 全部 `.rs`（19 个文件，16176 行）+ `serde/Cargo.toml`
- 原始位置：https://codeload.github.com/serde-rs/serde/tar.gz/refs/tags/v1.0.219

## 入库改动

**源码零修改**（`Cargo.toml` 末尾追加空 `[workspace]` 表，使其不被仓库根 workspace 吞并；
这是构建隔离，不改变 crate 语义）。未收录 `serde_derive`（过程宏 crate，SPEC-RUST-001 §4 显式排除
外部 proc-macro）与 `test_suite`（依赖外部 crates.io 包）。

## 参考工具链基准

serde 声明 `edition = "2018"`，必须按该 edition 编译（用 2021/2024 会触发
`E0782` 裸 trait object 错误，这是 edition 差异而非项目问题）：

```bash
rustc --edition 2018 --crate-type=lib --cfg 'feature="std"' -o /tmp/libserde.rlib src/lib.rs
```

rustc 1.99.1 退出码 0（仅 2 条 lifetime elision 警告）。
