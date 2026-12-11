# go-uuid —— google/uuid v1.6.0

- 上游：https://github.com/google/uuid ，tag `v1.6.0`
- 许可证：BSD-3-Clause（`LICENSE`）
- 收录范围：根目录全部非测试 `.go`（16 个文件，1323 行）+ 上游 `go.mod`
- 原始位置：https://codeload.github.com/google/uuid/tar.gz/refs/tags/v1.6.0

## 入库改动

**源码零修改**（`go.mod` 与上游逐字节一致）。仅剔除 `*_test.go`。

## 参考工具链基准

```bash
CGO_ENABLED=1 go build -buildmode=c-archive -o libuuid.a .
```

go 1.27.3 退出码 0，c-archive 导出 `GoUuidSum`（经 cgo `//export`）。
