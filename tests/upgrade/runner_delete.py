#!/usr/bin/env python3
"""Deleting a staged release, against the real runner supervisor and CLI.

Uses the instance and the fake `formalys-web` of runner_restore.py. Releases are
written straight into the state directory; one is a signed bundle made here, so
that it can be fetched again. Synthetic data only; no network beyond 127.0.0.1.

Exit code 0 only when every test passes.
"""

import contextlib
import fcntl
import hashlib
import importlib.util
import io
import json
import os
import shutil
import sqlite3
import subprocess
import sys
import tarfile
import time
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import runner_restore as harness  # noqa: E402  (shared instance and fake server)


def load_runner():
    spec = importlib.util.spec_from_file_location("formalys_runner", harness.RUNNER)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


class Delete(harness.Restore):
    # ---- releases ------------------------------------------------------

    def release(self, version):
        return self.state / "releases" / version

    def stage(self, *versions):
        for version in versions:
            data = self.fake(version)
            harness.private_write(self.release(version) / "formalys-web", data, 0o500)
            harness.private_write(
                self.release(version) / "release.json",
                json.dumps({"version": version, "sha256": harness.sha(data), "source": "bundled",
                            "installed_at": "2026-01-01T00:00:00Z"}).encode())

    def set_current(self, **values):
        current = self.current()
        current.update(values)
        harness.private_write(self.state / "releases/current.json", json.dumps(current).encode())

    def releases(self):
        return sorted(p.name for p in (self.state / "releases").iterdir() if p.name != "current.json")

    def ready(self, *versions):
        self.grant()
        self.stage(*versions)
        self.start()

    def status(self):
        return self.call("status", {"id": None})["result"]

    def removable(self):
        return {e["version"]: e["removable"] for e in self.status()["staged"]}

    def delete(self, version, if_current="1.0.0", **kwargs):
        return self.call("delete", {"version": version, "if_current": if_current, "confirm": True}, **kwargs)

    def run_delete(self, version, **kwargs):
        reply = self.delete(version, **kwargs)
        self.assertTrue(reply["ok"], reply)
        self.wait(self.finished, "the deletion did not finish")
        return self.job()

    def assert_refused(self, version, error, **kwargs):
        before = self.releases()
        job = self.run_delete(version, **kwargs)
        self.assertEqual((job["op"], job["state"], job["error"]), ("delete", "failed", error), self.logs())
        self.assertEqual(self.releases(), before)
        # The final audit row follows the job.
        done = lambda: [a for a in self.audit() if a["id"] == job["id"] and a["phase"] == "done"]
        self.wait(done, "no final audit row")
        self.assertEqual([(a["op"], a["target"], a["error"]) for a in done()], [("delete", version, error)])

    # ---- tests ---------------------------------------------------------

    def test_delete_keeps_the_server_running(self):
        self.ready("1.0.1", "1.0.2")
        status = self.status()
        self.assertEqual(status["features"], ["restore", "delete_staged"])
        self.assertEqual(self.removable(), {"1.0.2": True, "1.0.1": True})
        pid = (self.state / "run/child.pid").read_bytes()
        before = self.current()

        job = self.run_delete("1.0.1")
        self.assertEqual((job["state"], job["error"], job["target"]), ("succeeded", None, "1.0.1"), self.logs())
        self.assertEqual(self.releases(), ["1.0.0", "1.0.2"])
        self.assertEqual(self.current(), before)
        self.assertEqual((self.state / "run/child.pid").read_bytes(), pid, "the server was stopped")
        self.assertEqual(self.removable(), {"1.0.2": True})
        self.assertEqual([(a["phase"], a["op"], a["target"], a["error"]) for a in self.audit() if a["id"] == job["id"]],
                         [("queued", "delete", "1.0.1", None), ("done", "delete", "1.0.1", None)])
        # The same request id answers with the first receipt and deletes nothing more.
        again = self.delete("1.0.1", request_id=job["id"])
        self.assertTrue(again["ok"], again)

    def test_releases_still_needed_are_refused(self):
        # The kit carries 1.0.9, which every start stages again.
        harness.private_write(self.kit / "formalys-web", self.fake("1.0.0"), 0o700)
        self.grant()
        harness.private_write(self.kit / "formalys-web", self.fake("1.0.9"), 0o700)
        self.stage("1.0.1", "1.0.2", "1.0.3")
        self.start()
        self.set_current(previous="1.0.1", highest_healthy="1.0.2")
        self.assertEqual(self.removable(), {"1.0.9": False, "1.0.3": True, "1.0.2": False, "1.0.1": False})
        self.assertEqual(self.status()["previous"]["version"], "1.0.1")
        for version in ("1.0.0", "1.0.1", "1.0.2", "1.0.9"):
            with self.subTest(version=version):
                self.assert_refused(version, "in_use")

    def test_a_pending_update_keeps_both_releases(self):
        self.ready("1.0.1", "1.0.2")
        self.set_current(pending={"txid": "0" * 16, "phase": "prepared", "target": "1.0.1",
                                  "from": "1.0.2", "snapshot": "backups/updates/x/web.db"})
        for version in ("1.0.1", "1.0.2"):
            with self.subTest(version=version):
                self.assert_refused(version, "in_use")
        self.assertEqual(self.removable(), {"1.0.2": False, "1.0.1": False})
        self.set_current(pending=None)

    def test_selection_unknown_versions_and_links(self):
        self.ready("1.0.1")
        outside = self.work / "outside"
        harness.private_write(outside / "keep", b"keep")
        os.symlink(outside, self.release("1.0.5"))
        self.assert_refused("1.0.1", "stale_selection", if_current="0.9.0")
        self.assert_refused("3.0.0", "not_found")
        self.assert_refused("1.0.5", "storage")
        self.assertEqual((outside / "keep").read_bytes(), b"keep")
        self.assertFalse(self.removable().get("1.0.5", False))
        # A link inside a release is removed, not followed.
        os.symlink(outside, self.release("1.0.1") / "linked")
        self.assertEqual(self.run_delete("1.0.1")["state"], "succeeded", self.logs())
        self.assertEqual((outside / "keep").read_bytes(), b"keep")

    def test_a_release_directory_of_another_owner_is_refused(self):
        self.grant()
        self.stage("1.0.1")
        runner = load_runner()
        st = type("St", (), {})()
        st.releases = str(self.state / "releases")
        st.release_dir = lambda version: str(self.release(version))
        current = self.current()
        self.assertIsNone(runner.delete_refusal(st, current, "1.0.1", "1.0.0"))
        uid = os.getuid()
        runner.os.getuid = lambda: uid + 1
        try:
            self.assertEqual(runner.delete_refusal(st, current, "1.0.1", "1.0.0")[0], "storage")
        finally:
            runner.os.getuid = lambda: uid

    def test_leftovers_are_removed_only_from_an_own_plain_directory(self):
        runner = load_runner()
        outside = self.work / "outside"
        harness.private_write(outside / ".delete-x" / "keep", b"keep")
        linked = self.work / "linked"
        os.symlink(outside, linked)
        runner.remove_leftovers(str(linked), (".delete-",))
        self.assertTrue((outside / ".delete-x/keep").exists(), "removed through a link")
        uid = os.getuid()
        runner.os.getuid = lambda: uid + 1
        try:
            runner.remove_leftovers(str(outside), (".delete-",))
        finally:
            runner.os.getuid = lambda: uid
        self.assertTrue((outside / ".delete-x/keep").exists(), "removed for another user")
        runner.remove_leftovers(str(outside), (".delete-",))
        self.assertFalse((outside / ".delete-x").exists())

    def test_the_releases_directory_is_checked_again_before_the_rename(self):
        self.grant()
        self.stage("1.0.1")
        runner = load_runner()
        st = type("St", (), {})()
        st.releases = str(self.state / "releases")
        st.release_dir = lambda version: str(self.release(version))
        moved = self.work / "moved"

        def swap(*_):
            os.rename(st.releases, moved)
            os.symlink(moved, st.releases)

        runner.bundled_version = lambda st: "1.0.0"
        runner.remove_leftovers = swap
        with self.assertRaises(runner.ReleaseError) as raised:
            runner.delete_release(st, self.current(), "1.0.1")
        self.assertEqual(raised.exception.update_code, "storage")
        self.assertTrue((moved / "1.0.1/formalys-web").exists())

    def test_a_grant_revoked_before_the_rename_deletes_nothing(self):
        self.ready("1.0.1")
        fd = os.open(self.state / "updater/grant.lock", os.O_RDWR | os.O_CREAT, 0o600)
        try:
            fcntl.flock(fd, fcntl.LOCK_EX)
            self.assertTrue(self.delete("1.0.1")["ok"])
            self.wait(lambda: self.job()["phase"] in ("deleting", "done"), "the job did not start")
            time.sleep(0.5)
            self.assertTrue(self.release("1.0.1").exists(), "deleted while the grant was changing")
            path = self.state / "updater/state.sqlite3"
            with contextlib.closing(sqlite3.connect(path, timeout=5)) as db, db:
                db.execute("DELETE FROM grants")
        finally:
            os.close(fd)
        self.wait(self.finished, "the job did not finish")
        self.assertEqual((self.job()["state"], self.job()["error"]), ("failed", "forbidden"), self.logs())
        self.assertEqual(self.releases(), ["1.0.0", "1.0.1"])

    def test_requests_the_runner_does_not_admit(self):
        self.ready("1.0.1")
        for args in ({"version": "1.0.1", "if_current": "1.0.0", "confirm": False},
                     {"version": "1.0.1", "confirm": True},
                     {"version": "../1.0.1", "if_current": "1.0.0", "confirm": True}):
            reply = self.call("delete", args)
            self.assertEqual(reply["error"], {"code": "bad_request"}, reply)
        reply = self.delete("1.0.1", account=2)
        self.assertEqual(reply["error"], {"code": "forbidden"}, reply)
        self.assertEqual(self.cli("update-operator", "revoke", str(harness.OWNER)).returncode, 0)
        reply = self.delete("1.0.1")
        self.assertEqual(reply["error"], {"code": "forbidden"}, reply)
        self.assertEqual(self.releases(), ["1.0.0", "1.0.1"])

    def test_nothing_is_deleted_while_another_task_runs(self):
        self.ready("1.0.1", "1.0.2")
        fd = os.open(self.state / "lock", os.O_RDWR | os.O_CREAT, 0o600)
        try:
            fcntl.flock(fd, fcntl.LOCK_EX)
            self.assertTrue(self.delete("1.0.1")["ok"])
            self.assertEqual(self.delete("1.0.2")["error"], {"code": "busy"})
            refused = self.cli("update-delete", "1.0.2")
            self.assertNotEqual(refused.returncode, 0)
            self.assertIn("another update is running", refused.stderr)
            self.assertEqual(self.releases(), ["1.0.0", "1.0.1", "1.0.2"])
        finally:
            os.close(fd)
        self.wait(self.finished, "the deletion did not finish")
        self.assertEqual(self.releases(), ["1.0.0", "1.0.2"])

    def test_an_interrupted_deletion_is_finished_later(self):
        self.grant()
        self.stage("1.0.1", "1.0.2")
        self.start(FORMALYS_TEST_CRASH="delete-renamed")
        self.assertTrue(self.delete("1.0.1")["ok"])
        self.supervisor.wait(timeout=60)
        self.assertEqual(self.supervisor.returncode, 99, self.logs())
        self.wait_lease_free()
        self.assertEqual([n for n in self.releases() if not n.startswith(".")], ["1.0.0", "1.0.2"])
        self.assertEqual(len(self.releases()), 3, "the leftover of the deletion is expected")
        self.start()
        self.assertEqual(self.releases(), ["1.0.0", "1.0.2"])
        self.assertEqual((self.job()["state"], self.job()["error"]), ("failed", "interrupted"))
        self.assertEqual(self.removable(), {"1.0.2": True})

        # On the command line the next deletion clears the leftover.
        self.stage("1.0.1")
        crashed = subprocess.run(
            self.argv("update-delete", "1.0.1"), capture_output=True, text=True, timeout=60,
            env=dict(os.environ, FORMALYS_TEST_CRASH="delete-renamed"))
        self.assertEqual(crashed.returncode, 99, crashed.stderr)
        self.assertEqual(self.removable(), {"1.0.2": True})
        self.assertEqual(self.cli("update-delete", "1.0.2").returncode, 0)
        self.assertEqual(self.releases(), ["1.0.0"])

    def test_the_command_line(self):
        self.grant()
        self.stage("1.0.1", "1.0.2")
        self.set_current(previous="1.0.2")
        for version, message in (("1.0.0", "running version"), ("1.0.2", "kept for a roll back"),
                                 ("3.0.0", "not staged"), ("x", "invalid")):
            refused = self.cli("update-delete", version)
            self.assertNotEqual(refused.returncode, 0, version)
            self.assertIn(message, refused.stderr)
        result = self.cli("update-delete", "1.0.1")
        self.assertEqual((result.returncode, result.stdout), (0, "deleted: 1.0.1\n"), result.stderr)
        self.assertEqual(self.releases(), ["1.0.0", "1.0.2"])
        row = self.audit()[-1]
        self.assertEqual((row["op"], row["phase"], row["target"], row["error"]), ("delete", "done", "1.0.1", None))
        self.assertEqual(json.loads(row["actor"])["kind"], "cli")

    def test_a_deletion_makes_room_in_the_list(self):
        self.ready(*["1.1.%d" % n for n in range(21)])
        listed = [e["version"] for e in self.status()["staged"]]
        self.assertEqual((len(listed), "1.1.0" in listed), (20, False))
        self.assertEqual(self.run_delete("1.1.20")["state"], "succeeded", self.logs())
        self.assertIn("1.1.0", [e["version"] for e in self.status()["staged"]])

    def test_a_deleted_release_can_be_fetched_again(self):
        bundle = self.signed_bundle("1.0.1")
        self.grant()
        self.assertEqual(self.cli("update-fetch", "--file", str(bundle)).returncode, 0)
        harness.private_write(
            self.state / "staging/latest-cache.json",
            json.dumps({"version": "1.0.1", "min_runner": "1.0.0", "input_min": 11,
                        "input_max": 11, "output": 11, "notes": ""}).encode())
        self.start()
        self.assertEqual((self.status()["latest"]["eligible"], self.status()["staged"][0]["eligible"]),
                         (True, True))
        self.assertEqual(self.run_delete("1.0.1")["state"], "succeeded", self.logs())
        status = self.status()
        self.assertEqual((status["staged"], status["latest"]["eligible"], status["highest_healthy"]),
                         ([], True, "1.0.0"))
        result = self.cli("update-fetch", "--file", str(bundle))
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual([(e["version"], e["eligible"], e["removable"]) for e in self.status()["staged"]],
                         [("1.0.1", True, True)])

    def signed_bundle(self, version):
        private, public = self.work / "release.key", self.work / "release.pem"
        subprocess.run(["openssl", "genpkey", "-algorithm", "ed25519", "-out", str(private)],
                       check=True, capture_output=True)
        subprocess.run(["openssl", "pkey", "-in", str(private), "-pubout", "-out", str(public)],
                       check=True, capture_output=True)
        der = subprocess.run(["openssl", "pkey", "-pubin", "-in", str(public), "-outform", "DER"],
                             check=True, capture_output=True).stdout
        digest = harness.sha(der)
        harness.private_write(self.kit / "release-keys" / (digest[:16] + ".pem"), public.read_bytes())
        harness.private_write(
            self.kit / "build-info.json",
            json.dumps({"test-build": True, "version": "1.0.0", "schema": 11,
                        "test-keys": {digest[:16]: digest}}).encode())
        binary = self.fake(version)
        name = "formalys-web-%s-linux-x86_64" % version
        manifest = json.dumps(
            {"format": 1, "project": "formalys", "tag": "v" + version, "version": version,
             "commit": "0" * 40, "target": "x86_64-unknown-linux-musl", "key_id": digest[:16],
             "min_runner": "1.0.0", "schema": {"input_min": 11, "input_max": 11, "output": 11},
             "notes": "", "files": [{"name": name, "size": len(binary), "sha256": harness.sha(binary)}],
             "oci": None}).encode()
        harness.private_write(self.work / "manifest.json", manifest)
        subprocess.run(["openssl", "pkeyutl", "-sign", "-rawin", "-inkey", str(private), "-in",
                        str(self.work / "manifest.json"), "-out", str(self.work / "manifest.sig")],
                       check=True, capture_output=True)
        bundle = self.work / "bundle.tar.gz"
        with tarfile.open(bundle, "w:gz", format=tarfile.USTAR_FORMAT) as tar:
            for entry, data in (("manifest.json", manifest),
                                ("manifest.sig", (self.work / "manifest.sig").read_bytes()), (name, binary)):
                info = tarfile.TarInfo(entry)
                info.size = len(data)
                tar.addfile(info, io.BytesIO(data))
        return bundle


# The restore tests run in their own file; only the instance helpers are shared.
for name in dir(harness.Restore):
    if name.startswith("test_") and name not in Delete.__dict__:
        setattr(Delete, name, None)
del harness.Restore

if __name__ == "__main__":
    unittest.main()
