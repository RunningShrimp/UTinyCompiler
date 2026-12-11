# cpp-nlohmann —— nlohmann/json v3.11.3

- 上游：https://github.com/nlohmann/json ，tag `v3.11.3`
- 许可证：MIT（`LICENSE`，上游 `LICENSE.MIT`）
- 收录范围：`include/nlohmann/` 全部 `.hpp`（45 个文件，24612 行）
- 原始位置：https://codeload.github.com/nlohmann/json/tar.gz/refs/tags/v3.11.3

## 入库改动

**源码零修改。** 未收录 `tests/`（依赖 Catch2）与 `docs/`。
项目另提供 `single_include/nlohmann/json.hpp` 单头形式，未一并收录。

## 参考工具链基准

```bash
clang++ -std=c++20 -O2 -I include -o probe probe.cpp
```

clang++ 21.0.0 编译并运行成功（解析 `{"a":1,"b":[2,3]}`，输出 `sum=6`）。
