# py-boltons —— mahmoud/boltons 24.0.0

- 上游：https://github.com/mahmoud/boltons ，tag `24.0.0`
- 许可证：BSD-3-Clause（`LICENSE`）
- 收录范围：`boltons/` 全部 `.py`（16907 行）
- 原始位置：https://codeload.github.com/mahmoud/boltons/tar.gz/refs/tags/24.0.0

## 入库改动

**源码零修改。** 未收录 `tests/` 与 `docs/`。

## 参考工具链基准

```bash
python3 -c "import sys; sys.path.insert(0,'.'); from boltons.cacheutils import LRU; print(LRU)"
```

Python 3.13.12 导入成功；`chunked_iter` 与 `LRU` 均正常工作。
