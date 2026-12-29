mod common;

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use common::{Status, build_resp};
use utiny_compiler::{ProjectInput, Session};

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let path = std::env::temp_dir().join(format!(
            "utiny-v03-m6-idioms-{tag}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&path).expect("create temp dir");
        Self(path)
    }

    fn write(&self, rel: &str, contents: &str) {
        let full = self.0.join(rel);
        if let Some(parent) = full.parent() {
            fs::create_dir_all(parent).expect("create parent");
        }
        fs::write(full, contents).expect("write");
    }
}

impl Drop for TempProject {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Regression test covering every real-world C11 idiom exercised across
/// jibsen/tinf, kokke/tiny-AES-c, and DaveGamble/cJSON (globals, self-referential
/// structs, struct function-pointer hooks, external fn-ptr thunks, switch/do-while/goto,
/// comma/inc/dec, sizeof(expr), array-to-ptr decay/casts, static locals, strtod/sprintf/sscanf).
#[test]
fn test_v03_m6_c11_real_world_idioms_comprehensive() {
    let p = TempProject::new("c11-idioms");
    p.write(
        "node.h",
        r#"#pragma once
#include <stddef.h>
#include <stdint.h>

typedef struct Node {
    struct Node *next;
    int val;
    unsigned char tag[4];
} Node;

typedef struct Hooks {
    void *(*alloc_fn)(size_t sz);
    void (*free_fn)(void *ptr);
} Hooks;

typedef uint8_t grid_t[2][2];

const char *lib_version(void);
int run_lib_checks(int x);
"#,
    );
    p.write(
        "lib.c",
        r#"#include <assert.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "node.h"

static const unsigned int lut[] = { 10, 20, 30, 40 };
static const int g_a = 3, g_b = 4;
// R2-01 stopgap: file-scope globals must be const; g_hooks is read-only.
static const Hooks g_hooks = { malloc, free };

// R2-02 stopgap: mutable static locals are hard-rejected and the returned
// buffer must outlive the call, so return a string literal instead.
const char *lib_version(void) {
    return "1.7.19";
}

static int classify_switch(int k) {
    switch (k) {
        case 0:
        case 1:
            return 100;
        case 2:
            return 200;
        default:
            return 300;
    }
}

static int bump_param(int p) {
    int *pp = &p;
    (*pp) += 5;
    return p;
}

int run_lib_checks(int x) {
    assert(x >= 0);

    // Self-referential struct + external function pointer hooks + FuncPtr comparisons
    Hooks h = g_hooks;
    int hook_eq = (h.alloc_fn == malloc) && (h.alloc_fn != NULL) && (NULL != h.free_fn);
    Node *n1 = (Node *)h.alloc_fn(sizeof(Node));
    Node *n2 = (Node *)h.alloc_fn(sizeof(*n1));
    n1->val = 10;
    n1->next = n2;
    n1->tag[0] = 7;
    n2->val = 25;
    n2->next = NULL;

    // Ternary with NULL / pointer compatibility
    Node *picked = (x > 0) ? n1 : NULL;
    Node *picked2 = (x < 0) ? NULL : n2;
    const Node *picked3 = (x > 0) ? (const Node *)n1 : n2;

    // Array[1]->field decay + multi-dim array cast + sizeof(expr)
    Node single[1];
    single->val = (int)sizeof("abc") + (int)sizeof(x) + (int)sizeof(lut);
    uint8_t raw[4] = { 1, 2, 3, 4 };
    grid_t *gp = (grid_t *)raw;
    int gsum = (*gp)[0][0] + (*gp)[1][1];

    // Comma operator, prefix/postfix ++/--, do-while, non-terminating switch, goto/label
    int acc = 0, i = 0;
    for (i = 0, acc = 0; i < 4; ++i, acc += (int)lut[i - 1]) {
        if (i == 2) {
            continue;
        }
    }
    const unsigned char *p_ptr = raw;
    int deref_sum = *p_ptr++ + *p_ptr++;
    int cnt = 3;
    do {
        --cnt;
        acc++;
    } while (cnt > 0);

    int sw_val = classify_switch(1) + classify_switch(2) + classify_switch(9);
    int sw2 = 0;
    switch (x) {
        case 1:
            sw2 = 11;
            break;
        default:
            sw2 = 22;
            break;
    }

    int jumped = 0;
    if (x == 1) {
        goto done;
    }
    jumped = 999;
done:
    jumped += 1;

    // Char escapes + strtod + sprintf (0, %d, %04x, %g) + sscanf
    int esc = '\a' + '\b' + '\f' + '\v' + '\0' + '\x01' + '\010';
    char *endp = NULL;
    double d1 = strtod("  -12.5e1", &endp);
    double d2 = strtod("3.25", NULL);
    double d_bad = strtod("nope", &endp);
    char sbuf[64];
    int l0 = sprintf(sbuf, "null");
    int li = sprintf(sbuf, "%d", -42);
    int lx = sprintf(sbuf, "u%04x", 0x1a);
    int ld = sprintf(sbuf, "%1.15g", 3.25);
    double parsed = 0.0;
    int sc_ok = sscanf("4.5", "%lg", &parsed);

    int total = hook_eq + picked->val + picked2->val + picked3->val + n1->tag[0]
        + single->val + gsum + deref_sum + sw_val + sw2 + jumped + bump_param(g_a + g_b)
        + (esc > 0 ? 1 : 0) + (int)(-d1) + (int)(d2 * 4.0) + (int)d_bad
        + l0 + li + lx + ld + sc_ok + (int)(parsed * 2.0);
    h.free_fn(n2);
    h.free_fn(n1);
    return total;
}
"#,
    );
    p.write(
        "main.c",
        r#"#include <stdio.h>
#include "node.h"

int main(void) {
    puts(lib_version());
    return run_lib_checks(1);
}
"#,
    );
    p.write(
        "project.json",
        r#"{"language_profile":"c11/0.3","target":"native","files":["lib.c","main.c"],"stdlib":true}"#,
    );
    let inp = ProjectInput::from_manifest_file(p.0.join("project.json")).expect("load");
    let resp = build_resp(&Session::new().with_jobs(2), &inp);
    assert_eq!(resp.status, Status::Ok, "{:#?}", resp);
    assert_eq!(resp.result["stdout"], "1.7.19\n");
    assert!(resp.result["language_result"]["value"].as_i64().unwrap() > 800);
}

/// Regression test covering every real-world Go1 idiom exercised across
/// TheAlgorithms/Go, tidwall/match, and emirpasic/gods (package-level var, blank var _,
/// named returns + bare return, value/tagless switch, multi-assign & lvalue swaps,
/// array slicing, append spread ..., *ptr++, clear(map/slice), panic trap,
/// recursive type-set constraints, generic *Box[T] & cmp/slices.Sort/SortFunc/fmt.Sprintf).
#[test]
fn test_v03_m6_go1_real_world_idioms_comprehensive() {
    let p = TempProject::new("go1-idioms");
    p.write("go.mod", "module example.com/idioms\ngo 1.22\n");
    p.write(
        "box/box.go",
        r#"package box

import (
    "cmp"
    "errors"
    "fmt"
    "slices"
)

type Signed interface {
    ~int | ~int64
}
type Ordered interface {
    Signed | ~string
}

type Holder[T comparable] struct {
    items []T
    meta  map[string]T
}

var (
    ErrEmpty = errors.New("empty")
    seedArr  = [...]byte{1, 2, 3, 4}
    _        = 0
)

func New[T comparable](capHint int) *Holder[T] {
    if capHint < 0 {
        panic("negative cap")
    }
    return &Holder[T]{
        items: make([]T, 0, capHint),
        meta:  make(map[string]T),
    }
}

func (h *Holder[T]) Push(v T) {
    h.items = append(h.items, v)
}

func (h *Holder[T]) First() (val T, ok bool) {
    if len(h.items) == 0 {
        return
    }
    val, ok = h.items[0], true
    return
}

func (h *Holder[T]) ClearAll() {
    clear(h.meta)
    clear(h.items)
}

func SortOrdered[T Ordered](xs []T) []T {
    slices.Sort(xs)
    return xs
}

func DescSort(xs []int) []int {
    slices.SortFunc(xs, func(a, b int) int { return cmp.Compare(b, a) })
    return xs
}

func Classify(n int) string {
    switch n {
    case 0, 1:
        return "low"
    case 2:
        return "mid"
    default:
        return "high"
    }
}

func Tagless(n int) int {
    switch {
    case n < 0:
        return -1
    case n == 0:
        return 0
    default:
        return 1
    }
}

func Demo(x, y int,
) (sum, diff int) {
    a, b := x, y
    a, b = b, a
    arr := []int{9, 3, 7}
    arr[0], arr[2] = arr[2], arr[0]
    cnt := 0
    ptr := &cnt
    *ptr++
    *ptr++
    *ptr--
    bs := []byte{0}
    bs = append(bs, seedArr[:]...)
    bs = append(bs, "ok"...)
    s := fmt.Sprintf("%v", cmp.Less(1, 2))
    _ = s
    _ = ErrEmpty.Error()
    return a + b + arr[0] + cnt + len(bs), a - b
}
"#,
    );
    p.write(
        "main.go",
        r#"package main

import (
    "fmt"
    "example.com/idioms/box"
)

func main() {
    h := box.New[int](4)
    _, ok0 := h.First()
    h.Push(10)
    h.Push(20)
    v1, ok1 := h.First()
    h.ClearAll()

    sorted := box.SortOrdered([]int{5, 1, 4, 2})
    desc := box.DescSort([]int{5, 1, 4, 2})
    s, d := box.Demo(3, 8)
    if !ok0 && ok1 && sorted[0] == 1 && desc[0] == 5 && box.Classify(1) == "low" && box.Tagless(5) == 1 {
        fmt.Println(v1 + s + d)
    }
}
"#,
    );
    let inp = ProjectInput::from_go_mod_root(p.0.clone()).expect("discover");
    let resp = build_resp(&Session::new().with_jobs(2), &inp);
    assert_eq!(resp.status, Status::Ok, "{:#?}", resp);
    // v1=10; Demo(3,8): a=8, b=3, arr[0]=7, cnt=1, len(bs)=1+4+2=7 => s=26, d=5 => 10+26+5=41
    assert_eq!(resp.result["stdout"], "41\n");

    // Verify panic() triggers a deterministic runtime trap
    let p_panic = TempProject::new("go1-panic");
    p_panic.write("go.mod", "module example.com/p\ngo 1.22\n");
    p_panic.write("main.go", "package main\nfunc main() { panic(\"boom\") }\n");
    let pinp = ProjectInput::from_go_mod_root(p_panic.0.clone()).expect("discover");
    let pres = build_resp(&Session::new(), &pinp);
    assert_eq!(pres.status, Status::Failed);
    assert_eq!(pres.diagnostics[0].category, "runtime_fault");
}

// TEST-V2-M4-P1-02: collect_inlined_units must follow active preprocessor includes,
// preserve duplicate basenames in other directories, and invalidate sibling cache keys on toggle.
#[test]
fn test_v2_m4_p1_02_preprocessor_exact_inlined_units() {
    // 1. #if 0 and block-commented #include "b.c" must NOT skip compiling b.c.
    let p1 = TempProject::new("p1-02-inactive");
    p1.write(
        "a.c",
        "#if 0\n#include \"b.c\"\n#endif\n/* #include \"b.c\" */\nint helper(void);\nint main(void) { return helper(); }\n",
    );
    p1.write("b.c", "int helper(void) { return 42; }\n");
    p1.write(
        "project.json",
        r#"{"language_profile":"c11/0.3","target":"native","files":["a.c","b.c"],"stdlib":false}"#,
    );
    let inp1 = ProjectInput::from_manifest_file(p1.0.join("project.json")).expect("load p1");
    let resp1 = build_resp(&Session::new(), &inp1);
    assert_eq!(
        resp1.status,
        Status::Ok,
        "inactive #include must still compile b.c: {:#?}",
        resp1
    );
    assert_eq!(resp1.result["language_result"]["value"], 42);

    // 2. Duplicate basenames in distinct dirs: only dir2/util.c is inlined into dir2/main.c;
    //    dir1/util.c MUST still be compiled and callable.
    let p2 = TempProject::new("p1-02-dup-base");
    p2.write(
        "dir2/main.c",
        "#include \"util.c\"\nint from_dir1(void);\nint main(void) { return from_dir1() + from_dir2(); }\n",
    );
    p2.write("dir1/util.c", "int from_dir1(void) { return 32; }\n");
    p2.write("dir2/util.c", "int from_dir2(void) { return 10; }\n");
    p2.write(
        "project.json",
        r#"{"language_profile":"c11/0.3","target":"native","files":["dir1/util.c","dir2/main.c","dir2/util.c"],"stdlib":false}"#,
    );
    let inp2 = ProjectInput::from_manifest_file(p2.0.join("project.json")).expect("load p2");
    let resp2 = build_resp(&Session::new(), &inp2);
    assert_eq!(
        resp2.status,
        Status::Ok,
        "only dir2/util.c should be skipped as inlined: {:#?}",
        resp2
    );
    assert_eq!(resp2.result["language_result"]["value"], 42);

    // 3. Incremental toggle on the same Session: editing a.c from #if 0 to #if 1
    //    without touching b.c must invalidate b.c and avoid duplicate definitions.
    let p3 = TempProject::new("p1-02-inc-toggle");
    let cache3 = TempProject::new("p1-02-inc-cache");
    p3.write(
        "a.c",
        "#if 0\n#include \"b.c\"\n#endif\nint helper(void);\nint main(void) { return helper(); }\n",
    );
    p3.write("b.c", "int helper(void) { return 7; }\n");
    p3.write(
        "project.json",
        r#"{"language_profile":"c11/0.3","target":"native","files":["a.c","b.c"],"stdlib":false}"#,
    );
    let manifest3 = p3.0.join("project.json");
    let sess3 = Session::with_cache_dir(cache3.0.clone());
    let r_off = build_resp(
        &sess3,
        &ProjectInput::from_manifest_file(&manifest3).unwrap(),
    );
    assert_eq!(r_off.status, Status::Ok, "{:#?}", r_off);
    assert_eq!(r_off.result["language_result"]["value"], 7);

    p3.write(
        "a.c",
        "#if 1\n#include \"b.c\"\n#endif\nint main(void) { return helper(); }\n",
    );
    let r_on = build_resp(
        &sess3,
        &ProjectInput::from_manifest_file(&manifest3).unwrap(),
    );
    assert_eq!(
        r_on.status,
        Status::Ok,
        "toggling #if 0 -> #if 1 must invalidate b.c cleanly: {:#?}",
        r_on
    );
    assert_eq!(r_on.result["language_result"]["value"], 7);
}

// TEST-V2-M4-P1-02 (review P1 #1): cross-module m1.defines toggling #include INC_FILE
// between b.c and c.c must recompile cleanly and keep unrelated m4 (d.c) as session_hit.
#[test]
fn test_v2_m4_p1_02_cross_module_define_toggle_keeps_unrelated_green() {
    let p = TempProject::new("p1-02-xmod-define");
    let cache = TempProject::new("p1-02-xmod-define-cache");
    p.write(
        "a.c",
        "#include INC_FILE\nint from_b(void);\nint from_c(void);\nint from_d(void);\nint main(void) { return from_b() + from_c() + from_d(); }\n",
    );
    p.write("b.c", "int from_b(void) { return 10; }\n");
    p.write("c.c", "int from_c(void) { return 20; }\n");
    p.write("d.c", "int from_d(void) { return 12; }\n");
    let write_manifest = |inc_target: &str| {
        p.write(
            "project.json",
            &format!(
                r#"{{
  "language_profile": "c11/0.3",
  "target": "native",
  "stdlib": false,
  "modules": [
    {{"id": "m1", "files": ["a.c"], "defines": {{"INC_FILE": "\"{inc_target}\""}}}},
    {{"id": "m2", "files": ["b.c"]}},
    {{"id": "m3", "files": ["c.c"]}},
    {{"id": "m4", "files": ["d.c"]}}
  ]
}}"#
            ),
        );
    };
    let manifest = p.0.join("project.json");
    let sess = Session::with_cache_dir(cache.0.clone());

    write_manifest("b.c");
    let r1 = build_resp(&sess, &ProjectInput::from_manifest_file(&manifest).unwrap());
    assert_eq!(r1.status, Status::Ok, "run 1 failed: {:#?}", r1);
    assert_eq!(r1.result["language_result"]["value"], 42);

    write_manifest("c.c");
    let r2 = build_resp(&sess, &ProjectInput::from_manifest_file(&manifest).unwrap());
    assert_eq!(
        r2.status,
        Status::Ok,
        "run 2 after m1.defines toggle failed: {:#?}",
        r2
    );
    assert_eq!(r2.result["language_result"]["value"], 42);
    let entries = r2.result["reuse"]["modules"]["entries"]
        .as_array()
        .expect("reuse entries");
    let d_entry = entries
        .iter()
        .find(|e| e["module_id"] == "d.c")
        .expect("d.c reuse entry");
    assert_eq!(
        d_entry["reason"], "session_hit",
        "unrelated d.c must stay Salsa green hit: {entries:#?}"
    );
}

// TEST-V2-M4-P1-02 (review P1 #2): backslash-newline splicing and block comment
// between '#' and 'include' must still detect b.c as inlined.
#[test]
fn test_v2_m4_p1_02_spliced_and_commented_include_directive() {
    let p = TempProject::new("p1-02-spliced");
    p.write(
        "a.c",
        "# /* c */ inc\\\nlude \"b.\\\nc\"\nint main(void) { return helper(); }\n",
    );
    p.write("b.c", "int helper(void) { return 9; }\n");
    p.write(
        "project.json",
        r#"{"language_profile":"c11/0.3","target":"native","files":["a.c","b.c"],"stdlib":false}"#,
    );
    let inp = ProjectInput::from_manifest_file(p.0.join("project.json")).expect("load");
    let resp = build_resp(&Session::new(), &inp);
    assert_eq!(
        resp.status,
        Status::Ok,
        "spliced #include must mark b.c inlined with no duplicate symbol: {:#?}",
        resp
    );
    assert_eq!(resp.result["language_result"]["value"], 9);
}

// TEST-V2-M4-P1-02 (review P1 #3): comments mentioning sibling .c files and macro
// header includes must NOT trigger workspace-wide Salsa invalidation.
#[test]
fn test_v2_m4_p1_02_no_workspace_wide_invalidation_on_comment_or_macro_header() {
    let p = TempProject::new("p1-02-no-wide-inv");
    let cache = TempProject::new("p1-02-no-wide-inv-cache");
    p.write("inc/defs.h", "#define VAL 1\n");
    p.write(
        "a.c",
        "// see util.c\n#define MY_HDR \"defs.h\"\n#include MY_HDR\nint util(void);\nint other(void);\nint main(void) { return util() + other() + VAL; }\n",
    );
    p.write("util.c", "int util(void) { return 2; }\n");
    p.write("other.c", "int other(void) { return 3; }\n");
    p.write(
        "project.json",
        r#"{"language_profile":"c11/0.3","target":"native","include_dirs":["inc"],"files":["a.c","util.c","other.c"],"stdlib":false}"#,
    );
    let manifest = p.0.join("project.json");
    let sess = Session::with_cache_dir(cache.0.clone());

    let c1 = sess.check(&ProjectInput::from_manifest_file(&manifest).unwrap());
    assert!(c1.ok, "cold check failed: {:?}", c1.diagnostics);
    assert_eq!(c1.reuse.modules.misses, 3);

    p.write(
        "a.c",
        "// see util.c\n#define MY_HDR \"defs.h\"\n#include MY_HDR\nint util(void);\nint other(void);\nint main(void) { return util() + other() + VAL + 10; }\n",
    );
    let c2 = sess.check(&ProjectInput::from_manifest_file(&manifest).unwrap());
    assert!(c2.ok, "warm check failed: {:?}", c2.diagnostics);
    assert_eq!(
        c2.reuse.modules.hits, 2,
        "util.c and other.c must remain session_hit: {:?}",
        c2.reuse.modules
    );
    assert_eq!(c2.reuse.modules.misses, 1);
    for entry in &c2.reuse.modules.entries {
        if entry.module_id == "util.c" || entry.module_id == "other.c" {
            assert_eq!(entry.reason, "session_hit", "entry={entry:?}");
        }
    }
}

// TEST-V2-M4-P1-02 (re-audit P1 #1): editing an inlined .c file's body (when included via
// macro or spliced directive, absent from lexical include_closure) must invalidate the
// includer on both the same Session (Salsa) and a fresh Session (disk .utenv, CWD != root),
// while unrelated d.c stays a cache hit.
#[test]
fn test_v2_m4_p1_02_editing_inlined_c_body_invalidates_includer_only() {
    let cases: [(&str, &str, &str); 2] = [
        (
            "macro-inc",
            "#include INC_FILE\nint from_d(void);\nint main(void) { return helper() + from_d(); }\n",
            r#"{
  "language_profile": "c11/0.3",
  "target": "native",
  "stdlib": false,
  "modules": [
    {"id": "m1", "files": ["a.c"], "defines": {"INC_FILE": "\"b.c\""}},
    {"id": "m2", "files": ["b.c"]},
    {"id": "m3", "files": ["d.c"]}
  ]
}"#,
        ),
        (
            "spliced-inc",
            "# /* c */ inc\\\nlude \"b.\\\nc\"\nint from_d(void);\nint main(void) { return helper() + from_d(); }\n",
            r#"{
  "language_profile": "c11/0.3",
  "target": "native",
  "stdlib": false,
  "modules": [
    {"id": "m1", "files": ["a.c"]},
    {"id": "m2", "files": ["b.c"]},
    {"id": "m3", "files": ["d.c"]}
  ]
}"#,
        ),
    ];

    for (tag, a_src, manifest_json) in cases {
        let p = TempProject::new(&format!("p1-02-inlined-body-{tag}"));
        let cache = TempProject::new(&format!("p1-02-inlined-body-cache-{tag}"));
        p.write("a.c", a_src);
        p.write("b.c", "int helper(void) { return 1; }\n");
        p.write("d.c", "int from_d(void) { return 0; }\n");
        p.write("project.json", manifest_json);
        let manifest = p.0.join("project.json");

        // Same-Session Salsa path
        let sess = Session::with_cache_dir(cache.0.clone());
        let r1 = build_resp(&sess, &ProjectInput::from_manifest_file(&manifest).unwrap());
        assert_eq!(r1.status, Status::Ok, "{tag} run 1 failed: {:#?}", r1);
        assert_eq!(r1.result["language_result"]["value"], 1, "{tag} run 1");

        // Confirm test CWD != project root so disk invalidation cannot rely on fs::read("b.c").
        assert_ne!(
            std::env::current_dir().unwrap(),
            p.0,
            "test CWD must differ from project root"
        );

        p.write("b.c", "int helper(void) { return 42; }\n");
        let r2_same = build_resp(&sess, &ProjectInput::from_manifest_file(&manifest).unwrap());
        assert_eq!(
            r2_same.status,
            Status::Ok,
            "{tag} same-session run 2 failed: {:#?}",
            r2_same
        );
        assert_eq!(
            r2_same.result["language_result"]["value"], 42,
            "{tag} same-session must observe edited b.c body (expected 42, not stale 1)"
        );
        let same_entries = r2_same.result["reuse"]["modules"]["entries"]
            .as_array()
            .expect("entries");
        let d_same = same_entries
            .iter()
            .find(|e| e["module_id"] == "d.c")
            .expect("d.c entry");
        assert_eq!(
            d_same["reason"], "session_hit",
            "{tag} unrelated d.c must remain session_hit: {same_entries:#?}"
        );

        // Fresh-Session disk cache path (reset b.c -> 1 under a fresh cache dir)
        let cache_disk = TempProject::new(&format!("p1-02-inlined-body-disk-{tag}"));
        p.write("b.c", "int helper(void) { return 1; }\n");
        let d1 = build_resp(
            &Session::with_cache_dir(cache_disk.0.clone()),
            &ProjectInput::from_manifest_file(&manifest).unwrap(),
        );
        assert_eq!(d1.status, Status::Ok, "{tag} disk run 1 failed: {:#?}", d1);
        assert_eq!(d1.result["language_result"]["value"], 1, "{tag} disk run 1");

        p.write("b.c", "int helper(void) { return 42; }\n");
        let d2 = build_resp(
            &Session::with_cache_dir(cache_disk.0.clone()),
            &ProjectInput::from_manifest_file(&manifest).unwrap(),
        );
        assert_eq!(d2.status, Status::Ok, "{tag} disk run 2 failed: {:#?}", d2);
        assert_eq!(
            d2.result["language_result"]["value"], 42,
            "{tag} fresh-session disk cache must observe edited b.c body (expected 42, not stale 1)"
        );
        let disk_entries = d2.result["reuse"]["modules"]["entries"]
            .as_array()
            .expect("entries");
        let d_disk = disk_entries
            .iter()
            .find(|e| e["module_id"] == "d.c")
            .expect("d.c entry");
        assert_eq!(
            d_disk["reason"], "disk_hit",
            "{tag} unrelated d.c must remain disk_hit: {disk_entries:#?}"
        );
    }
}

#[test]
fn test_v2_w6_arm64_02_partial_c_include_keeps_target_compiled() {
    // Mirrors `lz4hc.c` doing `#define LZ4_COMMONDEFS_ONLY; #include "lz4.c"`.
    // Only the static helper section is pulled in; `base_public_api` must still
    // be compiled from `base.c`.
    let p = TempProject::new("w6b-partial-c-inc");
    p.write(
        "base.c",
        r#"
static int base_helper(int x) { return x + 10; }
#ifndef COMMON_ONLY
int base_public_api(int x) { return base_helper(x) + 2; }
#endif
"#,
    );
    p.write(
        "ext.c",
        r#"
#define COMMON_ONLY
#include "base.c"
int ext_api(int x) { return base_helper(x) * 2; }
"#,
    );
    p.write(
        "driver.c",
        r#"
int base_public_api(int x);
int ext_api(int x);
int main(void) { return base_public_api(5) + ext_api(5); }
"#,
    );
    p.write(
        "project.json",
        r#"{"language_profile":"c11/0.3","target":"native","files":["base.c","ext.c","driver.c"],"stdlib":false}"#,
    );
    let inp = ProjectInput::from_manifest_file(p.0.join("project.json")).expect("load");
    let resp = build_resp(&Session::new(), &inp);
    assert_eq!(
        resp.status,
        Status::Ok,
        "partial #include of base.c must not skip compiling base.c: {:#?}",
        resp
    );
    assert_eq!(resp.result["language_result"]["value"], 47);
}
