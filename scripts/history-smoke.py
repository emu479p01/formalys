#!/usr/bin/env python3
"""Local synthetic HTTPS smoke harness for the 0.5 form history contract.

Reuses scripts/web-smoke.py via runpy. Python stdlib + openssl.
Loopback TLS only. Temporary directory. Never logs credentials.
"""

from __future__ import annotations

import json
import os
import runpy
import ssl
import sys
import tempfile
from pathlib import Path
from typing import Any
from urllib.parse import urlencode

WEB = runpy.run_path(str(Path(__file__).resolve().parent / "web-smoke.py"))

STARTER_TITLE = "Inventory"
STARTER_FIELDS = [{"label": "Item", "kind": "text", "required": True}]
LOCKED_FIELDS = [
    {"label": "Item", "kind": "text", "required": True},
    {"label": "Note", "kind": "text", "required": False},
]
AUDIT_MARK = "history-smoke-secret-title"
PAGE_SIZE = 20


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


def scope(user: str, app: str) -> dict[str, str]:
    return {"X-Formalys-Scope": f"{user}/{app}"}


def login_ok(client: Any, key: str, failures: list[str], label: str) -> str:
    resp, cookie, _ = WEB["login"](client, key)
    expect(resp.status == 200 and bool(cookie), f"{label} login failed", failures)
    return cookie or ""


def get_form(client: Any, cookie: str) -> dict[str, Any]:
    payload = json_of(client.request("GET", "/api/form", cookie=cookie, origin=None))
    return payload if isinstance(payload, dict) else {}


def get_catalog(client: Any, cookie: str) -> dict[str, Any]:
    payload = json_of(client.request("GET", "/api/catalog", cookie=cookie, origin=None))
    return payload if isinstance(payload, dict) else {}


def list_records(client: Any, cookie: str, page: int = 1) -> Any:
    return client.request(
        "GET",
        "/api/records?" + urlencode({"page": str(page)}),
        cookie=cookie,
        origin=None,
    )


def record_total(client: Any, cookie: str) -> int:
    payload = json_of(list_records(client, cookie)) or {}
    return int(payload.get("total") or 0) if isinstance(payload, dict) else -1


def history_list(client: Any, cookie: str, page: int | None = 1, query: str | None = None) -> Any:
    if query is not None:
        path = "/api/history" + query
    elif page is None:
        path = "/api/history"
    else:
        path = "/api/history?" + urlencode({"page": str(page)})
    return client.request("GET", path, cookie=cookie, origin=None)


def history_revision(client: Any, cookie: str, revision: Any) -> Any:
    return client.request(
        "GET",
        "/api/history?" + urlencode({"revision": str(revision)}),
        cookie=cookie,
        origin=None,
    )


def save_form(
    client: Any,
    cookie: str,
    user: str,
    app: str,
    revision: int,
    title: str,
    fields: list[dict[str, Any]],
) -> Any:
    return client.request(
        "POST",
        "/api/form",
        body=WEB["form_payload"](revision, title, fields),
        cookie=cookie,
        extra_headers=scope(user, app),
    )


def restore(
    client: Any,
    cookie: str,
    user: str,
    app: str,
    body: dict[str, Any],
    origin: str | None | object = ...,
) -> Any:
    return client.request(
        "POST",
        "/api/restore",
        body=body,
        cookie=cookie,
        origin=origin,
        extra_headers=scope(user, app),
    )


def audit_events(client: Any, cookie: str) -> list[dict[str, Any]]:
    payload = json_of(client.request("GET", "/api/audit", cookie=cookie, origin=None))
    events = payload.get("events") if isinstance(payload, dict) else None
    if not isinstance(events, list):
        return []
    return [event for event in events if isinstance(event, dict)]


def audit_blob(client: Any, cookie: str) -> str:
    payload = json_of(client.request("GET", "/api/audit", cookie=cookie, origin=None))
    if payload is None:
        return ""
    return json.dumps(payload, ensure_ascii=True)


def list_shape_ok(payload: Any) -> bool:
    if not isinstance(payload, dict):
        return False
    items = payload.get("items")
    if not isinstance(payload.get("page"), int) or not isinstance(payload.get("more"), bool):
        return False
    if not isinstance(items, list):
        return False
    for item in items:
        if not isinstance(item, dict):
            return False
        if not isinstance(item.get("revision"), int):
            return False
        if not isinstance(item.get("title"), str):
            return False
        user = item.get("user")
        if user is not None and not isinstance(user, str):
            return False
        if not isinstance(item.get("at"), int):
            return False
        restored = item.get("restored_from")
        if restored is not None and not isinstance(restored, int):
            return False
    return True


def revision_shape_ok(payload: Any) -> bool:
    return (
        isinstance(payload, dict)
        and isinstance(payload.get("revision"), int)
        and isinstance(payload.get("title"), str)
        and isinstance(payload.get("fields"), list)
    )


def newest_first(items: list[Any]) -> bool:
    revisions = [item.get("revision") for item in items if isinstance(item, dict)]
    return revisions == sorted(revisions, reverse=True)


def item_for(items: list[Any], revision: int) -> dict[str, Any]:
    return next(
        (item for item in items if isinstance(item, dict) and item.get("revision") == revision),
        {},
    )


def collect_history(client: Any, cookie: str) -> list[dict[str, Any]]:
    rows: list[dict[str, Any]] = []
    page = 1
    while page <= 40:
        payload = json_of(history_list(client, cookie, page=page)) or {}
        chunk = payload.get("items") if isinstance(payload, dict) else None
        if not isinstance(chunk, list) or not chunk:
            break
        rows.extend(item for item in chunk if isinstance(item, dict))
        if not payload.get("more"):
            break
        page += 1
    return rows


def check_starter(client: Any, cookie: str, failures: list[str]) -> dict[str, Any]:
    bare = client.request("GET", "/api/history", origin=None)
    expect(denied(bare, {401}), "GET /api/history without session was not 401", failures)
    listed = history_list(client, cookie, page=None)
    expect(listed.status == 200, "GET /api/history default page failed", failures)
    payload = json_of(listed)
    expect(list_shape_ok(payload), "GET /api/history default shape mismatch", failures)
    if not isinstance(payload, dict):
        return {}
    expect(payload.get("page") == 1, "default history page was not 1", failures)
    expect(payload.get("more") is False, "starter history more was not false", failures)
    items = payload.get("items") if isinstance(payload.get("items"), list) else []
    expect(len(items) == 1, "starter history did not contain exactly one snapshot", failures)
    starter = item_for(items, 1)
    expect(bool(starter), "starter snapshot revision 1 missing", failures)
    expect("user" in starter and starter["user"] is None, "init snapshot must have no actor", failures)
    expect(starter.get("title") == STARTER_TITLE, "starter snapshot title mismatch", failures)
    expect(starter.get("restored_from") is None, "starter snapshot restored_from was not null", failures)
    expect(isinstance(starter.get("at"), int), "starter snapshot at is not unix seconds", failures)
    detail = history_revision(client, cookie, 1)
    expect(detail.status == 200, "GET /api/history?revision=1 failed", failures)
    body = json_of(detail)
    expect(revision_shape_ok(body), "history revision shape mismatch", failures)
    if isinstance(body, dict):
        expect(body.get("revision") == 1, "history revision 1 mismatch", failures)
        expect(body.get("title") == STARTER_TITLE, "history revision 1 title mismatch", failures)
        expect(WEB["fields_match"](body.get("fields"), STARTER_FIELDS), "history revision 1 fields mismatch", failures)
    form = get_form(client, cookie)
    expect(form.get("revision") == 1 and form.get("title") == STARTER_TITLE, "starter form mismatch", failures)
    return form


def check_permissions(
    client: Any,
    designer_cookie: str,
    viewer_cookie: str,
    admin_cookie: str,
    failures: list[str],
) -> None:
    viewer_list = history_list(client, viewer_cookie)
    expect(denied(viewer_list, {403}), "viewer GET /api/history was not 403", failures)
    viewer_rev = history_revision(client, viewer_cookie, 1)
    expect(denied(viewer_rev, {403}), "viewer GET history revision was not 403", failures)
    admin_list = history_list(client, admin_cookie)
    expect(denied(admin_list, {403}), "admin GET /api/history was not 403", failures)
    admin_rev = history_revision(client, admin_cookie, 1)
    expect(denied(admin_rev, {403}), "admin GET history revision was not 403", failures)
    form = get_form(client, designer_cookie)
    viewer_restore = restore(
        client,
        viewer_cookie,
        "bob",
        "inventory",
        {"revision": int(form.get("revision", 1)), "source": 1},
    )
    expect(denied(viewer_restore, {403}), "viewer POST /api/restore was not 403", failures)
    admin_restore = restore(
        client,
        admin_cookie,
        "dana",
        "inventory",
        {"revision": int(form.get("revision", 1)), "source": 1},
    )
    expect(denied(admin_restore, {403}), "admin POST /api/restore was not 403", failures)
    viewer_save = save_form(
        client,
        viewer_cookie,
        "bob",
        "inventory",
        int(form.get("revision", 1)),
        "Viewer rewrite",
        list(form.get("fields") or STARTER_FIELDS),
    )
    expect(denied(viewer_save, {403}), "viewer form save was not 403", failures)


def check_invalid_query(client: Any, cookie: str, failures: list[str]) -> None:
    cases = [
        ("?page=0", "page 0"),
        ("?page=-1", "negative page"),
        ("?page=abc", "non-integer page"),
        ("?page=", "empty page"),
        ("?revision=0", "revision 0"),
        ("?revision=-3", "negative revision"),
        ("?revision=abc", "non-integer revision"),
        ("?revision=", "empty revision"),
    ]
    for query, label in cases:
        resp = history_list(client, cookie, query=query)
        expect(denied(resp, {400, 422}), f"invalid history {label} was not 400/422", failures)
    missing = history_revision(client, cookie, 99999)
    expect(denied(missing, {404}), "absent history revision was not 404", failures)


def check_save_snapshots(client: Any, cookie: str, failures: list[str]) -> dict[str, Any]:
    form = get_form(client, cookie)
    first = save_form(
        client,
        cookie,
        "alice",
        "inventory",
        int(form.get("revision", 1)),
        AUDIT_MARK,
        STARTER_FIELDS,
    )
    expect(first.status == 200, "first history title save failed", failures)
    saved = json_of(first) or {}
    expect(saved.get("revision") == 2 and saved.get("title") == AUDIT_MARK, "first save reply mismatch", failures)
    second = save_form(
        client,
        cookie,
        "alice",
        "inventory",
        2,
        "Inventory history",
        LOCKED_FIELDS,
    )
    expect(second.status == 200, "structural save before lock failed", failures)
    latest = json_of(second) or {}
    expect(latest.get("revision") == 3, "structural save did not advance revision", failures)
    expect(WEB["fields_match"](latest.get("fields"), LOCKED_FIELDS), "structural save fields mismatch", failures)

    listed = json_of(history_list(client, cookie)) or {}
    expect(list_shape_ok(listed), "history list after saves shape mismatch", failures)
    items = listed.get("items") if isinstance(listed, dict) else None
    expect(isinstance(items, list) and len(items) >= 3, "history missing save snapshots", failures)
    if isinstance(items, list):
        expect(newest_first(items), "history items were not newest first", failures)
        newest = items[0] if items and isinstance(items[0], dict) else {}
        expect(newest.get("revision") == 3, "newest history revision was not 3", failures)
        expect(newest.get("title") == "Inventory history", "newest history title mismatch", failures)
        expect(newest.get("user") == "alice", "save snapshot user mismatch", failures)
        expect(newest.get("restored_from") is None, "save snapshot restored_from was not null", failures)
        mid = item_for(items, 2)
        expect(mid.get("title") == AUDIT_MARK, "revision 2 snapshot title mismatch", failures)
        expect(mid.get("user") == "alice", "revision 2 snapshot user mismatch", failures)

    rev2 = json_of(history_revision(client, cookie, 2)) or {}
    expect(rev2.get("title") == AUDIT_MARK and WEB["fields_match"](rev2.get("fields"), STARTER_FIELDS), "revision 2 form mismatch", failures)
    rev3 = json_of(history_revision(client, cookie, 3)) or {}
    expect(rev3.get("title") == "Inventory history" and WEB["fields_match"](rev3.get("fields"), LOCKED_FIELDS), "revision 3 form mismatch", failures)
    expect(AUDIT_MARK not in audit_blob(client, cookie), "audit leaked saved form title", failures)
    return latest if isinstance(latest, dict) else get_form(client, cookie)


def check_restore(client: Any, cookie: str, failures: list[str]) -> dict[str, Any]:
    form = get_form(client, cookie)
    catalog_before = get_catalog(client, cookie)
    records_before = record_total(client, cookie)
    current = int(form.get("revision", 3))
    source = 2
    bare = client.request("POST", "/api/restore", body={"revision": current, "source": source})
    expect(denied(bare, {401}), "POST /api/restore without session was not 401", failures)
    no_origin = restore(client, cookie, "alice", "inventory", {"revision": current, "source": source}, origin=None)
    expect(denied(no_origin, {400, 401, 403}), "restore without Origin was not denied", failures)
    mismatch = client.request(
        "POST",
        "/api/restore",
        body={"revision": current, "source": source},
        cookie=cookie,
        extra_headers=scope("bob", "inventory"),
    )
    expect(denied(mismatch, {412}), "restore with mismatched scope was not 412", failures)

    invalids = [
        ({"revision": current}, "missing source"),
        ({"source": source}, "missing revision"),
        ({"revision": current, "source": source, "title": AUDIT_MARK}, "extra key"),
        ({"revision": current, "source": "2"}, "source as string"),
        ({"revision": "3", "source": source}, "revision as string"),
        ({"revision": current, "source": 0}, "source 0"),
        ({"revision": 0, "source": source}, "revision 0"),
    ]
    for body, label in invalids:
        resp = restore(client, cookie, "alice", "inventory", body)
        expect(denied(resp, {400, 422}), f"invalid restore {label} was not 400/422", failures)

    missing = restore(client, cookie, "alice", "inventory", {"revision": current, "source": 99999})
    expect(denied(missing, {404}), "restore missing source was not 404", failures)
    current_source = restore(client, cookie, "alice", "inventory", {"revision": current, "source": current})
    expect(denied(current_source, {409}), "restore of current source was not 409", failures)
    stale = restore(client, cookie, "alice", "inventory", {"revision": current - 1, "source": source})
    expect(denied(stale, {409}), "stale restore revision was not 409", failures)
    after_deny = get_form(client, cookie)
    expect(after_deny.get("revision") == current, "denied restore changed the form revision", failures)
    expect(after_deny.get("title") == form.get("title"), "denied restore changed the form title", failures)

    restored = restore(client, cookie, "alice", "inventory", {"revision": current, "source": source})
    expect(restored.status == 200, "DEV designer restore failed", failures)
    reply = json_of(restored) or {}
    expect(reply.get("ok") is True, "restore reply ok was not true", failures)
    expect(reply.get("revision") == current + 1, "restore did not append the next revision", failures)
    latest = get_form(client, cookie)
    source_form = json_of(history_revision(client, cookie, source)) or {}
    expect(latest.get("revision") == current + 1, "form revision after restore mismatch", failures)
    expect(latest.get("title") == source_form.get("title"), "restore did not apply source title", failures)
    expect(latest.get("fields") == source_form.get("fields"), "restore did not apply source fields", failures)
    snap = json_of(history_revision(client, cookie, current + 1)) or {}
    expect(snap.get("title") == latest.get("title") and snap.get("fields") == latest.get("fields"), "restore snapshot mismatch", failures)
    listed = json_of(history_list(client, cookie)) or {}
    items = listed.get("items") if isinstance(listed, dict) else []
    newest = items[0] if isinstance(items, list) and items and isinstance(items[0], dict) else {}
    expect(newest.get("revision") == current + 1, "restore snapshot was not newest", failures)
    expect(newest.get("restored_from") == source, "restore snapshot restored_from mismatch", failures)
    expect(newest.get("user") == "alice", "restore snapshot user mismatch", failures)
    expect(get_catalog(client, cookie) == catalog_before, "restore mutated catalog", failures)
    expect(record_total(client, cookie) == records_before, "restore mutated records", failures)
    return latest


def check_audit(client: Any, cookie: str, source: int, new_revision: int, failures: list[str]) -> None:
    events = audit_events(client, cookie)
    expect(bool(events), "audit events missing after restore", failures)
    restores = [event for event in events if event.get("action") == "form.restore"]
    expect(bool(restores), "audit missing form.restore", failures)
    success = next((event for event in restores if event.get("ok") is True), None)
    expect(success is not None, "audit missing successful form.restore", failures)
    if success is not None:
        expect(success.get("user") == "alice", "form.restore audit user mismatch", failures)
        expect(success.get("revision") == new_revision, "form.restore audit revision mismatch", failures)
        target = success.get("target")
        expect(target in {source, str(source)}, "form.restore audit target was not the source revision", failures)
        expect(isinstance(success.get("at"), int), "form.restore audit timestamp is not unix seconds", failures)
    denied_restore = next((event for event in restores if event.get("ok") is False), None)
    expect(denied_restore is not None, "audit missing denied form.restore", failures)
    blob = audit_blob(client, cookie)
    expect(AUDIT_MARK not in blob, "audit leaked restore title values", failures)
    expect("history-smoke-secret" not in blob, "audit leaked smoke secret marker", failures)


def check_paging(client: Any, cookie: str, failures: list[str]) -> dict[str, Any]:
    form = get_form(client, cookie)
    revision = int(form.get("revision", 1))
    fields = list(form.get("fields") or STARTER_FIELDS)
    needed = PAGE_SIZE + 1
    existing = collect_history(client, cookie)
    while len(existing) < needed:
        title = f"History page {len(existing) + 1}"
        saved = save_form(client, cookie, "alice", "inventory", revision, title, fields)
        expect(saved.status == 200, "paging fixture save failed", failures)
        payload = json_of(saved) or {}
        revision = int(payload.get("revision", revision + 1))
        existing = collect_history(client, cookie)
        if len(existing) > needed + 5:
            break
    expect(len(existing) >= needed, "could not create enough snapshots for paging", failures)
    page1 = json_of(history_list(client, cookie, page=1)) or {}
    expect(list_shape_ok(page1), "history page 1 shape mismatch", failures)
    items1 = page1.get("items") if isinstance(page1, dict) else None
    expect(isinstance(items1, list) and len(items1) == PAGE_SIZE, "history page 1 did not return 20 items", failures)
    expect(page1.get("page") == 1 and page1.get("more") is True, "history page 1 more flag mismatch", failures)
    if isinstance(items1, list):
        expect(newest_first(items1), "history page 1 was not newest first", failures)
    page2 = json_of(history_list(client, cookie, page=2)) or {}
    expect(list_shape_ok(page2), "history page 2 shape mismatch", failures)
    items2 = page2.get("items") if isinstance(page2, dict) else None
    expect(isinstance(items2, list) and len(items2) >= 1, "history page 2 was empty", failures)
    expect(page2.get("page") == 2, "history page 2 number mismatch", failures)
    if isinstance(items1, list) and isinstance(items2, list) and items1 and items2:
        first_page_revs = {item.get("revision") for item in items1 if isinstance(item, dict)}
        overlap = [item.get("revision") for item in items2 if isinstance(item, dict) and item.get("revision") in first_page_revs]
        expect(not overlap, "history pages overlapped", failures)
        expect(newest_first(items2), "history page 2 was not newest first", failures)
        expect(int(items2[0].get("revision") or 0) < int(items1[-1].get("revision") or 0), "page 2 was not older than page 1", failures)
    defaulted = json_of(history_list(client, cookie, page=None)) or {}
    expect(defaulted.get("page") == 1 and defaulted.get("items") == page1.get("items"), "default history page differed from page 1", failures)
    return get_form(client, cookie)


def check_isolation(
    demo: Any,
    other: Any,
    alice_cookie: str,
    carol_cookie: str,
    erin_cookie: str,
    failures: list[str],
) -> None:
    alice_items = collect_history(demo, alice_cookie)
    carol_list = history_list(demo, carol_cookie)
    expect(carol_list.status == 200, "ledger designer GET /api/history failed", failures)
    carol_items = collect_history(demo, carol_cookie)
    alice_titles = {item.get("title") for item in alice_items}
    carol_titles = {item.get("title") for item in carol_items}
    expect(AUDIT_MARK not in carol_titles, "ledger history included inventory snapshot title", failures)
    expect("Inventory history" not in carol_titles, "ledger history included inventory form title", failures)
    expect(bool(carol_items) and carol_items[-1].get("revision") == 1, "ledger starter snapshot missing", failures)
    carol_rev = json_of(history_revision(demo, carol_cookie, 1)) or {}
    expect(carol_rev.get("title") != AUDIT_MARK, "ledger revision 1 leaked inventory title", failures)
    foreign_old = history_revision(demo, carol_cookie, 2)
    if any(item.get("revision") == 2 for item in alice_items) and not any(item.get("revision") == 2 for item in carol_items):
        expect(denied(foreign_old, {404}), "ledger designer read inventory revision 2", failures)

    erin_list = history_list(other, erin_cookie)
    expect(erin_list.status == 200, "other instance GET /api/history failed", failures)
    erin_titles = {item.get("title") for item in collect_history(other, erin_cookie)}
    expect(AUDIT_MARK not in erin_titles, "other instance history included demo snapshot title", failures)
    cross = other.request("GET", "/api/history?page=1", cookie=alice_cookie, origin=None)
    expect(denied(cross, {401}), "demo session read history on the other instance", failures)
    cross_restore = other.request(
        "POST",
        "/api/restore",
        body={"revision": 1, "source": 1},
        cookie=alice_cookie,
        extra_headers=scope("alice", "inventory"),
    )
    expect(denied(cross_restore, {401}), "demo session restored on the other instance", failures)
    expect(AUDIT_MARK in alice_titles, "inventory history lost unique snapshot title", failures)


def check_field_lock_and_title_restore(client: Any, cookie: str, failures: list[str]) -> dict[str, Any]:
    form = get_form(client, cookie)
    revision = int(form.get("revision", 1))
    if not WEB["fields_match"](form.get("fields"), LOCKED_FIELDS):
        saved = save_form(client, cookie, "alice", "inventory", revision, "Inventory locked fields", LOCKED_FIELDS)
        expect(saved.status == 200, "pre-lock structural save failed", failures)
        form = json_of(saved) or get_form(client, cookie)
        revision = int(form.get("revision", revision + 1))
    created = client.request(
        "POST",
        "/api/records",
        body={"op": "create", "revision": revision, "values": ["lock-row", None]},
        cookie=cookie,
        extra_headers=scope("alice", "inventory"),
    )
    expect(created.status == 200, "record create before field lock failed", failures)
    rec_id = int((json_of(created) or {}).get("id") or 0)
    expect(rec_id > 0, "created record id missing", failures)
    catalog_before = get_catalog(client, cookie)
    records_before = json_of(list_records(client, cookie)) or {}

    locked = restore(client, cookie, "alice", "inventory", {"revision": revision, "source": 1})
    expect(denied(locked, {409}), "restore that changes locked fields was not 409", failures)
    after_lock = get_form(client, cookie)
    expect(after_lock.get("revision") == revision, "field-lock restore changed revision", failures)
    expect(WEB["fields_match"](after_lock.get("fields"), LOCKED_FIELDS), "field-lock restore changed fields", failures)

    titled = save_form(client, cookie, "alice", "inventory", revision, "Inventory title lock", LOCKED_FIELDS)
    expect(titled.status == 200, "title edit with rows failed", failures)
    titled_form = json_of(titled) or {}
    title_rev = int(titled_form.get("revision", revision + 1))
    expect(WEB["fields_match"](titled_form.get("fields"), LOCKED_FIELDS), "title edit changed locked fields", failures)
    source_title_rev = revision
    restored = restore(client, cookie, "alice", "inventory", {"revision": title_rev, "source": source_title_rev})
    expect(restored.status == 200, "title-only restore with rows failed", failures)
    reply = json_of(restored) or {}
    expect(reply.get("ok") is True and reply.get("revision") == title_rev + 1, "title restore reply mismatch", failures)
    latest = get_form(client, cookie)
    source_form = json_of(history_revision(client, cookie, source_title_rev)) or {}
    expect(latest.get("title") == source_form.get("title"), "title restore did not apply source title", failures)
    expect(WEB["fields_match"](latest.get("fields"), LOCKED_FIELDS), "title restore changed locked fields", failures)
    expect(get_catalog(client, cookie) == catalog_before, "title restore mutated catalog", failures)
    records_after = json_of(list_records(client, cookie)) or {}
    expect(records_after.get("total") == records_before.get("total"), "title restore mutated record count", failures)
    rows = records_after.get("records") if isinstance(records_after, dict) else None
    expect(
        isinstance(rows, list) and any(isinstance(row, dict) and row.get("id") == rec_id for row in rows),
        "title restore lost the existing record",
        failures,
    )

    exported = json_of(client.request("GET", "/api/export", cookie=cookie, origin=None)) or {}
    preview = client.request(
        "POST",
        "/api/import",
        body={"package": exported},
        cookie=cookie,
        extra_headers=scope("alice", "inventory"),
    )
    token = str((json_of(preview) or {}).get("token") or "")
    expect(preview.status == 200 and bool(token), "import preview before restore invalidation failed", failures)
    bump = restore(
        client,
        cookie,
        "alice",
        "inventory",
        {"revision": int(latest.get("revision", title_rev + 1)), "source": title_rev},
    )
    expect(bump.status == 200, "restore before preview invalidation failed", failures)
    stale_apply = client.request(
        "POST",
        "/api/import",
        body={"package": exported, "token": token},
        cookie=cookie,
        extra_headers=scope("alice", "inventory"),
    )
    expect(denied(stale_apply, {409}), "restore did not invalidate the import preview", failures)
    expect(record_total(client, cookie) == int(records_before.get("total") or 0), "stale import after restore wrote rows", failures)
    return get_form(client, cookie)


def check_readonly(
    cli: Any,
    root: Path,
    tls: Path,
    context: ssl.SSLContext,
    exe: str,
    servers: list[Any],
    failures: list[str],
) -> None:
    host, instance, env = "uat.test", "uatdemo", "UAT"
    port = WEB["free_port"]()
    origin = WEB["origin_for"](host, port)
    db = root / "uat.db"
    cert, key = WEB["write_server_cert"](tls, tls / "ca.pem", host)
    cli.init(db, instance, env, origin)
    designer_key = cli.issue(db, instance, env, origin, "alice", "designer", "inventory")
    viewer_key = cli.issue(db, instance, env, origin, "bob", "viewer", "inventory")
    server = WEB["Server"](exe, db, instance, env, origin, cert, key, host, port, context)
    servers.append(server)
    server.start()
    cookie = login_ok(server.client, designer_key, failures, "UAT designer")
    listed = history_list(server.client, cookie)
    expect(listed.status == 200, "UAT designer GET /api/history failed", failures)
    expect(list_shape_ok(json_of(listed)), "UAT history list shape mismatch", failures)
    detail = history_revision(server.client, cookie, 1)
    expect(detail.status == 200, "UAT designer GET history revision failed", failures)
    form = get_form(server.client, cookie)
    blocked = restore(
        server.client,
        cookie,
        "alice",
        "inventory",
        {"revision": int(form.get("revision", 1)), "source": 1},
    )
    expect(denied(blocked, {403}), "UAT designer restore was not denied", failures)
    after = get_form(server.client, cookie)
    expect(after.get("revision") == form.get("revision"), "UAT restore mutated the form", failures)
    expect(after.get("title") == form.get("title"), "UAT restore mutated the title", failures)
    viewer = login_ok(server.client, viewer_key, failures, "UAT viewer")
    viewer_list = history_list(server.client, viewer)
    expect(denied(viewer_list, {403}), "UAT viewer GET /api/history was not 403", failures)


def check_scope_and_rotation(
    cli: Any,
    db: Path,
    origin: str,
    client: Any,
    cookie: str,
    key: str,
    failures: list[str],
) -> str:
    mismatch = client.request(
        "GET",
        "/api/history?page=1",
        cookie=cookie,
        origin=None,
        extra_headers=scope("bob", "inventory"),
    )
    expect(denied(mismatch, {412}), "history GET with mismatched scope was not 412", failures)
    new_key = cli.issue(db, "demo", "DEV", origin, "alice", "designer", "inventory")
    expect(new_key != key, "reissue returned the same key", failures)
    stale = history_list(client, cookie)
    expect(denied(stale, {401}), "history session survived key rotation", failures)
    old_login, _, _ = WEB["login"](client, key)
    expect(old_login.status in {401, 403}, "rotated key still logs in", failures)
    return new_key


def check_restart(server: Any, key: str, expected: dict[str, Any], failures: list[str]) -> None:
    before = collect_history(server.client, login_ok(server.client, key, failures, "pre-restart"))
    server.stop()
    server.start()
    cookie = login_ok(server.client, key, failures, "post-restart")
    form = get_form(server.client, cookie)
    expect(form.get("title") == expected.get("title"), "restart lost restored title", failures)
    expect(form.get("revision") == expected.get("revision"), "restart lost restored revision", failures)
    expect(form.get("fields") == expected.get("fields"), "restart lost restored fields", failures)
    after = collect_history(server.client, cookie)
    expect(len(after) == len(before), "restart changed history length", failures)
    expect(
        [item.get("revision") for item in after] == [item.get("revision") for item in before],
        "restart changed history revisions",
        failures,
    )
    if after:
        newest = after[0]
        detail = json_of(history_revision(server.client, cookie, int(newest.get("revision") or 0))) or {}
        expect(detail.get("title") == newest.get("title"), "restart history revision title mismatch", failures)


def run_suite(exe: str) -> list[str]:
    failures: list[str] = []
    servers: list[Any] = []
    with tempfile.TemporaryDirectory(prefix="formalys-history-smoke-") as tmp:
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
            check_starter(demo.client, alice, failures)
            check_permissions(demo.client, alice, bob, dana, failures)
            check_invalid_query(demo.client, alice, failures)
            check_save_snapshots(demo.client, alice, failures)
            restored = check_restore(demo.client, alice, failures)
            check_audit(demo.client, alice, 2, int(restored.get("revision", 4)), failures)
            check_paging(demo.client, alice, failures)
            check_isolation(demo.client, other.client, alice, carol, erin, failures)
            locked = check_field_lock_and_title_restore(demo.client, alice, failures)
            check_readonly(cli, root, tls, context, exe, servers, failures)
            alice_key = check_scope_and_rotation(
                cli, demo_db, demo_origin, demo.client, alice, alice_key, failures
            )
            check_restart(demo, alice_key, locked or restored, failures)
        finally:
            for server in reversed(servers):
                server.stop()
    return failures


def main(argv: list[str]) -> int:
    if len(argv) != 2 or argv[1] in {"-h", "--help"}:
        print("usage: history-smoke.py EXECUTABLE", file=sys.stderr)
        print("local synthetic HTTPS history smoke; tempdir; loopback; no live targets", file=sys.stderr)
        return 2 if len(argv) != 2 else 0
    exe = os.path.abspath(argv[1])
    if not os.path.isfile(exe) or not os.access(exe, os.X_OK):
        die(f"executable not found or not executable: {exe}")
    if not WEB["shutil_which_openssl"]():
        die("openssl is required")

    print("formalys local synthetic history smoke")
    print("scope: local tempdir loopback only; custom CA; no live targets")
    print(f"executable: {exe}")
    failures = run_suite(exe)
    if failures:
        print("summary: fail")
        for reason in failures:
            print(f"  check: {WEB['redact'](reason)}")
        return 1
    print("summary: pass")
    print("checks: history contract paging isolation restore stale audit,")
    print("        field lock title restore restart read-only designer")
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv))
