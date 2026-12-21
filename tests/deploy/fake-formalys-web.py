#!/usr/bin/env python3
"""Test double for `formalys-web instance ...` until P1 lands.

This is not the production identity implementation. It stores a synthetic
schema-11 database, one owner or a pending claim, and a small HTTPS/HTTP
surface so installer, backup, recovery and update scripts can run.
"""
from __future__ import print_function

import argparse
import hashlib
import json
import os
import sqlite3
import ssl
import sys
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import urlparse

def detect_version():
    here = os.path.realpath(os.environ.get("FORMALYS_FAKE_EXE") or sys.argv[0])
    parent = os.path.basename(os.path.dirname(here))
    if parent.count(".") == 2 and all(part.isdigit() for part in parent.split(".")):
        return parent
    info = os.path.join(os.path.dirname(here), "build-info.json")
    if os.path.isfile(info):
        try:
            version = json.load(open(info, encoding="utf-8")).get("version")
            if isinstance(version, str) and version:
                return version
        except (OSError, ValueError):
            pass
    env = os.environ.get("FORMALYS_FAKE_VERSION")
    if env:
        return env
    return "1.0.0"


VERSION = detect_version()
SCHEMA = 11
LOCK_NAME = "instance.lock"
READY_NAME = "instance.json"
DB_NAME = "web.db"
KEY_NAME = "encryption.key"
KEY_ID_NAME = "encryption.key-id"
LEGACY_MARKERS = ("formalys.db", "alice-designer.key", "current.json")


def die(message, code=1):
    sys.stderr.write("%s\n" % message)
    sys.exit(code)


def about():
    print(json.dumps({"version": VERSION, "schema": SCHEMA, "gate": 1}, separators=(",", ":")))


def key_id_for(raw):
    return hashlib.sha256(raw).hexdigest()[:16]


def ensure_key(state):
    path = os.path.join(state, KEY_NAME)
    ident = os.path.join(state, KEY_ID_NAME)
    if os.path.isfile(path) and os.path.isfile(ident):
        return
    raw = os.urandom(32)
    fd = os.open(path, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
    try:
        os.write(fd, raw)
        os.fsync(fd)
    finally:
        os.close(fd)
    kid = key_id_for(raw)
    fd = os.open(ident, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
    try:
        os.write(fd, (kid + "\n").encode("ascii"))
        os.fsync(fd)
    finally:
        os.close(fd)


def refuse_legacy(state):
    if not os.path.isdir(state):
        return
    ready = os.path.join(state, READY_NAME)
    for name in LEGACY_MARKERS:
        path = os.path.join(state, name)
        if name == "current.json" and os.path.lexists(ready):
            continue
        if os.path.lexists(path):
            die("refusing 0.32 state in %s; choose a new folder" % state)
    db = os.path.join(state, DB_NAME)
    if os.path.isfile(db):
        try:
            conn = sqlite3.connect("file:%s?mode=ro" % db, uri=True)
            version = conn.execute("PRAGMA user_version").fetchone()[0]
            conn.close()
        except sqlite3.Error:
            version = None
        if version is not None and version < SCHEMA:
            die("refusing 0.32 state in %s; choose a new folder" % state)


def connect(path, write=False):
    mode = "rw" if write else "ro"
    conn = sqlite3.connect("file:%s?mode=%s" % (path, mode), uri=True, isolation_level=None)
    conn.execute("PRAGMA foreign_keys=ON")
    conn.execute("PRAGMA trusted_schema=OFF")
    return conn


def password_digest(password, salt):
    return hashlib.sha256(salt + password.encode("utf-8")).hexdigest()


def init_schema(conn):
    conn.executescript(
        """
        CREATE TABLE web_identity (
            id INTEGER PRIMARY KEY CHECK(id = 1),
            instance TEXT NOT NULL,
            env TEXT NOT NULL CHECK(env IN ('DEV', 'UAT', 'PROD')),
            origin TEXT NOT NULL
        );
        CREATE TABLE accounts (
            id INTEGER PRIMARY KEY,
            email TEXT NOT NULL UNIQUE,
            display_name TEXT NOT NULL,
            locale TEXT NOT NULL DEFAULT 'en',
            disabled INTEGER NOT NULL DEFAULT 0
        );
        CREATE TABLE instance_owner (
            id INTEGER PRIMARY KEY CHECK(id = 1),
            account_id INTEGER,
            pending_email TEXT,
            mode TEXT NOT NULL CHECK(mode IN ('local', 'access', 'oidc'))
        );
        CREATE TABLE credentials (
            account_id INTEGER PRIMARY KEY,
            salt BLOB NOT NULL,
            digest TEXT NOT NULL
        );
        CREATE TABLE setup_codes (
            id INTEGER PRIMARY KEY CHECK(id = 1),
            digest TEXT NOT NULL,
            expires INTEGER NOT NULL,
            failures INTEGER NOT NULL DEFAULT 0
        );
        CREATE TABLE auth_config (
            id INTEGER PRIMARY KEY CHECK(id = 1),
            mode TEXT NOT NULL,
            owner_email TEXT NOT NULL,
            issuer TEXT,
            audience TEXT,
            client_id TEXT
        );
        CREATE TABLE sessions (
            token TEXT PRIMARY KEY,
            account_id INTEGER NOT NULL,
            created INTEGER NOT NULL
        );
        CREATE TABLE records (
            id INTEGER PRIMARY KEY,
            owner_id INTEGER NOT NULL,
            body TEXT NOT NULL
        );
        CREATE TABLE apps (
            name TEXT PRIMARY KEY
        );
        CREATE TABLE FW_Audit (
            id INTEGER PRIMARY KEY,
            recorded_at INTEGER NOT NULL DEFAULT(unixepoch()),
            account_id INTEGER,
            operation TEXT NOT NULL,
            outcome TEXT NOT NULL
        );
        """
    )
    conn.execute("PRAGMA user_version=%d" % SCHEMA)


def owner_state(conn):
    row = conn.execute(
        "SELECT account_id, pending_email, mode FROM instance_owner WHERE id=1"
    ).fetchone()
    if row is None:
        return None
    account_id, pending, mode = row
    if account_id is not None:
        email = conn.execute("SELECT email FROM accounts WHERE id=?", (account_id,)).fetchone()
        return {"kind": "owner", "account_id": account_id, "email": email[0] if email else None, "mode": mode}
    if pending:
        return {"kind": "pending", "email": pending, "mode": mode}
    return None


def cmd_init(args):
    state = os.path.abspath(args.state_dir)
    refuse_legacy(state)
    os.makedirs(state, mode=0o700, exist_ok=True)
    os.chmod(state, 0o700)
    db_path = os.path.join(state, DB_NAME)
    ready = os.path.join(state, READY_NAME)
    if os.path.lexists(ready) or os.path.lexists(db_path):
        die("state already initialized: %s" % state)
    if args.mode == "local":
        if bool(args.password_file) == bool(args.setup_code):
            die("local mode requires --password-file or --setup-code")
    elif args.mode == "access":
        if not args.access_issuer or not args.access_aud:
            die("missing setting: --access-issuer and --access-aud")
    elif args.mode == "oidc":
        if not args.oidc_issuer or not args.oidc_client_id or not args.oidc_secret_file:
            die("missing setting: --oidc-issuer, --oidc-client-id and --oidc-secret-file")
    else:
        die("missing setting: --mode")
    if not args.owner_email or "@" not in args.owner_email:
        die("missing setting: --owner-email")
    ensure_key(state)
    files_dir = os.path.join(state, "files")
    os.makedirs(files_dir, mode=0o700, exist_ok=True)
    conn = sqlite3.connect(db_path)
    try:
        conn.execute("PRAGMA foreign_keys=ON")
        init_schema(conn)
        conn.execute(
            "INSERT INTO web_identity VALUES(1,?,?,?)",
            (args.instance, args.env, args.origin),
        )
        issuer = args.access_issuer or args.oidc_issuer
        audience = args.access_aud
        conn.execute(
            "INSERT INTO auth_config VALUES(1,?,?,?,?,?)",
            (args.mode, args.owner_email, issuer, audience, args.oidc_client_id),
        )
        printed = None
        if args.mode == "local" and args.password_file:
            password = open(args.password_file, encoding="utf-8").read().strip()
            if len(password) < 12:
                die("password must be at least 12 characters")
            conn.execute(
                "INSERT INTO accounts(email, display_name) VALUES(?,?)",
                (args.owner_email, args.owner_email.split("@")[0]),
            )
            account_id = conn.execute("SELECT id FROM accounts WHERE email=?", (args.owner_email,)).fetchone()[0]
            salt = os.urandom(16)
            conn.execute(
                "INSERT INTO credentials VALUES(?,?,?)",
                (account_id, salt, password_digest(password, salt)),
            )
            conn.execute(
                "INSERT INTO instance_owner VALUES(1,?,?,?)",
                (account_id, None, "local"),
            )
        else:
            conn.execute(
                "INSERT INTO instance_owner VALUES(1,NULL,?,?)",
                (args.owner_email, args.mode),
            )
            if args.mode == "local" and args.setup_code:
                code = hashlib.sha256(os.urandom(16)).hexdigest()[:12]
                conn.execute(
                    "INSERT INTO setup_codes VALUES(1,?,?,0)",
                    (hashlib.sha256(code.encode("ascii")).hexdigest(), int(time.time()) + 900),
                )
                printed = code
        conn.execute(
            "INSERT INTO FW_Audit(account_id, operation, outcome) VALUES(NULL,'install','success')"
        )
        conn.commit()
    finally:
        conn.close()
    os.chmod(db_path, 0o600)
    marker = {
        "format": 1,
        "instance": args.instance,
        "env": args.env,
        "origin": args.origin,
        "mode": args.mode,
        "schema": SCHEMA,
    }
    tmp = ready + ".tmp"
    with open(tmp, "w", encoding="utf-8") as fh:
        json.dump(marker, fh, separators=(",", ":"), sort_keys=True)
        fh.write("\n")
        fh.flush()
        os.fsync(fh.fileno())
    os.chmod(tmp, 0o600)
    os.rename(tmp, ready)
    if printed:
        print(printed)


def load_ready(state):
    path = os.path.join(state, READY_NAME)
    if not os.path.isfile(path):
        die("instance is not ready: %s" % state)
    with open(path, encoding="utf-8") as fh:
        return json.load(fh)


def cmd_check(args):
    state = os.path.abspath(args.state_dir)
    refuse_legacy(state)
    marker = load_ready(state)
    db_path = os.path.join(state, DB_NAME)
    conn = connect(db_path)
    try:
        if conn.execute("PRAGMA user_version").fetchone()[0] != SCHEMA:
            die("database is not schema 11")
        if conn.execute("PRAGMA integrity_check").fetchone()[0] != "ok":
            die("database failed the integrity check")
        ident = conn.execute("SELECT instance, env, origin FROM web_identity").fetchone()
        if ident != (marker["instance"], marker["env"], marker["origin"]):
            die("database identity does not match the ready marker")
        owner = owner_state(conn)
        if owner is None:
            die("instance has neither an owner nor a pending claim")
        owners = conn.execute("SELECT count(*) FROM instance_owner WHERE account_id IS NOT NULL").fetchone()[0]
        if owners > 1:
            die("instance has more than one owner")
    finally:
        conn.close()
    kid_path = os.path.join(state, KEY_ID_NAME)
    key_path = os.path.join(state, KEY_NAME)
    if not os.path.isfile(kid_path) or not os.path.isfile(key_path):
        die("encryption key or key ID is missing")
    raw = open(key_path, "rb").read()
    stored = open(kid_path, encoding="utf-8").read().strip()
    if key_id_for(raw) != stored:
        die("encryption key ID does not match the key")


def cmd_setup_code(args):
    state = os.path.abspath(args.state_dir)
    conn = connect(os.path.join(state, DB_NAME), write=True)
    try:
        owner = owner_state(conn)
        if owner is None or owner["kind"] != "pending" or owner["mode"] != "local":
            die("setup code is available only while a local claim is pending")
        code = hashlib.sha256(os.urandom(16)).hexdigest()[:12]
        conn.execute("DELETE FROM setup_codes")
        conn.execute(
            "INSERT INTO setup_codes VALUES(1,?,?,0)",
            (hashlib.sha256(code.encode("ascii")).hexdigest(), int(time.time()) + 900),
        )
        conn.commit()
    finally:
        conn.close()
    print(code)


def cmd_recover_owner(args):
    state = os.path.abspath(args.state_dir)
    conn = connect(os.path.join(state, DB_NAME), write=True)
    try:
        conn.execute("DELETE FROM sessions")
        conn.execute("UPDATE instance_owner SET account_id=NULL, pending_email=?", (args.owner_email,))
        conn.execute("UPDATE auth_config SET owner_email=?", (args.owner_email,))
        conn.commit()
    finally:
        conn.close()


class Handler(BaseHTTPRequestHandler):
    server_version = "formalys-fake"
    state = None
    origin = None
    instance = None
    env = None

    def log_message(self, fmt, *args):
        return

    def _json(self, code, payload, cookie=None):
        body = json.dumps(payload, separators=(",", ":")).encode("utf-8")
        self.send_response(code)
        self.send_header("Content-Type", "application/json")
        self.send_header("Cache-Control", "no-store")
        self.send_header("Content-Length", str(len(body)))
        if cookie:
            self.send_header("Set-Cookie", cookie)
        self.end_headers()
        self.wfile.write(body)

    def _read_json(self):
        length = int(self.headers.get("Content-Length") or "0")
        raw = self.rfile.read(length) if length else b"{}"
        if not raw:
            return {}
        return json.loads(raw.decode("utf-8"))

    def _session_account(self, conn):
        cookie = self.headers.get("Cookie") or ""
        token = None
        for part in cookie.split(";"):
            part = part.strip()
            if part.startswith("formalys="):
                token = part.split("=", 1)[1]
        if not token:
            return None
        row = conn.execute("SELECT account_id FROM sessions WHERE token=?", (token,)).fetchone()
        return row[0] if row else None

    def do_GET(self):
        path = urlparse(self.path).path
        if path == "/":
            body = b"Formalys"
            self.send_response(200)
            self.send_header("Content-Type", "text/plain")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)
            return
        if path == "/api/context":
            self._json(200, {"instance": self.instance, "env": self.env, "origin": self.origin})
            return
        if path == "/api/health":
            self._json(200, {"ok": True})
            return
        conn = connect(os.path.join(self.state, DB_NAME), write=True)
        try:
            if path == "/api/setup/status":
                owner = owner_state(conn)
                pending = owner is not None and owner["kind"] == "pending"
                self._json(200, {"mode": owner["mode"] if owner else None, "required": pending, "branding": {"title": "Formalys"}})
                return
            if path == "/api/me":
                account_id = self._session_account(conn)
                if account_id is None:
                    self._json(401, {"code": "unauthenticated", "error": "sign in required"})
                    return
                row = conn.execute("SELECT id, email, display_name, locale FROM accounts WHERE id=?", (account_id,)).fetchone()
                owner = owner_state(conn)
                self._json(
                    200,
                    {
                        "id": row[0],
                        "email": row[1],
                        "displayName": row[2],
                        "locale": row[3],
                        "roles": [],
                        "isMasterAdmin": owner and owner.get("account_id") == row[0],
                        "capabilities": [],
                    },
                )
                return
            if path == "/api/metadata":
                self._json(200, {"apps": []})
                return
            if path == "/api/records":
                account_id = self._session_account(conn)
                if account_id is None:
                    self._json(401, {"code": "unauthenticated", "error": "sign in required"})
                    return
                rows = conn.execute("SELECT id, body FROM records WHERE owner_id=?", (account_id,)).fetchall()
                self._json(200, {"records": [{"id": r[0], "body": r[1]} for r in rows]})
                return
        finally:
            conn.close()
        self._json(404, {"code": "not_found", "error": "not found"})

    def do_POST(self):
        path = urlparse(self.path).path
        body = self._read_json()
        conn = connect(os.path.join(self.state, DB_NAME), write=True)
        try:
            conn.execute("BEGIN IMMEDIATE")
            if path == "/api/login":
                email = body.get("email")
                password = body.get("password")
                row = conn.execute(
                    "SELECT a.id, c.salt, c.digest FROM accounts a JOIN credentials c ON c.account_id=a.id WHERE a.email=?",
                    (email,),
                ).fetchone()
                if row is None or password_digest(password or "", row[1]) != row[2]:
                    conn.execute("ROLLBACK")
                    self._json(401, {"code": "unauthenticated", "error": "sign in failed"})
                    return
                token = hashlib.sha256(os.urandom(16)).hexdigest()
                conn.execute("INSERT INTO sessions VALUES(?,?,?)", (token, row[0], int(time.time())))
                conn.execute("COMMIT")
                self._json(200, {"ok": True}, cookie="formalys=%s; Path=/; Secure; HttpOnly" % token)
                return
            if path == "/api/setup/complete":
                owner = owner_state(conn)
                if owner is None or owner["kind"] != "pending" or owner["mode"] != "local":
                    conn.execute("ROLLBACK")
                    self._json(409, {"code": "conflict", "error": "setup is closed"})
                    return
                code = body.get("code") or ""
                email = body.get("email")
                password = body.get("password") or ""
                stored = conn.execute("SELECT digest, expires, failures FROM setup_codes WHERE id=1").fetchone()
                if stored is None or stored[1] < int(time.time()) or stored[2] >= 10:
                    conn.execute("ROLLBACK")
                    self._json(401, {"code": "unauthenticated", "error": "setup code is not valid"})
                    return
                if hashlib.sha256(code.encode("utf-8")).hexdigest() != stored[0] or email != owner["email"]:
                    conn.execute("UPDATE setup_codes SET failures=failures+1 WHERE id=1")
                    conn.execute("COMMIT")
                    self._json(401, {"code": "unauthenticated", "error": "setup code is not valid"})
                    return
                if len(password) < 12:
                    conn.execute("ROLLBACK")
                    self._json(422, {"code": "invalid", "error": "password is too short"})
                    return
                conn.execute("INSERT INTO accounts(email, display_name) VALUES(?,?)", (email, email.split("@")[0]))
                account_id = conn.execute("SELECT id FROM accounts WHERE email=?", (email,)).fetchone()[0]
                salt = os.urandom(16)
                conn.execute("INSERT INTO credentials VALUES(?,?,?)", (account_id, salt, password_digest(password, salt)))
                conn.execute("UPDATE instance_owner SET account_id=?, pending_email=NULL WHERE id=1", (account_id,))
                conn.execute("DELETE FROM setup_codes")
                conn.execute("COMMIT")
                self._json(200, {"ok": True})
                return
            if path in ("/api/auth/access/session", "/api/auth/oidc/claim"):
                owner = owner_state(conn)
                email = body.get("email") or self.headers.get("X-Test-Email")
                if owner and owner["kind"] == "owner":
                    if email != owner["email"]:
                        conn.execute("ROLLBACK")
                        self._json(403, {"code": "forbidden", "error": "email does not match the owner"})
                        return
                    account_id = owner["account_id"]
                elif owner and owner["kind"] == "pending":
                    if email != owner["email"]:
                        conn.execute("ROLLBACK")
                        self._json(403, {"code": "forbidden", "error": "email does not match the pending owner"})
                        return
                    existing = conn.execute("SELECT account_id FROM instance_owner WHERE id=1").fetchone()[0]
                    if existing is not None:
                        account_id = existing
                    else:
                        conn.execute("INSERT INTO accounts(email, display_name) VALUES(?,?)", (email, email.split("@")[0]))
                        account_id = conn.execute("SELECT id FROM accounts WHERE email=?", (email,)).fetchone()[0]
                        changed = conn.execute(
                            "UPDATE instance_owner SET account_id=?, pending_email=NULL WHERE id=1 AND account_id IS NULL",
                            (account_id,),
                        ).rowcount
                        if changed != 1:
                            conn.execute("DELETE FROM accounts WHERE id=?", (account_id,))
                            account_id = conn.execute("SELECT account_id FROM instance_owner WHERE id=1").fetchone()[0]
                else:
                    conn.execute("ROLLBACK")
                    self._json(409, {"code": "conflict", "error": "owner is not configured"})
                    return
                token = hashlib.sha256(os.urandom(16)).hexdigest()
                conn.execute("INSERT INTO sessions VALUES(?,?,?)", (token, account_id, int(time.time())))
                conn.execute("COMMIT")
                self._json(200, {"ok": True, "accountId": account_id}, cookie="formalys=%s; Path=/; Secure; HttpOnly" % token)
                return
            if path == "/api/records":
                account_id = self._session_account(conn)
                if account_id is None:
                    conn.execute("ROLLBACK")
                    self._json(401, {"code": "unauthenticated", "error": "sign in required"})
                    return
                owner = owner_state(conn)
                if not owner or owner.get("account_id") != account_id:
                    conn.execute("ROLLBACK")
                    self._json(403, {"code": "forbidden", "error": "write denied"})
                    return
                conn.execute("INSERT INTO records(owner_id, body) VALUES(?,?)", (account_id, body.get("body") or "row"))
                conn.execute("COMMIT")
                self._json(200, {"ok": True})
                return
            if path == "/api/logout":
                conn.execute("DELETE FROM sessions")
                conn.execute("COMMIT")
                self._json(200, {"ok": True})
                return
            conn.execute("ROLLBACK")
        except Exception:
            try:
                conn.execute("ROLLBACK")
            except sqlite3.Error:
                pass
            conn.close()
            self._json(500, {"code": "internal", "error": "request failed"})
            return
        conn.close()
        self._json(404, {"code": "not_found", "error": "not found"})


def wait_activation():
    value = os.environ.get("FORMALYS_ACTIVATION_FD")
    if not value:
        return
    fd = int(value)
    data = os.read(fd, 1)
    os.close(fd)
    if data != b"A":
        sys.exit(3)


def cmd_serve(args):
    state = os.path.abspath(args.state_dir)
    cmd_check(argparse.Namespace(state_dir=state))
    marker = load_ready(state)
    host, port = args.listen.rsplit(":", 1)
    Handler.state = state
    Handler.origin = marker["origin"]
    Handler.instance = marker["instance"]
    Handler.env = marker["env"]
    httpd = ThreadingHTTPServer((host, int(port)), Handler)
    if args.tls_cert and args.tls_key:
        ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        ctx.load_cert_chain(args.tls_cert, args.tls_key)
        httpd.socket = ctx.wrap_socket(httpd.socket, server_side=True)
    thread = threading.Thread(target=httpd.serve_forever)
    thread.daemon = True
    thread.start()
    # The runner probes /api/context before it writes the activation byte.
    wait_activation()
    try:
        while True:
            time.sleep(0.5)
    except KeyboardInterrupt:
        httpd.shutdown()


def build_parser():
    parser = argparse.ArgumentParser(prog="formalys-web")
    sub = parser.add_subparsers(dest="cmd")
    inst = sub.add_parser("instance")
    inst_sub = inst.add_subparsers(dest="instance_cmd")
    init = inst_sub.add_parser("init")
    init.add_argument("--state-dir", required=True)
    init.add_argument("--instance", required=True)
    init.add_argument("--env", required=True)
    init.add_argument("--origin", required=True)
    init.add_argument("--owner-email", required=True)
    init.add_argument("--mode", required=True)
    init.add_argument("--password-file")
    init.add_argument("--setup-code", action="store_true")
    init.add_argument("--access-issuer")
    init.add_argument("--access-aud")
    init.add_argument("--oidc-issuer")
    init.add_argument("--oidc-client-id")
    init.add_argument("--oidc-secret-file")
    check = inst_sub.add_parser("check")
    check.add_argument("--state-dir", required=True)
    serve = inst_sub.add_parser("serve")
    serve.add_argument("--state-dir", required=True)
    serve.add_argument("--listen", required=True)
    serve.add_argument("--tls-cert")
    serve.add_argument("--tls-key")
    setup = inst_sub.add_parser("setup-code")
    setup.add_argument("--state-dir", required=True)
    recover = inst_sub.add_parser("recover-owner")
    recover.add_argument("--state-dir", required=True)
    recover.add_argument("--owner-email", required=True)
    return parser


def main(argv):
    if argv == ["--about"]:
        about()
        return 0
    if argv == ["--update-protocol"]:
        print('{"v":1}')
        return 0
    if argv == ["--fail-serve"]:
        return 1
    parser = build_parser()
    args = parser.parse_args(argv)
    if args.cmd != "instance" or not args.instance_cmd:
        die("usage: formalys-web instance init|check|serve|setup-code|recover-owner")
    if args.instance_cmd == "init":
        cmd_init(args)
        return 0
    if args.instance_cmd == "check":
        cmd_check(args)
        return 0
    if args.instance_cmd == "serve":
        cmd_serve(args)
        return 0
    if args.instance_cmd == "setup-code":
        cmd_setup_code(args)
        return 0
    if args.instance_cmd == "recover-owner":
        cmd_recover_owner(args)
        return 0
    die("unknown instance command")
    return 2


if __name__ == "__main__":
    try:
        sys.exit(main(sys.argv[1:]))
    except BrokenPipeError:
        sys.exit(1)
