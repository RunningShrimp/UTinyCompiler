//! Deterministic virtual C++20/23 core STL headers and `.utlib` runtime archive (`SPEC-CPP-001`).

use std::collections::BTreeMap;
use std::sync::OnceLock;

use utiny_core::diagnostic::SourceSpan;
use utiny_core::numerics::{DATA_MODEL_VERSION, NUMERIC_SEMANTICS_VERSION, TYPE_RULES_VERSION};
use utiny_core::project::{CPP20_PROFILE, TARGET_VM64_V2};
use utiny_ir::v2::inst::{
    BlockIrV2, CastMode, CompareOpV2, FunctionIrV2, InstructionV2, IntOp, OverflowMode,
    StdlibBuiltinOp, TerminatorV2,
};
use utiny_ir::v2::module::{
    ExportFunc, LibraryArchive, ModuleIrV2, VerifiedLibraryArchive, verify_module_ir_v2,
};
use utiny_ir::v2::types::{Qualifiers, TypeId, TypeKind, TypeTable};

/// Returns `true` for explicitly excluded host-dependent C++ / POSIX / Win32 headers (`SPEC-CPP-001 §4`).
pub fn is_unsupported_host_cpp_header(name: &str) -> bool {
    matches!(
        name,
        "thread"
            | "mutex"
            | "shared_mutex"
            | "condition_variable"
            | "future"
            | "atomic"
            | "latch"
            | "barrier"
            | "semaphore"
            | "stop_token"
            | "fstream"
            | "filesystem"
            | "chrono"
            | "random"
            | "regex"
            | "unistd.h"
            | "fcntl.h"
            | "time.h"
            | "pthread.h"
            | "signal.h"
            | "sys/types.h"
            | "sys/stat.h"
            | "sys/socket.h"
            | "netinet/in.h"
            | "arpa/inet.h"
            | "windows.h"
    )
}

/// Deterministic offline virtual C++20/23 core STL headers.
pub fn virtual_cpp20_headers() -> BTreeMap<String, String> {
    let mut h = BTreeMap::new();

    h.insert(
        "<cstddef>".to_owned(),
        r#"#pragma once
typedef unsigned long size_t;
typedef long ptrdiff_t;
#ifndef NULL
#define NULL nullptr
#endif
namespace std {
    using size_t = unsigned long;
    using ptrdiff_t = long;
    using nullptr_t = decltype(nullptr);
}
"#
        .to_owned(),
    );
    h.insert(
        "<stddef.h>".to_owned(),
        "#pragma once\n#include <cstddef>\n".to_owned(),
    );

    h.insert(
        "<cstdint>".to_owned(),
        r#"#pragma once
typedef signed char int8_t;
typedef unsigned char uint8_t;
typedef short int16_t;
typedef unsigned short uint16_t;
typedef int int32_t;
typedef unsigned int uint32_t;
typedef long int64_t;
typedef unsigned long uint64_t;
typedef long intptr_t;
typedef unsigned long uintptr_t;
#define INT8_MIN (-128)
#define INT8_MAX 127
#define UINT8_MAX 255
#define INT16_MIN (-32768)
#define INT16_MAX 32767
#define UINT16_MAX 65535
#define INT32_MIN (-2147483647 - 1)
#define INT32_MAX 2147483647
#define UINT32_MAX 4294967295u
#define INT64_MIN (-9223372036854775807L - 1)
#define INT64_MAX 9223372036854775807L
#define UINT64_MAX 18446744073709551615UL
namespace std {
    using int8_t = signed char;
    using uint8_t = unsigned char;
    using int16_t = short;
    using uint16_t = unsigned short;
    using int32_t = int;
    using uint32_t = unsigned int;
    using int64_t = long;
    using uint64_t = unsigned long;
    using intptr_t = long;
    using uintptr_t = unsigned long;
}
"#
        .to_owned(),
    );
    h.insert(
        "<stdint.h>".to_owned(),
        "#pragma once\n#include <cstdint>\n".to_owned(),
    );

    h.insert(
        "<climits>".to_owned(),
        r#"#pragma once
#define CHAR_BIT 8
#define SCHAR_MIN (-128)
#define SCHAR_MAX 127
#define UCHAR_MAX 255
#define SHRT_MIN (-32768)
#define SHRT_MAX 32767
#define USHRT_MAX 65535
#define INT_MIN (-2147483647 - 1)
#define INT_MAX 2147483647
#define UINT_MAX 4294967295u
#define LONG_MIN (-9223372036854775807L - 1)
#define LONG_MAX 9223372036854775807L
#define ULONG_MAX 18446744073709551615UL
#define LLONG_MIN (-9223372036854775807LL - 1)
#define LLONG_MAX 9223372036854775807LL
#define ULLONG_MAX 18446744073709551615ULL
"#
        .to_owned(),
    );
    h.insert(
        "<limits.h>".to_owned(),
        "#pragma once\n#include <climits>\n".to_owned(),
    );

    h.insert(
        "<cfloat>".to_owned(),
        r#"#pragma once
#define FLT_RADIX 2
#define FLT_MANT_DIG 24
#define DBL_MANT_DIG 53
#define DBL_EPSILON 2.2204460492503131e-16
#define DBL_MAX 1.7976931348623157e+308
#define DBL_MIN 2.2250738585072014e-308
"#
        .to_owned(),
    );
    h.insert(
        "<float.h>".to_owned(),
        "#pragma once\n#include <cfloat>\n".to_owned(),
    );

    h.insert(
        "<limits>".to_owned(),
        r#"#pragma once
#include <climits>
#include <cfloat>
namespace std {
    template <typename T>
    struct numeric_limits {
        static constexpr T min() noexcept { return 0; }
        static constexpr T max() noexcept { return 0; }
        static constexpr T lowest() noexcept { return 0; }
    };
    template <>
    struct numeric_limits<int> {
        static constexpr int min() noexcept { return INT_MIN; }
        static constexpr int max() noexcept { return INT_MAX; }
        static constexpr int lowest() noexcept { return INT_MIN; }
    };
    template <>
    struct numeric_limits<long> {
        static constexpr long min() noexcept { return LONG_MIN; }
        static constexpr long max() noexcept { return LONG_MAX; }
        static constexpr long lowest() noexcept { return LONG_MIN; }
    };
    template <>
    struct numeric_limits<unsigned long> {
        static constexpr unsigned long min() noexcept { return 0UL; }
        static constexpr unsigned long max() noexcept { return ULONG_MAX; }
        static constexpr unsigned long lowest() noexcept { return 0UL; }
    };
    template <>
    struct numeric_limits<double> {
        static constexpr double min() noexcept { return DBL_MIN; }
        static constexpr double max() noexcept { return DBL_MAX; }
        static constexpr double lowest() noexcept { return -DBL_MAX; }
    };
}
"#
        .to_owned(),
    );

    h.insert(
        "<cassert>".to_owned(),
        r#"#pragma once
#ifndef assert
#define assert(expr) ((void)0)
#endif
"#
        .to_owned(),
    );
    h.insert(
        "<assert.h>".to_owned(),
        "#pragma once\n#include <cassert>\n".to_owned(),
    );

    h.insert(
        "<cctype>".to_owned(),
        r#"#pragma once
extern "C" {
    int isdigit(int c);
    int isalpha(int c);
    int isalnum(int c);
    int isspace(int c);
    int isxdigit(int c);
    int tolower(int c);
    int toupper(int c);
}
namespace std {
    inline int isdigit(int c) { return ::isdigit(c); }
    inline int isalpha(int c) { return ::isalpha(c); }
    inline int isalnum(int c) { return ::isalnum(c); }
    inline int isspace(int c) { return ::isspace(c); }
    inline int isxdigit(int c) { return ::isxdigit(c); }
    inline int tolower(int c) { return ::tolower(c); }
    inline int toupper(int c) { return ::toupper(c); }
}
"#
        .to_owned(),
    );
    h.insert(
        "<ctype.h>".to_owned(),
        "#pragma once\n#include <cctype>\n".to_owned(),
    );

    h.insert(
        "<cstring>".to_owned(),
        r#"#pragma once
#include <cstddef>
extern "C" {
    void* memcpy(void* dst, const void* src, size_t n);
    void* memmove(void* dst, const void* src, size_t n);
    void* memset(void* dst, int c, size_t n);
    int memcmp(const void* a, const void* b, size_t n);
    size_t strlen(const char* s);
    int strcmp(const char* a, const char* b);
    int strncmp(const char* a, const char* b, size_t n);
}
namespace std {
    inline void* memcpy(void* dst, const void* src, size_t n) { return ::memcpy(dst, src, n); }
    inline void* memmove(void* dst, const void* src, size_t n) { return ::memmove(dst, src, n); }
    inline void* memset(void* dst, int c, size_t n) { return ::memset(dst, c, n); }
    inline int memcmp(const void* a, const void* b, size_t n) { return ::memcmp(a, b, n); }
    inline size_t strlen(const char* s) { return ::strlen(s); }
    inline int strcmp(const char* a, const char* b) { return ::strcmp(a, b); }
    inline int strncmp(const char* a, const char* b, size_t n) { return ::strncmp(a, b, n); }
}
"#
        .to_owned(),
    );
    h.insert(
        "<string.h>".to_owned(),
        "#pragma once\n#include <cstring>\n".to_owned(),
    );

    h.insert(
        "<cstdlib>".to_owned(),
        r#"#pragma once
#include <cstddef>
extern "C" {
    void* malloc(size_t size);
    void* calloc(size_t count, size_t size);
    void* realloc(void* ptr, size_t size);
    void free(void* ptr);
    int abs(int x);
    long labs(long x);
}
namespace std {
    inline void* malloc(size_t size) { return ::malloc(size); }
    inline void* calloc(size_t count, size_t size) { return ::calloc(count, size); }
    inline void* realloc(void* ptr, size_t size) { return ::realloc(ptr, size); }
    inline void free(void* ptr) { ::free(ptr); }
    inline int abs(int x) { return x < 0 ? -x : x; }
    inline long abs(long x) { return x < 0 ? -x : x; }
}
"#
        .to_owned(),
    );
    h.insert(
        "<stdlib.h>".to_owned(),
        "#pragma once\n#include <cstdlib>\n".to_owned(),
    );

    h.insert(
        "<cstdio>".to_owned(),
        r#"#pragma once
#include <cstddef>
extern "C" {
    int putchar(int c);
}
namespace std {
    inline int putchar(int c) { return ::putchar(c); }
}
"#
        .to_owned(),
    );
    h.insert(
        "<stdio.h>".to_owned(),
        "#pragma once\n#include <cstdio>\n".to_owned(),
    );

    h.insert(
        "<cmath>".to_owned(),
        r#"#pragma once
#ifndef INFINITY
#define INFINITY (1.0 / 0.0)
#endif
#ifndef NAN
#define NAN (0.0 / 0.0)
#endif
extern "C" {
    double __utiny_cpp_sqrt(double x);
    double __utiny_cpp_floor(double x);
    double __utiny_cpp_ceil(double x);
    double __utiny_cpp_fabs(double x);
    double __utiny_cpp_pow(double x, double y);
    double __utiny_cpp_fmod(double x, double y);
    double __utiny_cpp_sin(double x);
    double __utiny_cpp_cos(double x);
    double __utiny_cpp_tan(double x);
    double __utiny_cpp_atan2(double y, double x);
    double __utiny_cpp_log(double x);
    double __utiny_cpp_exp(double x);
    double __utiny_cpp_round(double x);
    double __utiny_cpp_trunc(double x);
    int __utiny_cpp_isnan(double x);
    int __utiny_cpp_isinf(double x);
}
inline double sqrt(double x) { return __utiny_cpp_sqrt(x); }
inline double floor(double x) { return __utiny_cpp_floor(x); }
inline double ceil(double x) { return __utiny_cpp_ceil(x); }
inline double fabs(double x) { return __utiny_cpp_fabs(x); }
inline double pow(double x, double y) { return __utiny_cpp_pow(x, y); }
inline double fmod(double x, double y) { return __utiny_cpp_fmod(x, y); }
inline double sin(double x) { return __utiny_cpp_sin(x); }
inline double cos(double x) { return __utiny_cpp_cos(x); }
inline double tan(double x) { return __utiny_cpp_tan(x); }
inline double atan2(double y, double x) { return __utiny_cpp_atan2(y, x); }
inline double log(double x) { return __utiny_cpp_log(x); }
inline double exp(double x) { return __utiny_cpp_exp(x); }
inline double round(double x) { return __utiny_cpp_round(x); }
inline double trunc(double x) { return __utiny_cpp_trunc(x); }
namespace std {
    inline double sqrt(double x) { return ::__utiny_cpp_sqrt(x); }
    inline double floor(double x) { return ::__utiny_cpp_floor(x); }
    inline double ceil(double x) { return ::__utiny_cpp_ceil(x); }
    inline double fabs(double x) { return ::__utiny_cpp_fabs(x); }
    inline double abs(double x) { return ::__utiny_cpp_fabs(x); }
    inline int abs(int x) { return x < 0 ? -x : x; }
    inline long abs(long x) { return x < 0 ? -x : x; }
    inline double pow(double x, double y) { return ::__utiny_cpp_pow(x, y); }
    inline double fmod(double x, double y) { return ::__utiny_cpp_fmod(x, y); }
    inline double sin(double x) { return ::__utiny_cpp_sin(x); }
    inline double cos(double x) { return ::__utiny_cpp_cos(x); }
    inline double tan(double x) { return ::__utiny_cpp_tan(x); }
    inline double atan2(double y, double x) { return ::__utiny_cpp_atan2(y, x); }
    inline double log(double x) { return ::__utiny_cpp_log(x); }
    inline double exp(double x) { return ::__utiny_cpp_exp(x); }
    inline double round(double x) { return ::__utiny_cpp_round(x); }
    inline double trunc(double x) { return ::__utiny_cpp_trunc(x); }
    inline bool isnan(double x) { return ::__utiny_cpp_isnan(x) != 0; }
    inline bool isinf(double x) { return ::__utiny_cpp_isinf(x) != 0; }
}
"#
        .to_owned(),
    );
    h.insert(
        "<math.h>".to_owned(),
        "#pragma once\n#include <cmath>\n".to_owned(),
    );

    h.insert(
        "<initializer_list>".to_owned(),
        r#"#pragma once
#include <cstddef>
"#
        .to_owned(),
    );

    h.insert(
        "<type_traits>".to_owned(),
        r#"#pragma once
namespace std {
    struct true_type { static constexpr bool value = true; };
    struct false_type { static constexpr bool value = false; };
    template <typename T, typename U>
    struct is_same { static constexpr bool value = false; };
    template <typename T>
    struct is_same<T, T> { static constexpr bool value = true; };
    template <typename T>
    struct is_pointer { static constexpr bool value = false; };
    template <typename T>
    struct is_pointer<T*> { static constexpr bool value = true; };
}
"#
        .to_owned(),
    );

    h.insert(
        "<utility>".to_owned(),
        r#"#pragma once
#include <cstddef>
"#
        .to_owned(),
    );

    h.insert(
        "<string>".to_owned(),
        r#"#pragma once
#include <cstddef>
#include <utility>
"#
        .to_owned(),
    );

    h.insert(
        "<string_view>".to_owned(),
        r#"#pragma once
#include <cstddef>
#include <string>
"#
        .to_owned(),
    );

    h.insert(
        "<vector>".to_owned(),
        r#"#pragma once
#include <cstddef>
#include <initializer_list>
#include <utility>
"#
        .to_owned(),
    );

    h.insert(
        "<array>".to_owned(),
        r#"#pragma once
#include <cstddef>
"#
        .to_owned(),
    );

    h.insert(
        "<map>".to_owned(),
        r#"#pragma once
#include <cstddef>
#include <utility>
"#
        .to_owned(),
    );

    h.insert(
        "<unordered_map>".to_owned(),
        r#"#pragma once
#include <cstddef>
#include <utility>
"#
        .to_owned(),
    );

    h.insert(
        "<set>".to_owned(),
        r#"#pragma once
#include <cstddef>
"#
        .to_owned(),
    );

    h.insert(
        "<unordered_set>".to_owned(),
        r#"#pragma once
#include <cstddef>
"#
        .to_owned(),
    );

    h.insert(
        "<memory>".to_owned(),
        r#"#pragma once
#include <cstddef>
#include <utility>
"#
        .to_owned(),
    );

    h.insert(
        "<optional>".to_owned(),
        r#"#pragma once
#include <utility>
"#
        .to_owned(),
    );

    h.insert(
        "<algorithm>".to_owned(),
        r#"#pragma once
#include <cstddef>
#include <utility>
"#
        .to_owned(),
    );

    h.insert(
        "<numeric>".to_owned(),
        r#"#pragma once
#include <cstddef>
"#
        .to_owned(),
    );

    h.insert(
        "<iterator>".to_owned(),
        r#"#pragma once
#include <cstddef>
"#
        .to_owned(),
    );

    h.insert(
        "<functional>".to_owned(),
        r#"#pragma once
#include <utility>
"#
        .to_owned(),
    );

    h.insert(
        "<tuple>".to_owned(),
        r#"#pragma once
#include <utility>
"#
        .to_owned(),
    );

    h.insert(
        "<iostream>".to_owned(),
        r#"#pragma once
#include <string>
"#
        .to_owned(),
    );

    h.insert(
        "<sstream>".to_owned(),
        r#"#pragma once
#include <string>
"#
        .to_owned(),
    );

    h.insert(
        "<ostream>".to_owned(),
        "#pragma once\n#include <iostream>\n".to_owned(),
    );
    h.insert(
        "<istream>".to_owned(),
        "#pragma once\n#include <iostream>\n".to_owned(),
    );
    h.insert(
        "<iomanip>".to_owned(),
        "#pragma once\n#include <iostream>\n".to_owned(),
    );

    h.insert(
        "<stdexcept>".to_owned(),
        r#"#pragma once
#include <string>
namespace std {
    class exception {
    public:
        exception() noexcept = default;
        virtual ~exception() = default;
        virtual const char* what() const noexcept { return "std::exception"; }
    };

    class logic_error : public exception {
        std::string msg;
    public:
        explicit logic_error(const std::string& s) : msg(s) {}
        explicit logic_error(const char* s) : msg(s) {}
        const char* what() const noexcept override { return msg.c_str(); }
    };

    class invalid_argument : public logic_error {
    public:
        explicit invalid_argument(const std::string& s) : logic_error(s) {}
        explicit invalid_argument(const char* s) : logic_error(s) {}
    };

    class out_of_range : public logic_error {
    public:
        explicit out_of_range(const std::string& s) : logic_error(s) {}
        explicit out_of_range(const char* s) : logic_error(s) {}
    };

    class length_error : public logic_error {
    public:
        explicit length_error(const std::string& s) : logic_error(s) {}
        explicit length_error(const char* s) : logic_error(s) {}
    };

    class domain_error : public logic_error {
    public:
        explicit domain_error(const std::string& s) : logic_error(s) {}
        explicit domain_error(const char* s) : logic_error(s) {}
    };

    class runtime_error : public exception {
        std::string msg;
    public:
        explicit runtime_error(const std::string& s) : msg(s) {}
        explicit runtime_error(const char* s) : msg(s) {}
        const char* what() const noexcept override { return msg.c_str(); }
    };

    class overflow_error : public runtime_error {
    public:
        explicit overflow_error(const std::string& s) : runtime_error(s) {}
        explicit overflow_error(const char* s) : runtime_error(s) {}
    };

    class underflow_error : public runtime_error {
    public:
        explicit underflow_error(const std::string& s) : runtime_error(s) {}
        explicit underflow_error(const char* s) : runtime_error(s) {}
    };

    class range_error : public runtime_error {
    public:
        explicit range_error(const std::string& s) : runtime_error(s) {}
        explicit range_error(const char* s) : runtime_error(s) {}
    };
}
"#
        .to_owned(),
    );

    h.insert(
        "<exception>".to_owned(),
        "#pragma once\n#include <stdexcept>\n".to_owned(),
    );

    h
}

fn build_cpp20_builtins_module() -> ModuleIrV2 {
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

    macro_rules! add_simple {
        ($name:expr, $params:expr, $results:expr, $insts:expr $(,)?) => {{
            let params: Vec<TypeId> = $params;
            let results: Vec<TypeId> = $results;
            let idx = functions.len();
            let ret_cnt = results.len();
            functions.push(FunctionIrV2 {
                name: $name.to_owned(),
                params: params.clone(),
                results: results.clone(),
                entry: 0,
                blocks: vec![BlockIrV2 {
                    instructions: $insts,
                    terminator: TerminatorV2::Return { count: ret_cnt },
                }],
            });
            exports.push(ExportFunc {
                symbol: $name.to_owned(),
                local_fn_idx: idx,
                params,
                results,
                is_public: true,
            });
        }};
    }

    macro_rules! add_blocks {
        ($name:expr, $params:expr, $results:expr, $blocks:expr $(,)?) => {{
            let params: Vec<TypeId> = $params;
            let results: Vec<TypeId> = $results;
            let idx = functions.len();
            functions.push(FunctionIrV2 {
                name: $name.to_owned(),
                params: params.clone(),
                results: results.clone(),
                entry: 0,
                blocks: $blocks,
            });
            exports.push(ExportFunc {
                symbol: $name.to_owned(),
                local_fn_idx: idx,
                params,
                results,
                is_public: true,
            });
        }};
    }

    // 1. IO builtins
    add_simple!(
        "__utiny_cpp_write_stdout_str",
        vec![str_id],
        vec![i64_id],
        vec![
            InstructionV2::LoadLocal(0),
            InstructionV2::BuiltinAt {
                op: StdlibBuiltinOp::WriteStdoutStr,
                aux_ty: None,
                source: span.clone(),
            },
        ],
    );
    add_simple!(
        "__utiny_cpp_write_stderr_str",
        vec![str_id],
        vec![i64_id],
        vec![
            InstructionV2::LoadLocal(0),
            InstructionV2::BuiltinAt {
                op: StdlibBuiltinOp::WriteStderrStr,
                aux_ty: None,
                source: span.clone(),
            },
        ],
    );
    add_simple!(
        "putchar",
        vec![i32_id],
        vec![i32_id],
        vec![
            InstructionV2::LoadLocal(0),
            InstructionV2::BuiltinAt {
                op: StdlibBuiltinOp::WriteStdoutByte,
                aux_ty: None,
                source: span.clone(),
            },
        ],
    );

    // 2. Formatting & parsing builtins
    add_simple!(
        "__utiny_cpp_format_i64",
        vec![i64_id],
        vec![str_id],
        vec![
            InstructionV2::LoadLocal(0),
            InstructionV2::BuiltinAt {
                op: StdlibBuiltinOp::FormatI64,
                aux_ty: None,
                source: span.clone(),
            },
        ],
    );
    add_simple!(
        "__utiny_cpp_format_u64",
        vec![u64_id],
        vec![str_id],
        vec![
            InstructionV2::LoadLocal(0),
            InstructionV2::BuiltinAt {
                op: StdlibBuiltinOp::FormatU64,
                aux_ty: None,
                source: span.clone(),
            },
        ],
    );
    add_simple!(
        "__utiny_cpp_format_f64",
        vec![f64_id],
        vec![str_id],
        vec![
            InstructionV2::LoadLocal(0),
            InstructionV2::BuiltinAt {
                op: StdlibBuiltinOp::FormatF64,
                aux_ty: None,
                source: span.clone(),
            },
        ],
    );
    add_simple!(
        "__utiny_cpp_parse_i64",
        vec![str_id],
        vec![i64_id, bool_id],
        vec![
            InstructionV2::LoadLocal(0),
            InstructionV2::BuiltinAt {
                op: StdlibBuiltinOp::ParseI64,
                aux_ty: None,
                source: span.clone(),
            },
        ],
    );
    add_simple!(
        "__utiny_cpp_parse_f64",
        vec![str_id],
        vec![f64_id, bool_id],
        vec![
            InstructionV2::LoadLocal(0),
            InstructionV2::BuiltinAt {
                op: StdlibBuiltinOp::ParseF64,
                aux_ty: None,
                source: span.clone(),
            },
        ],
    );

    // 3. Math builtins
    for (name, op) in [
        ("__utiny_cpp_sqrt", StdlibBuiltinOp::MathSqrt),
        ("__utiny_cpp_floor", StdlibBuiltinOp::MathFloor),
        ("__utiny_cpp_ceil", StdlibBuiltinOp::MathCeil),
        ("__utiny_cpp_fabs", StdlibBuiltinOp::MathFabs),
        ("__utiny_cpp_sin", StdlibBuiltinOp::MathSin),
        ("__utiny_cpp_cos", StdlibBuiltinOp::MathCos),
        ("__utiny_cpp_tan", StdlibBuiltinOp::MathTan),
        ("__utiny_cpp_log", StdlibBuiltinOp::MathLog),
        ("__utiny_cpp_exp", StdlibBuiltinOp::MathExp),
        ("__utiny_cpp_round", StdlibBuiltinOp::MathRound),
        ("__utiny_cpp_trunc", StdlibBuiltinOp::MathTrunc),
    ] {
        add_simple!(
            name,
            vec![f64_id],
            vec![f64_id],
            vec![
                InstructionV2::LoadLocal(0),
                InstructionV2::BuiltinAt {
                    op,
                    aux_ty: None,
                    source: span.clone(),
                },
            ],
        );
    }
    for (name, op) in [
        ("__utiny_cpp_pow", StdlibBuiltinOp::MathPow),
        ("__utiny_cpp_fmod", StdlibBuiltinOp::MathFmod),
        ("__utiny_cpp_atan2", StdlibBuiltinOp::MathAtan2),
    ] {
        add_simple!(
            name,
            vec![f64_id, f64_id],
            vec![f64_id],
            vec![
                InstructionV2::LoadLocal(0),
                InstructionV2::LoadLocal(1),
                InstructionV2::BuiltinAt {
                    op,
                    aux_ty: None,
                    source: span.clone(),
                },
            ],
        );
    }
    add_simple!(
        "__utiny_cpp_isnan",
        vec![f64_id],
        vec![i32_id],
        vec![
            InstructionV2::LoadLocal(0),
            InstructionV2::LoadLocal(0),
            InstructionV2::CompareAt {
                ty: f64_id,
                op: CompareOpV2::Ne,
                source: span.clone(),
            },
            InstructionV2::CastAt {
                from: bool_id,
                to: i32_id,
                mode: CastMode::BoolToInt,
                source: span.clone(),
            },
        ],
    );
    add_simple!(
        "__utiny_cpp_isinf",
        vec![f64_id],
        vec![i32_id],
        vec![
            InstructionV2::LoadLocal(0),
            InstructionV2::BuiltinAt {
                op: StdlibBuiltinOp::MathFabs,
                aux_ty: None,
                source: span.clone(),
            },
            InstructionV2::ConstFloat {
                ty: f64_id,
                bits: f64::MAX.to_bits(),
            },
            InstructionV2::CompareAt {
                ty: f64_id,
                op: CompareOpV2::Gt,
                source: span.clone(),
            },
            InstructionV2::CastAt {
                from: bool_id,
                to: i32_id,
                mode: CastMode::BoolToInt,
                source: span.clone(),
            },
        ],
    );

    // 4. Memory builtins (malloc, calloc, realloc, free, memcpy, memmove)
    add_simple!(
        "malloc",
        vec![u64_id],
        vec![void_ptr],
        vec![
            InstructionV2::LoadLocal(0),
            InstructionV2::BuiltinAt {
                op: StdlibBuiltinOp::AllocBytes,
                aux_ty: Some(void_ptr),
                source: span.clone(),
            },
        ],
    );
    add_simple!(
        "calloc",
        vec![u64_id, u64_id],
        vec![void_ptr],
        vec![
            InstructionV2::LoadLocal(0),
            InstructionV2::LoadLocal(1),
            InstructionV2::IntOpAt {
                ty: u64_id,
                op: IntOp::Mul,
                overflow: OverflowMode::UnsignedWrap,
                source: span.clone(),
            },
            InstructionV2::BuiltinAt {
                op: StdlibBuiltinOp::AllocBytes,
                aux_ty: Some(void_ptr),
                source: span.clone(),
            },
        ],
    );
    add_simple!(
        "realloc",
        vec![void_ptr, u64_id],
        vec![void_ptr],
        vec![
            InstructionV2::LoadLocal(0),
            InstructionV2::LoadLocal(1),
            InstructionV2::BuiltinAt {
                op: StdlibBuiltinOp::ReallocBytes,
                aux_ty: Some(void_ptr),
                source: span.clone(),
            },
        ],
    );
    add_simple!(
        "free",
        vec![void_ptr],
        Vec::new(),
        vec![
            InstructionV2::LoadLocal(0),
            InstructionV2::BuiltinAt {
                op: StdlibBuiltinOp::FreeBytes,
                aux_ty: Some(void_ptr),
                source: span.clone(),
            },
        ],
    );
    for name in ["memcpy", "memmove"] {
        add_simple!(
            name,
            vec![void_ptr, const_void_ptr, u64_id],
            vec![void_ptr],
            vec![
                InstructionV2::LoadLocal(0),
                InstructionV2::LoadLocal(1),
                InstructionV2::LoadLocal(2),
                InstructionV2::BuiltinAt {
                    op: StdlibBuiltinOp::MemCopy,
                    aux_ty: Some(void_ptr),
                    source: span.clone(),
                },
            ],
        );
    }

    // 5. memset(void* dst, int c, u64 n) -> void*
    add_blocks!(
        "memset",
        vec![void_ptr, i32_id, u64_id],
        vec![void_ptr],
        vec![
            BlockIrV2 {
                instructions: vec![
                    InstructionV2::Local(3, u8_ptr),
                    InstructionV2::Local(4, u8_id),
                    InstructionV2::Local(5, u64_id),
                    InstructionV2::LoadLocal(0),
                    InstructionV2::CastAt {
                        from: void_ptr,
                        to: u8_ptr,
                        mode: CastMode::PtrToPtr,
                        source: span.clone(),
                    },
                    InstructionV2::StoreLocal(3),
                    InstructionV2::LoadLocal(1),
                    InstructionV2::CastAt {
                        from: i32_id,
                        to: u8_id,
                        mode: CastMode::IntToInt,
                        source: span.clone(),
                    },
                    InstructionV2::StoreLocal(4),
                    InstructionV2::ConstInt {
                        ty: u64_id,
                        bits: 0
                    },
                    InstructionV2::StoreLocal(5),
                ],
                terminator: TerminatorV2::Jump { target: 1 },
            },
            BlockIrV2 {
                instructions: vec![
                    InstructionV2::LoadLocal(5),
                    InstructionV2::LoadLocal(2),
                    InstructionV2::CompareAt {
                        ty: u64_id,
                        op: CompareOpV2::Lt,
                        source: span.clone(),
                    },
                ],
                terminator: TerminatorV2::Branch {
                    if_true: 2,
                    if_false: 3,
                },
            },
            BlockIrV2 {
                instructions: vec![
                    InstructionV2::LoadLocal(3),
                    InstructionV2::LoadLocal(5),
                    InstructionV2::PtrAddAt {
                        ptr_ty: u8_ptr,
                        source: span.clone(),
                    },
                    InstructionV2::LoadLocal(4),
                    InstructionV2::StorePtrAt {
                        ptr_ty: u8_ptr,
                        volatile: false,
                        atomic: false,
                        source: span.clone(),
                    },
                    InstructionV2::LoadLocal(5),
                    InstructionV2::ConstInt {
                        ty: u64_id,
                        bits: 1
                    },
                    InstructionV2::IntOpAt {
                        ty: u64_id,
                        op: IntOp::Add,
                        overflow: OverflowMode::UnsignedWrap,
                        source: span.clone(),
                    },
                    InstructionV2::StoreLocal(5),
                ],
                terminator: TerminatorV2::Jump { target: 1 },
            },
            BlockIrV2 {
                instructions: vec![InstructionV2::LoadLocal(0)],
                terminator: TerminatorV2::Return { count: 1 },
            },
        ],
    );

    // 6. memcmp(const void* a, const void* b, u64 n) -> i32
    add_blocks!(
        "memcmp",
        vec![const_void_ptr, const_void_ptr, u64_id],
        vec![i32_id],
        vec![
            BlockIrV2 {
                instructions: vec![
                    InstructionV2::Local(3, const_u8_ptr),
                    InstructionV2::Local(4, const_u8_ptr),
                    InstructionV2::Local(5, u64_id),
                    InstructionV2::Local(6, i32_id),
                    InstructionV2::Local(7, i32_id),
                    InstructionV2::LoadLocal(0),
                    InstructionV2::CastAt {
                        from: const_void_ptr,
                        to: const_u8_ptr,
                        mode: CastMode::PtrToPtr,
                        source: span.clone(),
                    },
                    InstructionV2::StoreLocal(3),
                    InstructionV2::LoadLocal(1),
                    InstructionV2::CastAt {
                        from: const_void_ptr,
                        to: const_u8_ptr,
                        mode: CastMode::PtrToPtr,
                        source: span.clone(),
                    },
                    InstructionV2::StoreLocal(4),
                    InstructionV2::ConstInt {
                        ty: u64_id,
                        bits: 0
                    },
                    InstructionV2::StoreLocal(5),
                ],
                terminator: TerminatorV2::Jump { target: 1 },
            },
            BlockIrV2 {
                instructions: vec![
                    InstructionV2::LoadLocal(5),
                    InstructionV2::LoadLocal(2),
                    InstructionV2::CompareAt {
                        ty: u64_id,
                        op: CompareOpV2::Lt,
                        source: span.clone(),
                    },
                ],
                terminator: TerminatorV2::Branch {
                    if_true: 2,
                    if_false: 5,
                },
            },
            BlockIrV2 {
                instructions: vec![
                    InstructionV2::LoadLocal(3),
                    InstructionV2::LoadLocal(5),
                    InstructionV2::PtrAddAt {
                        ptr_ty: const_u8_ptr,
                        source: span.clone(),
                    },
                    InstructionV2::LoadPtrAt {
                        ptr_ty: const_u8_ptr,
                        volatile: false,
                        atomic: false,
                        source: span.clone(),
                    },
                    InstructionV2::CastAt {
                        from: u8_id,
                        to: i32_id,
                        mode: CastMode::IntToInt,
                        source: span.clone(),
                    },
                    InstructionV2::StoreLocal(6),
                    InstructionV2::LoadLocal(4),
                    InstructionV2::LoadLocal(5),
                    InstructionV2::PtrAddAt {
                        ptr_ty: const_u8_ptr,
                        source: span.clone(),
                    },
                    InstructionV2::LoadPtrAt {
                        ptr_ty: const_u8_ptr,
                        volatile: false,
                        atomic: false,
                        source: span.clone(),
                    },
                    InstructionV2::CastAt {
                        from: u8_id,
                        to: i32_id,
                        mode: CastMode::IntToInt,
                        source: span.clone(),
                    },
                    InstructionV2::StoreLocal(7),
                    InstructionV2::LoadLocal(6),
                    InstructionV2::LoadLocal(7),
                    InstructionV2::CompareAt {
                        ty: i32_id,
                        op: CompareOpV2::Ne,
                        source: span.clone(),
                    },
                ],
                terminator: TerminatorV2::Branch {
                    if_true: 3,
                    if_false: 4,
                },
            },
            BlockIrV2 {
                instructions: vec![
                    InstructionV2::LoadLocal(6),
                    InstructionV2::LoadLocal(7),
                    InstructionV2::IntOpAt {
                        ty: i32_id,
                        op: IntOp::Sub,
                        overflow: OverflowMode::Wrapping,
                        source: span.clone(),
                    },
                ],
                terminator: TerminatorV2::Return { count: 1 },
            },
            BlockIrV2 {
                instructions: vec![
                    InstructionV2::LoadLocal(5),
                    InstructionV2::ConstInt {
                        ty: u64_id,
                        bits: 1
                    },
                    InstructionV2::IntOpAt {
                        ty: u64_id,
                        op: IntOp::Add,
                        overflow: OverflowMode::UnsignedWrap,
                        source: span.clone(),
                    },
                    InstructionV2::StoreLocal(5),
                ],
                terminator: TerminatorV2::Jump { target: 1 },
            },
            BlockIrV2 {
                instructions: vec![InstructionV2::ConstInt {
                    ty: i32_id,
                    bits: 0
                }],
                terminator: TerminatorV2::Return { count: 1 },
            },
        ],
    );

    // 7. strlen(const char* s) -> u64
    add_blocks!(
        "strlen",
        vec![const_char_ptr],
        vec![u64_id],
        vec![
            BlockIrV2 {
                instructions: vec![
                    InstructionV2::Local(1, u64_id),
                    InstructionV2::ConstInt {
                        ty: u64_id,
                        bits: 0
                    },
                    InstructionV2::StoreLocal(1),
                ],
                terminator: TerminatorV2::Jump { target: 1 },
            },
            BlockIrV2 {
                instructions: vec![
                    InstructionV2::LoadLocal(0),
                    InstructionV2::LoadLocal(1),
                    InstructionV2::PtrAddAt {
                        ptr_ty: const_char_ptr,
                        source: span.clone(),
                    },
                    InstructionV2::LoadPtrAt {
                        ptr_ty: const_char_ptr,
                        volatile: false,
                        atomic: false,
                        source: span.clone(),
                    },
                    InstructionV2::ConstInt { ty: i8_id, bits: 0 },
                    InstructionV2::CompareAt {
                        ty: i8_id,
                        op: CompareOpV2::Ne,
                        source: span.clone(),
                    },
                ],
                terminator: TerminatorV2::Branch {
                    if_true: 2,
                    if_false: 3,
                },
            },
            BlockIrV2 {
                instructions: vec![
                    InstructionV2::LoadLocal(1),
                    InstructionV2::ConstInt {
                        ty: u64_id,
                        bits: 1
                    },
                    InstructionV2::IntOpAt {
                        ty: u64_id,
                        op: IntOp::Add,
                        overflow: OverflowMode::UnsignedWrap,
                        source: span.clone(),
                    },
                    InstructionV2::StoreLocal(1),
                ],
                terminator: TerminatorV2::Jump { target: 1 },
            },
            BlockIrV2 {
                instructions: vec![InstructionV2::LoadLocal(1)],
                terminator: TerminatorV2::Return { count: 1 },
            },
        ],
    );

    // 8. strcmp(const char* a, const char* b) -> i32
    add_blocks!(
        "strcmp",
        vec![const_char_ptr, const_char_ptr],
        vec![i32_id],
        vec![
            BlockIrV2 {
                instructions: vec![
                    InstructionV2::Local(2, u64_id),
                    InstructionV2::Local(3, u8_id),
                    InstructionV2::Local(4, u8_id),
                    InstructionV2::ConstInt {
                        ty: u64_id,
                        bits: 0
                    },
                    InstructionV2::StoreLocal(2),
                ],
                terminator: TerminatorV2::Jump { target: 1 },
            },
            BlockIrV2 {
                instructions: vec![
                    InstructionV2::LoadLocal(0),
                    InstructionV2::LoadLocal(2),
                    InstructionV2::PtrAddAt {
                        ptr_ty: const_char_ptr,
                        source: span.clone(),
                    },
                    InstructionV2::LoadPtrAt {
                        ptr_ty: const_char_ptr,
                        volatile: false,
                        atomic: false,
                        source: span.clone(),
                    },
                    InstructionV2::CastAt {
                        from: i8_id,
                        to: u8_id,
                        mode: CastMode::IntToInt,
                        source: span.clone(),
                    },
                    InstructionV2::StoreLocal(3),
                    InstructionV2::LoadLocal(1),
                    InstructionV2::LoadLocal(2),
                    InstructionV2::PtrAddAt {
                        ptr_ty: const_char_ptr,
                        source: span.clone(),
                    },
                    InstructionV2::LoadPtrAt {
                        ptr_ty: const_char_ptr,
                        volatile: false,
                        atomic: false,
                        source: span.clone(),
                    },
                    InstructionV2::CastAt {
                        from: i8_id,
                        to: u8_id,
                        mode: CastMode::IntToInt,
                        source: span.clone(),
                    },
                    InstructionV2::StoreLocal(4),
                    InstructionV2::LoadLocal(3),
                    InstructionV2::LoadLocal(4),
                    InstructionV2::CompareAt {
                        ty: u8_id,
                        op: CompareOpV2::Ne,
                        source: span.clone(),
                    },
                ],
                terminator: TerminatorV2::Branch {
                    if_true: 4,
                    if_false: 2,
                },
            },
            BlockIrV2 {
                instructions: vec![
                    InstructionV2::LoadLocal(3),
                    InstructionV2::ConstInt { ty: u8_id, bits: 0 },
                    InstructionV2::CompareAt {
                        ty: u8_id,
                        op: CompareOpV2::Eq,
                        source: span.clone(),
                    },
                ],
                terminator: TerminatorV2::Branch {
                    if_true: 4,
                    if_false: 3,
                },
            },
            BlockIrV2 {
                instructions: vec![
                    InstructionV2::LoadLocal(2),
                    InstructionV2::ConstInt {
                        ty: u64_id,
                        bits: 1
                    },
                    InstructionV2::IntOpAt {
                        ty: u64_id,
                        op: IntOp::Add,
                        overflow: OverflowMode::UnsignedWrap,
                        source: span.clone(),
                    },
                    InstructionV2::StoreLocal(2),
                ],
                terminator: TerminatorV2::Jump { target: 1 },
            },
            BlockIrV2 {
                instructions: vec![
                    InstructionV2::LoadLocal(3),
                    InstructionV2::CastAt {
                        from: u8_id,
                        to: i32_id,
                        mode: CastMode::IntToInt,
                        source: span.clone(),
                    },
                    InstructionV2::LoadLocal(4),
                    InstructionV2::CastAt {
                        from: u8_id,
                        to: i32_id,
                        mode: CastMode::IntToInt,
                        source: span.clone(),
                    },
                    InstructionV2::IntOpAt {
                        ty: i32_id,
                        op: IntOp::Sub,
                        overflow: OverflowMode::Wrapping,
                        source: span.clone(),
                    },
                ],
                terminator: TerminatorV2::Return { count: 1 },
            },
        ],
    );

    // 9. strncmp(const char* a, const char* b, u64 n) -> i32
    add_blocks!(
        "strncmp",
        vec![const_char_ptr, const_char_ptr, u64_id],
        vec![i32_id],
        vec![
            BlockIrV2 {
                instructions: vec![
                    InstructionV2::Local(3, u64_id),
                    InstructionV2::Local(4, u8_id),
                    InstructionV2::Local(5, u8_id),
                    InstructionV2::ConstInt {
                        ty: u64_id,
                        bits: 0
                    },
                    InstructionV2::StoreLocal(3),
                ],
                terminator: TerminatorV2::Jump { target: 1 },
            },
            BlockIrV2 {
                instructions: vec![
                    InstructionV2::LoadLocal(3),
                    InstructionV2::LoadLocal(2),
                    InstructionV2::CompareAt {
                        ty: u64_id,
                        op: CompareOpV2::Lt,
                        source: span.clone(),
                    },
                ],
                terminator: TerminatorV2::Branch {
                    if_true: 2,
                    if_false: 6,
                },
            },
            BlockIrV2 {
                instructions: vec![
                    InstructionV2::LoadLocal(0),
                    InstructionV2::LoadLocal(3),
                    InstructionV2::PtrAddAt {
                        ptr_ty: const_char_ptr,
                        source: span.clone(),
                    },
                    InstructionV2::LoadPtrAt {
                        ptr_ty: const_char_ptr,
                        volatile: false,
                        atomic: false,
                        source: span.clone(),
                    },
                    InstructionV2::CastAt {
                        from: i8_id,
                        to: u8_id,
                        mode: CastMode::IntToInt,
                        source: span.clone(),
                    },
                    InstructionV2::StoreLocal(4),
                    InstructionV2::LoadLocal(1),
                    InstructionV2::LoadLocal(3),
                    InstructionV2::PtrAddAt {
                        ptr_ty: const_char_ptr,
                        source: span.clone(),
                    },
                    InstructionV2::LoadPtrAt {
                        ptr_ty: const_char_ptr,
                        volatile: false,
                        atomic: false,
                        source: span.clone(),
                    },
                    InstructionV2::CastAt {
                        from: i8_id,
                        to: u8_id,
                        mode: CastMode::IntToInt,
                        source: span.clone(),
                    },
                    InstructionV2::StoreLocal(5),
                    InstructionV2::LoadLocal(4),
                    InstructionV2::LoadLocal(5),
                    InstructionV2::CompareAt {
                        ty: u8_id,
                        op: CompareOpV2::Ne,
                        source: span.clone(),
                    },
                ],
                terminator: TerminatorV2::Branch {
                    if_true: 5,
                    if_false: 3,
                },
            },
            BlockIrV2 {
                instructions: vec![
                    InstructionV2::LoadLocal(4),
                    InstructionV2::ConstInt { ty: u8_id, bits: 0 },
                    InstructionV2::CompareAt {
                        ty: u8_id,
                        op: CompareOpV2::Eq,
                        source: span.clone(),
                    },
                ],
                terminator: TerminatorV2::Branch {
                    if_true: 5,
                    if_false: 4,
                },
            },
            BlockIrV2 {
                instructions: vec![
                    InstructionV2::LoadLocal(3),
                    InstructionV2::ConstInt {
                        ty: u64_id,
                        bits: 1
                    },
                    InstructionV2::IntOpAt {
                        ty: u64_id,
                        op: IntOp::Add,
                        overflow: OverflowMode::UnsignedWrap,
                        source: span.clone(),
                    },
                    InstructionV2::StoreLocal(3),
                ],
                terminator: TerminatorV2::Jump { target: 1 },
            },
            BlockIrV2 {
                instructions: vec![
                    InstructionV2::LoadLocal(4),
                    InstructionV2::CastAt {
                        from: u8_id,
                        to: i32_id,
                        mode: CastMode::IntToInt,
                        source: span.clone(),
                    },
                    InstructionV2::LoadLocal(5),
                    InstructionV2::CastAt {
                        from: u8_id,
                        to: i32_id,
                        mode: CastMode::IntToInt,
                        source: span.clone(),
                    },
                    InstructionV2::IntOpAt {
                        ty: i32_id,
                        op: IntOp::Sub,
                        overflow: OverflowMode::Wrapping,
                        source: span.clone(),
                    },
                ],
                terminator: TerminatorV2::Return { count: 1 },
            },
            BlockIrV2 {
                instructions: vec![InstructionV2::ConstInt {
                    ty: i32_id,
                    bits: 0
                }],
                terminator: TerminatorV2::Return { count: 1 },
            },
        ],
    );

    // 10. CType & abs helpers
    add_blocks!(
        "isdigit",
        vec![i32_id],
        vec![i32_id],
        vec![
            BlockIrV2 {
                instructions: vec![
                    InstructionV2::LoadLocal(0),
                    InstructionV2::ConstInt {
                        ty: i32_id,
                        bits: 48,
                    },
                    InstructionV2::CompareAt {
                        ty: i32_id,
                        op: CompareOpV2::Ge,
                        source: span.clone(),
                    },
                ],
                terminator: TerminatorV2::Branch {
                    if_true: 1,
                    if_false: 2,
                },
            },
            BlockIrV2 {
                instructions: vec![
                    InstructionV2::LoadLocal(0),
                    InstructionV2::ConstInt {
                        ty: i32_id,
                        bits: 57,
                    },
                    InstructionV2::CompareAt {
                        ty: i32_id,
                        op: CompareOpV2::Le,
                        source: span.clone(),
                    },
                    InstructionV2::CastAt {
                        from: bool_id,
                        to: i32_id,
                        mode: CastMode::BoolToInt,
                        source: span.clone(),
                    },
                ],
                terminator: TerminatorV2::Return { count: 1 },
            },
            BlockIrV2 {
                instructions: vec![InstructionV2::ConstInt {
                    ty: i32_id,
                    bits: 0
                }],
                terminator: TerminatorV2::Return { count: 1 },
            },
        ],
    );
    add_blocks!(
        "isspace",
        vec![i32_id],
        vec![i32_id],
        vec![
            BlockIrV2 {
                instructions: vec![
                    InstructionV2::LoadLocal(0),
                    InstructionV2::ConstInt {
                        ty: i32_id,
                        bits: 32,
                    },
                    InstructionV2::CompareAt {
                        ty: i32_id,
                        op: CompareOpV2::Eq,
                        source: span.clone(),
                    },
                ],
                terminator: TerminatorV2::Branch {
                    if_true: 2,
                    if_false: 1,
                },
            },
            BlockIrV2 {
                instructions: vec![
                    InstructionV2::LoadLocal(0),
                    InstructionV2::ConstInt {
                        ty: i32_id,
                        bits: 9
                    },
                    InstructionV2::CompareAt {
                        ty: i32_id,
                        op: CompareOpV2::Ge,
                        source: span.clone(),
                    },
                ],
                terminator: TerminatorV2::Branch {
                    if_true: 3,
                    if_false: 4,
                },
            },
            BlockIrV2 {
                instructions: vec![InstructionV2::ConstInt {
                    ty: i32_id,
                    bits: 1
                }],
                terminator: TerminatorV2::Return { count: 1 },
            },
            BlockIrV2 {
                instructions: vec![
                    InstructionV2::LoadLocal(0),
                    InstructionV2::ConstInt {
                        ty: i32_id,
                        bits: 13,
                    },
                    InstructionV2::CompareAt {
                        ty: i32_id,
                        op: CompareOpV2::Le,
                        source: span.clone(),
                    },
                    InstructionV2::CastAt {
                        from: bool_id,
                        to: i32_id,
                        mode: CastMode::BoolToInt,
                        source: span.clone(),
                    },
                ],
                terminator: TerminatorV2::Return { count: 1 },
            },
            BlockIrV2 {
                instructions: vec![InstructionV2::ConstInt {
                    ty: i32_id,
                    bits: 0
                }],
                terminator: TerminatorV2::Return { count: 1 },
            },
        ],
    );
    for (name, lo, hi, delta) in [
        ("tolower", 65_u64, 90_u64, 32_u64),
        ("toupper", 97_u64, 122_u64, (-32_i32) as u32 as u64),
    ] {
        add_blocks!(
            name,
            vec![i32_id],
            vec![i32_id],
            vec![
                BlockIrV2 {
                    instructions: vec![
                        InstructionV2::LoadLocal(0),
                        InstructionV2::ConstInt {
                            ty: i32_id,
                            bits: lo,
                        },
                        InstructionV2::CompareAt {
                            ty: i32_id,
                            op: CompareOpV2::Ge,
                            source: span.clone(),
                        },
                    ],
                    terminator: TerminatorV2::Branch {
                        if_true: 1,
                        if_false: 3,
                    },
                },
                BlockIrV2 {
                    instructions: vec![
                        InstructionV2::LoadLocal(0),
                        InstructionV2::ConstInt {
                            ty: i32_id,
                            bits: hi,
                        },
                        InstructionV2::CompareAt {
                            ty: i32_id,
                            op: CompareOpV2::Le,
                            source: span.clone(),
                        },
                    ],
                    terminator: TerminatorV2::Branch {
                        if_true: 2,
                        if_false: 3,
                    },
                },
                BlockIrV2 {
                    instructions: vec![
                        InstructionV2::LoadLocal(0),
                        InstructionV2::ConstInt {
                            ty: i32_id,
                            bits: delta,
                        },
                        InstructionV2::IntOpAt {
                            ty: i32_id,
                            op: IntOp::Add,
                            overflow: OverflowMode::Wrapping,
                            source: span.clone(),
                        },
                    ],
                    terminator: TerminatorV2::Return { count: 1 },
                },
                BlockIrV2 {
                    instructions: vec![InstructionV2::LoadLocal(0)],
                    terminator: TerminatorV2::Return { count: 1 },
                },
            ],
        );
    }
    for (name, check_ranges) in [
        ("isalpha", vec![(65_u64, 90_u64), (97, 122)]),
        ("isalnum", vec![(48_u64, 57_u64), (65, 90), (97, 122)]),
        ("isxdigit", vec![(48_u64, 57_u64), (65, 70), (97, 102)]),
    ] {
        let mut blocks = Vec::new();
        let ret_true = check_ranges.len() * 2;
        let ret_false = ret_true + 1;
        for (idx, (lo, hi)) in check_ranges.iter().enumerate() {
            let check_hi = idx * 2 + 1;
            let next_lo = if idx + 1 < check_ranges.len() {
                (idx + 1) * 2
            } else {
                ret_false
            };
            blocks.push(BlockIrV2 {
                instructions: vec![
                    InstructionV2::LoadLocal(0),
                    InstructionV2::ConstInt {
                        ty: i32_id,
                        bits: *lo,
                    },
                    InstructionV2::CompareAt {
                        ty: i32_id,
                        op: CompareOpV2::Ge,
                        source: span.clone(),
                    },
                ],
                terminator: TerminatorV2::Branch {
                    if_true: check_hi,
                    if_false: next_lo,
                },
            });
            blocks.push(BlockIrV2 {
                instructions: vec![
                    InstructionV2::LoadLocal(0),
                    InstructionV2::ConstInt {
                        ty: i32_id,
                        bits: *hi,
                    },
                    InstructionV2::CompareAt {
                        ty: i32_id,
                        op: CompareOpV2::Le,
                        source: span.clone(),
                    },
                ],
                terminator: TerminatorV2::Branch {
                    if_true: ret_true,
                    if_false: next_lo,
                },
            });
        }
        blocks.push(BlockIrV2 {
            instructions: vec![InstructionV2::ConstInt {
                ty: i32_id,
                bits: 1,
            }],
            terminator: TerminatorV2::Return { count: 1 },
        });
        blocks.push(BlockIrV2 {
            instructions: vec![InstructionV2::ConstInt {
                ty: i32_id,
                bits: 0,
            }],
            terminator: TerminatorV2::Return { count: 1 },
        });
        add_blocks!(name, vec![i32_id], vec![i32_id], blocks);
    }
    add_blocks!(
        "abs",
        vec![i32_id],
        vec![i32_id],
        vec![
            BlockIrV2 {
                instructions: vec![
                    InstructionV2::LoadLocal(0),
                    InstructionV2::ConstInt {
                        ty: i32_id,
                        bits: 0
                    },
                    InstructionV2::CompareAt {
                        ty: i32_id,
                        op: CompareOpV2::Lt,
                        source: span.clone(),
                    },
                ],
                terminator: TerminatorV2::Branch {
                    if_true: 1,
                    if_false: 2,
                },
            },
            BlockIrV2 {
                instructions: vec![
                    InstructionV2::LoadLocal(0),
                    InstructionV2::IntOpAt {
                        ty: i32_id,
                        op: IntOp::Neg,
                        overflow: OverflowMode::Wrapping,
                        source: span.clone(),
                    },
                ],
                terminator: TerminatorV2::Return { count: 1 },
            },
            BlockIrV2 {
                instructions: vec![InstructionV2::LoadLocal(0)],
                terminator: TerminatorV2::Return { count: 1 },
            },
        ],
    );
    add_blocks!(
        "labs",
        vec![i64_id],
        vec![i64_id],
        vec![
            BlockIrV2 {
                instructions: vec![
                    InstructionV2::LoadLocal(0),
                    InstructionV2::ConstInt {
                        ty: i64_id,
                        bits: 0
                    },
                    InstructionV2::CompareAt {
                        ty: i64_id,
                        op: CompareOpV2::Lt,
                        source: span.clone(),
                    },
                ],
                terminator: TerminatorV2::Branch {
                    if_true: 1,
                    if_false: 2,
                },
            },
            BlockIrV2 {
                instructions: vec![
                    InstructionV2::LoadLocal(0),
                    InstructionV2::IntOpAt {
                        ty: i64_id,
                        op: IntOp::Neg,
                        overflow: OverflowMode::Wrapping,
                        source: span.clone(),
                    },
                ],
                terminator: TerminatorV2::Return { count: 1 },
            },
            BlockIrV2 {
                instructions: vec![InstructionV2::LoadLocal(0)],
                terminator: TerminatorV2::Return { count: 1 },
            },
        ],
    );

    // 11. __utiny_cpp_str_find(haystack: String, needle: String, start_pos: u64) -> u64 (u64::MAX == npos)
    add_blocks!(
        "__utiny_cpp_str_find",
        vec![str_id, str_id, u64_id],
        vec![u64_id],
        vec![
            // b0: hlen = len(haystack), nlen = len(needle), pos = start_pos
            BlockIrV2 {
                instructions: vec![
                    InstructionV2::Local(3, i64_id), // hlen
                    InstructionV2::Local(4, i64_id), // nlen
                    InstructionV2::Local(5, i64_id), // i
                    InstructionV2::Local(6, i64_id), // limit
                    InstructionV2::LoadLocal(0),
                    InstructionV2::StringLen,
                    InstructionV2::StoreLocal(3),
                    InstructionV2::LoadLocal(1),
                    InstructionV2::StringLen,
                    InstructionV2::StoreLocal(4),
                    InstructionV2::LoadLocal(2),
                    InstructionV2::CastAt {
                        from: u64_id,
                        to: i64_id,
                        mode: CastMode::IntToInt,
                        source: span.clone(),
                    },
                    InstructionV2::StoreLocal(5),
                    InstructionV2::LoadLocal(4),
                    InstructionV2::LoadLocal(3),
                    InstructionV2::CompareAt {
                        ty: i64_id,
                        op: CompareOpV2::Gt,
                        source: span.clone(),
                    },
                ],
                terminator: TerminatorV2::Branch {
                    if_true: 5,
                    if_false: 1,
                },
            },
            // b1: limit = hlen - nlen; check i >= 0
            BlockIrV2 {
                instructions: vec![
                    InstructionV2::LoadLocal(3),
                    InstructionV2::LoadLocal(4),
                    InstructionV2::IntOpAt {
                        ty: i64_id,
                        op: IntOp::Sub,
                        overflow: OverflowMode::Wrapping,
                        source: span.clone(),
                    },
                    InstructionV2::StoreLocal(6),
                    InstructionV2::LoadLocal(5),
                    InstructionV2::ConstInt {
                        ty: i64_id,
                        bits: 0
                    },
                    InstructionV2::CompareAt {
                        ty: i64_id,
                        op: CompareOpV2::Lt,
                        source: span.clone(),
                    },
                ],
                terminator: TerminatorV2::Branch {
                    if_true: 5,
                    if_false: 2,
                },
            },
            // b2: loop header i <= limit
            BlockIrV2 {
                instructions: vec![
                    InstructionV2::LoadLocal(5),
                    InstructionV2::LoadLocal(6),
                    InstructionV2::CompareAt {
                        ty: i64_id,
                        op: CompareOpV2::Le,
                        source: span.clone(),
                    },
                ],
                terminator: TerminatorV2::Branch {
                    if_true: 3,
                    if_false: 5,
                },
            },
            // b3: compare slice(haystack, i, i + nlen) == needle
            BlockIrV2 {
                instructions: vec![
                    InstructionV2::LoadLocal(0),
                    InstructionV2::LoadLocal(5),
                    InstructionV2::LoadLocal(5),
                    InstructionV2::LoadLocal(4),
                    InstructionV2::IntOpAt {
                        ty: i64_id,
                        op: IntOp::Add,
                        overflow: OverflowMode::Wrapping,
                        source: span.clone(),
                    },
                    InstructionV2::StringSliceAt {
                        source: span.clone(),
                    },
                    InstructionV2::LoadLocal(1),
                    InstructionV2::CompareAt {
                        ty: str_id,
                        op: CompareOpV2::Eq,
                        source: span.clone(),
                    },
                ],
                terminator: TerminatorV2::Branch {
                    if_true: 6,
                    if_false: 4,
                },
            },
            // b4: i += 1
            BlockIrV2 {
                instructions: vec![
                    InstructionV2::LoadLocal(5),
                    InstructionV2::ConstInt {
                        ty: i64_id,
                        bits: 1
                    },
                    InstructionV2::IntOpAt {
                        ty: i64_id,
                        op: IntOp::Add,
                        overflow: OverflowMode::Wrapping,
                        source: span.clone(),
                    },
                    InstructionV2::StoreLocal(5),
                ],
                terminator: TerminatorV2::Jump { target: 2 },
            },
            // b5: npos = u64::MAX
            BlockIrV2 {
                instructions: vec![InstructionV2::ConstInt {
                    ty: u64_id,
                    bits: u64::MAX,
                }],
                terminator: TerminatorV2::Return { count: 1 },
            },
            // b6: found at i
            BlockIrV2 {
                instructions: vec![
                    InstructionV2::LoadLocal(5),
                    InstructionV2::CastAt {
                        from: i64_id,
                        to: u64_id,
                        mode: CastMode::IntToInt,
                        source: span.clone(),
                    },
                ],
                terminator: TerminatorV2::Return { count: 1 },
            },
        ],
    );

    // 12. __utiny_cpp_str_rfind(haystack: String, needle: String, max_pos: u64) -> u64
    add_blocks!(
        "__utiny_cpp_str_rfind",
        vec![str_id, str_id, u64_id],
        vec![u64_id],
        vec![
            BlockIrV2 {
                instructions: vec![
                    InstructionV2::Local(3, i64_id), // hlen
                    InstructionV2::Local(4, i64_id), // nlen
                    InstructionV2::Local(5, i64_id), // i
                    InstructionV2::Local(6, i64_id), // limit
                    InstructionV2::LoadLocal(0),
                    InstructionV2::StringLen,
                    InstructionV2::StoreLocal(3),
                    InstructionV2::LoadLocal(1),
                    InstructionV2::StringLen,
                    InstructionV2::StoreLocal(4),
                    InstructionV2::LoadLocal(4),
                    InstructionV2::LoadLocal(3),
                    InstructionV2::CompareAt {
                        ty: i64_id,
                        op: CompareOpV2::Gt,
                        source: span.clone(),
                    },
                ],
                terminator: TerminatorV2::Branch {
                    if_true: 6,
                    if_false: 1,
                },
            },
            BlockIrV2 {
                instructions: vec![
                    InstructionV2::LoadLocal(3),
                    InstructionV2::LoadLocal(4),
                    InstructionV2::IntOpAt {
                        ty: i64_id,
                        op: IntOp::Sub,
                        overflow: OverflowMode::Wrapping,
                        source: span.clone(),
                    },
                    InstructionV2::StoreLocal(6),
                    InstructionV2::LoadLocal(2),
                    InstructionV2::LoadLocal(6),
                    InstructionV2::CastAt {
                        from: i64_id,
                        to: u64_id,
                        mode: CastMode::IntToInt,
                        source: span.clone(),
                    },
                    InstructionV2::CompareAt {
                        ty: u64_id,
                        op: CompareOpV2::Lt,
                        source: span.clone(),
                    },
                ],
                terminator: TerminatorV2::Branch {
                    if_true: 2,
                    if_false: 3,
                },
            },
            BlockIrV2 {
                instructions: vec![
                    InstructionV2::LoadLocal(2),
                    InstructionV2::CastAt {
                        from: u64_id,
                        to: i64_id,
                        mode: CastMode::IntToInt,
                        source: span.clone(),
                    },
                    InstructionV2::StoreLocal(5),
                ],
                terminator: TerminatorV2::Jump { target: 4 },
            },
            BlockIrV2 {
                instructions: vec![InstructionV2::LoadLocal(6), InstructionV2::StoreLocal(5),],
                terminator: TerminatorV2::Jump { target: 4 },
            },
            BlockIrV2 {
                instructions: vec![
                    InstructionV2::LoadLocal(5),
                    InstructionV2::ConstInt {
                        ty: i64_id,
                        bits: 0
                    },
                    InstructionV2::CompareAt {
                        ty: i64_id,
                        op: CompareOpV2::Ge,
                        source: span.clone(),
                    },
                ],
                terminator: TerminatorV2::Branch {
                    if_true: 5,
                    if_false: 6,
                },
            },
            BlockIrV2 {
                instructions: vec![
                    InstructionV2::LoadLocal(0),
                    InstructionV2::LoadLocal(5),
                    InstructionV2::LoadLocal(5),
                    InstructionV2::LoadLocal(4),
                    InstructionV2::IntOpAt {
                        ty: i64_id,
                        op: IntOp::Add,
                        overflow: OverflowMode::Wrapping,
                        source: span.clone(),
                    },
                    InstructionV2::StringSliceAt {
                        source: span.clone(),
                    },
                    InstructionV2::LoadLocal(1),
                    InstructionV2::CompareAt {
                        ty: str_id,
                        op: CompareOpV2::Eq,
                        source: span.clone(),
                    },
                ],
                terminator: TerminatorV2::Branch {
                    if_true: 8,
                    if_false: 7,
                },
            },
            BlockIrV2 {
                instructions: vec![InstructionV2::ConstInt {
                    ty: u64_id,
                    bits: u64::MAX,
                }],
                terminator: TerminatorV2::Return { count: 1 },
            },
            BlockIrV2 {
                instructions: vec![
                    InstructionV2::LoadLocal(5),
                    InstructionV2::ConstInt {
                        ty: i64_id,
                        bits: 1
                    },
                    InstructionV2::IntOpAt {
                        ty: i64_id,
                        op: IntOp::Sub,
                        overflow: OverflowMode::Wrapping,
                        source: span.clone(),
                    },
                    InstructionV2::StoreLocal(5),
                ],
                terminator: TerminatorV2::Jump { target: 4 },
            },
            BlockIrV2 {
                instructions: vec![
                    InstructionV2::LoadLocal(5),
                    InstructionV2::CastAt {
                        from: i64_id,
                        to: u64_id,
                        mode: CastMode::IntToInt,
                        source: span.clone(),
                    },
                ],
                terminator: TerminatorV2::Return { count: 1 },
            },
        ],
    );

    // 13. __utiny_cpp_str_contains(haystack: String, needle: String) -> bool
    let find_fn_idx = exports
        .iter()
        .find(|e| e.symbol == "__utiny_cpp_str_find")
        .expect("find")
        .local_fn_idx;
    add_simple!(
        "__utiny_cpp_str_contains",
        vec![str_id, str_id],
        vec![bool_id],
        vec![
            InstructionV2::LoadLocal(0),
            InstructionV2::LoadLocal(1),
            InstructionV2::ConstInt {
                ty: u64_id,
                bits: 0
            },
            InstructionV2::CallDirect {
                function: find_fn_idx,
            },
            InstructionV2::ConstInt {
                ty: u64_id,
                bits: u64::MAX,
            },
            InstructionV2::CompareAt {
                ty: u64_id,
                op: CompareOpV2::Ne,
                source: span.clone(),
            },
        ],
    );

    // 14. __utiny_cpp_str_substr(s: String, pos: u64, count: u64) -> String
    add_blocks!(
        "__utiny_cpp_str_substr",
        vec![str_id, u64_id, u64_id],
        vec![str_id],
        vec![
            BlockIrV2 {
                instructions: vec![
                    InstructionV2::Local(3, u64_id), // slen
                    InstructionV2::Local(4, u64_id), // rem
                    InstructionV2::Local(5, u64_id), // take
                    InstructionV2::LoadLocal(0),
                    InstructionV2::StringLen,
                    InstructionV2::CastAt {
                        from: i64_id,
                        to: u64_id,
                        mode: CastMode::IntToInt,
                        source: span.clone(),
                    },
                    InstructionV2::StoreLocal(3),
                    InstructionV2::LoadLocal(1),
                    InstructionV2::LoadLocal(3),
                    InstructionV2::CompareAt {
                        ty: u64_id,
                        op: CompareOpV2::Ge,
                        source: span.clone(),
                    },
                ],
                terminator: TerminatorV2::Branch {
                    if_true: 1,
                    if_false: 2,
                },
            },
            BlockIrV2 {
                instructions: vec![InstructionV2::ConstString(Vec::new())],
                terminator: TerminatorV2::Return { count: 1 },
            },
            BlockIrV2 {
                instructions: vec![
                    InstructionV2::LoadLocal(3),
                    InstructionV2::LoadLocal(1),
                    InstructionV2::IntOpAt {
                        ty: u64_id,
                        op: IntOp::Sub,
                        overflow: OverflowMode::UnsignedWrap,
                        source: span.clone(),
                    },
                    InstructionV2::StoreLocal(4),
                    InstructionV2::LoadLocal(2),
                    InstructionV2::LoadLocal(4),
                    InstructionV2::CompareAt {
                        ty: u64_id,
                        op: CompareOpV2::Lt,
                        source: span.clone(),
                    },
                ],
                terminator: TerminatorV2::Branch {
                    if_true: 3,
                    if_false: 4,
                },
            },
            BlockIrV2 {
                instructions: vec![InstructionV2::LoadLocal(2), InstructionV2::StoreLocal(5),],
                terminator: TerminatorV2::Jump { target: 5 },
            },
            BlockIrV2 {
                instructions: vec![InstructionV2::LoadLocal(4), InstructionV2::StoreLocal(5),],
                terminator: TerminatorV2::Jump { target: 5 },
            },
            BlockIrV2 {
                instructions: vec![
                    InstructionV2::LoadLocal(0),
                    InstructionV2::LoadLocal(1),
                    InstructionV2::LoadLocal(1),
                    InstructionV2::LoadLocal(5),
                    InstructionV2::IntOpAt {
                        ty: u64_id,
                        op: IntOp::Add,
                        overflow: OverflowMode::UnsignedWrap,
                        source: span.clone(),
                    },
                    InstructionV2::StringSliceAt {
                        source: span.clone(),
                    },
                ],
                terminator: TerminatorV2::Return { count: 1 },
            },
        ],
    );

    // 15. __utiny_cpp_str_compare(a: String, b: String) -> i32
    add_blocks!(
        "__utiny_cpp_str_compare",
        vec![str_id, str_id],
        vec![i32_id],
        vec![
            BlockIrV2 {
                instructions: vec![
                    InstructionV2::LoadLocal(0),
                    InstructionV2::LoadLocal(1),
                    InstructionV2::CompareAt {
                        ty: str_id,
                        op: CompareOpV2::Lt,
                        source: span.clone(),
                    },
                ],
                terminator: TerminatorV2::Branch {
                    if_true: 1,
                    if_false: 2,
                },
            },
            BlockIrV2 {
                instructions: vec![InstructionV2::ConstInt {
                    ty: i32_id,
                    bits: (-1_i32) as u32 as u64,
                }],
                terminator: TerminatorV2::Return { count: 1 },
            },
            BlockIrV2 {
                instructions: vec![
                    InstructionV2::LoadLocal(0),
                    InstructionV2::LoadLocal(1),
                    InstructionV2::CompareAt {
                        ty: str_id,
                        op: CompareOpV2::Gt,
                        source: span.clone(),
                    },
                ],
                terminator: TerminatorV2::Branch {
                    if_true: 3,
                    if_false: 4,
                },
            },
            BlockIrV2 {
                instructions: vec![InstructionV2::ConstInt {
                    ty: i32_id,
                    bits: 1
                }],
                terminator: TerminatorV2::Return { count: 1 },
            },
            BlockIrV2 {
                instructions: vec![InstructionV2::ConstInt {
                    ty: i32_id,
                    bits: 0
                }],
                terminator: TerminatorV2::Return { count: 1 },
            },
        ],
    );

    // 16. __utiny_cpp_str_to_cstr(s: String) -> const char*
    add_blocks!(
        "__utiny_cpp_str_to_cstr",
        vec![str_id],
        vec![const_char_ptr],
        vec![
            BlockIrV2 {
                instructions: vec![
                    InstructionV2::Local(1, i64_id), // len
                    InstructionV2::Local(2, char_ptr),
                    InstructionV2::Local(3, i64_id), // i
                    InstructionV2::LoadLocal(0),
                    InstructionV2::StringLen,
                    InstructionV2::StoreLocal(1),
                    InstructionV2::LoadLocal(1),
                    InstructionV2::ConstInt {
                        ty: i64_id,
                        bits: 1
                    },
                    InstructionV2::IntOpAt {
                        ty: i64_id,
                        op: IntOp::Add,
                        overflow: OverflowMode::Wrapping,
                        source: span.clone(),
                    },
                    InstructionV2::HeapAllocAt {
                        ptr_ty: char_ptr,
                        count_on_stack: true,
                        source: span.clone(),
                    },
                    InstructionV2::StoreLocal(2),
                    InstructionV2::ConstInt {
                        ty: i64_id,
                        bits: 0
                    },
                    InstructionV2::StoreLocal(3),
                ],
                terminator: TerminatorV2::Jump { target: 1 },
            },
            BlockIrV2 {
                instructions: vec![
                    InstructionV2::LoadLocal(3),
                    InstructionV2::LoadLocal(1),
                    InstructionV2::CompareAt {
                        ty: i64_id,
                        op: CompareOpV2::Lt,
                        source: span.clone(),
                    },
                ],
                terminator: TerminatorV2::Branch {
                    if_true: 2,
                    if_false: 3,
                },
            },
            BlockIrV2 {
                instructions: vec![
                    InstructionV2::LoadLocal(2),
                    InstructionV2::LoadLocal(3),
                    InstructionV2::PtrAddAt {
                        ptr_ty: char_ptr,
                        source: span.clone(),
                    },
                    InstructionV2::LoadLocal(0),
                    InstructionV2::LoadLocal(3),
                    InstructionV2::StringIndexAt {
                        source: span.clone(),
                    },
                    InstructionV2::CastAt {
                        from: u8_id,
                        to: i8_id,
                        mode: CastMode::IntToInt,
                        source: span.clone(),
                    },
                    InstructionV2::StorePtrAt {
                        ptr_ty: char_ptr,
                        volatile: false,
                        atomic: false,
                        source: span.clone(),
                    },
                    InstructionV2::LoadLocal(3),
                    InstructionV2::ConstInt {
                        ty: i64_id,
                        bits: 1
                    },
                    InstructionV2::IntOpAt {
                        ty: i64_id,
                        op: IntOp::Add,
                        overflow: OverflowMode::Wrapping,
                        source: span.clone(),
                    },
                    InstructionV2::StoreLocal(3),
                ],
                terminator: TerminatorV2::Jump { target: 1 },
            },
            BlockIrV2 {
                instructions: vec![
                    InstructionV2::LoadLocal(2),
                    InstructionV2::LoadLocal(1),
                    InstructionV2::PtrAddAt {
                        ptr_ty: char_ptr,
                        source: span.clone(),
                    },
                    InstructionV2::ConstInt { ty: i8_id, bits: 0 },
                    InstructionV2::StorePtrAt {
                        ptr_ty: char_ptr,
                        volatile: false,
                        atomic: false,
                        source: span.clone(),
                    },
                    InstructionV2::LoadLocal(2),
                    InstructionV2::CastAt {
                        from: char_ptr,
                        to: const_char_ptr,
                        mode: CastMode::PtrToPtr,
                        source: span.clone(),
                    },
                ],
                terminator: TerminatorV2::Return { count: 1 },
            },
        ],
    );

    // 17. __utiny_cpp_cstr_to_str(p: const char*) -> String
    let strlen_fn_idx = exports
        .iter()
        .find(|e| e.symbol == "strlen")
        .expect("strlen")
        .local_fn_idx;
    add_blocks!(
        "__utiny_cpp_cstr_to_str",
        vec![const_char_ptr],
        vec![str_id],
        vec![
            BlockIrV2 {
                instructions: vec![
                    InstructionV2::Local(1, i64_id), // len
                    InstructionV2::Local(2, u8_slice),
                    InstructionV2::Local(3, i64_id), // i
                    InstructionV2::LoadLocal(0),
                    InstructionV2::ConstNull(const_char_ptr),
                    InstructionV2::CompareAt {
                        ty: const_char_ptr,
                        op: CompareOpV2::Eq,
                        source: span.clone(),
                    },
                ],
                terminator: TerminatorV2::Branch {
                    if_true: 1,
                    if_false: 2,
                },
            },
            BlockIrV2 {
                instructions: vec![InstructionV2::ConstString(Vec::new())],
                terminator: TerminatorV2::Return { count: 1 },
            },
            BlockIrV2 {
                instructions: vec![
                    InstructionV2::LoadLocal(0),
                    InstructionV2::CallDirect {
                        function: strlen_fn_idx,
                    },
                    InstructionV2::CastAt {
                        from: u64_id,
                        to: i64_id,
                        mode: CastMode::IntToInt,
                        source: span.clone(),
                    },
                    InstructionV2::StoreLocal(1),
                    InstructionV2::LoadLocal(1),
                    InstructionV2::SliceMakeAt {
                        slice_ty: u8_slice,
                        has_cap: false,
                        source: span.clone(),
                    },
                    InstructionV2::StoreLocal(2),
                    InstructionV2::ConstInt {
                        ty: i64_id,
                        bits: 0
                    },
                    InstructionV2::StoreLocal(3),
                ],
                terminator: TerminatorV2::Jump { target: 3 },
            },
            BlockIrV2 {
                instructions: vec![
                    InstructionV2::LoadLocal(3),
                    InstructionV2::LoadLocal(1),
                    InstructionV2::CompareAt {
                        ty: i64_id,
                        op: CompareOpV2::Lt,
                        source: span.clone(),
                    },
                ],
                terminator: TerminatorV2::Branch {
                    if_true: 4,
                    if_false: 5,
                },
            },
            BlockIrV2 {
                instructions: vec![
                    InstructionV2::LoadLocal(2),
                    InstructionV2::LoadLocal(3),
                    InstructionV2::LoadLocal(0),
                    InstructionV2::LoadLocal(3),
                    InstructionV2::PtrAddAt {
                        ptr_ty: const_char_ptr,
                        source: span.clone(),
                    },
                    InstructionV2::LoadPtrAt {
                        ptr_ty: const_char_ptr,
                        volatile: false,
                        atomic: false,
                        source: span.clone(),
                    },
                    InstructionV2::CastAt {
                        from: i8_id,
                        to: u8_id,
                        mode: CastMode::IntToInt,
                        source: span.clone(),
                    },
                    InstructionV2::SliceSetAt {
                        slice_ty: u8_slice,
                        source: span.clone(),
                    },
                    InstructionV2::LoadLocal(3),
                    InstructionV2::ConstInt {
                        ty: i64_id,
                        bits: 1
                    },
                    InstructionV2::IntOpAt {
                        ty: i64_id,
                        op: IntOp::Add,
                        overflow: OverflowMode::Wrapping,
                        source: span.clone(),
                    },
                    InstructionV2::StoreLocal(3),
                ],
                terminator: TerminatorV2::Jump { target: 3 },
            },
            BlockIrV2 {
                instructions: vec![
                    InstructionV2::LoadLocal(2),
                    InstructionV2::CastAt {
                        from: u8_slice,
                        to: str_id,
                        mode: CastMode::BytesToString,
                        source: span.clone(),
                    },
                ],
                terminator: TerminatorV2::Return { count: 1 },
            },
        ],
    );

    // 18. __utiny_cpp_byte_to_str(ch: i8) -> String
    add_simple!(
        "__utiny_cpp_byte_to_str",
        vec![i8_id],
        vec![str_id],
        vec![
            InstructionV2::Local(1, u8_slice),
            InstructionV2::ConstInt {
                ty: i64_id,
                bits: 1
            },
            InstructionV2::SliceMakeAt {
                slice_ty: u8_slice,
                has_cap: false,
                source: span.clone(),
            },
            InstructionV2::StoreLocal(1),
            InstructionV2::LoadLocal(1),
            InstructionV2::ConstInt {
                ty: i64_id,
                bits: 0
            },
            InstructionV2::LoadLocal(0),
            InstructionV2::CastAt {
                from: i8_id,
                to: u8_id,
                mode: CastMode::IntToInt,
                source: span.clone(),
            },
            InstructionV2::SliceSetAt {
                slice_ty: u8_slice,
                source: span.clone(),
            },
            InstructionV2::LoadLocal(1),
            InstructionV2::CastAt {
                from: u8_slice,
                to: str_id,
                mode: CastMode::BytesToString,
                source: span,
            },
        ],
    );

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
    };
    module.interface_digest = module.compute_interface_digest();
    module
}

/// Returns the deterministic self-compiled `libcpp20-utiny` `.utlib` archive (compiled once per process).
pub fn cpp20_stdlib_archive() -> &'static VerifiedLibraryArchive {
    static ARCHIVE: OnceLock<VerifiedLibraryArchive> = OnceLock::new();
    ARCHIVE.get_or_init(|| {
        let m_bi =
            verify_module_ir_v2(build_cpp20_builtins_module()).expect("verify libcpp20.builtins");
        let archive = LibraryArchive::from_modules("libcpp20-utiny", "0.1.0", vec![m_bi])
            .expect("pack libcpp20-utiny");
        let bytes = archive.encode().expect("encode libcpp20-utiny");
        LibraryArchive::decode_and_verify(&bytes).expect("decode libcpp20-utiny")
    })
}
