//! Wave 5 Track 5D native integration tests for global initializers and constant evaluation.
//! Covers `TEST-V2-W5-5D-GLOBINIT-01` and `TEST-V2-W5-5D-CONSTEVAL-01`.

use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use utiny_backend_llvm::spi::EmitKind;
use utiny_compiler::driver::artifact_io::NativeBuildRequest;
use utiny_compiler::{ProjectInput, Session};

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let dir = std::env::temp_dir().join(format!(
            "utiny-w5d-{tag}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp dir");
        Self(dir)
    }

    fn write(&self, rel: &str, content: &str) -> PathBuf {
        let full = self.0.join(rel);
        if let Some(parent) = full.parent() {
            fs::create_dir_all(parent).expect("create parent");
        }
        fs::write(&full, content).expect("write file");
        full
    }

    fn path(&self, rel: &str) -> PathBuf {
        self.0.join(rel)
    }
}

impl Drop for TempProject {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn c_manifest(std_name: &str, file: &str) -> String {
    format!(
        r#"{{"language_profile":"c","std":"{std_name}","target":"native","files":["{file}"],"stdlib":true}}"#
    )
}

fn build_and_run(tag: &str, std_name: &str, src: &str, opt_level: u8) -> (i32, String, String) {
    let p = TempProject::new(tag);
    p.write("main.c", src);
    let m = p.write("project.json", &c_manifest(std_name, "main.c"));
    let input = ProjectInput::from_manifest_file(&m).expect("load manifest");
    let bin = p.path("main.bin");
    let req = NativeBuildRequest {
        emit: EmitKind::Executable,
        opt_level,
        cache_dir: Some(p.path("cache")),
        ..NativeBuildRequest::default()
    };
    Session::new()
        .build_native_artifact(&input, &bin, &req)
        .unwrap_or_else(|e| panic!("{tag} build failed: {e:?}"));
    let out = Command::new(&bin).output().expect("run binary");
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

fn try_build_c(tag: &str, std_name: &str, src: &str) -> Result<PathBuf, Vec<String>> {
    let p = TempProject::new(tag);
    p.write("main.c", src);
    let m = p.write("project.json", &c_manifest(std_name, "main.c"));
    let input = ProjectInput::from_manifest_file(&m).expect("load manifest");
    let obj = p.path("main.o");
    let req = NativeBuildRequest {
        emit: EmitKind::Object,
        opt_level: 0,
        cache_dir: Some(p.path("cache")),
        ..NativeBuildRequest::default()
    };
    match Session::new().build_native_artifact(&input, &obj, &req) {
        Ok(_) => Ok(obj),
        Err(rep) => Err(rep.diagnostics.into_iter().map(|d| d.code).collect()),
    }
}

#[test]
fn test_v2_w5_5d_globinit_01_designators_elision_relocs_and_wide_strings() {
    let src = r#"
#include <stdint.h>
#include <stddef.h>
#include <string.h>

struct Inner {
    int vals[4];
    const char *label;
};

struct Outer {
    struct Inner a;
    struct { int x; int y; };
    int mat[2][2];
    int tag;
};

union PtrOrInt {
    const void *p;
    uintptr_t u;
    int32_t i;
    char bytes[8];
};

struct BitsAndPtr {
    unsigned a : 3;
    unsigned b : 5;
    int c : 4;
    const char *s;
    int tail;
};

#pragma pack(push, 1)
struct PackedReloc {
    unsigned char tag;
    const int *p;
    char mid;
    const char *s;
};
#pragma pack(pop)

struct FamStr {
    int len;
    char data[];
};

struct FamArr {
    int count;
    int items[];
};

struct SmallPair {
    int a;
    int b;
};

struct MixedArrElem {
    char c;
    int v;
};

static int g_arr[6] = { 10, 20, 30, 40, 50, 60 };
static struct Outer g_outer = {
    .a.vals[1 ... 2] = 7,
    .a.vals[3] = 9,
    .a.label = "lbl",
    .x = 11,
    .y = 22,
    .mat = { 1, 2, 3, 4 },
    .tag = 55,
};

/* Brace-elided nested structs & 2D array */
static struct SmallPair g_pairs[3] = { 1, 2, 3, 4, 5, 6 };
static struct Outer g_elided_outer = {
    1, 2, 3, 4, "elided", 10, 20, 30, 40, 50, 60, 70
};
static char g_char_grid[2][4] = { "ab", "cd" };
static char g_char_bytes[4] = { 'x', 0, 'z', 42 };
static unsigned short g_w16[] = u"hi";
static unsigned int g_w32[] = U"ok!";
static const char *g_str_table[] = { "zero", "one", "two" };

/* Mixed byte buffers & pointer relocations */
static struct PackedReloc g_packed = {
    .tag = 0x5a,
    .p = &g_arr[2],
    .mid = 'M',
    .s = "packed-str",
};
static const void *g_reloc_list[] = {
    &g_arr[2],
    (const char *)&g_outer + offsetof(struct Outer, tag),
    &g_outer.a.vals[3],
    &((struct SmallPair){ 88, 99 }).b,
    (const void *)0x1234UL,
    (const void *)0,
    "inline-str",
    &g_pairs[1].b,
    g_arr + 4,
    2 + g_arr,
    g_arr + 5 - 1,
};
static uintptr_t g_ptr_as_int = (uintptr_t)((const char *)&g_outer + offsetof(struct Outer, tag));
static uintptr_t g_int_from_sym_sub = (uintptr_t)((const char *)&g_arr[4] - 4);
static _Bool g_bool_t = 5;
static _Bool g_bool_f = 0;

/* Compound literal pointers and array designators with nested struct fields */
static int *g_cl_ptr = (int[]){ 101, 202, 303 };
static struct Inner g_inners[] = {
    [1] = { .vals = { [0 ... 1] = 3, [2] = 4 }, .label = "one" },
    [2].vals[1] = 8,
    [2].vals[0] = 6,
};
static struct BitsAndPtr g_bits = { .a = 5, .b = 17, .c = -3, .s = "bits", .tail = 77 };
static union PtrOrInt g_union_ptr = { .p = "u-ptr" };
static union PtrOrInt g_union_overwrite_int = { .p = &g_arr[0], .u = 0x11223344UL };
static union PtrOrInt g_union_overwrite_sub = { .p = &g_arr[0], .bytes = "ABCDEFG" };
static union PtrOrInt g_union_overwrite_bf = { .p = &g_arr[0], .i = 9 };

static struct FamStr g_fam_str = { .len = 5, .data = "hello" };
static struct FamArr g_fam_arr = { .count = 4, .items = { [1 ... 3] = 12, [0] = 6 } };

/* Non-uniform array element initializers triggering struct-packed fallback */
static struct MixedArrElem g_mixed[] = {
    [0] = { .c = 'A', .v = 1 },
    [1] = { .v = 2 },
    [2] = { 0 },
};

/* Exercise compute_global_array_len + count_flat_scalars (nested array + union + struct) */
union TwoInt { int a; char b[4]; };
struct FlatUnit { int arr[2]; union TwoInt u; };
static struct FlatUnit g_flat_unsized[] = { 1, 2, 3, 4, 5, 6 };

/* Exercise finalize_global_array_slots and finalize_global_record_slots with shorter string arrays + ZeroInit + padding */
struct StrSlot { char buf[8]; };
static struct StrSlot g_str_slots[] = { "a", { 'b', 'c', 'd', 'e', 'f', 'g', 'h', 'i' }, { 0 } };
struct PadRec {
    char c;
    char buf[8];
    int z;
    int tail;
    char end;
};
static struct PadRec g_pad_rec = { .c = 'P', .buf = "hi", .tail = 99 };
struct NestedPad {
    struct PadRec p;
    int after;
};
static struct NestedPad g_nested_pad[] = {
    { .p = { .buf = "xy", .tail = 7 }, .after = 1 },
    { 0 },
};
static struct NestedPad g_nested_elided = { 'Q', "zz", 0, 5, 'E', 8 };

/* Exercise fill_global_designator_bytes anon lookup, byte-buffer int ptr literal, and intptr sym offsets */
static union {
    struct { int vals[3]; };
    char b;
} g_anon_u = { .vals[1] = 7 };
static union PtrOrInt g_union_int_ptr = { .p = (const void *)0x1234UL };
static uintptr_t g_u_field = (uintptr_t)&g_outer.a.vals[2];
static uintptr_t g_u_arr_decay = (uintptr_t)g_outer.a.vals;
static uintptr_t g_u_rev_idx = (uintptr_t)&2[g_arr];
static uintptr_t g_u_str = (uintptr_t)"u-str";
static uintptr_t g_u_add_l = (uintptr_t)(g_arr + 2);
static uintptr_t g_u_add_r = (uintptr_t)(2 + g_arr);
static uintptr_t g_u_sub = (uintptr_t)(g_arr + 4 - 1);
static uintptr_t g_u_byte_l = (uintptr_t)(4 + (uintptr_t)&g_arr[0]);
static uintptr_t g_u_byte_r = (uintptr_t)((uintptr_t)&g_arr[2] - 4);
static uintptr_t g_u_ptr_mem = (uintptr_t)&(((struct Outer *)&g_outer)->tag);
static int g_zero_list = { 0 };
static int g_empty_scalar = {};

/* Exercise fill_global_array_bytes string in byte-buffer union and nested array fallback */
static union {
    char mat[2][4];
    int dummy;
} g_mat_union = { .mat = { "ab", "cd" } };
static struct StrSlot g_str_elided_slots[2] = { "m", "nop" };
struct RecWithUnion {
    int k;
    union { const void *p; int i; } u;
};
static struct RecWithUnion g_rec_union = { 12, { .p = &g_arr[1] } };
static struct StrSlot g_desig_short[] = {
    [0].buf = "q",
    [1] = { "rs" },
    [2] = { 0 },
};

/* Exercise finalize_global_record_slots and finalize_global_array_slots via union-with-reloc + padding + ZeroInit */
struct UnionPadRec {
    char lead;
    union { const void *p; int i; } u;
    int zero_mid;
    int tail;
    char end_pad;
};
static struct UnionPadRec g_upad_rec = {
    .lead = 'U',
    .u = { .p = "reloc-u" },
    .tail = 77,
};
static struct UnionPadRec g_upad_arr[] = {
    { .lead = 'X', .u = { .p = "first" }, .tail = 1 },
    { .lead = 'Y', .tail = 2 },
    { 0 },
};
static struct RecWithUnion g_rec_union_arr[] = {
    { .k = 1, .u = { .p = "aa" } },
    { .k = 2 },
    { 0 },
};
static struct RecWithUnion g_rec_union_elided = { 9, 0 };
/* Exercise compute_global_array_len + count_flat_scalars on flexible array member */
struct FamFlat {
    int n;
    struct FlatUnit items[];
};
static struct FamFlat g_fam_flat = { .n = 2, .items = { 1, 2, 3, 4, 5, 6 } };
/* Exercise resolve_global_addr / resolve_global_ptr_offset branches */
static const char *g_p_str_add = "abcdef" + 2;
static int *g_p_cl_add = (int[]){ 10, 20, 30 } + 1;
static int *g_p_rev_add = 2 + g_arr;
static int *g_p_arr_sub = g_arr - 0;
static int *g_p_deref = &*g_arr;
static int *g_p_deref_add = &(*(g_arr + 2));
static int *g_p_idx_rev = &1[g_arr];
static int *g_p_ptr_mem = &((struct SmallPair *)&g_pairs[0])->b;
static int *g_p_arr_ident = g_arr;
static int *g_p_nested_cl = &((struct SmallPair){ 31, 41 }).a;
static struct SmallPair g_cl_struct = (struct SmallPair){ 7, 8 };
static union {
    struct { struct { int x; int y; }; int z; };
    char c;
} g_deep_anon = { .y = 42 };
static struct PackedReloc g_packed_arr[] = {
    { .tag = 1, .p = &g_arr[0], .mid = 'a', .s = "pa" },
    { .tag = 2 },
    { 0 },
};

/* Natural-layout struct with union reloc triggers finalize_global_record_slots & finalize_global_array_slots */
struct NatUnionPad {
    char a;
    int x;
    union { const void *p; char s[8]; } u;
    int zero_mid;
    int tail;
    char end;
};
static struct NatUnionPad g_nat_upad = {
    .a = 'N',
    .x = 3,
    .u = { .p = "nat-u" },
    .tail = 88,
};
static struct NatUnionPad g_nat_upad_arr[] = {
    { .a = 'A', .x = 1, .u = { .p = "n1" }, .tail = 10 },
    { .a = 'B', .x = 2, .u = { .s = "hi" }, .tail = 20 },
    { 0 },
};
struct NatUnionShort {
    union { const void *p; char s[8]; } u;
    int k;
};
static struct NatUnionShort g_nat_short = { .u = { .s = "ab" }, .k = 5 };
struct NatWrap {
    struct NatUnionPad inner;
    int after;
};
static struct NatWrap g_nat_wrap_ok = {
    .inner = { .a = 'W', .x = 4, .u = { .p = "wrap" }, .tail = 9 },
    .after = 12,
};

/* 1-field structs have fields.len() == rec.fields.len() == 1 even when abi_layouts wraps them,
 * genuinely triggering finalize_global_record_slots (lines 588-670) and finalize_global_array_slots (546-568). */
struct SingleUnion {
    union { const void *p; int i; } u;
};
static struct SingleUnion g_single_u = { .u = { .p = "su-str" } };
static struct SingleUnion g_single_u_arr[3] = {
    [0] = { .u = { .p = "su1" } },
    [2] = { .u = { .i = 7 } },
};
static struct SingleUnion g_arr_fallback[2] = {
    [0].u.p = "ab",
    [0].u.i = 9,
    [1].u.p = "cd",
};
static struct SingleUnion g_arr_range_err[3] = {
    [0 ... 1].u.p = "rx",
    [2].u.i = 5,
};
static struct {
    struct {
        union {
            struct { int x; int y; };
            char c;
        } u;
    };
    int z;
} g_anon_desig_nested = { .u.y = 12, .z = 3 };
static struct {
    int n;
    struct { int v; } a[];
} g_fam_desig_resize = { .n = 3, .a[1 ... 2].v = 7 };
struct SingleFam {
    int items[];
};
static struct SingleFam g_single_fam = { .items = { 10, 20, 30 } };
struct WithFloat {
    double d;
    int a;
};
static struct WithFloat g_wf_arr[2] = { [0].a = 5 };
static struct SingleUnion g_arr_fallback2[2] = {
    [0] = { .u = { .p = "ab" } },
    [0].u.i = 9,
};
static struct SingleUnion g_rec_fallback = {
    .u = { .p = "ab" },
    .u.i = 11,
};
static struct {
    struct { int m[2][2]; };
    char c;
} g_anon_mat = { .m = { 1, 2, 3, 4 }, .c = 'Z' };
static struct SingleFam g_sf_zero = { .items = {} };

int main(void) {
    if (g_outer.a.vals[0] != 0 || g_outer.a.vals[1] != 7 || g_outer.a.vals[2] != 7 || g_outer.a.vals[3] != 9) return 1;
    if (strcmp(g_outer.a.label, "lbl") != 0) return 2;
    if (g_outer.x != 11) return 101;
    if (g_outer.y != 22) return 102;
    if (g_outer.mat[1][1] != 4) return 103;
    if (g_outer.tag != 55) return 104;
    if (g_pairs[0].a != 1 || g_pairs[1].b != 4 || g_pairs[2].a != 5 || g_pairs[2].b != 6) return 4;
    if (g_elided_outer.a.vals[3] != 4 || strcmp(g_elided_outer.a.label, "elided") != 0 || g_elided_outer.tag != 70) return 5;
    if (strcmp(g_char_grid[0], "ab") != 0 || strcmp(g_char_grid[1], "cd") != 0) return 6;
    if (g_char_bytes[0] != 'x' || g_char_bytes[1] != 0 || g_char_bytes[2] != 'z' || g_char_bytes[3] != 42) return 7;
    if (g_w16[0] != 'h' || g_w16[1] != 'i' || g_w16[2] != 0) return 8;
    if (g_w32[0] != 'o' || g_w32[1] != 'k' || g_w32[2] != '!' || g_w32[3] != 0) return 9;
    if (strcmp(g_str_table[2], "two") != 0) return 10;
    if (g_packed.tag != 0x5a || *g_packed.p != 30 || g_packed.mid != 'M' || strcmp(g_packed.s, "packed-str") != 0) return 11;
    if (*(const int *)g_reloc_list[0] != 30) return 12;
    if (*(const int *)g_reloc_list[1] != 55) return 13;
    if (*(const int *)g_reloc_list[2] != 9) return 14;
    if (*(const int *)g_reloc_list[3] != 99) return 15;
    if ((uintptr_t)g_reloc_list[4] != 0x1234UL || g_reloc_list[5] != (const void *)0) return 16;
    if (strcmp((const char *)g_reloc_list[6], "inline-str") != 0) return 17;
    if (*(const int *)g_reloc_list[7] != 4) return 18;
    if (*(const int *)g_reloc_list[8] != 50 || *(const int *)g_reloc_list[9] != 30 || *(const int *)g_reloc_list[10] != 50) return 19;
    if (*(const int *)g_ptr_as_int != 55 || *(const int *)g_int_from_sym_sub != 40) return 20;
    if (g_bool_t != 1 || g_bool_f != 0) return 21;
    if (g_cl_ptr[0] != 101 || g_cl_ptr[2] != 303) return 22;
    if (g_inners[1].vals[0] != 3 || g_inners[1].vals[1] != 3 || g_inners[1].vals[2] != 4 || strcmp(g_inners[1].label, "one") != 0) return 23;
    if (g_inners[2].vals[0] != 6 || g_inners[2].vals[1] != 8) return 24;
    if (g_bits.a != 5 || g_bits.b != 17 || g_bits.c != -3 || strcmp(g_bits.s, "bits") != 0 || g_bits.tail != 77) return 25;
    if (strcmp((const char *)g_union_ptr.p, "u-ptr") != 0) return 26;
    if (g_union_overwrite_int.u != 0x11223344UL) return 27;
    if (strcmp(g_union_overwrite_sub.bytes, "ABCDEFG") != 0) return 28;
    if (g_union_overwrite_bf.i != 9) return 29;
    if (g_fam_str.len != 5 || strcmp(g_fam_str.data, "hello") != 0) return 30;
    if (g_fam_arr.count != 4 || g_fam_arr.items[0] != 6 || g_fam_arr.items[1] != 12 || g_fam_arr.items[3] != 12) return 31;
    if (g_mixed[0].c != 'A' || g_mixed[0].v != 1 || g_mixed[1].c != 0 || g_mixed[1].v != 2 || g_mixed[2].v != 0) return 32;
    if (g_flat_unsized[0].u.a != 3 || g_flat_unsized[1].arr[1] != 5 || g_flat_unsized[1].u.a != 6) return 33;
    if (strcmp(g_str_slots[0].buf, "a") != 0 || g_str_slots[1].buf[0] != 'b' || g_str_slots[2].buf[0] != 0) return 34;
    if (g_pad_rec.c != 'P' || strcmp(g_pad_rec.buf, "hi") != 0 || g_pad_rec.z != 0 || g_pad_rec.tail != 99 || g_pad_rec.end != 0) return 35;
    if (strcmp(g_nested_pad[0].p.buf, "xy") != 0 || g_nested_pad[0].p.tail != 7 || g_nested_pad[0].after != 1 || g_nested_pad[1].after != 0) return 36;
    if (g_nested_elided.p.c != 'Q' || strcmp(g_nested_elided.p.buf, "zz") != 0 || g_nested_elided.p.tail != 5 || g_nested_elided.after != 8) return 37;
    if (g_anon_u.vals[1] != 7 || g_union_int_ptr.u != 0x1234UL) return 38;
    if (*(const int *)g_u_field != 7 || *(const int *)g_u_arr_decay != 0 || *(const int *)g_u_rev_idx != 30) return 39;
    if (strcmp((const char *)g_u_str, "u-str") != 0) return 40;
    if (*(const int *)g_u_add_l != 30 || *(const int *)g_u_add_r != 30 || *(const int *)g_u_sub != 40) return 41;
    if (*(const int *)g_u_byte_l != 20 || *(const int *)g_u_byte_r != 20 || *(const int *)g_u_ptr_mem != 55) return 42;
    if (g_zero_list != 0 || g_empty_scalar != 0) return 43;
    if (strcmp(g_mat_union.mat[0], "ab") != 0 || strcmp(g_mat_union.mat[1], "cd") != 0) return 44;
    if (strcmp(g_str_elided_slots[0].buf, "m") != 0 || strcmp(g_str_elided_slots[1].buf, "nop") != 0) return 45;
    if (g_rec_union.k != 12 || *(const int *)g_rec_union.u.p != 20) return 46;
    if (strcmp(g_desig_short[0].buf, "q") != 0 || strcmp(g_desig_short[1].buf, "rs") != 0) return 47;
    if (g_upad_rec.lead != 'U' || strcmp((const char *)g_upad_rec.u.p, "reloc-u") != 0 || g_upad_rec.zero_mid != 0 || g_upad_rec.tail != 77 || g_upad_rec.end_pad != 0) return 48;
    if (g_upad_arr[0].lead != 'X' || strcmp((const char *)g_upad_arr[0].u.p, "first") != 0 || g_upad_arr[1].lead != 'Y' || g_upad_arr[2].tail != 0) return 49;
    if (g_rec_union_arr[0].k != 1 || strcmp((const char *)g_rec_union_arr[0].u.p, "aa") != 0 || g_rec_union_arr[1].k != 2 || g_rec_union_arr[2].k != 0) return 50;
    if (g_rec_union_elided.k != 9 || g_fam_flat.n != 2 || g_fam_flat.items[0].u.a != 3 || g_fam_flat.items[1].u.a != 6) return 51;
    if (strcmp(g_p_str_add, "cdef") != 0 || *g_p_cl_add != 20 || *g_p_rev_add != 30 || *g_p_arr_sub != 10) return 52;
    if (*g_p_deref != 10 || *g_p_deref_add != 30 || *g_p_idx_rev != 20 || *g_p_ptr_mem != 2 || *g_p_arr_ident != 10 || *g_p_nested_cl != 31) return 53;
    if (g_cl_struct.a != 7 || g_cl_struct.b != 8 || g_deep_anon.y != 42) return 54;
    if (g_packed_arr[0].tag != 1 || *g_packed_arr[0].p != 10 || strcmp(g_packed_arr[0].s, "pa") != 0 || g_packed_arr[1].tag != 2 || g_packed_arr[2].tag != 0) return 55;
    if (g_nat_upad.a != 'N' || g_nat_upad.x != 3 || strcmp((const char *)g_nat_upad.u.p, "nat-u") != 0 || g_nat_upad.zero_mid != 0 || g_nat_upad.tail != 88 || g_nat_upad.end != 0) return 56;
    if (g_nat_upad_arr[0].a != 'A' || strcmp((const char *)g_nat_upad_arr[0].u.p, "n1") != 0 || strcmp(g_nat_upad_arr[1].u.s, "hi") != 0 || g_nat_upad_arr[2].tail != 0) return 57;
    if (strcmp(g_nat_short.u.s, "ab") != 0 || g_nat_short.k != 5) return 58;
    if (g_nat_wrap_ok.inner.a != 'W' || strcmp((const char *)g_nat_wrap_ok.inner.u.p, "wrap") != 0 || g_nat_wrap_ok.after != 12) return 59;
    if (strcmp((const char *)g_single_u.u.p, "su-str") != 0) return 60;
    if (strcmp((const char *)g_single_u_arr[0].u.p, "su1") != 0 || g_single_u_arr[1].u.i != 0 || g_single_u_arr[2].u.i != 7) return 61;
    if (g_single_fam.items[0] != 10 || g_single_fam.items[2] != 30) return 62;
    if (g_arr_fallback[0].u.i != 9 || strcmp((const char *)g_arr_fallback[1].u.p, "cd") != 0) return 63;
    if (strcmp((const char *)g_arr_range_err[0].u.p, "rx") != 0 || strcmp((const char *)g_arr_range_err[1].u.p, "rx") != 0 || g_arr_range_err[2].u.i != 5) return 64;
    if (g_anon_desig_nested.u.y != 12 || g_anon_desig_nested.z != 3) return 65;
    if (g_fam_desig_resize.n != 3 || g_fam_desig_resize.a[1].v != 7 || g_fam_desig_resize.a[2].v != 7) return 66;
    if (g_wf_arr[0].d != 0.0 || g_wf_arr[0].a != 5 || g_wf_arr[1].a != 0) return 67;
    if (g_arr_fallback2[0].u.i != 9 || g_rec_fallback.u.i != 11) return 68;
    if (g_anon_mat.m[0][0] != 1 || g_anon_mat.m[1][1] != 4 || g_anon_mat.c != 'Z') return 69;
    if (sizeof(g_sf_zero) != 0) return 70;
    return 0;
}
"#;
    let (code, stdout, stderr) = build_and_run("globinit", "gnu11", src, 0);
    assert_eq!(code, 0, "globinit failed: stdout={stdout} stderr={stderr}");

    // Exercise global init error paths cleanly.
    let bad_cases = [
        r#"int g_idx = 1; int g_arr[4] = {1,2,3,4}; int *p = &g_arr[g_idx];"#,
        r#"struct S { int x; }; int g = 1; int *p = &((struct S *)&g)->missing;"#,
        r#"int g = 1; int *p = (int *)(&g + g);"#,
        r#"struct S { int x; }; struct S s = { 1 }; int g_dyn = 2; int *p = (int *)((char *)&s + g_dyn);"#,
        r#"int *p = &missing_sym;"#,
    ];
    for (idx, bad_src) in bad_cases.iter().enumerate() {
        let err = try_build_c(&format!("globinit-err-{idx}"), "gnu11", bad_src)
            .expect_err("invalid global init must fail");
        assert!(!err.is_empty(), "case {idx} must report diagnostic");
    }
}

#[test]
fn test_v2_w5_5d_consteval_01_f80_casts_arith_and_ptr_const() {
    let src = r#"
#include <stdint.h>
#include <stddef.h>
#include <stdbool.h>

/* Extended-precision long double (f80 on x86_64) constant folding */
static long double ld_from_f32 = (long double)(1.5f);
static long double ld_from_f64 = (long double)(2.25);
static long double ld_from_int = (long double)(-7);
static long double ld_from_uint = (long double)(9u);
static long double ld_from_ld = (long double)(3.5L);
static long double ld_paren = ((+4.5L));
static long double ld_neg = -(2.5L);
static long double ld_add = 1.5f + 2.0L;
static long double ld_add_d = 1.5 + 2.0L;
static long double ld_add_i = 1 + 2.0L;
static long double ld_add_u = 1u + 2.0L;
static long double ld_add_ri = 1.5L + 2;
static long double ld_sub = 5.5L - 1.25L;
static long double ld_mul = 3.0L * 2.5L;
static long double ld_div = 7.0L / 2.0L;
static long double ld_cast_d_in_f80 = ((double)(1.5L)) + 2.0L;
static long double ld_cast_f_in_f80 = ((float)(1.5L)) + 2.0L;
static long double ld_cast_i_in_f80 = ((int)(1.5L)) + 2.0L;
static long double ld_tern_t = 1.0L ? 4.0L : 8.0L;
static long double ld_tern_f = 0.0L ? 4.0L : 8.0L;
static long double ld_plus_int = +3;
static long double ld_minus_int = -3;
static double d_from_ld = (double)(3.25L);
static double d_from_f32 = (double)(1.25f);
static float f_from_ld = (float)(2.75L);
static float f_from_d = (float)(1.5);
static int i_from_ld = (int)(-4.75L);
static unsigned int u_from_ld = (unsigned int)(6.25L);
static int i_from_d = (int)(-3.5);
static unsigned int u_from_d = (unsigned int)(5.5);
static _Bool b_from_ld_nz = (_Bool)(0.25L);
static _Bool b_from_ld_z = (_Bool)(0.0L);
static long double ld_via_d = (long double)((double)(float)(1.5L));

/* Constant expression operators: unary, float comparisons, int div/rem, char/bool/nullptr */
static int c_char = 'A';
static int c_bool = true;
static void *c_null = nullptr;
static int c_uplus_i = +5;
static double c_uplus_f = +2.5;
static int c_uminus_i = -5;
static int c_bitnot = ~0;
static int c_lognot = !0;
static int c_f_eq = (1.5 == 1.5);
static int c_f_ne = (1.5 != 2.5);
static int c_f_lt = (1.5 < 2.5);
static int c_f_le = (2.5 <= 2.5);
static int c_f_gt = (3.5 > 2.5);
static int c_f_ge = (2.5 >= 2.5);
static double c_f_add = 1.5 + 2.0;
static double c_f_sub = 5.0 - 1.5;
static double c_f_mul = 2.5 * 4.0;
static double c_f_div = 9.0 / 2.0;
static int c_sdiv = -10 / 3;
static unsigned int c_udiv = 10u / 3u;
static int c_srem = -10 % 3;
static unsigned int c_urem = 10u % 3u;
static int c_cmp_ge = (5 >= 5) + (5u >= 4u);
static uintptr_t c_ptr_add1 = (uintptr_t)((int *)0 + 2);
static uintptr_t c_ptr_add2 = (uintptr_t)(2 + (int *)0);
static uintptr_t c_ptr_sub1 = (uintptr_t)((int *)16 - 2);
static ptrdiff_t c_ptr_diff = (int *)16 - (int *)4;
static int c_and = (1 && 2) + (0 && (1 / 1));
static int c_or = (1 || (1 / 1)) + (0 || 3);
static int c_tern = 0 ? 1 : 2;
static int c_shl = 1 << 4;
static int c_shr_s = (-16) >> 2;
static unsigned int c_shr_u = 16u >> 2;

/* Global array with f80 inside struct to exercise write_scalar_const_bytes f80 + fill_global_value_bytes */
struct F80Box {
    long double ld;
    double d;
    float f;
    int i;
};
static struct F80Box g_f80_box = { .ld = 1.5L, .d = 2.5, .f = 3.5f, .i = 42 };

int main(void) {
    if (ld_from_f32 != 1.5L || ld_from_f64 != 2.25L || ld_from_int != -7.0L || ld_from_uint != 9.0L) return 1;
    if (ld_from_ld != 3.5L || ld_paren != 4.5L || ld_neg != -2.5L) return 2;
    if (ld_add != 3.5L || ld_add_d != 3.5L || ld_add_i != 3.0L || ld_add_u != 3.0L || ld_add_ri != 3.5L) return 3;
    if (ld_sub != 4.25L || ld_mul != 7.5L || ld_div != 3.5L) return 15;
    if (ld_cast_d_in_f80 != 3.5L || ld_cast_f_in_f80 != 3.5L || ld_cast_i_in_f80 != 3.0L) return 16;
    if (ld_tern_t != 4.0L || ld_tern_f != 8.0L || ld_plus_int != 3.0L || ld_minus_int != -3.0L) return 4;
    if (d_from_ld != 3.25 || d_from_f32 != 1.25 || f_from_ld != 2.75f || f_from_d != 1.5f) return 5;
    if (i_from_ld != -4 || u_from_ld != 6u || i_from_d != -3 || u_from_d != 5u || b_from_ld_nz != 1 || b_from_ld_z != 0 || ld_via_d != 1.5L) return 6;
    if (c_char != 65 || c_bool != 1 || c_null != (void *)0) return 7;
    if (c_uplus_i != 5 || c_uplus_f != 2.5 || c_uminus_i != -5 || c_bitnot != -1 || c_lognot != 1) return 8;
    if (!(c_f_eq && c_f_ne && c_f_lt && c_f_le && c_f_gt && c_f_ge)) return 9;
    if (c_f_add != 3.5 || c_f_sub != 3.5 || c_f_mul != 10.0 || c_f_div != 4.5) return 10;
    if (c_sdiv != -3 || c_udiv != 3u || c_srem != -1 || c_urem != 1u || c_cmp_ge != 2) return 11;
    if (c_ptr_add1 != 8 || c_ptr_add2 != 8 || c_ptr_sub1 != 8 || c_ptr_diff != 3) return 12;
    if (c_and != 1 || c_or != 2 || c_tern != 2 || c_shl != 16 || c_shr_s != -4 || c_shr_u != 4u) return 13;
    if (g_f80_box.ld != 1.5L || g_f80_box.d != 2.5 || g_f80_box.f != 3.5f || g_f80_box.i != 42) return 14;
    return 0;
}
"#;
    let (code, stdout, stderr) = build_and_run("consteval", "c23", src, 0);
    assert_eq!(code, 0, "consteval failed: stdout={stdout} stderr={stderr}");
}
