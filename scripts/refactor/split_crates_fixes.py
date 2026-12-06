"""What the compiler asked of the files outside the frontend crates (T12).

`split_crates.py` cuts a file with the counterpart of `split_fixes.FIXES`.
An entry is added only after a build of the transcribed cut failed: one
entry per diagnostic, saying which private item the parent has to import
(`uses`) or need not (`no_uses`), which piece gets or loses the glob, and
which private field or method had to be widened. The key is the path from
the workspace root. An entry is refused as soon as its file no longer
holds what it names.
"""

from __future__ import annotations

import split_spec as spec

FIXES: dict[str, spec.Fix] = {}
