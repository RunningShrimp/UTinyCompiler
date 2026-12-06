use super::support::*;
use super::*;

// 4. Go0 (0.1)
pub(super) fn add_go0_rules(reg: &mut ExplainRegistry) {
    register_lang_family(
        reg,
        GO0_PROFILES,
        &[
            (
                "E-GO0-BIND",
                "bind",
                "undefined or redeclared Go0 identifier",
                "identifiers in Go0 must be declared before use and may not be redeclared in the same scope",
                "declaration",
            ),
            (
                "E-GO0-CALL-ARITY",
                "type_check",
                "Go0 call argument count mismatch",
                "a Go0 call must provide the exact number of arguments declared by the callee",
                "parameter",
            ),
            (
                "E-GO0-CALL-TYPE",
                "type_check",
                "Go0 call argument type mismatch",
                "argument types must match the parameter type",
                "parameter",
            ),
            (
                "E-GO0-CONST-RANGE",
                "type_check",
                "Go0 integer constant out of 32-bit int range",
                "Go0 integer constants must fit within signed 32-bit int bounds",
                "constant",
            ),
            (
                "E-GO0-DIV-ZERO",
                "type_check",
                "compile-time division or modulo by zero in Go0",
                "integer division and remainder by constant zero are statically rejected",
                "expression",
            ),
            (
                "E-GO0-ENTRY",
                "bind",
                "missing or invalid Go0 main entry point",
                "executable Go0 programs must declare `package main` with `func main()`",
                "entry",
            ),
            (
                "E-GO0-LOOP-CONTROL",
                "bind",
                "break or continue outside a Go0 for loop",
                "`break` and `continue` in Go0 must appear inside an enclosing `for` loop",
                "statement",
            ),
            (
                "E-GO0-PACKAGE",
                "bind",
                "mismatched package declaration across Go0 files",
                "all translation units in a go0/0.1 project must declare the same package name",
                "package",
            ),
            (
                "E-GO0-RETURN",
                "type_check",
                "missing or invalid Go0 return path",
                "every control-flow path of a Go0 function with a return type must terminate with a matching return",
                "return_paths",
            ),
            (
                "E-GO0-SYNTAX",
                "parse",
                "Go0 syntax or lexical error",
                "source code must conform to the go0/0.1 grammar",
                "source",
            ),
            (
                "E-GO0-TYPE",
                "type_check",
                "Go0 type mismatch",
                "Go0 expressions, conditions, assignments, and call arguments must match their expected types without implicit conversion",
                "type",
            ),
        ],
    );
}
