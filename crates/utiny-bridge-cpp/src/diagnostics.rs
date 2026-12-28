//! `clang++` diagnostic parser, canonical `E-CPP-*` / `W-CPP-*` mapper,
//! and `--explain` catalog for `utiny-bridge-cpp`.

use std::collections::BTreeMap;
use std::path::Path;

use utiny_base::diagnostic::{Diagnostic, RelatedSpan, SourceSpan};
use utiny_base::diagnostic_bag::DiagnosticBag;
use utiny_base::diagnostic_explain::{ExplainExample, ExplainRule};
use utiny_frontend_spi::profiles::LANG_CPP;

#[allow(clippy::too_many_arguments)]
fn make_rule(
    code: &str,
    category: &str,
    stage: &str,
    summary: &str,
    rule: &str,
    bad: &str,
    good: &str,
    note: &str,
) -> ExplainRule {
    ExplainRule {
        explain_id: code.to_owned(),
        code: code.to_owned(),
        category: category.to_owned(),
        stage: stage.to_owned(),
        summary: summary.to_owned(),
        rule: rule.to_owned(),
        applicable_profiles: vec![LANG_CPP.to_owned()],
        examples: vec![ExplainExample {
            bad: bad.to_owned(),
            good: good.to_owned(),
            note: Some(note.to_owned()),
        }],
    }
}

/// Complete explanation catalog for every canonical `E-CPP-*` / `W-CPP-*` code.
pub fn cpp_bridge_explain_rules() -> Vec<ExplainRule> {
    vec![
        make_rule(
            "E-CPP-SYNTAX",
            "user_source",
            "parse",
            "ISO C++ syntax or lexical error reported by clang++",
            "Source files must conform to the selected C++ standard grammar with balanced delimiters and terminators.",
            "int main() { return 1 }",
            "int main() { return 1; }",
            "Check for missing semicolons, mismatched braces, or malformed template brackets.",
        ),
        make_rule(
            "E-CPP-BIND",
            "user_source",
            "type_check",
            "Undeclared identifier, type, namespace, header, or class member",
            "All identifiers, types, namespaces, and members must be declared in visible scope before use.",
            "int main() { int count = 1; return cont; }",
            "int main() { int count = 1; return count; }",
            "Check spelling, namespace qualification, or missing `#include` headers.",
        ),
        make_rule(
            "E-CPP-REDEF",
            "user_source",
            "type_check",
            "Redefinition or duplicate symbol in the same scope",
            "A scope cannot define two variables, types, or functions with the same name and identical signature.",
            "int main() { int x = 1; int x = 2; return x; }",
            "int main() { int x = 1; x = 2; return x; }",
            "Rename the second declaration or assign to the existing binding.",
        ),
        make_rule(
            "E-CPP-TYPE",
            "user_source",
            "type_check",
            "Incompatible types in initialization, assignment, return, or expression",
            "Expressions must match the target type or be explicitly converted.",
            "int main() { int* p = 42; return p != nullptr; }",
            "int main() { int* p = nullptr; return p != nullptr; }",
            "Align types or apply an explicit cast.",
        ),
        make_rule(
            "E-CPP-OVERLOAD-AMBIGUOUS",
            "user_source",
            "type_check",
            "Ambiguous overloaded function or method call",
            "Overload resolution must identify a single strictly best viable candidate.",
            "int pick(long); int pick(double); int main() { return pick(0); }",
            "int pick(long); int pick(double); int main() { return pick(0L); }",
            "Cast the argument or add an exact overload to disambiguate.",
        ),
        make_rule(
            "E-CPP-OVERLOAD-NO-MATCH",
            "user_source",
            "type_check",
            "No matching overloaded function, constructor, or method for call",
            "At least one candidate must match argument count, cv/ref qualifiers, and convertible types.",
            "int add(int, int); int main() { return add(\"a\"); }",
            "int add(int, int); int main() { return add(1, 2); }",
            "Inspect the attached candidate notes for exact mismatch reasons.",
        ),
        make_rule(
            "E-CPP-ACCESS-DENIED",
            "user_source",
            "type_check",
            "Access to a private or protected class member is denied",
            "Private members are accessible only inside the class and friends; protected members additionally allow derived classes.",
            "class Box { int secret = 1; }; int main() { Box b; return b.secret; }",
            "class Box { int secret = 1; public: int get() const { return secret; } }; int main() { Box b; return b.get(); }",
            "Expose a public accessor or adjust visibility intentionally.",
        ),
        make_rule(
            "E-CPP-OVERRIDE-MISMATCH",
            "user_source",
            "type_check",
            "Method marked `override` does not override any base virtual function",
            "An `override` declaration must match a base `virtual` member in name, parameters, and qualifiers.",
            "struct B { virtual int f(int) const; }; struct D : B { int f(double) const override; };",
            "struct B { virtual int f(int) const; }; struct D : B { int f(int) const override; };",
            "Align signature and trailing cv/ref qualifiers with the base class.",
        ),
        make_rule(
            "E-CPP-FINAL-OVERRIDE",
            "user_source",
            "type_check",
            "Cannot override a `final` virtual function or derive from a `final` class",
            "A `final` class cannot be inherited and a `final` method cannot be overridden.",
            "struct Base final {}; struct Sub : Base {};",
            "struct Base {}; struct Sub : Base {};",
            "Remove `final` or prefer composition.",
        ),
        make_rule(
            "E-CPP-ABSTRACT-INST",
            "user_source",
            "type_check",
            "Cannot instantiate abstract class with unimplemented pure virtual functions",
            "Every pure virtual (`= 0`) function must be overridden before constructing an object.",
            "struct Shape { virtual int area() const = 0; }; int main() { Shape s; }",
            "struct Shape { virtual int area() const = 0; }; struct Dot : Shape { int area() const override { return 1; } }; int main() { Dot d; return d.area(); }",
            "Instantiate a concrete derived class or hold a base pointer/reference.",
        ),
        make_rule(
            "E-CPP-TEMPLATE-INST",
            "user_source",
            "type_check",
            "Error occurred during C++ template instantiation",
            "Template bodies and constraints must hold for the deduced or explicit template arguments.",
            "template <typename T> int f(T x) { return x.missing(); } struct S {}; int main() { return f(S{}); }",
            "template <typename T> int f(T x) { return x.val(); } struct S { int val() const { return 1; } }; int main() { return f(S{}); }",
            "Inspect the instantiation notes to see which template argument failed.",
        ),
        make_rule(
            "E-CPP-TEMPLATE-DEPTH",
            "user_source",
            "type_check",
            "Recursive template instantiation depth exceeded",
            "Recursive templates must converge within clang++'s instantiation depth limit.",
            "template <int N> struct R { static constexpr int v = R<N - 1>::v; }; int main() { return R<2000>::v; }",
            "template <int N> struct R { static constexpr int v = R<N - 1>::v + 1; }; template <> struct R<0> { static constexpr int v = 0; }; int main() { return R<10>::v; }",
            "Add a terminating specialization for the base case.",
        ),
        make_rule(
            "E-CPP-CONSTEXPR",
            "user_source",
            "type_check",
            "Constant expression or `static_assert` failure",
            "`constexpr` initializers, `consteval` calls, non-type template arguments, and `static_assert` must evaluate at compile time.",
            "int rt(int x) { return x; } int main() { constexpr int n = rt(3); return n; }",
            "constexpr int ct(int x) { return x; } int main() { constexpr int n = ct(3); return n; }",
            "Mark helpers `constexpr` or remove `constexpr` when runtime evaluation is intended.",
        ),
        make_rule(
            "E-CPP-CONST-WRITE",
            "user_source",
            "type_check",
            "Attempt to modify a const object or discard const/volatile qualifiers",
            "`const` objects, references, pointees, and `const` member receivers cannot be mutated.",
            "int main() { const int x = 1; x = 2; return x; }",
            "int main() { int x = 1; x = 2; return x; }",
            "Remove `const` if mutation is required or add trailing `const` to read-only methods.",
        ),
        make_rule(
            "E-CPP-ESCAPING-REF",
            "user_source",
            "type_check",
            "Returning reference or address of stack-local variable",
            "Stack locals are destroyed on return, so returning references or pointers to them creates dangling memory.",
            "int& bad() { int x = 5; return x; }",
            "int good() { int x = 5; return x; }",
            "Return by value or heap-own with `std::unique_ptr` / `std::shared_ptr`.",
        ),
        make_rule(
            "E-CPP-ARRAY-BOUNDS",
            "user_source",
            "type_check",
            "Statically out-of-bounds array subscript",
            "Constant array indices must satisfy `0 <= index < N`.",
            "int main() { int a[2] = {1, 2}; return a[5]; }",
            "int main() { int a[2] = {1, 2}; return a[1]; }",
            "Keep array subscripts strictly inside `[0, N - 1]`.",
        ),
        make_rule(
            "E-CPP-DIV-ZERO",
            "user_source",
            "type_check",
            "Division or remainder by constant zero",
            "Dividing or taking modulo by statically known zero is undefined behavior and rejected.",
            "int main() { return 10 / 0; }",
            "int main() { return 10 / 2; }",
            "Ensure constant divisors are non-zero.",
        ),
        make_rule(
            "E-CPP-MISSING-RETURN",
            "user_source",
            "type_check",
            "Non-void function can reach end of control flow without returning a value",
            "Every control-flow path of a non-void function (except `main`) must return a value or throw.",
            "int sign(int x) { if (x > 0) return 1; }",
            "int sign(int x) { if (x > 0) return 1; return 0; }",
            "Add a return statement on every fallthrough path.",
        ),
        make_rule(
            "E-CPP-DELETED-FN",
            "user_source",
            "type_check",
            "Attempt to invoke or copy through a deleted (`= delete`) function",
            "Deleted constructors, operators, and functions (such as `std::unique_ptr` copy) cannot be called.",
            "#include <memory>\nint main() { auto a = std::make_unique<int>(1); auto b = a; return *b; }",
            "#include <memory>\nint main() { auto a = std::make_unique<int>(1); auto b = std::move(a); return *b; }",
            "Move move-only objects with `std::move` or choose a non-deleted overload.",
        ),
        make_rule(
            "E-CPP-COMPILE",
            "user_source",
            "compile",
            "General C++ compilation error reported by clang++",
            "The upstream `clang++` compiler rejected the translation unit.",
            "int bad() { return unknown_expr; }",
            "int ok() { return 0; }",
            "Inspect the primary span and attached `clang++` notes for exact details.",
        ),
        make_rule(
            "E-CPP-TOOLCHAIN",
            "compiler_limitation",
            "compile",
            "Host `clang++` toolchain missing, unsupported LLVM version, or failed unexpectedly",
            "`utiny-bridge-cpp` delegates C++ compilation to host `clang++` (LLVM 18 required for `--lto`).",
            "UTINY_CXX=/nonexistent/clang++ utiny build --manifest project.json",
            "Install `clang++-18` or set `UTINY_CXX` to a working clang++ binary.",
            "Check `clang++ --version` and ensure the binary is executable.",
        ),
        make_rule(
            "W-CPP-USE-AFTER-MOVE",
            "user_source",
            "type_check",
            "Local variable used after `std::move` without reassignment",
            "Accessing members of a local object after moving from it in the same straight-line block is likely a bug.",
            "#include <string>\n#include <utility>\nint main() { std::string a = \"hi\"; std::string b = std::move(a); return (int)(a.size() + b.size()); }",
            "#include <string>\n#include <utility>\nint main() { std::string a = \"hi\"; std::string b = std::move(a); return (int)b.size(); }",
            "Reassign the variable before using it again, or drop the moved-from read.",
        ),
        make_rule(
            "W-CPP-IMPLICIT-NARROWING",
            "user_source",
            "type_check",
            "Implicit narrowing conversion may lose precision or range",
            "Use an explicit `static_cast` when intentionally narrowing numeric types.",
            "int main() { double d = 3.7; int n = d; return n; }",
            "int main() { double d = 3.7; int n = static_cast<int>(d); return n; }",
            "Make narrowing conversions explicit.",
        ),
        make_rule(
            "W-CPP-SIGN-COMPARE",
            "user_source",
            "type_check",
            "Comparison between signed and unsigned integers",
            "Comparing signed and unsigned values can wrap negative operands unexpectedly.",
            "int main() { int s = -1; unsigned u = 5u; return s < u; }",
            "int main() { int s = -1; unsigned u = 5u; return s < static_cast<int>(u); }",
            "Convert both operands to a common signedness explicitly.",
        ),
        make_rule(
            "W-CPP-UNUSED-LOCAL",
            "user_source",
            "type_check",
            "Local variable is declared or assigned but never read",
            "Remove dead local variables or annotate intentional unused bindings with `[[maybe_unused]]`.",
            "int main() { int dead = 9; return 0; }",
            "int main() { [[maybe_unused]] int keep = 9; return 0; }",
            "Silence intentional unused locals with `[[maybe_unused]]` or `(void)x;`.",
        ),
        make_rule(
            "W-CPP-UNUSED-PARAM",
            "user_source",
            "type_check",
            "Function parameter is never referenced",
            "Omit the parameter name or mark it `[[maybe_unused]]`.",
            "int f(int a, int unused) { return a; }",
            "int f(int a, int) { return a; }",
            "Drop unused parameter names in definitions.",
        ),
        make_rule(
            "W-CPP-UNREACHABLE",
            "user_source",
            "type_check",
            "Unreachable code after unconditional control transfer",
            "Remove statements that can never execute.",
            "int f() { return 1; return 2; }",
            "int f() { return 1; }",
            "Restructure control flow to remove dead trailing code.",
        ),
        make_rule(
            "W-CPP-SWITCH-DEFAULT",
            "user_source",
            "type_check",
            "Switch statement does not handle all enum values or lacks a default branch",
            "Cover every enumerator or provide an explicit `default:` branch.",
            "enum E { A, B }; int f(E e) { switch (e) { case A: return 1; } return 0; }",
            "enum E { A, B }; int f(E e) { switch (e) { case A: return 1; default: return 0; } }",
            "Handle all enumerators explicitly or add `default:`.",
        ),
        make_rule(
            "W-CPP-SWITCH-FALLTHROUGH",
            "user_source",
            "type_check",
            "Implicit fallthrough between non-empty switch cases",
            "End each non-empty `case` with `break`/`return`/`throw` or `[[fallthrough]];`.",
            "int f(int x) { int r = 0; switch (x) { case 1: r = 1; case 2: r += 2; break; default: break; } return r; }",
            "int f(int x) { int r = 0; switch (x) { case 1: r = 1; [[fallthrough]]; case 2: r += 2; break; default: break; } return r; }",
            "Mark intentional fallthrough with `[[fallthrough]];`.",
        ),
        make_rule(
            "W-CPP-LINT",
            "user_source",
            "compile",
            "Warning emitted by clang++",
            "Review upstream clang++ warnings; `--deny-warnings` turns them into build errors.",
            "int f() { int x; return 0; }",
            "int f() { return 0; }",
            "Inspect the preserved clang++ `-W...` flag note for details.",
        ),
    ]
}

#[derive(Debug)]
struct ParsedHeader<'a> {
    file_raw: &'a str,
    line: usize,
    col: usize,
    severity: &'a str,
    message: &'a str,
    option: Option<&'a str>,
}

fn split_option_suffix(raw_msg: &str) -> (&str, Option<&str>) {
    let trimmed = raw_msg.trim_end();
    if let Some(open) = trimmed.rfind(" [") {
        if let Some(inner) = trimmed[open + 2..].strip_suffix(']') {
            let opt = inner
                .split(',')
                .map(str::trim)
                .find(|part| part.starts_with("-W") && *part != "-Werror");
            if opt.is_some() || inner.starts_with("-W") {
                return (trimmed[..open].trim_end(), opt.or(Some(inner)));
            }
        }
    }
    (trimmed, None)
}

fn parse_clang_line(line: &str) -> Option<ParsedHeader<'_>> {
    // Format: <path>:<line>:<col>: (fatal error|error|warning|note): <msg> ([...])?
    let mut marker_pos = None;
    let mut marker_sev = "";
    let mut marker_len = 0usize;
    for (pat, sev) in [
        (": fatal error: ", "error"),
        (": error: ", "error"),
        (": warning: ", "warning"),
        (": note: ", "note"),
    ] {
        if let Some(pos) = line.find(pat) {
            if marker_pos.is_none_or(|prev| pos < prev) {
                marker_pos = Some(pos);
                marker_sev = sev;
                marker_len = pat.len();
            }
        }
    }
    let pos = marker_pos?;
    let loc = &line[..pos];
    let rest = &line[pos + marker_len..];

    let (before_col, col_str) = loc.rsplit_once(':')?;
    let col = col_str.parse::<usize>().ok()?;
    let (file_raw, line_str) = before_col.rsplit_once(':')?;
    let line_num = line_str.parse::<usize>().ok()?;
    let (message, option) = split_option_suffix(rest);
    Some(ParsedHeader {
        file_raw,
        line: line_num,
        col,
        severity: marker_sev,
        message,
        option,
    })
}

fn normalize_rel_path(path: &Path) -> String {
    let mut parts: Vec<String> = Vec::new();
    for comp in path.components() {
        match comp {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                parts.pop();
            }
            std::path::Component::Normal(s) => parts.push(s.to_string_lossy().into_owned()),
            std::path::Component::RootDir | std::path::Component::Prefix(_) => {}
        }
    }
    parts.join("/")
}

fn map_path_to_logical(raw: &str, stage_root: &Path, stage_root_raw: &Path) -> String {
    let p = Path::new(raw);
    for root in [stage_root, stage_root_raw] {
        if let Ok(rel) = p.strip_prefix(root) {
            let s = normalize_rel_path(rel);
            if !s.is_empty() {
                return s;
            }
        }
    }
    if !p.is_absolute() {
        let s = normalize_rel_path(p);
        if !s.is_empty() {
            return s;
        }
    }
    raw.strip_prefix("./").unwrap_or(raw).replace('\\', "/")
}

fn line_col_to_span(
    file: String,
    line_1based: usize,
    col_1based: usize,
    file_contents: &BTreeMap<String, &str>,
) -> SourceSpan {
    if line_1based == 0 {
        return SourceSpan {
            file,
            start: 0,
            end: 0,
        };
    }
    let Some(src) = file_contents.get(&file).copied() else {
        return SourceSpan {
            file,
            start: 0,
            end: 0,
        };
    };
    let mut cur_line = 1usize;
    let mut line_start = 0usize;
    for (idx, b) in src.bytes().enumerate() {
        if cur_line == line_1based {
            line_start = idx;
            break;
        }
        if b == b'\n' {
            cur_line += 1;
            line_start = idx + 1;
        }
    }
    let start = if cur_line < line_1based {
        src.len()
    } else {
        let line_slice = &src[line_start..];
        let line_len = line_slice.find('\n').unwrap_or(line_slice.len());
        let col_offset = col_1based.saturating_sub(1).min(line_len);
        let mut s = line_start + col_offset;
        while s > 0 && !src.is_char_boundary(s) {
            s -= 1;
        }
        s
    };
    let bytes = src.as_bytes();
    let mut end = start;
    if end < bytes.len() && (bytes[end].is_ascii_alphanumeric() || bytes[end] == b'_') {
        while end < bytes.len() && (bytes[end].is_ascii_alphanumeric() || bytes[end] == b'_') {
            end += 1;
        }
    } else if end < bytes.len() && bytes[end] != b'\n' {
        let ch = src[end..].chars().next().unwrap_or('\0');
        end = (end + ch.len_utf8()).min(src.len());
    }
    SourceSpan { file, start, end }
}

fn map_clang_diag(
    message: &str,
    option: Option<&str>,
    is_warning: bool,
) -> (&'static str, &'static str) {
    let lower = message.to_ascii_lowercase();
    let opt = option.unwrap_or("");

    // Exact `-W...` option mappings take precedence (handles `-Werror,-W...`).
    match opt {
        "-Wreturn-stack-address" if !is_warning => return ("E-CPP-ESCAPING-REF", "type_check"),
        "-Warray-bounds" if !is_warning => return ("E-CPP-ARRAY-BOUNDS", "type_check"),
        "-Wdivision-by-zero" if !is_warning => return ("E-CPP-DIV-ZERO", "type_check"),
        "-Wreturn-type" if !is_warning => return ("E-CPP-MISSING-RETURN", "type_check"),
        "-Wnarrowing"
        | "-Wc++11-narrowing"
        | "-Wimplicit-int-float-conversion"
        | "-Wimplicit-float-conversion"
        | "-Wconversion"
        | "-Wfloat-conversion" => {
            if is_warning {
                return ("W-CPP-IMPLICIT-NARROWING", "type_check");
            }
        }
        "-Wsign-compare" => {
            if is_warning {
                return ("W-CPP-SIGN-COMPARE", "type_check");
            }
        }
        "-Wunused-variable" | "-Wunused-but-set-variable" => {
            if is_warning {
                return ("W-CPP-UNUSED-LOCAL", "type_check");
            }
        }
        "-Wunused-parameter" => {
            if is_warning {
                return ("W-CPP-UNUSED-PARAM", "type_check");
            }
        }
        "-Wunreachable-code" => {
            if is_warning {
                return ("W-CPP-UNREACHABLE", "type_check");
            }
        }
        "-Wswitch" | "-Wswitch-enum" => {
            if is_warning {
                return ("W-CPP-SWITCH-DEFAULT", "type_check");
            }
        }
        "-Wimplicit-fallthrough" if is_warning => {
            return ("W-CPP-SWITCH-FALLTHROUGH", "type_check");
        }
        _ => {}
    }

    if is_warning {
        return ("W-CPP-LINT", "compile");
    }

    if lower.contains("recursive template instantiation exceeded maximum depth")
        || lower.contains("template instantiation depth")
    {
        return ("E-CPP-TEMPLATE-DEPTH", "type_check");
    }
    if lower.contains("in instantiation of")
        || lower.contains("no type named") && lower.contains("in ")
    {
        return ("E-CPP-TEMPLATE-INST", "type_check");
    }
    if lower.contains("abstract class") || lower.contains("pure virtual function") {
        return ("E-CPP-ABSTRACT-INST", "type_check");
    }
    if lower.contains("deleted function")
        || lower.contains("deleted constructor")
        || lower.contains("deleted operator")
    {
        return ("E-CPP-DELETED-FN", "type_check");
    }
    if lower.contains("is a private member") || lower.contains("is a protected member") {
        return ("E-CPP-ACCESS-DENIED", "type_check");
    }
    if lower.contains("marked 'override'") || lower.contains("does not override") {
        return ("E-CPP-OVERRIDE-MISMATCH", "type_check");
    }
    if lower.contains("declaration of") && lower.contains("overrides a 'final' function")
        || lower.contains("cannot derive from 'final'")
        || lower.contains("overrides a 'final'")
    {
        return ("E-CPP-FINAL-OVERRIDE", "type_check");
    }
    if lower.contains("call to") && lower.contains("is ambiguous")
        || lower.contains("reference to") && lower.contains("is ambiguous")
        || lower.contains("ambiguous conversion")
        || lower.contains("is ambiguous")
    {
        return ("E-CPP-OVERLOAD-AMBIGUOUS", "type_check");
    }
    if lower.contains("no matching function for call")
        || lower.contains("no matching member function for call")
        || lower.contains("no matching constructor")
        || lower.contains("no viable overloaded")
        || lower.contains("no viable conversion")
    {
        return ("E-CPP-OVERLOAD-NO-MATCH", "type_check");
    }
    if lower.contains("cannot assign to variable") && lower.contains("const")
        || lower.contains("read-only variable")
        || lower.contains("const-qualified")
        || lower.contains("discards qualifiers")
        || lower.contains("marked const")
        || lower.contains("assignment of member") && lower.contains("read-only")
    {
        return ("E-CPP-CONST-WRITE", "type_check");
    }
    if lower.contains("static_assert failed")
        || lower.contains("static assertion failed")
        || lower.contains("must be initialized by a constant expression")
        || lower.contains("is not a constant expression")
        || lower.contains("non-type template argument is not a constant expression")
    {
        return ("E-CPP-CONSTEXPR", "type_check");
    }
    if lower.contains("use of undeclared identifier")
        || lower.contains("unknown type name")
        || lower.contains("no member named")
        || lower.contains("file not found")
        || lower.contains("undeclared identifier")
        || lower.contains("incomplete type")
    {
        return ("E-CPP-BIND", "type_check");
    }
    if lower.contains("redefinition of")
        || lower.contains("redeclaration of")
        || lower.contains("duplicate")
    {
        return ("E-CPP-REDEF", "type_check");
    }
    if lower.contains("return-stack-address")
        || lower.contains("address of stack memory")
        || lower.contains("reference to stack memory")
    {
        return ("E-CPP-ESCAPING-REF", "type_check");
    }
    if lower.contains("division by zero") || lower.contains("remainder by zero") {
        return ("E-CPP-DIV-ZERO", "type_check");
    }
    if lower.contains("array index") && lower.contains("past the end") {
        return ("E-CPP-ARRAY-BOUNDS", "type_check");
    }
    if lower.contains("does not return a value") {
        return ("E-CPP-MISSING-RETURN", "type_check");
    }
    if lower.contains("expected ")
        || lower.contains("extraneous ")
        || lower.contains("unterminated ")
        || lower.contains("missing ") && lower.contains(";")
    {
        return ("E-CPP-SYNTAX", "parse");
    }
    if lower.contains("cannot initialize")
        || lower.contains("incompatible")
        || lower.contains("invalid operands")
        || lower.contains("non-const lvalue reference")
        || lower.contains("invalid conversion")
    {
        return ("E-CPP-TYPE", "type_check");
    }
    ("E-CPP-COMPILE", "compile")
}

fn is_summary_line(line: &str) -> bool {
    let lower = line.trim().to_ascii_lowercase();
    (lower.ends_with("generated.") || lower.ends_with("generated"))
        && (lower.contains("error") || lower.contains("warning"))
}

/// Parses `clang++` stderr output into canonical `Diagnostic` items and appends them to `bag`.
pub fn parse_clangxx_diagnostics(
    stderr: &str,
    stage_root: &Path,
    stage_root_raw: &Path,
    file_contents: &BTreeMap<String, &str>,
    bag: &mut DiagnosticBag,
) {
    let mut emitted: Vec<Diagnostic> = Vec::new();
    for raw_line in stderr.lines() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() || is_summary_line(trimmed) {
            continue;
        }
        let Some(parsed) = parse_clang_line(trimmed) else {
            continue;
        };
        let logical_file = map_path_to_logical(parsed.file_raw, stage_root, stage_root_raw);
        let span = line_col_to_span(logical_file.clone(), parsed.line, parsed.col, file_contents);

        if parsed.severity == "note" {
            if let Some(last) = emitted.last_mut() {
                last.related.push(RelatedSpan::new(
                    span.file,
                    span.start,
                    span.end,
                    parsed.message.to_owned(),
                ));
            }
            continue;
        }

        let is_warning = parsed.severity == "warning";
        let (code, stage) = map_clang_diag(parsed.message, parsed.option, is_warning);
        let mut note = Vec::new();
        if let Some(opt) = parsed.option {
            note.push(format!("clang++[{opt}]"));
        }
        let diag = Diagnostic {
            code: code.to_owned(),
            category: "user_source".to_owned(),
            severity: if is_warning { "warning" } else { "error" }.to_owned(),
            stage: stage.to_owned(),
            message: parsed.message.to_owned(),
            primary: Some(Box::new(span)),
            location: None,
            fingerprint: None,
            anchor: None,
            root_cause_rank: None,
            suppressed_cascade_count: None,
            related: Box::new(Vec::new()),
            expected: None,
            actual: None,
            constraint_id: None,
            help: Box::new(vec![format!("run `utiny --explain {code}` for details")]),
            note: Box::new(note),
            suggestion: None,
            explain_id: Some(code.to_owned()),
        };
        emitted.push(diag);
    }

    for diag in emitted {
        bag.push(diag);
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::path::Path;

    use crate::diagnostics::{cpp_bridge_explain_rules, parse_clangxx_diagnostics};
    use utiny_base::diagnostic::DiagnosticLimits;
    use utiny_base::diagnostic_bag::DiagnosticBag;

    #[test]
    fn explain_rules_have_unique_ids_and_cpp_profile() {
        let rules = cpp_bridge_explain_rules();
        assert!(rules.len() >= 25);
        let mut seen = std::collections::BTreeSet::new();
        for r in rules {
            assert!(seen.insert(r.explain_id.clone()), "dup {}", r.explain_id);
            assert_eq!(r.applicable_profiles, vec!["cpp"]);
        }
    }

    #[test]
    fn parses_clangxx_errors_warnings_and_attaches_notes() {
        let src = "int main(){ int a[2]; return a[5]; }\n";
        let mut contents = BTreeMap::new();
        contents.insert("main.cpp".to_owned(), src);
        let stderr = "/tmp/stage/main.cpp:1:30: error: array index 5 is past the end of the array (that has type 'int[2]') [-Werror,-Warray-bounds]\n/tmp/stage/main.cpp:1:13: note: array 'a' declared here\n1 error generated.\n";
        let mut bag = DiagnosticBag::new(DiagnosticLimits::default());
        parse_clangxx_diagnostics(
            stderr,
            Path::new("/tmp/stage"),
            Path::new("/tmp/stage"),
            &contents,
            &mut bag,
        );
        assert_eq!(bag.items().len(), 1);
        let d = &bag.items()[0];
        assert_eq!(d.code, "E-CPP-ARRAY-BOUNDS");
        assert_eq!(d.primary.as_ref().unwrap().file, "main.cpp");
        assert_eq!(d.related.len(), 1);
        assert_eq!(d.related[0].label, "array 'a' declared here");
    }
    #[test]
    fn line_zero_path_normalization_and_warning_codes() {
        let src = "int main() { return 0; }\n";
        let mut contents = BTreeMap::new();
        contents.insert("src/main.cpp".to_owned(), src);
        let sp = crate::diagnostics::line_col_to_span("src/main.cpp".to_owned(), 0, 1, &contents);
        assert_eq!((sp.start, sp.end), (0, 0));

        assert_eq!(
            crate::diagnostics::map_path_to_logical(
                "/tmp/stage/include/../src/./main.cpp",
                Path::new("/tmp/stage"),
                Path::new("/tmp/stage"),
            ),
            "src/main.cpp"
        );

        for opt in [
            "-Wreturn-type",
            "-Wreturn-stack-address",
            "-Warray-bounds",
            "-Wdivision-by-zero",
        ] {
            let (code, _) = crate::diagnostics::map_clang_diag("warning text", Some(opt), true);
            assert_eq!(code, "W-CPP-LINT", "warning {opt} must not emit E-CPP-*");
            let (err_code, _) = crate::diagnostics::map_clang_diag("error text", Some(opt), false);
            assert!(
                err_code.starts_with("E-CPP-"),
                "error {opt} should still emit E-CPP-*, got {err_code}"
            );
        }
    }
}
