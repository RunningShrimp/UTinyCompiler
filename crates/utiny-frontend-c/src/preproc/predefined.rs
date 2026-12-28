//! Pure `TargetSpec`-driven predefined macro table for C11/C23/GNU11/GNU23.
//!
//! Strictly consumes `config.target` (`TargetSpec`), `config.standard`,
//! `config.freestanding`, `config.unsigned_char`, and `config.short_wchar`.
//! Zero host-target conditional compilation leakage.

use utiny_frontend_kit::TargetSpec;

use crate::preproc::macro_expand::MacroTable;
use crate::preproc::{CStandard, PreprocConfig};

fn def_obj(table: &mut MacroTable, name: &str, value: &str) {
    table.define_builtin_object(name, value);
}

fn def_target_arch(table: &mut MacroTable, target: TargetSpec) {
    match target.arch {
        "x86_64" => {
            def_obj(table, "__x86_64__", "1");
            def_obj(table, "__x86_64", "1");
            def_obj(table, "__amd64__", "1");
            def_obj(table, "__amd64", "1");
            def_obj(table, "__SSE__", "1");
            def_obj(table, "__SSE2__", "1");
            def_obj(table, "__MMX__", "1");
            def_obj(table, "__ATOMIC_BOOL_LOCK_FREE", "2");
            def_obj(table, "__ATOMIC_CHAR_LOCK_FREE", "2");
            def_obj(table, "__ATOMIC_SHORT_LOCK_FREE", "2");
            def_obj(table, "__ATOMIC_INT_LOCK_FREE", "2");
            def_obj(table, "__ATOMIC_LONG_LOCK_FREE", "2");
            def_obj(table, "__ATOMIC_LLONG_LOCK_FREE", "2");
            def_obj(table, "__ATOMIC_POINTER_LOCK_FREE", "2");
        }
        "aarch64" => {
            def_obj(table, "__aarch64__", "1");
            def_obj(table, "__ARM_64BIT_STATE", "1");
            def_obj(table, "__ARM_ARCH", "8");
            def_obj(table, "__ARM_ARCH_ISA_A64", "1");
            def_obj(table, "__ARM_PCS_AAPCS64", "1");
            def_obj(table, "__ARM_NEON", "1");
            def_obj(table, "__ARM_FP", "14");
            def_obj(table, "__ATOMIC_BOOL_LOCK_FREE", "2");
            def_obj(table, "__ATOMIC_CHAR_LOCK_FREE", "2");
            def_obj(table, "__ATOMIC_SHORT_LOCK_FREE", "2");
            def_obj(table, "__ATOMIC_INT_LOCK_FREE", "2");
            def_obj(table, "__ATOMIC_LONG_LOCK_FREE", "2");
            def_obj(table, "__ATOMIC_LLONG_LOCK_FREE", "2");
            def_obj(table, "__ATOMIC_POINTER_LOCK_FREE", "2");
        }
        "wasm32" => {
            def_obj(table, "__wasm", "1");
            def_obj(table, "__wasm__", "1");
            def_obj(table, "__wasm32", "1");
            def_obj(table, "__wasm32__", "1");
            def_obj(table, "__ILP32__", "1");
            def_obj(table, "_ILP32", "1");
            def_obj(table, "__ATOMIC_BOOL_LOCK_FREE", "2");
            def_obj(table, "__ATOMIC_CHAR_LOCK_FREE", "2");
            def_obj(table, "__ATOMIC_SHORT_LOCK_FREE", "2");
            def_obj(table, "__ATOMIC_INT_LOCK_FREE", "2");
            def_obj(table, "__ATOMIC_LONG_LOCK_FREE", "2");
            def_obj(table, "__ATOMIC_LLONG_LOCK_FREE", "2");
            def_obj(table, "__ATOMIC_POINTER_LOCK_FREE", "2");
        }
        _ => {}
    }
}

fn def_target_os(table: &mut MacroTable, target: TargetSpec) {
    if target.is_linux() {
        def_obj(table, "__linux__", "1");
        def_obj(table, "__linux", "1");
        def_obj(table, "linux", "1");
        def_obj(table, "__gnu_linux__", "1");
        def_obj(table, "__unix__", "1");
        def_obj(table, "__unix", "1");
        def_obj(table, "unix", "1");
        def_obj(table, "__ELF__", "1");
    } else if target.is_apple() {
        def_obj(table, "__APPLE__", "1");
        def_obj(table, "__MACH__", "1");
        def_obj(table, "__unix__", "1");
        def_obj(
            table,
            "__ENVIRONMENT_MAC_OS_X_VERSION_MIN_REQUIRED__",
            "140000",
        );
        def_obj(table, "__BLOCKS__", "1");
    }
}

fn def_data_model(
    table: &mut MacroTable,
    target: TargetSpec,
    unsigned_char: bool,
    short_wchar: bool,
) {
    let is_lp64 = target.pointer_width == 8;
    let is_apple_lp64 = is_lp64 && target.is_apple();
    let int64_is_long = is_lp64 && !is_apple_lp64;
    let wchar_unsigned = short_wchar || (target.arch == "aarch64" && target.is_linux());
    let ptr_bytes = u32::from(target.pointer_width);
    let long_bytes = if is_lp64 { 8u32 } else { 4u32 };
    let ptr_bits = ptr_bytes * 8;
    let long_bits = long_bytes * 8;

    if is_lp64 {
        def_obj(table, "__LP64__", "1");
        def_obj(table, "_LP64", "1");
        def_obj(table, "__SIZEOF_INT128__", "16");
    }

    def_obj(table, "__ORDER_LITTLE_ENDIAN__", "1234");
    def_obj(table, "__ORDER_BIG_ENDIAN__", "4321");
    def_obj(table, "__ORDER_PDP_ENDIAN__", "3412");
    if target.endianness == "big" {
        def_obj(table, "__BYTE_ORDER__", "4321");
        def_obj(table, "__BIG_ENDIAN__", "1");
    } else {
        def_obj(table, "__BYTE_ORDER__", "1234");
        def_obj(table, "__LITTLE_ENDIAN__", "1");
    }

    def_obj(table, "__CHAR_BIT__", "8");
    def_obj(table, "__SIZEOF_SHORT__", "2");
    def_obj(table, "__SIZEOF_INT__", "4");
    def_obj(table, "__SIZEOF_LONG__", &long_bytes.to_string());
    def_obj(table, "__SIZEOF_LONG_LONG__", "8");
    def_obj(table, "__SIZEOF_POINTER__", &ptr_bytes.to_string());
    def_obj(table, "__SIZEOF_PTRDIFF_T__", &ptr_bytes.to_string());
    def_obj(table, "__SIZEOF_SIZE_T__", &ptr_bytes.to_string());
    def_obj(table, "__SIZEOF_FLOAT__", "4");
    def_obj(table, "__SIZEOF_DOUBLE__", "8");
    let ld_size = if target.arch == "x86_64"
        || target.arch == "wasm32"
        || (target.arch == "aarch64" && target.is_linux())
    {
        "16"
    } else {
        "8"
    };
    def_obj(table, "__SIZEOF_LONG_DOUBLE__", ld_size);
    def_obj(
        table,
        "__SIZEOF_WCHAR_T__",
        if short_wchar { "2" } else { "4" },
    );
    def_obj(table, "__SIZEOF_WINT_T__", "4");

    if unsigned_char || target.arch == "aarch64" {
        def_obj(table, "__CHAR_UNSIGNED__", "1");
    }

    // Standard integer limits & types required by glibc/musl/clang builtin headers.
    def_obj(table, "__SCHAR_MAX__", "127");
    def_obj(table, "__SHRT_MAX__", "32767");
    def_obj(table, "__INT_MAX__", "2147483647");
    def_obj(
        table,
        "__LONG_MAX__",
        if is_lp64 {
            "9223372036854775807L"
        } else {
            "2147483647L"
        },
    );
    def_obj(table, "__LONG_LONG_MAX__", "9223372036854775807LL");
    if wchar_unsigned {
        def_obj(table, "__WCHAR_UNSIGNED__", "1");
    }
    def_obj(
        table,
        "__WCHAR_MAX__",
        if short_wchar {
            "65535"
        } else if wchar_unsigned {
            "4294967295U"
        } else {
            "2147483647"
        },
    );
    def_obj(
        table,
        "__WCHAR_MIN__",
        if short_wchar {
            "0"
        } else if wchar_unsigned {
            "0U"
        } else {
            "(-2147483647 - 1)"
        },
    );
    def_obj(table, "__WINT_MAX__", "4294967295U");
    def_obj(table, "__WINT_MIN__", "0U");

    def_obj(table, "__INT8_TYPE__", "signed char");
    def_obj(table, "__INT16_TYPE__", "short");
    def_obj(table, "__INT32_TYPE__", "int");
    def_obj(
        table,
        "__INT64_TYPE__",
        if int64_is_long {
            "long int"
        } else {
            "long long int"
        },
    );
    def_obj(table, "__UINT8_TYPE__", "unsigned char");
    def_obj(table, "__UINT16_TYPE__", "unsigned short");
    def_obj(table, "__UINT32_TYPE__", "unsigned int");
    def_obj(
        table,
        "__UINT64_TYPE__",
        if int64_is_long {
            "long unsigned int"
        } else {
            "long long unsigned int"
        },
    );
    def_obj(table, "__INT8_MAX__", "127");
    def_obj(table, "__INT16_MAX__", "32767");
    def_obj(table, "__INT32_MAX__", "2147483647");
    def_obj(
        table,
        "__INT64_MAX__",
        if int64_is_long {
            "9223372036854775807L"
        } else {
            "9223372036854775807LL"
        },
    );
    def_obj(table, "__UINT8_MAX__", "255");
    def_obj(table, "__UINT16_MAX__", "65535");
    def_obj(table, "__UINT32_MAX__", "4294967295U");
    def_obj(
        table,
        "__UINT64_MAX__",
        if int64_is_long {
            "18446744073709551615UL"
        } else {
            "18446744073709551615ULL"
        },
    );
    def_obj(
        table,
        "__SIZE_TYPE__",
        if is_lp64 {
            "long unsigned int"
        } else {
            "unsigned int"
        },
    );
    def_obj(
        table,
        "__PTRDIFF_TYPE__",
        if is_lp64 { "long int" } else { "int" },
    );
    def_obj(
        table,
        "__INTPTR_TYPE__",
        if is_lp64 { "long int" } else { "int" },
    );
    def_obj(
        table,
        "__UINTPTR_TYPE__",
        if is_lp64 {
            "long unsigned int"
        } else {
            "unsigned int"
        },
    );
    def_obj(
        table,
        "__INTMAX_TYPE__",
        if is_lp64 { "long int" } else { "long long int" },
    );
    def_obj(
        table,
        "__UINTMAX_TYPE__",
        if is_lp64 {
            "long unsigned int"
        } else {
            "long long unsigned int"
        },
    );
    def_obj(
        table,
        "__WCHAR_TYPE__",
        if short_wchar {
            "unsigned short"
        } else if wchar_unsigned {
            "unsigned int"
        } else {
            "int"
        },
    );
    def_obj(table, "__WINT_TYPE__", "unsigned int");
    def_obj(table, "__CHAR16_TYPE__", "unsigned short");
    def_obj(table, "__CHAR32_TYPE__", "unsigned int");
    def_obj(table, "__SIG_ATOMIC_TYPE__", "int");

    def_obj(table, "__SIZE_WIDTH__", &ptr_bits.to_string());
    def_obj(table, "__PTRDIFF_WIDTH__", &ptr_bits.to_string());
    def_obj(table, "__INTPTR_WIDTH__", &ptr_bits.to_string());
    def_obj(table, "__UINTPTR_WIDTH__", &ptr_bits.to_string());
    def_obj(table, "__LONG_WIDTH__", &long_bits.to_string());
    def_obj(table, "__INT_WIDTH__", "32");
    def_obj(table, "__SHRT_WIDTH__", "16");
    def_obj(table, "__SCHAR_WIDTH__", "8");
    def_obj(table, "__LLONG_WIDTH__", "64");
    def_obj(table, "__INTMAX_WIDTH__", "64");
    def_obj(table, "__UINTMAX_WIDTH__", "64");
    def_obj(table, "__BITINT_MAXWIDTH__", "64");

    def_obj(
        table,
        "__SIZE_MAX__",
        if is_lp64 {
            "18446744073709551615UL"
        } else {
            "4294967295U"
        },
    );
    def_obj(
        table,
        "__PTRDIFF_MAX__",
        if is_lp64 {
            "9223372036854775807L"
        } else {
            "2147483647"
        },
    );
    def_obj(
        table,
        "__INTPTR_MAX__",
        if is_lp64 {
            "9223372036854775807L"
        } else {
            "2147483647"
        },
    );
    def_obj(
        table,
        "__UINTPTR_MAX__",
        if is_lp64 {
            "18446744073709551615UL"
        } else {
            "4294967295U"
        },
    );
    def_obj(
        table,
        "__INTMAX_MAX__",
        if is_lp64 {
            "9223372036854775807L"
        } else {
            "9223372036854775807LL"
        },
    );
    def_obj(
        table,
        "__UINTMAX_MAX__",
        if is_lp64 {
            "18446744073709551615UL"
        } else {
            "18446744073709551615ULL"
        },
    );

    // Literal suffix helpers used by `<stdint.h>`
    def_obj(table, "__INT8_C_SUFFIX__", "");
    def_obj(table, "__INT16_C_SUFFIX__", "");
    def_obj(table, "__INT32_C_SUFFIX__", "");
    def_obj(
        table,
        "__INT64_C_SUFFIX__",
        if int64_is_long { "L" } else { "LL" },
    );
    def_obj(table, "__UINT8_C_SUFFIX__", "");
    def_obj(table, "__UINT16_C_SUFFIX__", "");
    def_obj(table, "__UINT32_C_SUFFIX__", "U");
    def_obj(
        table,
        "__UINT64_C_SUFFIX__",
        if int64_is_long { "UL" } else { "ULL" },
    );

    def_obj(table, "__BIGGEST_ALIGNMENT__", "16");
    def_obj(table, "__FINITE_MATH_ONLY__", "0");
    def_obj(table, "__STDC_IEC_559__", "1");
    def_obj(table, "__STDC_UTF_16__", "1");
    def_obj(table, "__STDC_UTF_32__", "1");

    def_float_limits(table, target);
}

fn def_float_limits(table: &mut MacroTable, target: TargetSpec) {
    // IEEE-754 binary32 (`float`) — identical across x86_64, aarch64, wasm32.
    def_obj(table, "__FLT_RADIX__", "2");
    def_obj(table, "__FLT_MANT_DIG__", "24");
    def_obj(table, "__FLT_DIG__", "6");
    def_obj(table, "__FLT_DECIMAL_DIG__", "9");
    def_obj(table, "__FLT_MIN_EXP__", "(-125)");
    def_obj(table, "__FLT_MAX_EXP__", "128");
    def_obj(table, "__FLT_MIN_10_EXP__", "(-37)");
    def_obj(table, "__FLT_MAX_10_EXP__", "38");
    def_obj(table, "__FLT_EPSILON__", "1.19209290e-7F");
    def_obj(table, "__FLT_MIN__", "1.17549435e-38F");
    def_obj(table, "__FLT_MAX__", "3.40282347e+38F");
    def_obj(table, "__FLT_DENORM_MIN__", "1.40129846e-45F");
    def_obj(table, "__FLT_TRUE_MIN__", "1.40129846e-45F");
    def_obj(table, "__FLT_HAS_DENORM__", "1");
    def_obj(table, "__FLT_HAS_INFINITY__", "1");
    def_obj(table, "__FLT_HAS_QUIET_NAN__", "1");

    // IEEE-754 binary64 (`double`) — identical across x86_64, aarch64, wasm32.
    def_obj(table, "__DBL_MANT_DIG__", "53");
    def_obj(table, "__DBL_DIG__", "15");
    def_obj(table, "__DBL_DECIMAL_DIG__", "17");
    def_obj(table, "__DBL_MIN_EXP__", "(-1021)");
    def_obj(table, "__DBL_MAX_EXP__", "1024");
    def_obj(table, "__DBL_MIN_10_EXP__", "(-307)");
    def_obj(table, "__DBL_MAX_10_EXP__", "308");
    def_obj(table, "__DBL_EPSILON__", "2.2204460492503131e-16");
    def_obj(table, "__DBL_MIN__", "2.2250738585072014e-308");
    def_obj(table, "__DBL_MAX__", "1.7976931348623157e+308");
    def_obj(table, "__DBL_DENORM_MIN__", "4.9406564584124654e-324");
    def_obj(table, "__DBL_TRUE_MIN__", "4.9406564584124654e-324");
    def_obj(table, "__DBL_HAS_DENORM__", "1");
    def_obj(table, "__DBL_HAS_INFINITY__", "1");
    def_obj(table, "__DBL_HAS_QUIET_NAN__", "1");

    // Target-specific `long double` (cross-checked against clang 18.1.3).
    if target.arch == "x86_64" {
        // 80-bit x87 extended precision.
        def_obj(table, "__LDBL_MANT_DIG__", "64");
        def_obj(table, "__LDBL_DIG__", "18");
        def_obj(table, "__LDBL_DECIMAL_DIG__", "21");
        def_obj(table, "__LDBL_MIN_EXP__", "(-16381)");
        def_obj(table, "__LDBL_MAX_EXP__", "16384");
        def_obj(table, "__LDBL_MIN_10_EXP__", "(-4931)");
        def_obj(table, "__LDBL_MAX_10_EXP__", "4932");
        def_obj(table, "__LDBL_EPSILON__", "1.08420217248550443401e-19L");
        def_obj(table, "__LDBL_MIN__", "3.36210314311209350626e-4932L");
        def_obj(table, "__LDBL_MAX__", "1.18973149535723176502e+4932L");
        def_obj(
            table,
            "__LDBL_DENORM_MIN__",
            "3.64519953188247460253e-4951L",
        );
        def_obj(table, "__LDBL_TRUE_MIN__", "3.64519953188247460253e-4951L");
    } else if target.arch == "wasm32" || (target.arch == "aarch64" && target.is_linux()) {
        // IEEE-754 binary128 quad precision.
        def_obj(table, "__LDBL_MANT_DIG__", "113");
        def_obj(table, "__LDBL_DIG__", "33");
        def_obj(table, "__LDBL_DECIMAL_DIG__", "36");
        def_obj(table, "__LDBL_MIN_EXP__", "(-16381)");
        def_obj(table, "__LDBL_MAX_EXP__", "16384");
        def_obj(table, "__LDBL_MIN_10_EXP__", "(-4931)");
        def_obj(table, "__LDBL_MAX_10_EXP__", "4932");
        def_obj(
            table,
            "__LDBL_EPSILON__",
            "1.92592994438723585305597794258492732e-34L",
        );
        def_obj(
            table,
            "__LDBL_MIN__",
            "3.36210314311209350626267781732175260e-4932L",
        );
        def_obj(
            table,
            "__LDBL_MAX__",
            "1.18973149535723176508575932662800702e+4932L",
        );
        def_obj(
            table,
            "__LDBL_DENORM_MIN__",
            "6.47517511943802511092443895822764655e-4966L",
        );
        def_obj(
            table,
            "__LDBL_TRUE_MIN__",
            "6.47517511943802511092443895822764655e-4966L",
        );
    } else {
        // 64-bit `long double` (e.g. aarch64-apple-darwin).
        def_obj(table, "__LDBL_MANT_DIG__", "53");
        def_obj(table, "__LDBL_DIG__", "15");
        def_obj(table, "__LDBL_DECIMAL_DIG__", "17");
        def_obj(table, "__LDBL_MIN_EXP__", "(-1021)");
        def_obj(table, "__LDBL_MAX_EXP__", "1024");
        def_obj(table, "__LDBL_MIN_10_EXP__", "(-307)");
        def_obj(table, "__LDBL_MAX_10_EXP__", "308");
        def_obj(table, "__LDBL_EPSILON__", "2.2204460492503131e-16L");
        def_obj(table, "__LDBL_MIN__", "2.2250738585072014e-308L");
        def_obj(table, "__LDBL_MAX__", "1.7976931348623157e+308L");
        def_obj(table, "__LDBL_DENORM_MIN__", "4.9406564584124654e-324L");
        def_obj(table, "__LDBL_TRUE_MIN__", "4.9406564584124654e-324L");
    }
    def_obj(table, "__LDBL_HAS_DENORM__", "1");
    def_obj(table, "__LDBL_HAS_INFINITY__", "1");
    def_obj(table, "__LDBL_HAS_QUIET_NAN__", "1");
    def_obj(table, "__DECIMAL_DIG__", "__LDBL_DECIMAL_DIG__");
}

/// Installs target-, standard-, and flag-driven built-in macros into `table`.
pub fn install_predefined_macros(table: &mut MacroTable, config: &PreprocConfig) {
    def_obj(table, "__STDC__", "1");
    def_obj(
        table,
        "__STDC_VERSION__",
        &config.standard.stdc_version().to_string(),
    );
    def_obj(
        table,
        "__STDC_HOSTED__",
        if config.freestanding { "0" } else { "1" },
    );
    if config.opt_level > 0 {
        def_obj(table, "__OPTIMIZE__", "1");
    }

    if matches!(config.standard, CStandard::Gnu11 | CStandard::Gnu23) {
        def_obj(table, "__GNUC__", "13");
        def_obj(table, "__GNUC_MINOR__", "2");
        def_obj(table, "__GNUC_PATCHLEVEL__", "0");
        def_obj(table, "__GNUC_STDC_INLINE__", "1");
        def_obj(table, "__GCC_ASM_FLAG_OUTPUTS__", "1");
    } else {
        def_obj(table, "__STRICT_ANSI__", "1");
    }

    // Standard compatibility macros expected by system headers even in C11/C23 mode.
    def_obj(table, "__UTINY_COMPILER__", "1");
    def_obj(table, "__PRAGMA_REDEFINE_EXTNAME", "1");
    def_obj(table, "__REGISTER_PREFIX__", "");
    def_obj(
        table,
        "__USER_LABEL_PREFIX__",
        if config.target.is_apple() { "_" } else { "" },
    );
    def_obj(table, "__ATOMIC_RELAXED", "0");
    def_obj(table, "__ATOMIC_CONSUME", "1");
    def_obj(table, "__ATOMIC_ACQUIRE", "2");
    def_obj(table, "__ATOMIC_RELEASE", "3");
    def_obj(table, "__ATOMIC_ACQ_REL", "4");
    def_obj(table, "__ATOMIC_SEQ_CST", "5");
    for macro_name in [
        "__GCC_ATOMIC_BOOL_LOCK_FREE",
        "__GCC_ATOMIC_CHAR_LOCK_FREE",
        "__GCC_ATOMIC_CHAR16_T_LOCK_FREE",
        "__GCC_ATOMIC_CHAR32_T_LOCK_FREE",
        "__GCC_ATOMIC_WCHAR_T_LOCK_FREE",
        "__GCC_ATOMIC_SHORT_LOCK_FREE",
        "__GCC_ATOMIC_INT_LOCK_FREE",
        "__GCC_ATOMIC_LONG_LOCK_FREE",
        "__GCC_ATOMIC_LLONG_LOCK_FREE",
        "__GCC_ATOMIC_POINTER_LOCK_FREE",
    ] {
        def_obj(table, macro_name, "2");
    }

    def_target_arch(table, config.target);
    def_target_os(table, config.target);
    def_data_model(
        table,
        config.target,
        config.unsigned_char,
        config.short_wchar,
    );
}
