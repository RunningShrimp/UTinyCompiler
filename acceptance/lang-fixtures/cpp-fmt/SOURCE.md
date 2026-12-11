# cpp-fmt —— {fmt} 11.1.4

- 上游：https://github.com/fmtlib/fmt ，tag `11.1.4`
- 许可证：MIT（`LICENSE`）
- 收录范围：`include/fmt/*.h`（14 个）+ `src/*.cc`（3 个），共 16639 行
- 原始位置：https://codeload.github.com/fmtlib/fmt/tar.gz/refs/tags/11.1.4

## 入库改动

**源码零修改。** `src/fmt.cc` 是 C++20 Modules 单元（`export module fmt;`），
SPEC-CPP-001 §4 显式排除 Modules，故 `project.json` 只列 `format.cc` + `os.cc`
两个常规翻译单元；`fmt.cc` 原样保留在目录中但不参与编译。

## 版本选择说明

最初选用 10.2.1，但该版本在 clang 21.0.0 下因 `FMT_STRING` consteval 求值失败
而无法通过语法检查——这是**参考工具链侧**的失败，不能归因于 utiny。
11.1.4 在 clang++ 21.0.0 下干净通过，故采用。

## 参考工具链基准

```bash
clang++ -std=c++20 -fsyntax-only -I include src/format.cc src/os.cc
```

clang++ 21.0.0 退出码 0。
