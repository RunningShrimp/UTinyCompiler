# go-gods —— emirpasic/gods v1.18.1

- 上游：https://github.com/emirpasic/gods ，tag `v1.18.1`
- 许可证：BSD-2-Clause（`LICENSE`）
- 收录范围：全部非 `examples/` 目录，含 `*_test.go`（106 个 `.go` 文件，23175 行）
- 原始位置：https://codeload.github.com/emirpasic/gods/tar.gz/refs/tags/v1.18.1

## 入库改动

**源码零修改。** 仅剔除 `examples/`（每个子目录是独立的 `package main`，
与库包混在同一 go.mod 根下会干扰包发现）。测试文件原样保留。

## 行数口径

`go.mod` 发现会跳过 `*_test.go`（见 `crates/utiny-core/src/workspace/resolve_include_dir_fn.rs`），
所以本夹具有两个行数：

- 入库总行数 **23175**
- utiny 实际编译行数 **8773**

测量脚本 `acceptance/scripts/measure-lang-fixtures.sh` 同时报告两者。

## 参考工具链基准

```bash
go build ./...
```

go 1.27.3 退出码 0。
