# py-moreitertools —— more-itertools v10.5.0

- 上游：https://github.com/more-itertools/more-itertools ，tag `v10.5.0`
- 许可证：MIT（`LICENSE`）
- 收录范围：`more_itertools/` 全部 `.py`（3 个文件，6061 行）
- 原始位置：https://codeload.github.com/more-itertools/more-itertools/tar.gz/refs/tags/v10.5.0

## 入库改动

**源码零修改。** 未收录 `tests/` 与 `docs/`。

## 参考工具链基准

```bash
python3 -c "import sys; sys.path.insert(0,'.'); import more_itertools as m; print(m.__version__)"
```

Python 3.13.12 导入成功，输出 `10.5.0`；`chunked(range(7), 3)` 得到
`[[0,1,2],[3,4,5],[6]]`。
