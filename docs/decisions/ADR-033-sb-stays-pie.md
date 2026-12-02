# ADR-033: sb stays a position-independent executable

## Status

Accepted (the maintainer, 2026-12-02).

## Date

2026-12-02

## Context

rustc builds `x86_64-unknown-linux-gnu` and `aarch64-unknown-linux-gnu`
binaries as position-independent executables (PIE) by default, so the
kernel loads sb's own code and data at a random address (ASLR), as it
does every program Ubuntu ships. The price is paid at every start: the
dynamic loader applies the binary's relative relocations, 33,353 in the
production build at 94a25834, and touches the pages they are on.

For the short commands most of sb's time is now the kernel's: starting
the program, page faults and teardown. The performance pass of
2026-12-02 built sb as a non-PIE executable (`-C relocation-model=static`)
and measured it against the production build in Ubuntu 24.04
containers (x86_64, medians of 200 runs or more, with `perf stat`):

| | non-PIE against PIE |
|---|---|
| `sb --help`, `sb version`, Tab completion | −17 to −18% wall time |
| `sb list`, `sb validate-config` | −12% |
| page faults | about 145 fewer per run |
| memory | 1 to 1.5 MiB less per run |
| production binary | 3.3% smaller |

arm64 wasn't measured.

## Decision

sb stays a PIE. No relocation-model or linker flag changes it.

A non-PIE sb loses ASLR for its own code and data: the addresses of
every function and static in the binary become fixed and the same on
every host, which makes a memory-safety bug in sb or in one of its C
dependencies (aws-lc) easier to exploit. sb runs as root (every command
but `version` relaunches as root) and handles secrets: Saltbox's
credentials, its tokens, the Docker Hub login. Ubuntu builds its own
packages as PIE by default. A few milliseconds per command don't
outweigh that (the maintainer, 2026-12-02).

## Alternatives Considered

### Non-PIE (`-C relocation-model=static`)

- **Pros:** the gains in the table above, the largest startup gain the
  pass found.
- **Cons:** no ASLR for sb's code and data, in a root process handling
  secrets, against Ubuntu's default; arm64 not measured.
- **Declined** (the maintainer, 2026-12-02).

### Packed relocations (DT_RELR, `-z pack-relative-relocs`)

- **Pros:** keeps PIE and ASLR. The relative relocations are stored as a
  compact bitmap, so the table the loader reads shrinks and fewer of its
  pages are faulted in; part of the non-PIE gain without its cost.
- **Cons:** the loader must understand DT_RELR, which glibc does from
  2.36. The oldest supported release, Ubuntu 22.04, has glibc 2.35, and
  sb ships one glibc binary for every supported release
  ([ADR-020](ADR-020-glibc-builds-on-the-oldest-release.md)), so a
  packed binary wouldn't start there.
- **Left for later:** revisit when 22.04 is retired, which the maintainer
  expects soon (capability map, "Left for later"). Measure the startup
  gain then, on the releases still supported, before taking it.

## Consequences

- The startup cost of PIE's relocations stays; the Startup budget in
  CONSTRAINTS.md (≤ 10 ms) is met with it.
- A later proposal to drop PIE for speed needs a new ADR that supersedes
  this one.
- Packed relocations are the way to take part of the gain once glibc
  2.36 is the oldest supported release.
