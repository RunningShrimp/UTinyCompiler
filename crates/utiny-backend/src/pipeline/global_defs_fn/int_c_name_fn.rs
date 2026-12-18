//! I-04 集成棘轮拆分（G8）：`c_render_fn.rs` 合并 N-03 后超过 300 行，把
//! 整数类型的 C 名字渲染移入本文件；经 `use` 保持调用路径不变。

use utiny_ir::v2::types::IntWidth;

/// The `<stdint.h>` name for an interned integer width/sign pair.
pub(super) fn int_c_name(width: IntWidth, signed: bool) -> &'static str {
    match (width, signed) {
        (IntWidth::I8, true) => "int8_t",
        (IntWidth::I16, true) => "int16_t",
        (IntWidth::I32, true) => "int32_t",
        (IntWidth::I64, true) => "int64_t",
        (IntWidth::I8, false) => "uint8_t",
        (IntWidth::I16, false) => "uint16_t",
        (IntWidth::I32, false) => "uint32_t",
        (IntWidth::I64, false) => "uint64_t",
    }
}
