# motd's banner on sb's own toilet and boxes: tasks

Plan: [tasks/banner/plan.md](plan.md) (each task's acceptance, proof,
files and reviews). Every task follows CLAUDE.md and the plan's
conventions: tests first where behaviour changes, `scripts/check.sh fast`
after edits, `task` before hand-back, `full` before each commit, signed
Conventional Commits with `Library-check:` and `Review:` lines. Expected
outputs come only from the real programs, on invented inputs. sb runs as
root only with `SB_LOG_DIR` in `target/` or the scratchpad.

## Before Task 1

- [x] The maintainer approves the specs, ADR-035 and this plan, and
      answers Q1 and Q2 (2026-12-02).

## sb-toilet

- [x] 1: font files, the term font, and the capture script.
- [x] 2: FIGfonts.
- [x] 3: toilet's options and stdin.
- [x] 4: filters, colours and exports.
- [x] 5: limits and hostile input (security-auditor).
- [x] Checkpoint A: `full`; the matrix on 22.04, 24.04 and 26.04.

## sb-boxes

- [x] 6: the config, its lookup and its messages, and the capture script.
- [x] 7: drawing and replace rules; fancy-regex 0.20.2's size measured.
- [x] 8: colour, widths and limits (security-auditor).
- [x] Checkpoint B: `full`; the matrix on the three releases.

## sb motd

- [x] 9: the title through the ports; fallbacks; stand-ins out; size
      against the ratchet (security-auditor).
- [x] 10: the banner file through the port, `-c` included.
- [x] 11: time before and after; CHANGELOG, MIGRATING.
- [x] Checkpoint C: `full`; both matrices; the banner end to end in
      containers on the three releases.

## Measured (2026-12-02)

- Production glibc binary (cross, the gate's build): 23,119,648 bytes,
  under the ratchet's 23,722,171.
- In a `ubuntu:24.04` container with figlet, toilet and boxes, against
  the previous production binary: `sb motd --distro --kernel --title
  Saltbox --font ivrit --type parchment` 7.7 ms to 4.7 ms (mean of 30);
  `sb --help` 2.6 ms and `sb version` 2.7 ms, unchanged.
- The ports' matrices: sb-toilet 548 of 548 cases on each release;
  sb-boxes 1921 of 1921 on 26.04, and on 24.04 and 22.04 identical but
  for boxes built against those releases' older libraries (boxes spec,
  success criterion 2).
- The banner end to end in containers on 22.04, 24.04 and 26.04: the
  default banner equals the packaged programs' byte for byte; the glyphs
  show where the packaged boxes writes `?`; the fallbacks and warnings
  on a default install and with fonts but no boxes; `-F border:gay`, `-c`
  and a refused `-E svg`.
- The full gate's mutation step, done (2026-12-03): with the two
  crates' `MUTATION_TESTERS` entries, `check full` passed at 205b7211,
  2957 of 3357 viable mutants caught (88.1%); the checkpoints' `full`
  with it, their matrices and end-to-end runs as above. The mutants that
  change nothing the ports show are listed in each crate's
  `tests/equivalent-mutants.md`.
