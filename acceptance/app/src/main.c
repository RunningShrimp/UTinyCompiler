/*
 * c11/0.3 entry module of the polyglot acceptance application.
 *
 * The program drives one value through all four language modules and returns
 * 0 only when every stage agrees with the expected constant. Any mismatch
 * returns a distinct non-zero code so a failing acceptance run identifies the
 * module that broke the contract without needing a debugger.
 */

#include "api.h"

/* Failure codes: one per module, so a non-zero exit pinpoints the culprit. */
#define FAIL_C_BASE 11
#define FAIL_CPP_SCALE 12
#define FAIL_GO_CHECKSUM 13
#define FAIL_RUST_FOLD 14
#define FAIL_PIPELINE 15
#define FAIL_NEGATIVE 16
#define FAIL_ZERO 17

/* Pipeline seed. Chosen so every stage stays inside a 64-bit signed value. */
#define SEED 10

int main(void) {
    /* Stage 1: the C module's own reference computation. */
    int base = c_base(SEED);
    if (base != 11) {
        return FAIL_C_BASE;
    }

    /* Stage 2: the C++ module scales through its extern "C" wrapper. */
    int scaled = cpp_scale(base);
    if (scaled != 33) {
        return FAIL_CPP_SCALE;
    }

    /* Stage 3: the Go module widens the value to 64 bits and checksums it. */
    long long checksum = GoChecksum((long long)scaled);
    if (checksum != 67) {
        return FAIL_GO_CHECKSUM;
    }

    /* Stage 4: the Rust module folds the checksum into the final value. */
    long long folded = rust_fold(checksum);
    if (folded != UTINY_ACCEPTANCE_EXPECTED) {
        return FAIL_RUST_FOLD;
    }

    /* Boundary: the whole pipeline must agree with the composed expectation. */
    if (folded != (long long)UTINY_ACCEPTANCE_EXPECTED) {
        return FAIL_PIPELINE;
    }

    /* Boundary: a negative seed must not crash or wrap into the expected value. */
    if (c_base(-SEED) != -9) {
        return FAIL_NEGATIVE;
    }

    /* Boundary: zero propagates through every module without dividing. */
    if (GoChecksum(0) != 1 || cpp_scale(0) != 0 || rust_fold(0) != 21) {
        return FAIL_ZERO;
    }

    return 0;
}
