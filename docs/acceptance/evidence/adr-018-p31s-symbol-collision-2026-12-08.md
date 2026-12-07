# ADR-018 Phase 3 · P3.1s：ABI-SYM-06 同名导出双 span 冲突

日期：2026-12-08
分支：refactor/driver-process-launcher
基线：ff6699c（P3.1r 收尾）
规格：docs/specs/SPEC-ABI-001-utiny-abi-v1.md draft.14 §6.4 ABI-SYM-06、§10 TEST-ABI-SYM-06

## 为什么

SPEC-ABI-001 §6.4 要求：两个模块导出同名符号时报告 E-ABI-SYMBOL-COLLISION，
且诊断必须带两侧源文件与 span（§10 测试行原为 TODO）。此前实现只在
abi_header/modules.rs 的 windows(2) 与 insert、以及 abi_manifest.rs 的
windows(2) 处以 E-ABI-SYMBOL-INVALID 报错，既没有两侧 span，也没有进入 IR
侧——导出声明位置在 IR 中根本不存在，任何调用方都无法补出 span。

## 实现

1. IR：crates/utiny-ir/src/v2/module/module_format_v1.rs 的 ExportFunc 新增
   #[serde(default, skip_serializing_if = "Option::is_none")]
   pub source: Option<SourceSpan>。编译器生成导出（cpp/stdlib helper、测试夹具）
   保持 None；C 模组前端 compile_tu_module_with_mode_bag_fn.rs 填 def.file 与
   def.span，minilang assembly.rs 填 finfo.file 与 finfo.name_span。
2. 检查器：crates/utiny-backend/src/abi_symbol_collision.rs 的
   ensure_unique_public_exports(&[VerifiedModuleIrV2]) 遍历 is_public && !is_hidden
   导出，BTreeMap 记录首次出现；重复时 collision_error 产出
   E-ABI-SYMBOL-COLLISION：category project_config、stage link，
   message "public export symbol ... is exported more than once (ABI-SYM-06):
   module ... and module ..."，related 带两侧文件与 span（first/second 标签），
   primary 指向第二处声明。hidden/private 导出不进入 C ABI 面，因此同名豁免。
3. 接线：emit_abi_header（单模块，std::slice::from_ref）、
   emit_abi_header_for_modules 与 emit_abi_manifest 均在合并前调用；删除旧的
   windows(2)/insert 重复检查（原 E-ABI-SYMBOL-INVALID）。
4. Explain：crates/utiny-driver/src/diagnostics/abi.rs 新增
   E-ABI-SYMBOL-COLLISION 规则，保持 --explain 100% 覆盖。

## 测试

新增 tests/abi_symbol_collision.rs 四项：
- 01 跨模块同名导出：header 与 manifest 均报 E-ABI-SYMBOL-COLLISION，
  related.len()==2，文件与范围分别为 a.mlang 10..20 / b.mlang 30..40，
  message 含两侧 module id，serde_json 序列化后 related 长度为 2。
- 02 hidden 与 private 同名不冲突。
- 03 同模块重复导出：同码，related 两条（同文件 5..9 与 20..24）。
- 04 不同符号通过。

既有断言更新：tests/abi_header.rs 的重复导出期望改为
E-ABI-SYMBOL-COLLISION / "exported more than once"；
tests/abi_manifest.rs 同码。

红态：临时在 ensure_unique_public_exports 开头插入 return Ok(())，
test result: FAILED. 2 passed; 2 failed（两条冲突用例失败，豁免与不同符号
用例仍过）。恢复后 test result: ok. 4 passed; 0 failed。

## 门禁

- cargo test --locked -p utiny-compiler --test abi_symbol_collision --test abi_header --test abi_manifest：10 + 4 + 4 passed，0 failed。
- cargo fmt --all -- --check：0。
- cargo clippy --locked --workspace --all-targets -- -D warnings：0。
- crate_file_layout + frontend_crate_layout：2 + 6 passed。
- 全量：110 结果块 / 710 passed / 0 failed / 1 ignored，RC=0（/tmp/utiny-p31s-full.log）。
- 实现提交：88fb764

## 边界（未覆盖项）

- source 为 None 的导出（cpp/stdlib/编译器生成）在冲突时 related 为空或只有
  一侧；message 仍含两侧 module id。要补齐需让这些构造点也记录声明位置。
- 冲突检测在 header/manifest 合并前进行；emit_module 自身的导出 wrapper
  规划不检查同名（模块内由 verify 的导出唯一性保证？——当前未加，留待
  ABI-SYM-06 的 codegen 面扩展）。
- 旧口径作废：同名导出不再报 E-ABI-SYMBOL-INVALID，也不再只在 header/manifest
  合并处以 windows/insert 检测；现统一由 abi_symbol_collision 在 IR 导出面
  以 E-ABI-SYMBOL-COLLISION 报告并携 span。
