"""Tests for scripts/check.sh fast stage, tool version checks, and path triggers."""

from __future__ import annotations

import os
import re
import unittest

from harness import (
    CRATES,
    TOOLS_MD,
    CheckResult,
    GuardTestCase,
    check_run,
)

TEST_RUNS = (
    ("tests (crates), with", "llvm-cov"),
    ("tests (doc tests)", "doc"),
    ("tests (crates), release build", "release"),
    ("mutation score", "mutants"),
)


def _cargo_subs(res: CheckResult) -> list[str]:
    return [
        c.args.split(" ", 1)[0]
        for c in res.calls
        if c.tool == "cargo"
        and c.args != "install --list"
        and not c.args.endswith(" --version")
    ]


def _guard_test_runs(res: CheckResult) -> int:
    return sum(
        1 for c in res.calls if c.tool == "python3" and "scripts/tests/run.py" in c.args
    )


def _workflow_lints(res: CheckResult) -> list[str]:
    return [
        f"{c.tool} {c.args}".strip()
        for c in res.calls
        if c.tool in {"check-jsonschema", "zizmor"} and c.args != "--version"
    ]


def _step_output(output: str, heading: str) -> str:
    start = output.find(f"== {heading}")
    if start < 0:
        raise AssertionError(f"{heading} never ran:\n{output}")
    nxt = output.find("\x1b[1m== ", start)
    return output[start:] if nxt < 0 else output[start:nxt]


class CheckFastTest(GuardTestCase):
    def test_every_stage_passes_with_matching_tools(self) -> None:
        self.assert_passes(check_run("fast"), "fast")
        self.assert_passes(check_run("task"), "task")
        self.assert_passes(check_run("full"), "full")

    def test_crate_without_deny_bans_entry_fails(self) -> None:
        bar = {
            "crates/bar/Cargo.toml": '[package]\nname = "sb-bar"\n\n[lints]\nworkspace = true\n'
        }
        self.assert_refuses(
            check_run("fast", files=bar), 1, r"sb-bar.*deny\.toml|deny\.toml.*sb-bar"
        )
        commented = {
            **bar,
            "deny.toml": CRATES["deny.toml"].replace(
                "\n]\n", '\n    # { crate = "sb-bar", wrappers = ["sb"] },\n]\n'
            ),
        }
        self.assert_refuses(check_run("fast", files=commented), 1, r"sb-bar")
        unwrapped = {
            **bar,
            "deny.toml": CRATES["deny.toml"].replace(
                "\n]\n", '\n    { crate = "sb-bar" },\n]\n'
            ),
        }
        self.assert_refuses(check_run("fast", files=unwrapped), 1, r"sb-bar")
        valid = {
            **bar,
            "deny.toml": CRATES["deny.toml"].replace(
                "\n]\n", '\n    { crate = "sb-bar", wrappers = ["sb"] },\n]\n'
            ),
        }
        self.assert_passes(check_run("fast", files=valid), "fast")

    def test_crate_without_workspace_lints_fails(self) -> None:
        for manifest in (
            '[package]\nname = "sb-foo"\n',
            '[package]\nname = "sb-foo"\n\n[lints]\nworkspace = false\n',
            '[package]\nname = "sb-foo"\nworkspace = true\n',
        ):
            self.assert_refuses(
                check_run("fast", files={"crates/foo/Cargo.toml": manifest}),
                1,
                r"crates/foo.*lints",
            )
        self.assert_refuses(
            check_run(
                "fast", files={"crates/sb/Cargo.toml": '[package]\nname = "sb"\n'}
            ),
            1,
            r"crates/sb.*lints",
        )

    def test_tool_version_mismatches_and_missing_tools(self) -> None:
        work = {"crates/foo/src/lib.rs": "pub fn f() {}\n"}
        res = check_run("task", work=work, versions={"cargo-mutants": "27.0.0"})
        self.assert_refuses(res, 2, r"cargo-mutants.*27\.0\.0.*27\.1\.0")
        self.assertTrue(
            all(
                c.args == "install --list" or c.args.endswith(" --version")
                for c in res.calls
                if c.tool == "cargo"
            ),
            res.output,
        )
        self.assert_refuses(
            check_run("fast", versions={"gitleaks": "8.30.0"}),
            2,
            r"gitleaks is 8\.30\.0; .*8\.30\.1",
        )
        self.assert_refuses(
            check_run("task", work=work, versions={"diff-cover": "9.7.3"}),
            2,
            r"diff-cover",
        )
        self.assert_refuses(check_run("full", versions={"cross": "0.2.4"}), 2, r"cross")
        self.assert_refuses(
            check_run("full", versions={"cargo-deny": "0.20.1"}), 2, r"cargo-deny"
        )
        self.assert_passes(
            check_run("task", versions={"cargo-mutants": None, "diff-cover": None}),
            "task",
        )
        self.assert_passes(
            check_run(
                "task",
                work=work,
                versions={"cargo-mutants": None},
                env={"GITHUB_ACTIONS": "true", "SB_GATE_MUTATION": "off"},
            ),
            "task",
        )

        self.assert_refuses(
            check_run("task", versions={"hyperfine": None}),
            2,
            r"hyperfine not installed",
        )
        self.assert_refuses(
            check_run("fast", versions={"gitleaks": None}), 2, r"gitleaks not installed"
        )
        self.assert_refuses(
            check_run("fast", versions={"gitleaks": "go-build"}),
            2,
            r"could not read the version of gitleaks",
        )
        self.assert_refuses(
            check_run("fast", versions={"python3": None}), 2, r"python3 not installed"
        )
        self.assert_refuses(
            check_run("full", versions={"docker": None}), 2, r"docker not installed"
        )
        self.assert_refuses(
            check_run("task", versions={"hyperfine": "not-from-cargo"}),
            2,
            r"could not read the version of hyperfine",
        )
        self.assert_refuses(
            check_run("full", versions={"cross": "not-from-cargo"}),
            2,
            r"could not read the version of cross",
        )

    def test_cargo_tools_version_read_from_binary(self) -> None:
        work = {"crates/foo/src/lib.rs": "pub fn f() {}\n"}
        own = {
            "cargo-llvm-cov": "own 0.9.1",
            "cargo-mutants": "own 27.1.0",
            "cargo-nextest": "own 0.9.151",
            "cargo-deny": "own 0.20.2",
            "hyperfine": "own 2.0.0",
            "cross": "own 0.2.5",
        }
        for ver_override in (own, None):
            res = check_run("full", work=work, versions=ver_override)
            self.assert_passes(res, "full")
            for sub in ("llvm-cov", "mutants", "nextest", "deny"):
                self.assertTrue(
                    any(
                        c.tool == f"cargo-{sub}" and c.args == f"{sub} --version"
                        for c in res.calls
                    ),
                    f"{sub}\n{res.output}",
                )
            self.assertTrue(
                any(c.tool == "hyperfine" and c.args == "--version" for c in res.calls),
                res.output,
            )
            self.assertTrue(
                any(c.tool == "cross" and c.args == "--version" for c in res.calls),
                res.output,
            )
            self.assertFalse(
                any(c.args == "synced a toolchain" for c in res.calls), res.output
            )

        self.assert_refuses(
            check_run("task", versions={"cargo-nextest": "own 0.9.150"}),
            2,
            r"cargo-nextest is 0\.9\.150; .*0\.9\.151",
        )
        self.assert_refuses(
            check_run("task", versions={"hyperfine": "own 2.0.0-dev"}),
            2,
            r"hyperfine is 2\.0\.0-dev",
        )
        self.assert_refuses(
            check_run("full", versions={"cross": "own 0.2.4"}),
            2,
            r"cross is 0\.2\.4; .*0\.2\.5",
        )

    def test_minimum_major_and_tools_table_parsing(self) -> None:
        self.assert_refuses(
            check_run("fast", versions={"python3": "3.9.19"}), 2, r"\bpython3\b"
        )
        self.assert_passes(check_run("fast", versions={"python3": "3.10.0"}), "fast")
        self.assert_passes(check_run("fast", versions={"python3": "3.14.1"}), "fast")

        # Explicit major-rule verification against check_tools.
        major_md = {
            "CONSTRAINTS.md": TOOLS_MD.replace(
                "| python3 | 3.10 | minimum |", "| python3 | 3 | major |"
            )
        }
        self.assert_refuses(
            check_run("fast", files=major_md, versions={"python3": "2.7.18"}),
            2,
            r"\bpython3\b",
        )
        self.assert_refuses(
            check_run("fast", files=major_md, versions={"python3": "4.0.0"}),
            2,
            r"\bpython3\b",
        )
        self.assert_passes(
            check_run("fast", files=major_md, versions={"python3": "3.12.3"}), "fast"
        )

        self.assert_refuses(
            check_run("task", versions={"script": "2.38.1"}), 2, r"\bscript\b"
        )
        self.assert_passes(check_run("task", versions={"script": "2.41"}), "task")
        self.assert_refuses(
            check_run("full", versions={"docker": "28.5.2"}), 2, r"\bdocker\b"
        )
        self.assert_passes(check_run("full", versions={"docker": "30.0.1"}), "full")

        minimum = {
            "CONSTRAINTS.md": TOOLS_MD.replace(
                "| hyperfine | 2.0.0 | exact |", "| hyperfine | 2.0.0 | minimum |"
            )
        }
        self.assert_refuses(
            check_run("task", files=minimum, versions={"hyperfine": "2.1.0-rc.1"}),
            2,
            r"hyperfine is 2\.1\.0-rc\.1, not a release",
        )
        self.assert_passes(
            check_run("task", files=minimum, versions={"hyperfine": "2.1.0"}), "task"
        )

        self.assert_refuses(
            check_run(
                "fast",
                files={
                    "CONSTRAINTS.md": TOOLS_MD.replace(
                        "| 3.10 | minimum |", "| 3.10 | latest |"
                    )
                },
            ),
            2,
            r"\bpython3\b",
        )
        self.assert_refuses(
            check_run(
                "fast",
                files={
                    "CONSTRAINTS.md": re.sub(
                        r"^\| gitleaks .*\n", "", TOOLS_MD, flags=re.MULTILINE
                    )
                },
            ),
            2,
            r"gitleaks",
        )

        decoy = (
            "# Constraints\n\n## Notes\n\n| Tool | Version | Rule |\n|---|---|---|\n| python3 | 99 | exact |\n\n"
            + TOOLS_MD.replace("# Constraints\n\n", "")
        )
        self.assert_passes(check_run("fast", files={"CONSTRAINTS.md": decoy}), "fast")
        after = TOOLS_MD.replace(
            "## Exceptions\n", "## Exceptions\n\n| python3 | 99 | exact |\n"
        )
        self.assert_passes(check_run("fast", files={"CONSTRAINTS.md": after}), "fast")

    def test_base_ancestor_and_commit_message_gating(self) -> None:
        good = "fix: correct the reader\n\nReview: none, a test fixture"
        res_good = check_run("full", commits=[good], base="HEAD~1")
        self.assert_passes(res_good, "full")
        self.assertRegex(res_good.output, r"check-commit-messages: OK")

        bad = check_run(
            "full",
            commits=["Fix the reader\n\nReview: none, a test fixture"],
            base="HEAD~1",
        )
        self.assert_refuses(bad, 1, r"Not a Conventional Commit.*Fix the reader")
        self.assertTrue(
            all(
                c.tool != "cargo"
                or c.args == "install --list"
                or c.args.endswith(" --version")
                for c in bad.calls
            ),
            bad.output,
        )

        at_head = check_run("full", commits=["Fix the reader"])
        self.assert_passes(at_head, "full")
        self.assertRegex(at_head.output, r"skipped: .*HEAD")
        self.assert_refuses(check_run("fast", base="no-such-ref"), 2, r"no-such-ref")

        aside = "chore: aside\n\nReview: none, a test fixture"
        one = "chore: one\n\nReview: none, a test fixture"
        non_anc = check_run("fast", side=[aside], commits=[one], base="side")
        self.assert_refuses(non_anc, 2, r"check: base side is not an ancestor of HEAD")
        self.assertEqual([c.tool for c in non_anc.calls], ["uname"], non_anc.output)
        self.assertNotRegex(non_anc.output, r"== ")
        self.assert_passes(
            check_run("fast", side=[aside], commits=[one], base="HEAD~1"), "fast"
        )

    def test_docs_only_and_script_moves(self) -> None:
        for stage in ("task", "full"):
            res = check_run(
                stage, work={"docs/specs/x.md": "x\n", "tasks/todo.md": "x\n"}
            )
            self.assert_passes(res, stage)
            self.assertRegex(res.output, r"skipped: only docs/ and tasks/ changed")
            self.assertEqual(_cargo_subs(res), ["fmt", "clippy", "clippy"], res.output)
            for tool in ("hyperfine", "diff-cover", "cross"):
                self.assertFalse(
                    any(c.tool == tool and c.args != "--version" for c in res.calls),
                    f"{tool}\n{res.output}",
                )
            self.assertTrue(
                any(c.tool == "gitleaks" and c.args != "version" for c in res.calls),
                res.output,
            )

        for work in (
            {"docs/x.md": "x\n", "crates/foo/src/lib.rs": "pub fn f() {}\n"},
            {},
            {"docs/y.md": "y\n", "CONSTRAINTS.md": TOOLS_MD + "\n"},
            {"docs/y.md": "y\n", "crates/foo/README.md": "x\n"},
        ):
            res = check_run("full", work=work)
            self.assert_passes(res, "full")
            self.assertNotRegex(res.output, r"only docs/ and tasks/ changed")
            subs = _cargo_subs(res)
            for sub in ("llvm-cov", "test", "nextest", "build", "deny"):
                self.assertIn(sub, subs, f"{sub}\n{res.output}")
            self.assertEqual(
                sum(
                    1 for c in res.calls if c.tool == "cross" and c.args != "--version"
                ),
                2,
                res.output,
            )

        committed_docs = check_run(
            "full",
            commits=["docs: note it\n\nReview: none, a test fixture"],
            base="HEAD~1",
            work={"docs/x.md": "x\n"},
        )
        self.assert_passes(committed_docs, "full")
        self.assertRegex(committed_docs.output, r"check-commit-messages: OK")
        self.assertRegex(committed_docs.output, r"only docs/ and tasks/ changed")

        fixture = {
            "crates/foo/tests/snap.txt": "a fixture a test reads\n",
            "scripts/x.sh": "true\n",
        }
        moved_in = check_run(
            "full",
            files=fixture,
            moves=[("crates/foo/tests/snap.txt", "docs/snap.txt")],
        )
        self.assert_passes(moved_in, "full")
        self.assertNotRegex(moved_in.output, r"only docs/ and tasks/ changed")
        self.assertIn("llvm-cov", _cargo_subs(moved_in), moved_in.output)

        moved_out = check_run(
            "fast", files=fixture, moves=[("scripts/x.sh", "docs/x.sh")]
        )
        self.assert_passes(moved_out, "fast")
        self.assertEqual(_guard_test_runs(moved_out), 1, moved_out.output)

    def test_gate_scripts_tests_and_workflow_linters_triggers(self) -> None:
        self.assertEqual(_guard_test_runs(check_run("fast")), 1)
        self.assertEqual(
            _guard_test_runs(check_run("fast", work={"scripts/new.sh": "true\n"})), 1
        )
        for work in (
            {"docs/x.md": "x\n"},
            {"crates/foo/src/lib.rs": "pub fn f() {}\n"},
        ):
            res = check_run("fast", work=work)
            self.assert_passes(res, "fast")
            self.assertEqual(_guard_test_runs(res), 0, res.output)
            self.assertRegex(res.output, r"skipped: nothing under scripts/ changed")
            self.assertTrue(
                any(
                    c.tool == "python3" and c.args.startswith("scripts/floor-guard.py")
                    for c in res.calls
                ),
                res.output,
            )

        expected_all = [
            "check-jsonschema --builtin-schema vendor.github-workflows .github/workflows/ci.yml",
            "check-jsonschema --builtin-schema vendor.github-actions .github/actions/a/action.yml",
            "zizmor --offline --persona=auditor --no-progress .github/",
        ]
        for stage, work in (
            ("fast", {}),
            ("fast", {".github/workflows/x.yml": "name: x\n"}),
            ("task", {".github/zizmor.yml": "rules: {}\n"}),
            ("full", {"crates/foo/src/lib.rs": "pub fn f() {}\n"}),
            ("full", {"docs/x.md": "x\n"}),
        ):
            extra_env = (
                {
                    "FLOOR_APPROVED": "Floor-approved: linter-config-changed .github/zizmor.yml — a test (the maintainer, 2026-11-25)"
                }
                if ".github/zizmor.yml" in work
                else {}
            )
            res = check_run(stage, work=work, env=extra_env)
            self.assert_passes(res, stage)
            want = (
                [
                    expected_all[0].replace("ci.yml", "ci.yml .github/workflows/x.yml"),
                    *expected_all[1:],
                ]
                if ".github/workflows/x.yml" in work
                else expected_all
            )
            self.assertEqual(
                _workflow_lints(res), want, f"{stage} {list(work)}\n{res.output}"
            )

        for stage, work in (
            ("fast", {"crates/foo/src/lib.rs": "pub fn f() {}\n"}),
            ("fast", {"scripts/new.sh": "true\n"}),
            ("task", {"docs/x.md": "x\n"}),
        ):
            res = check_run(stage, work=work)
            self.assert_passes(res, stage)
            self.assertEqual(_workflow_lints(res), [], res.output)
            self.assertRegex(res.output, r"skipped: nothing under \.github/ changed")

        logged = "#!/bin/sh\nprintf 'workflow-schemas.test.sh||||\\n' >>\"$STUB_LOG\"\n"
        res_order = check_run(
            "fast", files={"scripts/workflow-schemas.test.sh": logged}
        )
        self.assert_passes(res_order, "fast")
        order = [
            c.tool
            for c in res_order.calls
            if c.args != "--version"
            and c.tool in {"workflow-schemas.test.sh", "check-jsonschema", "zizmor"}
        ]
        self.assertEqual(
            order,
            [
                "workflow-schemas.test.sh",
                "check-jsonschema",
                "check-jsonschema",
                "zizmor",
            ],
            res_order.output,
        )

        failing_schema = check_run(
            "fast",
            files={
                "scripts/workflow-schemas.test.sh": '#!/bin/sh\necho "FAIL a misspelt job key fails" >&2\nexit 1\n'
            },
        )
        self.assert_refuses(failing_schema, 1, r"FAIL a misspelt job key fails")
        self.assertFalse(
            any(
                c.tool == "check-jsonschema" and c.args != "--version"
                for c in failing_schema.calls
            ),
            failing_schema.output,
        )

        no_actions = check_run("fast", work={".github/actions/a/action.yml": None})
        self.assert_passes(no_actions, "fast")
        self.assertEqual(
            [
                c
                for c in _workflow_lints(no_actions)
                if c.startswith("check-jsonschema")
            ],
            [
                "check-jsonschema --builtin-schema vendor.github-workflows .github/workflows/ci.yml"
            ],
            no_actions.output,
        )

        self.assert_refuses(
            check_run("fast", env={"WORKFLOW_FINDING": "check-jsonschema"}),
            1,
            r"Schema validation errors were encountered",
        )
        zizmor_fail = check_run(
            "full",
            work={"crates/foo/src/lib.rs": "pub fn f() {}\n"},
            env={"WORKFLOW_FINDING": "zizmor"},
        )
        self.assert_refuses(zizmor_fail, 14, r"unpinned-uses")
        self.assertNotIn("llvm-cov", _cargo_subs(zizmor_fail), zizmor_fail.output)

        self.assert_refuses(
            check_run("fast", versions={"check-jsonschema": "0.38.0"}),
            2,
            r"check-jsonschema is 0\.38\.0",
        )
        self.assert_refuses(
            check_run("fast", versions={"check-jsonschema": None}),
            2,
            r"check-jsonschema not installed",
        )
        self.assert_refuses(
            check_run("fast", versions={"zizmor": "1.33.1"}), 2, r"zizmor is 1\.33\.1"
        )
        self.assert_passes(
            check_run(
                "fast",
                versions={"zizmor": None, "check-jsonschema": None},
                work={"crates/foo/src/lib.rs": "pub fn f() {}\n"},
            ),
            "fast",
        )

    def test_root_ask_gating(self) -> None:
        for val, pat in (
            (
                "1",
                r"check: SB_TEST_ROOT=1 asks for the root tests, but this run isn't root",
            ),
            ("yes", r"check: SB_TEST_ROOT must be 1 or unset, got 'yes'"),
        ):
            res = check_run("task", env={"STUB_UID": "1000", "SB_TEST_ROOT": val})
            self.assert_refuses(res, 2, pat)
            self.assertEqual(res.calls, [], res.output)
            self.assertNotRegex(res.output, r"== ")

        work = {"crates/foo/src/lib.rs": "pub fn f() {}\n"}
        non_root = check_run(
            "task", work=work, env={"STUB_UID": "1000", "STUB_SKIPS": "a_root_test"}
        )
        self.assert_passes(non_root, "task")
        self.assertRegex(
            non_root.output, r"check: the root tests don't run: this run isn't root"
        )
        self.assertRegex(
            non_root.output, r"not root: the tests run without the sandbox"
        )
        self.assertEqual(
            sorted((non_root.root_tests or "").splitlines()),
            sorted(["llvm-cov unset", "doc unset", "build unset", "release unset"]),
            non_root.output,
        )
        self.assertIn(
            "\nskipped: 1\nskipped: llvm-cov::a_root_test (crates/foo/tests/t.rs): needs root\n",
            _step_output(non_root.output, TEST_RUNS[0][0]),
        )

    def test_root_run_sets_sb_test_root(self) -> None:
        if os.geteuid() != 0:
            self.skipTest("needs root")
        work = {"crates/foo/src/lib.rs": "pub fn f() {}\n"}
        for ask, pat in (
            (
                {"SB_TEST_ROOT": "1"},
                r"check: the root tests run: asked for \(SB_TEST_ROOT=1\), and this run is root",
            ),
            ({}, r"check: the root tests run: this run is root\n"),
        ):
            res = check_run("task", work=work, env=ask)
            self.assert_passes(res, "task")
            self.assertRegex(res.output, pat)
            self.assertEqual(
                sorted((res.root_tests or "").splitlines()),
                sorted(["llvm-cov 1", "doc 1", "build 1", "release 1"]),
                res.output,
            )

    def test_install_policy_rehearsal_unit_and_workflow_schema_triggers(self) -> None:
        policy_script = "#!/usr/bin/env bash\necho policy-ran\n"
        r_x86 = check_run(
            "fast",
            files={"install/tests/policy.sh": policy_script},
            work={"install/install.sh": "#!/usr/bin/env bash\n"},
        )
        self.assert_passes(r_x86, "fast")
        self.assertRegex(r_x86.output, r"policy-ran")

        r_arm = check_run(
            "fast",
            arch="aarch64",
            files={"install/tests/policy.sh": policy_script},
            work={"install/install.sh": "#!/usr/bin/env bash\n"},
        )
        self.assert_passes(r_arm, "fast")
        self.assertRegex(r_arm.output, r"x86_64-only \(this host is aarch64\)")
        self.assertNotRegex(r_arm.output, r"policy-ran")

        r_rehearsal = check_run(
            "fast",
            work={
                "scripts/ci-rehearsal/test_job.py": (
                    "import unittest\nclass T(unittest.TestCase):\n    def test_ok(self): pass\n"
                )
            },
        )
        self.assert_passes(r_rehearsal, "fast")
        self.assertNotRegex(
            r_rehearsal.output,
            r"nothing under scripts/ci-rehearsal\* or \.github/ changed",
        )

        r_schema = check_run(
            "fast", work={"scripts/workflow-schemas.test.sh": "#!/bin/sh\n# touched\n"}
        )
        self.assert_passes(r_schema, "fast")
        self.assertTrue(
            any(c.tool == "zizmor" for c in r_schema.calls), r_schema.output
        )

    def test_untracked_dash_prefixed_file_reaches_gitleaks(self) -> None:
        res = check_run(
            "fast", work={"-v": "an invented SECRET in an untracked file\n"}
        )
        self.assert_passes(res, "fast")
        self.assertIn(
            "an invented SECRET in an untracked file",
            res.gitleaks_input or "",
        )


if __name__ == "__main__":
    unittest.main()
