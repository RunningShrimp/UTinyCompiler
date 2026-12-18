use super::*;

mod abs;
mod context;
mod cstr_to_str;
mod ctype;
mod io;
mod math;
mod memcmp;
mod memory;
mod numeric_conv;
mod str_find;
mod str_rfind_contains;
mod str_substr_compare;
mod str_to_cstr;
mod string_cmp;
mod strncmp;

use context::BuiltinsCtx;

pub(super) fn build_cpp20_builtins_module() -> ModuleIrV2 {
    let mut table = TypeTable::new_v2();
    let unit_id = table.unit_id();
    let bool_id = table.bool_id();
    let i8_id = table.i8_id();
    let u8_id = table.u8_id();
    let i32_id = table.i32_id();
    let i64_id = table.i64_id();
    let u64_id = table.u64_id();
    let f64_id = table.f64_id();
    let str_id = table.string_id();

    let void_ptr = table.intern(TypeKind::Pointer {
        target: unit_id,
        qualifiers: Qualifiers::default(),
        allow_arithmetic: false,
    });
    let const_void_ptr = table.intern(TypeKind::Pointer {
        target: unit_id,
        qualifiers: Qualifiers {
            is_const: true,
            ..Qualifiers::default()
        },
        allow_arithmetic: false,
    });
    let char_ptr = table.intern(TypeKind::Pointer {
        target: i8_id,
        qualifiers: Qualifiers::default(),
        allow_arithmetic: true,
    });
    let const_char_ptr = table.intern(TypeKind::Pointer {
        target: i8_id,
        qualifiers: Qualifiers {
            is_const: true,
            ..Qualifiers::default()
        },
        allow_arithmetic: true,
    });
    let u8_ptr = table.intern(TypeKind::Pointer {
        target: u8_id,
        qualifiers: Qualifiers::default(),
        allow_arithmetic: true,
    });
    let const_u8_ptr = table.intern(TypeKind::Pointer {
        target: u8_id,
        qualifiers: Qualifiers {
            is_const: true,
            ..Qualifiers::default()
        },
        allow_arithmetic: true,
    });
    let u8_slice = table.intern(TypeKind::Slice { elem: u8_id });

    let span = SourceSpan {
        file: "cpp20_stdlib.cpp".to_owned(),
        start: 0,
        end: 1,
    };

    let mut functions = Vec::new();
    let mut exports = Vec::new();

    let mut ctx = BuiltinsCtx {
        functions: &mut functions,
        exports: &mut exports,
        span,
        bool_id,
        i8_id,
        u8_id,
        i32_id,
        i64_id,
        u64_id,
        f64_id,
        str_id,
        void_ptr,
        const_void_ptr,
        char_ptr,
        const_char_ptr,
        u8_ptr,
        const_u8_ptr,
        u8_slice,
    };
    io::add_io_builtins(&mut ctx);
    math::add_math_builtins(&mut ctx);
    memory::add_memory_builtins(&mut ctx);
    memcmp::add_memcmp_builtins(&mut ctx);
    string_cmp::add_string_compare_builtins(&mut ctx);
    strncmp::add_strncmp_builtins(&mut ctx);
    ctype::add_ctype_builtins(&mut ctx);
    numeric_conv::add_numeric_conversion_builtins(&mut ctx);
    abs::add_abs_builtins(&mut ctx);
    str_find::add_str_find_builtins(&mut ctx);
    str_rfind_contains::add_str_rfind_builtins(&mut ctx);
    str_rfind_contains::add_str_contains_builtins(&mut ctx);
    str_substr_compare::add_str_substr_builtins(&mut ctx);
    str_substr_compare::add_str_compare_builtins(&mut ctx);
    str_to_cstr::add_str_to_cstr_builtins(&mut ctx);
    cstr_to_str::add_cstr_to_str_builtins(&mut ctx);
    cstr_to_str::add_byte_to_str_builtins(&mut ctx);

    let mut module = ModuleIrV2 {
        module_id: "libcpp20.builtins".to_owned(),
        language_profile: CPP20_PROFILE.to_owned(),
        target: TARGET_VM64_V2.to_owned(),
        snapshot_id: "sha256:libcpp20-utiny-v1".to_owned(),
        data_model_version: DATA_MODEL_VERSION.to_owned(),
        type_rules_version: TYPE_RULES_VERSION.to_owned(),
        numeric_semantics_version: NUMERIC_SEMANTICS_VERSION.to_owned(),
        interface_digest: String::new(),
        local_type_table: table,
        exports,
        imports: Vec::new(),
        functions,
        init_functions: Vec::new(),
        itables: Vec::new(),
        data_exports: Vec::new(),
        asm_units: Vec::new(),
    };
    module.interface_digest = module.compute_interface_digest();
    module
}
