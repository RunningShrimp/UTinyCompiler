use super::support::*;
use super::*;

// 5. Go1 (0.2 / 0.3)
pub(super) fn add_go1_rules(reg: &mut ExplainRegistry) {
    register_lang_family(
        reg,
        GO1_PROFILES,
        &[
            (
                "E-GO1-BIND",
                "bind",
                "undefined or redeclared Go1 symbol",
                "Go1 identifiers, package symbols, and type names must be uniquely declared and visible in scope",
                "declaration",
            ),
            (
                "E-GO1-CALL-ARITY",
                "type_check",
                "Go1 call argument count mismatch",
                "Go1 calls must pass the exact number of arguments required by the callee signature",
                "parameter",
            ),
            (
                "E-GO1-CONST",
                "type_check",
                "invalid Go1 constant expression or reassignment",
                "Go1 `const` declarations require compile-time constant expressions and cannot be assigned at runtime",
                "constant",
            ),
            (
                "E-GO1-DIV-ZERO",
                "type_check",
                "compile-time division or modulo by zero in Go1",
                "constant integer division or remainder by zero is rejected at compile time",
                "expression",
            ),
            (
                "E-GO1-ENTRY",
                "bind",
                "missing or invalid Go1 main entry point",
                "executable Go1 builds require `package main` defining `func main()` with no parameters or results",
                "entry",
            ),
            (
                "E-GO1-LOOP-CONTROL",
                "bind",
                "invalid break or continue in Go1",
                "`break` requires an enclosing loop, switch, or select; `continue` requires an enclosing `for` loop",
                "statement",
            ),
            (
                "E-GO1-PACKAGE",
                "bind",
                "inconsistent Go1 package declaration",
                "all Go files belonging to the same package unit must share a single package clause",
                "package",
            ),
            (
                "E-GO1-RETURN",
                "type_check",
                "missing return statement on a Go1 path",
                "a Go1 function declaring result values must end every control-flow path with a return",
                "return_paths",
            ),
            (
                "E-GO1-SYNTAX",
                "parse",
                "Go1 syntax or lexical error",
                "source code must conform to the supported Go 1.22+ grammar",
                "source",
            ),
            (
                "E-GO1-TYPE",
                "type_check",
                "invalid Go1 type expression or declaration",
                "Go1 type declarations and expressions must refer to well-formed types",
                "type",
            ),
        ],
    );
}
