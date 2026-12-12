# py-golden 真实程序执行 · utiny VM vs CPython 对比证据

日期：2026-12-12 02:37 · 执行车道：lead（goal round 5）
结论：**逐字节一致 6/6 行**（diff clean，无换算）。

## 双侧环境

- CPython 侧（金标准）：`python3 main.py`（本机 CPython 3.15），工程 `/tmp/py-golden/`，输出 `py_golden.txt`。
- utiny 侧：`utiny build --manifest project.json`（`{"language_profile":"py3/0.1","target":"utiny-vm64-v2","files":["main.py"]}`，BUILD_EXIT=0 零错误）+ `utiny run --artifact`（RUN_EXIT=0）。
- 同源程序：两侧同一 `main.py`（函数定义、多重赋值、for range、列表 append+sort、字典字面量/赋值/索引、字符串 upper/len、生成器表达式 sum、print 多参）。

## 输出对比

```
fib10 55
sorted [1, 2, 3, 5]
dictsum 6
upper HELLO len 5
squares 30
PY_DONE
```

`diff py_golden.txt utiny_stdout_only.txt` → 空（**6/6 逐字节一致**）。

## 口径修正

P0.3 lowering 矩阵（2026-12-07，mem_70b267eb87d54504a1e2a2a7bbcf2f27）记录「py3/0.1 卡 DynConst（每程序注入 421 函数/68 类型）」——本轮实测 py3/0.1 build 零错误直通，该阻塞已被 Phase 2 修复超越，矩阵结论按此口径更新（历史矩阵记录保留，不删改）。

## 对比结论

py3/0.1 在函数级语义面（控制流/容器/字符串/生成器）与 CPython 逐字节一致；无任何适配（探针一次通过，与 go/rust 需要绕缺口形成对比）。
