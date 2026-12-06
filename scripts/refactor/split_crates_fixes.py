"""What the compiler asked of the files outside the frontend crates (T12).

`split_crates.py` cuts a file with the counterpart of `split_fixes.FIXES`.
An entry is added only after a build or the lint of the transcribed cut
failed: one entry per diagnostic, saying which private item the parent has
to import (`uses`) or need not (`no_uses`), which piece gets or loses the
glob, and which private field or method had to be widened (a field of a
tuple struct by its position). An import the lint calls unused is one too:
`test_uses` names the items the module file imports under `#[cfg(test)]`,
for its inline tests alone. The key is the path from the workspace root.
An entry is refused as soon as its file no longer holds what it names.
"""

from __future__ import annotations

import split_spec as spec

FIXES: dict[str, spec.Fix] = {
    # 2026-12-06, the lint error of the first transcription: the inline tests
    # of the file are the only user of the three renderers, so clippy calls
    # their import unused in the build without tests.
    "crates/utiny-cli/src/render.rs": spec.Fix(
        test_uses={"render_human", "render_json", "render_short"},
    ),
    # 2026-12-06, the 12 errors of the first transcription: `impl LocalEffects`
    # is a piece away from its struct and from `Slots`, whose field 0 and
    # whose three methods it reads; `verify_block` calls `LocalEffects::write`.
    "crates/utiny-ir/src/verify.rs": spec.Fix(
        fields=spec.members(Slots="0", LocalEffects="writes initialized"),
        methods=spec.members(Slots="contains set intersect", LocalEffects="write"),
    ),
}
