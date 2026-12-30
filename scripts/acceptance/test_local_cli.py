import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

import acceptance_runtime as runtime
import agent_capabilities as capabilities
import spec_workflow
from local_cli import installed, once_option


class LocalAcceptance(unittest.TestCase):
    def test_adapter_defaults_and_overrides(self):
        with patch.dict(os.environ, {}, clear=True), patch.object(runtime, "installed", return_value="/agent"):
            default = runtime.agent_spec("opencode")
            self.assertEqual(default["args"], ["acp"])
            self.assertNotIn("model", default)
            self.assertNotIn("reasoning_effort", default)
            os.environ.update(PI_ACP_ARGS='--profile "test profile"', PI_MODEL="my-model",
                              PI_REASONING_EFFORT="medium", PI_ACP_ENV="MY_KEY, MY_KEY",
                              MY_KEY="private-value")
            spec = runtime.agent_spec("pi")
            self.assertEqual(spec["args"], ["--profile", "test profile"])
            self.assertEqual(spec["model"], "my-model")
            self.assertEqual(spec["reasoning_effort"], "medium")
            self.assertEqual(spec["env_passthrough"].count("MY_KEY"), 1)
            self.assertNotIn("private-value", str(spec))
            os.environ["PI_ACP_ENV"] = "MY_KEY=private-value"
            with self.assertRaises(ValueError):
                runtime.agent_spec("pi")

    def test_switch_requires_distinct_models(self):
        with patch.dict(os.environ, {}, clear=True):
            self.assertIsNone(runtime.model_pair("codex"))
            os.environ["CODEX_MODEL_A"] = "first"
            with self.assertRaises(ValueError):
                runtime.model_pair("codex")
            os.environ["CODEX_MODEL_B"] = "first"
            with self.assertRaises(ValueError):
                runtime.model_pair("codex")
            os.environ["CODEX_MODEL_B"] = "second"
            self.assertEqual(runtime.model_pair("codex"), ("first", "second"))

    def test_model_switch_reuses_session_and_checks_usage_after_restart(self):
        for version in (1, 2):
            with self.subTest(version=version):
                prompts = []
                models = ["first", "second", "second"]

                def api(method, path, body=None):
                    if method == "POST":
                        self.assertEqual(path, "/api/runs")
                        prompts.append(body)
                        return 200, {"run": {"session_id": "sid", "run_id": len(prompts)}}
                    if path == "/api/sessions/sid/state":
                        return 200, {"protocol_version": version, "foreground_state": "idle",
                                     "stop_reason": "end_turn"}
                    self.assertEqual(path, "/api/sessions/sid/usage")
                    return 200, {"turns": [{"model": model} for model in models]}

                def wait(run):
                    return {"run": {"state": "completed", "effective_config": [
                        {"category": "model", "currentValue": models[run - 1]}]},
                        "events": [{"type": "text", "text": prompts[0]["prompt"]}]}

                with patch.multiple(capabilities, api=api, wait_run=wait, log=lambda *args: None,
                                    db_turns_for_session=lambda sid: []), \
                        patch.object(capabilities, "run_cli", return_value=(0, "", "")) as cli, \
                        patch.object(capabilities, "stop_daemon") as stop, \
                        patch.object(capabilities, "start_daemon") as start:
                    capabilities.check_switch("agent", version, ("first", "second"))
                self.assertEqual(prompts[0]["session_config"], {"model": "first"})
                self.assertEqual([p.get("session_id") for p in prompts], [None, "sid", "sid"])
                cli.assert_called_once_with("session", "config", "set", "sid", "--model", "second", "--json")
                stop.assert_called_once()
                start.assert_called_once()

    def test_only_one_time_grants(self):
        permanent = {"kind": "allow_always", "optionId": "all"}
        for options in ([], [permanent], [{"kind": "allow_once"}]):
            with self.assertRaises(RuntimeError):
                once_option(options)
        for key in ("optionId", "option_id"):
            self.assertEqual(once_option([permanent, {"kind": "allow_once", key: "one"}]), "one")

    def test_approval_cannot_escape_work_directory(self):
        root = Path(runtime.ROOT)
        work = Path(spec_workflow.WORK_DIR)
        work.mkdir(exist_ok=True)
        escape = work / "escape"
        escape.symlink_to(root)
        with patch.object(spec_workflow, "api") as api:
            for directory in ("", str(root), str(escape)):
                with self.assertRaises(RuntimeError):
                    spec_workflow.approve_waiting_run("r", {"run": {
                        "state": "waiting_approval", "working_directory": directory,
                    }})
            api.assert_not_called()

    def test_package_runner_is_not_an_adapter(self):
        with tempfile.TemporaryDirectory() as tmp:
            runner = Path(tmp) / "npx"
            runner.touch(mode=0o700)
            with self.assertRaises(ValueError):
                installed(str(runner))
            adapter = runner.rename(Path(tmp) / "pi-acp")
            self.assertEqual(installed(str(adapter)), str(adapter))

    def test_missing_adapters_skip_without_starting_daemon(self):
        with tempfile.TemporaryDirectory() as tmp:
            env = dict(os.environ, PATH=tmp, REIN_BIN_DIR=tmp)
            for name in ("CODEX", "PI", "GEMINI", "OPENCODE", "AGY"):
                env[name + "_ACP_BIN"] = str(Path(tmp) / name)
            for script in ("agent_capabilities.py", "spec_workflow.py", "inbox.py"):
                with self.subTest(script=script):
                    run = subprocess.run([sys.executable, "-B", str(Path(__file__).with_name(script))],
                                         env=env, capture_output=True, text=True, timeout=10)
                    self.assertEqual(run.returncode, 0, run.stderr)
                    self.assertIn("SKIP missing executable", run.stdout)
