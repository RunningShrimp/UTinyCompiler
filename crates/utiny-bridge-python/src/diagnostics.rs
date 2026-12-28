//! Canonical diagnostic explain catalog, UTF-8 span mapping, and Levenshtein
//! name suggestions for `utiny-bridge-python`.

use serde_json::Value;
use utiny_base::diagnostic::SourceSpan;
use utiny_base::diagnostic_explain::{ExplainExample, ExplainRule};
use utiny_frontend_spi::profiles::LANG_PYTHON;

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
        applicable_profiles: vec![LANG_PYTHON.to_owned()],
        examples: vec![ExplainExample {
            bad: bad.to_owned(),
            good: good.to_owned(),
            note: Some(note.to_owned()),
        }],
    }
}

/// Complete `--explain` catalog for every `E-PY-*` and `W-PY-*` code emitted
/// by `utiny-bridge-python`. Zero duplicate IDs, zero overlapping codes.
pub fn python_bridge_explain_rules() -> Vec<ExplainRule> {
    vec![
        make_rule(
            "E-PY-LEX",
            "user_source",
            "lex",
            "Python lexical error (invalid literal, escape sequence, or character)",
            "String, bytes, f-string, and numeric literals must be properly terminated with valid UTF-8 and valid escape sequences.",
            "msg = \"unterminated string\n",
            "msg = \"properly terminated string\"\n",
            "Close every quote or triple-quoted literal and remove stray control characters or NUL bytes.",
        ),
        make_rule(
            "E-PY-INDENT",
            "user_source",
            "lex",
            "Inconsistent or unexpected Python indentation",
            "Blocks must use consistent indentation (never mixing tabs and spaces), and every dedent must align with an enclosing block.",
            "def f():\n    x = 1\n  return x\n",
            "def f():\n    x = 1\n    return x\n",
            "Use consistent 4-space indentation across every block in the file.",
        ),
        make_rule(
            "E-PY-SYNTAX",
            "user_source",
            "parse",
            "Python 3 syntax error reported by CPython ast.parse",
            "Statements and expressions must conform to the installed Python 3 grammar with balanced delimiters and trailing colons.",
            "if x > 0\n    print(x)\n",
            "if x > 0:\n    print(x)\n",
            "Check the exact line and column highlighted by CPython's syntax parser.",
        ),
        make_rule(
            "E-PY-BIND",
            "user_source",
            "type_check",
            "Undefined identifier referenced in expression",
            "Every variable, function, class, or import must be bound in local, enclosing, module, or builtin scope.",
            "def f():\n    total = 10\n    return totla\n",
            "def f():\n    total = 10\n    return total\n",
            "Check spelling against the suggested similar identifier or import the missing symbol.",
        ),
        make_rule(
            "E-PY-NONLOCAL",
            "user_source",
            "type_check",
            "Invalid `nonlocal` binding declaration",
            "A `nonlocal` name must refer to a variable bound in an enclosing function scope (not module or class scope) and must not be a parameter.",
            "def outer():\n    def inner():\n        nonlocal missing\n        missing = 1\n",
            "def outer():\n    count = 0\n    def inner():\n        nonlocal count\n        count += 1\n",
            "Bind the variable in an enclosing `def` or use `global` for module-level state.",
        ),
        make_rule(
            "E-PY-TYPE",
            "user_source",
            "type_check",
            "PEP 484 / PEP 604 static type mismatch in assignment or annotation",
            "When a variable carries a type annotation, its assigned value must be compatible with that declared type.",
            "count: int = \"forty-two\"\n",
            "count: int = 42\n",
            "Fix the assigned expression or widen the annotation (for example `int | str`).",
        ),
        make_rule(
            "E-PY-CALL-ARGS",
            "user_source",
            "type_check",
            "Function call argument count or annotated type mismatch",
            "Direct calls to locally defined functions must match the declared positional/keyword arity and parameter type annotations.",
            "def add(a: int, b: int) -> int:\n    return a + b\nadd(1, \"2\")\n",
            "def add(a: int, b: int) -> int:\n    return a + b\nadd(1, 2)\n",
            "Adjust argument count, keywords, or types to match the callee signature.",
        ),
        make_rule(
            "E-PY-RETURN-TYPE",
            "user_source",
            "type_check",
            "Function return expression disagrees with declared return annotation",
            "Every `return` expression in an annotated function must be compatible with its return type annotation.",
            "def answer() -> int:\n    return \"42\"\n",
            "def answer() -> int:\n    return 42\n",
            "Return a value matching the annotation or update the return annotation.",
        ),
        make_rule(
            "E-PY-IMPORT-NOT-FOUND",
            "user_source",
            "import",
            "Imported module could not be resolved in workspace or host Python",
            "Every import must resolve either to a workspace-local `.py` file/package or to a module discoverable by `importlib.util.find_spec`.",
            "import nonexistent_pkg_xyz\n",
            "import json\n",
            "Verify the module name, local relative import path, or installed Python environment.",
        ),
        make_rule(
            "E-PY-IMPORT-CYCLE",
            "user_source",
            "import",
            "Cyclic top-level import between workspace Python modules",
            "Static top-level imports across workspace `.py` files must form an acyclic graph.",
            "# a.py\nimport b\n# b.py\nimport a\n",
            "# shared.py\nVALUE = 1\n# a.py\nimport shared\n",
            "Extract shared definitions into a third module or move one import inside a function body.",
        ),
        make_rule(
            "E-PY-CONST-DIV-ZERO",
            "user_source",
            "type_check",
            "Division, floor division, or modulo by a constant zero",
            "Dividing or taking modulo by literal `0`, `0.0`, or `False` always raises `ZeroDivisionError`.",
            "x = 1 // 0\n",
            "x = 1 // 2\n",
            "Guard zero divisors before dividing or replace the constant denominator.",
        ),
        make_rule(
            "E-PY-AOT-UNSUPPORTED",
            "unsupported_feature",
            "lower",
            "Python construct cannot be lowered to Tier-1 SSA IR v3 AOT code",
            "Strict AOT targets (`cdylib`, `staticlib`, `obj`, or mixed C+Python builds) require every top-level `def` to use typed scalar signatures (`int`, `float`, `bool`, `None`) or be a PEP 484 `...` extern stub in mixed workspaces.",
            "def f(xs: list[int]) -> int:\n    return len(xs)\n",
            "def f(x: int, y: int) -> int:\n    return x + y\n",
            "Keep dynamic Python endpoints outside the compiled compute module or use `--emit exe` for standalone dynamic Python.",
        ),
        make_rule(
            "E-PY-ABI-UNSUPPORTED",
            "unsupported_feature",
            "link",
            "Python native ABI target, module name, or export table is unsupported",
            "CPython extension `.so` modules require a host-matching non-wasm target, a valid C identifier module stem, at least one exported function, and no `PyInit_<mod>` name collision.",
            "# file: bad-name.py\ndef add(a: int, b: int) -> int:\n    return a + b\n",
            "# file: good_name.py\ndef add(a: int, b: int) -> int:\n    return a + b\n",
            "Rename the module file to match `[A-Za-z_][A-Za-z0-9_]*` and build for the host native target.",
        ),
        make_rule(
            "E-PY-TOOLCHAIN",
            "project_config",
            "toolchain",
            "Host `python3` or `python3-config` toolchain missing or rejected",
            "The Python bridge invokes `python3` for offline AST parsing and `python3-config --ldflags --embed` (strictly allowlisted) when linking standalone executables.",
            "PATH=\"\" utiny check --manifest project.json\n",
            "utiny check --manifest project.json\n",
            "Install Python 3.12+ development files and ensure `python3` and `python3-config` are on `PATH`.",
        ),
        make_rule(
            "W-PY-UNUSED-LOCAL",
            "user_source",
            "type_check",
            "Assigned local variable is never read",
            "Local bindings that are never read usually indicate dead code or a typo.",
            "def f() -> int:\n    tmp = 5\n    return 1\n",
            "def f() -> int:\n    _tmp = 5\n    return 1\n",
            "Remove the dead assignment or prefix intentionally unused names with `_`.",
        ),
        make_rule(
            "W-PY-UNUSED-PARAM",
            "user_source",
            "type_check",
            "Function parameter is never read in the function body",
            "Parameters unused outside stubs, overrides, or `self`/`cls` may be redundant.",
            "def f(a: int, b: int) -> int:\n    return a\n",
            "def f(a: int, _b: int) -> int:\n    return a\n",
            "Remove the unused parameter or prefix it with `_`.",
        ),
        make_rule(
            "W-PY-UNUSED-IMPORT",
            "user_source",
            "type_check",
            "Imported name is never referenced in the module",
            "Unused imports add coupling and clutter outside `__init__.py` re-exports and `__all__`.",
            "import math\nprint(1)\n",
            "import math\nprint(math.pi)\n",
            "Remove the unused import or list it in `__all__` if re-exporting.",
        ),
        make_rule(
            "W-PY-UNREACHABLE",
            "user_source",
            "type_check",
            "Statement after terminator (`return`, `raise`, `break`, `continue`) is unreachable",
            "Control flow cannot reach statements placed immediately after an unconditional exit in the same block.",
            "def f() -> int:\n    return 1\n    return 2\n",
            "def f() -> int:\n    return 1\n",
            "Delete the unreachable statement or restructure the branch condition.",
        ),
        make_rule(
            "W-PY-CONST-CONDITION",
            "user_source",
            "type_check",
            "Branch condition is always constant (`if True:`, `if False:`, `while False:`)",
            "Hardcoded branch conditions leave one branch permanently dead (`while True:` and `if __name__ == \"__main__\":` are allowed).",
            "if True:\n    x = 1\n",
            "x = 1\n",
            "Simplify the condition or remove the dead branch.",
        ),
        make_rule(
            "W-PY-DEFAULT-MUTABLE",
            "user_source",
            "type_check",
            "Mutable literal (`[]`, `{}`, `set()`) used as a default parameter value",
            "Default parameter values in Python are evaluated once at function definition time and shared across all calls.",
            "def append_item(x, buf=[]):\n    buf.append(x)\n    return buf\n",
            "def append_item(x, buf=None):\n    if buf is None:\n        buf = []\n    buf.append(x)\n    return buf\n",
            "Default to `None` and allocate a fresh container inside the function body.",
        ),
    ]
}

/// Converts a 1-based line number and 0-based UTF-8 byte column offset (as
/// emitted by CPython's `ast` module) into a valid UTF-8 byte offset in `src`.
pub fn line_col_to_byte(src: &str, lineno: Option<u64>, col_offset: Option<u64>) -> usize {
    let target_line = lineno.unwrap_or(1).max(1) as usize;
    let col = col_offset.unwrap_or(0) as usize;
    let mut line_start = 0usize;
    let mut cur_line = 1usize;
    let bytes = src.as_bytes();
    while cur_line < target_line && line_start < bytes.len() {
        match bytes[line_start..].iter().position(|&b| b == b'\n') {
            Some(rel) => {
                line_start += rel + 1;
                cur_line += 1;
            }
            None => return src.len(),
        }
    }
    let line_end = bytes[line_start..]
        .iter()
        .position(|&b| b == b'\n')
        .map(|rel| line_start + rel)
        .unwrap_or(bytes.len());
    let mut off = line_start.saturating_add(col).min(line_end).min(src.len());
    while off > 0 && !src.is_char_boundary(off) {
        off -= 1;
    }
    off
}

/// Builds a `SourceSpan` from an AST JSON node carrying `lineno`/`col_offset`
/// and optional `end_lineno`/`end_col_offset`.
pub fn ast_node_span(file: &str, src: &str, node: &Value) -> SourceSpan {
    let lineno = node.get("lineno").and_then(Value::as_u64);
    let col = node.get("col_offset").and_then(Value::as_u64);
    let end_lineno = node.get("end_lineno").and_then(Value::as_u64).or(lineno);
    let end_col = node.get("end_col_offset").and_then(Value::as_u64);
    let start = line_col_to_byte(src, lineno, col);
    let mut end = match end_col {
        Some(ec) => line_col_to_byte(src, end_lineno, Some(ec)),
        None => start,
    };
    if end < start {
        end = start;
    }
    if end == start && start < src.len() {
        end = next_char_boundary(src, start);
    }
    SourceSpan {
        file: file.to_owned(),
        start,
        end,
    }
}

/// Builds a `SourceSpan` from a CPython `SyntaxError` record where `offset`
/// and `end_offset` are 1-based column indices.
pub fn syntax_error_span(
    file: &str,
    src: &str,
    lineno: Option<u64>,
    offset_1based: Option<u64>,
    end_lineno: Option<u64>,
    end_offset_1based: Option<u64>,
) -> SourceSpan {
    let col = offset_1based.map(|c| c.saturating_sub(1));
    let end_col = end_offset_1based.map(|c| c.saturating_sub(1));
    let start = line_col_to_byte(src, lineno, col);
    let mut end = match end_col {
        Some(ec) => line_col_to_byte(src, end_lineno.or(lineno), Some(ec)),
        None => start,
    };
    if end <= start && start < src.len() {
        end = next_char_boundary(src, start);
    }
    SourceSpan {
        file: file.to_owned(),
        start,
        end,
    }
}

fn next_char_boundary(src: &str, start: usize) -> usize {
    let mut end = (start + 1).min(src.len());
    while end < src.len() && !src.is_char_boundary(end) {
        end += 1;
    }
    end
}

/// Returns the closest candidate name within a small edit distance, if unique-best.
pub fn suggest_name<'a>(
    target: &str,
    candidates: impl IntoIterator<Item = &'a str>,
) -> Option<String> {
    if target.is_empty() || target.len() > 64 {
        return None;
    }
    let max_dist = match target.len() {
        1..=2 => 1,
        3..=5 => 2,
        _ => (target.len() / 3).clamp(2, 3),
    };
    let mut best: Option<(usize, &str)> = None;
    for cand in candidates {
        if cand == target || cand.starts_with("__") {
            continue;
        }
        if cand.len().abs_diff(target.len()) > max_dist {
            continue;
        }
        let d = utiny_base::diagnostic::levenshtein_distance(target, cand);
        if d > 0 && d <= max_dist {
            match best {
                None => best = Some((d, cand)),
                Some((bd, bc)) if d < bd || (d == bd && cand < bc) => best = Some((d, cand)),
                _ => {}
            }
        }
    }
    best.map(|(_, s)| s.to_owned())
}
