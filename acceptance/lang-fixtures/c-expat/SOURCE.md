# c-expat —— expat R_2_6_4

- 上游：https://github.com/libexpat/libexpat ，tag `R_2_6_4`
- 许可证：MIT（`LICENSE`，上游 `expat/COPYING`）
- 收录范围：`expat/lib/` 全部 `.c`/`.h`（20 个文件，16377 行）
- 原始位置：https://codeload.github.com/libexpat/libexpat/tar.gz/refs/tags/R_2_6_4

## 入库改动

**源码零修改。** 唯一非上游文件是 `include/expat_config.h`——上游由 CMake
`configure_file` 从 `expat_config.h.cmake` 生成，此处按最小确定性配置手工固化
（对应 macOS/arm64 + clang 21.0.0），关闭 `HAVE_GETRANDOM`（确定性 VM 不暴露宿主熵源）。

## 参考工具链基准

```bash
clang -std=c11 -fsyntax-only -I include -I src -Wno-implicit-function-declaration src/*.c
```

clang 21.0.0 退出码 0。
