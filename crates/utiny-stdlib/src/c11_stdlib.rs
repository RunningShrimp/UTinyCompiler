use std::collections::BTreeMap;
use utiny_base::diagnostic::SourceSpan;
use utiny_base::numerics::{DATA_MODEL_VERSION, NUMERIC_SEMANTICS_VERSION, TYPE_RULES_VERSION};
use utiny_base::workspace_model::TARGET_NATIVE;
const C11_V3_PROFILE: &str = "c11/0.3";
use utiny_ir::v2::inst::{
    BlockIrV2, CastMode, CompareOpV2, FunctionIrV2, InstructionV2, IntOp, OverflowMode,
    StdlibBuiltinOp, TerminatorV2,
};
use utiny_ir::v2::module::{ExportFunc, ModuleIrV2};
use utiny_ir::v2::types::{Qualifiers, TypeKind, TypeTable};

// --- build_libc_builtins_module_fn ---
pub fn build_libc_builtins_module() -> ModuleIrV2 {
    let mut table = TypeTable::new_v2();
    let unit_id = table.unit_id();
    let i32_id = table.i32_id();
    let u64_id = table.u64_id();
    let f64_id = table.f64_id();
    let bool_id = table.bool_id();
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
    let span = SourceSpan {
        file: "libc_builtins.c".to_owned(),
        start: 0,
        end: 1,
    };

    let mut functions = Vec::new();
    let mut exports = Vec::new();
    // ABI-SYM-02: compiler helpers keep the reserved utiny_ prefix and stay
    // hidden from the C ABI surface (SPEC-ABI-001 6.4).
    let is_compiler_helper = |name: &str| matches!(name, "utiny_isnan" | "utiny_isinf");
    let mut add_fn = |name: &str, params: Vec<_>, results: Vec<_>, insts: Vec<InstructionV2>| {
        let idx = functions.len();
        let ret_cnt = results.len();
        functions.push(FunctionIrV2 {
            name: name.to_owned(),
            params: params.clone(),
            results: results.clone(),
            entry: 0,
            blocks: vec![BlockIrV2 {
                instructions: insts,
                terminator: TerminatorV2::Return { count: ret_cnt },
            }],
        });
        exports.push(ExportFunc {
            symbol: name.to_owned(),
            local_fn_idx: idx,
            params,
            results,
            is_public: true,
            is_hidden: is_compiler_helper(name),
            source: Some(span.clone()),
        });
    };

    // malloc(size_t) -> void*
    add_fn(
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
    // calloc(size_t count, size_t size) -> void*
    add_fn(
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
    // realloc(void*, size_t) -> void*
    add_fn(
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
    // free(void*)
    add_fn(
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
    // memcpy / memmove: provenance-preserving memory copy (`MemoryStore::copy_within_or_between`)
    for name in ["memcpy", "memmove"] {
        add_fn(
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
    // putchar(int) -> int
    add_fn(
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
    // Unary math builtins
    for (name, op) in [
        ("fabs", StdlibBuiltinOp::MathFabs),
        ("floor", StdlibBuiltinOp::MathFloor),
        ("ceil", StdlibBuiltinOp::MathCeil),
        ("sqrt", StdlibBuiltinOp::MathSqrt),
        ("sin", StdlibBuiltinOp::MathSin),
        ("cos", StdlibBuiltinOp::MathCos),
    ] {
        add_fn(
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
    // Binary math builtins
    for (name, op) in [
        ("pow", StdlibBuiltinOp::MathPow),
        ("fmod", StdlibBuiltinOp::MathFmod),
    ] {
        add_fn(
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
    // utiny_isnan(double) -> int (x != x)
    add_fn(
        "utiny_isnan",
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
    // utiny_isinf(double) -> int (fabs(x) > DBL_MAX)
    add_fn(
        "utiny_isinf",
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

    let mut module = ModuleIrV2 {
        module_id: "libc.builtins".to_owned(),
        language_profile: C11_V3_PROFILE.to_owned(),
        target: TARGET_NATIVE.to_owned(),
        snapshot_id: "sha256:libc-utiny-v1".to_owned(),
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

// --- is_unsupported_host_c_header_fn ---
pub fn is_unsupported_host_c_header(name: &str) -> bool {
    matches!(
        name,
        "time.h"
            | "pthread.h"
            | "signal.h"
            | "sys/stat.h"
            | "sys/socket.h"
            | "netinet/in.h"
            | "arpa/inet.h"
    )
}

pub fn virtual_c11_headers() -> BTreeMap<String, String> {
    let mut h = BTreeMap::new();
    h.insert(
        "<stddef.h>".to_owned(),
        include_str!("../resources/c11_headers/stddef.h").to_owned(),
    );
    h.insert(
        "<stdint.h>".to_owned(),
        include_str!("../resources/c11_headers/stdint.h").to_owned(),
    );
    h.insert(
        "<stdbool.h>".to_owned(),
        include_str!("../resources/c11_headers/stdbool.h").to_owned(),
    );
    h.insert(
        "<stdalign.h>".to_owned(),
        include_str!("../resources/c11_headers/stdalign.h").to_owned(),
    );
    h.insert(
        "<limits.h>".to_owned(),
        include_str!("../resources/c11_headers/limits.h").to_owned(),
    );
    h.insert(
        "<float.h>".to_owned(),
        include_str!("../resources/c11_headers/float.h").to_owned(),
    );
    h.insert(
        "<assert.h>".to_owned(),
        include_str!("../resources/c11_headers/assert.h").to_owned(),
    );
    h.insert(
        "<stdarg.h>".to_owned(),
        include_str!("../resources/c11_headers/stdarg.h").to_owned(),
    );
    h.insert(
        "<ctype.h>".to_owned(),
        include_str!("../resources/c11_headers/ctype.h").to_owned(),
    );
    h.insert(
        "<inttypes.h>".to_owned(),
        "#pragma once\n#include <stdint.h>\n".to_owned(),
    );
    h.insert(
        "<memory.h>".to_owned(),
        "#pragma once\n#include <string.h>\n".to_owned(),
    );
    h.insert(
        "<sys/time.h>".to_owned(),
        "#pragma once\n// POSIX <sys/time.h> virtual header (subset used by real-world programs).\n// Declarations only: runtime bindings are supplied by the host toolchain layer.\ntypedef long suseconds_t;\nstruct timeval {\n    long tv_sec;\n    suseconds_t tv_usec;\n};\nint gettimeofday(struct timeval *tv, void *tz);\n".to_owned(),
    );
    h.insert(
        "<sys/types.h>".to_owned(),
        "#pragma once\n// POSIX <sys/types.h> virtual header (subset used by real-world programs).\ntypedef long ssize_t;\ntypedef int pid_t;\ntypedef unsigned int uid_t;\ntypedef unsigned int gid_t;\ntypedef long off_t;\n".to_owned(),
    );
    h.insert(
        "<unistd.h>".to_owned(),
        "#pragma once\n// POSIX <unistd.h> virtual header (subset used by real-world programs).\n#include <sys/types.h>\nssize_t read(int fd, void *buf, unsigned long count);\nssize_t write(int fd, const void *buf, unsigned long count);\nint close(int fd);\npid_t getpid(void);\n".to_owned(),
    );
    h.insert(
        "<sys/random.h>".to_owned(),
        "#pragma once\n// POSIX <sys/random.h> virtual header (subset used by real-world programs).\n#include <sys/types.h>\n#define GRND_NONBLOCK 0x0001\n#define GRND_RANDOM 0x0002\nssize_t getrandom(void *buf, unsigned long buflen, unsigned int flags);\n".to_owned(),
    );
    h.insert(
        "<fcntl.h>".to_owned(),
        "#pragma once\n// POSIX <fcntl.h> virtual header (subset used by real-world programs).\n#define O_RDONLY 0x0000\n#define O_WRONLY 0x0001\n#define O_RDWR 0x0002\n#define O_APPEND 0x0008\n#define O_CREAT 0x0200\n#define O_TRUNC 0x0400\n#define O_EXCL 0x0800\n#define O_BINARY 0x0000\nint open(const char *path, int flags, ...);\n".to_owned(),
    );
    h.insert(
        "<errno.h>".to_owned(),
        "#pragma once\n// POSIX <errno.h> virtual header (subset used by real-world programs).\n// `errno` is declared as a plain extern int: deterministic-VM builds never call the\n// libc entry points that would set it, so the thread-local indirection is unnecessary.\nextern int errno;\n#define EPERM 1\n#define ENOENT 2\n#define ESRCH 3\n#define EINTR 4\n#define EIO 5\n#define ENXIO 6\n#define E2BIG 7\n#define ENOEXEC 8\n#define EBADF 9\n#define ECHILD 10\n#define EAGAIN 11\n#define ENOMEM 12\n#define EACCES 13\n#define EFAULT 14\n#define EBUSY 16\n#define EEXIST 17\n#define EXDEV 18\n#define ENODEV 19\n#define ENOTDIR 20\n#define EISDIR 21\n#define EINVAL 22\n#define ENFILE 23\n#define EMFILE 24\n#define ENOTTY 25\n#define EFBIG 27\n#define ENOSPC 28\n#define ESPIPE 29\n#define EROFS 30\n#define EMLINK 31\n#define EPIPE 32\n#define EDOM 33\n#define ERANGE 34\n".to_owned(),
    );
    h.insert(
        "<string.h>".to_owned(),
        include_str!("../resources/c11_headers/string.h").to_owned(),
    );
    h.insert(
        "<stdlib.h>".to_owned(),
        include_str!("../resources/c11_headers/stdlib.h").to_owned(),
    );
    h.insert(
        "<math.h>".to_owned(),
        include_str!("../resources/c11_headers/math.h").to_owned(),
    );
    h.insert(
        "<stdio.h>".to_owned(),
        include_str!("../resources/c11_headers/stdio.h").to_owned(),
    );
    h.insert(
        "<stdbit.h>".to_owned(),
        include_str!("../resources/c11_headers/stdbit.h").to_owned(),
    );
    h.insert(
        "<stdatomic.h>".to_owned(),
        include_str!("../resources/c11_headers/stdatomic.h").to_owned(),
    );
    h.insert(
        "<stdckdint.h>".to_owned(),
        include_str!("../resources/c11_headers/stdckdint.h").to_owned(),
    );
    h
}

pub const LIBC_STRING_SRC: &str = r#"
typedef unsigned long size_t;
void *malloc(size_t size);
void free(void *ptr);
void *memcpy(void *dst, const void *src, size_t n);
void *memmove(void *dst, const void *src, size_t n);
void *memchr(const void *s, int c, size_t n) {
    const unsigned char *p = (const unsigned char *)s;
    unsigned char target = (unsigned char)c;
    for (size_t i = 0; i < n; i = i + 1) {
        if (*(p + i) == target) {
            return (void *)(p + i);
        }
    }
    return (void *)0;
}
char *strchr(const char *s, int c) {
    char target = (char)c;
    size_t i = 0;
    while (1) {
        char ch = *(s + i);
        if (ch == target) {
            return (char *)(s + i);
        }
        if (ch == 0) {
            return (char *)0;
        }
        i = i + 1;
    }
    return (char *)0;
}
void *memset(void *dst, int c, size_t n) {
    unsigned char *d = (unsigned char *)dst;
    unsigned char v = (unsigned char)c;
    for (size_t i = 0; i < n; i = i + 1) {
        *(d + i) = v;
    }
    return dst;
}
int memcmp(const void *a, const void *b, size_t n) {
    const unsigned char *pa = (const unsigned char *)a;
    const unsigned char *pb = (const unsigned char *)b;
    for (size_t i = 0; i < n; i = i + 1) {
        unsigned char ca = *(pa + i);
        unsigned char cb = *(pb + i);
        if (ca != cb) {
            return (int)ca - (int)cb;
        }
    }
    return 0;
}
size_t strlen(const char *s) {
    size_t n = 0;
    while (*(s + n) != 0) {
        n = n + 1;
    }
    return n;
}
int strcmp(const char *a, const char *b) {
    size_t i = 0;
    while (*(a + i) != 0 && *(a + i) == *(b + i)) {
        i = i + 1;
    }
    return (int)(unsigned char)(*(a + i)) - (int)(unsigned char)(*(b + i));
}
int strncmp(const char *a, const char *b, size_t n) {
    for (size_t i = 0; i < n; i = i + 1) {
        unsigned char ca = (unsigned char)(*(a + i));
        unsigned char cb = (unsigned char)(*(b + i));
        if (ca != cb || ca == 0) {
            return (int)ca - (int)cb;
        }
    }
    return 0;
}
char *strcpy(char *dst, const char *src) {
    size_t i = 0;
    while (*(src + i) != 0) {
        *(dst + i) = *(src + i);
        i = i + 1;
    }
    *(dst + i) = 0;
    return dst;
}
char *strncpy(char *dst, const char *src, size_t n) {
    size_t i = 0;
    while (i < n && *(src + i) != 0) {
        *(dst + i) = *(src + i);
        i = i + 1;
    }
    while (i < n) {
        *(dst + i) = 0;
        i = i + 1;
    }
    return dst;
}
"#;

pub const LIBC_CTYPE_SRC: &str = r#"
int isdigit(int c) { return (c >= 48 && c <= 57) ? 1 : 0; }
int isalpha(int c) { return ((c >= 65 && c <= 90) || (c >= 97 && c <= 122)) ? 1 : 0; }
int isalnum(int c) { return (isalpha(c) || isdigit(c)) ? 1 : 0; }
int isspace(int c) { return (c == 32 || c == 9 || c == 10 || c == 11 || c == 12 || c == 13) ? 1 : 0; }
int isxdigit(int c) { return (isdigit(c) || (c >= 65 && c <= 70) || (c >= 97 && c <= 102)) ? 1 : 0; }
int tolower(int c) { return (c >= 65 && c <= 90) ? (c + 32) : c; }
int toupper(int c) { return (c >= 97 && c <= 122) ? (c - 32) : c; }
"#;

pub const LIBC_STDLIB_CORE_SRC: &str = include_str!("../resources/libc_stdlib_core_src.c");
