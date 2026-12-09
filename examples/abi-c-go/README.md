# abi-c-go

Minimal mixed-language workspace for `utiny.abi.v1`: a C11 entry module calls a
go1/0.3 module through the C ABI, with each module compiled by its own
frontend before the IR v2 linker joins them.

## Layout

    project.json          schema_version 2 workspace manifest
    include/api.h         shared C declaration of the exported symbol
    src/main.c            app module, language_profile c11/0.3
    src/calc.go           calc module, language_profile go1/0.3

`project.json` declares two modules and their profiles:

    "modules": [
      { "id": "app",  "language_profile": "c11/0.3",   "files": ["src/main.c"] },
      { "id": "calc", "language_profile": "go1/0.3",   "files": ["src/calc.go"] }
    ]

## Check, build and run on the VM target

    utiny check --root examples/abi-c-go
    utiny build --root examples/abi-c-go --out /tmp/abi-c-go.utir
    utiny run --artifact /tmp/abi-c-go.utir

`main` returns 0, so the run prints `language_result: 0`.

## Build and run natively

`--target native` requires a supported ABI triple (see `SUPPORTED_TARGET_TRIPLES`
in `crates/utiny-core/src/abi.rs`):

    utiny build --root examples/abi-c-go --target native \
        --target-triple aarch64-apple-darwin --emit exe --out /tmp/abi-c-go-bin
    /tmp/abi-c-go-bin
    echo $?   # 0

## Why it works

- The driver groups modules by `language_profile` and compiles each group with
  the matching frontend (`crates/utiny-driver/src/parallel/mixed.rs`). The go1
  group compiles through the ModularV2 per-package pipeline introduced by
  P3.2d (`crates/utiny-frontend-go/src/compile_go_unit_fn.rs`).
- Capitalized top-level Go funcs become public exports with plain symbol names
  per SPEC-ABI-001 11.2 (`GoDoub`, not `_goDoub`); lowercase helpers stay
  private and the native link fails on them (regression:
  `tests/abi_mixed_go_c.rs::test_abi_mixed_go_03_private_fn_is_not_exported`).
- Go `int` is a signed 64-bit value on the vm64 target, so the C side declares
  the extern as `long long GoDoub(long long)`.
