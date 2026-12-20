//! The registration `TEST-LAYOUT-07` keeps for the files outside the frontend
//! crates that are over the 300-line limit (`docs/tasks/tasks.md`, T12).
//!
//! Each entry is the path from the workspace root, the line count the file
//! had when it was registered and the reason. `TEST-LAYOUT-08` holds the
//! table to that: the file must exist with exactly that many lines, the count
//! must be over the limit and the reason must not be empty. So a registered
//! file cannot grow past its registration, any other change in its length has
//! to change the table too, and the table stays sorted by path.
//!
//! Registered on 2026-12-06 for the round that cuts these files (`docs/project/INSTANCE.md`
//! 第三十八节, item 12). An entry leaves the table with the commit that
//! brings its file within the limit.

/// (path from the workspace root, line cap, why the file is over the limit).
pub const OVERSIZE_FILES: [(&str, usize, &str); 1] = [(
    "crates/utiny-ir/src/v2/inst/instruction.rs",
    494,
    "T12 split on 2026-12-13 (review r2 decision 25): the former 733-line inst.rs \
         became inst/{mod.rs 11, program.rs 205, instruction.rs 419, ops.rs 131}; \
         only `enum InstructionV2` (405 lines) cannot be cut and stays registered. \
         History: cap 716→728 on 2026-12-11 (`VerifiedIrV2::with_program` + `Clone`), \
         728→729 on 2026-12-12 (`CastMode::PtrToInt`), 729→733 on 2026-12-12 \
         (`CastMode::StrToPtr`), 733→419 on 2026-12-13 (T12 split), 419→428 \
         on 2026-12-13 (`InstructionV2::GlobalCell` named global storage, R2-01 \
         rework), 428→441 on 2026-12-15 (`InstructionV2::AsmAt` + `AsmOperandV2`, \
         c11-native/0.5 inline assembly profile), 441→458 on 2026-12-19 \
         (`InstructionV2::CallDirectVariadic` + `CallExternVariadic` + \
         `CallIndirectVariadic`, W12-A variadic calls under the ABI-CC-07 ruling), \
         458→482 on 2026-12-20 (`InstructionV2::MarkVariadic` + `VaStart` + \
         `VaEnd` + `VaCopy` + `VaArg`, W13-A variadic definitions and the C11 \
         7.16 va_list builtins under the same ruling), 482→494 on 2026-12-20 \
         (`InstructionV2::FrameAddr` + `ReturnAddr`, r14 card 3 GNU address \
         builtins of the kernel headers)",
)];
