# ADR-044: Unit tests in their own files, coverage floors reset to production code

## Status

Accepted (the maintainer, 2026-12-18). Amends
[ADR-025](ADR-025-ratchet-enforced.md)'s coverage floors; its tolerance,
method and the other ratchet rows stay.

## Date

2026-12-18

## Context

`docs/testing.md` asks for unit tests in a sibling `tests.rs`, and
cargo-llvm-cov leaves those files out of its report. Yet 183 modules still
held their tests inline, in `#[cfg(test)] mod tests { … }` blocks, and the
report counted those lines as `sb`'s code. Test code is nearly always
covered, so it hid what isn't: the gate read 98.24% of lines and 97.61% of
functions over a total of which nearly half was tests. `diff-cover` had the
same fault: a change's test lines counted toward its 90%.

## Decision

- **Every inline test module moves** to the `tests.rs` Rust resolves for
  `mod tests;` (the second one of sb-python-env's `isolate` to
  `isolate/tests/applied.rs`). Only the location changes: relative
  `include_str!` paths gain a `../`, insta snapshots move beside the file
  that names them, the test that runs itself again by name in `applied`
  names its new path, and no test, assertion or line of production
  code is otherwise added, dropped or edited. The test fakes (`testing.rs`,
  `testing/`) keep theirs: the coverage run leaves them out already
  (ADR-040). Two small helpers other modules' tests share, sb-term-ui's
  `sgr` and the `testing` module in sb-motd's `wtmp`, hold no tests and
  stay.
- **The floors are reset to the same tree's production code**, measured by
  `check.sh`'s coverage step as ADR-025 sets out, as root:

| Floor | Before | Measured after the move | Now |
|---|---|---|---|
| Lines | 98.40% | 97.177% (56,101 of 57,731) | 97.18% |
| Functions | 97.66% | 97.179% (7,613 of 7,834) | 97.18% |

- **The tolerance stays** at 0.5 points.

## Why

- **The numbers fall, the bar doesn't.** Counting each production line
  once, the same tree covers 54,269 of 55,567 (97.66%) before the move and
  after it. The old floor would now fail a tree no less tested.
- **A floor over production code is the stricter one.** An untested
  production line can no longer be made up for by the lines of the tests
  around it.

## Considered

- **Keep the tests inline and exclude them from the report:**
  cargo-llvm-cov excludes by file name, not by module, and
  `#[coverage(off)]` is unstable and forbidden by CONSTRAINTS.md.
- **Keep the old floors and write tests up to them:** the uncovered lines
  are mostly error paths of calls that don't fail in a test; tests written
  to reach a number assert little. New code is held to 90% of its changed
  lines, now counted without its tests.
- **Move the modules as each file is next edited:** every such change
  would shift the floor's base again.

## Consequences

- `git blame` on a moved test shows the move. The dedent changed nearly
  every line, so `git blame -w -C` is what reaches past it, for most lines;
  `git log --follow` stops at it.
- The floor guard reads a moved line as removed in one file and added in
  another, so this change lists every moved test and assertion, and every
  host path in them, once.
