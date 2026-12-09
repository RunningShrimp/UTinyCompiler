# abi-rust-c

Minimal mixed-language workspace for `utiny.abi.v1`: a C11 entry module calls a
rust2024/0.1 crate module through the C ABI, with each module compiled by its
own frontend before the IR v2 linker joins them.

## Layout

    project.json          schema_version 2 workspace manifest
    include/api.h         shared C declaration of the exported symbol
    src/main.c            app module, language_profile c11/0.3
    src/lib.rs            calc module, language_profile rust2024/0.1

`project.json` declares two modules and their profiles:

    "modules": [
      { "id": "app",  "language_profile": "c11/0.3",     "files": ["src/main.c"] },
      { "id": "calc", "language_profile": "rust2024/0.1", "files": ["src/lib.rs"] }
    ]

## Check, build and run on the VM target

    utiny check --root examples/abi-rust-c
    utiny build --root examples/abi-rust-c --out /tmp/abi-rust-c.utir
    utiny run --artifact /tmp/abi-rust-c.utir

`main` returns 0, so the run prints `language_result: 0`.

## Build and run natively

`--target native` requires a supported ABI triple (see `SUPPORTED_TARGET_TRIPLES`
in `crates/utiny-core/src/abi.rs`):

    utiny build --root examples/abi-rust-c --target native \
        --target-triple aarch64-apple-darwin --emit exe --out /tmp/abi-rust-c-bin
    /tmp/abi-rust-c-bin
    echo $?   # 0

## Why it works

- The driver groups modules by `language_profile` and compiles each group with
  the matching frontend (`crates/utiny-driver/src/parallel/mixed.rs`). The
  rust2024 group compiles through the ModularV2 per-crate pipeline introduced
  by P3.2c (`crates/utiny-frontend-rust/src/compile_rust_unit_fn.rs`).
- `pub fn`s become public exports with plain symbol names per SPEC-ABI-001 11.2
  (`rust_checksum`); private fns stay private and the native link fails on them
  (regression:
  `tests/abi_mixed_rust_c.rs::test_abi_mixed_rust_03_private_fn_is_not_exported`).
- Rust `i32` maps to the C `int` in `include/api.h` on the vm64 target.
