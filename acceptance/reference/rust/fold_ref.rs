// Reference-toolchain build of the Rust module (rustc 1.99.1).
//
// The utiny app's src/fold.rs relies on the rust2024/0.1 frontend's own export
// rule. A native staticlib needs the explicit C ABI attribute, so the body is
// mirrored here and the algorithm kept byte-for-byte identical.

#[unsafe(no_mangle)]
pub extern "C" fn rust_fold(value: i64) -> i64 {
    let weights: [i64; 3] = [3, 7, 11];
    let mut acc = value;
    let mut index = 0;
    while index < 3 {
        acc += weights[index];
        index += 1;
    }
    acc
}
