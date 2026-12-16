/// Concise per-subcommand help for `utiny <subcommand> --help`.
pub(crate) fn subcommand_help(name: &str) -> &'static str {
    match name {
        "check" => {
            "utiny check — type-check a UTiny project (read-only)\n\nUsage:\n  utiny check (--manifest PATH | --root DIR | --compile-commands PATH)\n              [--profile PROFILE] [--target native] [--target-triple TRIPLE]\n              [--error-format short|human|json|json-compact] [--max-errors N]\n              [--deny-warnings] [--full] [--jobs N] [--cache-dir PATH]\n              [--cache-max-bytes N] [--miri]\n\nRun `utiny --help` for the full command surface.\n"
        }
        "build" => {
            "utiny build — compile a UTiny project to an artifact\n\nUsage:\n  utiny build (--manifest PATH | --root DIR | --compile-commands PATH) --out PATH\n              [--target native] [--target-triple TRIPLE]\n              [--backend llvm-ir|c11-emit] [--emit exe|obj|staticlib|cdylib|llvm-ir|c11|utir]\n              [--opt-level 0|1|2|3] [--debug|-g] [--safety-checks on|off]\n              [--cc PATH] [--linker PATH] [-L DIR]... [-l LIB]...\n              [--cc-arg FLAG]...\n              [--full] [--jobs N] [--cache-dir PATH] [--cache-max-bytes N]\n              [--error-format short|human|json|json-compact] [--max-errors N] [--deny-warnings]\n\nRun `utiny --help` for the full command surface.\n"
        }
        "run" => {
            "utiny run — execute a previously built artifact under the bounded VM\n\nUsage:\n  utiny run --artifact PATH [--expect-snapshot ID] [--expect-digest DIGEST]\n            [--max-steps N] [--max-frames N] [--miri] [--explore-concurrency]\n            [--explore-max-schedules N]\n            [--error-format short|human|json|json-compact]\n\nRun `utiny --help` for the full command surface.\n"
        }
        "graph" => {
            "utiny graph — print the compilation dependency graph (read-only)\n\nUsage:\n  utiny graph (--manifest PATH | --root DIR | --compile-commands PATH)\n              [--format text|json|dot]\n              [--error-format short|human|json|json-compact]\n\nRun `utiny --help` for the full command surface.\n"
        }
        "abi" => {
            "utiny abi — C ABI boundary utilities\n\nUsage:\n  utiny abi header (--manifest PATH | --root DIR | --compile-commands PATH)\n              [--out PATH]           # stdout when --out is omitted\n  utiny abi dump (--manifest PATH | --root DIR | --compile-commands PATH)\n              [--out PATH]\n\nRun `utiny --help` for the full command surface.\n"
        }
        "explain" => {
            "utiny explain — explain one diagnostic code (read-only)\n\nUsage:\n  utiny explain CODE [--profile PROFILE]\n  utiny --explain CODE [--profile PROFILE]   # equivalent flag form\n\nRun `utiny --help` for the full command surface.\n"
        }
        "info" => {
            "utiny info — print toolchain capabilities (read-only)\n\nUsage:\n  utiny info [--format json]\n\nPrints registered language profiles, supported target triples, codegen\nbackends, emit forms and the diagnostic JSON schema version.\n`--format json` is deterministic byte-for-byte.\n\nRun `utiny --help` for the full command surface.\n"
        }
        "query" => {
            "utiny query — read-only semantic questions over the compiled IR program\n\nUsage:\n  utiny query (symbols | refs --name SYMBOL | calls | impact --name SYMBOL)\n              [--limit N] [--jobs N] [--manifest PATH]\n              [--error-format short|human|json|json-compact]\n\nAnswers are deterministic JSON printed to stdout; cold and warm cache runs\nare byte-identical and `--jobs N` does not change the answer.\n\nRun `utiny --help` for the full command surface.\n"
        }
        other => unreachable!("subcommand_help called for unknown subcommand {other}"),
    }
}
