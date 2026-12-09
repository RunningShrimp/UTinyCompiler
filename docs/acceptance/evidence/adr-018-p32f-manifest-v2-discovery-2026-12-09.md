# ADR-018 · P3.2f evidence — manifest schema 2 discovery upgrade

Date: 2026-12-09 · Baseline: 5b1a4c2 (P3.2e) · SPEC-MOD-001

## Goal and scope

A schema_version 2 manifest may now name `discovery: "go_mod"` or
`discovery: "compile_commands"` and omit the explicit module list: the
corresponding v1 adapter runs at load time and its output is upgraded into the
schema 2 shape (every discovered module gets `discovered_profile`,
`entry_module` is validated against the discovered ids, and the manifest
records the explicit schema_version/abi/target_triple it declared). Eight
contracts are pinned by tests/abi_manifest_v2_discovery.rs:

1. go_mod discovery loads v2 identity and fills discovered profiles,
2. stdlib and entry_module overrides are honored with discovered ids,
3. a profile mismatch between manifest and discovery is E-PROJECT-MANIFEST,
4. an unknown entry_module id is E-PROJECT-MANIFEST,
5. v2-only fields (modules / files / include_dirs / defines) conflict with
   discovery and are rejected instead of silently merged,
6. compile_commands discovery loads v2 identity the same way,
7. unsupported discovery modes (pyproject/cmake/cargo_toml) stay rejected on
   schema 2 — they remain guided back to schema 1, and
8. v1 explicit-module manifests are byte-identical in behaviour (regression
   anchor).

## Probe (defect confirmed before implementation)

The T01–T08 harness (tests/abi_manifest_v2_discovery.rs) first ran against the
pre-P3.2f loader: 4 failed / 4 passed (/tmp/utiny-p32f-red.log). The four
functional paths (01, 02, 05, 06) all died on the old blanket gate
`schema_version 2 discovery supports only explicit modules` — even go_mod and
compile_commands, the two ecosystems SPEC-MOD-001 commits to. The three
rejection contracts and the v1 anchor passed without exercising the new path,
so the red run is the only evidence the gate ever rejected something.

## Implementation

- crates/utiny-core/src/workspace/manifest_v2.rs: the blanket rejection is
  replaced by a three-arm match on `raw.discovery` — go_mod and
  compile_commands delegate to load_v2_discovered before any v2 validation
  runs; explicit-modules and no-discovery keep the v2 path unchanged; every
  other mode still fails with the schema 2 guidance message. The error
  constructor became pub(super) so the sibling function file can share it.
- crates/utiny-core/src/workspace/load_v2_discovered_fn.rs (new): runs the
  adapter, then enforces the upgrade contract — any v2-only field (modules,
  files, include_dirs, defines) present alongside discovery is
  E-PROJECT-MANIFEST; the adapter's discovered_profile and target must equal
  the manifest's declared abi/target or the load fails with the discovered
  value named in the message; every discovered module is stamped with
  discovered_profile; entry_module must name a discovered id; stdlib defaults
  to true; the declared schema_version/abi/target_triple round-trip onto the
  ProjectInput so downstream sees an explicit v2 manifest.
- crates/utiny-core/src/workspace.rs: module wiring for the new function file
  (mod + use), following the workspace-module convention.

## TDD history

- Red: 4 passed / 4 failed (/tmp/utiny-p32f-red.log) — see Probe.
- Green: 8 passed / 0 failed (/tmp/utiny-p32f-green3.log) after the manifest
  match arm and the loader function.
- Layout: the first green left manifest_v2.rs at 303 lines, over the 300-line
  per-file discipline, so load_v2_discovered moved to
  load_v2_discovered_fn.rs (manifest_v2.rs 223 lines, function file 83).
- Compile loop: three E0308s (manifest_error help takes &str, not String),
  one E0382 (the compile_commands branch joined root after moving it into the
  adapter — path computed first), one E0425 (missing RawWorkspaceManifest
  import in the new file), one E0603 (manifest_error private until
  pub(super)).
- Lint loop: clippy bool_assert_comparison on the v1 anchor
  (assert_eq!(cfg.stdlib, true) → assert!(cfg.stdlib)); one cargo fmt
  autofix pass on the hand-written blocks.

## Deferred

cargo_toml / pyproject / cmake discovery stay schema-1-only: SPEC-MOD-001
commits only go_mod and compile_commands to schema 2, and contract 07 pins
the rejection message until a spec change says otherwise.

## Gates

All gates re-run green after the fmt autofix described in TDD history
(/tmp/utiny-p32f-gate-final.log).

- cargo fmt --all -- --check: exit 0 (after one autofix pass; the first
  gate run failed on hand-written formatting drift only)
- cargo clippy --locked --workspace --all-targets -- -D warnings: exit 0
  (after the bool_assert_comparison fix on the v1 anchor)
- targeted: tests/abi_manifest_v2_discovery.rs 8 passed / 0 failed
- full workspace suite: exit 0 - 143 test blocks, 892 passed / 0 failed /
  1 ignored (/tmp/utiny-p32f-full-test.log; P3.2e baseline was 142 blocks,
  884 passed — the +1 block and +8 tests are this file)
- bash scripts/self-check.sh: exit 0 PASS (/tmp/utiny-p32f-selfcheck.log)

## Commits

- feat: b4e34b6 (manifest schema 2 discovery upgrade: go_mod and
  compile_commands load into the v2 shape)
- docs: the evidence commit that first contains this file
