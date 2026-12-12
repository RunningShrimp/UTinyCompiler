# rust-golden 真实程序执行 · utiny VM vs rustc 工具链对比证据

日期：2026-12-12 02:36 · 执行车道：lead（goal round 5）
结论：**逐字节一致 4/4 行**（diff clean，无换算）。

## 双侧环境

- rustc 侧（金标准）：`rustc -O main.rs && ./rust_ref`（本机 rustc），工程 `/tmp/rust-golden/`，输出 `rust_golden_v7.txt`。
- utiny 侧：`utiny build --manifest project.json`（`{"language_profile":"rust2024/0.1","target":"utiny-vm64-v2","files":["main.rs"]}`）+ `utiny run --artifact`，BUILD_EXIT=0、RUN_EXIT=0。
- 同源程序：两侧同一 `main.rs`（函数、let 元组解构、for range 循环、数组字面量+while 索引遍历、整型后缀字面量、十六进制字面量、位运算、println! 多参）。

## 输出对比

```
fib10 55
arrsum 12
bits 57005
RUST_DONE
```

`diff rust_golden_v7.txt utiny_stdout_v7.txt` → 空（**4/4 逐字节一致**）。

## rust 前端缺口清单（N-4 系列，探针二分实测）

| 缺口 | 现象 | 错误 |
|---|---|---|
| N-4a | `vec!` 宏（含 Vec push/sort/len 全链） | `E-IR-TYPE: operand has the wrong type`（IR function main block #0，无源码锚点） |
| N-4b | 数组/切片 `.iter()` 方法 | `E-RUST-BIND: no method named 'iter' found for type [(&str, i32); 2]` |
| N-4c | `println!("{:?}", v)` 后再访问 v | `E-RUST-USE-AFTER-MOVE`（宏参数按 move 处理，借用语义未实现；println 置尾可绕开） |
| N-4d | HashMap `iter().cloned().collect()` | 同 N-4b |

支持面确认（全部通过）：fn、while、let mut、元组解构赋值、for 0..n、数组字面量+索引、i64/u64/u32/usize 后缀、0xDEAD_BEEF 十六进制、位运算移位、println! {} 多参格式化。

## 对比结论

rust2024/0.1 在无 Vec/迭代器形态下执行语义与 rustc 逐字节一致；Vec 生态是当前最大缺口（N-4a），迭代器方法与 println 借用语义次之（N-4b/N-4c）。
