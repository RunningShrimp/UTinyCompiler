# c-xxhash —— xxHash v0.8.2

- 上游：https://github.com/Cyan4973/xxHash ，tag `v0.8.2`
- 许可证：BSD-2-Clause（`LICENSE`）
- 收录范围：根目录 5 个核心文件（`xxhash.c` / `xxhash.h` / `xxh3.h` /
  `xxh_x86dispatch.c` / `xxh_x86dispatch.h`），7801 行
- 原始位置：https://codeload.github.com/Cyan4973/xxHash/tar.gz/refs/tags/v0.8.2

## 入库改动

**源码零修改。** 未收录 `cli/`（独立可执行程序）与 `tests/`（依赖上游基准框架）。

## 参考工具链基准

```bash
clang -std=c11 -O2 -c src/xxhash.c -o xxhash.o
```

clang 21.0.0 退出码 0，导出 `XXH64` / `XXH3_64bits`。
