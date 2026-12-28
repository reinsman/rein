import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

import phase87_c
from local_cli import installed, once_option


def tearDownModule():
    shutil.rmtree(phase87_c.ROOT, ignore_errors=True)


class LocalAcceptance(unittest.TestCase):
    def test_only_one_time_grants(self):
        permanent = {"kind": "allow_always", "optionId": "all"}
        for options in ([], [permanent], [{"kind": "allow_once"}]):
            with self.assertRaises(RuntimeError):
                once_option(options)
        for key in ("optionId", "option_id"):
            self.assertEqual(once_option([permanent, {"kind": "allow_once", key: "one"}]), "one")

    def test_approval_cannot_escape_work_directory(self):
        root = Path(phase87_c.ROOT)
        work = Path(phase87_c.WORK_DIR)
        work.mkdir(exist_ok=True)
        escape = work / "escape"
        escape.symlink_to(root)
        with patch.object(phase87_c, "api") as api:
            for directory in ("", str(root), str(escape)):
                with self.assertRaises(RuntimeError):
                    phase87_c.approve_waiting_run("r", {"run": {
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
            for script in ("phase87_ab.py", "phase87_c.py", "phase852_inbox.py"):
                with self.subTest(script=script):
                    run = subprocess.run([sys.executable, "-B", str(Path(__file__).with_name(script))],
                                         env=env, capture_output=True, text=True, timeout=10)
                    self.assertEqual(run.returncode, 0, run.stderr)
                    self.assertIn("SKIP missing executable", run.stdout)
