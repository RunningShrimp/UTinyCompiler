use super::support::*;
use super::*;

// 3. C11 (0.2 / 0.3)
pub(super) fn add_c11_rules(reg: &mut ExplainRegistry) {
    register_lang_family(
        reg,
        C11_PROFILES,
        &[
            (
                "E-C11-ASM-OPERAND",
                "type_check",
                "unsupported inline assembly operand shape for an array in C11",
                "an array used as an `m` operand must use the exact constraint string `m` so the whole array storage is addressed; alternative constraints such as `rm`, `mr` or `m|r` are rejected because the downstream compiler could select a non-memory alternative, and memory operands whose array size is not a compile-time constant are rejected",
                "asm",
            ),
            (
                "E-C11-CALL-TYPE",
                "type_check",
                "C11 call argument count or type mismatch",
                "call arguments must match the function prototype arity and convertible parameter types",
                "declaration",
            ),
            (
                "E-C11-CONFLICT",
                "bind",
                "conflicting C11 type, global, or tag declaration",
                "declarations sharing the same identifier in a scope must have compatible types",
                "declaration",
            ),
            (
                "E-C11-DECLARATION",
                "bind",
                "undeclared identifier or conflicting local declaration in C11",
                "every variable, function, or typedef referenced in C11 must be declared before use",
                "declaration",
            ),
            (
                "E-C11-DUPLICATE-DEFINITION",
                "bind",
                "duplicate external definition in C11",
                "a function or global variable with external linkage may only be defined once",
                "declaration",
            ),
            (
                "E-C11-DUPLICATE-PARAMETER",
                "bind",
                "duplicate parameter name in C11 function",
                "function parameter names in a C11 definition must be distinct",
                "parameter",
            ),
            (
                "E-C11-ENTRY",
                "bind",
                "missing or invalid C11 main entry point",
                "executable C11 programs must define a valid `int main(void)` or `int main(int, char**)` entry",
                "entry",
            ),
            (
                "E-C11-LOOP-CONTROL",
                "bind",
                "invalid break or continue target in C11",
                "`break` requires an enclosing loop or switch, and `continue` requires an enclosing loop",
                "statement",
            ),
            (
                "E-C11-LVALUE",
                "type_check",
                "expression is not a modifiable lvalue",
                "assignment targets, increment/decrement operands, and `&` operands require a valid lvalue",
                "expression",
            ),
            (
                "E-C11-RETURN",
                "type_check",
                "missing return statement on a C11 path",
                "non-void C11 functions must return a value along all reachable paths",
                "return_paths",
            ),
            (
                "E-C11-SIGNATURE",
                "bind",
                "mismatched C11 function declarations",
                "redeclarations of a C11 function must agree on return type, parameter count, and parameter types",
                "declaration",
            ),
            (
                "E-C11-SYNTAX",
                "parse",
                "C11 syntax or lexical error",
                "source code must conform to the supported ISO C11 grammar",
                "source",
            ),
            (
                "E-C11-TYPE",
                "type_check",
                "invalid C11 type specifier or combination",
                "type specifiers, qualifiers, and derived declarators must form a valid C11 type",
                "type",
            ),
            (
                "E-C11-UNDEFINED-FUNCTION",
                "bind",
                "called C11 function is declared but undefined",
                "every non-stdlib function called in a C11 build must be defined in a compiled translation unit",
                "declaration",
            ),
        ],
    );
}
