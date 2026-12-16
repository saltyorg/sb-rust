"""job.py's own logic: expressions, conditions, the workflow's runners and
steps, the runner's file commands. Run in each rehearsal container on
that image's Python before the job (scripts/ci-rehearsal.sh), or by hand:

    python3 -m unittest discover --start-directory scripts/ci-rehearsal
"""

from __future__ import annotations

import hashlib
import os
import re
import subprocess  # nosec B404 # the tests run git and bash on their own scratch repositories
import sys
import tempfile
import unittest
from pathlib import Path
from typing import Any, ClassVar
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parent))

import job

HERE = Path(__file__).resolve().parent
CI = HERE.parents[1] / ".github" / "workflows" / "ci.yml"
PROVISION = HERE / "provision.sh"
RELEASE = CI.parent / "release.yml"


class Expressions(unittest.TestCase):
    ctx: ClassVar[dict[str, Any]] = {
        "github": {
            "base_ref": "",
            "token": job.NO_TOKEN,
            "server_url": "https://github.com",
        },
        "inputs": {"fallback": "none", "tool": "a@1"},
        "matrix": {"runner": "ubuntu-24.04-arm"},
    }

    def test_literals_and_paths(self) -> None:
        self.assertEqual(job.evaluate("'it''s'", {}), "it's")
        self.assertEqual(job.evaluate("2", {}), 2.0)
        self.assertIs(job.evaluate("true", {}), True)
        self.assertIsNone(job.evaluate("null", {}))
        self.assertEqual(job.evaluate("matrix.runner", self.ctx), "ubuntu-24.04-arm")
        self.assertEqual(job.evaluate("Matrix.RUNNER", self.ctx), "ubuntu-24.04-arm")
        self.assertIsNone(job.evaluate("github.nothing.here", self.ctx))

    def test_equality_ignores_case_and_coerces(self) -> None:
        self.assertIs(
            job.evaluate("runner.os != 'Windows'", {"runner": {"os": "Linux"}}), True
        )
        self.assertIs(job.evaluate("'LINUX' == 'linux'", {}), True)
        self.assertIs(job.evaluate("'1' == 1", {}), True)
        self.assertIs(job.evaluate("null == 0", {}), True)
        self.assertIs(job.evaluate("'a' == 1", {}), False)

    def test_and_or_give_an_operand(self) -> None:
        # install-action's token: '' unless the fallback is cargo-binstall.
        text = "inputs.fallback == 'cargo-binstall' && github.token || ''"
        self.assertEqual(job.evaluate(text, self.ctx), "")
        text = "github.server_url == 'https://github.com' && 'tok' || ''"
        self.assertEqual(job.evaluate(text, self.ctx), "tok")
        self.assertEqual(job.evaluate("'' || 'b'", {}), "b")
        self.assertEqual(job.evaluate("'a' && ''", {}), "")
        self.assertIs(job.evaluate("!(1 == 1)", {}), False)
        self.assertIs(job.evaluate("!''", {}), True)

    def test_contexts_the_rehearsal_lacks_fail(self) -> None:
        for text in ("secrets.TOKEN", "needs.a.result", "vars.X"):
            with self.subTest(text=text), self.assertRaises(job.JobError):
                job.evaluate(text, self.ctx)

    def test_unreadable_expressions_fail(self) -> None:
        for text in ("contains(github.ref, 'x')", "1 ==", "(1", "a b", "'x' $ 1"):
            with self.subTest(text=text), self.assertRaises(job.JobError):
                job.evaluate(text, self.ctx)

    def test_interpolate(self) -> None:
        self.assertEqual(
            job.interpolate("task / ${{ matrix.runner }}", self.ctx),
            "task / ubuntu-24.04-arm",
        )
        self.assertEqual(job.interpolate("${{ github.base_ref }}", self.ctx), "")
        self.assertEqual(job.interpolate(0, self.ctx), "0")
        self.assertEqual(job.interpolate(False, self.ctx), "false")
        self.assertEqual(job.interpolate("${{ 1 == 1 }}", {}), "true")

    def test_conditions(self) -> None:
        self.assertTrue(job.condition(None, {}, "success"))
        self.assertFalse(job.condition(None, {}, "failure"))
        self.assertTrue(job.condition("always()", {}, "failure"))
        self.assertTrue(job.condition("${{ always() }}", {}, "failure"))
        self.assertTrue(job.condition("failure()", {}, "failure"))
        self.assertFalse(job.condition("failure()", {}, "success"))
        # No status function: success() && (...).
        self.assertFalse(
            job.condition(
                "runner.os == 'Linux'", {"runner": {"os": "Linux"}}, "failure"
            )
        )
        self.assertTrue(
            job.condition(
                "runner.os == 'Linux'", {"runner": {"os": "Linux"}}, "success"
            )
        )
        self.assertFalse(
            job.condition(
                "runner.os != 'Linux'", {"runner": {"os": "Linux"}}, "success"
            )
        )


class Workflow(unittest.TestCase):
    def test_platforms(self) -> None:
        self.assertEqual(job.platform("ubuntu-22.04"), ("22.04", "amd64"))
        self.assertEqual(job.platform("ubuntu-26.04-arm"), ("26.04", "arm64"))
        for label in ("ubuntu-latest", "windows-2025", "ubuntu-24.04-armv7"):
            with self.subTest(label=label), self.assertRaises(job.JobError):
                job.platform(label)

    def test_matrix(self) -> None:
        data = {"strategy": {"matrix": {"a": [1, 2], "b": ["x"]}}}
        self.assertEqual(
            job.combinations(data), [{"a": 1, "b": "x"}, {"a": 2, "b": "x"}]
        )
        self.assertEqual(job.combinations({}), [{}])
        with self.assertRaises(job.JobError):
            job.combinations(
                {"strategy": {"matrix": {"a": [1], "include": [{"a": 2}]}}}
            )

    def test_ci_yml_task_runners(self) -> None:
        # The rehearsal's runners are ci.yml's: each one a label it knows.
        found = job.runners(job.load(CI), "task")
        labels = [label for label, _ in found]
        self.assertTrue(labels)
        self.assertEqual(len(set(labels)), len(labels))
        for label in labels:
            job.platform(label)
        self.assertIn("ubuntu-22.04", labels)
        self.assertIn("ubuntu-26.04-arm", labels)

    def test_ci_yml_task_steps_are_ones_the_rehearsal_runs(self) -> None:
        # Every step of ci.yml's task job is a `run` in a shell the
        # rehearsal starts, or an owner/repo@commit action, and its name,
        # env and condition evaluate: a step it can't run fails here, not
        # an hour into a rehearsal.
        data = job.load(CI)
        task = job.job_of(data, "task")
        shell = ((data.get("defaults") or {}).get("run") or {}).get("shell")
        for label, combo in job.runners(data, "task"):
            ctx = {
                "matrix": combo,
                "github": {"base_ref": "", "token": job.NO_TOKEN},
                "runner": {"os": "Linux"},
                "env": {},
                "steps": {"released": {"outputs": {"released": "no"}}},
            }
            for step in task["steps"]:
                with self.subTest(
                    label=label, step=step.get("name") or step.get("uses")
                ):
                    self.assertTrue(("run" in step) != ("uses" in step))
                    if "uses" in step:
                        _, _, ref = job.uses_parts(step["uses"])
                        self.assertRegex(ref, r"^[0-9a-f]{40}$")
                    else:
                        job.shell_argv(step.get("shell") or shell, Path("/x.sh"))
                    job.interpolate(step.get("name", ""), ctx)
                    for value in (step.get("env") or {}).values():
                        job.interpolate(value, ctx)
                    job.condition(step.get("if"), ctx, "failure")

    def test_jobs_and_steps_the_rehearsal_cannot_run_fail(self) -> None:
        extras: tuple[dict[str, Any], ...] = (
            {"if": "always()"},
            {"services": {}},
            {"container": "a"},
        )
        for extra in extras:
            data = {"jobs": {"j": {"runs-on": "ubuntu-24.04", "steps": [], **extra}}}
            with self.subTest(extra=extra), self.assertRaises(job.JobError):
                job.job_of(data, "j")

    def test_a_jobs_needs_orders_it_and_gives_its_steps_nothing(self) -> None:
        # The rehearsal runs one job alone: the jobs it needs ran on GitHub
        # before it, and their outputs aren't there, so a step that reads
        # one fails rather than read it as empty.
        step = {"run": "echo ${{ needs.plan.outputs.version }}"}
        data = {
            "jobs": {
                "j": {"runs-on": "ubuntu-24.04", "needs": ["plan"], "steps": [step]}
            }
        }
        run = job.Job(data, "j", "ubuntu-24.04", Path("/src"), "0" * 40)
        with self.assertRaises(job.JobError):
            job.interpolate(step["run"], run.contexts({}))

    def test_release_yml_builds_nothing_before_plan_passes(self) -> None:
        # plan checks the tag and the tagged commit's CI and conformance
        # runs: every other job waits for it, so a tag that fails it starts
        # none of the gate's hours.
        jobs = job.load(RELEASE)["jobs"]
        for name, spec in jobs.items():
            if name == "plan":
                continue
            needs = spec.get("needs") or []
            with self.subTest(job=name):
                self.assertIn("plan", [needs] if isinstance(needs, str) else needs)

    def test_release_yml_attests_the_assets_from_publish_alone(self) -> None:
        # The assets' build provenance is signed and stored by publish,
        # before the release is made from them; publish alone may mint an
        # OIDC token or write an attestation.
        data = job.load(RELEASE)
        self.assertEqual(data["permissions"], {"contents": "read"})
        for name, spec in data["jobs"].items():
            granted = spec.get("permissions") or {}
            with self.subTest(job=name):
                for scope in ("id-token", "attestations"):
                    want = "write" if name == "publish" else None
                    self.assertEqual(granted.get(scope), want)
        steps = data["jobs"]["publish"]["steps"]
        uses = [str(s.get("uses", "")).split("@")[0] for s in steps]
        attest = uses.index("actions/attest")
        self.assertEqual(steps[attest]["with"], {"subject-path": "dist/*"})
        self.assertLess(attest, uses.index("softprops/action-gh-release"))

    def test_release_yml_containers_steps_are_ones_the_rehearsal_runs(self) -> None:
        # The containers job's rehearsal (ci-rehearsal.sh --containers)
        # loads the job and evaluates each step's name, env and condition
        # as a tag push gives them.
        data = job.load(RELEASE)
        shell = ((data.get("defaults") or {}).get("run") or {}).get("shell")
        for label, _ in job.runners(data, "containers"):
            run = job.Job(
                data, "containers", label, Path("/src"), "0" * 40, tag="1.0.0"
            )
            ctx = run.contexts(run.env_for(data.get("env"), run.job.get("env")))
            for step in run.job["steps"]:
                with self.subTest(
                    label=label, step=step.get("name") or step.get("uses")
                ):
                    self.assertTrue(("run" in step) != ("uses" in step))
                    if "uses" in step:
                        _, _, ref = job.uses_parts(step["uses"])
                        self.assertRegex(ref, r"^[0-9a-f]{40}$")
                    else:
                        job.shell_argv(step.get("shell") or shell, Path("/x.sh"))
                        job.interpolate(step["run"], ctx)
                    job.interpolate(step.get("name", ""), ctx)
                    for value in (step.get("env") or {}).values():
                        job.interpolate(value, ctx)
                    job.condition(step.get("if"), ctx, "success")
                    job.condition(step.get("if"), ctx, "failure")

    def test_a_steps_outputs_are_its_context(self) -> None:
        data = {
            "jobs": {
                "j": {"runs-on": "ubuntu-24.04", "steps": [{"id": "a", "run": "true"}]}
            }
        }
        run = job.Job(data, "j", "ubuntu-24.04", Path("/src"), "0" * 40)
        run.steps["a"] = {"outputs": {"exists": "false"}, "outcome": "success"}
        ctx = run.contexts({})
        self.assertIs(
            job.condition("steps.a.outputs.exists == 'true'", ctx, "success"), False
        )
        run.steps["a"]["outputs"]["exists"] = "true"
        self.assertIs(
            job.condition("steps.a.outputs.exists == 'true'", ctx, "success"), True
        )
        # An id no step has reads as null, as on GitHub.
        self.assertIsNone(job.evaluate("steps.b.outputs.x", ctx))

    def test_ci_yml_task_job_checks_out_the_whole_history(self) -> None:
        # The rehearsal clones the whole history for any depth asked
        # (a shallow checkout reads as a whole one there), while ci.yml's
        # check.sh diffs the push's earlier commit: its checkout must ask
        # for the whole history itself.
        steps = job.job_of(job.load(CI), "task")["steps"]
        checkout = next(
            s for s in steps if str(s.get("uses", "")).startswith("actions/checkout@")
        )
        self.assertEqual(job.text_of(checkout["with"]["fetch-depth"]), "0")

    def test_what_a_step_writes_to_github_output_is_its_outputs(self) -> None:
        data = {"jobs": {"j": {"runs-on": "ubuntu-24.04", "steps": []}}}
        run = job.Job(data, "j", "ubuntu-24.04", Path("/src"), "0" * 40)
        with tempfile.TemporaryDirectory() as tmp:
            run.temp = Path(tmp)

            def step(argv: list[str], env: dict[str, str], **_: object) -> object:
                Path(env["GITHUB_OUTPUT"]).write_text("exists=true\n")
                return subprocess.CompletedProcess(argv, 0)

            with (
                mock.patch.object(run, "chown"),
                mock.patch.object(job.subprocess, "run", side_effect=step),
            ):
                self.assertEqual(run.execute(["true"], {}, Path(tmp)), 0)
        self.assertEqual(run.outputs, {"exists": "true"})

    def test_a_composite_actions_steps_see_its_earlier_steps_and_their_env(
        self,
    ) -> None:
        # A composite action's step reads its own `env` through `${{ env }}`,
        # and what an earlier step of the action wrote to GITHUB_ENV and
        # GITHUB_PATH.
        data = {"jobs": {"j": {"runs-on": "ubuntu-24.04", "steps": []}}}
        run = job.Job(data, "j", "ubuntu-24.04", Path("/src"), "0" * 40)
        steps: list[dict[str, Any]] = [
            {"run": "first", "shell": "bash"},
            {
                "run": "second ${{ env.LOCAL }} ${{ env.EARLIER }}",
                "shell": "bash",
                "env": {"LOCAL": "mine"},
            },
        ]
        seen: list[tuple[str, dict[str, str]]] = []
        with tempfile.TemporaryDirectory() as tmp:
            run.temp = Path(tmp)

            def step(argv: list[str], env: dict[str, str], **_: object) -> object:
                text = Path(argv[-1]).read_text()
                seen.append((text, dict(env)))
                if text == "first":
                    Path(env["GITHUB_ENV"]).write_text("EARLIER=set\n")
                    Path(env["GITHUB_PATH"]).write_text("/opt/invented/bin\n")
                return subprocess.CompletedProcess(argv, 0)

            with (
                mock.patch.object(run, "chown"),
                mock.patch.object(job.subprocess, "run", side_effect=step),
            ):
                self.assertEqual(run.composite(steps, run.env_for(), {}, Path(tmp)), 0)
        self.assertEqual([text for text, _ in seen], ["first", "second mine set"])
        self.assertEqual(seen[1][1]["EARLIER"], "set")
        self.assertEqual(seen[1][1]["LOCAL"], "mine")
        self.assertTrue(seen[1][1]["PATH"].startswith("/opt/invented/bin:"))
        self.assertNotIn("EARLIER", seen[0][1])

    def test_a_tag_push_is_the_tags_context(self) -> None:
        data = {"jobs": {"j": {"runs-on": "ubuntu-24.04", "steps": []}}}
        main = job.Job(data, "j", "ubuntu-24.04", Path("/src"), "0" * 40)
        self.assertEqual(main.runner_env()["GITHUB_REF"], "refs/heads/main")
        tag = job.Job(
            data, "j", "ubuntu-24.04", Path("/src"), "0" * 40, tag="1.2.3-rc.4"
        )
        env = tag.runner_env()
        self.assertEqual(
            (env["GITHUB_REF"], env["GITHUB_REF_NAME"], env["GITHUB_REF_TYPE"]),
            ("refs/tags/1.2.3-rc.4", "1.2.3-rc.4", "tag"),
        )
        self.assertEqual(
            job.interpolate("${{ github.ref_name }}", tag.contexts(env)), "1.2.3-rc.4"
        )
        self.assertEqual(tag.event()["ref"], "refs/tags/1.2.3-rc.4")

    def test_checkout_inputs_other_than_a_whole_clone_fail(self) -> None:
        run = job.Job(job.load(CI), "task", "ubuntu-24.04", Path("/src"), "0" * 40)
        for given in (
            {"fetch-depth": 2},
            {"fetch-depth": 0, "ref": "x"},
            {"path": "x"},
        ):
            step = {"uses": "actions/checkout@" + "0" * 40, "with": given}
            with self.subTest(given=given), self.assertRaises(job.JobError):
                run.action(step, {}, {})

    def test_uses(self) -> None:
        self.assertEqual(job.uses_parts("a/b@v1"), ("a/b", "", "v1"))
        self.assertEqual(
            job.uses_parts("a/b/sub/dir@" + "0" * 40), ("a/b", "sub/dir", "0" * 40)
        )
        for uses in ("./local", "docker://alpine:3", "a@v1"):
            with self.subTest(uses=uses), self.assertRaises(job.JobError):
                job.uses_parts(uses)


class Runner(unittest.TestCase):
    def test_shells(self) -> None:
        script = Path("/t/s.sh")
        self.assertEqual(
            job.shell_argv("bash", script),
            ["bash", "--noprofile", "--norc", "-eo", "pipefail", "/t/s.sh"],
        )
        self.assertEqual(job.shell_argv(None, script)[0], "bash")
        self.assertEqual(job.shell_argv("sh", script), ["sh", "-e", "/t/s.sh"])
        self.assertEqual(
            job.shell_argv("/usr/bin/env -u ENV /bin/sh -eu {0}", script),
            ["/usr/bin/env", "-u", "ENV", "/bin/sh", "-eu", "/t/s.sh"],
        )
        with self.assertRaises(job.JobError):
            job.shell_argv("pwsh", script)

    def test_env_file(self) -> None:
        text = "A=1\nB=x=y\n\nC<<EOF\nline 1\nline 2\nEOF\nD=\n"
        self.assertEqual(
            job.read_env_file(text),
            {"A": "1", "B": "x=y", "C": "line 1\nline 2", "D": ""},
        )
        with self.assertRaises(job.JobError):
            job.read_env_file("C<<EOF\nnever closed\n")
        with self.assertRaises(job.JobError):
            job.read_env_file("no equals sign\n")

    def test_inputs(self) -> None:
        action = {
            "inputs": {
                "tool": {"required": True},
                "fallback": {"default": "cargo-binstall"},
                "token": {
                    "default": "${{ github.server_url == 'https://github.com' && github.token || '' }}"
                },
                "fetch depth": {"default": 1},
            }
        }
        ctx = {"github": {"server_url": "https://github.com", "token": job.NO_TOKEN}}
        env = job.input_env(action, {"Tool": "a@1,b@2", "fallback": "none"}, ctx)
        self.assertEqual(
            env,
            {
                "INPUT_TOOL": "a@1,b@2",
                "INPUT_FALLBACK": "none",
                "INPUT_TOKEN": job.NO_TOKEN,
                "INPUT_FETCH_DEPTH": "1",
            },
        )

    def test_env_layers_and_paths(self) -> None:
        data = job.load(CI)
        run = job.Job(data, "task", "ubuntu-24.04", Path("/src"), "0" * 40)
        run.exported["FROM_STEP"] = "1"
        run.paths += ["/first", "/second"]
        env = run.env_for(
            {"W": "${{ matrix.runner }}"},
            {"J": "${{ env.W }}-job"},
            {"S": "${{ github.base_ref }}"},
        )
        self.assertEqual(env["W"], "ubuntu-24.04")
        self.assertEqual(env["J"], "ubuntu-24.04-job")
        self.assertEqual(env["S"], "")
        self.assertEqual(env["FROM_STEP"], "1")
        self.assertTrue(env["PATH"].startswith("/second:/first:"))
        self.assertEqual(env["RUNNER_ARCH"], "X64")
        self.assertEqual(env["GITHUB_WORKSPACE"], "/home/runner/work/sb-rust/sb-rust")
        arm = job.Job(data, "task", "ubuntu-26.04-arm", Path("/src"), "0" * 40)
        self.assertEqual(arm.runner_env()["RUNNER_ARCH"], "ARM64")
        self.assertEqual(arm.runner_env()["ImageOS"], "ubuntu26")
        with self.assertRaises(job.JobError):
            job.Job(data, "task", "ubuntu-20.04", Path("/src"), "0" * 40)


class PushBase(unittest.TestCase):
    """ci.yml's task step judges a push against the commit it moved main
    from, the push event's `before`, as job.py gives it to the step."""

    def test_before_comes_from_the_event(self) -> None:
        data = job.load(CI)
        run = job.Job(
            data, "task", "ubuntu-24.04", Path("/src"), "a" * 40, before="b" * 40
        )
        ctx = run.contexts({})
        self.assertEqual(ctx["github"]["event"]["before"], "b" * 40)
        self.assertEqual(ctx["github"]["event"]["after"], "a" * 40)
        self.assertEqual(job.interpolate("${{ github.event.before }}", ctx), "b" * 40)
        self.assertEqual(run.event()["before"], "b" * 40)
        # Without one, the checkout's own commit: no change of its own.
        plain = job.Job(data, "task", "ubuntu-24.04", Path("/src"), "a" * 40)
        self.assertEqual(plain.contexts({})["github"]["event"]["before"], "a" * 40)

    def base(self, before: str, base_ref: str = "") -> tuple[str, str]:
        """The base ci.yml's step gives check.sh in a two-commit
        repository, and what it printed, for a push whose `before` is
        `before` (`first`, `second`, `side` and `elsewhere` name commits)."""
        data = job.load(CI)
        step = next(
            s for s in data["jobs"]["task"]["steps"] if s.get("name") == "check.sh task"
        )
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            config = root / "gitconfig"
            config.write_text("")
            git_env = {
                "PATH": os.environ["PATH"],
                "HOME": tmp,
                "GIT_CONFIG_GLOBAL": str(config),
                "GIT_CONFIG_SYSTEM": str(config),
            }
            repo = root / "repo"

            def git(*args: str) -> str:
                out = subprocess.run(  # nosec B603 B607
                    [
                        "git",
                        "-c",
                        "user.name=t",
                        "-c",
                        "user.email=t@example.invalid",
                        *args,
                    ],
                    cwd=repo,
                    env=git_env,
                    check=True,
                    capture_output=True,
                    text=True,
                )
                return out.stdout.strip()

            repo.mkdir()
            git("init", "--quiet")
            git("commit", "--quiet", "--allow-empty", "-m", "first")
            first = git("rev-parse", "HEAD")
            git("commit", "--quiet", "--allow-empty", "-m", "second")
            second = git("rev-parse", "HEAD")
            git("update-ref", "refs/remotes/origin/main", first)
            # A commit of no history of HEAD's, and one the clone hasn't.
            side = git("commit-tree", "-m", "side", git("rev-parse", "HEAD^{tree}"))
            shas = {
                "first": first,
                "second": second,
                "side": side,
                "elsewhere": "c" * 40,
            }
            # A stand-in sudo, first on PATH: it prints check.sh's base.
            bin_dir = root / "bin"
            bin_dir.mkdir()
            sudo = bin_dir / "sudo"
            sudo.write_text(
                '#!/bin/sh\nfor a in "$@"; do last=$a; done\necho "base=$last"\n'
            )
            sudo.chmod(0o755)
            run = job.Job(
                data,
                "task",
                "ubuntu-24.04",
                Path("/src"),
                second,
                before=shas.get(before, before),
            )
            ctx = run.contexts({}, {"github": {"base_ref": base_ref}})
            env = {
                key: job.interpolate(value, ctx) for key, value in step["env"].items()
            }
            env.update(git_env, PATH=f"{bin_dir}:{os.environ['PATH']}")
            # Run as job.py runs a `run` step: its text in a file, given to
            # the step's shell.
            script = root / "step.sh"
            script.write_text(job.interpolate(step["run"], ctx))
            out = subprocess.run(  # nosec B603
                job.shell_argv(step.get("shell"), script),
                cwd=repo,
                env=env,
                check=True,
                capture_output=True,
                text=True,
            )
            printed = out.stdout + out.stderr
            base = next(
                line for line in printed.splitlines() if line.startswith("base=")
            )[5:]
            names = {sha: name for name, sha in shas.items()}
            return names.get(base, base), printed

    def test_a_push_is_judged_against_its_before(self) -> None:
        self.assertEqual(self.base("first")[0], "first")

    def test_a_new_branch_is_judged_against_head_and_says_so(self) -> None:
        base, printed = self.base("0" * 40)
        self.assertEqual(base, "HEAD")
        self.assertIn("the push has no earlier commit", printed)

    def test_a_before_that_isnt_an_ancestor_is_judged_against_head_and_says_so(
        self,
    ) -> None:
        base, printed = self.base("side")
        self.assertEqual(base, "HEAD")
        self.assertIn("isn't an ancestor of HEAD", printed)

    def test_a_before_the_clone_hasnt_is_judged_against_head_and_says_so(self) -> None:
        base, printed = self.base("elsewhere")
        self.assertEqual(base, "HEAD")
        self.assertIn("isn't in the clone", printed)

    def test_the_task_step_leaves_mutation_to_the_local_gate(self) -> None:
        data = job.load(CI)
        step = next(
            s for s in data["jobs"]["task"]["steps"] if s.get("name") == "check.sh task"
        )
        self.assertEqual(step["env"]["SB_GATE_MUTATION"], "off")
        # Kept through sudo, as check.sh runs as root, with GITHUB_ACTIONS,
        # which check.sh asks for beside it.
        kept = re.search(r"--preserve-env=(\S+)", step["run"])
        if kept is None:
            self.fail(step["run"])
        self.assertLessEqual(
            {"SB_GATE_MUTATION", "GITHUB_ACTIONS"}, set(kept.group(1).split(","))
        )

    def test_a_pull_request_keeps_its_merge_base(self) -> None:
        self.assertEqual(self.base("second", base_ref="main")[0], "first")


class RootFilesystem(unittest.TestCase):
    """rootfs.sh's helpers (the arm64 rehearsal's root): its bind list and
    its checksum line."""

    def rootfs(
        self, *argv: str, env: dict[str, str] | None = None
    ) -> subprocess.CompletedProcess[str]:
        script = 'p=$1; shift; args=("$@"); set --; source "$p"; "${args[@]}"'
        return subprocess.run(  # nosec B603 B607
            ["bash", "-c", script, "bash", str(HERE / "rootfs.sh"), *argv],
            capture_output=True,
            text=True,
            check=False,
            env={"PATH": os.environ["PATH"], **(env or {})},
        )

    def test_bind_paths_are_split_at_colons_alone(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            # A file a glob in a path would match, in the current directory.
            Path(tmp, "x1").write_text("")
            binds = "/a dir/with spaces:/b*:/c?"
            r = subprocess.run(  # nosec B603 B607
                [
                    "bash",
                    "-c",
                    'p=$1; set --; source "$p"; bind_dirs',
                    "bash",
                    str(HERE / "rootfs.sh"),
                ],
                capture_output=True,
                text=True,
                check=False,
                cwd=tmp,
                env={"PATH": os.environ["PATH"], "ROOTFS_BINDS": binds},
            )
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(
            r.stdout.splitlines(), ["/src", "/a dir/with spaces", "/b*", "/c?"]
        )
        none = self.rootfs("bind_dirs")
        self.assertEqual(none.stdout.splitlines(), ["/src"], none.stderr)

    def test_a_tarball_has_exactly_one_checksum_line(self) -> None:
        name = "ubuntu-base-24.04.3-base-arm64.tar.gz"
        digest = "a" * 64
        with tempfile.TemporaryDirectory() as tmp:
            sums = Path(tmp) / "SHA256SUMS"
            sums.write_text(
                f"{'b' * 64} *ubuntu-base-24.04.3-base-arm64xtar.gz\n"
                f"{digest} *{name}\n"
                f"{'c' * 64} *{name}.zsync\n"
            )
            r = self.rootfs("sum_line", name, str(sums))
            self.assertEqual(r.stdout, f"{digest}  {name}\n", r.stderr)
            # A dot is a dot: no other name matches it.
            r = self.rootfs(
                "sum_line", "ubuntu-base-24.04.3-base-arm64.tar_gz", str(sums)
            )
            self.assertEqual(r.stdout, "")
            # Two lines for the name: none.
            sums.write_text(f"{digest} *{name}\n{'d' * 64}  {name}\n")
            self.assertEqual(self.rootfs("sum_line", name, str(sums)).stdout, "")

    def test_every_download_is_https_only_with_a_time_limit(self) -> None:
        calls = [
            line
            for line in (HERE / "rootfs.sh").read_text().splitlines()
            if re.match(r"\s*curl\b", line)
        ]
        self.assertTrue(calls)
        for line in calls:
            with self.subTest(line=line):
                for flag in ("--proto =https", "--proto-redir =https", "--max-time"):
                    self.assertIn(flag, line)


class Workflows(unittest.TestCase):
    """What ci.yml and journal-matrix.yml ask of GitHub, run or evaluated
    here."""

    def test_only_a_pull_requests_runs_share_a_concurrency_group(self) -> None:
        # GitHub keeps one pending run per group and cancels the one
        # before it: a push, a schedule or a dispatch has a group of its
        # own, and a pull request's runs share theirs.
        for workflow in (CI, CI.parent / "journal-matrix.yml"):
            group = job.load(workflow)["concurrency"]["group"]

            def of(event: str, ref: str, run_id: str, group: str = group) -> str:
                github = {"event_name": event, "ref": ref, "run_id": run_id}
                return job.interpolate(group, {"github": github})

            with self.subTest(workflow=workflow.name):
                main = "refs/heads/main"
                for event in ("push", "schedule", "workflow_dispatch"):
                    self.assertNotEqual(of(event, main, "1"), of(event, main, "2"))
                pr = "refs/pull/7/merge"
                self.assertEqual(
                    of("pull_request", pr, "1"), of("pull_request", pr, "2")
                )

    def hand_back(self, present: tuple[str, ...]) -> tuple[int, str]:
        """ci.yml's hand-back step in a directory holding `present`, with a
        stand-in sudo that runs its command (chown to the caller's own
        ids needs no root); its status and the stand-in's arguments."""
        steps = job.job_of(job.load(CI), "task")["steps"]
        step = next(
            s
            for s in steps
            if s.get("name") == "Hand the build back to the runner user"
        )
        self.assertEqual(step.get("if"), "always()")
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            work = root / "work"
            work.mkdir()
            for name in present:
                (work / name).mkdir()
            bin_dir = root / "bin"
            bin_dir.mkdir()
            sudo = bin_dir / "sudo"
            sudo.write_text(
                '#!/bin/sh\nprintf \'%s\\n\' "$*" >>"$SUDO_LOG"\nexec "$@"\n'
            )
            sudo.chmod(0o755)
            script = root / "step.sh"
            script.write_text(step["run"])
            env = {
                "PATH": f"{bin_dir}:{os.environ['PATH']}",
                "HOME": str(root),
                "CARGO_HOME": str(work / "cargo"),
                "SUDO_LOG": str(root / "sudo.log"),
            }
            r = subprocess.run(  # nosec B603
                job.shell_argv(None, script),
                cwd=work,
                env=env,
                capture_output=True,
                text=True,
                check=False,
            )
            log = root / "sudo.log"
            called = log.read_text() if log.exists() else ""
        return r.returncode, called.replace(str(work) + "/", "")

    def test_the_hand_back_takes_what_is_there(self) -> None:
        status, called = self.hand_back(("target", "cargo"))
        self.assertEqual(status, 0, called)
        self.assertRegex(called, r"^chown -R \d+:\d+ target cargo\n$")
        # A job that failed before its first build has no target/.
        status, called = self.hand_back(("cargo",))
        self.assertEqual(status, 0, called)
        self.assertRegex(called, r"^chown -R \d+:\d+ cargo\n$")
        status, called = self.hand_back(())
        self.assertEqual((status, called), (0, ""))


class Pins(unittest.TestCase):
    """What a rehearsal downloads and runs as root is pinned: rustup-init
    and Node by release and SHA-256 (provision.sh), the privileged Docker
    sidecar by digest (ci-rehearsal.sh); the toolset's entries reach apt
    as package names only."""

    def provision(self, *argv: str) -> subprocess.CompletedProcess[str]:
        """provision.sh sourced with no arguments (its definitions only),
        then argv run as a command in that shell."""
        script = 'p=$1; shift; args=("$@"); set --; source "$p"; "${args[@]}"'
        return subprocess.run(  # nosec B603 B607
            ["bash", "-c", script, "bash", str(PROVISION), *argv],
            capture_output=True,
            text=True,
            check=False,
        )

    def test_the_sidecar_is_pinned_to_a_digest(self) -> None:
        text = (HERE.parent / "ci-rehearsal.sh").read_text()
        found = re.findall(r"(?m)^DIND=(.*)$", text)
        self.assertEqual(len(found), 1, found)
        self.assertRegex(found[0], r"^docker:[0-9]+-dind@sha256:[0-9a-f]{64}$")

    def test_rustup_and_node_are_pinned(self) -> None:
        text = PROVISION.read_text()
        for name in ("RUSTUP", "NODE"):
            self.assertRegex(text, rf"(?m)^{name}_VERSION=[0-9]+\.[0-9]+\.[0-9]+$")
            for arch in ("AMD64", "ARM64"):
                self.assertRegex(text, rf"(?m)^{name}_SHA256_{arch}=[0-9a-f]{{64}}$")
        # Nothing downloaded is piped into a shell, and no release is
        # read from a moving name.
        self.assertNotRegex(text, r"\|\s*(ba)?sh\b")
        self.assertNotIn("latest-v", text)

    def test_every_download_is_https_only_with_a_time_limit(self) -> None:
        calls = [
            line
            for line in PROVISION.read_text().splitlines()
            if re.match(r"\s*curl\b", line)
        ]
        self.assertTrue(calls)
        for line in calls:
            with self.subTest(line=line):
                for flag in ("--proto =https", "--proto-redir =https", "--max-time"):
                    self.assertIn(flag, line)

    def test_a_download_must_match_its_pinned_digest(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            f = Path(tmp) / "f"
            f.write_text("an invented download\n")
            good = hashlib.sha256(f.read_bytes()).hexdigest()
            self.assertEqual(self.provision("checked", str(f), good).returncode, 0)
            for digest in ("0" * 64, "", good[:-1], good.upper(), f"{good} x"):
                with self.subTest(digest=digest):
                    r = self.provision("checked", str(f), digest)
                    self.assertNotEqual(r.returncode, 0, r.stdout + r.stderr)

    def test_toolset_entries_are_package_names(self) -> None:
        for name in ("jq", "libc6-dev", "g++", "python3.12", "7zip", "lib32z1"):
            with self.subTest(name=name):
                self.assertEqual(self.provision("package_name", name).returncode, 0)
        for name in (
            "",
            "a",
            "-v",
            "--allow-unauthenticated",
            "Foo",
            "a b",
            "../x",
            "x;y",
            "x\ny",
            "+x",
        ):
            with self.subTest(name=name):
                self.assertNotEqual(self.provision("package_name", name).returncode, 0)


if __name__ == "__main__":
    unittest.main()
