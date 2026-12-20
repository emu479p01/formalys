#!/usr/bin/env python3
"""Synthetic checks for 0.29 public origin, serve-proxy and origin-move.

usage: public-origin-smoke.py EXECUTABLE   (the built formalys-web binary)

Python stdlib only. Temporary directory, loopback plain HTTP, synthetic data.
A real-looking domain is used only in Host/Origin headers; nothing leaves the
machine. Keys and cookies are never printed.
"""

from __future__ import annotations

import http.client
import json
import os
import shutil
import socket
import sqlite3
import subprocess
import sys
import tempfile
import time

INSTANCE = "pubdemo"
OLD = "https://forms.example.com"
NEW = "https://forms2.example.org:9443"


def free_port() -> int:
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def request(port, method, path, host, origin=None, body=None, headers=None):
    conn = http.client.HTTPConnection("127.0.0.1", port, timeout=10)
    conn.putrequest(method, path, skip_host=True, skip_accept_encoding=True)
    conn.putheader("Host", host)
    if origin is not None:
        conn.putheader("Origin", origin)
    for k, v in (headers or {}).items():
        conn.putheader(k, v)
    data = None
    if body is not None:
        data = json.dumps(body).encode()
        conn.putheader("Content-Type", "application/json")
        conn.putheader("Content-Length", str(len(data)))
    conn.endheaders(data)
    res = conn.getresponse()
    payload = res.read().decode(errors="replace")
    result = (res.status, res.getheaders(), payload)
    conn.close()
    return result


class Smoke:
    def __init__(self, exe: str, tmp: str):
        self.exe, self.tmp = exe, tmp
        self.db = os.path.join(tmp, "web.db")
        self.failures: list[str] = []
        self.server = None

    def check(self, ok: bool, what: str) -> None:
        print(("ok   " if ok else "FAIL ") + what)
        if not ok:
            self.failures.append(what)

    def web(self, cmd, origin, *extra):
        return subprocess.run(
            [self.exe, cmd, self.db, INSTANCE, "DEV", origin, *extra],
            capture_output=True,
            text=True,
        )

    def start(self, origin, port):
        self.server = subprocess.Popen(
            [self.exe, "serve-proxy", self.db, INSTANCE, "DEV", origin,
             "--listen", f"127.0.0.1:{port}"],
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
        )
        for _ in range(100):
            try:
                socket.create_connection(("127.0.0.1", port), timeout=0.2).close()
                return
            except OSError:
                time.sleep(0.05)
        raise RuntimeError("serve-proxy did not start")

    def stop(self):
        if self.server:
            self.server.terminate()
            self.server.wait(timeout=10)
            self.server = None

    def sessions(self) -> int:
        with sqlite3.connect(self.db) as c:
            return c.execute("SELECT count(*) FROM sessions").fetchone()[0]

    def run(self) -> None:
        r = self.web("init", OLD)
        self.check(r.returncode == 0, "init with a portless real-domain origin")
        r = self.web("issue", OLD, "alice", "designer", "inventory")
        key = r.stdout.strip()
        self.check(r.returncode == 0 and len(key) == 64, "issue a key")

        # Refusals that need no running server.
        r = self.web("serve-proxy", OLD)
        self.check(r.returncode != 0 and "--listen" in r.stderr, "portless origin without --listen refused")
        for listen in ("0.0.0.0:18555", "192.168.1.5:18555", "[::]:18555"):
            r = self.web("serve-proxy", OLD, "--listen", listen)
            self.check(r.returncode != 0 and "loopback only" in r.stderr, f"proxy on {listen} refused")
        r = self.web("serve-proxy", OLD, "--listen", "127.0.0.1:80")
        self.check(r.returncode != 0, "listen port below 1024 refused")

        # Proxy mode: real-domain Host/Origin over plain HTTP.
        port = free_port()
        self.start(OLD, port)
        host = "forms.example.com"
        try:
            st, _, body = request(port, "GET", "/api/context", host)
            self.check(st == 200 and OLD in body, "GET /api/context with the real Host")
            st, hdrs, _ = request(port, "POST", "/api/login", host, OLD, {"key": key})
            cookie = next((v for k, v in hdrs if k.lower() == "set-cookie"), "")
            self.check(
                st == 200 and cookie.startswith("__Host-formalys=") and "Secure" in cookie and "HttpOnly" in cookie,
                "login with the real Host/Origin sets the Secure __Host- cookie",
            )
            session = cookie.split(";")[0]
            st, _, _ = request(port, "GET", "/api/my-sessions", host, headers={"Cookie": session, "X-Formalys-Scope": "alice/inventory"})
            self.check(st == 200, "session cookie works behind the proxy")
            for bad in ("evil.example.com", "forms.example.com:443", "forms.example.com:8443", "127.0.0.1", "forms.example.com."):
                st, _, _ = request(port, "GET", "/api/context", bad)
                self.check(st == 403, f"Host {bad} -> 403")
            for bad in ("https://evil.example.com", "http://forms.example.com", "https://forms.example.com:443", "null"):
                st, _, _ = request(port, "POST", "/api/login", host, bad, {"key": key})
                self.check(st == 403, f"Origin {bad} -> 403")
            st, _, _ = request(port, "POST", "/api/login", host, None, {"key": key})
            self.check(st == 403, "POST without Origin -> 403")
            st, _, _ = request(
                port, "GET", "/api/context", "evil.example.com",
                headers={"X-Forwarded-Host": host, "X-Forwarded-Proto": "https"},
            )
            self.check(st == 403, "X-Forwarded-* is not trusted")
        finally:
            self.stop()
        self.check(self.sessions() == 1, "one session stored")

        # origin-move.
        r = self.web("origin-move", OLD, OLD)
        self.check(r.returncode != 0, "origin-move to the same origin refused")
        r = self.web("origin-move", OLD, "http://forms2.example.org")
        self.check(r.returncode != 0, "origin-move to an invalid origin refused")
        r = self.web("origin-move", OLD, NEW)
        try:
            out = json.loads(r.stdout)
        except ValueError:
            out = {}
        self.check(
            r.returncode == 0
            and out == {"origin_from": OLD, "origin_to": NEW, "sessions_revoked": 1},
            "origin-move prints the JSON summary",
        )
        self.check(self.sessions() == 0, "all sessions revoked")
        r = self.web("issue", OLD, "bob", "viewer", "inventory")
        self.check(r.returncode != 0, "old origin no longer matches the database")

        port = free_port()
        self.start(NEW, port)
        try:
            st, _, _ = request(port, "POST", "/api/login", "forms2.example.org:9443", NEW, {"key": key})
            self.check(st == 200, "existing key signs in at the new origin")
            st, _, _ = request(port, "POST", "/api/login", host, OLD, {"key": key})
            self.check(st == 403, "old origin refused by the running server")
            st, _, _ = request(port, "GET", "/api/context", "forms2.example.org")
            self.check(st == 403, "new origin requires its port in Host")
        finally:
            self.stop()


def main(argv: list[str]) -> int:
    if len(argv) != 2 or argv[1] in {"-h", "--help"}:
        print("usage: public-origin-smoke.py EXECUTABLE", file=sys.stderr)
        return 2 if len(argv) != 2 else 0
    exe = os.path.abspath(argv[1])
    if not os.path.isfile(exe) or not os.access(exe, os.X_OK):
        print(f"executable not found or not executable: {exe}", file=sys.stderr)
        return 2
    tmp = tempfile.mkdtemp(prefix="formalys-public-origin-")
    smoke = Smoke(exe, tmp)
    try:
        smoke.run()
    finally:
        smoke.stop()
        shutil.rmtree(tmp, ignore_errors=True)
    if smoke.failures:
        print("summary: fail")
        return 1
    print("summary: pass")
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv))
