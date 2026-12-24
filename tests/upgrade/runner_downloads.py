#!/usr/bin/env python3
"""The updater names why a download failed. A fake curl stands in for GitHub; no network."""
import importlib.util
import os
import stat
import sys
import tempfile
import unittest
from pathlib import Path

sys.dont_write_bytecode = True
RUNNER = Path(__file__).resolve().parents[2] / "deploy/home/formalys-runner.py"
SPEC = importlib.util.spec_from_file_location("formalys_runner", RUNNER)
runner = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(runner)

FAKE_CURL = """#!/bin/sh
while [ $# -gt 0 ]; do
  [ "$1" = -D ] && printf '%b' "$FAKE_HEADERS" >"$2"
  shift
done
echo "$FAKE_STDERR" >&2
printf '%s' "$FAKE_STATUS"
exit "$FAKE_EXIT"
"""
URL = "https://api.github.com/repos/emu479p01/formalys/releases/latest"


class Downloads(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.dir = temp.name
        curl = Path(self.dir, "curl")
        curl.write_text(FAKE_CURL)
        curl.chmod(stat.S_IRWXU)
        self.addCleanup(os.environ.update, dict(os.environ))
        os.environ["PATH"] = self.dir + os.pathsep + os.environ["PATH"]

    def failure(self, exit_code=0, status="000", headers="", stderr=""):
        os.environ.update(FAKE_EXIT=str(exit_code), FAKE_STATUS=status, FAKE_HEADERS=headers, FAKE_STDERR=stderr)
        with self.assertRaises(runner.NetworkError) as caught:
            runner.curl_fetch(URL, os.path.join(self.dir, "out"), 1024)
        return caught.exception

    def test_each_cause_has_its_code(self):
        spent = "HTTP/2 403\\r\\nx-ratelimit-remaining: 0\\r\\n"
        left = "HTTP/2 403\\r\\nx-ratelimit-remaining: 41\\r\\n"
        for code, kwargs in [
            ("certificates", {"exit_code": 77}),
            ("certificates", {"exit_code": 60}),
            ("network", {"exit_code": 6}),
            ("network", {"exit_code": 28}),
            ("rate_limited", {"status": "403", "headers": spent}),
            ("rate_limited", {"status": "429"}),
            ("network", {"status": "403", "headers": left}),
            ("network", {"status": "404"}),
        ]:
            with self.subTest(**kwargs):
                self.assertEqual(runner.map_runner_error(self.failure(**kwargs)), code)
                self.assertIn(code, runner.ERROR_CODES & runner.WORKER_CODES)

    def test_the_log_line_keeps_the_reason(self):
        failure = self.failure(exit_code=77, stderr="curl: (77) error setting\ncertificate file")
        try:
            raise runner.ProtocolError("certificates") from failure
        except runner.ProtocolError as exc:
            text = runner.failure_text(exc)
        self.assertEqual(
            text,
            "certificates: download failed from api.github.com: "
            "curl exit 77 curl: (77) error setting certificate file",
        )


if __name__ == "__main__":
    unittest.main()
