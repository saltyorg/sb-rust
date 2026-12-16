@AGENTS.md

# Claude Code additions

All shared repository rules live in `AGENTS.md` (imported above). The sections
below apply only to Claude Code sessions.

## Skills workflow (mandatory in Claude Code)

The `agent-skills@addy-agent-skills` plugin is enabled for this repository
(see the hooks in `.claude/settings.json`). The `rust-skills` plugin is
switched off here (ADR-018); Rust questions go to the standard library's and
each crate's own documentation (`agent-skills:source-driven-development`).

1. **Start every session** by invoking `agent-skills:using-agent-skills` via
   the `Skill` tool, before any other work.
2. **When the phase of the work changes** (spec → plan → implementation →
   tests → debugging → review → commit → release), invoke the matching skill(s)
   from the table below. Load the skill; do not paraphrase it from memory. A
   skill loaded earlier in the session still covers its phase: do not load it
   again for the next task of the same kind (ADR-016).
3. **Follow the loaded skill's steps in order**, including its verification
   step. A task is not done until verification passes with evidence.
4. **State which skill(s) are in use** when a phase starts. If no skill fits,
   say so in one line, then proceed.

### Task → skill

| Situation | Skill |
|---|---|
| Ask is underspecified / unclear intent | `agent-skills:interview-me` |
| Rough idea needs refining | `agent-skills:idea-refine` |
| New project, feature, or significant change | `agent-skills:spec-driven-development` |
| No quality bar written down | `agent-skills:constraint-driven-development` |
| Have a spec, need tasks | `agent-skills:planning-and-task-breakdown` |
| Implementing code | `agent-skills:incremental-implementation` |
| Designing APIs / module boundaries / traits | `agent-skills:api-and-interface-design` |
| Library/crate usage where correctness matters | `agent-skills:source-driven-development` |
| High stakes or unfamiliar code | `agent-skills:doubt-driven-development` |
| Writing or changing logic, fixing bugs | `agent-skills:test-driven-development` |
| Something broke (build, test, runtime) | `agent-skills:debugging-and-error-recovery` |
| Reviewing a change | `agent-skills:code-review-and-quality` |
| Code works but is too complex | `agent-skills:code-simplification` |
| Untrusted input, auth, secrets, dependencies | `agent-skills:security-and-hardening` |
| Performance concerns | `agent-skills:performance-optimization` |
| Committing, branching, versioning | `agent-skills:git-workflow-and-versioning` |
| CI/CD pipelines | `agent-skills:ci-cd-and-automation` |
| Logging, metrics, tracing | `agent-skills:observability-and-instrumentation` |
| Docs and ADRs | `agent-skills:documentation-and-adrs` |
| Removing or migrating systems | `agent-skills:deprecation-and-migration` |
| Preparing a release / launch | `agent-skills:shipping-and-launch` |
| Context/rules setup, degraded output | `agent-skills:context-engineering` |

## Claude Code hooks and subagents

- **Library-check hook:** after an edit to a source file in a crate with
  terminal, UI, input, process, or I/O code, `.claude/hooks/library-check.sh`
  prompts for the library check. Answer it then, not at commit time. Add any
  new crate of that kind to the hook's list.
- **Review subagents:** use `agent-skills:code-reviewer`, `.claude/agents/library-reviewer.md`,
  and `agent-skills:security-auditor`. `.claude/hooks/reviewer-guidelines.sh`
  (`SubagentStart`) injects the Pragmatic Rust Guidelines cache, public-repo
  checks, `docs/testing.md`, and the `floor-guard.mjs` reminder automatically.
- **Floor-guard approval:** ask the maintainer via `AskUserQuestion` before
  writing a `Floor-approved:` line.
