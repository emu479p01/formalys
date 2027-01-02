#!/usr/bin/env python3
"""Browser restore of a backup set, against the real runner supervisor.

A small fake `formalys-web` stands in for the server and for the `instance
backup-*` commands. Every crash is a real process exit at a test crash point,
followed by a new supervisor. Synthetic data only; no network beyond 127.0.0.1.

Exit code 0 only when every test passes.
"""

import contextlib
import fcntl
import hashlib
import importlib.util
import json
import os
import shutil
import socket
import sqlite3
import ssl
import subprocess
import sys
import tempfile
import time
import threading
import unittest
import urllib.request
from pathlib import Path

RUNNER = Path(__file__).resolve().parents[2] / "deploy/home/formalys-runner.py"
NAME = "formalys-20260101T000000Z"
OWNER = 1
CONTEXT = ssl._create_unverified_context()

FAKE_WEB = r'''#!%(python)s
import json, os, shutil, signal, socket, sqlite3, ssl, subprocess, sys, threading, time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
VERSION = "%(version)s"

def out(value):
    print(json.dumps(value, separators=(",", ":")))

def option(name):
    return sys.argv[sys.argv.index(name) + 1]

def copy_data(source, dest):
    os.makedirs(dest, mode=0o700, exist_ok=True)
    src = sqlite3.connect(os.path.join(source, "web.db"))
    dst = sqlite3.connect(os.path.join(dest, "web.db"))
    src.backup(dst)
    src.close()
    dst.close()
    for top in ("files", "archive", "fonts"):
        if os.path.isdir(os.path.join(source, top)):
            shutil.copytree(os.path.join(source, top), os.path.join(dest, top))

def instance(command):
    if command == "restore-protocol":
        return out({"v": 1})
    state = option("--state-dir")
    control = {}
    if os.path.exists(os.path.join(state, "fake.json")):
        with open(os.path.join(state, "fake.json")) as stream:
            control = json.load(stream)
    with open(os.path.join(state, "fake.log"), "a") as stream:
        stream.write(json.dumps({"command": command, "env": sorted(os.environ)}) + "\n")
    if command in control.get("fail", {}):
        out({"error": control["fail"][command]})
        sys.exit(1)
    backups = os.path.join(state, "backups")
    if control.get("hold") == command:
        os.makedirs(os.path.join(backups, ".scratch-held", "set"), exist_ok=True)
        with open(os.path.join(state, "held.tmp"), "w") as stream:
            stream.write(str(os.getpid()))
        os.rename(os.path.join(state, "held.tmp"), os.path.join(state, "held"))
        while not os.path.exists(os.path.join(state, "release")):
            time.sleep(0.05)
    if command == "backup-verify":
        out({"name": option("--name"), "ok": True})
    elif command == "backup-prepare":
        copy_data(os.path.join(backups, option("--name")), option("--out"))
        out({"name": option("--name")})
    elif command == "backup-create":
        # As the real command does: refuse while a file the database names is gone.
        needed = control.get("needed")
        if needed and not os.path.exists(os.path.join(state, needed)):
            out({"error": "incomplete"})
            sys.exit(1)
        name, number = "formalys-20260201T000000Z", 0
        while os.path.exists(os.path.join(backups, name)):
            number += 1
            name = "formalys-20260201T000000Z-%%d" %% number
        copy_data(state, os.path.join(backups, name))
        out({"name": name})
    else:
        sys.exit(2)

def serve():
    state = option("--state-dir")
    host, port = option("--listen").rsplit(":", 1)
    gate = int(os.environ["FORMALYS_ACTIVATION_FD"])
    db = sqlite3.connect(os.path.join(state, "web.db"))
    marker = db.execute("SELECT value FROM marker").fetchone()[0]
    identity = db.execute("SELECT instance, env, origin FROM web_identity").fetchone()
    db.close()
    if marker == "unhealthy":
        sys.exit(1)
    phase = ["trial"]
    parent = os.getppid()

    def watch_gate():
        while True:
            byte = os.read(gate, 1)
            if byte == b"A":
                phase[0] = "armed"
            elif byte == b"B":
                phase[0] = None
                return
            else:
                os._exit(1)

    def watch_parent():
        # A real server survives its runner and is stopped as an orphan; an
        # interpreted fake cannot be recognised as one, so it leaves by itself.
        while os.getppid() == parent:
            time.sleep(0.05)
        os._exit(1)

    class Handler(BaseHTTPRequestHandler):
        def log_message(self, *args):
            pass

        def reply(self, status, body):
            self.send_response(status)
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

        def do_GET(self):
            if self.path == "/api/health":
                return self.reply(200, json.dumps({"ok": True, "activation": phase[0]}).encode())
            if self.path == "/api/context" and phase[0] is None:
                value = {"env": identity[1], "instance": identity[0], "origin": identity[2]}
                return self.reply(200, json.dumps(value).encode())
            self.reply(503, b"{}")

        def do_POST(self):
            line = self.rfile.read(int(self.headers["Content-Length"]))
            with socket.socket(socket.AF_UNIX) as sock:
                sock.connect(os.environ["FORMALYS_UPDATE_SOCKET"])
                sock.sendall(line + b"\n")
                answer = b""
                while not answer.endswith(b"\n"):
                    chunk = sock.recv(65536)
                    if not chunk:
                        break
                    answer += chunk
            self.reply(200, answer)

    def on_stop(*_):
        # What a test wants to happen between the checks before the stop and after it.
        path = os.path.join(state, "on-stop.json")
        if os.path.exists(path):
            with open(path) as stream:
                actions = json.load(stream)
            os.unlink(path)
            for argv in actions:
                if argv[0] == "write":
                    # A change to the prepared copy after it was checked.
                    for work in os.listdir(os.path.join(state, "restore-work")):
                        target = os.path.join(state, "restore-work", work, argv[1])
                        os.makedirs(os.path.dirname(target), exist_ok=True)
                        with open(target, "ab") as stream:
                            stream.write(b"changed")
                    continue
                subprocess.run(argv, check=True, capture_output=True, timeout=8)
        os._exit(0)

    signal.signal(signal.SIGTERM, on_stop)
    server = ThreadingHTTPServer((host, int(port)), Handler)
    context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    context.load_cert_chain(option("--tls-cert"), option("--tls-key"))
    server.socket = context.wrap_socket(server.socket, server_side=True)
    threading.Thread(target=watch_gate, daemon=True).start()
    threading.Thread(target=watch_parent, daemon=True).start()
    server.serve_forever()

if sys.argv[1] == "--about":
    out({"version": VERSION, "schema": 11, "gate": 1})
elif sys.argv[1] == "--update-protocol":
    out({"v": 1})
elif sys.argv[1:3] == ["instance", "serve"]:
    serve()
elif sys.argv[1] == "instance":
    instance(sys.argv[2])
else:
    sys.exit(2)
'''


def sha(data):
    return hashlib.sha256(data).hexdigest()


def private_write(path, data, mode=0o600):
    path.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
    if path.exists():
        path.chmod(0o600)
    path.write_bytes(data)
    path.chmod(mode)


def free_port():
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        return sock.getsockname()[1]


class Restore(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        temp = tempfile.TemporaryDirectory(prefix="fr-tls-")
        cls.addClassCleanup(temp.cleanup)
        cls.cert, cls.key = Path(temp.name, "cert.pem"), Path(temp.name, "key.pem")
        subprocess.run(
            ["openssl", "req", "-x509", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:prime256v1",
             "-nodes", "-days", "2", "-subj", "/CN=127.0.0.1",
             "-addext", "subjectAltName=IP:127.0.0.1", "-keyout", str(cls.key), "-out", str(cls.cert)],
            check=True, capture_output=True)

    # ---- the instance -------------------------------------------------

    def setUp(self):
        temp = tempfile.TemporaryDirectory(prefix="fr-", dir="/tmp")
        self.addCleanup(temp.cleanup)
        self.work = Path(temp.name)
        self.kit, self.state = self.work / "kit", self.work / "state"
        self.kit.mkdir(mode=0o700)
        self.state.mkdir(mode=0o700)
        shutil.copy(RUNNER, self.kit / "formalys-runner.py")
        private_write(self.kit / "build-info.json", b'{"test-build":true,"version":"1.0.0","schema":11}')
        private_write(self.kit / "formalys-web", self.fake("1.0.0"), 0o700)
        self.port = free_port()
        self.origin = "https://127.0.0.1:%d" % self.port
        self.supervisor = None
        self.addCleanup(self.stop)

        # Live data: newer than the backup.
        self.shared = b"shared attachment"
        self.lost = b"attachment deleted after the backup"
        self.damaged = b"attachment damaged on disk"
        self.extra = b"attachment added after the backup"
        self.archived = b'{"header":{"name":"archived order"}}'
        self.database(self.state, "live", OWNER)
        for data in (self.shared, self.extra):
            private_write(self.blob(self.state, data), data)
        private_write(self.blob(self.state, self.damaged), b"garbage")
        backup = self.state / "backups" / NAME
        backup.mkdir(mode=0o700, parents=True)
        (self.state / "backups").chmod(0o700)
        self.database(backup, "backup", OWNER)
        for data in (self.shared, self.lost, self.damaged):
            private_write(self.blob(backup, data), data)
        private_write(self.blob(backup / "archive" / "blobs", self.lost, ""), self.lost)
        private_write(backup / "archive/documents/Orders/a.json", self.archived)
        self.font, self.damaged_font = b"installed font", b"font damaged on disk"
        for data in (self.font, self.damaged_font):
            private_write(self.font_file(backup, data), data)
        private_write(self.font_file(self.state, self.damaged_font), b"garbage")
        self.backup = backup
        self.releases_before = None

    def fake(self, version):
        return (FAKE_WEB % {"python": sys.executable, "version": version}).encode()

    def database(self, root, marker, owner):
        path = root / "web.db"
        path.unlink(missing_ok=True)
        with contextlib.closing(sqlite3.connect(path)) as db, db:
            db.executescript(
                "CREATE TABLE web_identity(id INTEGER, instance TEXT, env TEXT, origin TEXT);"
                "CREATE TABLE FW_InstanceOwner(id INTEGER, account_id INTEGER);"
                "CREATE TABLE marker(value TEXT); PRAGMA user_version=11;")
            db.execute("INSERT INTO web_identity VALUES(1,'test','DEV',?)", (self.origin,))
            db.execute("INSERT INTO FW_InstanceOwner VALUES(1,?)", (owner,))
            db.execute("INSERT INTO marker VALUES(?)", (marker,))
        path.chmod(0o600)

    @staticmethod
    def blob(root, data, top="files"):
        digest = sha(data)
        return root / top / digest[:2] / digest

    @staticmethod
    def font_file(root, data):
        return root / "fonts" / (sha(data) + ".ttf")

    def marker(self):
        with contextlib.closing(sqlite3.connect("file:%s?mode=ro" % (self.state / "web.db"), uri=True)) as db:
            return db.execute("SELECT value FROM marker").fetchone()[0]

    def current(self):
        return json.loads((self.state / "releases/current.json").read_bytes())

    def control(self, **value):
        private_write(self.state / "fake.json", json.dumps(value).encode())

    def on_stop(self, *actions):
        private_write(self.state / "on-stop.json", json.dumps(actions).encode())

    def commands(self):
        log = self.state / "fake.log"
        return [json.loads(line) for line in log.read_text().splitlines()] if log.exists() else []

    def backup_names(self):
        return sorted(p.name for p in (self.state / "backups").iterdir() if p.name.startswith("formalys-"))

    # ---- the runner ----------------------------------------------------

    def argv(self, *command):
        args = {
            "kit": self.kit, "state": self.state, "db": self.state / "web.db", "instance": "test",
            "env": "DEV", "origin": self.origin, "listen": "127.0.0.1:%d" % self.port,
            "listen-host": "127.0.0.1", "listen-port": self.port, "host": "127.0.0.1",
            "authority": "127.0.0.1:%d" % self.port, "origin-port": self.port, "ca": self.cert,
            "cert": self.cert, "key": self.key, "log": self.work / "server.log",
            "bundled": self.kit / "formalys-web",
        }
        out = [sys.executable, "-I", str(self.kit / "formalys-runner.py")]
        for name, value in args.items():
            out += ["--" + name, str(value)]
        return out + list(command)

    def cli(self, *command):
        return subprocess.run(self.argv(*command), capture_output=True, text=True, timeout=60)

    def grant(self):
        if not (self.state / "releases/current.json").exists():
            self.assertEqual(self.cli("adopt").returncode, 0)
        result = self.cli("update-operator", "grant")
        self.assertEqual(result.returncode, 0, result.stderr)

    def start(self, **env):
        self.stop()
        with open(self.work / "runner.log", "ab") as log:
            self.supervisor = subprocess.Popen(
                self.argv("serve"), env=dict(os.environ, **env), stdout=log, stderr=log)
        self.wait(self.serving, "the server did not start")

    def stop(self):
        if self.supervisor and self.supervisor.poll() is None:
            self.supervisor.terminate()
            try:
                self.supervisor.wait(timeout=30)
            except subprocess.TimeoutExpired:
                self.supervisor.kill()
                self.supervisor.wait()

    def wait(self, check, message, seconds=60):
        deadline = time.monotonic() + seconds
        while time.monotonic() < deadline:
            if check():
                return
            if self.supervisor.poll() is not None:
                break
            time.sleep(0.05)
        self.fail("%s\n%s" % (message, self.logs()))

    def logs(self):
        parts = [self.work / "runner.log", self.state / "log/update.log", self.work / "server.log"]
        return "\n".join(p.read_text(errors="replace")[-3000:] for p in parts if p.exists())

    def serving(self):
        try:
            with urllib.request.urlopen(self.origin + "/api/context", context=CONTEXT, timeout=2) as reply:
                return reply.status == 200
        except OSError:
            return False

    def call(self, op, args, request_id=None, account=OWNER):
        request_id = request_id or "%d-%s" % (int(time.time()), os.urandom(16).hex())
        line = json.dumps({"v": 1, "id": request_id, "op": op, "actor": {"account_id": account},
                           "args": args}).encode()
        request = urllib.request.Request(self.origin + "/test/update", data=line, method="POST")
        with urllib.request.urlopen(request, context=CONTEXT, timeout=10) as reply:
            return json.loads(reply.read())

    def restore(self, name=NAME, **kwargs):
        return self.call("restore", {"name": name, "confirm": True}, **kwargs)

    def job(self):
        path = self.state / "updater/state.sqlite3"
        with contextlib.closing(sqlite3.connect(path, timeout=5)) as db:
            db.row_factory = sqlite3.Row
            row = db.execute("SELECT * FROM jobs ORDER BY rowid DESC LIMIT 1").fetchone()
            return dict(row) if row else None

    def finished(self):
        job = self.job()
        return job is not None and job["state"] not in ("queued", "running")

    def run_restore(self):
        reply = self.restore()
        self.assertTrue(reply["ok"], reply)
        self.wait(self.finished, "the restore did not finish")
        self.wait(self.serving, "the server did not come back")
        return self.job()

    def crash_restore(self, point, **env):
        self.start(FORMALYS_TEST_CRASH=point, **env)
        reply = self.restore()
        self.assertTrue(reply["ok"], reply)
        try:
            self.supervisor.wait(timeout=60)
        except subprocess.TimeoutExpired:
            self.fail("%s was not reached: %s\n%s" % (point, self.job(), self.logs()))
        self.assertEqual(self.supervisor.returncode, 99, "%s was not reached\n%s" % (point, self.logs()))
        self.wait_lease_free()

    def wait_lease_free(self):
        fd = os.open(self.state / "run/service.lease", os.O_RDWR)
        try:
            deadline = time.monotonic() + 20
            while True:
                try:
                    fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
                    return
                except OSError:
                    self.assertLess(time.monotonic(), deadline, "the old server kept running")
                    time.sleep(0.05)
        finally:
            os.close(fd)

    def check_outcome(self, marker, state, error):
        self.wait(self.finished, "the job stayed open")
        job = self.job()
        self.assertEqual((job["state"], job["error"]), (state, error), self.logs())
        self.assertEqual(self.marker(), marker)
        self.assertTrue(self.serving())
        current = self.current()
        self.assertEqual(
            (current["current"], current["previous"], current["highest_healthy"], current["pending"]),
            ("1.0.0", None, "1.0.0", None))
        self.assertIsNone(current["last"], "a restore must not look like a version switch")
        # The runner records the result first and deletes the prepared copy after it.
        self.wait(lambda: not (self.state / "restore-work").exists(), "the prepared copy was left behind")
        # Whatever happened, nothing that was live is gone.
        for data in (self.shared, self.extra):
            self.assertEqual(self.blob(self.state, data).read_bytes(), data)

    # ---- tests ---------------------------------------------------------

    def test_success(self):
        self.grant()
        self.start(FORMALYS_TEST_SECRET="not for children")
        status = self.call("status", {"id": None})
        self.assertEqual(status["result"]["features"], ["restore", "delete_staged"], status)
        job = self.run_restore()
        self.check_outcome("backup", "succeeded", None)
        for data in (self.lost, self.damaged):
            self.assertEqual(self.blob(self.state, data).read_bytes(), data)
        self.assertEqual(self.blob(self.state / "archive/blobs", self.lost, "").read_bytes(), self.lost)
        self.assertEqual((self.state / "archive/documents/Orders/a.json").read_bytes(), self.archived)
        for data in (self.font, self.damaged_font):
            self.assertEqual(self.font_file(self.state, data).read_bytes(), data)

        safety = job["safety_backup"]
        self.assertEqual(self.backup_names(), [NAME, safety])
        with contextlib.closing(sqlite3.connect(self.state / "backups" / safety / "web.db")) as db:
            self.assertEqual(db.execute("SELECT value FROM marker").fetchone()[0], "live")

        status = self.call("status", {"id": job["id"]})["result"]
        self.assertEqual(
            (status["job"]["op"], status["job"]["name"], status["job"]["safety_backup"]),
            ("restore", NAME, safety))
        self.assertEqual((status["job"]["phase"], status["last_switch"]), ("done", None))
        self.assertEqual([c["command"] for c in self.commands()],
                         ["backup-verify", "backup-prepare", "backup-create"])
        for command in self.commands():
            self.assertLessEqual(set(command["env"]), {"PATH", "LC_ALL", "LC_CTYPE", "TMPDIR"}, command)
        audit = self.audit()
        self.assertEqual([(a["phase"], a["op"], a["target"], a["error"]) for a in audit if a["id"] == job["id"]],
                         [("queued", "restore", NAME, None), ("done", "restore", NAME, None)])

    def audit(self):
        with contextlib.closing(sqlite3.connect(self.state / "updater/state.sqlite3")) as db:
            db.row_factory = sqlite3.Row
            return [dict(r) for r in db.execute("SELECT * FROM audit ORDER BY seq")]

    def test_crash_before_the_pending_record_keeps_the_old_database(self):
        self.grant()
        for point in ("restore-prepared", "restore-stopped", "restore-safety", "snapshot", "way-back"):
            with self.subTest(point=point):
                self.crash_restore(point)
                self.start()
                self.check_outcome("live", "failed", "interrupted")
                self.assertEqual(self.way_back_files(), [])

    def test_crash_after_the_pending_record_goes_back(self):
        self.grant()
        for point in ("restore-pending", "restore-file", "restore-files", "restore-swapped", "restore-trial"):
            with self.subTest(point=point):
                self.database(self.state, "live", OWNER)
                self.blob(self.state, self.lost).unlink(missing_ok=True)
                self.crash_restore(point)
                self.assertEqual(self.current()["pending"]["backup"]["name"], NAME)
                self.start()
                self.check_outcome("live", "restored", "interrupted")

    def test_crash_after_the_commit_keeps_the_restored_database(self):
        self.grant()
        self.crash_restore("restore-committed")
        self.start()
        self.check_outcome("backup", "succeeded", None)

    def test_crash_on_the_way_back(self):
        self.grant()
        for point in ("restoring", "restore-back"):
            with self.subTest(point=point):
                self.database(self.backup, "unhealthy", OWNER)
                self.crash_restore(point)
                self.assertIn("backup", self.current()["pending"])
                self.start()
                self.check_outcome("live", "restored", "trial_failed")

    def way_back_files(self):
        return sorted(p.name for p in (self.state / "backups/updates").glob("*/*")
                      if p.name in ("rollback.db", "reserve"))

    def test_a_full_disk_still_goes_back(self):
        self.grant()
        for point in ("restore-swapped", "restore-trial"):
            with self.subTest(point=point):
                self.database(self.state, "live", OWNER)
                self.start(FORMALYS_TEST_ENOSPC=point)
                self.run_restore()
                self.check_outcome("live", "restored", "no_space")
                self.assertEqual(self.way_back_files(), [])

    def test_a_full_disk_at_the_next_start_still_goes_back(self):
        self.grant()
        for point in ("restore-pending", "restore-swapped"):
            with self.subTest(point=point):
                self.database(self.state, "live", OWNER)
                self.crash_restore(point)
                self.assertEqual(self.way_back_files(), ["reserve", "rollback.db"])
                self.start(FORMALYS_TEST_ENOSPC="start")
                self.check_outcome("live", "restored", "interrupted")
                self.assertEqual(self.way_back_files(), [])

    def test_a_full_disk_takes_a_rollback_back(self):
        # The same way back serves the version switches.
        self.grant()
        self.previous_release()
        result = self.cli("rollback")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.way_back_files(), ["reserve", "rollback.db"])
        self.start(FORMALYS_TEST_ENOSPC="start")
        current = self.current()
        self.assertEqual((current["current"], current["pending"]), ("1.0.0", None))
        self.assertEqual((current["last"]["result"], self.marker()), ("failed", "live"))
        self.assertEqual(self.way_back_files(), [])

    def test_going_back_again_keeps_what_the_old_release_wrote(self):
        # Killed after the rename, before the record says so.
        self.grant()
        self.crash_restore("restore-swapped")
        self.crash_on_start("restore-back")
        self.assertEqual(self.way_back_files(), [])
        with contextlib.closing(sqlite3.connect(self.state / "web.db")) as db, db:
            db.execute("UPDATE marker SET value='written after going back'")
        self.start()
        self.check_outcome("written after going back", "restored", "interrupted")

    def test_a_record_without_a_way_back_copies_the_snapshot(self):
        self.grant()
        self.crash_restore("restore-swapped")
        current = self.current()
        del current["pending"]["back"]
        private_write(self.state / "releases/current.json", json.dumps(current).encode())
        self.start()
        self.check_outcome("live", "restored", "interrupted")

    def crash_on_start(self, point):
        with open(self.work / "runner.log", "ab") as log:
            result = subprocess.run(
                self.argv("serve"), env=dict(os.environ, FORMALYS_TEST_CRASH=point),
                stdout=log, stderr=log, timeout=60)
        self.assertEqual(result.returncode, 99, self.logs())
        self.wait_lease_free()

    def test_crash_while_recovering_at_start(self):
        self.grant()
        self.crash_restore("restore-swapped")
        self.assertEqual(self.marker(), "backup")
        for point in ("restoring", "restore-back"):
            self.crash_on_start(point)
            self.assertEqual(self.current()["pending"]["backup"]["name"], NAME)
        self.start()
        self.check_outcome("live", "restored", "interrupted")

    def test_candidate_not_healthy(self):
        self.grant()
        self.database(self.backup, "unhealthy", OWNER)
        self.start()
        self.run_restore()
        self.check_outcome("live", "restored", "trial_failed")

    def test_no_disk_space_refuses_before_the_stop(self):
        self.grant()
        self.start(FORMALYS_TEST_FREE_BYTES="1")
        server = (self.state / "run/child.pid").read_text()
        self.run_restore()
        self.check_outcome("live", "failed", "no_space")
        self.assertEqual((self.state / "run/child.pid").read_text(), server)
        self.assertEqual(self.commands(), [])
        self.assertEqual(self.backup_names(), [NAME])

    def test_disk_full_in_the_safety_backup_starts_the_server_again(self):
        self.grant()
        self.control(fail={"backup-create": "no_space"})
        self.start()
        self.run_restore()
        self.check_outcome("live", "failed", "no_space")

    def test_a_set_that_does_not_verify(self):
        self.grant()
        self.start()
        for command, code in (("backup-verify", "corrupt"), ("backup-prepare", "key_mismatch")):
            with self.subTest(command=command):
                self.control(fail={command: code})
                self.run_restore()
                self.check_outcome("live", "failed", "backup_invalid")
        self.control()
        # A blob that does not match its own name never reaches the instance.
        self.blob(self.backup, self.lost).write_bytes(b"other")
        self.run_restore()
        self.check_outcome("live", "failed", "backup_invalid")

    def test_a_lost_file_is_put_back_before_the_safety_backup(self):
        self.grant()
        self.start()
        self.control(needed=str(self.blob(self.state, self.lost).relative_to(self.state)))
        job = self.run_restore()
        self.check_outcome("backup", "succeeded", None)
        self.assertEqual(self.backup_names(), [NAME, job["safety_backup"]])

    def test_a_lost_file_the_set_does_not_have_stops_the_restore(self):
        self.grant()
        self.start()
        self.control(needed="files/not-in-any-set")
        self.run_restore()
        self.check_outcome("live", "failed", "storage")
        self.assertEqual(self.backup_names(), [NAME])

    def test_archive_conflict(self):
        self.grant()
        live = self.state / "archive/documents/Orders/a.json"
        private_write(live, b"other content")
        self.start()
        self.run_restore()
        self.check_outcome("live", "failed", "archive_conflict")
        self.assertEqual(live.read_bytes(), b"other content")
        self.assertEqual(self.backup_names(), [NAME])

    def test_a_linked_directory_is_refused(self):
        self.grant()
        outside = self.work / "outside"
        outside.mkdir()
        (self.state / "archive").symlink_to(outside)
        self.start()
        self.run_restore()
        self.wait(self.finished, "the job stayed open")
        self.assertEqual((self.job()["state"], self.job()["error"]), ("failed", "storage"))
        self.assertEqual(list(outside.iterdir()), [])

    def test_grant_is_required_and_rechecked(self):
        self.assertEqual(self.cli("adopt").returncode, 0)
        self.start()
        reply = self.restore()
        self.assertEqual(reply["error"], {"code": "forbidden"})
        self.assertIsNone(self.job())
        self.stop()
        self.grant()
        self.start()
        self.assertEqual(self.restore(account=2)["error"], {"code": "forbidden"})
        # Hold the runner lock so the grant can change after admission.
        lock = os.open(self.state / "lock", os.O_RDWR | os.O_CREAT, 0o600)
        try:
            fcntl.flock(lock, fcntl.LOCK_EX)
            self.assertTrue(self.restore()["ok"])
            self.assertEqual(self.cli("update-operator", "revoke", str(OWNER)).returncode, 0)
            self.grant()
        finally:
            os.close(lock)
        self.check_outcome("live", "failed", "forbidden")
        self.assertEqual(self.commands(), [])

    def test_a_grant_changed_during_the_stop_refuses_before_any_change(self):
        self.grant()
        # The safety backup would refuse first, so the file repair (A7) would run.
        self.control(needed=str(self.blob(self.state, self.lost).relative_to(self.state)))
        revoke = self.argv("update-operator", "revoke", str(OWNER))
        for actions in ([revoke], [revoke, self.argv("update-operator", "grant")]):
            with self.subTest(actions=len(actions)):
                self.grant()
                self.start()
                self.on_stop(*actions)
                self.run_restore()
                self.check_outcome("live", "failed", "forbidden")
                self.assertFalse(self.blob(self.state, self.lost).exists(), "a live file was changed")
                self.assertEqual(self.backup_names(), [NAME])
                self.assertEqual([c["command"] for c in self.commands()].count("backup-create"), 0)

    def test_a_grant_change_waits_for_the_change_the_check_allowed(self):
        self.grant()
        self.control(hold="backup-create")
        self.start()
        self.assertTrue(self.restore()["ok"])
        self.wait((self.state / "held").exists, "the safety backup did not start")
        revoke = subprocess.Popen(
            self.argv("update-operator", "revoke", str(OWNER)),
            stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        self.addCleanup(revoke.kill)
        time.sleep(1)
        self.assertIsNone(revoke.poll(), "the grant changed between the check and the restore")
        (self.state / "release").touch()
        self.assertEqual(revoke.wait(timeout=60), 0)
        self.check_outcome("backup", "succeeded", None)

    def test_a_prepared_copy_changed_after_prepare_is_refused(self):
        self.grant()
        for path in ("web.db", "archive/documents/Orders/a.json",
                     str(self.blob(Path(), self.lost)), "files/added-later"):
            with self.subTest(path=path):
                self.start()
                self.on_stop(["write", path])
                self.run_restore()
                self.check_outcome("live", "failed", "backup_invalid")
                self.assertEqual(self.backup_names(), [NAME])
                self.assertFalse((self.state / "archive").exists(), "a staged file reached the instance")

    def test_a_killed_runner_takes_its_helper_along(self):
        self.grant()
        for command in ("backup-verify", "backup-prepare", "backup-create"):
            with self.subTest(command=command):
                for name in ("held", "release"):
                    (self.state / name).unlink(missing_ok=True)
                self.control(hold=command)
                self.start()
                self.assertTrue(self.restore()["ok"])
                self.wait((self.state / "held").exists, "the helper did not start")
                helper = int((self.state / "held").read_text())
                self.addCleanup(subprocess.run, ["kill", "-9", str(helper)], capture_output=True)
                self.supervisor.kill()
                self.supervisor.wait()
                deadline = time.monotonic() + 10
                while self.alive(helper) and time.monotonic() < deadline:
                    time.sleep(0.05)
                self.assertFalse(self.alive(helper), "the helper outlived the runner")
                self.wait_lease_free()
                self.control()
                self.start()
                self.check_outcome("live", "failed", "interrupted")
                self.assertFalse((self.state / "backups/.scratch-held").exists())
                job = self.job()
                self.assertEqual([(a["phase"], a["error"]) for a in self.audit() if a["id"] == job["id"]],
                                 [("queued", None), ("done", "interrupted")])
                text = (self.state / "log/update.log").read_text()
                self.assertIn("restore job %s phase done state failed code interrupted" % job["id"], text)
                self.assertNotIn(str(self.work), text)

    @staticmethod
    def alive(pid):
        try:
            with open("/proc/%d/stat" % pid) as stream:
                return stream.read().rsplit(")", 1)[1].split()[0] != "Z"
        except OSError:
            return False

    def test_a_start_writes_a_missing_final_audit_row(self):
        self.grant()
        self.start()
        job = self.run_restore()
        self.stop()
        with contextlib.closing(sqlite3.connect(self.state / "updater/state.sqlite3")) as db, db:
            db.execute("DELETE FROM audit WHERE id=? AND phase='done'", (job["id"],))
        self.start()
        self.assertEqual([a["phase"] for a in self.audit() if a["id"] == job["id"]], ["queued", "done"])

    def test_the_log_of_a_restore_names_job_phase_and_code_only(self):
        self.grant()
        self.start()
        self.control(fail={"backup-verify": "corrupt"})
        job = self.run_restore()
        text = (self.state / "log/update.log").read_text()
        for line in ("restore job %s phase verifying" % job["id"],
                     "restore job %s phase verifying code backup_invalid" % job["id"],
                     "restore job %s phase done state failed code backup_invalid" % job["id"]):
            self.assertIn(line, text)
        self.assertNotIn(str(self.work), text)

    def test_names_that_are_not_backup_sets(self):
        self.grant()
        (self.state / "backups/formalys-20260102T000000Z").symlink_to(self.backup)
        self.start()
        for name in ("../" + NAME, NAME + "/..", NAME + "/files", "..", "", "formalys-x",
                     NAME + "\n", "/etc/passwd", 7):
            with self.subTest(name=name):
                self.assertEqual(self.restore(name)["error"], {"code": "bad_request"})
        for name in ("formalys-20260102T000000Z", "formalys-20260103T000000Z"):
            with self.subTest(name=name):
                self.assertEqual(self.restore(name)["error"], {"code": "not_found"})
        self.assertEqual(self.call("restore", {"name": NAME, "confirm": False})["error"],
                         {"code": "bad_request"})
        self.assertIsNone(self.job())

    def test_a_repeated_request_id_runs_once(self):
        self.grant()
        self.start()
        request_id = "%d-%s" % (int(time.time()), "a" * 32)
        first = self.restore(request_id=request_id)
        self.wait(self.finished, "the restore did not finish")
        self.wait(self.serving, "the server did not come back")
        # The restored database has the same owner, so the retry is answered.
        second = self.restore(request_id=request_id)
        self.assertEqual(first["result"], second["result"])
        other = self.restore("formalys-20260103T000000Z", request_id=request_id)
        self.assertEqual(other["error"], {"code": "id_conflict"})
        self.assertEqual([c["command"] for c in self.commands()].count("backup-create"), 1)

    def test_the_restored_owner_is_another_account(self):
        self.grant()
        self.database(self.backup, "backup", 7)
        self.start()
        job = self.run_restore()
        self.check_outcome("backup", "succeeded", None)
        self.assertEqual(self.call("status", {"id": job["id"]})["error"], {"code": "forbidden"})
        self.assertEqual(self.audit()[-1]["id"], job["id"])

    def previous_release(self):
        release = self.state / "releases/0.9.0"
        release.mkdir(mode=0o700)
        binary = self.fake("0.9.0")
        private_write(release / "formalys-web", binary, 0o500)
        private_write(release / "release.json", json.dumps(
            {"version": "0.9.0", "sha256": sha(binary), "source": "bundled",
             "installed_at": "2026-01-01T00:00:00Z"}).encode())
        current = self.current()
        current["previous"] = "0.9.0"
        private_write(self.state / "releases/current.json", json.dumps(current).encode())

    def test_rollback_to_the_previous_version_after_a_restore(self):
        self.grant()
        self.previous_release()
        self.start()
        self.run_restore()
        self.assertEqual(self.job()["state"], "succeeded", self.logs())
        current = self.current()
        self.assertEqual((current["current"], current["previous"], current["highest_healthy"]),
                         ("1.0.0", "0.9.0", "1.0.0"))
        self.stop()
        result = self.cli("rollback")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.start()
        self.assertEqual((self.current()["current"], self.marker()), ("0.9.0", "backup"))


class Client:
    """One connection to the runner that may stop listening."""

    def __init__(self, line, upload=b"", dead_after=0):
        self.data, self.dead_after, self.sent = line + b"\n", dead_after, []
        self.upload = upload
        self.reader, self.writer = socket.socketpair()
        # Always readable, so the runner's select returns at once.
        self.writer.send(b".")

    def settimeout(self, value):
        pass

    def fileno(self):
        return self.reader.fileno()

    def recv(self, size):
        data, self.data = self.data, b""
        return data

    def recv_into(self, view, size):
        count = min(size, len(self.upload))
        view[:count], self.upload = self.upload[:count], self.upload[count:]
        return count

    def sendall(self, data):
        if len(self.sent) >= self.dead_after:
            raise BrokenPipeError()
        self.sent.append(data)

    def close(self):
        self.reader.close()
        self.writer.close()


class Admission(Restore):
    """The runner in this process, with a client that does not get its replies."""

    def setUp(self):
        super().setUp()
        self.grant()
        sys.dont_write_bytecode = True
        spec = importlib.util.spec_from_file_location("formalys_runner", self.kit / "formalys-runner.py")
        self.runner = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(self.runner)
        argv = self.argv("serve")[3:-1]
        self.sup = self.runner.Supervisor(self.runner.State(self.runner.build_parser().parse_args(argv)))
        self.sup.peer_allowed = lambda conn: True
        self.ran = threading.Event()

    def dispatch(self, op, args, **client):
        request_id = "%d-%s" % (int(time.time()), os.urandom(16).hex())
        line = json.dumps({"v": 1, "id": request_id, "op": op, "actor": {"account_id": OWNER},
                           "args": args}).encode()
        self.runner.dispatch_connection(self.sup, Client(line, **client))

    def free(self):
        deadline = time.monotonic() + 10
        while self.sup.job_busy and time.monotonic() < deadline:
            time.sleep(0.02)
        self.assertFalse(self.sup.job_busy, "the job slot was not released")

    def requests(self):
        return (("restore", {"name": NAME, "confirm": True}), ("check", {}),
                ("apply", {"version": "1.0.0", "if_current": "1.0.0", "confirm": True}),
                ("rollback", {"version": "1.0.0", "if_current": "1.0.0", "confirm": True}),
                ("fetch", {"version": "1.0.1"}))

    def test_the_job_runs_when_the_reply_cannot_be_sent(self):
        for name in ("run_restore_job", "run_apply_job", "run_stage_job"):
            setattr(self.runner, name, lambda *a, **k: self.ran.set())
        for op, args in self.requests() + (("upload", {"size": 3}),):
            with self.subTest(op=op):
                self.ran.clear()
                # An upload is answered twice; the second answer is the one lost.
                self.dispatch(op, args, upload=b"abc", dead_after=1 if op == "upload" else 0)
                self.assertTrue(self.ran.wait(10), "the job did not run")
                self.free()

    def test_a_worker_that_cannot_start_finishes_the_receipt(self):
        real_connect, real_start = self.runner.updater_connect, threading.Thread.start

        def no_thread(thread):
            raise RuntimeError("can't start new thread")

        def no_database_in_the_worker(st):
            if threading.current_thread() is not threading.main_thread() and not failed:
                failed.append(True)
                raise sqlite3.OperationalError("disk I/O error")
            return real_connect(st)

        for op, args in self.requests():
            for broken in ("thread", "database"):
                with self.subTest(op=op, broken=broken):
                    failed = []
                    try:
                        if broken == "thread":
                            threading.Thread.start = no_thread
                        else:
                            self.runner.updater_connect = no_database_in_the_worker
                        self.dispatch(op, args, dead_after=9)
                        self.free()
                    finally:
                        threading.Thread.start = real_start
                        self.runner.updater_connect = real_connect
                    self.assertEqual((self.job()["state"], self.job()["error"]), ("failed", "storage"))
                    self.assertEqual(self.audit()[-1]["phase"], "done")

    def test_a_failure_before_the_job_exists_releases_the_slot(self):
        self.dispatch("upload", {"size": 3}, upload=b"abc", dead_after=0)
        self.free()

        def broken(*args):
            raise OSError("broken")

        self.runner.admit_job = broken
        self.dispatch("check", {}, dead_after=9)
        self.free()


# The tests of the harness class run once, not again for every subclass.
for name in [n for n in vars(Restore) if n.startswith("test_")]:
    setattr(Admission, name, None)


if __name__ == "__main__":
    sys.dont_write_bytecode = True
    unittest.main()
