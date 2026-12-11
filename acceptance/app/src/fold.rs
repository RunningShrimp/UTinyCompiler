// rust2024/0.1 module of the polyglot acceptance application.
//
// `rust_fold` is the only exported item. It folds a 64-bit value over a fixed
// weight table, which keeps the result deterministic and inside the signed
// 64-bit domain the vm64 target uses.
//
// The weight table is a **local** `let` binding on purpose. The rust2024/0.1
// frontend silently evaluates a module-level `const WEIGHTS: [i64; 3]` index
// expression to 0 without emitting any diagnostic, which turns `rust_fold(67)`
// into 67 instead of 88. A local array is lowered correctly. The acceptance
// harness pins this boundary in `fixtures/rust_const_array.rs`, so the
// regression cannot come back unnoticed.

pub fn rust_fold(value: i64) -> i64 {
    let weights: [i64; 3] = [3, 7, 11];
    let mut acc = value;
    let mut index = 0;
    while index < 3 {
        acc += weights[index];
        index += 1;
    }
    acc
}
