/*
 * utiny.abi.v1 exported surface of the polyglot acceptance application.
 *
 * Every symbol here is an explicit C name: SPEC-ABI-001 only exports plain
 * C names, so the C++ side wraps its namespace symbols in `extern "C"` and the
 * Go side capitalizes its function. Widths follow the vm64 target: Go `int` and
 * Rust `i64` are signed 64-bit, so the C side declares them as `long long`.
 */

#ifndef UTINY_ACCEPTANCE_API_H
#define UTINY_ACCEPTANCE_API_H

/* c11/0.3 module: baseline arithmetic used as the reference value. */
int c_base(int v);

/* go1/0.3 module: checksum over a 64-bit value.
 *
 * The symbol is spelled `GoChecksum`, not `go_checksum`: a capitalized
 * top-level Go func becomes a public utiny.abi.v1 export under its plain
 * name (SPEC-ABI-001 11.2). Declaring it in lower snake case here fails the
 * link gate with E-LINK-UNRESOLVED-SYMBOL. */
long long GoChecksum(long long v);

/* cpp20/0.1 module: scaling through an extern "C" wrapper. */
int cpp_scale(int v);

/* rust2024/0.1 module: folded accumulator over a 64-bit value. */
long long rust_fold(long long v);

/*
 * The value the whole application must produce when every module agrees.
 * main() returns 0 only when the observed result matches this constant.
 */
#define UTINY_ACCEPTANCE_EXPECTED 88

#endif /* UTINY_ACCEPTANCE_API_H */
