use super::support::*;
use super::*;

// 2. C0 (0.1)
pub(super) fn add_c0_rules(reg: &mut ExplainRegistry) {
    register_lang_family(
        reg,
        C0_PROFILES,
        &[
            (
                "E-C0-CALL-TYPE",
                "type_check",
                "C0 call argument count or type mismatch",
                "argument count and types must match the function declaration",
                "declaration",
            ),
            (
                "E-C0-DECLARATION",
                "bind",
                "undeclared or duplicate C0 symbol",
                "a function call must use a declaration visible in the current translation unit",
                "declaration",
            ),
            (
                "E-C0-DUPLICATE-DEFINITION",
                "bind",
                "duplicate C0 function definition",
                "each C0 function may have at most one definition across the project",
                "declaration",
            ),
            (
                "E-C0-DUPLICATE-PARAMETER",
                "bind",
                "duplicate parameter name in C0 function",
                "parameter names in a C0 function definition must be unique",
                "parameter",
            ),
            (
                "E-C0-ENTRY",
                "bind",
                "missing or invalid C0 entry point",
                "executable C0 builds require `int main(void)`",
                "entry",
            ),
            (
                "E-C0-LOOP-CONTROL",
                "bind",
                "break or continue outside a C0 loop",
                "`break` and `continue` statements are only valid inside an enclosing loop",
                "statement",
            ),
            (
                "E-C0-RETURN",
                "type_check",
                "invalid or missing C0 return path",
                "every control-flow path of a non-void C0 function must return a value of the declared type",
                "return_paths",
            ),
            (
                "E-C0-SIGNATURE",
                "bind",
                "conflicting C0 prototype and definition signatures",
                "all declarations and the definition of a C0 function must agree on return and parameter types",
                "declaration",
            ),
            (
                "E-C0-SYNTAX",
                "parse",
                "C0 syntax or lexical error",
                "source code must conform to the c0-safe/0.1 grammar",
                "source",
            ),
            (
                "E-C0-TYPE",
                "type_check",
                "C0 expression or statement type mismatch",
                "expressions and operators in C0 must satisfy c0-safe/0.1 type rules",
                "type",
            ),
            (
                "E-C0-UNDEFINED-FUNCTION",
                "bind",
                "declared C0 function has no definition",
                "every called C0 function must have a matching definition in the project",
                "declaration",
            ),
            (
                "E-C0-UNINITIALIZED",
                "type_check",
                "use of potentially uninitialized C0 local variable",
                "c0-safe/0.1 requires local variables to be definitely initialized before read",
                "declaration",
            ),
        ],
    );
}
