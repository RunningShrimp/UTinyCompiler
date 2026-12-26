//! 100% `--explain` rule registry for Python 3.12+ (`py3/0.1`) diagnostics (`SPEC-PY-001 §3`).

use utiny_base::diagnostic_explain::{ExplainExample, ExplainRule};

// --- py3_explain_lex_rules_fn ---
fn py3_explain_lex_rules() -> Vec<ExplainRule> {
    let profile = vec![utiny_frontend_spi::profiles::LANG_PYTHON.to_owned()];
    vec![
        ExplainRule {
            explain_id: "E-PY-LEX".to_owned(),
            code: "E-PY-LEX".to_owned(),
            category: "user_source".to_owned(),
            stage: "lex".to_owned(),
            summary: "Python lexical error (invalid literal, escape sequence, or character)".to_owned(),
            rule: "Python string, bytes, f-string, and numeric literals must be properly terminated and use valid escape sequences and digit separators.".to_owned(),
            applicable_profiles: profile.clone(),
            examples: vec![ExplainExample {
                bad: "msg = \"unterminated string\n".to_owned(),
                good: "msg = \"properly terminated string\"\n".to_owned(),
                note: Some("Close every string or triple-quoted literal and check numeric prefixes (0x, 0b, 0o).".to_owned()),
            }],
        },
        ExplainRule {
            explain_id: "E-PY-INDENT".to_owned(),
            code: "E-PY-INDENT".to_owned(),
            category: "user_source".to_owned(),
            stage: "lex".to_owned(),
            summary: "Inconsistent or unexpected Python indentation".to_owned(),
            rule: "Blocks must indent consistently using either spaces or tabs (never mixed in the same file), and every dedent must align with an enclosing block level.".to_owned(),
            applicable_profiles: profile.clone(),
            examples: vec![ExplainExample {
                bad: "def f():\n    x = 1\n  return x".to_owned(),
                good: "def f():\n    x = 1\n    return x".to_owned(),
                note: Some("Use consistent 4-space indentation across every block in the module.".to_owned()),
            }],
        },
    ]
}

// --- py3_explain_rules_fn ---
#[allow(clippy::too_many_lines)]
pub fn py3_explain_rules() -> Vec<ExplainRule> {
    let profile = vec![utiny_frontend_spi::profiles::LANG_PYTHON.to_owned()];
    let mut rules = py3_explain_lex_rules();
    rules.extend([
        ExplainRule {
            explain_id: "E-PY-SYNTAX".to_owned(),
            code: "E-PY-SYNTAX".to_owned(),
            category: "user_source".to_owned(),
            stage: "parse".to_owned(),
            summary: "Python 3.12+ syntax error".to_owned(),
            rule: "Statements and expressions must conform to the Python 3.12+ grammar, including required colons after compound headers and balanced delimiters.".to_owned(),
            applicable_profiles: profile.clone(),
            examples: vec![ExplainExample {
                bad: "if x > 0\n    print(x)".to_owned(),
                good: "if x > 0:\n    print(x)".to_owned(),
                note: Some("Compound statements (`if`, `for`, `while`, `def`, `class`, `try`, `with`) require a trailing `:`.".to_owned()),
            }],
        },
        ExplainRule {
            explain_id: "E-PY-BIND".to_owned(),
            code: "E-PY-BIND".to_owned(),
            category: "user_source".to_owned(),
            stage: "type_check".to_owned(),
            summary: "Undefined name or local variable referenced before assignment".to_owned(),
            rule: "Every identifier must be bound in an enclosing lexical, module, or builtin scope before being read, and a local variable assigned in a function cannot be read before its binding.".to_owned(),
            applicable_profiles: profile.clone(),
            examples: vec![ExplainExample {
                bad: "def f():\n    total = 10\n    return totla".to_owned(),
                good: "def f():\n    total = 10\n    return total".to_owned(),
                note: Some("Check spelling against the suggested similar identifier or declare `global`/`nonlocal` if mutating an outer binding.".to_owned()),
            }],
        },
        ExplainRule {
            explain_id: "E-PY-NONLOCAL".to_owned(),
            code: "E-PY-NONLOCAL".to_owned(),
            category: "user_source".to_owned(),
            stage: "type_check".to_owned(),
            summary: "Invalid `nonlocal` binding declaration".to_owned(),
            rule: "A `nonlocal` declaration must name a variable bound in an enclosing function scope (not module global scope) and must not conflict with a parameter of the current function.".to_owned(),
            applicable_profiles: profile.clone(),
            examples: vec![ExplainExample {
                bad: "def outer():\n    def inner():\n        nonlocal missing\n        missing = 1".to_owned(),
                good: "def outer():\n    count = 0\n    def inner():\n        nonlocal count\n        count += 1".to_owned(),
                note: Some("Bind the variable in an enclosing `def` or use `global` for module-level variables.".to_owned()),
            }],
        },
        ExplainRule {
            explain_id: "E-PY-TYPE".to_owned(),
            code: "E-PY-TYPE".to_owned(),
            category: "user_source".to_owned(),
            stage: "type_check".to_owned(),
            summary: "PEP 484 / PEP 604 static type mismatch".to_owned(),
            rule: "When variables, container elements, or attributes carry PEP 484/604 type annotations, assigned values and operations must be compatible with the declared static type.".to_owned(),
            applicable_profiles: profile.clone(),
            examples: vec![ExplainExample {
                bad: "count: int = \"forty-two\"".to_owned(),
                good: "count: int = 42".to_owned(),
                note: Some("Convert the expression explicitly (for example `int(...)`) or widen the annotation with `int | str`.".to_owned()),
            }],
        },
        ExplainRule {
            explain_id: "E-PY-CALL-ARGS".to_owned(),
            code: "E-PY-CALL-ARGS".to_owned(),
            category: "user_source".to_owned(),
            stage: "type_check".to_owned(),
            summary: "Function call argument count, keyword, or annotated type mismatch".to_owned(),
            rule: "Arguments supplied to a callable must satisfy its positional-only, positional, keyword-only, and PEP 484/604 parameter type signature without missing or duplicate bindings.".to_owned(),
            applicable_profiles: profile.clone(),
            examples: vec![ExplainExample {
                bad: "def add(a: int, b: int) -> int:\n    return a + b\nadd(1, \"2\")".to_owned(),
                good: "def add(a: int, b: int) -> int:\n    return a + b\nadd(1, 2)".to_owned(),
                note: Some("Inspect the `def` signature shown in the related span and match argument positions, keywords, and types.".to_owned()),
            }],
        },
        ExplainRule {
            explain_id: "E-PY-RETURN-TYPE".to_owned(),
            code: "E-PY-RETURN-TYPE".to_owned(),
            category: "user_source".to_owned(),
            stage: "type_check".to_owned(),
            summary: "Return expression type does not match function `-> T` annotation".to_owned(),
            rule: "Every `return` statement inside a function with a `-> T` return annotation must return a value compatible with `T`.".to_owned(),
            applicable_profiles: profile.clone(),
            examples: vec![ExplainExample {
                bad: "def scale(x: int) -> int:\n    return \"bad\"".to_owned(),
                good: "def scale(x: int) -> int:\n    return x * 2".to_owned(),
                note: Some("Ensure the returned expression matches `-> T` or update the return annotation.".to_owned()),
            }],
        },
        ExplainRule {
            explain_id: "E-PY-MISSING-RETURN".to_owned(),
            code: "E-PY-MISSING-RETURN".to_owned(),
            category: "user_source".to_owned(),
            stage: "type_check".to_owned(),
            summary: "Annotated function may fall off the end without returning a value".to_owned(),
            rule: "A function annotated with a non-`None` return type must return a value or raise an exception on every reachable control-flow path.".to_owned(),
            applicable_profiles: profile.clone(),
            examples: vec![ExplainExample {
                bad: "def sign(x: int) -> int:\n    if x > 0:\n        return 1".to_owned(),
                good: "def sign(x: int) -> int:\n    if x > 0:\n        return 1\n    return -1".to_owned(),
                note: Some("Add an explicit fallback `return` or change the return type to `int | None` if implicit `None` is intended.".to_owned()),
            }],
        },
        ExplainRule {
            explain_id: "E-PY-IMPORT-NOT-FOUND".to_owned(),
            code: "E-PY-IMPORT-NOT-FOUND".to_owned(),
            category: "user_source".to_owned(),
            stage: "import".to_owned(),
            summary: "Imported Python module or symbol could not be resolved offline".to_owned(),
            rule: "Every `import` and `from ... import` target must exist in the local workspace snapshot or in the deterministic virtual Python standard library.".to_owned(),
            applicable_profiles: profile.clone(),
            examples: vec![ExplainExample {
                bad: "import missing_pkg".to_owned(),
                good: "import math".to_owned(),
                note: Some("Verify the module path in `pyproject.toml`/`project.json` or use a supported virtual stdlib module.".to_owned()),
            }],
        },
        ExplainRule {
            explain_id: "E-PY-IMPORT-CYCLE".to_owned(),
            code: "E-PY-IMPORT-CYCLE".to_owned(),
            category: "user_source".to_owned(),
            stage: "import".to_owned(),
            summary: "Circular static module import cycle detected".to_owned(),
            rule: "Static top-level module imports in `py3/0.1` must form an acyclic dependency graph so module initialization order is deterministic.".to_owned(),
            applicable_profiles: profile.clone(),
            examples: vec![ExplainExample {
                bad: "# a.py: import b\n# b.py: import a".to_owned(),
                good: "# common.py: shared types\n# a.py: import common\n# b.py: import common".to_owned(),
                note: Some("Extract shared definitions into a leaf module or guard type-only imports under `if TYPE_CHECKING:`.".to_owned()),
            }],
        },
        ExplainRule {
            explain_id: "E-PY-MRO-INCONSISTENT".to_owned(),
            code: "E-PY-MRO-INCONSISTENT".to_owned(),
            category: "user_source".to_owned(),
            stage: "type_check".to_owned(),
            summary: "Cannot create a consistent C3 method resolution order (MRO)".to_owned(),
            rule: "Multiple-inheritance class hierarchies must admit a valid C3 linearization preserving local precedence order and monotonicity across all bases.".to_owned(),
            applicable_profiles: profile.clone(),
            examples: vec![ExplainExample {
                bad: "class X: pass\nclass Y: pass\nclass A(X, Y): pass\nclass B(Y, X): pass\nclass C(A, B): pass".to_owned(),
                good: "class X: pass\nclass Y: pass\nclass A(X, Y): pass\nclass B(X, Y): pass\nclass C(A, B): pass".to_owned(),
                note: Some("Reorder base classes so every ancestor appears in a consistent relative order.".to_owned()),
            }],
        },
        ExplainRule {
            explain_id: "E-PY-CONST-DIV-ZERO".to_owned(),
            code: "E-PY-CONST-DIV-ZERO".to_owned(),
            category: "user_source".to_owned(),
            stage: "type_check".to_owned(),
            summary: "Compile-time constant division or modulo by zero".to_owned(),
            rule: "Dividing or taking modulo by a statically known zero constant outside a matching `try`/`except ZeroDivisionError` handler is rejected at check time.".to_owned(),
            applicable_profiles: profile.clone(),
            examples: vec![ExplainExample {
                bad: "x = 10 // 0".to_owned(),
                good: "d = 2\nx = 10 // d".to_owned(),
                note: Some("Use a non-zero divisor or guard runtime denominators before dividing.".to_owned()),
            }],
        },
        ExplainRule {
            explain_id: "E-PY-CONST-BOUNDS".to_owned(),
            code: "E-PY-CONST-BOUNDS".to_owned(),
            category: "user_source".to_owned(),
            stage: "type_check".to_owned(),
            summary: "Compile-time constant out-of-bounds sequence index".to_owned(),
            rule: "Indexing a statically known fixed-length literal sequence (`list` or `tuple`) with a constant index outside `[-len, len)` is rejected at check time.".to_owned(),
            applicable_profiles: profile.clone(),
            examples: vec![ExplainExample {
                bad: "xs = [10, 20]\nv = xs[5]".to_owned(),
                good: "xs = [10, 20]\nv = xs[1]".to_owned(),
                note: Some("Keep indices within `0 <= idx < len(seq)` or `-len(seq) <= idx < 0`.".to_owned()),
            }],
        },
        ExplainRule {
            explain_id: "E-PY-UNSUPPORTED".to_owned(),
            code: "E-PY-UNSUPPORTED".to_owned(),
            category: "unsupported_feature".to_owned(),
            stage: "type_check".to_owned(),
            summary: "Recognized Python feature outside the deterministic offline `py3/0.1` boundary".to_owned(),
            rule: "Dynamic code execution (`eval`, `exec`, `compile`, `__import__`), custom metaclasses, C extensions (`ctypes`, `cffi`), and non-deterministic host IO/network/clock modules (`open`, `os`, `socket`, `subprocess`, `threading`, `asyncio`, `time`, `random`) are explicitly excluded (`recognized_unsupported`).".to_owned(),
            applicable_profiles: profile.clone(),
            examples: vec![ExplainExample {
                bad: "import os\nx = eval(\"1 + 1\")".to_owned(),
                good: "import math\nx = 1 + 1".to_owned(),
                note: Some("Replace dynamic eval or host IO with pure deterministic Python logic and virtual stdlib modules.".to_owned()),
            }],
        },
        ExplainRule {
            explain_id: "W-PY-UNUSED-LOCAL".to_owned(),
            code: "W-PY-UNUSED-LOCAL".to_owned(),
            category: "user_source".to_owned(),
            stage: "type_check".to_owned(),
            summary: "Local variable is assigned but never read".to_owned(),
            rule: "Local variables bound inside a function should be read at least once; prefix intentionally ignored bindings with `_`.".to_owned(),
            applicable_profiles: profile.clone(),
            examples: vec![ExplainExample {
                bad: "def f(x: int) -> int:\n    tmp = x + 1\n    return x".to_owned(),
                good: "def f(x: int) -> int:\n    _tmp = x + 1\n    return x".to_owned(),
                note: Some("Remove the dead assignment or rename the variable with a leading `_`.".to_owned()),
            }],
        },
        ExplainRule {
            explain_id: "W-PY-UNUSED-PARAM".to_owned(),
            code: "W-PY-UNUSED-PARAM".to_owned(),
            category: "user_source".to_owned(),
            stage: "type_check".to_owned(),
            summary: "Function parameter is never used in the function body".to_owned(),
            rule: "Parameters other than `self`, `cls`, and `_`-prefixed names should be referenced in the function body.".to_owned(),
            applicable_profiles: profile.clone(),
            examples: vec![ExplainExample {
                bad: "def scale(x: int, unused: int) -> int:\n    return x * 2".to_owned(),
                good: "def scale(x: int, _unused: int) -> int:\n    return x * 2".to_owned(),
                note: Some("Prefix intentionally unused parameters with `_` to silence the warning.".to_owned()),
            }],
        },
        ExplainRule {
            explain_id: "W-PY-UNUSED-IMPORT".to_owned(),
            code: "W-PY-UNUSED-IMPORT".to_owned(),
            category: "user_source".to_owned(),
            stage: "type_check".to_owned(),
            summary: "Imported module or symbol is never referenced".to_owned(),
            rule: "Imports outside `__init__.py` re-exports and `__all__` should be referenced in the module body.".to_owned(),
            applicable_profiles: profile.clone(),
            examples: vec![ExplainExample {
                bad: "import math\nprint(42)".to_owned(),
                good: "import math\nprint(math.isqrt(42))".to_owned(),
                note: Some("Remove unused imports or list intentional package re-exports in `__all__`.".to_owned()),
            }],
        },
        ExplainRule {
            explain_id: "W-PY-UNREACHABLE".to_owned(),
            code: "W-PY-UNREACHABLE".to_owned(),
            category: "user_source".to_owned(),
            stage: "type_check".to_owned(),
            summary: "Unreachable statement following an unconditional terminator".to_owned(),
            rule: "Statements placed immediately after `return`, `raise`, `break`, or `continue` in the same block can never execute.".to_owned(),
            applicable_profiles: profile.clone(),
            examples: vec![ExplainExample {
                bad: "def f() -> int:\n    return 1\n    x = 2".to_owned(),
                good: "def f() -> int:\n    return 1".to_owned(),
                note: Some("Delete dead statements or move them before the terminating control-flow statement.".to_owned()),
            }],
        },
        ExplainRule {
            explain_id: "W-PY-CONST-CONDITION".to_owned(),
            code: "W-PY-CONST-CONDITION".to_owned(),
            category: "user_source".to_owned(),
            stage: "type_check".to_owned(),
            summary: "Branch or loop condition is always constant true or false".to_owned(),
            rule: "`if` and `while` conditions that statically fold to a constant boolean (other than the `while True:` idiom) indicate redundant or dead branching.".to_owned(),
            applicable_profiles: profile.clone(),
            examples: vec![ExplainExample {
                bad: "if True:\n    print(1)".to_owned(),
                good: "print(1)".to_owned(),
                note: Some("Simplify constant branches; `while True:` and `if TYPE_CHECKING:` are exempt.".to_owned()),
            }],
        },
        ExplainRule {
            explain_id: "W-PY-DEFAULT-MUTABLE".to_owned(),
            code: "W-PY-DEFAULT-MUTABLE".to_owned(),
            category: "user_source".to_owned(),
            stage: "type_check".to_owned(),
            summary: "Mutable container literal used as a default parameter value".to_owned(),
            rule: "Default argument expressions are evaluated once at function definition time; using `=[]`, `={}`, or `=set()` shares mutable state across calls.".to_owned(),
            applicable_profiles: profile,
            examples: vec![ExplainExample {
                bad: "def append_item(x: int, acc: list[int] = []):\n    acc.append(x)\n    return acc".to_owned(),
                good: "def append_item(x: int, acc: list[int] | None = None):\n    if acc is None:\n        acc = []\n    acc.append(x)\n    return acc".to_owned(),
                note: Some("Default to `None` and allocate a fresh container inside the function body.".to_owned()),
            }],
        },
    ]);
    rules
}
