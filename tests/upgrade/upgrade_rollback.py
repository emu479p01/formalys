#!/usr/bin/env python3
"""
Upgrade and rollback between 1.1.1 and 1.2.0 on one state directory.

  1. 1.1.1 server: create the instance, a sales app, an AI token and a token proposal.
  2. 1.2.0 server on the same state: data is kept, the chat tables exist, a chat proposal is made.
  3. 1.1.1 server again on the same state: it starts, lists its data, and token proposals still work.

Environment:
  FORMALYS_BIN_OLD  the 1.1.1 formalys-web binary
  FORMALYS_BIN_NEW  the 1.2.0 formalys-web binary (built with js-test-seam for the chat step)
Exit code 0 only when every check passes.
"""

import json
import os
import shutil
import sqlite3
import ssl
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.request
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "ui"))
from real_server import OWNER_EMAIL, OWNER_PASSWORD, free_port, generate_self_signed, wait_health  # noqa: E402

CTX = ssl._create_unverified_context()
checks = []


def check(ok, message):
    checks.append((bool(ok), message))
    print(("PASS " if ok else "FAIL ") + message, flush=True)


class Server:
    def __init__(self, binary, state, origin, port, env=None):
        self.binary, self.state, self.origin, self.port, self.env = binary, state, origin, port, env or {}
        self.proc = None
        self.cookie = ""

    def start(self):
        cert, key = self.state.parent / "cert.pem", self.state.parent / "key.pem"
        if not cert.exists():
            generate_self_signed(cert, key, "formalys.localhost")
        env = dict(os.environ, **self.env)
        self.proc = subprocess.Popen(
            [self.binary, "instance", "serve", "--state-dir", str(self.state),
             "--listen", f"127.0.0.1:{self.port}", "--tls-cert", str(cert), "--tls-key", str(key)],
            stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, env=env)
        wait_health(self.origin)

    def stop(self):
        if self.proc:
            self.proc.terminate()
            try:
                self.proc.wait(timeout=10)
            except subprocess.TimeoutExpired:
                self.proc.kill()
            self.proc = None

    def call(self, method, path, body=None, bearer=None):
        data = None if body is None else json.dumps(body).encode()
        req = urllib.request.Request(self.origin + path, data=data, method=method)
        req.add_header("Origin", self.origin)
        req.add_header("Content-Type", "application/json")
        if bearer:
            req.add_header("Authorization", f"Bearer {bearer}")
        if self.cookie:
            req.add_header("Cookie", self.cookie)
        try:
            with urllib.request.urlopen(req, context=CTX, timeout=30) as resp:
                return resp.status, parse(resp.read())
        except urllib.error.HTTPError as err:
            return err.code, parse(err.read())

    def login(self):
        req = urllib.request.Request(self.origin + "/api/login", method="POST",
                                     data=json.dumps({"email": OWNER_EMAIL, "password": OWNER_PASSWORD}).encode())
        req.add_header("Origin", self.origin)
        req.add_header("Content-Type", "application/json")
        with urllib.request.urlopen(req, context=CTX, timeout=30) as resp:
            pairs = [c.split(";", 1)[0] for c in resp.headers.get_all("Set-Cookie") or []]
            self.cookie = "; ".join(pairs)
        return bool(self.cookie)


def parse(raw):
    try:
        return json.loads(raw or b"null")
    except ValueError:
        return {"raw": raw.decode(errors="replace")[:200]}


def run_cli(binary, *args):
    return subprocess.run([binary, *args], capture_output=True, text=True)


def sales_app_ops():
    artifact = {"kind": "app", "name": "sales", "label": "Sales",
                "models": [{"name": "Base", "label": "Base", "layer": "DEV"}]}
    return [{"op": "upsert", "kind": "app", "name": "sales", "artifact": artifact}]


def seed_app(srv):
    snap = srv.call("GET", "/api/designer/snapshot")[1]
    body = {"version": 1, "baseRevision": snap["revision"], "source": "designer",
            "description": "seed", "operations": sales_app_ops()}
    status, val = srv.call("POST", "/api/designer/change-sets/validate", body)
    if status != 200:
        return status
    status, _ = srv.call("POST", "/api/designer/change-sets/apply",
                         {"previewId": val["previewId"], "confirmation": True, "confirmHighRisk": True})
    return status


def enum_op(name):
    artifact = {"kind": "enum", "name": name, "app": "sales", "model": "Base", "layer": "DEV",
                "label": name, "values": [{"name": "First", "value": 1}]}
    return {"op": "upsert", "kind": "enum", "name": name, "artifact": artifact}


def token_proposal(srv, token, name):
    ws = srv.call("GET", "/api/v1/ai/workspace", bearer=token)[1]
    body = {"version": 1, "baseRevision": ws["revision"], "operations": [enum_op(name)]}
    return srv.call("POST", "/api/v1/ai/proposals", body, bearer=token)


def pending_ids(srv):
    status, body = srv.call("GET", "/api/designer/ai-proposals")
    if status != 200:
        return status, []
    return status, [p["id"] for p in body["data"] if p.get("status") == "pending"]


def main():
    old_bin = os.environ["FORMALYS_BIN_OLD"]
    new_bin = os.environ["FORMALYS_BIN_NEW"]
    work = Path(tempfile.mkdtemp(prefix="formalys-upgrade-"))
    state = work / "state"
    port = free_port()
    origin = f"https://formalys.localhost:{port}"
    pw = work / "owner.pw"
    pw.write_text(OWNER_PASSWORD)
    os.chmod(pw, 0o600)
    init = run_cli(old_bin, "instance", "init", "--state-dir", str(state), "--instance", "upgrade",
                   "--env", "DEV", "--origin", origin, "--owner-email", OWNER_EMAIL,
                   "--password-file", str(pw))
    check(init.returncode == 0, f"1.1.1 instance init exit {init.returncode}")

    # 1. 1.1.1 with data and a token proposal
    old = Server(old_bin, state, origin, port)
    old.start()
    check(old.login(), "1.1.1: owner signs in")
    check(seed_app(old) == 200, "1.1.1: sales app seeded")
    status, token_body = old.call("POST", "/api/system/ai-tokens",
                                  {"name": "upgrade token", "apps": ["sales"], "scopes": ["inspect", "validate", "propose"]})
    token = token_body.get("token") if status == 201 else None
    check(token is not None, f"1.1.1: AI token created ({status})")
    status, prop = token_proposal(old, token, "SALES_Before") if token else (0, {})
    check(status == 201, f"1.1.1: token proposal created ({status} {prop})")
    old.stop()

    # 2. 1.2.0 on the same state
    env = {"FORMALYS_TEST_AI": "1"}
    new = Server(new_bin, state, origin, port, env)
    new.start()
    check(new.login(), "1.2.0: owner signs in on the 1.1.1 state")
    status, ids = pending_ids(new)
    check(status == 200 and len(ids) >= 1, f"1.2.0: earlier token proposal still listed ({status}, {ids})")
    db = sqlite3.connect(state / "web.db")
    tables = {r[0] for r in db.execute("SELECT name FROM sqlite_schema WHERE type='table'")}
    db.close()
    check({"FW_AiConnection", "FW_AiConversation", "FW_AiRun", "FW_AiProposalChat"} <= tables,
          "1.2.0: chat tables created on the old state")
    snapshot = new.call("GET", "/api/designer/snapshot")
    check(snapshot[0] == 200 and any(a.get("name") == "sales" for a in snapshot[1].get("artifacts", [])),
          "1.2.0: the 1.1.1 sales app is still there")
    status, conn = new.call("POST", "/api/ai/connections", {
        "scope": "organization", "provider": "openai_compatible", "name": "Fake", "model": "fake-1",
        "baseUrl": "http://127.0.0.1/fake", "secret": "sk-test-synthetic-0000", "enabled": True})
    check(status == 201, f"1.2.0: fake connection created ({status})")
    cid = conn.get("id")
    check(new.call("POST", f"/api/ai/connections/{cid}/consent", {"accept": True})[0] == 200, "1.2.0: consent")
    status, conv = new.call("POST", "/api/ai/conversations", {"app": "sales", "connectionId": cid})
    check(status == 201, f"1.2.0: conversation created ({status})")
    status, run = new.call("POST", f"/api/ai/conversations/{conv.get('id')}/messages",
                           {"text": "Propose a change [propose]"})
    check(status == 202, f"1.2.0: message accepted ({status})")
    for _ in range(60):
        rs, body = new.call("GET", f"/api/ai/runs/{run.get('runId')}?after=0&wait=1")
        if body.get("status") != "running":
            break
    check(body.get("reason") == "completed", f"1.2.0: chat run ended {body.get('status')} / {body.get('reason')}")
    status, ids_after = pending_ids(new)
    check(len(ids_after) >= 2, f"1.2.0: chat proposal pending next to the token one ({ids_after})")
    new.stop()

    # 3. back to 1.1.1 on the same state
    old = Server(old_bin, state, origin, port)
    old.start()
    check(old.login(), "1.1.1 again: owner signs in on the 1.2.0 state")
    status, ids_back = pending_ids(old)
    check(status == 200, f"1.1.1 again: proposal list answers {status} with chat proposals pending")
    status, prop2 = token_proposal(old, token, "SALES_After")
    check(status == 201, f"1.1.1 again: token proposal still works ({status} {prop2})")
    first = ids_back[0] if ids_back else None
    old.call("GET", f"/api/designer/ai-proposals/{first}")
    old.stop()
    shutil.rmtree(work, ignore_errors=True)

    failed = [m for ok, m in checks if not ok]
    print(f"{len(checks) - len(failed)}/{len(checks)} checks passed", flush=True)
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
