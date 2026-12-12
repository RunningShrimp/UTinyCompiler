# go-golden 真实程序执行 · utiny VM vs go 工具链对比证据

日期：2026-12-12 02:32 · 执行车道：lead（goal round 4）
结论：**逐字节一致 6/6 行**（diff clean，无换算）。

## 双侧环境

- go 侧（金标准）：`go run .`（本机 go 工具链，module probe/gogolden，go 1.18），工程 `/tmp/go-golden/`，输出 `go_golden_v2.txt`。
- utiny 侧：`utiny build --root /tmp/go-golden --out app.utartifact`（go.mod 根目录发现，profile go1/0.2）+ `utiny run --artifact app.utartifact`，BUILD_EXIT=0、RUN_EXIT=0、language_result=unit。
- 同源程序：两侧同一 `main.go`（结构体+值方法、切片字面量+range、map 字面量+赋值+索引、uint32 位运算 0xDEADBEEF、int64 乘加、fmt.Println 多参）。

## 输出对比

```
0 tri 6
1 quad 16
mapsum 6
bits 57005
total 82
GO_DONE
```

`diff go_golden_v2.txt utiny_stdout_only.txt` → 空（**6/6 逐字节一致**）。

## 首版探针的适配记录（缺口 N-3）

首版用 `fmt.Printf("%d %s %d\n", …)` → utiny 报 `E-GO1-BIND: undefined symbol fmt.Printf`（main.go:26:3）。**go1 前端 fmt 覆盖面不含 Printf**（Println 可用）。验证程序改用 Println 多参形态，两侧同源重跑。N-3 为候选修复清单项。

## 覆盖面说明

本对比覆盖 go1 前端核心语义面：struct 定义与值方法、slice 字面量与 range 遍历、map 字面量/赋值/索引、显式类型转换（int64/uint32）、位运算与移位、多返回值打印、字符串方法。VM 执行与官方 go 工具链逐字节一致。
