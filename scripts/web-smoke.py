#!/usr/bin/env python3
"""Local synthetic HTTPS smoke harness for docs/web-contract.md.

Python stdlib + openssl. Loopback only. Temporary directory, custom CA,
ephemeral ports, SNI override. Never logs credentials. No live targets.
"""

from __future__ import annotations

import http.client
import json
import os
import re
import signal
import socket
import ssl
import subprocess
import sys
import tempfile
import time
from http.cookies import SimpleCookie
from pathlib import Path
from typing import Any

LOOPBACK = "127.0.0.1"
KEY_RE = re.compile(r"^[0-9a-f]{64}$")
HEX64_RE = re.compile(r"\b[0-9a-f]{64}\b")
COOKIE_VALUE_RE = re.compile(r"(?i)(cookie:\s*)[^\r\n]+")
TIMEOUT_S = 12
READY_S = 8
CLI_TIMEOUT_S = 15
STARTER_FORM = {
    "title": "Inventory",
    "fields": [{"label": "Item", "kind": "text", "required": True}],
}


def die(msg: str, code: int = 2) -> None:
    print(redact(msg), file=sys.stderr)
    raise SystemExit(code)


def redact(text: str) -> str:
    text = HEX64_RE.sub("[redacted-key]", text)
    text = COOKIE_VALUE_RE.sub(r"\1[redacted-cookie]", text)
    return text


def expect(ok: bool, reason: str, failures: list[str]) -> None:
    if not ok:
        failures.append(reason)


def free_port() -> int:
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as sock:
        sock.bind((LOOPBACK, 0))
        port = int(sock.getsockname()[1])
    if port < 1024 or port == 443:
        return free_port()
    return port


def origin_for(host: str, port: int) -> str:
    if not host.endswith(".test") or host != host.lower() or "/" in host:
        die(f"refusing non-.test host: {host}")
    return f"https://{host}:{port}"


def run_openssl(args: list[str], cwd: Path) -> None:
    proc = subprocess.run(
        ["openssl", *args],
        cwd=str(cwd),
        capture_output=True,
        text=True,
        timeout=CLI_TIMEOUT_S,
        check=False,
    )
    if proc.returncode != 0:
        die("openssl failed while creating the local test certificate")


def write_ca(tls: Path) -> Path:
    ca_key = tls / "ca.key"
    ca_pem = tls / "ca.pem"
    run_openssl(
        [
            "req",
            "-x509",
            "-newkey",
            "rsa:2048",
            "-sha256",
            "-days",
            "2",
            "-nodes",
            "-keyout",
            str(ca_key),
            "-out",
            str(ca_pem),
            "-subj",
            "/CN=formalys-smoke-ca",
            "-addext",
            "basicConstraints=critical,CA:TRUE",
            "-addext",
            "keyUsage=critical,keyCertSign,cRLSign",
        ],
        tls,
    )
    os.chmod(ca_key, 0o600)
    return ca_pem


def write_server_cert(tls: Path, ca_pem: Path, host: str) -> tuple[Path, Path]:
    key = tls / f"{host}.key"
    csr = tls / f"{host}.csr"
    pem = tls / f"{host}.pem"
    ext = tls / f"{host}.ext"
    ext.write_text(
        "\n".join(
            [
                "basicConstraints=CA:FALSE",
                "keyUsage=digitalSignature,keyEncipherment",
                "extendedKeyUsage=serverAuth",
                f"subjectAltName=DNS:{host}",
                "",
            ]
        ),
        encoding="utf-8",
    )
    run_openssl(
        [
            "req",
            "-new",
            "-newkey",
            "rsa:2048",
            "-sha256",
            "-nodes",
            "-keyout",
            str(key),
            "-out",
            str(csr),
            "-subj",
            f"/CN={host}",
        ],
        tls,
    )
    run_openssl(
        [
            "x509",
            "-req",
            "-in",
            str(csr),
            "-CA",
            str(ca_pem),
            "-CAkey",
            str(tls / "ca.key"),
            "-CAcreateserial",
            "-out",
            str(pem),
            "-days",
            "2",
            "-sha256",
            "-extfile",
            str(ext),
        ],
        tls,
    )
    os.chmod(key, 0o600)
    return pem, key


class LoopbackHTTPSConnection(http.client.HTTPSConnection):
    """Connect to IPv4 loopback while presenting the origin hostname as SNI."""

    def __init__(
        self,
        port: int,
        sni_hostname: str,
        context: ssl.SSLContext,
        timeout: float = TIMEOUT_S,
    ) -> None:
        super().__init__(LOOPBACK, port, timeout=timeout, context=context)
        self._sni_hostname = sni_hostname

    def connect(self) -> None:
        sock = socket.create_connection((LOOPBACK, self.port), self.timeout)
        self.sock = self._context.wrap_socket(sock, server_hostname=self._sni_hostname)


class Response:
    def __init__(self, status: int, headers: list[tuple[str, str]], body: bytes) -> None:
        self.status = status
        self.headers = headers
        self.body = body
        self._header_map = {k.lower(): v for k, v in headers}

    def header(self, name: str) -> str | None:
        return self._header_map.get(name.lower())

    def set_cookies(self) -> list[str]:
        return [v for k, v in self.headers if k.lower() == "set-cookie"]

    def json(self) -> Any:
        return json.loads(self.body.decode("utf-8"))

    def text(self) -> str:
        return self.body.decode("utf-8", "replace")


class OriginClient:
    def __init__(
        self,
        host: str,
        port: int,
        origin: str,
        context: ssl.SSLContext,
    ) -> None:
        self.host = host
        self.port = port
        self.origin = origin
        self.context = context
        self.host_header = f"{host}:{port}"

    def request(
        self,
        method: str,
        path: str,
        *,
        body: Any = None,
        cookie: str | None = None,
        origin: str | None | object = ...,
        host_header: str | None = None,
        content_type: str | None = "application/json",
        extra_headers: dict[str, str] | None = None,
        raw_body: bytes | None = None,
    ) -> Response:
        payload = raw_body
        if payload is None and body is not None:
            payload = json.dumps(body, separators=(",", ":")).encode("utf-8")
        headers = {"Host": host_header if host_header is not None else self.host_header}
        if origin is ...:
            if method == "POST":
                headers["Origin"] = self.origin
        elif origin is not None:
            headers["Origin"] = str(origin)
        if payload is not None and content_type:
            headers["Content-Type"] = content_type
        if cookie:
            headers["Cookie"] = cookie
        if extra_headers:
            headers.update(extra_headers)
        conn = LoopbackHTTPSConnection(self.port, self.host, self.context)
        try:
            conn.request(method, path, body=payload, headers=headers)
            resp = conn.getresponse()
            data = resp.read()
            return Response(resp.status, resp.getheaders(), data)
        finally:
            conn.close()


def parse_session_cookie(resp: Response) -> tuple[str | None, dict[str, str]]:
    flags: dict[str, str] = {}
    chosen: str | None = None
    for raw in resp.set_cookies():
        jar = SimpleCookie()
        try:
            jar.load(raw)
        except Exception:
            continue
        for name, morsel in jar.items():
            attrs = raw.lower()
            flags = {
                "name": name,
                "secure": "secure" in attrs,
                "httponly": "httponly" in attrs,
                "cleared": (not morsel.value)
                or "max-age=0" in attrs
                or "expires=" in attrs
                and morsel.value in {"", "deleted"},
            }
            if morsel.value:
                chosen = f"{name}={morsel.value}"
                flags["cleared"] = False
            elif chosen is None:
                chosen = f"{name}="
    return chosen, flags


def cookie_cleared(resp: Response) -> bool:
    cookies = resp.set_cookies()
    if not cookies:
        return False
    for raw in cookies:
        low = raw.lower()
        jar = SimpleCookie()
        try:
            jar.load(raw)
        except Exception:
            continue
        for morsel in jar.values():
            if (not morsel.value) or "max-age=0" in low:
                return True
    return False


def json_error(resp: Response) -> bool:
    try:
        payload = resp.json()
    except Exception:
        return False
    return isinstance(payload, dict) and isinstance(payload.get("error"), str) and payload["error"]


def api_denied(resp: Response, allowed: set[int]) -> bool:
    return resp.status in allowed and json_error(resp)


class Cli:
    def __init__(self, exe: str) -> None:
        self.exe = exe

    def run(self, args: list[str]) -> subprocess.CompletedProcess[str]:
        return subprocess.run(
            [self.exe, *args],
            capture_output=True,
            text=True,
            timeout=CLI_TIMEOUT_S,
            check=False,
        )

    def init(self, db: Path, instance: str, env: str, origin: str) -> None:
        proc = self.run(["init", str(db), instance, env, origin])
        if proc.returncode != 0 or not db.is_file():
            die(f"init failed for instance {instance} env {env}")

    def issue(self, db: Path, instance: str, env: str, origin: str, user: str, role: str, app: str) -> str:
        proc = self.run(["issue", str(db), instance, env, origin, user, role, app])
        key = proc.stdout.strip()
        if proc.returncode != 0 or not KEY_RE.fullmatch(key) or "\n" in proc.stdout.strip():
            die(f"issue failed for user {user} role {role} app {app}")
        return key


class Server:
    def __init__(
        self,
        exe: str,
        db: Path,
        instance: str,
        env: str,
        origin: str,
        cert: Path,
        key: Path,
        host: str,
        port: int,
        context: ssl.SSLContext,
    ) -> None:
        self.exe = exe
        self.db = db
        self.instance = instance
        self.env = env
        self.origin = origin
        self.cert = cert
        self.key = key
        self.host = host
        self.port = port
        self.context = context
        self.proc: subprocess.Popen[str] | None = None
        self.client = OriginClient(host, port, origin, context)

    def start(self) -> None:
        self.proc = subprocess.Popen(
            [
                self.exe,
                "serve",
                str(self.db),
                self.instance,
                self.env,
                self.origin,
                str(self.cert),
                str(self.key),
            ],
            stdout=subprocess.DEVNULL,
            stderr=subprocess.PIPE,
            text=True,
            start_new_session=True,
        )
        deadline = time.time() + READY_S
        last_err = "server did not become ready"
        while time.time() < deadline:
            if self.proc.poll() is not None:
                err = ""
                if self.proc.stderr is not None:
                    err = redact(self.proc.stderr.read()[-400:])
                die(f"serve exited early for {self.instance} {self.env}: {err or last_err}")
            try:
                resp = self.client.request("GET", "/api/context", origin=None)
                if resp.status == 200:
                    return
                last_err = f"context status {resp.status}"
            except Exception as exc:
                last_err = type(exc).__name__
            time.sleep(0.05)
        self.stop()
        die(f"serve not ready for {self.instance} {self.env}: {last_err}")

    def stop(self) -> None:
        proc = self.proc
        self.proc = None
        if proc is None:
            return
        if proc.poll() is None:
            try:
                os.killpg(proc.pid, signal.SIGTERM)
            except ProcessLookupError:
                pass
            try:
                proc.wait(timeout=3)
            except subprocess.TimeoutExpired:
                try:
                    os.killpg(proc.pid, signal.SIGKILL)
                except ProcessLookupError:
                    pass
                proc.wait(timeout=3)
        if proc.stderr is not None:
            proc.stderr.close()


def login(client: OriginClient, key: str) -> tuple[Response, str | None, dict[str, str]]:
    resp = client.request("POST", "/api/login", body={"key": key})
    cookie, flags = parse_session_cookie(resp)
    return resp, cookie, flags


def form_payload(revision: int, title: str, fields: list[dict[str, Any]]) -> dict[str, Any]:
    return {"revision": revision, "title": title, "fields": fields}


def field_core(field: Any) -> Any:
    """Compare form fields by the 0.16 positional contract, ignoring server-issued ids."""
    if not isinstance(field, dict):
        return field
    core = {key: field.get(key) for key in ("label", "kind", "required")}
    if "options" in field:
        core["options"] = field.get("options")
    return core


def fields_match(got: Any, expected: Any) -> bool:
    if not isinstance(got, list) or not isinstance(expected, list) or len(got) != len(expected):
        return False
    return all(field_core(left) == field_core(right) for left, right in zip(got, expected))


def check_public(client: OriginClient, env: str, instance: str, origin: str, failures: list[str]) -> None:
    home = client.request("GET", "/", origin=None)
    js = client.request("GET", "/app.js", origin=None)
    css = client.request("GET", "/style.css", origin=None)
    ctx = client.request("GET", "/api/context", origin=None)
    expect(home.status == 200, "GET / is not public 200", failures)
    expect(js.status == 200, "GET /app.js is not public 200", failures)
    expect(css.status == 200, "GET /style.css is not public 200", failures)
    html = home.text().lower()
    expect("<script>" not in html and "javascript:" not in html, "public page has inline script", failures)
    expect("<style" not in html and "style=" not in html, "public page has inline style", failures)
    stripped = html.replace(origin.lower(), "")
    expect("http://" not in stripped and "https://" not in stripped, "public page has third-party URL", failures)
    js_text = js.text()
    expect("localStorage" not in js_text and "sessionStorage" not in js_text, "app.js uses JS storage", failures)
    expect(ctx.status == 200, "GET /api/context failed", failures)
    try:
        payload = ctx.json()
    except Exception:
        payload = None
    expect(
        payload == {"env": env, "instance": instance, "origin": origin},
        "GET /api/context payload mismatch",
        failures,
    )


def check_login_logout(client: OriginClient, key: str, user: str, app: str, failures: list[str]) -> str:
    bad = client.request("POST", "/api/login", body={"key": "0" * 64})
    expect(bad.status in {401, 403} and json_error(bad), "invalid login was not denied", failures)
    expect(parse_session_cookie(bad)[0] in {None, ""}, "invalid login set a session cookie", failures)

    missing_origin = client.request("POST", "/api/login", body={"key": key}, origin=None)
    expect(missing_origin.status in {400, 401, 403} and json_error(missing_origin), "login without Origin was not denied", failures)

    resp, cookie, flags = login(client, key)
    expect(resp.status == 200, "login status is not 200", failures)
    try:
        expect(resp.json() == {"ok": True}, "login body is not {ok:true}", failures)
    except Exception:
        failures.append("login body is not JSON")
    expect(bool(cookie), "login did not set a session cookie", failures)
    expect(bool(flags.get("secure")), "session cookie missing Secure", failures)
    expect(bool(flags.get("httponly")), "session cookie missing HttpOnly", failures)

    no_cookie = client.request("GET", "/api/form", origin=None)
    expect(api_denied(no_cookie, {401}), "GET /api/form without session was not 401", failures)

    form = client.request("GET", "/api/form", cookie=cookie, origin=None)
    expect(form.status == 200, "authenticated GET /api/form failed", failures)
    try:
        payload = form.json()
    except Exception:
        payload = {}
        failures.append("GET /api/form body is not JSON")
    expect(payload.get("user") == user and payload.get("app") == app, "GET /api/form user/app mismatch", failures)
    expect(payload.get("title") == STARTER_FORM["title"], "starter form title mismatch", failures)

    logout_no_cookie = client.request("POST", "/api/logout", body={})
    expect(api_denied(logout_no_cookie, {401, 403}), "logout without cookie was not denied", failures)

    logged_out = client.request("POST", "/api/logout", body={}, cookie=cookie)
    expect(logged_out.status == 200, "logout status is not 200", failures)
    expect(cookie_cleared(logged_out), "logout did not clear the session cookie", failures)
    after = client.request("GET", "/api/form", cookie=cookie, origin=None)
    expect(api_denied(after, {401}), "session remained valid after logout", failures)
    return cookie or ""


def check_rotation(
    cli: Cli,
    db: Path,
    instance: str,
    env: str,
    origin: str,
    client: OriginClient,
    user: str,
    role: str,
    app: str,
    old_key: str,
    failures: list[str],
) -> str:
    resp, cookie, _ = login(client, old_key)
    expect(resp.status == 200 and cookie, "pre-rotation login failed", failures)
    new_key = cli.issue(db, instance, env, origin, user, role, app)
    expect(new_key != old_key, "reissue returned the same key", failures)
    old_login, _, _ = login(client, old_key)
    expect(old_login.status in {401, 403} and json_error(old_login), "rotated key still logs in", failures)
    stale = client.request("GET", "/api/form", cookie=cookie, origin=None)
    expect(api_denied(stale, {401}), "session survived key rotation", failures)
    fresh, new_cookie, _ = login(client, new_key)
    expect(fresh.status == 200 and new_cookie, "login with rotated key failed", failures)
    return new_key


def check_host_origin(client: OriginClient, key: str, cookie: str, failures: list[str]) -> None:
    wrong_host = client.request("GET", "/api/context", origin=None, host_header=f"evil.test:{client.port}")
    expect(wrong_host.status != 200, "mismatched Host was accepted", failures)
    loop_host = client.request("GET", "/api/context", origin=None, host_header=f"{LOOPBACK}:{client.port}")
    expect(loop_host.status != 200, "loopback Host was accepted", failures)

    bad_origin = client.request(
        "POST",
        "/api/login",
        body={"key": key},
        origin=f"https://evil.test:{client.port}",
    )
    expect(bad_origin.status in {400, 401, 403} and json_error(bad_origin), "login with foreign Origin was not denied", failures)

    http_origin = client.request(
        "POST",
        "/api/login",
        body={"key": key},
        origin=f"http://{client.host}:{client.port}",
    )
    expect(http_origin.status in {400, 401, 403} and json_error(http_origin), "login with http Origin was not denied", failures)

    form = client.request("GET", "/api/form", cookie=cookie, origin=None)
    try:
        current = form.json()
    except Exception:
        current = {"revision": 1, "title": "Inventory", "fields": STARTER_FORM["fields"]}
        failures.append("could not read form before origin denial checks")
    save_body = form_payload(int(current.get("revision", 1)), str(current.get("title", "Inventory")), list(current.get("fields") or STARTER_FORM["fields"]))
    bad_save = client.request("POST", "/api/form", body=save_body, cookie=cookie, origin=f"https://evil.test:{client.port}")
    expect(api_denied(bad_save, {403}), "save with foreign Origin was not 403", failures)
    missing = client.request("POST", "/api/form", body=save_body, cookie=cookie, origin=None)
    expect(missing.status in {400, 401, 403} and json_error(missing), "save without Origin was not denied", failures)
    plain = client.request(
        "POST",
        "/api/form",
        raw_body=json.dumps(save_body).encode("utf-8"),
        cookie=cookie,
        content_type="text/plain",
    )
    expect(plain.status in {400, 403, 415, 422} and json_error(plain), "save without application/json was not denied", failures)


def check_isolation(
    demo: OriginClient,
    other: OriginClient,
    demo_key: str,
    other_key: str,
    failures: list[str],
) -> None:
    demo_login, demo_cookie, _ = login(demo, demo_key)
    other_login, other_cookie, _ = login(other, other_key)
    expect(demo_login.status == 200 and demo_cookie, "demo login for isolation failed", failures)
    expect(other_login.status == 200 and other_cookie, "other login for isolation failed", failures)

    cross_cookie = other.request("GET", "/api/form", cookie=demo_cookie, origin=None)
    expect(api_denied(cross_cookie, {401}), "demo session was accepted by the other instance", failures)
    cross_key, _, _ = login(other, demo_key)
    expect(cross_key.status in {401, 403} and json_error(cross_key), "demo key logged into the other instance", failures)
    reverse_key, _, _ = login(demo, other_key)
    expect(reverse_key.status in {401, 403} and json_error(reverse_key), "other key logged into the demo instance", failures)

    demo_form = demo.request("GET", "/api/form", cookie=demo_cookie, origin=None)
    other_form = other.request("GET", "/api/form", cookie=other_cookie, origin=None)
    try:
        expect(demo_form.json().get("user") == "alice", "demo form user mismatch", failures)
        expect(other_form.json().get("user") == "erin", "other form user mismatch", failures)
        expect(demo_form.json().get("app") == "inventory", "demo form app mismatch", failures)
        expect(other_form.json().get("app") == "inventory", "other form app mismatch", failures)
    except Exception:
        failures.append("cross-instance form JSON mismatch")


def check_roles(
    client: OriginClient,
    designer_key: str,
    viewer_key: str,
    other_app_key: str,
    failures: list[str],
) -> str:
    d_login, d_cookie, _ = login(client, designer_key)
    v_login, v_cookie, _ = login(client, viewer_key)
    o_login, o_cookie, _ = login(client, other_app_key)
    expect(d_login.status == 200 and d_cookie, "designer login failed", failures)
    expect(v_login.status == 200 and v_cookie, "viewer login failed", failures)
    expect(o_login.status == 200 and o_cookie, "other-app designer login failed", failures)

    designer_form = client.request("GET", "/api/form", cookie=d_cookie, origin=None)
    viewer_form = client.request("GET", "/api/form", cookie=v_cookie, origin=None)
    other_form = client.request("GET", "/api/form", cookie=o_cookie, origin=None)
    try:
        d = designer_form.json()
        v = viewer_form.json()
        o = other_form.json()
    except Exception:
        failures.append("role form JSON mismatch")
        return d_cookie or ""
    expect(d.get("user") == "alice" and d.get("editable") is True, "designer form is not editable", failures)
    expect(v.get("user") == "bob" and v.get("app") == "inventory" and v.get("editable") is False, "viewer form is not read-only", failures)
    expect(o.get("user") == "carol" and o.get("app") == "ledger", "other-app form isolation failed", failures)

    viewer_save = client.request(
        "POST",
        "/api/form",
        body=form_payload(int(v.get("revision", 1)), str(v.get("title", "Inventory")), list(v.get("fields") or STARTER_FORM["fields"])),
        cookie=v_cookie,
    )
    expect(api_denied(viewer_save, {403}), "viewer save was not 403", failures)

    sneaky = dict(form_payload(int(d.get("revision", 1)), str(d.get("title", "Inventory")), list(d.get("fields") or STARTER_FORM["fields"])))
    sneaky["user"] = "bob"
    sneaky["app"] = "ledger"
    sneaky_save = client.request("POST", "/api/form", body=sneaky, cookie=d_cookie)
    if sneaky_save.status == 200:
        try:
            saved = sneaky_save.json()
            expect(saved.get("user") == "alice" and saved.get("app") == "inventory", "client-supplied actor or app was honored", failures)
        except Exception:
            failures.append("save with extra actor fields returned non-JSON")
    else:
        expect(sneaky_save.status in {400, 403, 422} and json_error(sneaky_save), "extra actor/app fields were not rejected cleanly", failures)
    return d_cookie or ""


def check_save_conflict_audit(client: OriginClient, cookie: str, failures: list[str]) -> dict[str, Any]:
    form = client.request("GET", "/api/form", cookie=cookie, origin=None)
    try:
        current = form.json()
    except Exception:
        failures.append("GET /api/form before save was not JSON")
        return {}
    revision = int(current["revision"])
    fields = list(current["fields"])
    saved_title = "Inventory smoke"
    first = client.request(
        "POST",
        "/api/form",
        body=form_payload(revision, saved_title, fields),
        cookie=cookie,
    )
    expect(first.status == 200, "DEV designer save failed", failures)
    try:
        updated = first.json()
    except Exception:
        updated = {}
        failures.append("save response was not JSON")
    expect(updated.get("revision") == revision + 1, "save did not advance revision", failures)
    expect(updated.get("title") == saved_title, "save did not persist title", failures)
    expect(updated.get("user") == "alice" and updated.get("editable") is True, "save response identity mismatch", failures)

    stale = client.request(
        "POST",
        "/api/form",
        body=form_payload(revision, "Stale overwrite", fields),
        cookie=cookie,
    )
    expect(api_denied(stale, {409}), "stale revision was not 409", failures)
    latest = client.request("GET", "/api/form", cookie=cookie, origin=None)
    try:
        now = latest.json()
    except Exception:
        now = {}
        failures.append("GET /api/form after conflict was not JSON")
    expect(now.get("title") == saved_title, "stale save silently overwrote the form", failures)
    expect(now.get("revision") == revision + 1, "conflict changed the revision", failures)

    invalid = client.request(
        "POST",
        "/api/form",
        body=form_payload(revision + 1, "   ", fields),
        cookie=cookie,
    )
    expect(api_denied(invalid, {422}), "invalid title was not 422", failures)

    audit = client.request("GET", "/api/audit", cookie=cookie, origin=None)
    expect(audit.status == 200, "GET /api/audit failed", failures)
    try:
        events = audit.json().get("events")
    except Exception:
        events = None
        failures.append("audit body was not JSON")
    expect(isinstance(events, list) and events, "audit events missing", failures)
    if isinstance(events, list) and events:
        expect(len(events) <= 50, "audit returned more than 50 events", failures)
        newest = events[0]
        expect(isinstance(newest, dict), "audit event is not an object", failures)
        times = [e.get("at") for e in events if isinstance(e, dict)]
        expect(times == sorted(times, reverse=True), "audit events are not newest first", failures)
        saves = [e for e in events if isinstance(e, dict) and e.get("action") == "save" and e.get("ok") is True]
        expect(bool(saves), "audit missing successful save", failures)
        if saves:
            expect(saves[0].get("user") == "alice", "audit save user mismatch", failures)
            expect(saves[0].get("revision") == revision + 1, "audit save revision mismatch", failures)
            expect(isinstance(saves[0].get("at"), int), "audit timestamp is not unix seconds", failures)
    return now


def check_restart(server: Server, key: str, expected: dict[str, Any], failures: list[str]) -> None:
    server.stop()
    server.start()
    resp, cookie, _ = login(server.client, key)
    expect(resp.status == 200 and cookie, "login after restart failed", failures)
    form = server.client.request("GET", "/api/form", cookie=cookie, origin=None)
    try:
        payload = form.json()
    except Exception:
        payload = {}
        failures.append("GET /api/form after restart was not JSON")
    expect(payload.get("title") == expected.get("title"), "restart lost saved title", failures)
    expect(payload.get("revision") == expected.get("revision"), "restart lost saved revision", failures)
    expect(payload.get("fields") == expected.get("fields"), "restart lost saved fields", failures)


def check_readonly_env(
    cli: Cli,
    root: Path,
    tls: Path,
    ca_context: ssl.SSLContext,
    exe: str,
    env: str,
    host: str,
    instance: str,
    servers: list[Server],
    failures: list[str],
) -> None:
    port = free_port()
    origin = origin_for(host, port)
    db = root / f"{instance}.db"
    cert, key = write_server_cert(tls, tls / "ca.pem", host)
    cli.init(db, instance, env, origin)
    designer_key = cli.issue(db, instance, env, origin, "alice", "designer", "inventory")
    server = Server(exe, db, instance, env, origin, cert, key, host, port, ca_context)
    servers.append(server)
    server.start()
    check_public(server.client, env, instance, origin, failures)
    resp, cookie, flags = login(server.client, designer_key)
    expect(resp.status == 200 and cookie, f"{env} designer login failed", failures)
    expect(bool(flags.get("secure")), f"{env} session cookie missing Secure", failures)
    form = server.client.request("GET", "/api/form", cookie=cookie, origin=None)
    try:
        payload = form.json()
    except Exception:
        payload = {}
        failures.append(f"{env} GET /api/form was not JSON")
    expect(payload.get("editable") is False, f"{env} form is not read-only", failures)
    save = server.client.request(
        "POST",
        "/api/form",
        body=form_payload(
            int(payload.get("revision", 1)),
            "Should not save",
            list(payload.get("fields") or STARTER_FORM["fields"]),
        ),
        cookie=cookie,
    )
    expect(api_denied(save, {403}), f"{env} designer save was not 403", failures)
    after = server.client.request("GET", "/api/form", cookie=cookie, origin=None)
    try:
        expect(after.json().get("title") == payload.get("title"), f"{env} read-only save mutated the form", failures)
    except Exception:
        failures.append(f"{env} form reread failed")


def ssl_context(ca_pem: Path) -> ssl.SSLContext:
    ctx = ssl.create_default_context(cafile=str(ca_pem))
    ctx.check_hostname = True
    ctx.verify_mode = ssl.CERT_REQUIRED
    return ctx


def run_suite(exe: str) -> list[str]:
    failures: list[str] = []
    servers: list[Server] = []
    with tempfile.TemporaryDirectory(prefix="formalys-web-smoke-") as tmp:
        root = Path(tmp)
        tls = root / "tls"
        tls.mkdir()
        ca_pem = write_ca(tls)
        context = ssl_context(ca_pem)
        cli = Cli(exe)

        demo_host, other_host = "demo.test", "other.test"
        demo_port, other_port = free_port(), free_port()
        demo_origin = origin_for(demo_host, demo_port)
        other_origin = origin_for(other_host, other_port)
        demo_cert, demo_key = write_server_cert(tls, ca_pem, demo_host)
        other_cert, other_key = write_server_cert(tls, ca_pem, other_host)

        demo_db = root / "demo.db"
        other_db = root / "other.db"
        if demo_db.exists() or other_db.exists():
            die("refusing existing database path")
        cli.init(demo_db, "demo", "DEV", demo_origin)
        cli.init(other_db, "other", "DEV", other_origin)

        alice_key = cli.issue(demo_db, "demo", "DEV", demo_origin, "alice", "designer", "inventory")
        bob_key = cli.issue(demo_db, "demo", "DEV", demo_origin, "bob", "viewer", "inventory")
        carol_key = cli.issue(demo_db, "demo", "DEV", demo_origin, "carol", "designer", "ledger")
        erin_key = cli.issue(other_db, "other", "DEV", other_origin, "erin", "designer", "inventory")

        demo = Server(exe, demo_db, "demo", "DEV", demo_origin, demo_cert, demo_key, demo_host, demo_port, context)
        other = Server(exe, other_db, "other", "DEV", other_origin, other_cert, other_key, other_host, other_port, context)
        servers.extend([demo, other])
        try:
            demo.start()
            other.start()

            check_public(demo.client, "DEV", "demo", demo_origin, failures)
            check_login_logout(demo.client, alice_key, "alice", "inventory", failures)
            alice_key = check_rotation(
                cli, demo_db, "demo", "DEV", demo_origin, demo.client, "alice", "designer", "inventory", alice_key, failures
            )
            logged, cookie, _ = login(demo.client, alice_key)
            expect(logged.status == 200 and cookie, "login after rotation checks failed", failures)
            check_host_origin(demo.client, alice_key, cookie or "", failures)
            check_isolation(demo.client, other.client, alice_key, erin_key, failures)
            designer_cookie = check_roles(demo.client, alice_key, bob_key, carol_key, failures)
            saved = check_save_conflict_audit(demo.client, designer_cookie, failures)
            if saved:
                check_restart(demo, alice_key, saved, failures)
            check_readonly_env(cli, root, tls, context, exe, "UAT", "uat.test", "uatdemo", servers, failures)
            check_readonly_env(cli, root, tls, context, exe, "PROD", "prod.test", "proddemo", servers, failures)
        finally:
            for server in reversed(servers):
                server.stop()
    return failures


def main(argv: list[str]) -> int:
    if len(argv) != 2 or argv[1] in {"-h", "--help"}:
        print("usage: web-smoke.py EXECUTABLE", file=sys.stderr)
        print("local synthetic HTTPS smoke harness; tempdir; loopback; no live targets", file=sys.stderr)
        return 2 if len(argv) != 2 else 0
    exe = os.path.abspath(argv[1])
    if not os.path.isfile(exe) or not os.access(exe, os.X_OK):
        die(f"executable not found or not executable: {exe}")
    if not shutil_which_openssl():
        die("openssl is required")

    print("formalys local synthetic web smoke")
    print("scope: local tempdir loopback only; custom CA; no live targets")
    print(f"executable: {exe}")
    failures = run_suite(exe)
    if failures:
        print("summary: fail")
        for reason in failures:
            print(f"  check: {redact(reason)}")
        return 1
    print("summary: pass")
    print("checks: login cookies logout, key rotation, host origin denial,")
    print("        cross-instance isolation, user role isolation, save conflict,")
    print("        audit, restart, read-only UAT/PROD")
    return 0


def shutil_which_openssl() -> bool:
    for folder in os.environ.get("PATH", "").split(os.pathsep):
        candidate = Path(folder) / "openssl"
        if candidate.is_file() and os.access(candidate, os.X_OK):
            return True
    return Path("/usr/bin/openssl").is_file()


if __name__ == "__main__":
    raise SystemExit(main(sys.argv))
