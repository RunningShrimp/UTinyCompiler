mod common;

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use common::{Status, build_resp, check_resp};
use serde_json::json;
use utiny_compiler::{ProjectInput, Session};

struct TempProject(PathBuf);

impl TempProject {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let path = std::env::temp_dir().join(format!(
            "utiny-v06-go127-{}-{}",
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

    fn manifest(&self, profile: &str, files: &[&str]) -> ProjectInput {
        let manifest = json!({
            "language_profile": profile,
            "target": "utiny-vm64-v2",
            "stdlib": true,
            "modules": [
                { "id": "main", "files": files }
            ]
        });
        self.write("project.json", &manifest.to_string());
        ProjectInput::from_manifest_file(self.0.join("project.json")).expect("load manifest")
    }
}

impl Drop for TempProject {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn run_go_profile(profile: &str, code: &str) -> String {
    let p = TempProject::new();
    p.write("main.go", code);
    let input = p.manifest(profile, &["main.go"]);
    let session = Session::new();
    let resp = build_resp(&session, &input);
    assert_eq!(
        resp.status,
        Status::Ok,
        "profile={profile} failed: {:?}",
        resp.diagnostics
    );
    resp.result["stdout"].as_str().unwrap_or("").to_owned()
}

// TEST-STD-GO-DEFER-PANIC-RECOVER: LIFO defer, eager arg eval, named return mutation, panic + recover
#[test]
fn test_std_go_defer_panic_and_recover() {
    let code = r#"package main

import "fmt"

func lifoAndNamed() (res int) {
    x := 10
    defer func(v int) {
        fmt.Println("d1", v, res)
        res += v
    }(x)
    x = 99
    defer func() {
        fmt.Println("d2", x, res)
        res *= 2
    }()
    return 5
}

func safeCall() (caught string) {
    defer func() {
        if r := recover(); r != nil {
            caught = fmt.Sprintf("recovered:%v", r)
        }
    }()
    panic("boom")
}

func main() {
    v := lifoAndNamed()
    fmt.Println("res", v)
    fmt.Println(safeCall())
}
"#;
    for profile in ["go1/0.3", "go1.27/0.4"] {
        let out = run_go_profile(profile, code);
        assert_eq!(
            out, "d2 99 5\nd1 10 10\nres 20\nrecovered:boom\n",
            "profile={profile}"
        );
    }
}

// TEST-STD-GO-CONTROL-RANGE: fallthrough, labeled break/continue, string & fixed-array for range, if/switch multi-val init
#[test]
fn test_std_go_control_flow_and_string_array_range() {
    let code = r#"package main

import "fmt"

func main() {
    acc := 0
    switch 1 {
    case 1:
        acc += 10
        fallthrough
    case 2:
        acc += 5
    case 3:
        acc += 100
    }

    hits := 0
outer:
    for i := 0; i < 4; i++ {
        for j := 0; j < 4; j++ {
            if j == 2 {
                continue outer
            }
            if i == 3 && j == 1 {
                break outer
            }
            hits++
        }
    }

    runes := 0
    for idx, r := range "Aé!" {
        runes += idx + int(r)
    }

    arr := [3]int{4, 5, 6}
    arrSum := 0
    for i, v := range arr {
        arrSum += i + v
    }

    m := map[string]int{"k": 7}
    mv := 0
    if v, ok := m["k"]; ok {
        mv = v
    }
    fmt.Println(acc, hits, runes, arrSum, mv)
}
"#;
    for profile in ["go1/0.3", "go1.27/0.4"] {
        let out = run_go_profile(profile, code);
        // acc=15, hits=2+2+2+1=7, runes=(0+65)+(1+233)+(3+33)=335, arrSum=(0+4)+(1+5)+(2+6)=18, mv=7
        assert_eq!(out, "15 7 335 18 7\n", "profile={profile}");
    }
}

// TEST-STD-GO-VARIADIC-DECL-LIT: grouped var (...), variadic user/generic functions, omitted-type nested composite literals, self-ref types
#[test]
fn test_std_go_variadic_grouped_var_nested_literals_and_self_ref() {
    let code = r#"package main

import "fmt"

var (
    globalA = 3
    globalB int = 4
)

type Node struct {
    val  int
    next *Node
}

type Pt struct {
    X int
    Y int
}

func sumAll[T int | int64](xs ...T) T {
    var total T
    for _, v := range xs {
        total += v
    }
    return total
}

func main() {
    var (
        localX = 1
        localY = 2
    )
    grid := [][]int{{1, 2}, {3, 4}}
    pts := []Pt{{10, 20}, {30, 40}}
    more := []int{5, 6, 7}

    n2 := &Node{val: 8}
    n1 := &Node{val: 9, next: n2}

    fmt.Println(
        globalA + globalB + localX + localY,
        grid[1][0] + pts[1].Y,
        sumAll(1, 2, 3),
        sumAll(more...),
        n1.val + n1.next.val,
    )
}
"#;
    for profile in ["go1/0.3", "go1.27/0.4"] {
        let out = run_go_profile(profile, code);
        assert_eq!(out, "10 43 6 18 17\n", "profile={profile}");
    }
}

// TEST-STD-GO122-RANGE-INT: Go 1.22 `for i := range N` and `for range N`
#[test]
fn test_std_go122_range_over_integer() {
    let code = r#"package main

import "fmt"

func main() {
    sum := 0
    for i := range 5 {
        sum += i
    }
    count := 0
    for range 3 {
        count++
    }
    neg := 0
    for range -4 {
        neg++
    }
    fmt.Println(sum, count, neg)
}
"#;
    for profile in ["go1/0.3", "go1.27/0.4"] {
        let out = run_go_profile(profile, code);
        assert_eq!(out, "10 3 0\n", "profile={profile}");
    }
}

// TEST-STD-GO123-ITER-SEQ: Go 1.23 range-over-func iterators + virtual `iter` package
#[test]
fn test_std_go123_range_over_func_and_iter_pkg() {
    let code = r#"package main

import (
    "fmt"
    "iter"
)

func upTo(n int) iter.Seq[int] {
    return func(yield func(int) bool) {
        for i := 0; i < n; i++ {
            if !yield(i) {
                return
            }
        }
    }
}

func pairs(xs []int) iter.Seq2[int, int] {
    return func(yield func(int, int) bool) {
        for i, v := range xs {
            if !yield(i, v) {
                return
            }
        }
    }
}

func main() {
    sum := 0
    for v := range upTo(10) {
        if v == 2 {
            continue
        }
        if v == 6 {
            break
        }
        sum += v
    }
    weighted := 0
    for k, v := range pairs([]int{10, 20, 30}) {
        weighted += (k + 1) * v
    }
    fmt.Println(sum, weighted)
}
"#;
    let out = run_go_profile("go1.27/0.4", code);
    // sum: 0+1+3+4+5 = 13; weighted: 1*10 + 2*20 + 3*30 = 140
    assert_eq!(out, "13 140\n");
}

// TEST-STD-GO124-GENERIC-ALIAS: Go 1.24 parameterized generic type aliases
#[test]
fn test_std_go124_generic_type_aliases() {
    let code = r#"package main

import "fmt"

type Set[T comparable] = map[T]bool
type Box[T any] struct { Value T }
type Wrap[T any] = Box[T]

func hasKey[T comparable](s map[T]bool, k T) bool {
    return s[k]
}

func main() {
    var s Set[string] = Set[string]{"go": true}
    w := Wrap[int]{Value: 42}
    var b Box[int] = w
    fmt.Println(hasKey(s, "go"), b.Value)
}
"#;
    let out = run_go_profile("go1.27/0.4", code);
    assert_eq!(out, "true 42\n");
}

// TEST-STD-GO126-NEW-SELFREF: Go 1.26 `new(expr)` + self-referential generic constraints
#[test]
fn test_std_go126_new_expr_and_self_referential_constraints() {
    let code = r#"package main

import "fmt"

type Adder[A Adder[A]] interface {
    Add(A) A
}

type Score int

func (s Score) Add(other Score) Score {
    return s + other
}

func combine[A Adder[A]](x, y A) A {
    return x.Add(y)
}

func compute() int { return 21 }

func main() {
    p1 := new(compute() * 2)
    p2 := new(int)
    *p2 = 8
    total := combine(Score(*p1), Score(*p2))
    fmt.Println(*p1, int(total))
}
"#;
    let out = run_go_profile("go1.27/0.4", code);
    assert_eq!(out, "42 50\n");
}

// TEST-STD-GO127-GENERIC-METHOD: Go 1.27 generic methods + strict rejection on interfaces
#[test]
fn test_std_go127_generic_methods_and_interface_rejection() {
    let ok_code = r#"package main

import "fmt"

type Calc struct {
    factor int
}

func (c *Calc) Apply[T int | int64](x T) T {
    return x * T(c.factor)
}

func main() {
    c := &Calc{factor: 3}
    a := c.Apply(7)
    b := c.Apply[int64](int64(10))
    fmt.Println(a, b)
}
"#;
    let out = run_go_profile("go1.27/0.4", ok_code);
    assert_eq!(out, "21 30\n");

    // Go 1.27 spec: methods of interfaces may NOT declare type parameters
    let bad_iface = r#"package main

type Bad interface {
    Do[T any](x T) T
}

func main() {}
"#;
    let p = TempProject::new();
    p.write("main.go", bad_iface);
    let input = p.manifest("go1.27/0.4", &["main.go"]);
    let resp = check_resp(&Session::new(), &input);
    assert_eq!(resp.status, Status::Failed);
    assert!(
        resp.diagnostics
            .iter()
            .any(|d| d.code == "E-TYPE-GENERIC-METHOD-IFACE"),
        "expected E-TYPE-GENERIC-METHOD-IFACE, got {:?}",
        resp.diagnostics
    );
}

// TEST-STD-GO127-STRUCT-KEY-INFER: Go 1.27 promoted struct literal keys + generalized generic-fn type inference
#[test]
fn test_std_go127_promoted_struct_keys_and_assignment_inference() {
    let code = r#"package main

import "fmt"

type Habitat struct {
    Burrow string
}

type Gopher struct {
    Name string
    Habitat
}

func genericFmt[T any](v T) string {
    return fmt.Sprintf("v=%v", v)
}

type IntFormatter func(int) string

func main() {
    g := Gopher{
        Name:   "Gopher",
        Burrow: "B42",
    }

    var f1 func(int) string = genericFmt
    f2 := IntFormatter(genericFmt)
    list := []IntFormatter{genericFmt}
    ch := make(chan IntFormatter, 1)
    ch <- genericFmt
    f3 := <-ch

    fmt.Println(g.Name, g.Burrow, f1(1), f2(2), list[0](3), f3(4))
}
"#;
    let out = run_go_profile("go1.27/0.4", code);
    assert_eq!(out, "Gopher B42 v=1 v=2 v=3 v=4\n");
}

// TEST-STD-GO-STDLIB-EXT: deterministic `math/bits`, `hash`, `encoding/binary`
#[test]
fn test_std_go_deterministic_stdlib_extensions() {
    let code = r#"package main

import (
    "encoding/binary"
    "fmt"
    "math/bits"
)

func main() {
    ones := bits.OnesCount32(0b101101)
    lz := bits.LeadingZeros32(1)
    tz := bits.TrailingZeros32(8)
    rot := bits.RotateLeft32(1, 4)

    buf := make([]byte, 4)
    binary.LittleEndian.PutUint32(buf, 0x04030201)
    le := binary.LittleEndian.Uint32(buf)
    be := binary.BigEndian.Uint32(buf)

    fmt.Println(ones, lz, tz, rot, le, be)
}
"#;
    let out = run_go_profile("go1.27/0.4", code);
    assert_eq!(out, "4 31 3 16 67305985 16909060\n");
}

// TEST-OSS-GO-REGRESSIONS: real-world Go patterns uncovered by open-source benchmarking
#[test]
fn test_oss_go_real_world_regressions() {
    let code = r#"package main

import (
    "fmt"
    "math"
)

type (
    Item interface {
        Less(Item) bool
    }
    IntItem int
    State struct {
        buf [4]byte
        a   int
        b   int
    }
)

func (x IntItem) Less(y Item) bool {
    return x < y.(IntItem)
}

const (
    bitA = 1 << 4
    bitB = (bitA | 5) &^ 1
)

func lookupRange[E interface{ [3]int | [4]int }](tbl []E, key int) int {
    for _, row := range tbl {
        if key >= row[0] && key <= row[1] {
            return row[2]
        }
    }
    return -1
}

func splitPair(n int) (int, int) {
    return n + 1, n * 2
}

func main() {
    // 1. In-place addressable array slicing (`d.buf[:]`) + PtrField index write (`d.buf[i] = ...`)
    st := &State{}
    copy(st.buf[:], []byte{10, 20, 30, 40})
    st.buf[2] = 99

    // 2. Multi-lvalue assignment from multi-return call + pointer-field/escaped-cell branching RHS
    st.a, st.b = splitPair(5)
    escaped := 1
    bump := func() (res int) {
        escaped = max(escaped, 7)
        res = escaped
        return
    }
    st.a = max(st.a, 12)
    extra := []int{3, 4}
    list := []int{1, 2}
    captureList := func() int {
        list = append(list, extra...)
        return len(list)
    }

    // 3. Self-referential interface + empty struct{} set
    var it1 Item = IntItem(3)
    var it2 Item = IntItem(9)
    seen := map[int]struct{}{1: struct{}{}}

    // 4. Inline array-term generic constraint + bitwise const fold + math.Log2
    tbl := [][3]int{{0, 10, 100}, {11, 20, 200}}
    v := lookupRange(tbl, 15)

    fmt.Println(
        int(st.buf[0])+int(st.buf[2]),
        st.a,
        st.b,
        bump(),
        captureList(),
        it1.Less(it2),
        len(seen),
        bitB,
        v,
        int(math.Log2(16)),
    )
}
"#;
    let out = run_go_profile("go1.27/0.4", code);
    assert_eq!(out, "109 12 10 7 4 true 1 20 200 4\n");
}
