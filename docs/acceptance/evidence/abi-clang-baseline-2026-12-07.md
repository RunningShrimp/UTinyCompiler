# clang ABI 基线采集（aarch64-apple-darwin / x86_64-unknown-linux-gnu）

- 采集日期：2026-12-07
- 关联规格：**docs/specs/SPEC-ABI-001-utiny-abi-v1.md**（ADR-018 Phase 3，utiny.abi.v1）
- 仓库基线：HEAD 88633a5641741ffe3013207717072f408038dafe（分支 refactor/driver-process-launcher）
- 性质：只读采集。未修改源码 / Cargo 文件 / .deja，未执行 cargo，未 git add / commit。唯一写盘文件为本文件。

## 1. 目的

为 utiny.abi.v1 的差分校验器建立 clang 侧参考基线：

1. 记录真实 clang 在两个已支持目标上的调用约定落点（属性、coerce 类型、隐藏参数），作为 TEST-ABI-CC-02 / TEST-ABI-CC-05 / TEST-ABI-LAYOUT-01 的比对基准。
2. 暴露 SPEC-ABI-001 中与 clang 实测不一致、或必须写成“按目标分支”的条款，避免校验器把合法的 clang 输出判成不一致。
3. 所有结论绑定命令、退出码与原文输出；未覆盖的部分显式标 UNKNOWN（AGENTS.md R6）。

本文只提供 clang 侧事实。utiny 侧行为本轮未运行、未比对，一律为 UNKNOWN。

### 1.1 结论摘要（四条）

1. **i8/i16/_Bool 的属性实测成立**：有符号 i8/i16 → signext，无符号 i8/i16 与 _Bool → zeroext；define 与每个 call site 都带，且同时带 noundef。
2. **24 字节返回的 sret 实测成立**：两目标均为 ptr dead_on_unwind noalias writable sret(%struct.S24) align 8，callee 返回 void（不是返回指针）。
3. **24 字节参数的 IR 拼写跨目标不同**：x86_64 是 byval(%struct.S24) align 8，aarch64 是裸 ptr noundef（语义上仍是 caller 拷贝 + 传指针）。校验器必须按目标接受两种拼写。
4. **两条规格条款被实测证伪或需收窄**：ABI-CC-04 的“union 永远内存类”对 8 字节 union{int,double} 不成立（两目标均为 i64 寄存器类）；ABI-LAYOUT-05 的“align > 8 不得按值”与 clang 行为不符（clang 对 align 16、16 字节结构按值传递）。

## 2. 环境

| 项 | 值 |
|---|---|
| 采集时刻 | 2026-12-07 22:12–22:14（Asia/Shanghai，宿主本地时间） |
| 宿主架构 | arm64（Apple Silicon） |
| clang 版本 | Apple clang version 21.0.0 (clang-2100.4.1.1) |
| clang 默认 target | arm64-apple-darwin27.2.0 |
| InstalledDir | /Library/Developer/CommandLineTools/usr/bin |
| 目标 1 | aarch64-apple-darwin（输出 triple 归一化为 arm64-apple-macosx27.2.0） |
| 目标 2 | x86_64-unknown-linux-gnu（跨目标 IR 发射，无 Linux sysroot） |

**clang --version 原文**

```text
Apple clang version 21.0.0 (clang-2100.4.1.1)
Target: arm64-apple-darwin27.2.0
Thread model: posix
InstalledDir: /Library/Developer/CommandLineTools/usr/bin
```

**uname -m 原文**

```text
arm64
```

**uname -a 原文**

```text
Darwin rsdeMac-mini.local 27.2.0 Darwin Kernel Version 27.2.0: Wed Oct 14 23:47:07 PDT 2026; root:xnu-13432.41.4~25/RELEASE_ARM64_T8132 arm64
```

**两次采集的 target datalayout**

| 目标 | datalayout |
|---|---|
| aarch64-apple-darwin | e-m:o-p270:32:32-p271:32:32-p272:64:64-i64:64-i128:128-n32:64-S128-Fn32 |
| x86_64-unknown-linux-gnu | e-m:e-p270:32:32-p271:32:32-p272:64:64-i64:64-i128:128-f80:128-n8:16:32:64-S128 |

注意：输入 -target aarch64-apple-darwin 时，clang 输出的 triple 是 arm64-apple-macosx27.2.0（带宿主 SDK 的 macOS 版本号），OS 版本未被三元组固定；x86_64-unknown-linux-gnu 则原样保留。ABI-IDENT 若要做三元组比对，必须先归一化。

## 3. 采集方法

- 统一命令：clang -target <triple> -S -emit-llvm -O0 -x c - -o -(源码从 stdin 读入)，stdout 收 IR，stderr 单独记录，退出码逐例记录。
- 每个 fixture 的源码只用 C 内建类型与自带 typedef，不依赖系统头文件；另设一组 #include <stdint.h> 的探测（§4.8），用于确认头文件可用性与结果一致性。
- 每个 fixture 同时包含“被调函数定义”和“一个调用者”，以便同时采集 define 与 call site 的属性（ABI-CC-02 要求两者一致）。
- 原文输出不做删改；stderr 在 16 次执行中均为 0 字节。

### 4.1 例 a：int8_t / int16_t 有符号与无符号参数与返回值

**源码**（a_signedness.c，逐字节即 stdin 内容）

```c
typedef signed char int8_t;
typedef unsigned char uint8_t;
typedef short int16_t;
typedef unsigned short uint16_t;

int8_t  f_i8 (int8_t x)  { return x; }
int8_t  c_i8 (int8_t x)  { return f_i8(x); }
uint8_t f_u8 (uint8_t x) { return x; }
uint8_t c_u8 (uint8_t x) { return f_u8(x); }
int16_t f_i16 (int16_t x)  { return x; }
int16_t c_i16 (int16_t x)  { return f_i16(x); }
uint16_t f_u16 (uint16_t x) { return x; }
uint16_t c_u16 (uint16_t x) { return f_u16(x); }
```

**完整命令**（两个目标各执行一次，源码经 stdin 传入）

```bash
# 目标 1
clang -target aarch64-apple-darwin -S -emit-llvm -O0 -x c - -o - < a_signedness.c
# 目标 2
clang -target x86_64-unknown-linux-gnu -S -emit-llvm -O0 -x c - -o - < a_signedness.c
```

**输出 · aarch64-apple-darwin**（rc=0，stdout 84 行 / 2961 字节，stderr 0 字节）

```llvm
; ModuleID = '-'
source_filename = "-"
target datalayout = "e-m:o-p270:32:32-p271:32:32-p272:64:64-i64:64-i128:128-n32:64-S128-Fn32"
target triple = "arm64-apple-macosx27.2.0"

; Function Attrs: noinline nounwind optnone ssp uwtable(sync)
define signext i8 @f_i8(i8 noundef signext %0) #0 {
  %2 = alloca i8, align 1
  store i8 %0, ptr %2, align 1
  %3 = load i8, ptr %2, align 1
  ret i8 %3
}

; Function Attrs: noinline nounwind optnone ssp uwtable(sync)
define signext i8 @c_i8(i8 noundef signext %0) #0 {
  %2 = alloca i8, align 1
  store i8 %0, ptr %2, align 1
  %3 = load i8, ptr %2, align 1
  %4 = call signext i8 @f_i8(i8 noundef signext %3)
  ret i8 %4
}

; Function Attrs: noinline nounwind optnone ssp uwtable(sync)
define zeroext i8 @f_u8(i8 noundef zeroext %0) #0 {
  %2 = alloca i8, align 1
  store i8 %0, ptr %2, align 1
  %3 = load i8, ptr %2, align 1
  ret i8 %3
}

; Function Attrs: noinline nounwind optnone ssp uwtable(sync)
define zeroext i8 @c_u8(i8 noundef zeroext %0) #0 {
  %2 = alloca i8, align 1
  store i8 %0, ptr %2, align 1
  %3 = load i8, ptr %2, align 1
  %4 = call zeroext i8 @f_u8(i8 noundef zeroext %3)
  ret i8 %4
}

; Function Attrs: noinline nounwind optnone ssp uwtable(sync)
define signext i16 @f_i16(i16 noundef signext %0) #0 {
  %2 = alloca i16, align 2
  store i16 %0, ptr %2, align 2
  %3 = load i16, ptr %2, align 2
  ret i16 %3
}

; Function Attrs: noinline nounwind optnone ssp uwtable(sync)
define signext i16 @c_i16(i16 noundef signext %0) #0 {
  %2 = alloca i16, align 2
  store i16 %0, ptr %2, align 2
  %3 = load i16, ptr %2, align 2
  %4 = call signext i16 @f_i16(i16 noundef signext %3)
  ret i16 %4
}

; Function Attrs: noinline nounwind optnone ssp uwtable(sync)
define zeroext i16 @f_u16(i16 noundef zeroext %0) #0 {
  %2 = alloca i16, align 2
  store i16 %0, ptr %2, align 2
  %3 = load i16, ptr %2, align 2
  ret i16 %3
}

; Function Attrs: noinline nounwind optnone ssp uwtable(sync)
define zeroext i16 @c_u16(i16 noundef zeroext %0) #0 {
  %2 = alloca i16, align 2
  store i16 %0, ptr %2, align 2
  %3 = load i16, ptr %2, align 2
  %4 = call zeroext i16 @f_u16(i16 noundef zeroext %3)
  ret i16 %4
}

attributes #0 = { noinline nounwind optnone ssp uwtable(sync) "frame-pointer"="non-leaf" "no-trapping-math"="true" "probe-stack"="__chkstk_darwin" "stack-protector-buffer-size"="8" "target-cpu"="apple-m1" "target-features"="+aes,+altnzcv,+bti,+ccdp,+ccidx,+ccpp,+complxnum,+crc,+dit,+dotprod,+flagm,+fp-armv8,+fp16fml,+fptoint,+fullfp16,+jsconv,+lse,+neon,+pauth,+perfmon,+predres,+ras,+rcpc,+rdm,+sb,+sha2,+sha3,+specrestrict,+ssbs,+v8.1a,+v8.2a,+v8.3a,+v8.4a,+v8.5a,+v8a" }

!llvm.module.flags = !{!0, !1, !2, !3, !4}
!llvm.ident = !{!5}

!0 = !{i32 2, !"SDK Version", [2 x i32] [i32 27, i32 2]}
!1 = !{i32 1, !"wchar_size", i32 4}
!2 = !{i32 8, !"PIC Level", i32 2}
!3 = !{i32 7, !"uwtable", i32 1}
!4 = !{i32 7, !"frame-pointer", i32 1}
!5 = !{!"Apple clang version 21.0.0 (clang-2100.4.1.1)"}
```

**输出 · x86_64-unknown-linux-gnu**（rc=0，stdout 84 行 / 2737 字节，stderr 0 字节）

```llvm
; ModuleID = '-'
source_filename = "-"
target datalayout = "e-m:e-p270:32:32-p271:32:32-p272:64:64-i64:64-i128:128-f80:128-n8:16:32:64-S128"
target triple = "x86_64-unknown-linux-gnu"

; Function Attrs: noinline nounwind optnone uwtable
define dso_local signext i8 @f_i8(i8 noundef signext %0) #0 {
  %2 = alloca i8, align 1
  store i8 %0, ptr %2, align 1
  %3 = load i8, ptr %2, align 1
  ret i8 %3
}

; Function Attrs: noinline nounwind optnone uwtable
define dso_local signext i8 @c_i8(i8 noundef signext %0) #0 {
  %2 = alloca i8, align 1
  store i8 %0, ptr %2, align 1
  %3 = load i8, ptr %2, align 1
  %4 = call signext i8 @f_i8(i8 noundef signext %3)
  ret i8 %4
}

; Function Attrs: noinline nounwind optnone uwtable
define dso_local zeroext i8 @f_u8(i8 noundef zeroext %0) #0 {
  %2 = alloca i8, align 1
  store i8 %0, ptr %2, align 1
  %3 = load i8, ptr %2, align 1
  ret i8 %3
}

; Function Attrs: noinline nounwind optnone uwtable
define dso_local zeroext i8 @c_u8(i8 noundef zeroext %0) #0 {
  %2 = alloca i8, align 1
  store i8 %0, ptr %2, align 1
  %3 = load i8, ptr %2, align 1
  %4 = call zeroext i8 @f_u8(i8 noundef zeroext %3)
  ret i8 %4
}

; Function Attrs: noinline nounwind optnone uwtable
define dso_local signext i16 @f_i16(i16 noundef signext %0) #0 {
  %2 = alloca i16, align 2
  store i16 %0, ptr %2, align 2
  %3 = load i16, ptr %2, align 2
  ret i16 %3
}

; Function Attrs: noinline nounwind optnone uwtable
define dso_local signext i16 @c_i16(i16 noundef signext %0) #0 {
  %2 = alloca i16, align 2
  store i16 %0, ptr %2, align 2
  %3 = load i16, ptr %2, align 2
  %4 = call signext i16 @f_i16(i16 noundef signext %3)
  ret i16 %4
}

; Function Attrs: noinline nounwind optnone uwtable
define dso_local zeroext i16 @f_u16(i16 noundef zeroext %0) #0 {
  %2 = alloca i16, align 2
  store i16 %0, ptr %2, align 2
  %3 = load i16, ptr %2, align 2
  ret i16 %3
}

; Function Attrs: noinline nounwind optnone uwtable
define dso_local zeroext i16 @c_u16(i16 noundef zeroext %0) #0 {
  %2 = alloca i16, align 2
  store i16 %0, ptr %2, align 2
  %3 = load i16, ptr %2, align 2
  %4 = call zeroext i16 @f_u16(i16 noundef zeroext %3)
  ret i16 %4
}

attributes #0 = { noinline nounwind optnone uwtable "frame-pointer"="all" "min-legal-vector-width"="0" "no-trapping-math"="true" "stack-protector-buffer-size"="8" "target-cpu"="x86-64" "target-features"="+cmov,+cx8,+fxsr,+mmx,+sse,+sse2,+x87" "tune-cpu"="generic" }

!llvm.module.flags = !{!0, !1, !2, !3, !4}
!llvm.ident = !{!5}

!0 = !{i32 1, !"wchar_size", i32 4}
!1 = !{i32 8, !"PIC Level", i32 2}
!2 = !{i32 7, !"PIE Level", i32 2}
!3 = !{i32 7, !"uwtable", i32 2}
!4 = !{i32 7, !"frame-pointer", i32 2}
!5 = !{!"Apple clang version 21.0.0 (clang-2100.4.1.1)"}
```

**本例如实记录**：有符号 i8/i16 的返回值前缀与参数、call 实参全部带 signext；无符号全部带 zeroext；两者都同时带 noundef。define 与 call site 的属性集合一致，符合 ABI-CC-02 对“逐属性一致”的要求。

### 4.2 例 b：_Bool 参数与返回值

**源码**（b_bool.c，逐字节即 stdin 内容）

```c
_Bool f_b(_Bool x) { return x; }
_Bool c_b(_Bool x) { return f_b(x); }
```

**完整命令**（两个目标各执行一次，源码经 stdin 传入）

```bash
# 目标 1
clang -target aarch64-apple-darwin -S -emit-llvm -O0 -x c - -o - < b_bool.c
# 目标 2
clang -target x86_64-unknown-linux-gnu -S -emit-llvm -O0 -x c - -o - < b_bool.c
```

**输出 · aarch64-apple-darwin**（rc=0，stdout 37 行 / 1558 字节，stderr 0 字节）

```llvm
; ModuleID = '-'
source_filename = "-"
target datalayout = "e-m:o-p270:32:32-p271:32:32-p272:64:64-i64:64-i128:128-n32:64-S128-Fn32"
target triple = "arm64-apple-macosx27.2.0"

; Function Attrs: noinline nounwind optnone ssp uwtable(sync)
define zeroext i1 @f_b(i1 noundef zeroext %0) #0 {
  %2 = alloca i8, align 1
  %3 = zext i1 %0 to i8
  store i8 %3, ptr %2, align 1
  %4 = load i8, ptr %2, align 1
  %5 = trunc i8 %4 to i1
  ret i1 %5
}

; Function Attrs: noinline nounwind optnone ssp uwtable(sync)
define zeroext i1 @c_b(i1 noundef zeroext %0) #0 {
  %2 = alloca i8, align 1
  %3 = zext i1 %0 to i8
  store i8 %3, ptr %2, align 1
  %4 = load i8, ptr %2, align 1
  %5 = trunc i8 %4 to i1
  %6 = call zeroext i1 @f_b(i1 noundef zeroext %5)
  ret i1 %6
}

attributes #0 = { noinline nounwind optnone ssp uwtable(sync) "frame-pointer"="non-leaf" "no-trapping-math"="true" "probe-stack"="__chkstk_darwin" "stack-protector-buffer-size"="8" "target-cpu"="apple-m1" "target-features"="+aes,+altnzcv,+bti,+ccdp,+ccidx,+ccpp,+complxnum,+crc,+dit,+dotprod,+flagm,+fp-armv8,+fp16fml,+fptoint,+fullfp16,+jsconv,+lse,+neon,+pauth,+perfmon,+predres,+ras,+rcpc,+rdm,+sb,+sha2,+sha3,+specrestrict,+ssbs,+v8.1a,+v8.2a,+v8.3a,+v8.4a,+v8.5a,+v8a" }

!llvm.module.flags = !{!0, !1, !2, !3, !4}
!llvm.ident = !{!5}

!0 = !{i32 2, !"SDK Version", [2 x i32] [i32 27, i32 2]}
!1 = !{i32 1, !"wchar_size", i32 4}
!2 = !{i32 8, !"PIC Level", i32 2}
!3 = !{i32 7, !"uwtable", i32 1}
!4 = !{i32 7, !"frame-pointer", i32 1}
!5 = !{!"Apple clang version 21.0.0 (clang-2100.4.1.1)"}
```

**输出 · x86_64-unknown-linux-gnu**（rc=0，stdout 37 行 / 1334 字节，stderr 0 字节）

```llvm
; ModuleID = '-'
source_filename = "-"
target datalayout = "e-m:e-p270:32:32-p271:32:32-p272:64:64-i64:64-i128:128-f80:128-n8:16:32:64-S128"
target triple = "x86_64-unknown-linux-gnu"

; Function Attrs: noinline nounwind optnone uwtable
define dso_local zeroext i1 @f_b(i1 noundef zeroext %0) #0 {
  %2 = alloca i8, align 1
  %3 = zext i1 %0 to i8
  store i8 %3, ptr %2, align 1
  %4 = load i8, ptr %2, align 1
  %5 = trunc i8 %4 to i1
  ret i1 %5
}

; Function Attrs: noinline nounwind optnone uwtable
define dso_local zeroext i1 @c_b(i1 noundef zeroext %0) #0 {
  %2 = alloca i8, align 1
  %3 = zext i1 %0 to i8
  store i8 %3, ptr %2, align 1
  %4 = load i8, ptr %2, align 1
  %5 = trunc i8 %4 to i1
  %6 = call zeroext i1 @f_b(i1 noundef zeroext %5)
  ret i1 %6
}

attributes #0 = { noinline nounwind optnone uwtable "frame-pointer"="all" "min-legal-vector-width"="0" "no-trapping-math"="true" "stack-protector-buffer-size"="8" "target-cpu"="x86-64" "target-features"="+cmov,+cx8,+fxsr,+mmx,+sse,+sse2,+x87" "tune-cpu"="generic" }

!llvm.module.flags = !{!0, !1, !2, !3, !4}
!llvm.ident = !{!5}

!0 = !{i32 1, !"wchar_size", i32 4}
!1 = !{i32 8, !"PIC Level", i32 2}
!2 = !{i32 7, !"PIE Level", i32 2}
!3 = !{i32 7, !"uwtable", i32 2}
!4 = !{i32 7, !"frame-pointer", i32 2}
!5 = !{!"Apple clang version 21.0.0 (clang-2100.4.1.1)"}
```

**本例如实记录**：i1 的返回值与参数均为 zeroext；函数体内以 zext i1→i8 存栈、trunc i8→i1 返回。两目标无差异。

### 4.3 例 c：struct {int a; int b;}（8 字节）参数与返回

**源码**（c_struct8.c，逐字节即 stdin 内容）

```c
struct S8 { int a; int b; };

struct S8 f_s8(struct S8 s) { return s; }
struct S8 c_s8(struct S8 s) { return f_s8(s); }
```

**完整命令**（两个目标各执行一次，源码经 stdin 传入）

```bash
# 目标 1
clang -target aarch64-apple-darwin -S -emit-llvm -O0 -x c - -o - < c_struct8.c
# 目标 2
clang -target x86_64-unknown-linux-gnu -S -emit-llvm -O0 -x c - -o - < c_struct8.c
```

**输出 · aarch64-apple-darwin**（rc=0，stdout 44 行 / 1965 字节，stderr 0 字节）

```llvm
; ModuleID = '-'
source_filename = "-"
target datalayout = "e-m:o-p270:32:32-p271:32:32-p272:64:64-i64:64-i128:128-n32:64-S128-Fn32"
target triple = "arm64-apple-macosx27.2.0"

%struct.S8 = type { i32, i32 }

; Function Attrs: noinline nounwind optnone ssp uwtable(sync)
define i64 @f_s8(i64 %0) #0 {
  %2 = alloca %struct.S8, align 4
  %3 = alloca %struct.S8, align 4
  store i64 %0, ptr %3, align 4
  call void @llvm.memcpy.p0.p0.i64(ptr align 4 %2, ptr align 4 %3, i64 8, i1 false)
  %4 = load i64, ptr %2, align 4
  ret i64 %4
}

; Function Attrs: nocallback nofree nounwind willreturn memory(argmem: readwrite)
declare void @llvm.memcpy.p0.p0.i64(ptr noalias writeonly captures(none), ptr noalias readonly captures(none), i64, i1 immarg) #1

; Function Attrs: noinline nounwind optnone ssp uwtable(sync)
define i64 @c_s8(i64 %0) #0 {
  %2 = alloca %struct.S8, align 4
  %3 = alloca %struct.S8, align 4
  store i64 %0, ptr %3, align 4
  %4 = load i64, ptr %3, align 4
  %5 = call i64 @f_s8(i64 %4)
  store i64 %5, ptr %2, align 4
  %6 = load i64, ptr %2, align 4
  ret i64 %6
}

attributes #0 = { noinline nounwind optnone ssp uwtable(sync) "frame-pointer"="non-leaf" "no-trapping-math"="true" "probe-stack"="__chkstk_darwin" "stack-protector-buffer-size"="8" "target-cpu"="apple-m1" "target-features"="+aes,+altnzcv,+bti,+ccdp,+ccidx,+ccpp,+complxnum,+crc,+dit,+dotprod,+flagm,+fp-armv8,+fp16fml,+fptoint,+fullfp16,+jsconv,+lse,+neon,+pauth,+perfmon,+predres,+ras,+rcpc,+rdm,+sb,+sha2,+sha3,+specrestrict,+ssbs,+v8.1a,+v8.2a,+v8.3a,+v8.4a,+v8.5a,+v8a" }
attributes #1 = { nocallback nofree nounwind willreturn memory(argmem: readwrite) }

!llvm.module.flags = !{!0, !1, !2, !3, !4}
!llvm.ident = !{!5}

!0 = !{i32 2, !"SDK Version", [2 x i32] [i32 27, i32 2]}
!1 = !{i32 1, !"wchar_size", i32 4}
!2 = !{i32 8, !"PIC Level", i32 2}
!3 = !{i32 7, !"uwtable", i32 1}
!4 = !{i32 7, !"frame-pointer", i32 1}
!5 = !{!"Apple clang version 21.0.0 (clang-2100.4.1.1)"}
```

**输出 · x86_64-unknown-linux-gnu**（rc=0，stdout 44 行 / 1741 字节，stderr 0 字节）

```llvm
; ModuleID = '-'
source_filename = "-"
target datalayout = "e-m:e-p270:32:32-p271:32:32-p272:64:64-i64:64-i128:128-f80:128-n8:16:32:64-S128"
target triple = "x86_64-unknown-linux-gnu"

%struct.S8 = type { i32, i32 }

; Function Attrs: noinline nounwind optnone uwtable
define dso_local i64 @f_s8(i64 %0) #0 {
  %2 = alloca %struct.S8, align 4
  %3 = alloca %struct.S8, align 4
  store i64 %0, ptr %3, align 4
  call void @llvm.memcpy.p0.p0.i64(ptr align 4 %2, ptr align 4 %3, i64 8, i1 false)
  %4 = load i64, ptr %2, align 4
  ret i64 %4
}

; Function Attrs: nocallback nofree nounwind willreturn memory(argmem: readwrite)
declare void @llvm.memcpy.p0.p0.i64(ptr noalias writeonly captures(none), ptr noalias readonly captures(none), i64, i1 immarg) #1

; Function Attrs: noinline nounwind optnone uwtable
define dso_local i64 @c_s8(i64 %0) #0 {
  %2 = alloca %struct.S8, align 4
  %3 = alloca %struct.S8, align 4
  store i64 %0, ptr %3, align 4
  %4 = load i64, ptr %3, align 4
  %5 = call i64 @f_s8(i64 %4)
  store i64 %5, ptr %2, align 4
  %6 = load i64, ptr %2, align 4
  ret i64 %6
}

attributes #0 = { noinline nounwind optnone uwtable "frame-pointer"="all" "min-legal-vector-width"="0" "no-trapping-math"="true" "stack-protector-buffer-size"="8" "target-cpu"="x86-64" "target-features"="+cmov,+cx8,+fxsr,+mmx,+sse,+sse2,+x87" "tune-cpu"="generic" }
attributes #1 = { nocallback nofree nounwind willreturn memory(argmem: readwrite) }

!llvm.module.flags = !{!0, !1, !2, !3, !4}
!llvm.ident = !{!5}

!0 = !{i32 1, !"wchar_size", i32 4}
!1 = !{i32 8, !"PIC Level", i32 2}
!2 = !{i32 7, !"PIE Level", i32 2}
!3 = !{i32 7, !"uwtable", i32 2}
!4 = !{i32 7, !"frame-pointer", i32 2}
!5 = !{!"Apple clang version 21.0.0 (clang-2100.4.1.1)"}
```

**本例如实记录**：两目标都把 8 字节聚合 coerce 成单个 i64（一个 eightbyte / 一个 GP 寄存器），签名里没有 byval/sret/align。注意 coerce 后的 i64 参数不带 noundef（标量参数才带）。

### 4.4 例 d：struct {long a; long b; long c;}（24 字节）参数与返回

**源码**（d_struct24.c，逐字节即 stdin 内容）

```c
struct S24 { long a; long b; long c; };

struct S24 f_s24(struct S24 s) { return s; }
struct S24 c_s24(struct S24 s) { return f_s24(s); }
```

**完整命令**（两个目标各执行一次，源码经 stdin 传入）

```bash
# 目标 1
clang -target aarch64-apple-darwin -S -emit-llvm -O0 -x c - -o - < d_struct24.c
# 目标 2
clang -target x86_64-unknown-linux-gnu -S -emit-llvm -O0 -x c - -o - < d_struct24.c
```

**输出 · aarch64-apple-darwin**（rc=0，stdout 40 行 / 2090 字节，stderr 0 字节）

```llvm
; ModuleID = '-'
source_filename = "-"
target datalayout = "e-m:o-p270:32:32-p271:32:32-p272:64:64-i64:64-i128:128-n32:64-S128-Fn32"
target triple = "arm64-apple-macosx27.2.0"

%struct.S24 = type { i64, i64, i64 }

; Function Attrs: noinline nounwind optnone ssp uwtable(sync)
define void @f_s24(ptr dead_on_unwind noalias writable sret(%struct.S24) align 8 %0, ptr noundef %1) #0 {
  %3 = alloca ptr, align 8
  store ptr %1, ptr %3, align 8
  call void @llvm.memcpy.p0.p0.i64(ptr align 8 %0, ptr align 8 %1, i64 24, i1 false)
  ret void
}

; Function Attrs: nocallback nofree nounwind willreturn memory(argmem: readwrite)
declare void @llvm.memcpy.p0.p0.i64(ptr noalias writeonly captures(none), ptr noalias readonly captures(none), i64, i1 immarg) #1

; Function Attrs: noinline nounwind optnone ssp uwtable(sync)
define void @c_s24(ptr dead_on_unwind noalias writable sret(%struct.S24) align 8 %0, ptr noundef %1) #0 {
  %3 = alloca ptr, align 8
  %4 = alloca %struct.S24, align 8
  store ptr %1, ptr %3, align 8
  call void @llvm.memcpy.p0.p0.i64(ptr align 8 %4, ptr align 8 %1, i64 24, i1 false)
  call void @f_s24(ptr dead_on_unwind writable sret(%struct.S24) align 8 %0, ptr noundef %4)
  ret void
}

attributes #0 = { noinline nounwind optnone ssp uwtable(sync) "frame-pointer"="non-leaf" "no-trapping-math"="true" "probe-stack"="__chkstk_darwin" "stack-protector-buffer-size"="8" "target-cpu"="apple-m1" "target-features"="+aes,+altnzcv,+bti,+ccdp,+ccidx,+ccpp,+complxnum,+crc,+dit,+dotprod,+flagm,+fp-armv8,+fp16fml,+fptoint,+fullfp16,+jsconv,+lse,+neon,+pauth,+perfmon,+predres,+ras,+rcpc,+rdm,+sb,+sha2,+sha3,+specrestrict,+ssbs,+v8.1a,+v8.2a,+v8.3a,+v8.4a,+v8.5a,+v8a" }
attributes #1 = { nocallback nofree nounwind willreturn memory(argmem: readwrite) }

!llvm.module.flags = !{!0, !1, !2, !3, !4}
!llvm.ident = !{!5}

!0 = !{i32 2, !"SDK Version", [2 x i32] [i32 27, i32 2]}
!1 = !{i32 1, !"wchar_size", i32 4}
!2 = !{i32 8, !"PIC Level", i32 2}
!3 = !{i32 7, !"uwtable", i32 1}
!4 = !{i32 7, !"frame-pointer", i32 1}
!5 = !{!"Apple clang version 21.0.0 (clang-2100.4.1.1)"}
```

**输出 · x86_64-unknown-linux-gnu**（rc=0，stdout 34 行 / 1709 字节，stderr 0 字节）

```llvm
; ModuleID = '-'
source_filename = "-"
target datalayout = "e-m:e-p270:32:32-p271:32:32-p272:64:64-i64:64-i128:128-f80:128-n8:16:32:64-S128"
target triple = "x86_64-unknown-linux-gnu"

%struct.S24 = type { i64, i64, i64 }

; Function Attrs: noinline nounwind optnone uwtable
define dso_local void @f_s24(ptr dead_on_unwind noalias writable sret(%struct.S24) align 8 %0, ptr noundef byval(%struct.S24) align 8 %1) #0 {
  call void @llvm.memcpy.p0.p0.i64(ptr align 8 %0, ptr align 8 %1, i64 24, i1 false)
  ret void
}

; Function Attrs: nocallback nofree nounwind willreturn memory(argmem: readwrite)
declare void @llvm.memcpy.p0.p0.i64(ptr noalias writeonly captures(none), ptr noalias readonly captures(none), i64, i1 immarg) #1

; Function Attrs: noinline nounwind optnone uwtable
define dso_local void @c_s24(ptr dead_on_unwind noalias writable sret(%struct.S24) align 8 %0, ptr noundef byval(%struct.S24) align 8 %1) #0 {
  call void @f_s24(ptr dead_on_unwind writable sret(%struct.S24) align 8 %0, ptr noundef byval(%struct.S24) align 8 %1)
  ret void
}

attributes #0 = { noinline nounwind optnone uwtable "frame-pointer"="all" "min-legal-vector-width"="0" "no-trapping-math"="true" "stack-protector-buffer-size"="8" "target-cpu"="x86-64" "target-features"="+cmov,+cx8,+fxsr,+mmx,+sse,+sse2,+x87" "tune-cpu"="generic" }
attributes #1 = { nocallback nofree nounwind willreturn memory(argmem: readwrite) }

!llvm.module.flags = !{!0, !1, !2, !3, !4}
!llvm.ident = !{!5}

!0 = !{i32 1, !"wchar_size", i32 4}
!1 = !{i32 8, !"PIC Level", i32 2}
!2 = !{i32 7, !"PIE Level", i32 2}
!3 = !{i32 7, !"uwtable", i32 2}
!4 = !{i32 7, !"frame-pointer", i32 2}
!5 = !{!"Apple clang version 21.0.0 (clang-2100.4.1.1)"}
```

**本例如实记录**：24 字节 > 16，两目标返回都用 sret(%struct.S24) align 8 隐藏参数，callee 返回 void。参数侧出现平台差异：x86_64 用 byval(%struct.S24) align 8，aarch64 用裸 ptr noundef（无 byval），但 caller 侧仍会 alloca + memcpy 一份再传指针。

### 4.5 例 e：__attribute__((aligned(16))) struct {long v;} 参数与返回

**源码**（e_aligned16.c，逐字节即 stdin 内容）

```c
struct __attribute__((aligned(16))) S16 { long v; };

struct S16 f_s16(struct S16 s) { return s; }
struct S16 c_s16(struct S16 s) { return f_s16(s); }
```

**完整命令**（两个目标各执行一次，源码经 stdin 传入）

```bash
# 目标 1
clang -target aarch64-apple-darwin -S -emit-llvm -O0 -x c - -o - < e_aligned16.c
# 目标 2
clang -target x86_64-unknown-linux-gnu -S -emit-llvm -O0 -x c - -o - < e_aligned16.c
```

**输出 · aarch64-apple-darwin**（rc=0，stdout 44 行 / 2005 字节，stderr 0 字节）

```llvm
; ModuleID = '-'
source_filename = "-"
target datalayout = "e-m:o-p270:32:32-p271:32:32-p272:64:64-i64:64-i128:128-n32:64-S128-Fn32"
target triple = "arm64-apple-macosx27.2.0"

%struct.S16 = type { i64, [8 x i8] }

; Function Attrs: noinline nounwind optnone ssp uwtable(sync)
define i128 @f_s16(i128 %0) #0 {
  %2 = alloca %struct.S16, align 16
  %3 = alloca %struct.S16, align 16
  store i128 %0, ptr %3, align 16
  call void @llvm.memcpy.p0.p0.i64(ptr align 16 %2, ptr align 16 %3, i64 16, i1 false)
  %4 = load i128, ptr %2, align 16
  ret i128 %4
}

; Function Attrs: nocallback nofree nounwind willreturn memory(argmem: readwrite)
declare void @llvm.memcpy.p0.p0.i64(ptr noalias writeonly captures(none), ptr noalias readonly captures(none), i64, i1 immarg) #1

; Function Attrs: noinline nounwind optnone ssp uwtable(sync)
define i128 @c_s16(i128 %0) #0 {
  %2 = alloca %struct.S16, align 16
  %3 = alloca %struct.S16, align 16
  store i128 %0, ptr %3, align 16
  %4 = load i128, ptr %3, align 16
  %5 = call i128 @f_s16(i128 %4)
  store i128 %5, ptr %2, align 16
  %6 = load i128, ptr %2, align 16
  ret i128 %6
}

attributes #0 = { noinline nounwind optnone ssp uwtable(sync) "frame-pointer"="non-leaf" "no-trapping-math"="true" "probe-stack"="__chkstk_darwin" "stack-protector-buffer-size"="8" "target-cpu"="apple-m1" "target-features"="+aes,+altnzcv,+bti,+ccdp,+ccidx,+ccpp,+complxnum,+crc,+dit,+dotprod,+flagm,+fp-armv8,+fp16fml,+fptoint,+fullfp16,+jsconv,+lse,+neon,+pauth,+perfmon,+predres,+ras,+rcpc,+rdm,+sb,+sha2,+sha3,+specrestrict,+ssbs,+v8.1a,+v8.2a,+v8.3a,+v8.4a,+v8.5a,+v8a" }
attributes #1 = { nocallback nofree nounwind willreturn memory(argmem: readwrite) }

!llvm.module.flags = !{!0, !1, !2, !3, !4}
!llvm.ident = !{!5}

!0 = !{i32 2, !"SDK Version", [2 x i32] [i32 27, i32 2]}
!1 = !{i32 1, !"wchar_size", i32 4}
!2 = !{i32 8, !"PIC Level", i32 2}
!3 = !{i32 7, !"uwtable", i32 1}
!4 = !{i32 7, !"frame-pointer", i32 1}
!5 = !{!"Apple clang version 21.0.0 (clang-2100.4.1.1)"}
```

**输出 · x86_64-unknown-linux-gnu**（rc=0，stdout 50 行 / 2177 字节，stderr 0 字节）

```llvm
; ModuleID = '-'
source_filename = "-"
target datalayout = "e-m:e-p270:32:32-p271:32:32-p272:64:64-i64:64-i128:128-f80:128-n8:16:32:64-S128"
target triple = "x86_64-unknown-linux-gnu"

%struct.S16 = type { i64, [8 x i8] }

; Function Attrs: noinline nounwind optnone uwtable
define dso_local i64 @f_s16(i64 %0) #0 {
  %2 = alloca %struct.S16, align 16
  %3 = alloca %struct.S16, align 16
  %4 = getelementptr inbounds nuw %struct.S16, ptr %3, i32 0, i32 0
  store i64 %0, ptr %4, align 16
  call void @llvm.memcpy.p0.p0.i64(ptr align 16 %2, ptr align 16 %3, i64 16, i1 false)
  %5 = getelementptr inbounds nuw %struct.S16, ptr %2, i32 0, i32 0
  %6 = load i64, ptr %5, align 16
  ret i64 %6
}

; Function Attrs: nocallback nofree nounwind willreturn memory(argmem: readwrite)
declare void @llvm.memcpy.p0.p0.i64(ptr noalias writeonly captures(none), ptr noalias readonly captures(none), i64, i1 immarg) #1

; Function Attrs: noinline nounwind optnone uwtable
define dso_local i64 @c_s16(i64 %0) #0 {
  %2 = alloca %struct.S16, align 16
  %3 = alloca %struct.S16, align 16
  %4 = getelementptr inbounds nuw %struct.S16, ptr %3, i32 0, i32 0
  store i64 %0, ptr %4, align 16
  %5 = getelementptr inbounds nuw %struct.S16, ptr %3, i32 0, i32 0
  %6 = load i64, ptr %5, align 16
  %7 = call i64 @f_s16(i64 %6)
  %8 = getelementptr inbounds nuw %struct.S16, ptr %2, i32 0, i32 0
  store i64 %7, ptr %8, align 16
  %9 = getelementptr inbounds nuw %struct.S16, ptr %2, i32 0, i32 0
  %10 = load i64, ptr %9, align 16
  ret i64 %10
}

attributes #0 = { noinline nounwind optnone uwtable "frame-pointer"="all" "min-legal-vector-width"="0" "no-trapping-math"="true" "stack-protector-buffer-size"="8" "target-cpu"="x86-64" "target-features"="+cmov,+cx8,+fxsr,+mmx,+sse,+sse2,+x87" "tune-cpu"="generic" }
attributes #1 = { nocallback nofree nounwind willreturn memory(argmem: readwrite) }

!llvm.module.flags = !{!0, !1, !2, !3, !4}
!llvm.ident = !{!5}

!0 = !{i32 1, !"wchar_size", i32 4}
!1 = !{i32 8, !"PIC Level", i32 2}
!2 = !{i32 7, !"PIE Level", i32 2}
!3 = !{i32 7, !"uwtable", i32 2}
!4 = !{i32 7, !"frame-pointer", i32 2}
!5 = !{!"Apple clang version 21.0.0 (clang-2100.4.1.1)"}
```

**本例如实记录**：16 字节、align 16，未进内存类：aarch64 coerce 成 i128（2 个 GP），x86_64 只传/返 8 字节有效载荷（第二个 eightbyte 是填充，NO_CLASS，被丢掉），coerce 成 i64。签名里没有 byval，也没有 align 属性；align 16 只出现在 caller 的 alloca/memcpy 上。

### 4.6 例 f：union {int i; double d;}（8 字节）参数与返回

**源码**（f_union.c，逐字节即 stdin 内容）

```c
union U { int i; double d; };

union U f_u(union U u) { return u; }
union U c_u(union U u) { return f_u(u); }
```

**完整命令**（两个目标各执行一次，源码经 stdin 传入）

```bash
# 目标 1
clang -target aarch64-apple-darwin -S -emit-llvm -O0 -x c - -o - < f_union.c
# 目标 2
clang -target x86_64-unknown-linux-gnu -S -emit-llvm -O0 -x c - -o - < f_union.c
```

**输出 · aarch64-apple-darwin**（rc=0，stdout 50 行 / 2342 字节，stderr 0 字节）

```llvm
; ModuleID = '-'
source_filename = "-"
target datalayout = "e-m:o-p270:32:32-p271:32:32-p272:64:64-i64:64-i128:128-n32:64-S128-Fn32"
target triple = "arm64-apple-macosx27.2.0"

%union.U = type { double }

; Function Attrs: noinline nounwind optnone ssp uwtable(sync)
define i64 @f_u(i64 %0) #0 {
  %2 = alloca %union.U, align 8
  %3 = alloca %union.U, align 8
  %4 = getelementptr inbounds nuw %union.U, ptr %3, i32 0, i32 0
  store i64 %0, ptr %4, align 8
  call void @llvm.memcpy.p0.p0.i64(ptr align 8 %2, ptr align 8 %3, i64 8, i1 false)
  %5 = getelementptr inbounds nuw %union.U, ptr %2, i32 0, i32 0
  %6 = load i64, ptr %5, align 8
  ret i64 %6
}

; Function Attrs: nocallback nofree nounwind willreturn memory(argmem: readwrite)
declare void @llvm.memcpy.p0.p0.i64(ptr noalias writeonly captures(none), ptr noalias readonly captures(none), i64, i1 immarg) #1

; Function Attrs: noinline nounwind optnone ssp uwtable(sync)
define i64 @c_u(i64 %0) #0 {
  %2 = alloca %union.U, align 8
  %3 = alloca %union.U, align 8
  %4 = getelementptr inbounds nuw %union.U, ptr %3, i32 0, i32 0
  store i64 %0, ptr %4, align 8
  %5 = getelementptr inbounds nuw %union.U, ptr %3, i32 0, i32 0
  %6 = load i64, ptr %5, align 8
  %7 = call i64 @f_u(i64 %6)
  %8 = getelementptr inbounds nuw %union.U, ptr %2, i32 0, i32 0
  store i64 %7, ptr %8, align 8
  %9 = getelementptr inbounds nuw %union.U, ptr %2, i32 0, i32 0
  %10 = load i64, ptr %9, align 8
  ret i64 %10
}

attributes #0 = { noinline nounwind optnone ssp uwtable(sync) "frame-pointer"="non-leaf" "no-trapping-math"="true" "probe-stack"="__chkstk_darwin" "stack-protector-buffer-size"="8" "target-cpu"="apple-m1" "target-features"="+aes,+altnzcv,+bti,+ccdp,+ccidx,+ccpp,+complxnum,+crc,+dit,+dotprod,+flagm,+fp-armv8,+fp16fml,+fptoint,+fullfp16,+jsconv,+lse,+neon,+pauth,+perfmon,+predres,+ras,+rcpc,+rdm,+sb,+sha2,+sha3,+specrestrict,+ssbs,+v8.1a,+v8.2a,+v8.3a,+v8.4a,+v8.5a,+v8a" }
attributes #1 = { nocallback nofree nounwind willreturn memory(argmem: readwrite) }

!llvm.module.flags = !{!0, !1, !2, !3, !4}
!llvm.ident = !{!5}

!0 = !{i32 2, !"SDK Version", [2 x i32] [i32 27, i32 2]}
!1 = !{i32 1, !"wchar_size", i32 4}
!2 = !{i32 8, !"PIC Level", i32 2}
!3 = !{i32 7, !"uwtable", i32 1}
!4 = !{i32 7, !"frame-pointer", i32 1}
!5 = !{!"Apple clang version 21.0.0 (clang-2100.4.1.1)"}
```

**输出 · x86_64-unknown-linux-gnu**（rc=0，stdout 50 行 / 2118 字节，stderr 0 字节）

```llvm
; ModuleID = '-'
source_filename = "-"
target datalayout = "e-m:e-p270:32:32-p271:32:32-p272:64:64-i64:64-i128:128-f80:128-n8:16:32:64-S128"
target triple = "x86_64-unknown-linux-gnu"

%union.U = type { double }

; Function Attrs: noinline nounwind optnone uwtable
define dso_local i64 @f_u(i64 %0) #0 {
  %2 = alloca %union.U, align 8
  %3 = alloca %union.U, align 8
  %4 = getelementptr inbounds nuw %union.U, ptr %3, i32 0, i32 0
  store i64 %0, ptr %4, align 8
  call void @llvm.memcpy.p0.p0.i64(ptr align 8 %2, ptr align 8 %3, i64 8, i1 false)
  %5 = getelementptr inbounds nuw %union.U, ptr %2, i32 0, i32 0
  %6 = load i64, ptr %5, align 8
  ret i64 %6
}

; Function Attrs: nocallback nofree nounwind willreturn memory(argmem: readwrite)
declare void @llvm.memcpy.p0.p0.i64(ptr noalias writeonly captures(none), ptr noalias readonly captures(none), i64, i1 immarg) #1

; Function Attrs: noinline nounwind optnone uwtable
define dso_local i64 @c_u(i64 %0) #0 {
  %2 = alloca %union.U, align 8
  %3 = alloca %union.U, align 8
  %4 = getelementptr inbounds nuw %union.U, ptr %3, i32 0, i32 0
  store i64 %0, ptr %4, align 8
  %5 = getelementptr inbounds nuw %union.U, ptr %3, i32 0, i32 0
  %6 = load i64, ptr %5, align 8
  %7 = call i64 @f_u(i64 %6)
  %8 = getelementptr inbounds nuw %union.U, ptr %2, i32 0, i32 0
  store i64 %7, ptr %8, align 8
  %9 = getelementptr inbounds nuw %union.U, ptr %2, i32 0, i32 0
  %10 = load i64, ptr %9, align 8
  ret i64 %10
}

attributes #0 = { noinline nounwind optnone uwtable "frame-pointer"="all" "min-legal-vector-width"="0" "no-trapping-math"="true" "stack-protector-buffer-size"="8" "target-cpu"="x86-64" "target-features"="+cmov,+cx8,+fxsr,+mmx,+sse,+sse2,+x87" "tune-cpu"="generic" }
attributes #1 = { nocallback nofree nounwind willreturn memory(argmem: readwrite) }

!llvm.module.flags = !{!0, !1, !2, !3, !4}
!llvm.ident = !{!5}

!0 = !{i32 1, !"wchar_size", i32 4}
!1 = !{i32 8, !"PIC Level", i32 2}
!2 = !{i32 7, !"PIE Level", i32 2}
!3 = !{i32 7, !"uwtable", i32 2}
!4 = !{i32 7, !"frame-pointer", i32 2}
!5 = !{!"Apple clang version 21.0.0 (clang-2100.4.1.1)"}
```

**本例如实记录**：两目标都 coerce 成 i64 寄存器类，没有 byval/sret。LLVM 类型写作 %union.U = type { double }，但 ABI 类别是 INTEGER（整数成员参与分类），不能从 LLVM 类型推断 ABI 类别。

### 4.7 例 g：函数指针参数 int (*f)(int, int) 的调用

**源码**（g_fnptr.c，逐字节即 stdin 内容）

```c
static int add(int a, int b) { return a + b; }

int call_fp(int (*f)(int, int), int a, int b) { return f(a, b); }
int pass_add(int a, int b) { return call_fp(add, a, b); }
```

**完整命令**（两个目标各执行一次，源码经 stdin 传入）

```bash
# 目标 1
clang -target aarch64-apple-darwin -S -emit-llvm -O0 -x c - -o - < g_fnptr.c
# 目标 2
clang -target x86_64-unknown-linux-gnu -S -emit-llvm -O0 -x c - -o - < g_fnptr.c
```

**输出 · aarch64-apple-darwin**（rc=0，stdout 55 行 / 2200 字节，stderr 0 字节）

```llvm
; ModuleID = '-'
source_filename = "-"
target datalayout = "e-m:o-p270:32:32-p271:32:32-p272:64:64-i64:64-i128:128-n32:64-S128-Fn32"
target triple = "arm64-apple-macosx27.2.0"

; Function Attrs: noinline nounwind optnone ssp uwtable(sync)
define i32 @call_fp(ptr noundef %0, i32 noundef %1, i32 noundef %2) #0 {
  %4 = alloca ptr, align 8
  %5 = alloca i32, align 4
  %6 = alloca i32, align 4
  store ptr %0, ptr %4, align 8
  store i32 %1, ptr %5, align 4
  store i32 %2, ptr %6, align 4
  %7 = load ptr, ptr %4, align 8
  %8 = load i32, ptr %5, align 4
  %9 = load i32, ptr %6, align 4
  %10 = call i32 %7(i32 noundef %8, i32 noundef %9)
  ret i32 %10
}

; Function Attrs: noinline nounwind optnone ssp uwtable(sync)
define i32 @pass_add(i32 noundef %0, i32 noundef %1) #0 {
  %3 = alloca i32, align 4
  %4 = alloca i32, align 4
  store i32 %0, ptr %3, align 4
  store i32 %1, ptr %4, align 4
  %5 = load i32, ptr %3, align 4
  %6 = load i32, ptr %4, align 4
  %7 = call i32 @call_fp(ptr noundef @add, i32 noundef %5, i32 noundef %6)
  ret i32 %7
}

; Function Attrs: noinline nounwind optnone ssp uwtable(sync)
define internal i32 @add(i32 noundef %0, i32 noundef %1) #0 {
  %3 = alloca i32, align 4
  %4 = alloca i32, align 4
  store i32 %0, ptr %3, align 4
  store i32 %1, ptr %4, align 4
  %5 = load i32, ptr %3, align 4
  %6 = load i32, ptr %4, align 4
  %7 = add nsw i32 %5, %6
  ret i32 %7
}

attributes #0 = { noinline nounwind optnone ssp uwtable(sync) "frame-pointer"="non-leaf" "no-trapping-math"="true" "probe-stack"="__chkstk_darwin" "stack-protector-buffer-size"="8" "target-cpu"="apple-m1" "target-features"="+aes,+altnzcv,+bti,+ccdp,+ccidx,+ccpp,+complxnum,+crc,+dit,+dotprod,+flagm,+fp-armv8,+fp16fml,+fptoint,+fullfp16,+jsconv,+lse,+neon,+pauth,+perfmon,+predres,+ras,+rcpc,+rdm,+sb,+sha2,+sha3,+specrestrict,+ssbs,+v8.1a,+v8.2a,+v8.3a,+v8.4a,+v8.5a,+v8a" }

!llvm.module.flags = !{!0, !1, !2, !3, !4}
!llvm.ident = !{!5}

!0 = !{i32 2, !"SDK Version", [2 x i32] [i32 27, i32 2]}
!1 = !{i32 1, !"wchar_size", i32 4}
!2 = !{i32 8, !"PIC Level", i32 2}
!3 = !{i32 7, !"uwtable", i32 1}
!4 = !{i32 7, !"frame-pointer", i32 1}
!5 = !{!"Apple clang version 21.0.0 (clang-2100.4.1.1)"}
```

**输出 · x86_64-unknown-linux-gnu**（rc=0，stdout 55 行 / 1966 字节，stderr 0 字节）

```llvm
; ModuleID = '-'
source_filename = "-"
target datalayout = "e-m:e-p270:32:32-p271:32:32-p272:64:64-i64:64-i128:128-f80:128-n8:16:32:64-S128"
target triple = "x86_64-unknown-linux-gnu"

; Function Attrs: noinline nounwind optnone uwtable
define dso_local i32 @call_fp(ptr noundef %0, i32 noundef %1, i32 noundef %2) #0 {
  %4 = alloca ptr, align 8
  %5 = alloca i32, align 4
  %6 = alloca i32, align 4
  store ptr %0, ptr %4, align 8
  store i32 %1, ptr %5, align 4
  store i32 %2, ptr %6, align 4
  %7 = load ptr, ptr %4, align 8
  %8 = load i32, ptr %5, align 4
  %9 = load i32, ptr %6, align 4
  %10 = call i32 %7(i32 noundef %8, i32 noundef %9)
  ret i32 %10
}

; Function Attrs: noinline nounwind optnone uwtable
define dso_local i32 @pass_add(i32 noundef %0, i32 noundef %1) #0 {
  %3 = alloca i32, align 4
  %4 = alloca i32, align 4
  store i32 %0, ptr %3, align 4
  store i32 %1, ptr %4, align 4
  %5 = load i32, ptr %3, align 4
  %6 = load i32, ptr %4, align 4
  %7 = call i32 @call_fp(ptr noundef @add, i32 noundef %5, i32 noundef %6)
  ret i32 %7
}

; Function Attrs: noinline nounwind optnone uwtable
define internal i32 @add(i32 noundef %0, i32 noundef %1) #0 {
  %3 = alloca i32, align 4
  %4 = alloca i32, align 4
  store i32 %0, ptr %3, align 4
  store i32 %1, ptr %4, align 4
  %5 = load i32, ptr %3, align 4
  %6 = load i32, ptr %4, align 4
  %7 = add nsw i32 %5, %6
  ret i32 %7
}

attributes #0 = { noinline nounwind optnone uwtable "frame-pointer"="all" "min-legal-vector-width"="0" "no-trapping-math"="true" "stack-protector-buffer-size"="8" "target-cpu"="x86-64" "target-features"="+cmov,+cx8,+fxsr,+mmx,+sse,+sse2,+x87" "tune-cpu"="generic" }

!llvm.module.flags = !{!0, !1, !2, !3, !4}
!llvm.ident = !{!5}

!0 = !{i32 1, !"wchar_size", i32 4}
!1 = !{i32 8, !"PIC Level", i32 2}
!2 = !{i32 7, !"PIE Level", i32 2}
!3 = !{i32 7, !"uwtable", i32 2}
!4 = !{i32 7, !"frame-pointer", i32 2}
!5 = !{!"Apple clang version 21.0.0 (clang-2100.4.1.1)"}
```

**本例如实记录**：函数指针就是 ptr noundef（8 字节 INTEGER）；间接调用 %10 = call i32 %7(i32 noundef %8, i32 noundef %9) 与直接调用使用同一套 i32 约定；把函数当实参传时是 ptr noundef @add。两目标除 dso_local 外一致。

### 4.8 头文件探测：`#include <stdint.h>`

为确认“缺头文件”分支是否需要触发，先对两个目标各跑一次带系统头的等价源码。两次均成功（rc=0），说明 clang 在无 sysroot 的 x86_64-unknown-linux-gnu 下回退到了资源目录自带的 stdint.h；因此主 fixture 仍使用自带 typedef 的写法以消除头文件变量，两种写法产出的 ABI 属性一致。

**源码**（h_stdint.c）

```c
#include <stdint.h>

int8_t  f_i8 (int8_t x)  { return x; }
uint16_t f_u16(uint16_t x) { return x; }
_Bool   f_b  (_Bool x)   { return x; }
```

**完整命令**

```bash
clang -target aarch64-apple-darwin -S -emit-llvm -O0 -x c - -o - < h_stdint.c
clang -target x86_64-unknown-linux-gnu -S -emit-llvm -O0 -x c - -o - < h_stdint.c
```

**输出 · aarch64-apple-darwin**（rc=0，stdout 42 行 / 1684 字节，stderr 0 字节）

```llvm
; ModuleID = '-'
source_filename = "-"
target datalayout = "e-m:o-p270:32:32-p271:32:32-p272:64:64-i64:64-i128:128-n32:64-S128-Fn32"
target triple = "arm64-apple-macosx27.2.0"

; Function Attrs: noinline nounwind optnone ssp uwtable(sync)
define signext i8 @f_i8(i8 noundef signext %0) #0 {
  %2 = alloca i8, align 1
  store i8 %0, ptr %2, align 1
  %3 = load i8, ptr %2, align 1
  ret i8 %3
}

; Function Attrs: noinline nounwind optnone ssp uwtable(sync)
define zeroext i16 @f_u16(i16 noundef zeroext %0) #0 {
  %2 = alloca i16, align 2
  store i16 %0, ptr %2, align 2
  %3 = load i16, ptr %2, align 2
  ret i16 %3
}

; Function Attrs: noinline nounwind optnone ssp uwtable(sync)
define zeroext i1 @f_b(i1 noundef zeroext %0) #0 {
  %2 = alloca i8, align 1
  %3 = zext i1 %0 to i8
  store i8 %3, ptr %2, align 1
  %4 = load i8, ptr %2, align 1
  %5 = trunc i8 %4 to i1
  ret i1 %5
}

attributes #0 = { noinline nounwind optnone ssp uwtable(sync) "frame-pointer"="non-leaf" "no-trapping-math"="true" "probe-stack"="__chkstk_darwin" "stack-protector-buffer-size"="8" "target-cpu"="apple-m1" "target-features"="+aes,+altnzcv,+bti,+ccdp,+ccidx,+ccpp,+complxnum,+crc,+dit,+dotprod,+flagm,+fp-armv8,+fp16fml,+fptoint,+fullfp16,+jsconv,+lse,+neon,+pauth,+perfmon,+predres,+ras,+rcpc,+rdm,+sb,+sha2,+sha3,+specrestrict,+ssbs,+v8.1a,+v8.2a,+v8.3a,+v8.4a,+v8.5a,+v8a" }

!llvm.module.flags = !{!0, !1, !2, !3, !4}
!llvm.ident = !{!5}

!0 = !{i32 2, !"SDK Version", [2 x i32] [i32 27, i32 2]}
!1 = !{i32 1, !"wchar_size", i32 4}
!2 = !{i32 8, !"PIC Level", i32 2}
!3 = !{i32 7, !"uwtable", i32 1}
!4 = !{i32 7, !"frame-pointer", i32 1}
!5 = !{!"Apple clang version 21.0.0 (clang-2100.4.1.1)"}
```

**输出 · x86_64-unknown-linux-gnu**（rc=0，stdout 42 行 / 1460 字节，stderr 0 字节）

```llvm
; ModuleID = '-'
source_filename = "-"
target datalayout = "e-m:e-p270:32:32-p271:32:32-p272:64:64-i64:64-i128:128-f80:128-n8:16:32:64-S128"
target triple = "x86_64-unknown-linux-gnu"

; Function Attrs: noinline nounwind optnone uwtable
define dso_local signext i8 @f_i8(i8 noundef signext %0) #0 {
  %2 = alloca i8, align 1
  store i8 %0, ptr %2, align 1
  %3 = load i8, ptr %2, align 1
  ret i8 %3
}

; Function Attrs: noinline nounwind optnone uwtable
define dso_local zeroext i16 @f_u16(i16 noundef zeroext %0) #0 {
  %2 = alloca i16, align 2
  store i16 %0, ptr %2, align 2
  %3 = load i16, ptr %2, align 2
  ret i16 %3
}

; Function Attrs: noinline nounwind optnone uwtable
define dso_local zeroext i1 @f_b(i1 noundef zeroext %0) #0 {
  %2 = alloca i8, align 1
  %3 = zext i1 %0 to i8
  store i8 %3, ptr %2, align 1
  %4 = load i8, ptr %2, align 1
  %5 = trunc i8 %4 to i1
  ret i1 %5
}

attributes #0 = { noinline nounwind optnone uwtable "frame-pointer"="all" "min-legal-vector-width"="0" "no-trapping-math"="true" "stack-protector-buffer-size"="8" "target-cpu"="x86-64" "target-features"="+cmov,+cx8,+fxsr,+mmx,+sse,+sse2,+x87" "tune-cpu"="generic" }

!llvm.module.flags = !{!0, !1, !2, !3, !4}
!llvm.ident = !{!5}

!0 = !{i32 1, !"wchar_size", i32 4}
!1 = !{i32 8, !"PIC Level", i32 2}
!2 = !{i32 7, !"PIE Level", i32 2}
!3 = !{i32 7, !"uwtable", i32 2}
!4 = !{i32 7, !"frame-pointer", i32 2}
!5 = !{!"Apple clang version 21.0.0 (clang-2100.4.1.1)"}
```

对照结论：h_stdint 中 f_i8 / f_u16 / f_b 三个 define 行与例 a、例 b 的对应行逐 token 相同（除源文件名与行号不进入 IR 外）。未出现“文件找不到”的失败，故无需记录失败原文。

## 5. 观察到的属性（逐项）

### 5.1 属性出现矩阵

| 属性 | 附着位置 | aarch64-apple-darwin | x86_64-unknown-linux-gnu | 说明 |
|---|---|---|---|---|
| signext | 返回类型前缀、参数、call 实参 | 有（i8/i16 有符号共 4 个 define + 4 个 call） | 同左 | ABI-CC-02 实测支撑 |
| zeroext | 同上 | 有（i8/i16 无符号 + i1） | 同左 | ABI-CC-02 实测支撑 |
| noundef | 标量/指针参数、call 实参 | 有 | 有 | 非 ABI 属性，但 clang 固定发射 |
| sret(%struct.S24) align 8 | 返回 >16 字节聚合的隐藏参数 | 有 | 有 | ABI-CC-05 实测支撑 |
| byval(%struct.S24) align 8 | >16 字节聚合参数 | **无**（裸 ptr noundef） | 有 | 跨目标拼写不同 |
| align 8 | byval / sret 内部、alloca / memcpy | 有 | 有 | 与结构体 align 一致 |
| align 16 | alloca / memcpy（over-aligned 结构的副本） | 有 | 有 | **只出现在内存操作，不在签名** |
| inreg | — | 未出现 | 未出现 | 两目标 CC 不使用 inreg |
| nonnull / dereferenceable | — | 未出现 | 未出现 | -O0 未做此类推断 |
| noalias | sret 参数（仅 define 侧） | 有 | 有 | call 侧只有 writable，无 noalias |
| dead_on_unwind / writable | sret 参数 | 有 | 有 | sret 伴生属性 |
| dso_local | define 行 | **无** | **有** | Mach-O 与 ELF 的目标差异，非 ABI 属性，比较前必须剔除 |
| 函数属性组 #0 | define 行末尾 | noinline nounwind optnone ssp uwtable(sync) | noinline nounwind optnone uwtable | 工具链/平台差异，必须剔除 |

### 5.2 逐属性说明

- **signext / zeroext 的位置有两处半**：返回类型前（define signext i8 ...）、每个参数前、call 结果前、每个 call 实参前。四类位置在本次 14 个 IR 输出中全部出现，无遗漏。
- **noundef 与 signext/zeroext 同时出现**：如 define signext i8 @f_i8(i8 noundef signext %0)。SPEC §5 的目标签名示例写作 define i32 @f(i8 signext %a, i1 zeroext %b)，**故意/无意地省掉了 noundef**；若 TEST-ABI-CC-02 按“属性集合逐 token 比较”实现，而 utiny 发射端照抄 §5 示例，则必然与 clang 不一致。需要二选一：把 noundef 写入规格目标形态，或在比较器中把 noundef 列为可忽略项。
- **coerce 后的聚合参数不带 noundef**：define i64 @f_s8(i64 %0)、define i128 @f_s16(i128 %0)、define i64 @f_u(i64 %0)。这是 clang 的一贯行为，校验器不能要求所有参数都带 noundef。
- **sret 的完整拼写**：define 侧为 ptr dead_on_unwind noalias writable sret(%struct.S24) align 8 %0；call 侧为 ptr dead_on_unwind writable sret(%struct.S24) align 8 %0（无 noalias，有 writable）。align 等于结构体 align（8），不是 16。
- **sret 的 callee 返回 void**：define void @f_s24(...)，而不是返回该指针。ABI-CC-05 正文“callee 返回该指针”与实测不符；同规格 §5 的示例 define void @g(ptr sret(%struct.S) align 8 %out) 才与实测一致。两处需统一。
- **byval 只在 x86_64 出现**：aarch64 的 24 字节参数是裸 ptr，但 caller 仍会 alloca 一份、memcpy 后传指针（可见 c_s24 函数体），语义等价于按值。若校验器硬性要求 byval，会把合法的 aarch64 clang 输出判成不一致。
- **align 16 不在签名里**：over-aligned 的 16 字节结构在两目标都按值传递（aarch64 i128 / x86_64 i64），align 16 只出现在 caller 的 alloca/memcpy 标注上。
- **inreg 未出现**：本次两个目标的 C ABI 均不使用 inreg（该属性主要用于 Windows x64 等约定）。

### 5.3 跨目标签名差异

| 例 | aarch64-apple-darwin 签名 | x86_64-unknown-linux-gnu 签名 | 原因 |
|---|---|---|---|
| a | define signext i8 @f_i8(i8 noundef signext %0) | 同左（多 dso_local） | 一致 |
| b | define zeroext i1 @f_b(i1 noundef zeroext %0) | 同左（多 dso_local） | 一致 |
| c | define i64 @f_s8(i64 %0) | 同左（多 dso_local） | 8 字节 = 1 个 eightbyte |
| d | define void @f_s24(ptr dead_on_unwind noalias writable sret(%struct.S24) align 8 %0, ptr noundef %1) | define dso_local void @f_s24(ptr dead_on_unwind noalias writable sret(%struct.S24) align 8 %0, ptr noundef byval(%struct.S24) align 8 %1) | >16 字节均为内存类，拼写不同 |
| e | define i128 @f_s16(i128 %0) | define dso_local i64 @f_s16(i64 %0) | align 16 的填充在 aarch64 占满 16 字节、在 x86_64 为 NO_CLASS 被丢弃 |
| f | define i64 @f_u(i64 %0) | 同左（多 dso_local） | int 与 double 合并分类为 INTEGER |
| g | define i32 @call_fp(ptr noundef %0, i32 noundef %1, i32 noundef %2)；间接调用 call i32 %7(i32 noundef %8, i32 noundef %9) | 同左（多 dso_local） | 函数指针同 i64/ptr 约定 |

### 5.4 容易误判的细节（给校验器实现者）

1. **LLVM 类型不等于 ABI 类别**：%union.U = type { double }，但实际传 i64；%struct.S16 = type { i64, [8 x i8] }，x86_64 实际只传 i64（填充 eightbyte 被丢）。校验器应以 coerce 后的签名类型为准，不要从 LLVM 结构体类型反推 ABI 类别。
2. **填充不进入传输宽度**：x86_64 的 16 字节 over-aligned 结构只传 8 字节有效载荷；若断言“16 字节结构必传 2 个 eightbyte”，会误判。
3. **dso_local 不是 ABI**：只在 x86_64（ELF）出现，比较前必须剔除；同理剔除函数属性组、ssp、uwtable(sync)、target-cpu/features、metadata。
4. **triple 归一化**：aarch64-apple-darwin → arm64-apple-macosx27.2.0。
5. **_Bool 的栈表示是 i8**：体内 zext i1→i8、trunc i8→i1，但 ABI 层是 i1 zeroext。

## 6. 与 SPEC-ABI-001 的对应

状态用词：**实测支撑** = 本次基线直接复现且与条款一致；**部分实测支撑** = 复现了主体，但有子项未覆盖或拼写需收窄；**实测证伪** = 本次基线给出与条款相反的事实；**仍 UNKNOWN** = 本基线未覆盖，不能下结论。

| 规则 | 状态 | 证据 | 需处理的分歧 |
|---|---|---|---|
| ABI-CC-01 | 部分实测支撑（utiny 侧 UNKNOWN） | 两目标按各自平台 CC 发射，拼写在例 d/e 上出现平台分叉；datalayout 见 §2 | 未观测 utiny 是否自定义寄存器分配；三元组需归一化 |
| ABI-CC-02 | 实测支撑 | 例 a（signext/zeroext）、例 b（i1 zeroext），define 与 call site 全带 | noundef 未写入规格目标形态；需纳入或明确忽略 |
| ABI-CC-03 | 部分实测支撑 | 例 c（8B→i64）、例 e（16B→i128/i64）、例 d（24B→内存类） | aarch64 大聚合参数无 byval；HFA/SSE 分类未测 → UNKNOWN |
| ABI-CC-04 | **实测证伪**（union 部分） | 例 f：8 字节 union{int,double} 两目标均为 i64 寄存器类，无 byval/sret | “union 永远内存类”不成立；位域/packed 未测 → UNKNOWN |
| ABI-CC-05 | 部分实测支撑 | 例 d：sret(%struct.S24) align 8；caller 侧同 | “callee 返回该指针”被证伪（返回 void）；utiny 以 out-pointer 绕过，一致性 UNKNOWN |
| ABI-LAYOUT-01 | clang 侧基准已建立；整条规则仍 UNKNOWN | 附录 A/B：S8 8/4、S24 24/8、S16 16/16、U 8/8，两目标一致，静态断言通过 | utiny 侧数值未采集（未跑 cargo） |
| ABI-LAYOUT-05 | **与 clang 行为不符** | 例 e：align 16、16 字节结构两目标均按值传递，签名无 align/byval | 若保留该规则，依据应改写为“跨目标一致性/保守限制”，不能说成 C ABI 要求 |
| ABI-LAYOUT-06 | 部分实测支撑 | ≤16B 按值（例 c/e）；>16B 间接（例 d：sret + 内存类参数） | 65_536 上限未测 → UNKNOWN |
| ABI-CC-11（附） | 实测支撑 | 例 g：函数指针为 ptr noundef，间接调用使用同一 i32 约定 | 闭包 16 字节形态未测 |

### 6.1 ABI-CC-01（宿主 C ABI）

两目标确实按各自平台的调用约定发射：同样是 24 字节参数的例 d，x86_64 出现 byval(%struct.S24) align 8，aarch64 只有裸 ptr noundef；同样是 16 字节 over-aligned 结构的例 e，aarch64 coerce 成 i128、x86_64 coerce 成 i64。这直接支撑“aapcs64 / sysv64 两套 CC”的前提。但“utiny 不自定义寄存器分配”属于 utiny 发射端的行为，本轮未运行 utiny，保持 UNKNOWN。

### 6.2 ABI-CC-02（<32 位整数属性）

实测支撑，覆盖 i8/i16 的有符号与无符号以及 _Bool：

- 有符号：define signext i8 @f_i8(i8 noundef signext %0)、define signext i16 @f_i16(i16 noundef signext %0)，call 侧 %4 = call signext i8 @f_i8(i8 noundef signext %3)。
- 无符号：define zeroext i8 @f_u8(i8 noundef zeroext %0)、define zeroext i16 @f_u16(i16 noundef zeroext %0)。
- _Bool：define zeroext i1 @f_b(i1 noundef zeroext %0)。
- 两目标逐 token 相同（x86_64 仅多 dso_local）。

需要修正的两点：(1) noundef 与 signext/zeroext 同时出现，规格 §5 的目标形态示例漏写；(2) coerce 后的聚合参数没有 noundef，比较器需按参数类别区别处理。

### 6.3 ABI-CC-03（聚合分类）

部分实测支撑：

- 8 字节（例 c）：两目标都 coerce 成 i64，即一个 eightbyte / 一个 GP 寄存器。
- 16 字节（例 e）：aarch64 coerce 成 i128（两个 GP）；x86_64 coerce 成 i64（第二个 eightbyte 是填充，NO_CLASS，不传）。
- 24 字节（例 d）：两目标都是内存类；返回 sret，参数在 x86_64 为 byval、在 aarch64 为裸 ptr（caller 拷贝）。

条款里“参数栈拷贝”的措辞需要按目标区分：只有 x86_64 用 byval 表达；aarch64 的等价语义靠 caller 侧 alloca + memcpy + 传指针实现，IR 层没有 byval。HFA（≤4 个 float/double）与混合 INTEGER/SSE 的 9–16 字节结构未覆盖，保持 UNKNOWN。

### 6.4 ABI-CC-04（union / 位域 / packed 强制内存类）

**union 部分被实测证伪**。8 字节 union { int i; double d; } 在两个目标上都是：

- define i64 @f_u(i64 %0) / define dso_local i64 @f_u(i64 %0)，返回与参数都是 i64；
- 没有 byval、没有 sret、没有 align。

原因：SysV 的 class 合并规则中 INTEGER 胜过 SSE（同一 eightbyte 内 int 与 double 合并为 INTEGER）；AAPCS64 下 union 不是 HFA，按 8 字节整数/指针类传递。因此“union 永远内存类”作为 C ABI 陈述不成立。

建议把 ABI-CC-04 收窄为“含位域或 packed/未对齐成员的聚合强制内存类”，union 按目标 ABI 正常分类；若项目确实想禁止 union 按值跨边界，应写成 utiny 的自设限制并给出诊断码，而不是声称与 C ABI 一致。位域 / packed 未在本次 fixture 内，保持 UNKNOWN。

### 6.5 ABI-CC-05（sret）

部分实测支撑，证据见例 d 的两个目标：

- define：ptr dead_on_unwind noalias writable sret(%struct.S24) align 8 %0
- call：call void @f_s24(ptr dead_on_unwind writable sret(%struct.S24) align 8 %0, ptr noundef byval(%struct.S24) align 8 %1)（x86_64）
- caller 侧分配：%4 = alloca %struct.S24, align 8，再 memcpy 24 字节

两点必须修正：(1) callee 返回 void，不是“返回该指针”；(2) sret 的 align 等于结构体 align（本例 8）。另外，16 字节 over-aligned 结构不做 sret，说明 align 16 不会出现在签名里；“caller 保证 align”只在内存类形态下可观测。

utiny 当前以提升为 out-pointer 绕过（emit_cast.rs:267-269），与上形态不一致，因此 utiny 侧是否一致仍 UNKNOWN，待 P3.1。

### 6.6 ABI-LAYOUT-01（sizeof/alignof 与 clang 一致）

clang 侧基准已建立（附录 A、B），两目标完全一致：

| 类型 | sizeof | alignof | LLVM 类型 |
|---|---|---|---|
| struct S8 { int a; int b; } | 8 | 4 | %struct.S8 = type { i32, i32 } |
| struct S24 { long a; long b; long c; } | 24 | 8 | %struct.S24 = type { i64, i64, i64 } |
| struct S16（aligned(16)）{ long v; } | 16 | 16 | %struct.S16 = type { i64, [8 x i8] } |
| union U { int i; double d; } | 8 | 8 | %union.U = type { double } |

四个类型的 size % align == 0（8%4、24%8、16%16、8%8），静态断言在两目标 rc=0。但规则要求“utiny 侧断言同值”，本轮未跑 utiny，整条规则仍 UNKNOWN。

### 6.7 ABI-LAYOUT-05（align > 8 不得按值）

**与 clang 行为不符**。例 e 的结构 align 16、size 16，clang 仍按值传递：aarch64 为 i128，x86_64 为 i64；签名中没有 byval，也没有 align 属性。align 16 只出现在 caller 的 alloca / memcpy 标注上。

这不是说该规则没有价值：同一 C 类型在 aarch64 传 16 字节、在 x86_64 只传 8 字节（填充被丢），跨目标确实不安全。但它的依据应写成“utiny 的保守限制 / 跨目标一致性”，不能写成“C ABI 要求”。若保留，建议正文补一句“clang 本身允许按值，本限制为 utiny 自设”。

### 6.8 ABI-LAYOUT-06（16 字节按值上限）

方向被实测支撑：8 字节（例 c）与 16 字节（例 e）按值 / 寄存器传递；24 字节（例 d）转为间接（返回 sret，参数内存类）。65_536 的 MAX_BY_VALUE_AGGREGATE_BYTES 是内部上限，本次未构造接近该值的类型，保持 UNKNOWN。

### 6.9 附：ABI-CC-11（函数指针）

例 g 实测：函数指针参数是 ptr noundef（8 字节 INTEGER），间接调用 call i32 %7(i32 noundef %8, i32 noundef %9) 与直接调用使用同一套 i32 约定；把具名函数当实参时是 ptr noundef @add。两目标除 dso_local 外一致。闭包 16 字节 {fn, env} 形态未测。

## 7. 限制

1. **只有 IR 文本**：全部命令为 -S -emit-llvm，没有生成 .o、没有汇编、没有链接、没有执行。寄存器级事实（例如 aarch64 的 i128 究竟落在 x0/x1 还是 q0/q1、_Bool 的高位是否真的被清零）未被观测，本文只描述 IR 层约定。
2. **宿主是 macOS arm64**：x86_64-unknown-linux-gnu 属于跨目标 IR 发射，没有 Linux sysroot；#include <stdint.h> 能成功是因为 clang 回退到资源目录的 stdint.h，不代表 Linux 系统头、glibc 或链接行为。
3. **triple 未固定 OS 版本**：aarch64-apple-darwin 被归一化为 arm64-apple-macosx27.2.0，版本来自宿主 SDK；换 SDK 后 datalayout 与可用特性可能变化（ABI 属性预计不变，但未验证）。
4. **只有 -O0**：未验证 -O2/-O3 下属性是否完全一致（clang 惯例是不变，但本基线没有实测证据）。
5. **fixture 覆盖有限**：未覆盖 float/double/HFA、混合 INTEGER/SSE 的 9–16 字节结构、位域、packed、变参、long double、_Complex、C++ 引用与成员函数指针、>16 字节且 align 16 的返回。
6. **utiny 侧未运行**：任务禁止 cargo，故“utiny 与 clang 是否一致”全部 UNKNOWN；本文只提供 clang 侧参考值与差分口径。
7. **单次采样**：每个组合执行一次，未做 ABI-CC-12 要求的 --jobs 1/4 确定性对比（那是 utiny 侧测试）。
8. **stderr 全空**：16 次执行（7 fixture × 2 目标 + 1 头文件探测 × 2 目标）stderr 均为 0 字节，未发生“缺头文件”失败，因此没有失败原文可记录。
9. **写盘范围**：仅新增本文件；仓库其余文件未改，未 git add / commit。工作树采集前只有未跟踪的 .deja/。

## 附录 A：记录布局（clang -Xclang -fdump-record-layouts-complete）

**命令**

```bash
clang -target aarch64-apple-darwin -Xclang -fdump-record-layouts-complete -fsyntax-only -x c - < layouts.c
clang -target x86_64-unknown-linux-gnu -Xclang -fdump-record-layouts-complete -fsyntax-only -x c - < layouts.c
```

其中 layouts.c 为四个类型的定义加四个全局变量（强制完成布局）：

```c
struct S8 { int a; int b; };
struct S24 { long a; long b; long c; };
struct __attribute__((aligned(16))) S16 { long v; };
union U { int i; double d; };
struct S8  g1; struct S24 g2; struct S16 g3; union U g4;
```

**输出 · aarch64**

```text

*** Dumping AST Record Layout
         0 | struct __NSConstantString_tag
         0 |   const int * isa
         8 |   int flags
        16 |   const char * str
        24 |   long length
           | [sizeof=32, align=8]

*** Dumping AST Record Layout
         0 | struct S8
         0 |   int a
         4 |   int b
           | [sizeof=8, align=4]

*** Dumping AST Record Layout
         0 | struct S24
         0 |   long a
         8 |   long b
        16 |   long c
           | [sizeof=24, align=8]

*** Dumping AST Record Layout
         0 | struct S16
         0 |   long v
           | [sizeof=16, align=16]

*** Dumping AST Record Layout
         0 | union U
         0 |   int i
         0 |   double d
           | [sizeof=8, align=8]
```

**输出 · x86_64**

```text

*** Dumping AST Record Layout
         0 | struct __va_list_tag
         0 |   unsigned int gp_offset
         4 |   unsigned int fp_offset
         8 |   void * overflow_arg_area
        16 |   void * reg_save_area
           | [sizeof=24, align=8]

*** Dumping AST Record Layout
         0 | struct __NSConstantString_tag
         0 |   const int * isa
         8 |   int flags
        16 |   const char * str
        24 |   long length
           | [sizeof=32, align=8]

*** Dumping AST Record Layout
         0 | struct S8
         0 |   int a
         4 |   int b
           | [sizeof=8, align=4]

*** Dumping AST Record Layout
         0 | struct S24
         0 |   long a
         8 |   long b
        16 |   long c
           | [sizeof=24, align=8]

*** Dumping AST Record Layout
         0 | struct S16
         0 |   long v
           | [sizeof=16, align=16]

*** Dumping AST Record Layout
         0 | union U
         0 |   int i
         0 |   double d
           | [sizeof=8, align=8]
```

两目标的 S8 / S24 / S16 / U 布局与 sizeof/align 完全一致；输出里的 __NSConstantString_tag / __va_list_tag 是目标运行时预置记录，与本基线无关。

## 附录 B：sizeof / _Alignof 静态断言

```c
struct S8 { int a; int b; };
struct S24 { long a; long b; long c; };
struct __attribute__((aligned(16))) S16 { long v; };
union U { int i; double d; };
_Static_assert(sizeof(struct S8) == 8, "S8 size");
_Static_assert(_Alignof(struct S8) == 4, "S8 align");
_Static_assert(sizeof(struct S24) == 24, "S24 size");
_Static_assert(_Alignof(struct S24) == 8, "S24 align");
_Static_assert(sizeof(struct S16) == 16, "S16 size");
_Static_assert(_Alignof(struct S16) == 16, "S16 align");
_Static_assert(sizeof(union U) == 8, "U size");
_Static_assert(_Alignof(union U) == 8, "U align");
```

**执行结果原文**

```text
$ clang -target aarch64-apple-darwin -std=c11 -fsyntax-only -x c - < sizes.c
rc=0
$ clang -target x86_64-unknown-linux-gnu -std=c11 -fsyntax-only -x c - < sizes.c
rc=0
```

两目标 rc=0，说明附录 A 的 sizeof/align 值与 _Static_assert 一致。

## 附录 C：复现清单

| 目标 | fixture | 命令要点 | rc | stdout 行 | stdout 字节 | stderr 字节 |
|---|---|---|---|---|---|---|
| aarch64-apple-darwin | a | clang -target aarch64-apple-darwin -S -emit-llvm -O0 -x c - -o - | 0 | 84 | 2961 | 0 |
| aarch64-apple-darwin | b | clang -target aarch64-apple-darwin -S -emit-llvm -O0 -x c - -o - | 0 | 37 | 1558 | 0 |
| aarch64-apple-darwin | c | clang -target aarch64-apple-darwin -S -emit-llvm -O0 -x c - -o - | 0 | 44 | 1965 | 0 |
| aarch64-apple-darwin | d | clang -target aarch64-apple-darwin -S -emit-llvm -O0 -x c - -o - | 0 | 40 | 2090 | 0 |
| aarch64-apple-darwin | e | clang -target aarch64-apple-darwin -S -emit-llvm -O0 -x c - -o - | 0 | 44 | 2005 | 0 |
| aarch64-apple-darwin | f | clang -target aarch64-apple-darwin -S -emit-llvm -O0 -x c - -o - | 0 | 50 | 2342 | 0 |
| aarch64-apple-darwin | g | clang -target aarch64-apple-darwin -S -emit-llvm -O0 -x c - -o - | 0 | 55 | 2200 | 0 |
| aarch64-apple-darwin | h（头文件探测） | 同上，源码含 #include <stdint.h> | 0 | 42 | 1684 | 0 |
| x86_64-unknown-linux-gnu | a | clang -target x86_64-unknown-linux-gnu -S -emit-llvm -O0 -x c - -o - | 0 | 84 | 2737 | 0 |
| x86_64-unknown-linux-gnu | b | clang -target x86_64-unknown-linux-gnu -S -emit-llvm -O0 -x c - -o - | 0 | 37 | 1334 | 0 |
| x86_64-unknown-linux-gnu | c | clang -target x86_64-unknown-linux-gnu -S -emit-llvm -O0 -x c - -o - | 0 | 44 | 1741 | 0 |
| x86_64-unknown-linux-gnu | d | clang -target x86_64-unknown-linux-gnu -S -emit-llvm -O0 -x c - -o - | 0 | 34 | 1709 | 0 |
| x86_64-unknown-linux-gnu | e | clang -target x86_64-unknown-linux-gnu -S -emit-llvm -O0 -x c - -o - | 0 | 50 | 2177 | 0 |
| x86_64-unknown-linux-gnu | f | clang -target x86_64-unknown-linux-gnu -S -emit-llvm -O0 -x c - -o - | 0 | 50 | 2118 | 0 |
| x86_64-unknown-linux-gnu | g | clang -target x86_64-unknown-linux-gnu -S -emit-llvm -O0 -x c - -o - | 0 | 55 | 1966 | 0 |
| x86_64-unknown-linux-gnu | h（头文件探测） | 同上，源码含 #include <stdint.h> | 0 | 42 | 1460 | 0 |

采集时的中间文件位于 /tmp/abi-baseline.AYDQ8O/（仓库外，未纳入版本控制），本文件的全部输出块即由这些文件原样嵌入。
