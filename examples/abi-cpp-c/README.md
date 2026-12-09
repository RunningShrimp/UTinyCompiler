# abi-cpp-c

Minimal mixed-language workspace for `utiny.abi.v1`: a C11 entry module calls a
C++20 module through `extern "C"`, with each module compiled by its own
frontend before the IR v2 linker joins them.

## Layout

    project.json          schema_version 2 workspace manifest
    include/api.h         shared C declaration of the exported symbol
    src/main.c            app module, language_profile c11/0.3
    src/impl.cpp          plugin module, language_profile cpp20/0.1

`project.json` declares two modules and their profiles:

    "modules": [
      { "id": "app",    "language_profile": "c11/0.3",   "files": ["src/main.c"] },
      { "id": "plugin", "language_profile": "cpp20/0.1", "files": ["src/impl.cpp"] }
    ]

## Check, build and run on the VM target

    utiny check --root examples/abi-cpp-c
    utiny build --root examples/abi-cpp-c --out /tmp/abi-cpp-c.utir
    utiny run --artifact /tmp/abi-cpp-c.utir

`main` returns 0, so the run prints `language_result: 0`.

## Build and run natively

`--target native` requires a supported ABI triple (see `SUPPORTED_TARGET_TRIPLES`
in `crates/utiny-core/src/abi.rs`, currently aarch64-apple-darwin and
x86_64-unknown-linux-gnu):

    utiny build --root examples/abi-cpp-c --target native \
        --target-triple aarch64-apple-darwin --emit exe --out /tmp/abi-cpp-c
    /tmp/abi-cpp-c
    echo $?   # 0

## Why it works

- The driver groups modules by `language_profile` and compiles each group with
  the matching frontend (`crates/utiny-driver/src/parallel/mixed.rs`). A single
  frontend never compiles another language's files.
- Both modules are `ModularV2`, the only compilation mode that can be mixed.
  Profiles such as `go1/0.3` or `rust2024/0.1` are `WholeProject` frontends and
  are rejected with `E-ABI-MIXED-UNSUPPORTED` (`ABI-BOUND-16`).
- The C++ module keeps its helper in an anonymous namespace and exposes only
  `extern "C" int cpp_twice(int)`, which becomes a public C ABI export of the
  linked program. With `--target native` that symbol is emitted as a
  `utiny.abi.v1` wrapper.
- `minilang/0.1` modules can be mixed into a workspace but do not yet export C
  ABI symbols (their canonical names are module-qualified, so the export is
  hidden); link through a C or C++ module in the meantime.

## Known limits

- ~~C + Go and Rust + C mixtures stay blocked until the Go/Rust frontends gain
  a modular compilation mode.~~
  **作废（2026-12-10）**：P3.2c/P3.2d 已为 rust2024/go1 交付 ModularV2 单元编译，
  该限制不再成立。工作示例见 `examples/abi-rust-c` 与 `examples/abi-c-go`，
  回归见 `tests/abi_mixed_rust_c.rs` 与 `tests/abi_mixed_go_c.rs`
  （ADR-018 DAG，P3.2 清单）。
- The native triple must match the host toolchain described in the manifest.
