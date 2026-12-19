#!/usr/bin/env python3
"""Local synthetic HTTPS smoke harness for the 0.15 App Admin viewer lifecycle.

Reuses scripts/web-smoke.py via runpy. Python stdlib + openssl.
Loopback TLS only. Temporary directory. Never logs credentials.
"""

from __future__ import annotations

import os
import runpy
import ssl
import sys
import tempfile
from pathlib import Path
from typing import Any
from urllib.parse import urlencode

WEB = runpy.run_path(str(Path(__file__).resolve().parent / "web-smoke.py"))

APP = "inventory"
OTHER_APP = "ledger"
CAP_APP = "capapp"
BAD_USERS = ("", "Bad", "../x", "a" * 49)


def die(msg: str, code: int = 2) -> None:
    WEB["die"](msg, code)


def expect(ok: bool, reason: str, failures: list[str]) -> None:
    WEB["expect"](ok, reason, failures)


def denied(resp: Any, allowed: set[int]) -> bool:
    return WEB["api_denied"](resp, allowed)


def json_of(resp: Any) -> Any:
    try:
        return resp.json()
    except Exception:
        return None


def error_text(resp: Any) -> str:
    body = json_of(resp)
    if isinstance(body, dict) and isinstance(body.get("error"), str):
        return str(body.get("error"))
    return ""


def scope(user: str, app: str) -> dict[str, str]:
    return {"X-Formalys-Scope": f"{user}/{app}"}


def login_ok(client: Any, key: str, failures: list[str], label: str) -> str:
    resp, cookie, _ = WEB["login"](client, key)
    expect(resp.status == 200 and bool(cookie), f"{label} login failed", failures)
    return cookie or ""


def login_denied(client: Any, key: str, failures: list[str], label: str) -> None:
    resp, cookie, _ = WEB["login"](client, key)
    expect(resp.status in {401, 403} and WEB["json_error"](resp), f"{label} still logged in", failures)
    expect(cookie in {None, ""}, f"{label} set a session cookie", failures)


def get_form(client: Any, cookie: str) -> dict[str, Any]:
    payload = json_of(client.request("GET", "/api/form", cookie=cookie, origin=None))
    return payload if isinstance(payload, dict) else {}


def list_records(client: Any, cookie: str) -> Any:
    return client.request("GET", "/api/records?" + urlencode({"page": "1"}), cookie=cookie, origin=None)


def manage(
    client: Any,
    cookie: str | None,
    user: str,
    app: str,
    body: dict[str, Any],
    origin: str | None | object = ...,
) -> Any:
    return client.request(
        "POST",
        "/api/members/manage",
        body=body,
        cookie=cookie,
        origin=origin,
        extra_headers=scope(user, app) if cookie else None,
    )


def members_list(client: Any, cookie: str) -> Any:
    return client.request("GET", "/api/members", cookie=cookie, origin=None)


def member_row(client: Any, cookie: str, user: str) -> dict[str, Any]:
    payload = json_of(members_list(client, cookie))
    rows = payload.get("members") if isinstance(payload, dict) else None
    if not isinstance(rows, list):
        return {}
    return next((row for row in rows if isinstance(row, dict) and row.get("user") == user), {})


def take_key(resp: Any, user: str, issued: list[str], failures: list[str], label: str) -> str:
    expect(resp.status == 200, f"{label} status was not 200", failures)
    body = json_of(resp)
    expect(isinstance(body, dict) and body.get("ok") is True, f"{label} ok was not true", failures)
    expect(isinstance(body, dict) and body.get("user") == user, f"{label} user mismatch", failures)
    key = body.get("key") if isinstance(body, dict) else None
    shaped = isinstance(key, str) and bool(WEB["KEY_RE"].fullmatch(key))
    expect(shaped, f"{label} key shape mismatch", failures)
    if shaped:
        issued.append(key)
        return key
    return ""


def refuse(
    resp: Any,
    status: int,
    message: str,
    failures: list[str],
    label: str,
) -> None:
    expect(denied(resp, {status}), f"{label} was not {status}", failures)
    expect(error_text(resp) == message, f"{label} error was {error_text(resp)!r}", failures)


def check_permissions(
    client: Any,
    cookie: str,
    user: str,
    can_write: bool,
    failures: list[str],
    label: str,
) -> None:
    form = get_form(client, cookie)
    expect(form.get("user") == user, f"{label} form user mismatch", failures)
    expect(form.get("app") == APP, f"{label} form app mismatch", failures)
    expect(form.get("can_write") is can_write, f"{label} can_write mismatch", failures)
    listed = list_records(client, cookie)
    expect(listed.status == 200, f"{label} GET /api/records failed", failures)
    payload = json_of(listed) or {}
    expect(payload.get("can_write") is can_write, f"{label} records can_write mismatch", failures)
    revision = int(form.get("revision") or 1)
    created = client.request(
        "POST",
        "/api/records",
        body={"op": "create", "revision": revision, "values": [f"{user}-row"]},
        cookie=cookie,
        extra_headers=scope(user, APP),
    )
    if can_write:
        expect(created.status == 200, f"{label} record create failed", failures)
    else:
        expect(denied(created, {403}), f"{label} record create was not 403", failures)


def check_create_and_login(
    client: Any,
    admin: str,
    issued: list[str],
    failures: list[str],
) -> tuple[str, str, str, str]:
    listed = members_list(client, admin)
    expect(listed.status == 200, "GET /api/members failed", failures)
    payload = json_of(listed) or {}
    expect(payload.get("manageable") is True, "DEV members manageable was not true", failures)

    jane_key = take_key(
        manage(client, admin, "dana", APP, {"op": "create", "user": "jane", "editor": False}),
        "jane",
        issued,
        failures,
        "create jane",
    )
    erin_key = take_key(
        manage(client, admin, "dana", APP, {"op": "create", "user": "erin", "editor": True}),
        "erin",
        issued,
        failures,
        "create erin",
    )
    jane_row = member_row(client, admin, "jane")
    erin_row = member_row(client, admin, "erin")
    expect(jane_row.get("role") == "viewer" and jane_row.get("editor") is False, "jane member row mismatch", failures)
    expect(erin_row.get("role") == "viewer" and erin_row.get("editor") is True, "erin member row mismatch", failures)

    jane = login_ok(client, jane_key, failures, "jane")
    erin = login_ok(client, erin_key, failures, "erin")
    check_permissions(client, jane, "jane", False, failures, "jane")
    check_permissions(client, erin, "erin", True, failures, "erin")
    return jane_key, erin_key, jane, erin


def check_duplicates(client: Any, admin: str, failures: list[str]) -> None:
    same = manage(client, admin, "dana", APP, {"op": "create", "user": "jane", "editor": False})
    refuse(same, 409, "user name is not available", failures, "duplicate same-app create")
    existing = manage(client, admin, "dana", APP, {"op": "create", "user": "bob", "editor": True})
    refuse(existing, 409, "user name is not available", failures, "duplicate existing viewer create")
    cross = manage(client, admin, "dana", APP, {"op": "create", "user": "carol", "editor": False})
    refuse(cross, 409, "user name is not available", failures, "duplicate cross-app create")
    foreign_viewer = manage(client, admin, "dana", APP, {"op": "create", "user": "frank", "editor": False})
    refuse(foreign_viewer, 409, "user name is not available", failures, "duplicate foreign viewer create")
    still = member_row(client, admin, "jane")
    expect(still.get("role") == "viewer", "duplicate create removed jane", failures)


def check_rotate(
    client: Any,
    admin: str,
    jane_key: str,
    jane_cookie: str,
    issued: list[str],
    failures: list[str],
) -> tuple[str, str]:
    rotated = manage(client, admin, "dana", APP, {"op": "rotate", "user": "jane"})
    new_key = take_key(rotated, "jane", issued, failures, "rotate jane")
    expect(bool(new_key) and new_key != jane_key, "rotate returned the previous key", failures)
    stale = client.request("GET", "/api/form", cookie=jane_cookie, origin=None)
    expect(denied(stale, {401}), "jane session survived key rotation", failures)
    login_denied(client, jane_key, failures, "rotated jane key")
    cookie = login_ok(client, new_key, failures, "rotated jane")
    check_permissions(client, cookie, "jane", False, failures, "rotated jane")
    return new_key, cookie


def check_remove(
    client: Any,
    admin: str,
    jane_key: str,
    jane_cookie: str,
    issued: list[str],
    failures: list[str],
) -> str:
    removed = manage(client, admin, "dana", APP, {"op": "remove", "user": "jane"})
    expect(removed.status == 200, "remove jane status was not 200", failures)
    body = json_of(removed) or {}
    expect(body.get("ok") is True and body.get("user") == "jane", "remove jane reply mismatch", failures)
    expect("key" not in body, "remove jane reply included a key", failures)
    stale = client.request("GET", "/api/form", cookie=jane_cookie, origin=None)
    expect(denied(stale, {401}), "jane session survived remove", failures)
    login_denied(client, jane_key, failures, "removed jane key")
    expect(member_row(client, admin, "jane") == {}, "removed jane still listed", failures)

    again_key = take_key(
        manage(client, admin, "dana", APP, {"op": "create", "user": "jane", "editor": False}),
        "jane",
        issued,
        failures,
        "recreate jane",
    )
    cookie = login_ok(client, again_key, failures, "recreated jane")
    check_permissions(client, cookie, "jane", False, failures, "recreated jane")
    return again_key


def check_forbidden_targets(client: Any, admin: str, failures: list[str]) -> None:
    cases = [
        ({"op": "create", "user": "dana", "editor": False}, "create self"),
        ({"op": "rotate", "user": "dana"}, "rotate self"),
        ({"op": "remove", "user": "dana"}, "remove self"),
        ({"op": "rotate", "user": "alice"}, "rotate designer"),
        ({"op": "remove", "user": "alice"}, "remove designer"),
        ({"op": "rotate", "user": "gina"}, "rotate app-admin"),
        ({"op": "remove", "user": "gina"}, "remove app-admin"),
        ({"op": "rotate", "user": "carol"}, "rotate foreign designer"),
        ({"op": "remove", "user": "carol"}, "remove foreign designer"),
        ({"op": "rotate", "user": "frank"}, "rotate foreign viewer"),
        ({"op": "remove", "user": "frank"}, "remove foreign viewer"),
    ]
    for body, label in cases:
        refuse(manage(client, admin, "dana", APP, body), 403, "permission denied", failures, label)
    expect(member_row(client, admin, "alice").get("role") == "designer", "designer row changed after refused manage", failures)
    expect(member_row(client, admin, "gina").get("role") == "app-admin", "app-admin row changed after refused manage", failures)
    expect(member_row(client, admin, "erin").get("role") == "viewer", "erin disappeared after refused manage", failures)


def check_non_admin(
    client: Any,
    cookies: dict[str, str],
    failures: list[str],
) -> None:
    callers = (
        ("alice", "designer", APP),
        ("bob", "viewer", APP),
        ("erin", "editor-viewer", APP),
        ("carol", "ledger designer", OTHER_APP),
    )
    body = {"op": "create", "user": "nina", "editor": False}
    for user, label, app in callers:
        cookie = cookies[user]
        refuse(manage(client, cookie, user, app, body), 403, "permission denied", failures, f"{label} create")
        refuse(
            manage(client, cookie, user, app, {"op": "rotate", "user": "erin"}),
            403,
            "permission denied",
            failures,
            f"{label} rotate",
        )
        refuse(
            manage(client, cookie, user, app, {"op": "remove", "user": "erin"}),
            403,
            "permission denied",
            failures,
            f"{label} remove",
        )


def check_validation(client: Any, admin: str, failures: list[str]) -> None:
    for user in BAD_USERS:
        refuse(
            manage(client, admin, "dana", APP, {"op": "create", "user": user, "editor": False}),
            422,
            "invalid user identifier",
            failures,
            f"create bad user {user!r}",
        )
        refuse(
            manage(client, admin, "dana", APP, {"op": "rotate", "user": user}),
            422,
            "invalid user identifier",
            failures,
            f"rotate bad user {user!r}",
        )
        refuse(
            manage(client, admin, "dana", APP, {"op": "remove", "user": user}),
            422,
            "invalid user identifier",
            failures,
            f"remove bad user {user!r}",
        )
    unknown = manage(client, admin, "dana", APP, {"op": "rename", "user": "erin"})
    refuse(unknown, 422, "invalid member management request", failures, "unknown op")
    extra = manage(client, admin, "dana", APP, {"op": "create", "user": "nina", "editor": False, "extra": 1})
    refuse(extra, 422, "invalid member management request", failures, "extra create field")
    missing = manage(client, admin, "dana", APP, {"op": "create", "user": "nina"})
    refuse(missing, 422, "invalid member management request", failures, "missing editor flag")
    bare = client.request("POST", "/api/members/manage", body={"op": "create", "user": "nina", "editor": False})
    expect(denied(bare, {401}), "unauthenticated manage was not 401", failures)


def check_cap(
    cli: Any,
    root: Path,
    tls: Path,
    context: ssl.SSLContext,
    exe: str,
    servers: list[Any],
    issued: list[str],
    failures: list[str],
) -> None:
    host = "cap.test"
    port = WEB["free_port"]()
    origin = WEB["origin_for"](host, port)
    db = root / "cap.db"
    cert, key = WEB["write_server_cert"](tls, tls / "ca.pem", host)
    cli.init(db, "cap", "DEV", origin)
    designer_key = cli.issue(db, "cap", "DEV", origin, "caplead", "designer", CAP_APP)
    admin_key = cli.issue(db, "cap", "DEV", origin, "capboss", "app-admin", CAP_APP)
    issued.extend([designer_key, admin_key])
    server = WEB["Server"](exe, db, "cap", "DEV", origin, cert, key, host, port, context)
    servers.append(server)
    server.start()
    admin = login_ok(server.client, admin_key, failures, "cap admin")
    for n in range(48):
        name = f"cap{n:02d}"
        take_key(
            manage(server.client, admin, "capboss", CAP_APP, {"op": "create", "user": name, "editor": False}),
            name,
            issued,
            failures,
            f"cap create {name}",
        )
    listed = json_of(members_list(server.client, admin)) or {}
    members = listed.get("members") if isinstance(listed, dict) else None
    expect(isinstance(members, list) and len(members) == 50, "cap app did not hold 50 principals", failures)
    overflow = manage(server.client, admin, "capboss", CAP_APP, {"op": "create", "user": "capover", "editor": False})
    refuse(overflow, 409, "too many app members", failures, "51st principal create")
    expect(member_row(server.client, admin, "capover") == {}, "overflow create inserted a principal", failures)


def check_readonly_env(
    cli: Any,
    root: Path,
    tls: Path,
    context: ssl.SSLContext,
    exe: str,
    env: str,
    host: str,
    instance: str,
    servers: list[Any],
    issued: list[str],
    failures: list[str],
) -> None:
    port = WEB["free_port"]()
    origin = WEB["origin_for"](host, port)
    db = root / f"{instance}.db"
    cert, key = WEB["write_server_cert"](tls, tls / "ca.pem", host)
    cli.init(db, instance, env, origin)
    designer_user = f"{env.lower()}lead"
    admin_user = f"{env.lower()}boss"
    viewer_user = f"{env.lower()}view"
    designer_key = cli.issue(db, instance, env, origin, designer_user, "designer", APP)
    admin_key = cli.issue(db, instance, env, origin, admin_user, "app-admin", APP)
    viewer_key = cli.issue(db, instance, env, origin, viewer_user, "viewer", APP)
    issued.extend([designer_key, admin_key, viewer_key])
    server = WEB["Server"](exe, db, instance, env, origin, cert, key, host, port, context)
    servers.append(server)
    server.start()
    admin = login_ok(server.client, admin_key, failures, f"{env} app-admin")
    listed = members_list(server.client, admin)
    expect(listed.status == 200, f"{env} GET /api/members failed", failures)
    expect((json_of(listed) or {}).get("manageable") is False, f"{env} members manageable was not false", failures)
    refuse(
        manage(server.client, admin, admin_user, APP, {"op": "create", "user": "nina", "editor": False}),
        403,
        "permission denied",
        failures,
        f"{env} app-admin create",
    )
    refuse(
        manage(server.client, admin, admin_user, APP, {"op": "rotate", "user": viewer_user}),
        403,
        "permission denied",
        failures,
        f"{env} app-admin rotate",
    )
    refuse(
        manage(server.client, admin, admin_user, APP, {"op": "remove", "user": viewer_user}),
        403,
        "permission denied",
        failures,
        f"{env} app-admin remove",
    )
    viewer = login_ok(server.client, viewer_key, failures, f"{env} viewer")
    still = client_form_user(server.client, viewer)
    expect(still == viewer_user, f"{env} viewer session failed after refused manage", failures)


def client_form_user(client: Any, cookie: str) -> str:
    return str(get_form(client, cookie).get("user") or "")


def audit_raw(client: Any, cookie: str, failures: list[str], label: str) -> tuple[Any, bytes]:
    audit = client.request("GET", "/api/audit", cookie=cookie, origin=None)
    expect(audit.status == 200, f"{label} GET /api/audit failed", failures)
    raw = audit.body if isinstance(getattr(audit, "body", None), (bytes, bytearray)) else b""
    return audit, bytes(raw)


def check_audit_keys(raw: bytes, issued: list[str], failures: list[str], label: str) -> None:
    for key in issued:
        expect(key.encode("ascii") not in raw, f"{label} leaked an issued key", failures)


def check_audit(client: Any, cookie: str, issued: list[str], failures: list[str]) -> None:
    audit, raw = audit_raw(client, cookie, failures, "lifecycle")
    expect(b"member.create" in raw, "audit missing member.create", failures)
    expect(b"member.rotate_key" in raw, "audit missing member.rotate_key", failures)
    expect(b"member.remove" in raw, "audit missing member.remove", failures)
    payload = json_of(audit)
    events = payload.get("events") if isinstance(payload, dict) else None
    expect(isinstance(events, list), "audit events missing", failures)
    events = events if isinstance(events, list) else []
    creates = [event for event in events if isinstance(event, dict) and event.get("action") == "member.create"]
    rotates = [event for event in events if isinstance(event, dict) and event.get("action") == "member.rotate_key"]
    removes = [event for event in events if isinstance(event, dict) and event.get("action") == "member.remove"]
    expect(any(event.get("ok") is True and event.get("target") == "jane" for event in creates), "audit missing successful member.create", failures)
    expect(any(event.get("ok") is True and event.get("target") == "jane" for event in rotates), "audit missing successful member.rotate_key", failures)
    expect(any(event.get("ok") is True and event.get("target") == "jane" for event in removes), "audit missing successful member.remove", failures)
    check_audit_keys(raw, issued, failures, "lifecycle audit")


def check_audit_after_refusals(client: Any, cookie: str, issued: list[str], failures: list[str]) -> None:
    _, raw = audit_raw(client, cookie, failures, "final")
    check_audit_keys(raw, issued, failures, "final audit")


def run_suite(exe: str) -> list[str]:
    failures: list[str] = []
    servers: list[Any] = []
    issued: list[str] = []
    with tempfile.TemporaryDirectory(prefix="formalys-members-smoke-") as tmp:
        root = Path(tmp)
        tls = root / "tls"
        tls.mkdir()
        ca_pem = WEB["write_ca"](tls)
        context = WEB["ssl_context"](ca_pem)
        cli = WEB["Cli"](exe)
        host, port = "members.test", WEB["free_port"]()
        origin = WEB["origin_for"](host, port)
        cert, key = WEB["write_server_cert"](tls, ca_pem, host)
        db = root / "members.db"
        if db.exists():
            die("refusing existing database path")
        cli.init(db, "members", "DEV", origin)
        keys = {
            "alice": cli.issue(db, "members", "DEV", origin, "alice", "designer", APP),
            "bob": cli.issue(db, "members", "DEV", origin, "bob", "viewer", APP),
            "dana": cli.issue(db, "members", "DEV", origin, "dana", "app-admin", APP),
            "gina": cli.issue(db, "members", "DEV", origin, "gina", "app-admin", APP),
            "carol": cli.issue(db, "members", "DEV", origin, "carol", "designer", OTHER_APP),
            "frank": cli.issue(db, "members", "DEV", origin, "frank", "viewer", OTHER_APP),
        }
        issued.extend(keys.values())
        server = WEB["Server"](exe, db, "members", "DEV", origin, cert, key, host, port, context)
        servers.append(server)
        try:
            server.start()
            client = server.client
            cookies = {name: login_ok(client, issued_key, failures, name) for name, issued_key in keys.items()}
            admin = cookies["dana"]
            jane_key, _erin_key, jane_cookie, _erin_cookie = check_create_and_login(client, admin, issued, failures)
            cookies["erin"] = login_ok(client, _erin_key, failures, "erin manage caller")
            check_duplicates(client, admin, failures)
            jane_key, jane_cookie = check_rotate(client, admin, jane_key, jane_cookie, issued, failures)
            check_remove(client, admin, jane_key, jane_cookie, issued, failures)
            check_audit(client, admin, issued, failures)
            check_forbidden_targets(client, admin, failures)
            check_non_admin(client, cookies, failures)
            check_validation(client, admin, failures)
            check_cap(cli, root, tls, context, exe, servers, issued, failures)
            check_readonly_env(cli, root, tls, context, exe, "UAT", "uat.test", "uatmembers", servers, issued, failures)
            check_readonly_env(cli, root, tls, context, exe, "PROD", "prod.test", "prodmembers", servers, issued, failures)
            check_audit_after_refusals(client, admin, issued, failures)
        finally:
            for item in reversed(servers):
                item.stop()
    return failures


def main(argv: list[str]) -> int:
    if len(argv) != 2 or argv[1] in {"-h", "--help"}:
        print("usage: members-smoke.py EXECUTABLE", file=sys.stderr)
        print("local synthetic HTTPS member lifecycle smoke; tempdir; loopback; no live targets", file=sys.stderr)
        return 2 if len(argv) != 2 else 0
    exe = os.path.abspath(argv[1])
    if not os.path.isfile(exe) or not os.access(exe, os.X_OK):
        die(f"executable not found or not executable: {exe}")
    if not WEB["shutil_which_openssl"]():
        die("openssl is required")

    print("formalys local synthetic members smoke")
    print("scope: local tempdir loopback only; custom CA; no live targets")
    print(f"executable: {exe}")
    failures = run_suite(exe)
    if failures:
        print("summary: fail")
        for reason in failures:
            print(f"  check: {WEB['redact'](reason)}")
        return 1
    print("summary: pass")
    print("checks: create login rotate remove 409 403 422 cap,")
    print("        UAT PROD audit-without-keys")
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv))
