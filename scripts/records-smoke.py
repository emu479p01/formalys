#!/usr/bin/env python3
"""Local synthetic HTTPS smoke harness for docs/records.md.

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

FORM_FIELDS = [
    {"label": "Item", "kind": "text", "required": True},
    {"label": "Qty", "kind": "number", "required": False},
    {"label": "Due", "kind": "date", "required": False},
    {"label": "Done", "kind": "checkbox", "required": True},
]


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


def values(item: str, qty: Any = None, due: Any = None, done: bool = True) -> list[Any]:
    return [item, qty, due, done]


def scope(user: str, app: str) -> dict[str, str]:
    return {"X-Formalys-Scope": f"{user}/{app}"}


def get_form(client: Any, cookie: str) -> dict[str, Any]:
    payload = json_of(client.request("GET", "/api/form", cookie=cookie, origin=None))
    return payload if isinstance(payload, dict) else {}


def list_records(client: Any, cookie: str, page: int = 1, q: str | None = None) -> Any:
    query = {"page": str(page)}
    if q is not None:
        query["q"] = q
    return client.request("GET", "/api/records?" + urlencode(query), cookie=cookie, origin=None)


def mutate(client: Any, cookie: str, user: str, app: str, body: dict[str, Any]) -> Any:
    return client.request("POST", "/api/records", body=body, cookie=cookie, extra_headers=scope(user, app))


def members_get(client: Any, cookie: str) -> Any:
    return client.request("GET", "/api/members", cookie=cookie, origin=None)


def members_set(client: Any, cookie: str, user: str, app: str, target: str, editor: bool) -> Any:
    return client.request(
        "POST",
        "/api/members",
        body={"user": target, "editor": editor},
        cookie=cookie,
        extra_headers=scope(user, app),
    )


def login_ok(client: Any, key: str, failures: list[str], label: str) -> str:
    resp, cookie, _ = WEB["login"](client, key)
    expect(resp.status == 200 and bool(cookie), f"{label} login failed", failures)
    return cookie or ""


def check_session_denial(client: Any, designer_cookie: str, failures: list[str]) -> None:
    bare = client.request("GET", "/api/records?page=1", origin=None)
    expect(denied(bare, {401}), "GET /api/records without session was not 401", failures)
    bare_post = client.request("POST", "/api/records", body={"op": "create", "revision": 1, "values": ["x"]})
    expect(denied(bare_post, {401}), "POST /api/records without session was not 401", failures)
    no_origin = client.request(
        "POST",
        "/api/records",
        body={"op": "create", "revision": 1, "values": ["x"]},
        cookie=designer_cookie,
        origin=None,
    )
    expect(denied(no_origin, {400, 401, 403}), "POST /api/records without Origin was not denied", failures)
    mismatch = client.request(
        "GET",
        "/api/records?page=1",
        cookie=designer_cookie,
        origin=None,
        extra_headers=scope("bob", "inventory"),
    )
    expect(denied(mismatch, {412}), "records GET with mismatched scope was not 412", failures)


def check_form_flags(client: Any, cookie: str, user: str, can_write: bool, is_admin: bool, failures: list[str]) -> dict[str, Any]:
    form = get_form(client, cookie)
    expect(form.get("user") == user, f"{user} form user mismatch", failures)
    expect(form.get("can_write") is can_write, f"{user} can_write mismatch", failures)
    expect(form.get("is_admin") is is_admin, f"{user} is_admin mismatch", failures)
    return form


def check_viewer_admin_denial(
    client: Any,
    viewer_cookie: str,
    admin_cookie: str,
    designer_cookie: str,
    revision: int,
    failures: list[str],
) -> None:
    listed = list_records(client, viewer_cookie)
    expect(listed.status == 200, "viewer GET /api/records failed", failures)
    payload = json_of(listed) or {}
    expect(payload.get("can_write") is False, "viewer records can_write was not false", failures)
    create = mutate(client, viewer_cookie, "bob", "inventory", {"op": "create", "revision": revision, "values": ["viewer"]})
    expect(denied(create, {403}), "viewer record create was not 403", failures)
    admin_list = list_records(client, admin_cookie)
    expect(admin_list.status == 200, "admin GET /api/records failed", failures)
    admin_create = mutate(
        client, admin_cookie, "dana", "inventory", {"op": "create", "revision": revision, "values": ["admin"]}
    )
    expect(denied(admin_create, {403}), "admin record create was not 403", failures)
    form = get_form(client, admin_cookie)
    save = client.request(
        "POST",
        "/api/form",
        body=WEB["form_payload"](int(form.get("revision", revision)), str(form.get("title", "Inventory")), list(form.get("fields") or [])),
        cookie=admin_cookie,
        extra_headers=scope("dana", "inventory"),
    )
    expect(denied(save, {403}), "admin form save was not 403", failures)
    expect(denied(members_get(client, viewer_cookie), {403}), "viewer GET /api/members was not 403", failures)
    expect(denied(members_get(client, designer_cookie), {403}), "designer GET /api/members was not 403", failures)
    members = members_get(client, admin_cookie)
    expect(members.status == 200, "admin GET /api/members failed", failures)
    body = json_of(members) or {}
    rows = body.get("members")
    expect(isinstance(rows, list), "members list missing", failures)
    if isinstance(rows, list):
        bob = next((row for row in rows if isinstance(row, dict) and row.get("user") == "bob"), None)
        expect(bool(bob) and bob.get("role") == "viewer" and bob.get("editor") is False, "bob member row mismatch", failures)


def save_typed_form(client: Any, cookie: str, failures: list[str]) -> dict[str, Any]:
    form = get_form(client, cookie)
    saved = client.request(
        "POST",
        "/api/form",
        body=WEB["form_payload"](int(form.get("revision", 1)), "Inventory records", FORM_FIELDS),
        cookie=cookie,
        extra_headers=scope("alice", "inventory"),
    )
    expect(saved.status == 200, "designer typed form save failed", failures)
    payload = json_of(saved) or {}
    expect(WEB["fields_match"](payload.get("fields"), FORM_FIELDS), "typed form fields mismatch", failures)
    return payload or form


def check_crud(client: Any, cookie: str, revision: int, failures: list[str]) -> dict[str, Any]:
    created = mutate(client, cookie, "alice", "inventory", {"op": "create", "revision": revision, "values": values("Alpha")})
    expect(created.status == 200, "record create failed", failures)
    body = json_of(created) or {}
    expect(body.get("ok") is True and isinstance(body.get("id"), int) and body.get("version") == 1, "create reply mismatch", failures)
    rec_id = int(body.get("id") or 0)
    listed = json_of(list_records(client, cookie)) or {}
    rows = listed.get("records") if isinstance(listed, dict) else None
    expect(isinstance(rows, list) and any(isinstance(r, dict) and r.get("id") == rec_id for r in rows), "created record missing from list", failures)
    expect(listed.get("revision") == revision and listed.get("can_write") is True, "list revision/can_write mismatch", failures)
    updated = mutate(
        client,
        cookie,
        "alice",
        "inventory",
        {"op": "update", "id": rec_id, "version": 1, "revision": revision, "values": values("Alpha-2", 3, "2026-12-19", True)},
    )
    expect(updated.status == 200, "record update failed", failures)
    up = json_of(updated) or {}
    expect(up.get("ok") is True and up.get("id") == rec_id and up.get("version") == 2, "update reply mismatch", failures)
    after = json_of(list_records(client, cookie)) or {}
    match = next((r for r in (after.get("records") or []) if isinstance(r, dict) and r.get("id") == rec_id), {})
    expect(match.get("version") == 2 and match.get("values") == values("Alpha-2", 3, "2026-12-19", True), "updated values mismatch", failures)
    return {"id": rec_id, "version": 2, "revision": revision}


def check_invalid(client: Any, cookie: str, revision: int, rec: dict[str, Any], failures: list[str]) -> None:
    cases = [
        ({"op": "create", "revision": revision, "values": values("")}, "blank required text"),
        ({"op": "create", "revision": revision, "values": values("x" * 501)}, "text over 500"),
        ({"op": "create", "revision": revision, "values": values("bad\nitem")}, "text with control"),
        ({"op": "create", "revision": revision, "values": values("n", "3")}, "number as string"),
        ({"op": "create", "revision": revision, "values": values("d", None, "2026-02-30")}, "invalid date"),
        ({"op": "create", "revision": revision, "values": values("c", None, None, False)}, "required checkbox false"),
        ({"op": "create", "revision": revision, "values": ["only-one"]}, "wrong value count"),
        ({"op": "create", "revision": revision, "values": values("ok"), "app": "ledger"}, "client app field"),
        ({"op": "create", "revision": revision, "values": values("ok"), "user": "bob"}, "client actor field"),
        ({"op": "update", "id": rec["id"], "version": rec["version"], "revision": revision, "values": values("  ")}, "blank update"),
    ]
    for body, label in cases:
        resp = mutate(client, cookie, "alice", "inventory", body)
        expect(denied(resp, {400, 422}), f"invalid {label} was not rejected", failures)
    extra = mutate(client, cookie, "alice", "inventory", {"op": "create", "revision": revision, "values": values("ok"), "extra": 1})
    expect(denied(extra, {400, 422}), "unknown create key was not rejected", failures)


def check_conflict(client: Any, cookie: str, rec: dict[str, Any], failures: list[str]) -> None:
    stale_form = mutate(
        client, cookie, "alice", "inventory", {"op": "create", "revision": rec["revision"] - 1, "values": values("stale-form")}
    )
    expect(denied(stale_form, {409}), "stale form revision was not 409", failures)
    stale_row = mutate(
        client,
        cookie,
        "alice",
        "inventory",
        {"op": "update", "id": rec["id"], "version": 1, "revision": rec["revision"], "values": values("stale-row")},
    )
    expect(denied(stale_row, {409}), "stale row version was not 409", failures)
    missing = mutate(
        client,
        cookie,
        "alice",
        "inventory",
        {"op": "update", "id": 9_999_999, "version": 1, "revision": rec["revision"], "values": values("missing")},
    )
    expect(denied(missing, {404}), "missing row update was not 404", failures)


def check_search_pagination(client: Any, cookie: str, revision: int, failures: list[str]) -> None:
    for name in ("alphabet", "100%", "1000"):
        resp = mutate(client, cookie, "alice", "inventory", {"op": "create", "revision": revision, "values": values(name)})
        expect(resp.status == 200, f"search fixture {name} create failed", failures)
    found = json_of(list_records(client, cookie, q="alph")) or {}
    names = [row.get("values", [None])[0] for row in (found.get("records") or []) if isinstance(row, dict)]
    expect("Alpha-2" in names and "alphabet" in names, "substring search missed expected rows", failures)
    literal = json_of(list_records(client, cookie, q="100%")) or {}
    lit_names = [row.get("values", [None])[0] for row in (literal.get("records") or []) if isinstance(row, dict)]
    expect(set(lit_names) == {"100%"}, "search was not a literal substring", failures)
    too_long = list_records(client, cookie, q="q" * 101)
    expect(denied(too_long, {400, 422}), "search over 100 characters was not denied", failures)
    listed = json_of(list_records(client, cookie)) or {}
    total = int(listed.get("total") or 0)
    created = 0
    while total < 21 and created < 30:
        created += 1
        resp = mutate(client, cookie, "alice", "inventory", {"op": "create", "revision": revision, "values": values(f"page-{created}")})
        expect(resp.status == 200, "pagination fixture create failed", failures)
        listed = json_of(list_records(client, cookie)) or {}
        total = int(listed.get("total") or 0)
    expect(total >= 21, "could not create enough rows for pagination", failures)
    page1 = json_of(list_records(client, cookie, page=1)) or {}
    page2 = json_of(list_records(client, cookie, page=2)) or {}
    rows1 = page1.get("records") or []
    rows2 = page2.get("records") or []
    expect(page1.get("page") == 1 and len(rows1) == 20, "page 1 size mismatch", failures)
    expect(page2.get("page") == 2 and len(rows2) == max(total - 20, 0), "page 2 size mismatch", failures)
    ids = [row.get("id") for row in rows1 + rows2 if isinstance(row, dict)]
    expect(ids == sorted(ids, reverse=True), "records were not newest ID first", failures)
    expect(page1.get("total") == total and page2.get("total") == total, "pagination total mismatch", failures)


def check_delete(client: Any, cookie: str, rec: dict[str, Any], failures: list[str]) -> None:
    deleted = mutate(
        client,
        cookie,
        "alice",
        "inventory",
        {"op": "delete", "id": rec["id"], "version": rec["version"], "revision": rec["revision"]},
    )
    expect(deleted.status == 200, "record delete failed", failures)
    body = json_of(deleted) or {}
    expect(body.get("ok") is True and body.get("id") == rec["id"], "delete reply mismatch", failures)
    listed = json_of(list_records(client, cookie, q="Alpha-2")) or {}
    ids = [row.get("id") for row in (listed.get("records") or []) if isinstance(row, dict)]
    expect(rec["id"] not in ids, "deleted record still listed", failures)
    again = mutate(
        client,
        cookie,
        "alice",
        "inventory",
        {"op": "delete", "id": rec["id"], "version": rec["version"], "revision": rec["revision"]},
    )
    expect(denied(again, {404}), "second delete was not 404", failures)


def check_isolation(
    demo: Any,
    other: Any,
    alice_cookie: str,
    carol_cookie: str,
    erin_cookie: str,
    rec_id: int,
    revision: int,
    failures: list[str],
) -> None:
    carol_list = json_of(list_records(demo, carol_cookie)) or {}
    carol_ids = [row.get("id") for row in (carol_list.get("records") or []) if isinstance(row, dict)]
    expect(rec_id not in carol_ids, "ledger list included inventory record", failures)
    foreign = mutate(
        demo,
        carol_cookie,
        "carol",
        "ledger",
        {"op": "update", "id": rec_id, "version": 1, "revision": 1, "values": ["stolen"]},
    )
    expect(denied(foreign, {404}), "foreign app row was not 404", failures)
    other_list = json_of(list_records(other, erin_cookie)) or {}
    other_ids = [row.get("id") for row in (other_list.get("records") or []) if isinstance(row, dict)]
    expect(rec_id not in other_ids, "other instance listed demo record", failures)
    cross = other.request("GET", "/api/records?page=1", cookie=alice_cookie, origin=None)
    expect(denied(cross, {401}), "demo session was accepted by the other instance", failures)
    created = mutate(other, erin_cookie, "erin", "inventory", {"op": "create", "revision": 1, "values": ["other-only"]})
    expect(created.status == 200, "other instance create failed", failures)


def check_field_lock(client: Any, cookie: str, failures: list[str]) -> int:
    form = get_form(client, cookie)
    revision = int(form.get("revision", 1))
    locked = client.request(
        "POST",
        "/api/form",
        body=WEB["form_payload"](
            revision,
            str(form.get("title", "Inventory records")),
            # Removing a field stays incompatible in 0.16 while rows exist.
            FORM_FIELDS[:-1],
        ),
        cookie=cookie,
        extra_headers=scope("alice", "inventory"),
    )
    expect(denied(locked, {409}), "incompatible form change with rows was not 409", failures)
    titled = client.request(
        "POST",
        "/api/form",
        body=WEB["form_payload"](revision, "Inventory locked", list(form.get("fields") or FORM_FIELDS)),
        cookie=cookie,
        extra_headers=scope("alice", "inventory"),
    )
    expect(titled.status == 200, "title edit with rows failed", failures)
    payload = json_of(titled) or {}
    expect(payload.get("title") == "Inventory locked", "title edit did not persist", failures)
    expect(payload.get("fields") == (form.get("fields") or FORM_FIELDS), "title edit changed fields", failures)
    return int(payload.get("revision", revision + 1))


def check_grant_revoke(
    cli: Any,
    db: Path,
    origin: str,
    client: Any,
    admin_cookie: str,
    viewer_key: str,
    revision: int,
    failures: list[str],
) -> str:
    grant_self = members_set(client, admin_cookie, "dana", "inventory", "dana", True)
    expect(denied(grant_self, {400, 403, 404, 422}), "admin self grant was not denied", failures)
    grant_designer = members_set(client, admin_cookie, "dana", "inventory", "alice", True)
    expect(denied(grant_designer, {400, 403, 404, 422}), "grant to designer was not denied", failures)
    grant_foreign = members_set(client, admin_cookie, "dana", "inventory", "carol", True)
    expect(denied(grant_foreign, {400, 403, 404, 422}), "grant to foreign user was not denied", failures)
    granted = members_set(client, admin_cookie, "dana", "inventory", "bob", True)
    expect(granted.status == 200 and (json_of(granted) or {}).get("ok") is True, "editor grant failed", failures)
    viewer_cookie = login_ok(client, viewer_key, failures, "granted viewer")
    check_form_flags(client, viewer_cookie, "bob", True, False, failures)
    created = mutate(client, viewer_cookie, "bob", "inventory", {"op": "create", "revision": revision, "values": values("bob-row")})
    expect(created.status == 200, "granted viewer create failed", failures)
    revoked = members_set(client, admin_cookie, "dana", "inventory", "bob", False)
    expect(revoked.status == 200 and (json_of(revoked) or {}).get("ok") is True, "editor revoke failed", failures)
    check_form_flags(client, viewer_cookie, "bob", False, False, failures)
    blocked = mutate(client, viewer_cookie, "bob", "inventory", {"op": "create", "revision": revision, "values": values("bob-denied")})
    expect(denied(blocked, {403}), "revoked viewer session still wrote", failures)
    regrant = members_set(client, admin_cookie, "dana", "inventory", "bob", True)
    expect(regrant.status == 200, "regrant before reissue failed", failures)
    new_key = cli.issue(db, "demo", "DEV", origin, "bob", "viewer", "inventory")
    stale = list_records(client, viewer_cookie)
    expect(denied(stale, {401}), "viewer session survived key reissue", failures)
    fresh = login_ok(client, new_key, failures, "reissued viewer")
    check_form_flags(client, fresh, "bob", False, False, failures)
    return new_key


def check_logout(client: Any, cookie: str, failures: list[str]) -> None:
    out = client.request("POST", "/api/logout", body={}, cookie=cookie)
    expect(out.status == 200, "logout failed", failures)
    after = list_records(client, cookie)
    expect(denied(after, {401}), "records session remained valid after logout", failures)


def check_readonly(cli: Any, root: Path, tls: Path, context: ssl.SSLContext, exe: str, servers: list[Any], failures: list[str]) -> None:
    host, instance, env = "uat.test", "uatdemo", "UAT"
    port = WEB["free_port"]()
    origin = WEB["origin_for"](host, port)
    db = root / "uat.db"
    cert, key = WEB["write_server_cert"](tls, tls / "ca.pem", host)
    cli.init(db, instance, env, origin)
    designer_key = cli.issue(db, instance, env, origin, "alice", "designer", "inventory")
    server = WEB["Server"](exe, db, instance, env, origin, cert, key, host, port, context)
    servers.append(server)
    server.start()
    cookie = login_ok(server.client, designer_key, failures, "UAT designer")
    form = check_form_flags(server.client, cookie, "alice", False, False, failures)
    listed = list_records(server.client, cookie)
    expect(listed.status == 200, "UAT GET /api/records failed", failures)
    payload = json_of(listed) or {}
    expect(payload.get("can_write") is False, "UAT records can_write was not false", failures)
    created = mutate(
        server.client,
        cookie,
        "alice",
        "inventory",
        {"op": "create", "revision": int(form.get("revision", 1)), "values": ["uat"]},
    )
    expect(denied(created, {403}), "UAT record create was not 403", failures)


def run_suite(exe: str) -> list[str]:
    failures: list[str] = []
    servers: list[Any] = []
    with tempfile.TemporaryDirectory(prefix="formalys-records-smoke-") as tmp:
        root = Path(tmp)
        tls = root / "tls"
        tls.mkdir()
        ca_pem = WEB["write_ca"](tls)
        context = WEB["ssl_context"](ca_pem)
        cli = WEB["Cli"](exe)

        demo_host, other_host = "demo.test", "other.test"
        demo_port, other_port = WEB["free_port"](), WEB["free_port"]()
        demo_origin = WEB["origin_for"](demo_host, demo_port)
        other_origin = WEB["origin_for"](other_host, other_port)
        demo_cert, demo_key = WEB["write_server_cert"](tls, ca_pem, demo_host)
        other_cert, other_key = WEB["write_server_cert"](tls, ca_pem, other_host)
        demo_db, other_db = root / "demo.db", root / "other.db"
        if demo_db.exists() or other_db.exists():
            die("refusing existing database path")
        cli.init(demo_db, "demo", "DEV", demo_origin)
        cli.init(other_db, "other", "DEV", other_origin)

        alice_key = cli.issue(demo_db, "demo", "DEV", demo_origin, "alice", "designer", "inventory")
        bob_key = cli.issue(demo_db, "demo", "DEV", demo_origin, "bob", "viewer", "inventory")
        dana_key = cli.issue(demo_db, "demo", "DEV", demo_origin, "dana", "app-admin", "inventory")
        carol_key = cli.issue(demo_db, "demo", "DEV", demo_origin, "carol", "designer", "ledger")
        erin_key = cli.issue(other_db, "other", "DEV", other_origin, "erin", "designer", "inventory")

        demo = WEB["Server"](exe, demo_db, "demo", "DEV", demo_origin, demo_cert, demo_key, demo_host, demo_port, context)
        other = WEB["Server"](exe, other_db, "other", "DEV", other_origin, other_cert, other_key, other_host, other_port, context)
        servers.extend([demo, other])
        try:
            demo.start()
            other.start()
            alice = login_ok(demo.client, alice_key, failures, "designer")
            bob = login_ok(demo.client, bob_key, failures, "viewer")
            dana = login_ok(demo.client, dana_key, failures, "admin")
            carol = login_ok(demo.client, carol_key, failures, "ledger designer")
            erin = login_ok(other.client, erin_key, failures, "other designer")
            check_form_flags(demo.client, alice, "alice", True, False, failures)
            check_form_flags(demo.client, bob, "bob", False, False, failures)
            check_form_flags(demo.client, dana, "dana", False, True, failures)
            check_session_denial(demo.client, alice, failures)
            form = get_form(demo.client, alice)
            check_viewer_admin_denial(demo.client, bob, dana, alice, int(form.get("revision", 1)), failures)
            typed = save_typed_form(demo.client, alice, failures)
            revision = int(typed.get("revision", 2))
            rec = check_crud(demo.client, alice, revision, failures)
            check_invalid(demo.client, alice, revision, rec, failures)
            check_conflict(demo.client, alice, rec, failures)
            check_search_pagination(demo.client, alice, revision, failures)
            listed = json_of(list_records(demo.client, alice, q="page-")) or {}
            keep = next((row for row in (listed.get("records") or []) if isinstance(row, dict)), {"id": rec["id"]})
            check_isolation(demo.client, other.client, alice, carol, erin, int(keep.get("id") or rec["id"]), revision, failures)
            revision = check_field_lock(demo.client, alice, failures)
            rec["revision"] = revision
            check_delete(demo.client, alice, rec, failures)
            check_grant_revoke(cli, demo_db, demo_origin, demo.client, dana, bob_key, revision, failures)
            check_logout(demo.client, alice, failures)
            check_readonly(cli, root, tls, context, exe, servers, failures)
        finally:
            for server in reversed(servers):
                server.stop()
    return failures


def main(argv: list[str]) -> int:
    if len(argv) != 2 or argv[1] in {"-h", "--help"}:
        print("usage: records-smoke.py EXECUTABLE", file=sys.stderr)
        print("local synthetic HTTPS records smoke; tempdir; loopback; no live targets", file=sys.stderr)
        return 2 if len(argv) != 2 else 0
    exe = os.path.abspath(argv[1])
    if not os.path.isfile(exe) or not os.access(exe, os.X_OK):
        die(f"executable not found or not executable: {exe}")
    if not WEB["shutil_which_openssl"]():
        die("openssl is required")

    print("formalys local synthetic records smoke")
    print("scope: local tempdir loopback only; custom CA; no live targets")
    print(f"executable: {exe}")
    failures = run_suite(exe)
    if failures:
        print("summary: fail")
        for reason in failures:
            print(f"  check: {WEB['redact'](reason)}")
        return 1
    print("summary: pass")
    print("checks: CRUD list search pagination conflict invalid isolation,")
    print("        field lock viewer admin grant revoke session denial")
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv))
