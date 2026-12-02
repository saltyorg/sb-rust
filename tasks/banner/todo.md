# motd's banner on sb's own toilet and boxes: tasks

Plan: [tasks/banner/plan.md](plan.md) (each task's acceptance, proof,
files and reviews). Every task follows CLAUDE.md and the plan's
conventions: tests first where behaviour changes, `scripts/check.sh fast`
after edits, `task` before hand-back, `full` before each commit, signed
Conventional Commits with `Library-check:` and `Review:` lines. Expected
outputs come only from the real programs, on invented inputs. sb runs as
root only with `SB_LOG_DIR` in `target/` or the scratchpad.

## Before Task 1

- [ ] The maintainer approves the specs, ADR-035 and this plan, and
      answers Q1 and Q2 (the motd spec's open questions).

## sb-toilet

- [ ] 1: font files, the term font, and the capture script.
- [ ] 2: FIGfonts.
- [ ] 3: toilet's options and stdin.
- [ ] 4: filters, colours and exports.
- [ ] 5: limits and hostile input (security-auditor).
- [ ] Checkpoint A: `full`; the matrix on 22.04, 24.04 and 26.04.

## sb-boxes

- [ ] 6: the config, its lookup and its messages, and the capture script.
- [ ] 7: drawing and replace rules; fancy-regex 0.20.2's size measured.
- [ ] 8: colour, widths and limits (security-auditor).
- [ ] Checkpoint B: `full`; the matrix on the three releases.

## sb motd

- [ ] 9: the title through the ports; fallbacks; stand-ins out; size
      against the ratchet (security-auditor).
- [ ] 10: the banner file through the port; Q2 applied.
- [ ] 11: time before and after; CHANGELOG, MIGRATING; specs and ADR
      approved.
- [ ] Checkpoint C: `full`; both matrices; the maintainer tries the sb
      binary.
