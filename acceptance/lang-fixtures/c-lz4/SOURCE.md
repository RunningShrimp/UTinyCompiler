# c-lz4 —— lz4 v1.9.4

- 上游：https://github.com/lz4/lz4 ，tag `v1.9.4`
- 许可证：BSD-2-Clause（`LICENSE`，上游 `lib/LICENSE`）
- 收录范围：`lib/` 全部 `.c`/`.h`（11 个文件，10187 行）
- 原始位置：https://codeload.github.com/lz4/lz4/tar.gz/refs/tags/v1.9.4

## 入库改动

**源码零修改。** `lib/xxhash.c` / `lib/xxhash.h` 是 lz4 内嵌的 xxHash 副本，
随 `lib/` 一并收录，不与 `c-xxhash` 夹具共用。

## 参考工具链基准

```bash
clang -std=c11 -O2 -c src/lz4.c -o lz4.o
clang -std=c11 -O2 -c src/lz4hc.c -o lz4hc.o
clang -std=c11 -O2 -c src/xxhash.c -o xxhash.o
ar rcs liblz4.a lz4.o lz4hc.o xxhash.o
```

clang 21.0.0 退出码 0，导出 `LZ4_compress_default` / `LZ4_decompress_safe`。
