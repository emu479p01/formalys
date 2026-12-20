#!/usr/bin/env python3
"""Synthetic loopback HTTPS checks for 0.26 self-service My Sessions.

Reuses scripts/my-access-smoke.py helpers (and, through them,
scripts/label-overrides-smoke.py, scripts/label-inherit-smoke.py,
scripts/provenance-smoke.py, scripts/impact-smoke.py, scripts/web-smoke.py,
scripts/field-ids-smoke.py and scripts/portable-cores-smoke.py) via runpy.
Real loopback HTTPS, operator CLI subprocesses, temporary directory outside
the repo. Synthetic data only. Never logs credentials or tokens.

GET /api/my-sessions reports the current session expiry and the count of
other unexpired sessions for every signed-in role on unbound and bound apps
in DEV, UAT and PROD, while GET /api/my-access stays unchanged. POST
/api/my-sessions/sign-out-others revokes only the caller's other unexpired
sessions, leaves the current session, other accounts and the access key
intact, writes one sessions.revoke_others audit row, and refuses missing
confirmation. GET and 4xx/422 paths write zero audit rows. Responses leak
no secrets.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import runpy
import shutil
import sqlite3
import tempfile
from pathlib import Path
from typing import Any

ACCESS = runpy.run_path(str(Path(__file__).with_name("my-access-smoke.py").resolve()))
INHERIT = ACCESS["INHERIT"]
WEB = ACCESS["WEB"]
PORTABLE = ACCESS["PORTABLE"]

HOST = "mysessions.test"
INSTANCE = "mysessions"
CORE = "asset"
HEX64_RE = ACCESS["HEX64_RE"]
PLAIN = "plain"
LAYERED = "layered"
COOKIE = "__Host-formalys"
SESSIONS_KEYS = ("expires_at", "expires_in_seconds", "other_active_sessions")
REVOKE_KEYS = ("ok", "revoked", "expires_at", "expires_in_seconds", "other_active_sessions")
ACCESS_TOP_KEYS = ACCESS["TOP_KEYS"]
ACCESS_FORBIDDEN = (
    "expires",
    "expires_at",
    "expires_in_seconds",
    "other_active_sessions",
)
FORBIDDEN_KEYS = (
    "token",
    "key",
    "digest",
    "cookie",
    "origin",
    "sessions",
    "rowid",
)
ROLE_USERS = (
    ("plain-designer", "designer", PLAIN),
    ("plain-viewer", "viewer", PLAIN),
    ("plain-editor", "viewer", PLAIN),
    ("plain-admin", "app-admin", PLAIN),
    ("layered-designer", "designer", LAYERED),
    ("layered-viewer", "viewer", LAYERED),
    ("layered-editor", "viewer", LAYERED),
    ("layered-admin", "app-admin", LAYERED),
)
ASSET_V1 = {
    "core": CORE,
    "version": 1,
    "title": "Asset",
    "fields": [
        {
            "key": "status",
            "label": "Status",
            "kind": "choice",
            "required": True,
            "options": ["New", "Spare"],
        },
        {"key": "serial", "label": "Serial", "kind": "text", "required": False},
    ],
}

BODIES: list[str] = []
SECRETS: list[str] = []


def die(msg: str, code: int = 2) -> None:
    WEB["die"](msg, code)


def login(client, key: str) -> str:
    cookie = INHERIT["login"](client, key)
    remember_secret(cookie)
    if "=" in cookie:
        remember_secret(cookie.split("=", 1)[1])
    return cookie


def scope(user: str, app: str) -> dict[str, str]:
    return INHERIT["scope"](user, app)


def copy_db(src: Path, dest: Path) -> None:
    INHERIT["copy_db"](src, dest)


def remember_secret(value: str) -> None:
    if value and value not in SECRETS:
        SECRETS.append(value)


def remember(text: str) -> None:
    BODIES.append(text)
    for secret in SECRETS:
        assert secret not in text, "my-sessions response included a credential or token"
    leaked = HEX64_RE.findall(text)
    assert not leaked, "my-sessions response included a 64-hex secret"


def walk(value: Any):
    yield value
    if isinstance(value, dict):
        for item in value.values():
            yield from walk(item)
    elif isinstance(value, list):
        for item in value:
            yield from walk(item)


def assert_no_sensitive(payload: Any, text: str) -> None:
    remember(text)
    for node in walk(payload):
        if isinstance(node, dict):
            leaked = [name for name in FORBIDDEN_KEYS if name in node]
            assert not leaked, f"my-sessions JSON included sensitive keys {leaked}"
    for secret in SECRETS:
        assert secret not in text, "my-sessions JSON included a raw access key or session token"


def error_of(response) -> str:
    remember(response.text())
    try:
        payload = response.json()
    except Exception as exc:
        raise AssertionError(f"error body was not JSON ({response.status})") from exc
    assert isinstance(payload, dict) and isinstance(payload.get("error"), str)
    assert_no_sensitive(payload, response.text())
    return payload["error"]


def event_count(db: Path) -> int:
    with sqlite3.connect(db, timeout=5) as conn:
        row = conn.execute("SELECT COUNT(*) FROM events").fetchone()
    assert row is not None
    return int(row[0])


def revoke_event_count(db: Path) -> int:
    with sqlite3.connect(db, timeout=5) as conn:
        row = conn.execute(
            "SELECT COUNT(*) FROM events WHERE action='sessions.revoke_others'"
        ).fetchone()
    assert row is not None
    return int(row[0])


def last_revoke_event(db: Path) -> tuple[str, int, Any]:
    with sqlite3.connect(db, timeout=5) as conn:
        row = conn.execute(
            "SELECT action, ok, target FROM events WHERE action='sessions.revoke_others' "
            "ORDER BY id DESC LIMIT 1"
        ).fetchone()
    assert row is not None, "sessions.revoke_others audit row was missing"
    return str(row[0]), int(row[1]), row[2]


def cookie_token(cookie: str) -> str:
    assert "=" in cookie, "session cookie was malformed"
    return cookie.split("=", 1)[1]


def session_digest(cookie: str) -> bytes:
    return hashlib.sha256(cookie_token(cookie).encode("utf-8")).digest()


def expire_cookie(db: Path, cookie: str) -> None:
    with sqlite3.connect(db, timeout=5) as conn:
        changed = conn.execute(
            "UPDATE sessions SET expires=unixepoch() WHERE digest=?",
            (session_digest(cookie),),
        ).rowcount
        conn.commit()
    assert changed == 1, "failed to expire the synthetic session"


def clear_sessions(db: Path) -> None:
    with sqlite3.connect(db, timeout=5) as conn:
        conn.execute("DELETE FROM sessions")
        conn.commit()


def cache_control(response) -> None:
    cache = response.header("Cache-Control")
    assert cache == "no-store", f"Cache-Control was {cache!r}"


def allow_header(response) -> str | None:
    return dict((k.lower(), v) for k, v in response.headers).get("allow")


def call(
    instance,
    cookie: str | None,
    path: str,
    *,
    user: str | None = None,
    app: str | None = None,
    extra: dict[str, str] | None = None,
    method: str = "GET",
    body: Any = None,
    origin: Any = ...,
    content_type: str | None = "application/json",
    raw_body: bytes | None = None,
    expect_audit: int | None = 0,
):
    headers = extra
    if headers is None and user and app:
        headers = scope(user, app)
    before = event_count(instance.db)
    request_origin = origin
    if request_origin is ...:
        request_origin = instance.origin if method == "POST" else None
    response = instance.client.request(
        method,
        path,
        cookie=cookie,
        body=body,
        extra_headers=headers,
        origin=request_origin,
        content_type=content_type,
        raw_body=raw_body,
    )
    remember(response.text())
    after = event_count(instance.db)
    if expect_audit is not None:
        assert after == before + expect_audit, (
            f"{method} {path} wrote {after - before} audit rows, expected {expect_audit}"
        )
    cache_control(response)
    return response


def raw_request(instance, method: str, path: str, headers: list[tuple[str, str]], body: bytes = b""):
    before = event_count(instance.db)
    conn = WEB["LoopbackHTTPSConnection"](
        instance.client.port, instance.client.host, instance.client.context
    )
    try:
        conn.putrequest(method, path, skip_host=True, skip_accept_encoding=True)
        for name, value in headers:
            conn.putheader(name, value)
        if method == "POST" or body:
            conn.putheader("Content-Length", str(len(body)))
        conn.endheaders()
        if body:
            conn.send(body)
        resp = conn.getresponse()
        data = resp.read()
        response = WEB["Response"](resp.status, resp.getheaders(), data)
    finally:
        conn.close()
    remember(response.text())
    assert event_count(instance.db) == before, f"{method} {path} wrote audit rows"
    cache_control(response)
    return response


def sessions_ok(instance, cookie: str, user: str, app: str) -> dict:
    response = call(instance, cookie, "/api/my-sessions", user=user, app=app)
    assert response.status == 200, f"{user}/{app} my-sessions returned {response.status}"
    payload = response.json()
    assert isinstance(payload, dict)
    assert_no_sensitive(payload, response.text())
    assert_sessions_shape(payload)
    return payload


def assert_sessions_shape(reply: dict) -> None:
    assert set(reply) == set(SESSIONS_KEYS), f"my-sessions keys were {list(reply)}"
    assert isinstance(reply["expires_at"], int) and reply["expires_at"] > 0
    assert isinstance(reply["expires_in_seconds"], int) and reply["expires_in_seconds"] >= 1
    assert isinstance(reply["other_active_sessions"], int) and reply["other_active_sessions"] >= 0


def access_ok(instance, cookie: str, user: str, app: str) -> dict:
    response = call(instance, cookie, "/api/my-access", user=user, app=app)
    assert response.status == 200, f"{user}/{app} my-access returned {response.status}"
    payload = response.json()
    assert isinstance(payload, dict)
    remember(response.text())
    ACCESS["assert_no_sensitive"](payload, response.text())
    assert set(payload) == set(ACCESS_TOP_KEYS), f"my-access keys were {list(payload)}"
    for node in walk(payload):
        if isinstance(node, dict):
            leaked = [name for name in ACCESS_FORBIDDEN if name in node]
            assert not leaked, f"my-access JSON included session keys {leaked}"
    assert payload["user"] == user
    assert payload["app"] == app
    return payload


def revoke_ok(instance, cookie: str, user: str, app: str, *, revoked: int) -> dict:
    before_revoke = revoke_event_count(instance.db)
    response = call(
        instance,
        cookie,
        "/api/my-sessions/sign-out-others",
        user=user,
        app=app,
        method="POST",
        body={"confirm": True},
        expect_audit=1,
    )
    assert response.status == 200, f"sign-out-others returned {response.status}"
    payload = response.json()
    assert isinstance(payload, dict)
    assert_no_sensitive(payload, response.text())
    assert set(payload) == set(REVOKE_KEYS), f"sign-out-others keys were {list(payload)}"
    assert payload["ok"] is True
    assert payload["revoked"] == revoked
    assert payload["other_active_sessions"] == 0
    assert isinstance(payload["expires_at"], int) and payload["expires_at"] > 0
    assert isinstance(payload["expires_in_seconds"], int) and payload["expires_in_seconds"] >= 1
    assert revoke_event_count(instance.db) == before_revoke + 1
    action, ok, target = last_revoke_event(instance.db)
    assert action == "sessions.revoke_others"
    assert ok == 1
    assert target is None
    return payload


def grant_editor(instance, cookie: str, user: str, app: str, target: str) -> None:
    granted = instance.client.request(
        "POST",
        "/api/members",
        cookie=cookie,
        body={"user": target, "editor": True},
        extra_headers=scope(user, app),
    )
    remember(granted.text())
    assert granted.status == 200, f"editor grant returned {granted.status}"
    payload = granted.json()
    assert isinstance(payload, dict) and payload.get("ok") is True


def session_count(db: Path) -> int:
    with sqlite3.connect(db) as conn:
        return int(conn.execute("SELECT count(*) FROM sessions").fetchone()[0])


def check_roles(
    site,
    cookies: dict[str, str],
    keys: dict[str, str],
    env: str,
    instance: str,
) -> None:
    for user, _role, app in ROLE_USERS:
        access = access_ok(site, cookies[user], user, app)
        assert access["env"] == env
        assert access["instance"] == instance
        sessions = sessions_ok(site, cookies[user], user, app)
        assert sessions["other_active_sessions"] == 0, (
            f"{user}/{app} {env} other_active_sessions was {sessions['other_active_sessions']}"
        )
        extra = login(site.client, keys[user])
        with_extra = sessions_ok(site, cookies[user], user, app)
        assert with_extra["other_active_sessions"] == 1, (
            f"{user}/{app} {env} expected 1 other session, got {with_extra['other_active_sessions']}"
        )
        revoked = revoke_ok(site, cookies[user], user, app, revoked=1)
        assert revoked["other_active_sessions"] == 0
        denied = call(site, extra, "/api/my-sessions", user=user, app=app)
        assert denied.status == 401, (
            f"{user}/{app} {env} revoked session returned {denied.status}"
        )
        error_of(denied)
        after = sessions_ok(site, cookies[user], user, app)
        assert after["other_active_sessions"] == 0


def check_lifecycle(site, keys: dict[str, str]) -> str:
    s1 = login(site.client, keys["alice"])
    s2 = login(site.client, keys["alice"])
    s3 = login(site.client, keys["alice"])
    bob = login(site.client, keys["bob"])

    first = sessions_ok(site, s1, "alice", PLAIN)
    assert first["other_active_sessions"] == 2, (
        f"S1 other_active_sessions was {first['other_active_sessions']}"
    )
    bob_seen = sessions_ok(site, bob, "bob", PLAIN)
    assert bob_seen["other_active_sessions"] == 0
    access_ok(site, bob, "bob", PLAIN)

    revoked = revoke_ok(site, s1, "alice", PLAIN, revoked=2)
    assert revoked["other_active_sessions"] == 0

    access_ok(site, s1, "alice", PLAIN)
    still = sessions_ok(site, s1, "alice", PLAIN)
    assert still["other_active_sessions"] == 0

    for label, cookie in (("S2", s2), ("S3", s3)):
        denied_access = call(site, cookie, "/api/my-access", user="alice", app=PLAIN)
        assert denied_access.status == 401, f"{label} my-access returned {denied_access.status}"
        error_of(denied_access)
        denied_sessions = call(site, cookie, "/api/my-sessions", user="alice", app=PLAIN)
        assert denied_sessions.status == 401, (
            f"{label} my-sessions returned {denied_sessions.status}"
        )
        error_of(denied_sessions)
        denied_revoke = call(
            site,
            cookie,
            "/api/my-sessions/sign-out-others",
            user="alice",
            app=PLAIN,
            method="POST",
            body={"confirm": True},
        )
        assert denied_revoke.status == 401, (
            f"{label} sign-out-others returned {denied_revoke.status}"
        )
        error_of(denied_revoke)

    access_ok(site, bob, "bob", PLAIN)
    bob_after = sessions_ok(site, bob, "bob", PLAIN)
    assert bob_after["other_active_sessions"] == 0

    relogin = login(site.client, keys["alice"])
    access_ok(site, relogin, "alice", PLAIN)
    again = sessions_ok(site, relogin, "alice", PLAIN)
    assert again["other_active_sessions"] == 1, (
        "re-login with the original key did not create a second alice session"
    )

    idle = revoke_ok(site, relogin, "alice", PLAIN, revoked=1)
    assert idle["revoked"] == 1
    zero = revoke_ok(site, relogin, "alice", PLAIN, revoked=0)
    assert zero["revoked"] == 0
    assert zero["other_active_sessions"] == 0
    leftover = sessions_ok(site, relogin, "alice", PLAIN)
    assert leftover["other_active_sessions"] == 0
    return relogin


def check_expired_excluded(site, keys: dict[str, str], current: str) -> str:
    other = login(site.client, keys["alice"])
    before = sessions_ok(site, current, "alice", PLAIN)
    assert before["other_active_sessions"] == 1
    expire_cookie(site.db, other)
    after = sessions_ok(site, current, "alice", PLAIN)
    assert after["other_active_sessions"] == 0, (
        f"expired session was counted: {after['other_active_sessions']}"
    )
    revoked = revoke_ok(site, current, "alice", PLAIN, revoked=0)
    assert revoked["revoked"] == 0
    expired = call(site, other, "/api/my-sessions", user="alice", app=PLAIN)
    assert expired.status == 401, f"expired other session returned {expired.status}"
    error_of(expired)
    return current


def check_audit_negatives(site, cookie: str, keys: dict[str, str]) -> None:
    missing = call(site, None, "/api/my-sessions", user="alice", app=PLAIN)
    assert missing.status == 401
    error_of(missing)

    refused_query = call(
        site, cookie, "/api/my-sessions?user=alice", user="alice", app=PLAIN
    )
    assert refused_query.status == 422
    error_of(refused_query)

    other = login(site.client, keys["alice"])
    before_events = event_count(site.db)
    before_sessions = session_count(site.db)
    for body in (
        {},
        [True],
        [False],
        True,
        "true",
        1,
        {"confirm": 1},
        {"confirm": False},
        {"confirm": True, "user": "alice"},
        {"confirm": "yes"},
    ):
        refused = call(
            site,
            cookie,
            "/api/my-sessions/sign-out-others",
            user="alice",
            app=PLAIN,
            method="POST",
            body=body,
        )
        assert refused.status == 422, f"invalid body {body!r} returned {refused.status}"
        assert error_of(refused) == "confirmation required"
    for raw_body in (
        b"{",
        b"null",
        b"",
        b'{"confirm":false,"confirm":true}',
        b'{"confirm":true,"confirm":true}',
    ):
        malformed = call(
            site,
            cookie,
            "/api/my-sessions/sign-out-others",
            user="alice",
            app=PLAIN,
            method="POST",
            raw_body=raw_body,
        )
        assert malformed.status == 422, f"malformed JSON {raw_body!r} returned {malformed.status}"
        assert error_of(malformed) == "confirmation required"
    get_with_body = call(
        site,
        cookie,
        "/api/my-sessions",
        user="alice",
        app=PLAIN,
        method="GET",
        raw_body=b'{"user":"bob"}',
    )
    assert get_with_body.status == 422, f"GET with body returned {get_with_body.status}"
    assert error_of(get_with_body) == "unexpected body"
    assert event_count(site.db) == before_events, "422 sign-out-others wrote audit rows"
    assert session_count(site.db) == before_sessions, "422 sign-out-others modified sessions"
    sessions_ok(site, other, "alice", PLAIN)
    revoke_ok(site, cookie, "alice", PLAIN, revoked=1)


def check_security(site, cookie: str, other_cookie: str, keys: dict[str, str]) -> None:
    user, app = "alice", PLAIN
    endpoints = (
        ("GET", "/api/my-sessions", None),
        ("POST", "/api/my-sessions/sign-out-others", {"confirm": True}),
    )

    for method, path, body in endpoints:
        missing_cookie = call(site, None, path, user=user, app=app, method=method, body=body)
        assert missing_cookie.status == 401, f"missing cookie {method} {path} -> {missing_cookie.status}"
        assert error_of(missing_cookie) == "sign in required"

        missing_scope = call(site, cookie, path, method=method, body=body)
        assert missing_scope.status == 400, f"missing scope {method} {path} -> {missing_scope.status}"
        assert error_of(missing_scope) == "scope required"

        for bad_scope in ("malformed", "alice/", "/plain", "alice/plain/extra", "ALICE/plain"):
            bad = call(
                site,
                cookie,
                path,
                extra={"X-Formalys-Scope": bad_scope},
                method=method,
                body=body,
            )
            assert bad.status == 400, f"malformed scope {bad_scope!r} {method} {path} -> {bad.status}"
            assert error_of(bad) == "invalid scope"

        wrong = call(
            site,
            cookie,
            path,
            extra=scope("other", "app"),
            method=method,
            body=body,
        )
        assert wrong.status == 412, f"wrong scope {method} {path} -> {wrong.status}"
        assert error_of(wrong) == "session changed"

        malformed_cookie = call(
            site,
            f"{COOKIE}=short",
            path,
            user=user,
            app=app,
            method=method,
            body=body,
        )
        assert malformed_cookie.status == 401, (
            f"malformed cookie {method} {path} -> {malformed_cookie.status}"
        )
        assert error_of(malformed_cookie) == "invalid session"

        duplicate_cookie = call(
            site,
            f"{cookie}; {other_cookie}",
            path,
            user=user,
            app=app,
            method=method,
            body=body,
        )
        assert duplicate_cookie.status == 401, (
            f"duplicate cookie {method} {path} -> {duplicate_cookie.status}"
        )
        assert error_of(duplicate_cookie) == "invalid session"

        dup_headers = [
            ("Host", site.client.host_header),
            ("Cookie", cookie),
            ("X-Formalys-Scope", f"{user}/{app}"),
            ("X-Formalys-Scope", f"{user}/{app}"),
        ]
        if method == "POST":
            dup_headers.extend(
                [
                    ("Origin", site.origin),
                    ("Content-Type", "application/json"),
                ]
            )
            payload = json.dumps(body, separators=(",", ":")).encode("utf-8")
        else:
            payload = b""
        duplicate_scope = raw_request(site, method, path, dup_headers, payload)
        assert duplicate_scope.status == 400, (
            f"duplicate scope {method} {path} -> {duplicate_scope.status}"
        )
        assert error_of(duplicate_scope) == "invalid scope"

        for query in ("?", "?user=alice", "?app=inventory"):
            refused = call(
                site,
                cookie,
                f"{path}{query}",
                user=user,
                app=app,
                method=method,
                body=body,
            )
            assert refused.status == 422, f"{method} {path}{query} returned {refused.status}"
            assert error_of(refused) == "invalid query"

    posted = call(
        site,
        cookie,
        "/api/my-sessions",
        user=user,
        app=app,
        method="POST",
        body={},
    )
    assert posted.status == 405, f"POST my-sessions returned {posted.status}"
    assert allow_header(posted) == "GET", f"POST my-sessions Allow was {allow_header(posted)!r}"

    gotten = call(
        site,
        cookie,
        "/api/my-sessions/sign-out-others",
        user=user,
        app=app,
        method="GET",
    )
    assert gotten.status == 405, f"GET sign-out-others returned {gotten.status}"
    assert allow_header(gotten) == "POST", f"GET sign-out-others Allow was {allow_header(gotten)!r}"

    missing_origin = call(
        site,
        cookie,
        "/api/my-sessions/sign-out-others",
        user=user,
        app=app,
        method="POST",
        body={"confirm": True},
        origin=None,
    )
    assert missing_origin.status == 403, f"missing Origin returned {missing_origin.status}"
    assert error_of(missing_origin) == "unexpected origin"

    wrong_origin = call(
        site,
        cookie,
        "/api/my-sessions/sign-out-others",
        user=user,
        app=app,
        method="POST",
        body={"confirm": True},
        origin="https://evil.test:8443",
    )
    assert wrong_origin.status == 403, f"wrong Origin returned {wrong_origin.status}"
    assert error_of(wrong_origin) == "unexpected origin"

    wrong_type = call(
        site,
        cookie,
        "/api/my-sessions/sign-out-others",
        user=user,
        app=app,
        method="POST",
        body={"confirm": True},
        content_type="text/plain",
    )
    assert wrong_type.status == 415, f"wrong Content-Type returned {wrong_type.status}"
    assert error_of(wrong_type) == "expected JSON"

    expire_cookie(site.db, other_cookie)
    expired = call(site, other_cookie, "/api/my-sessions", user="bob", app=PLAIN)
    assert expired.status == 401, f"expired cookie returned {expired.status}"
    assert error_of(expired) == "sign in required"

    logged_out = site.client.request("POST", "/api/logout", body={}, cookie=cookie)
    remember(logged_out.text())
    assert logged_out.status == 200, f"logout returned {logged_out.status}"
    revoked = call(site, cookie, "/api/my-sessions", user=user, app=app)
    assert revoked.status == 401, f"revoked cookie returned {revoked.status}"
    error_of(revoked)
    restored = login(site.client, keys["alice"])
    sessions_ok(site, restored, "alice", PLAIN)


def check_readonly_env(
    exe: str,
    root: Path,
    ca: Path,
    context,
    source_db: Path,
    keys: dict[str, str],
    env: str,
) -> None:
    host = f"mysessions{env.lower()}.test"
    instance = f"mysessions{env.lower()}"
    port = WEB["free_port"]()
    origin = WEB["origin_for"](host, port)
    cert, tls_key = WEB["write_server_cert"](ca.parent, ca, host)
    db = root / f"{env.lower()}.db"
    copy_db(source_db, db)
    clear_sessions(db)
    with sqlite3.connect(db) as conn:
        conn.execute(
            "UPDATE web_identity SET instance=?, env=?, origin=?",
            (instance, env, origin),
        )
        conn.commit()
    server = WEB["Server"](exe, db, instance, env, origin, cert, tls_key, host, port, context)
    server.start()
    site = type("EnvSite", (), {"client": server.client, "db": db, "origin": origin})()
    try:
        cookies = {user: login(server.client, keys[user]) for user, _role, _app in ROLE_USERS}
        check_roles(site, cookies, keys, env, instance)
    finally:
        server.stop()
        db.unlink(missing_ok=True)


def run(exe: str, root: Path) -> None:
    tls = root / "tls"
    tls.mkdir()
    ca = WEB["write_ca"](tls)
    context = WEB["ssl_context"](ca)
    site = PORTABLE["Instance"](exe, root, INSTANCE, HOST, ca, context)
    site.init()
    for user, role, app in ROLE_USERS:
        remember_secret(site.issue(user, role, app))
    remember_secret(site.issue("alice", "designer", PLAIN))
    remember_secret(site.issue("bob", "viewer", PLAIN))

    site.start()
    try:
        cookies = {user: login(site.client, site.keys[user]) for user, _role, _app in ROLE_USERS}
        grant_editor(site, cookies["plain-admin"], "plain-admin", PLAIN, "plain-editor")
        grant_editor(site, cookies["layered-admin"], "layered-admin", LAYERED, "layered-editor")

        check_roles(site, cookies, site.keys, "DEV", INSTANCE)

        site.publish(root, ASSET_V1)
        site.bind(LAYERED, CORE, 1)
        check_roles(site, cookies, site.keys, "DEV", INSTANCE)

        current = check_lifecycle(site, site.keys)
        current = check_expired_excluded(site, site.keys, current)
        bob_cookie = login(site.client, site.keys["bob"])
        check_audit_negatives(site, current, site.keys)
        check_security(site, current, bob_cookie, site.keys)

        source_keys = dict(site.keys)
        check_readonly_env(exe, root, ca, context, site.db, source_keys, "UAT")
        check_readonly_env(exe, root, ca, context, site.db, source_keys, "PROD")

        joined = "\n".join(BODIES)
        for secret in SECRETS:
            assert secret not in joined, "a my-sessions body leaked a credential or token"
        assert not HEX64_RE.search(joined), "a my-sessions body leaked a 64-hex secret"
    finally:
        site.stop()
        for leftover in root.glob("*.db"):
            leftover.unlink(missing_ok=True)
        shutil.rmtree(tls, ignore_errors=True)


def parse_executable(argv: list[str] | None = None) -> str:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--bin",
        dest="bin_path",
        type=lambda path: str(Path(path).resolve()),
        help="formalys-web binary",
    )
    parser.add_argument(
        "executable",
        nargs="?",
        type=lambda path: str(Path(path).resolve()),
        help="formalys-web binary (positional fallback)",
    )
    args = parser.parse_args(argv)
    executable = args.bin_path or args.executable
    if not executable:
        parser.error("formalys-web binary is required")
    if not Path(executable).is_file():
        die("formalys-web binary was not found")
    return executable


def main() -> None:
    if not __debug__:
        raise SystemExit("my-sessions-smoke: run without -O; its checks are assert statements")
    executable = parse_executable()
    with tempfile.TemporaryDirectory(prefix="formalys-my-sessions-") as work:
        run(executable, Path(work))
    print(
        "PASS my-sessions: DEV/UAT/PROD roles on unbound and bound apps, "
        "GET /api/my-access unchanged, multi-session revoke isolation, "
        "expired sessions excluded, idempotent revoke, 401/400/403/405/412/415/422, "
        "no-store, no secrets, GET/422 zero audit, sessions.revoke_others on 200"
    )


if __name__ == "__main__":
    try:
        main()
    except AssertionError as error:
        die(str(error) or "assertion failed", 1)
