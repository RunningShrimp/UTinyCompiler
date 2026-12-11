# rust-anyhow —— dtolnay/anyhow 1.0.95

- 上游：https://github.com/dtolnay/anyhow ，tag `1.0.95`
- 许可证：MIT OR Apache-2.0（`LICENSE-MIT` / `LICENSE-APACHE`）
- 收录范围：`src/` 全部 `.rs`（10 个文件，4269 行）
- 原始位置：https://codeload.github.com/dtolnay/anyhow/tar.gz/refs/tags/1.0.95

## 入库改动

**源码零修改。** 未收录 `build.rs` 与 `tests/`（依赖外部 crate）。

## 参考工具链基准

```bash
rustc --edition 2018 --crate-type=rlib --crate-name anyhow -O -o libanyhow.rlib src/lib.rs
```

rustc 1.99.1 退出码 0（仅 6 条 lifetime elision 警告）。
