#!/usr/bin/env python3
"""Local synthetic HTTPS smoke harness for the 0.4 catalog contract.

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

MENU_IDS = ("designer", "records", "members")
DEFAULT_MENU = [
    {"id": "designer", "label": "Designer"},
    {"id": "records", "label": "Records"},
    {"id": "members", "label": "App Admin"},
]
FORM_FIELDS = [
    {"label": "Item", "kind": "text", "required": True},
    {
        "label": "Status",
        "kind": "choice",
        "required": False,
        "options": ["Open", "Closed"],
    },
    {"label": "Parent", "kind": "reference", "required": False},
]
AUDIT_MARK = "catalog-smoke-secret-value"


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


def get_catalog(client: Any, cookie: str) -> Any:
    return client.request("GET", "/api/catalog", cookie=cookie, origin=None)


def post_catalog(client: Any, cookie: str, user: str, app: str, body: dict[str, Any]) -> Any:
    return client.request(
        "POST",
        "/api/catalog",
        body=body,
        cookie=cookie,
        extra_headers=scope(user, app),
    )


def list_records(client: Any, cookie: str, page: int = 1) -> Any:
    return client.request(
        "GET",
        "/api/records?" + urlencode({"page": str(page)}),
        cookie=cookie,
        origin=None,
    )


def all_records(client: Any, cookie: str) -> list[dict[str, Any]]:
    rows: list[dict[str, Any]] = []
    page = 1
    while page <= 20:
        payload = json_of(list_records(client, cookie, page=page)) or {}
        chunk = payload.get("records") if isinstance(payload, dict) else None
        if not isinstance(chunk, list) or not chunk:
            break
        rows.extend(row for row in chunk if isinstance(row, dict))
        total = int(payload.get("total") or 0)
        if len(rows) >= total:
            break
        page += 1
    return rows


def record_total(client: Any, cookie: str) -> int:
    payload = json_of(list_records(client, cookie)) or {}
    return int(payload.get("total") or 0) if isinstance(payload, dict) else -1


def mutate(client: Any, cookie: str, user: str, app: str, body: dict[str, Any]) -> Any:
    return client.request("POST", "/api/records", body=body, cookie=cookie, extra_headers=scope(user, app))


def export_pkg(client: Any, cookie: str) -> Any:
    return client.request("GET", "/api/export", cookie=cookie, origin=None)


def import_preview(client: Any, cookie: str, user: str, app: str, package: Any) -> Any:
    return client.request(
        "POST",
        "/api/import",
        body={"package": package},
        cookie=cookie,
        extra_headers=scope(user, app),
    )


def import_apply(client: Any, cookie: str, user: str, app: str, package: Any, token: str) -> Any:
    return client.request(
        "POST",
        "/api/import",
        body={"package": package, "token": token},
        cookie=cookie,
        extra_headers=scope(user, app),
    )


def menu_ids(menu: Any) -> list[str]:
    if not isinstance(menu, list):
        return []
    return [str(item.get("id")) for item in menu if isinstance(item, dict)]


def catalog_shape_ok(payload: Any) -> bool:
    if not isinstance(payload, dict):
        return False
    if not isinstance(payload.get("revision"), int) or payload["revision"] < 1:
        return False
    if not isinstance(payload.get("name"), str) or not isinstance(payload.get("description"), str):
        return False
    menu = payload.get("menu")
    if not isinstance(menu, list) or len(menu) != 3:
        return False
    ids = menu_ids(menu)
    if sorted(ids) != sorted(MENU_IDS) or len(set(ids)) != 3:
        return False
    for item in menu:
        if not isinstance(item, dict):
            return False
        label = item.get("label")
        if not isinstance(label, str) or not (1 <= len(label.strip()) <= 40):
            return False
    return True


def catalog_body(current: dict[str, Any], **changes: Any) -> dict[str, Any]:
    body = {
        "revision": current.get("revision", 1),
        "name": current.get("name", "inventory"),
        "description": current.get("description", ""),
        "menu": list(current.get("menu") or DEFAULT_MENU),
    }
    body.update(changes)
    return body


def values(item: str, status: Any = None, parent: Any = None) -> list[Any]:
    return [item, status, parent]


def save_form(client: Any, cookie: str, fields: list[dict[str, Any]], title: str, failures: list[str]) -> dict[str, Any]:
    form = get_form(client, cookie)
    saved = client.request(
        "POST",
        "/api/form",
        body=WEB["form_payload"](int(form.get("revision", 1)), title, fields),
        cookie=cookie,
        extra_headers=scope("alice", "inventory"),
    )
    expect(saved.status == 200, "designer form save failed", failures)
    payload = json_of(saved) or {}
    expect(WEB["fields_match"](payload.get("fields"), fields), "saved form fields mismatch", failures)
    return payload or form


def create_row(
    client: Any,
    cookie: str,
    revision: int,
    item: str,
    failures: list[str],
    status: Any = None,
    parent: Any = None,
) -> dict[str, Any]:
    created = mutate(
        client,
        cookie,
        "alice",
        "inventory",
        {"op": "create", "revision": revision, "values": values(item, status, parent)},
    )
    expect(created.status == 200, f"record create {item} failed", failures)
    body = json_of(created) or {}
    expect(body.get("ok") is True and isinstance(body.get("id"), int), f"create reply {item} mismatch", failures)
    return {"id": int(body.get("id") or 0), "version": int(body.get("version") or 1), "values": values(item, status, parent)}


def find_row(rows: list[dict[str, Any]], rec_id: int) -> dict[str, Any]:
    return next((row for row in rows if row.get("id") == rec_id), {})


def audit_has_values(client: Any, cookie: str, needles: list[str]) -> bool:
    audit = client.request("GET", "/api/audit", cookie=cookie, origin=None)
    payload = json_of(audit)
    blob = json.dumps(payload, ensure_ascii=True) if payload is not None else audit.text()
    return any(needle and needle in blob for needle in needles)


def check_public_catalog_css(client: Any, failures: list[str]) -> None:
    css = client.request("GET", "/catalog.css", origin=None)
    expect(css.status == 200, "GET /catalog.css is not public 200", failures)
    text = css.text().lower()
    expect("http://" not in text and "https://" not in text, "catalog.css has third-party URL", failures)


def check_catalog_read(client: Any, cookie: str, failures: list[str]) -> dict[str, Any]:
    bare = client.request("GET", "/api/catalog", origin=None)
    expect(denied(bare, {401}), "GET /api/catalog without session was not 401", failures)
    resp = get_catalog(client, cookie)
    expect(resp.status == 200, "GET /api/catalog failed", failures)
    payload = json_of(resp)
    expect(catalog_shape_ok(payload), "GET /api/catalog shape mismatch", failures)
    if isinstance(payload, dict):
        expect(payload.get("name") == "inventory", "starter catalog name mismatch", failures)
        expect(payload.get("description") == "", "starter catalog description mismatch", failures)
        expect(payload.get("revision") == 1, "starter catalog revision mismatch", failures)
        return payload
    return {}


def check_catalog_update(client: Any, cookie: str, current: dict[str, Any], failures: list[str]) -> dict[str, Any]:
    renamed = [
        {"id": "records", "label": "Rows"},
        {"id": "designer", "label": "Design"},
        {"id": "members", "label": "Admins"},
    ]
    body = catalog_body(
        current,
        name="Inventory catalog",
        description=AUDIT_MARK,
        menu=renamed,
    )
    saved = post_catalog(client, cookie, "alice", "inventory", body)
    expect(saved.status == 200, "DEV designer catalog update failed", failures)
    updated = json_of(saved)
    expect(catalog_shape_ok(updated), "catalog update reply shape mismatch", failures)
    if isinstance(updated, dict):
        expect(updated.get("revision") == int(current.get("revision", 1)) + 1, "catalog update did not increment revision", failures)
        expect(updated.get("name") == "Inventory catalog", "catalog name did not persist", failures)
        expect(updated.get("description") == AUDIT_MARK, "catalog description did not persist", failures)
        expect(updated.get("menu") == renamed, "catalog menu did not persist", failures)
        expect("app" not in updated, "catalog reply included client app", failures)
    latest = json_of(get_catalog(client, cookie)) or {}
    expect(latest.get("name") == "Inventory catalog", "catalog reread lost name", failures)
    expect(not audit_has_values(client, cookie, [AUDIT_MARK, "Inventory catalog"]), "audit leaked catalog values", failures)
    return latest if isinstance(latest, dict) else (updated if isinstance(updated, dict) else current)


def check_catalog_stale(client: Any, cookie: str, current: dict[str, Any], failures: list[str]) -> None:
    stale = post_catalog(
        client,
        cookie,
        "alice",
        "inventory",
        catalog_body(current, revision=int(current.get("revision", 2)) - 1, name="Stale catalog"),
    )
    expect(denied(stale, {409}), "stale catalog revision was not 409", failures)
    latest = json_of(get_catalog(client, cookie)) or {}
    expect(latest.get("name") == current.get("name"), "stale catalog save overwrote name", failures)
    expect(latest.get("revision") == current.get("revision"), "stale catalog save changed revision", failures)


def check_catalog_invalid(client: Any, cookie: str, current: dict[str, Any], failures: list[str]) -> None:
    cases = [
        (catalog_body(current, name=""), "blank name"),
        (catalog_body(current, name="n" * 81), "name over 80"),
        (catalog_body(current, description="d" * 301), "description over 300"),
        (
            catalog_body(
                current,
                menu=[
                    {"id": "designer", "label": "Same"},
                    {"id": "records", "label": "Same"},
                    {"id": "members", "label": "Admins"},
                ],
            ),
            "duplicate menu labels",
        ),
        (
            catalog_body(
                current,
                menu=[
                    {"id": "designer", "label": "L" * 41},
                    {"id": "records", "label": "Rows"},
                    {"id": "members", "label": "Admins"},
                ],
            ),
            "menu label over 40",
        ),
        (
            catalog_body(
                current,
                menu=[
                    {"id": "designer", "label": "Design"},
                    {"id": "records", "label": "Rows"},
                ],
            ),
            "missing menu id",
        ),
        ({**catalog_body(current), "app": "ledger"}, "client app field"),
    ]
    for body, label in cases:
        resp = post_catalog(client, cookie, "alice", "inventory", body)
        expect(denied(resp, {400, 422}), f"invalid catalog {label} was not rejected", failures)
    latest = json_of(get_catalog(client, cookie)) or {}
    expect(latest.get("name") == current.get("name"), "invalid catalog save mutated name", failures)
    expect(latest.get("revision") == current.get("revision"), "invalid catalog save changed revision", failures)


def check_catalog_permission(
    client: Any,
    designer_cookie: str,
    viewer_cookie: str,
    admin_cookie: str,
    carol_cookie: str,
    current: dict[str, Any],
    failures: list[str],
) -> None:
    for cookie, user, label in (
        (viewer_cookie, "bob", "viewer"),
        (admin_cookie, "dana", "admin"),
    ):
        readable = get_catalog(client, cookie)
        expect(readable.status == 200 and catalog_shape_ok(json_of(readable)), f"{label} GET /api/catalog failed", failures)
        blocked = post_catalog(client, cookie, user, "inventory", catalog_body(current, name=f"{label} rewrite"))
        expect(denied(blocked, {403}), f"{label} catalog update was not 403", failures)
    carol_catalog = json_of(get_catalog(client, carol_cookie)) or {}
    expect(catalog_shape_ok(carol_catalog) and carol_catalog.get("name") == "ledger", "ledger catalog name mismatch", failures)
    ledger_saved = post_catalog(
        client,
        carol_cookie,
        "carol",
        "ledger",
        catalog_body(carol_catalog, name="Ledger catalog"),
    )
    expect(ledger_saved.status == 200, "ledger designer catalog update failed", failures)
    inventory = json_of(get_catalog(client, designer_cookie)) or {}
    expect(inventory.get("name") == current.get("name"), "foreign designer mutated inventory catalog", failures)
    expect(inventory.get("revision") == current.get("revision"), "foreign designer changed inventory catalog revision", failures)
    no_origin = client.request(
        "POST",
        "/api/catalog",
        body=catalog_body(current, name="no origin"),
        cookie=designer_cookie,
        origin=None,
    )
    expect(denied(no_origin, {400, 401, 403}), "catalog POST without Origin was not denied", failures)


def check_choice_and_form(client: Any, cookie: str, failures: list[str]) -> dict[str, Any]:
    form = get_form(client, cookie)
    revision = int(form.get("revision", 1))
    bad_choice = client.request(
        "POST",
        "/api/form",
        body=WEB["form_payload"](
            revision,
            "Inventory",
            [{"label": "Status", "kind": "choice", "required": False, "options": ["Only"]}],
        ),
        cookie=cookie,
        extra_headers=scope("alice", "inventory"),
    )
    expect(denied(bad_choice, {400, 422}), "choice with one option was not rejected", failures)
    dup_choice = client.request(
        "POST",
        "/api/form",
        body=WEB["form_payload"](
            revision,
            "Inventory",
            [{"label": "Status", "kind": "choice", "required": False, "options": ["Open", "Open"]}],
        ),
        cookie=cookie,
        extra_headers=scope("alice", "inventory"),
    )
    expect(denied(dup_choice, {400, 422}), "duplicate choice options were not rejected", failures)
    options_on_text = client.request(
        "POST",
        "/api/form",
        body=WEB["form_payload"](
            revision,
            "Inventory",
            [{"label": "Item", "kind": "text", "required": True, "options": ["A", "B"]}],
        ),
        cookie=cookie,
        extra_headers=scope("alice", "inventory"),
    )
    expect(denied(options_on_text, {400, 422}), "options on a text field were not rejected", failures)
    saved = save_form(client, cookie, FORM_FIELDS, "Inventory catalog", failures)
    fields = saved.get("fields") or []
    choice = next((field for field in fields if isinstance(field, dict) and field.get("kind") == "choice"), {})
    reference = next((field for field in fields if isinstance(field, dict) and field.get("kind") == "reference"), {})
    text = next((field for field in fields if isinstance(field, dict) and field.get("kind") == "text"), {})
    expect(choice.get("options") == ["Open", "Closed"], "choice options were not preserved", failures)
    expect("options" not in text and "options" not in reference, "non-choice field kept options", failures)
    return saved


def check_choice_values(client: Any, cookie: str, revision: int, failures: list[str]) -> None:
    ok = mutate(
        client,
        cookie,
        "alice",
        "inventory",
        {"op": "create", "revision": revision, "values": values("choice-ok", "Open")},
    )
    expect(ok.status == 200, "valid choice record create failed", failures)
    blank = mutate(
        client,
        cookie,
        "alice",
        "inventory",
        {"op": "create", "revision": revision, "values": values("choice-blank", None)},
    )
    expect(blank.status == 200, "optional blank choice was not accepted", failures)
    bad = mutate(
        client,
        cookie,
        "alice",
        "inventory",
        {"op": "create", "revision": revision, "values": values("choice-bad", "open")},
    )
    expect(denied(bad, {422}), "choice value that was not an exact option was not 422", failures)
    unknown = mutate(
        client,
        cookie,
        "alice",
        "inventory",
        {"op": "create", "revision": revision, "values": values("choice-unknown", "Pending")},
    )
    expect(denied(unknown, {422}), "unknown choice value was not 422", failures)


def check_reference_integrity(
    client: Any,
    cookie: str,
    carol_cookie: str,
    revision: int,
    failures: list[str],
) -> dict[str, Any]:
    parent = create_row(client, cookie, revision, "parent-row", failures, "Closed")
    child = create_row(client, cookie, revision, "child-row", failures, "Open", parent["id"])
    listed = all_records(client, cookie)
    stored = find_row(listed, child["id"])
    expect(stored.get("values") == values("child-row", "Open", parent["id"]), "same-app reference was not stored", failures)

    missing = mutate(
        client,
        cookie,
        "alice",
        "inventory",
        {"op": "create", "revision": revision, "values": values("missing-ref", "Open", 9_999_999)},
    )
    expect(denied(missing, {404, 422}), "missing reference was not rejected", failures)
    zero = mutate(
        client,
        cookie,
        "alice",
        "inventory",
        {"op": "create", "revision": revision, "values": values("zero-ref", "Open", 0)},
    )
    expect(denied(zero, {400, 422}), "non-positive reference was not rejected", failures)

    ledger_created = mutate(
        client,
        carol_cookie,
        "carol",
        "ledger",
        {"op": "create", "revision": 1, "values": ["ledger-only"]},
    )
    expect(ledger_created.status == 200, "ledger fixture create failed", failures)
    ledger_id = int((json_of(ledger_created) or {}).get("id") or 0)
    inventory_ids = {row.get("id") for row in all_records(client, cookie)}
    foreign_id = ledger_id if ledger_id not in inventory_ids else 8_888_888
    foreign = mutate(
        client,
        cookie,
        "alice",
        "inventory",
        {"op": "create", "revision": revision, "values": values("foreign-ref", "Open", foreign_id)},
    )
    expect(denied(foreign, {404, 422}), "foreign-app reference was not rejected", failures)

    blocked = mutate(
        client,
        cookie,
        "alice",
        "inventory",
        {"op": "delete", "id": parent["id"], "version": parent["version"], "revision": revision},
    )
    expect(denied(blocked, {409, 422}), "delete of a referenced record was not blocked", failures)
    still = find_row(all_records(client, cookie), parent["id"])
    expect(still.get("id") == parent["id"], "referenced parent disappeared after blocked delete", failures)

    updated = mutate(
        client,
        cookie,
        "alice",
        "inventory",
        {
            "op": "update",
            "id": child["id"],
            "version": child["version"],
            "revision": revision,
            "values": values("child-row", "Open", None),
        },
    )
    expect(updated.status == 200, "clearing a reference failed", failures)
    child["version"] = int((json_of(updated) or {}).get("version") or child["version"] + 1)
    deleted = mutate(
        client,
        cookie,
        "alice",
        "inventory",
        {"op": "delete", "id": parent["id"], "version": parent["version"], "revision": revision},
    )
    expect(deleted.status == 200, "unreferenced parent delete failed", failures)
    gone = find_row(all_records(client, cookie), parent["id"])
    expect(not gone, "deleted parent still listed", failures)
    return child


def check_export(
    client: Any,
    designer_cookie: str,
    viewer_cookie: str,
    failures: list[str],
) -> dict[str, Any]:
    bare = client.request("GET", "/api/export", origin=None)
    expect(denied(bare, {401}), "GET /api/export without session was not 401", failures)
    viewer = export_pkg(client, viewer_cookie)
    expect(viewer.status == 200, "viewer GET /api/export failed", failures)
    designer = export_pkg(client, designer_cookie)
    expect(designer.status == 200, "designer GET /api/export failed", failures)
    package = json_of(designer)
    expect(isinstance(package, dict), "export body was not JSON", failures)
    if not isinstance(package, dict):
        return {}
    expect(package.get("format") == "formalys.records.v1", "export format mismatch", failures)
    expect(package.get("app") == "inventory", "export app mismatch", failures)
    expect(WEB["fields_match"](package.get("fields"), FORM_FIELDS), "export fields mismatch", failures)
    rows = package.get("rows")
    expect(isinstance(rows, list), "export rows missing", failures)
    if isinstance(rows, list):
        ids = [row.get("id") for row in rows if isinstance(row, dict)]
        expect(ids == sorted(i for i in ids if isinstance(i, int)), "export rows were not ascending", failures)
        expect(len(rows) == record_total(client, designer_cookie), "export row count mismatch", failures)
        expect(len(rows) <= 100, "export returned more than 100 rows", failures)
        for row in rows:
            expect(isinstance(row, dict) and set(row) <= {"id", "values"}, "export row had extra keys", failures)
    blob = json.dumps(package, separators=(",", ":"), ensure_ascii=True)
    expect(len(blob.encode("utf-8")) <= 24000, "export package exceeded 24000 bytes", failures)
    lowered = blob.lower()
    expect("grant" not in lowered and "key" not in package, "export included keys or grants", failures)
    expect(AUDIT_MARK not in blob, "export included catalog description", failures)
    return package


def check_import_roundtrip(
    client: Any,
    cookie: str,
    viewer_cookie: str,
    revision: int,
    package: dict[str, Any],
    failures: list[str],
) -> None:
    source_rows = [row for row in (package.get("rows") or []) if isinstance(row, dict)]
    expect(bool(source_rows), "pre-import export had no rows", failures)
    parent = create_row(client, cookie, revision, "remap-parent", failures, "Closed")
    child = create_row(client, cookie, revision, "remap-child", failures, "Open", parent["id"])
    exported = json_of(export_pkg(client, cookie)) or {}
    expect(exported.get("app") == "inventory", "remap export app mismatch", failures)
    before = record_total(client, cookie)
    preview_denied = import_preview(client, viewer_cookie, "bob", "inventory", exported)
    expect(denied(preview_denied, {403}), "viewer import preview was not 403", failures)

    preview = import_preview(client, cookie, "alice", "inventory", exported)
    expect(preview.status == 200, "import preview failed", failures)
    preview_body = json_of(preview) or {}
    token = preview_body.get("token")
    expect(isinstance(token, str) and token, "import preview token missing", failures)
    expect(preview_body.get("count") == len(exported.get("rows") or []), "import preview count mismatch", failures)
    expect(record_total(client, cookie) == before, "import preview wrote rows", failures)

    applied = import_apply(client, cookie, "alice", "inventory", exported, str(token or ""))
    expect(applied.status == 200, "import apply failed", failures)
    applied_body = json_of(applied) or {}
    expect(applied_body == {"ok": True, "count": preview_body.get("count")}, "import apply reply mismatch", failures)
    after_rows = all_records(client, cookie)
    expect(record_total(client, cookie) == before + int(preview_body.get("count") or 0), "import did not append rows", failures)

    new_parents = [row for row in after_rows if (row.get("values") or [None])[0] == "remap-parent" and row.get("id") != parent["id"]]
    new_children = [row for row in after_rows if (row.get("values") or [None])[0] == "remap-child" and row.get("id") != child["id"]]
    expect(bool(new_parents) and bool(new_children), "imported remap rows missing", failures)
    if new_parents and new_children:
        new_parent_id = new_parents[-1].get("id")
        new_child_parent = (new_children[-1].get("values") or [None, None, None])[2]
        expect(new_child_parent == new_parent_id, "import did not remap reference IDs", failures)
        expect(new_child_parent != parent["id"] or new_parent_id == parent["id"], "import kept a stale source reference", failures)
        expect(new_parent_id != parent["id"], "import reused the source parent ID", failures)

    replay = import_apply(client, cookie, "alice", "inventory", exported, str(token or ""))
    expect(denied(replay, {409}), "import token replay was not 409", failures)
    expect(record_total(client, cookie) == before + int(preview_body.get("count") or 0), "replayed import wrote extra rows", failures)


def check_import_stale_invalid_foreign(
    client: Any,
    cookie: str,
    carol_cookie: str,
    other_client: Any,
    erin_cookie: str,
    revision: int,
    failures: list[str],
) -> None:
    package = json_of(export_pkg(client, cookie)) or {}
    preview = import_preview(client, cookie, "alice", "inventory", package)
    expect(preview.status == 200, "stale-import preview failed", failures)
    token = str((json_of(preview) or {}).get("token") or "")
    form = get_form(client, cookie)
    titled = client.request(
        "POST",
        "/api/form",
        body=WEB["form_payload"](int(form.get("revision", revision)), "Inventory catalog stale", list(form.get("fields") or FORM_FIELDS)),
        cookie=cookie,
        extra_headers=scope("alice", "inventory"),
    )
    expect(titled.status == 200, "title edit before stale import failed", failures)
    new_revision = int((json_of(titled) or {}).get("revision") or revision + 1)
    before = record_total(client, cookie)
    stale = import_apply(client, cookie, "alice", "inventory", package, token)
    expect(denied(stale, {409}), "stale import apply was not 409", failures)
    expect(record_total(client, cookie) == before, "stale import wrote rows", failures)

    fresh_pkg = json_of(export_pkg(client, cookie)) or {}
    invalids = []
    bad_format = dict(fresh_pkg)
    bad_format["format"] = "other.records.v1"
    invalids.append((bad_format, "wrong format"))
    dup = json.loads(json.dumps(fresh_pkg))
    if isinstance(dup.get("rows"), list) and dup["rows"]:
        dup["rows"].append(dict(dup["rows"][0]))
        invalids.append((dup, "duplicate source IDs"))
    bad_ref = json.loads(json.dumps(fresh_pkg))
    if isinstance(bad_ref.get("rows"), list):
        bad_ref["rows"].append({"id": 424242, "values": values("partial-ok", "Open", 9_999_999)})
        invalids.append((bad_ref, "broken import reference"))
    bad_type = json.loads(json.dumps(fresh_pkg))
    if isinstance(bad_type.get("rows"), list):
        bad_type["rows"].append({"id": 424243, "values": values("partial-type", "Nope")})
        invalids.append((bad_type, "invalid import choice"))
    missing_id = json.loads(json.dumps(fresh_pkg))
    if isinstance(missing_id.get("rows"), list):
        missing_id["rows"].append({"id": 0, "values": values("zero-id", "Open")})
        invalids.append((missing_id, "non-positive source ID"))
    for payload, label in invalids:
        before = record_total(client, cookie)
        resp = import_preview(client, cookie, "alice", "inventory", payload)
        expect(denied(resp, {400, 422}), f"invalid import {label} was not rejected", failures)
        expect(record_total(client, cookie) == before, f"invalid import {label} wrote partial rows", failures)

    foreign_pkg = dict(fresh_pkg)
    foreign_pkg["app"] = "ledger"
    before = record_total(client, cookie)
    foreign = import_preview(client, cookie, "alice", "inventory", foreign_pkg)
    expect(denied(foreign, {400, 403, 409, 422}), "foreign app package was not rejected", failures)
    expect(record_total(client, cookie) == before, "foreign package import wrote rows", failures)

    carol_before = record_total(client, carol_cookie)
    carol_import = import_preview(client, carol_cookie, "carol", "ledger", fresh_pkg)
    expect(denied(carol_import, {400, 403, 409, 422}), "ledger session imported inventory package", failures)
    expect(record_total(client, carol_cookie) == carol_before, "foreign app import wrote rows", failures)

    other_before = record_total(other_client, erin_cookie)
    cross = other_client.request("GET", "/api/export", cookie=cookie, origin=None)
    expect(denied(cross, {401}), "demo session exported from the other instance", failures)
    other_import = import_preview(other_client, erin_cookie, "erin", "inventory", fresh_pkg)
    expect(denied(other_import, {400, 403, 409, 422}), "other instance imported a mismatched inventory package", failures)
    expect(record_total(other_client, erin_cookie) == other_before, "other instance import wrote unexpected rows", failures)

    mismatch = client.request(
        "POST",
        "/api/import",
        body={"package": fresh_pkg},
        cookie=cookie,
        extra_headers=scope("bob", "inventory"),
    )
    expect(denied(mismatch, {412}), "import with mismatched scope was not 412", failures)
    expect(new_revision >= revision, "form revision did not advance", failures)


def check_export_limits(client: Any, cookie: str, failures: list[str]) -> None:
    form = get_form(client, cookie)
    revision = int(form.get("revision", 1))
    total = record_total(client, cookie)
    created = 0
    while total < 101 and created < 120:
        created += 1
        resp = mutate(
            client,
            cookie,
            "alice",
            "inventory",
            {"op": "create", "revision": revision, "values": values(f"limit-{created}", "Open")},
        )
        expect(resp.status == 200, "export-limit fixture create failed", failures)
        total = record_total(client, cookie)
    expect(total >= 101, "could not create enough rows for export max", failures)
    over = export_pkg(client, cookie)
    expect(denied(over, {400, 409, 413, 422}), "export of more than 100 rows was not denied", failures)


def check_readonly_catalog(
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
    server = WEB["Server"](exe, db, instance, env, origin, cert, key, host, port, context)
    servers.append(server)
    server.start()
    cookie = login_ok(server.client, designer_key, failures, "UAT designer")
    catalog = json_of(get_catalog(server.client, cookie)) or {}
    expect(catalog_shape_ok(catalog), "UAT GET /api/catalog failed", failures)
    blocked = post_catalog(server.client, cookie, "alice", "inventory", catalog_body(catalog, name="UAT rewrite"))
    expect(denied(blocked, {403}), "UAT catalog update was not 403", failures)
    exported = export_pkg(server.client, cookie)
    expect(exported.status == 200, "UAT GET /api/export failed", failures)
    preview = import_preview(server.client, cookie, "alice", "inventory", json_of(exported) or {})
    expect(denied(preview, {403}), "UAT import preview was not 403", failures)


def run_suite(exe: str) -> list[str]:
    failures: list[str] = []
    servers: list[Any] = []
    with tempfile.TemporaryDirectory(prefix="formalys-catalog-smoke-") as tmp:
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
            check_public_catalog_css(demo.client, failures)
            alice = login_ok(demo.client, alice_key, failures, "designer")
            bob = login_ok(demo.client, bob_key, failures, "viewer")
            dana = login_ok(demo.client, dana_key, failures, "admin")
            carol = login_ok(demo.client, carol_key, failures, "ledger designer")
            erin = login_ok(other.client, erin_key, failures, "other designer")
            form = get_form(demo.client, alice)
            expect(form.get("user") == "alice" and form.get("app") == "inventory", "GET /api/form identity mismatch", failures)
            catalog = check_catalog_read(demo.client, alice, failures)
            catalog = check_catalog_update(demo.client, alice, catalog, failures)
            check_catalog_stale(demo.client, alice, catalog, failures)
            check_catalog_invalid(demo.client, alice, catalog, failures)
            check_catalog_permission(demo.client, alice, bob, dana, carol, catalog, failures)
            saved = check_choice_and_form(demo.client, alice, failures)
            revision = int(saved.get("revision", 2))
            check_choice_values(demo.client, alice, revision, failures)
            check_reference_integrity(demo.client, alice, carol, revision, failures)
            package = check_export(demo.client, alice, bob, failures)
            if package:
                check_import_roundtrip(demo.client, alice, bob, revision, package, failures)
            check_import_stale_invalid_foreign(demo.client, alice, carol, other.client, erin, revision, failures)
            check_export_limits(demo.client, alice, failures)
            check_readonly_catalog(cli, root, tls, context, exe, servers, failures)
        finally:
            for server in reversed(servers):
                server.stop()
    return failures


def main(argv: list[str]) -> int:
    if len(argv) != 2 or argv[1] in {"-h", "--help"}:
        print("usage: catalog-smoke.py EXECUTABLE", file=sys.stderr)
        print("local synthetic HTTPS catalog smoke; tempdir; loopback; no live targets", file=sys.stderr)
        return 2 if len(argv) != 2 else 0
    exe = os.path.abspath(argv[1])
    if not os.path.isfile(exe) or not os.access(exe, os.X_OK):
        die(f"executable not found or not executable: {exe}")
    if not WEB["shutil_which_openssl"]():
        die("openssl is required")

    print("formalys local synthetic catalog smoke")
    print("scope: local tempdir loopback only; custom CA; no live targets")
    print(f"executable: {exe}")
    failures = run_suite(exe)
    if failures:
        print("summary: fail")
        for reason in failures:
            print(f"  check: {WEB['redact'](reason)}")
        return 1
    print("summary: pass")
    print("checks: catalog update stale permission, choice, same-app reference")
    print("        delete guard, JSON export preview apply ID remap,")
    print("        stale replay invalid foreign import, no partial data")
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv))
