#!/usr/bin/env python3
"""TEST-AIEVAL-01 · 生成 T26 基准任务集（OPT-13）。

每个 case = broken/（含注入缺陷的多文件项目）+ fixed/（参考补丁态）+ meta.json。
修复态与故障态的 diff 由 run_baseline.sh 动态生成并应用；本脚本只落盘两态源码。
错误码全部来自真实探针（2026-12-10，utiny 147d2f8）。
"""

from __future__ import annotations

import json
import pathlib
import shutil

ROOT = pathlib.Path(__file__).resolve().parent / "cases"

# (case_id, profile, expected_code, kind, broken_files, fixed_files)
# files: {relpath: content}
CASES: list[tuple[str, str, str, str, dict[str, str], dict[str, str]]] = []


def add(case_id, profile, code, kind, broken, fixed):
    CASES.append((case_id, profile, code, kind, broken, fixed))


# ---------------- c11/0.3（4 case，均多文件） ----------------
C_H = "int util_add(int a, int b);\n"
C_UTIL_OK = 'int util_add(int a, int b) { return a + b; }\n'
add("c11_undecl", "c11/0.3", "E-C11-DECLARATION", "undeclared-call",
    {"src/main.c": 'int main(void) { return ghost(1); }\n', "src/util.c": C_UTIL_OK, "src/util.h": C_H},
    {"src/main.c": '#include "util.h"\nint main(void) { return util_add(2, 3) - 5; }\n', "src/util.c": C_UTIL_OK, "src/util.h": C_H})
add("c11_type", "c11/0.3", "E-TYPE-ASSIGN", "type-mismatch",
    {"src/main.c": 'int main(void) { int x = "s"; return x - x; }\n', "src/util.c": C_UTIL_OK, "src/util.h": C_H},
    {"src/main.c": 'int main(void) { int x = 41; return x + 1 - 42; }\n', "src/util.c": C_UTIL_OK, "src/util.h": C_H})
add("c11_arity", "c11/0.3", "E-C11-CALL-TYPE", "arity-mismatch",
    {"src/main.c": '#include "util.h"\nint main(void) { return util_add(1, 2, 3) - 3; }\n', "src/util.h": C_H},
    {"src/main.c": '#include "util.h"\nint main(void) { return util_add(1, 2) - 3; }\n', "src/util.h": C_H, "src/util.c": C_UTIL_OK})
add("c11_sig", "c11/0.3", "E-LINK-SIGNATURE-MISMATCH", "decl-mismatch",
    {"src/main.c": '#include "util.h"\nint main(void) { return util_add(2, 3) - 5; }\n',
     "src/util.h": C_H,
     "src/util.c": 'long util_add(long a, long b) { return a + b; }\n'},
    {"src/util.c": C_UTIL_OK})

# ---------------- cpp20/0.1（4 case） ----------------
add("cpp_undecl", "cpp20/0.1", "E-CPP-BIND", "undeclared-call",
    {"src/main.cpp": 'int main() { return ghost(1); }\n', "src/util.cpp": 'int add3(int a) { return a + 3; }\n'},
    {"src/main.cpp": 'int add3(int a);\nint main() { return add3(4) - 7; }\n', "src/util.cpp": 'int add3(int a) { return a + 3; }\n'})
add("cpp_type", "cpp20/0.1", "E-IR-TYPE", "type-mismatch",
    {"src/main.cpp": 'int main() { int x = "s"; return x - x; }\n'},
    {"src/main.cpp": 'int main() { int x = 41; return x + 1 - 42; }\n'})
add("cpp_arity", "cpp20/0.1", "E-CPP-OVERLOAD-NO-MATCH", "arity-mismatch",
    {"src/main.cpp": '#include "util.h"\nint main() { return add(1, 2, 3) - 3; }\n', "src/util.h": 'int add(int a, int b);\n'},
    {"src/main.cpp": '#include "util.h"\nint main() { return add(1, 2) - 3; }\n', "src/util.h": 'int add(int a, int b);\n', "src/util.cpp": 'int add(int a, int b) { return a + b; }\n'})
add("cpp_redecl", "cpp20/0.1", "E-CPP-REDEF", "redeclare",
    {"src/main.cpp": 'int f(void) { return 1; }\nint f(void) { return 2; }\nint main() { return f() - 1; }\n'},
    {"src/main.cpp": 'int f(void) { return 1; }\nint main() { return f() - 1; }\n'})

# ---------------- go1/0.3（4 case） ----------------
add("go_arity", "go1/0.3", "E-GO1-CALL-ARITY", "arity-mismatch",
    {"src/main.go": 'package main\nfunc add(a int, b int) int { return a + b }\nfunc main() { add(1, 2, 3) }\n'},
    {"src/main.go": 'package main\nfunc add(a int, b int) int { return a + b }\nfunc main() { add(1, 2) }\n'})
add("go_undecl", "go1/0.3", "E-GO1-BIND", "undeclared-call",
    {"src/main.go": 'package main\nfunc main() { ghost(1) }\n'},
    {"src/main.go": 'package main\nfunc ghost(x int) int { return x }\nfunc main() { ghost(1) }\n'})
add("go_type", "go1/0.3", "E-CHECK-CONST-OVERFLOW", "type-mismatch",
    {"src/main.go": 'package main\nfunc main() { var x int = "s" }\n'},
    {"src/main.go": 'package main\nvar x int = 41\nfunc main() { }\n'})
add("go_undecl_var", "go1/0.3", "E-GO1-BIND", "undeclared-var",
    {"src/main.go": 'package main\nfunc main() { var y int = counter }\n'},
    {"src/main.go": 'package main\nvar counter int = 41\nfunc main() { }\n'})

# ---------------- py3/0.1（4 case） ----------------
add("py_undecl", "py3/0.1", "E-PY-BIND", "undeclared-call",
    {"src/main.py": 'def main() -> int:\n    return ghost(1)\n'},
    {"src/main.py": 'def ghost(x: i32) -> int:\n    return x\n\ndef main() -> int:\n    return ghost(1)\n'})
add("py_type", "py3/0.1", "E-PY-TYPE", "type-mismatch",
    {"src/main.py": 'def main() -> int:\n    x: int = "s"\n    return x\n'},
    {"src/main.py": 'def main() -> int:\n    x: int = 41\n    return x + 1 - 42\n'})
add("py_undecl_var", "py3/0.1", "E-PY-BIND", "undeclared-var",
    {"src/main.py": 'def main() -> int:\n    return counter + 1\n'},
    {"src/main.py": 'counter: i32 = 41\n\ndef main() -> int:\n    return counter + 1 - 42\n'})
add("py_sig", "py3/0.1", "E-PY-CALL-ARGS", "decl-mismatch",
    {"src/main.py": 'def add(a: int, b: int) -> int:\n    return a + b\n\ndef main() -> int:\n    return add("x", 2)\n'},
    {"src/main.py": 'def add(a: int, b: int) -> int:\n    return a + b\n\ndef main() -> int:\n    return add(2, 3) - 5\n'})

# ---------------- rust2024/0.1（4 case） ----------------
add("rs_type", "rust2024/0.1", "E-RUST-TYPE", "type-mismatch",
    {"src/lib.rs": 'fn main() -> i32 { let x: i32 = "s"; x }\n'},
    {"src/lib.rs": 'fn main() { let x: i32 = 41; }\n'})
add("rs_undecl", "rust2024/0.1", "E-RUST-BIND", "undeclared-call",
    {"src/lib.rs": 'fn main() -> i32 { ghost(1) }\n'},
    {"src/lib.rs": 'fn ghost(x: i32) -> i32 { x }\nfn main() { ghost(1); }\n'})
add("rs_arity", "rust2024/0.1", "E-RUST-TYPE", "arity-mismatch",
    {"src/lib.rs": 'fn add(a: i32, b: i32) -> i32 { a + b }\nfn main() -> i32 { add(1, 2, 3) - 3 }\n'},
    {"src/lib.rs": 'fn add(a: i32, b: i32) -> i32 { a + b }\nfn main() { add(1, 2); }\n'})
add("rs_undecl_var", "rust2024/0.1", "E-RUST-BIND", "undeclared-var",
    {"src/lib.rs": 'fn main() -> i32 { counter + 1 }\n'},
    {"src/lib.rs": 'const counter: i32 = 41;\nfn main() { let _ = counter; }\n'})

# ---------------- minilang/0.1（4 case） ----------------
add("ml_syn", "minilang/0.1", "E-MINILANG-SYNTAX", "syntax",
    {"src/main.ml": 'fn main() -> i32 { let x = ; x }\n'},
    {"src/main.ml": 'fn main() -> i32 { let x: i32 = 41; return x + 1 - 42; }\n'})
add("ml_undecl", "minilang/0.1", "E-MINILANG-SYNTAX", "undeclared-call",
    {"src/main.ml": 'fn main() -> i32 { ghost(1) }\n'},
    {"src/main.ml": 'fn ghost(x: i32) -> i32 { return x; }\nfn main() -> i32 { return ghost(1); }\n'})
add("ml_type", "minilang/0.1", "E-MINILANG-SYNTAX", "type-mismatch",
    {"src/main.ml": 'fn main() -> i32 { let x: i32 = "s"; return x - x; }\n'},
    {"src/main.ml": 'fn main() -> i32 { let x: i32 = 41; return x - 41; }\n'})
add("ml_arity", "minilang/0.1", "E-MINILANG-TYPE-ARG", "arity-mismatch",
    {"src/main.ml": 'fn add(a: i32, b: i32) -> i32 { return a + b; }\nfn main() -> i32 { return add(1, 2, 3) - 3; }\n'},
    {"src/main.ml": 'fn add(a: i32, b: i32) -> i32 { return a + b; }\nfn main() -> i32 { return add(1, 2) - 3; }\n'})


def manifest_for(profile: str, files: list[str]) -> str:
    return json.dumps(
        {"language_profile": profile, "target": "utiny-vm64-v2", "files": files},
        ensure_ascii=False,
    ) + "\n"


def main() -> None:
    if ROOT.exists():
        shutil.rmtree(ROOT)
    for case_id, profile, code, kind, broken, fixed in CASES:
        base = ROOT / case_id
        (base / "broken").mkdir(parents=True)
        (base / "fixed").mkdir(parents=True)
        files_fixed = sorted(set(broken) | set(fixed))
        for rel, content in broken.items():
            path = base / "broken" / rel
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(content)
        for rel, content in fixed.items():
            path = base / "fixed" / rel
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(content)
        (base / "broken" / "manifest.json").write_text(manifest_for(profile, sorted(broken)))
        (base / "fixed" / "manifest.json").write_text(manifest_for(profile, files_fixed))
        meta = {
            "id": case_id,
            "language_profile": profile,
            "expected_code": code,
            "kind": kind,
            "files": files_fixed,
            "multi_file": len(files_fixed) > 1,
        }
        (base / "meta.json").write_text(json.dumps(meta, ensure_ascii=False, indent=1) + "\n")
    print(f"GENERATED {len(CASES)} cases at {ROOT}")


if __name__ == "__main__":
    main()
