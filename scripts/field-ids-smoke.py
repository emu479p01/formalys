#!/usr/bin/env python3
"""Local synthetic HTTPS smoke harness for the 0.17 stable field ID contract.

Reuses scripts/web-smoke.py via runpy. Python stdlib + openssl.
Loopback TLS only. Temporary directory. Never logs credentials.
Upgrade requires a schema-6 database made by the real v0.16.0 binary
from git archive. Record arrays, reports, CSV and JSON transfer stay
positional and follow the current form order.
"""

from __future__ import annotations

import copy
import csv
import io
import json
import os
import re
import runpy
import shutil
import sqlite3
import ssl
import subprocess
import sys
import tarfile
import tempfile
from pathlib import Path
from typing import Any
from urllib.parse import urlencode

WEB = runpy.run_path(str(Path(__file__).resolve().parent / "web-smoke.py"))

APP = "idsapp"
TITLE = "Field ID smoke form"
ID_RE = re.compile(r"^isv\.[A-Za-z0-9._:-]+$")
BOM = b"\xef\xbb\xbf"
LOCKED = "fields locked while records exist"
FIELDS = [
    {"label": "Name", "kind": "text", "required": True},
    {"label": "Colour", "kind": "choice", "required": False, "options": ["Red", "Blue"]},
    {"label": "Done", "kind": "checkbox", "required": False},
    {"label": "Parent", "kind": "reference", "required": False},
]
RENAMED_TITLE = "Field ID renamed form"
UPGRADE_NOTE = ""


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


def clone_fields(fields: list[dict[str, Any]]) -> list[dict[str, Any]]:
    return copy.deepcopy(fields)


def strip_ids(fields: Any) -> list[dict[str, Any]]:
    out: list[dict[str, Any]] = []
    if not isinstance(fields, list):
        return out
    for field in fields:
        if not isinstance(field, dict):
            continue
        item = {key: field[key] for key in ("label", "kind", "required") if key in field}
        if "options" in field:
            item["options"] = field.get("options")
        out.append(item)
    return out


def field_ids(fields: Any) -> list[str]:
    if not isinstance(fields, list):
        return []
    return [str(field.get("id") or "") for field in fields if isinstance(field, dict)]


def ids_ok(fields: Any) -> bool:
    ids = field_ids(fields)
    return bool(ids) and len(ids) == len(set(ids)) and all(ID_RE.fullmatch(item) for item in ids)


def get_form(client: Any, cookie: str) -> dict[str, Any]:
    payload = json_of(client.request("GET", "/api/form", cookie=cookie, origin=None))
    return payload if isinstance(payload, dict) else {}


def form_after(resp: Any, client: Any, cookie: str) -> dict[str, Any]:
    if getattr(resp, "status", 0) == 200:
        payload = json_of(resp)
        if isinstance(payload, dict) and isinstance(payload.get("fields"), list):
            return payload
    return get_form(client, cookie)


def save_form(
    client: Any,
    cookie: str,
    user: str,
    app: str,
    title: str,
    fields: list[dict[str, Any]],
) -> Any:
    form = get_form(client, cookie)
    return client.request(
        "POST",
        "/api/form",
        body=WEB["form_payload"](int(form.get("revision", 1)), title, fields),
        cookie=cookie,
        extra_headers=scope(user, app),
    )


def create_row(
    client: Any,
    cookie: str,
    user: str,
    app: str,
    revision: int,
    values: list[Any],
    failures: list[str],
    label: str,
) -> dict[str, Any]:
    created = client.request(
        "POST",
        "/api/records",
        body={"op": "create", "revision": revision, "values": values},
        cookie=cookie,
        extra_headers=scope(user, app),
    )
    expect(created.status == 200, f"{label} record create failed", failures)
    body = json_of(created) or {}
    rec_id = int(body.get("id") or 0)
    expect(rec_id > 0, f"{label} record id missing", failures)
    return {"id": rec_id, "version": int(body.get("version") or 0), "values": list(values)}


def all_records(client: Any, cookie: str) -> list[dict[str, Any]]:
    rows: list[dict[str, Any]] = []
    page = 1
    while page <= 40:
        resp = client.request(
            "GET",
            "/api/records?" + urlencode({"page": str(page)}),
            cookie=cookie,
            origin=None,
        )
        payload = json_of(resp) if resp.status == 200 else {}
        chunk = payload.get("records") if isinstance(payload, dict) else None
        if not isinstance(chunk, list) or not chunk:
            break
        rows.extend(row for row in chunk if isinstance(row, dict))
        total = int(payload.get("total") or 0) if isinstance(payload, dict) else 0
        if len(rows) >= total:
            break
        page += 1
    return rows


def record_snapshot(rows: list[dict[str, Any]]) -> list[tuple[Any, Any, Any]]:
    ordered = sorted(rows, key=lambda row: int(row.get("id") or 0))
    return [(row.get("id"), row.get("version"), row.get("values")) for row in ordered]


def report_body(client: Any, cookie: str) -> dict[str, Any]:
    payload = json_of(client.request("GET", "/api/report", cookie=cookie, origin=None))
    return payload if isinstance(payload, dict) else {}


def parse_csv(resp: Any) -> list[list[str]]:
    raw = resp.body if isinstance(getattr(resp, "body", None), (bytes, bytearray)) else b""
    payload = raw[len(BOM) :] if raw.startswith(BOM) else raw
    try:
        text = payload.decode("utf-8")
    except UnicodeDecodeError:
        return []
    try:
        return list(csv.reader(io.StringIO(text)))
    except csv.Error:
        return []


def sqlite_query(path: Path, sql: str) -> list[tuple[Any, ...]]:
    db = sqlite3.connect(f"file:{path}?mode=ro", uri=True)
    try:
        return list(db.execute(sql))
    finally:
        db.close()


def git_out(args: list[str], cwd: Path | None = None) -> str:
    proc = subprocess.run(
        ["git", *args],
        cwd=str(cwd) if cwd is not None else None,
        capture_output=True,
        text=True,
        timeout=30,
        check=False,
    )
    if proc.returncode != 0:
        return ""
    return proc.stdout.strip()


def cargo_bin() -> str | None:
    found = shutil.which("cargo")
    if found:
        return found
    home = Path.home() / ".cargo" / "bin" / "cargo"
    return str(home) if home.is_file() else None


def obtain_v016(root: Path) -> str | None:
    env_bin = os.environ.get("FORMALYS_V016", "").strip()
    if env_bin and os.path.isfile(env_bin) and os.access(env_bin, os.X_OK):
        return os.path.abspath(env_bin)
    cargo = cargo_bin()
    repo = Path(__file__).resolve().parent.parent
    if cargo is None or not git_out(["rev-parse", "--verify", "v0.16.0"], repo):
        return None
    src = root / "v016-src"
    target = root / "v016-target"
    binary = target / "debug" / "formalys-web"
    try:
        archived = subprocess.run(
            ["git", "archive", "--format=tar", "v0.16.0"],
            cwd=str(repo),
            capture_output=True,
            timeout=30,
            check=False,
        )
        if archived.returncode != 0 or not archived.stdout:
            return None
        src.mkdir(parents=True, exist_ok=True)
        with tarfile.open(fileobj=io.BytesIO(archived.stdout), mode="r:") as tf:
            tf.extractall(src, filter="data")
        env = os.environ.copy()
        env["CARGO_TARGET_DIR"] = str(target)
        built = subprocess.run(
            [cargo, "build", "--bin", "formalys-web"],
            cwd=str(src),
            capture_output=True,
            text=True,
            timeout=300,
            check=False,
            env=env,
        )
        if built.returncode != 0 or not binary.is_file():
            return None
        return str(binary)
    except (OSError, subprocess.TimeoutExpired, tarfile.TarError):
        return None


def history_titles(client: Any, cookie: str) -> list[tuple[Any, Any]]:
    payload = json_of(client.request("GET", "/api/history?page=1", cookie=cookie, origin=None)) or {}
    items = payload.get("items") if isinstance(payload, dict) else None
    if not isinstance(items, list):
        return []
    return [(item.get("revision"), item.get("title")) for item in items if isinstance(item, dict)]


def listed_views(client: Any, cookie: str) -> list[dict[str, Any]]:
    payload = json_of(client.request("GET", "/api/views", cookie=cookie, origin=None))
    views = payload.get("views") if isinstance(payload, dict) else None
    if not isinstance(views, list):
        return []
    return [item for item in views if isinstance(item, dict)]


def check_positional_readers(
    client: Any,
    cookie: str,
    fields: list[dict[str, Any]],
    rows: list[dict[str, Any]],
    failures: list[str],
    label: str,
) -> None:
    listed = {int(row["id"]): row for row in all_records(client, cookie) if isinstance(row.get("id"), int)}
    for row in rows:
        got = listed.get(int(row["id"]), {})
        expect(got.get("values") == row.get("values"), f"{label} record {row['id']} values mismatch", failures)
        expect(got.get("version") == row.get("version"), f"{label} record {row['id']} version mismatch", failures)
        expect(
            isinstance(got.get("values"), list) and len(got.get("values") or []) == len(fields),
            f"{label} record {row['id']} width mismatch",
            failures,
        )

    report = report_body(client, cookie)
    expect(WEB["fields_match"](report.get("fields"), fields), f"{label} report fields mismatch", failures)
    reported = {int(row["id"]): row for row in (report.get("rows") or []) if isinstance(row, dict) and isinstance(row.get("id"), int)}
    for row in rows:
        expect(
            (reported.get(int(row["id"])) or {}).get("values") == row.get("values"),
            f"{label} report row {row['id']} values mismatch",
            failures,
        )

    csv_resp = client.request("GET", "/api/report.csv", cookie=cookie, origin=None)
    expect(csv_resp.status == 200, f"{label} GET /api/report.csv failed", failures)
    table = parse_csv(csv_resp)
    expect(bool(table), f"{label} CSV did not parse", failures)
    if table:
        expect(table[0] == ["ID"] + [str(field["label"]) for field in fields], f"{label} CSV header mismatch", failures)

    exported = json_of(client.request("GET", "/api/export", cookie=cookie, origin=None)) or {}
    expect(exported.get("format") == "formalys.records.v1", f"{label} export format mismatch", failures)
    expect(WEB["fields_match"](exported.get("fields"), fields), f"{label} export fields mismatch", failures)
    exported_rows = exported.get("rows") if isinstance(exported.get("rows"), list) else []
    by_id = {int(row["id"]): row for row in exported_rows if isinstance(row, dict) and isinstance(row.get("id"), int)}
    for row in rows:
        expect(
            (by_id.get(int(row["id"])) or {}).get("values") == row.get("values"),
            f"{label} export row {row['id']} values mismatch",
            failures,
        )


def seed_legacy(
    exe: str,
    db: Path,
    instance: str,
    origin: str,
    cert: Path,
    key: Path,
    host: str,
    port: int,
    context: ssl.SSLContext,
    failures: list[str],
) -> dict[str, Any]:
    cli = WEB["Cli"](exe)
    cli.init(db, instance, "DEV", origin)
    designer_key = cli.issue(db, instance, "DEV", origin, "alice", "designer", APP)
    server = WEB["Server"](exe, db, instance, "DEV", origin, cert, key, host, port, context)
    try:
        server.start()
        cookie = login_ok(server.client, designer_key, failures, "v0.16 designer")
        starter = get_form(server.client, cookie)
        expect(all("id" not in field for field in (starter.get("fields") or []) if isinstance(field, dict)), "v0.16 starter fields already had ids", failures)
        saved = save_form(server.client, cookie, "alice", APP, TITLE, clone_fields(FIELDS))
        expect(saved.status == 200, "v0.16 form save failed", failures)
        form = json_of(saved) or {}
        expect(WEB["fields_match"](form.get("fields"), FIELDS), "v0.16 saved fields mismatch", failures)
        expect(all("id" not in field for field in (form.get("fields") or []) if isinstance(field, dict)), "v0.16 saved fields gained ids", failures)
        revision = int(form.get("revision") or 2)
        parent = create_row(server.client, cookie, "alice", APP, revision, ["parent-keep", "Red", True, None], failures, "parent")
        child = create_row(
            server.client,
            cookie,
            "alice",
            APP,
            revision,
            ["child-keep", "Blue", False, parent["id"]],
            failures,
            "child",
        )
        updated = server.client.request(
            "POST",
            "/api/records",
            body={
                "op": "update",
                "id": child["id"],
                "version": child["version"],
                "revision": revision,
                "values": ["child-keep", "Blue", True, parent["id"]],
            },
            cookie=cookie,
            extra_headers=scope("alice", APP),
        )
        expect(updated.status == 200, "v0.16 record update failed", failures)
        child["version"] = int((json_of(updated) or {}).get("version") or 0)
        child["values"] = ["child-keep", "Blue", True, parent["id"]]
        renamed = save_form(server.client, cookie, "alice", APP, RENAMED_TITLE, clone_fields(FIELDS))
        expect(renamed.status == 200, "v0.16 title save failed", failures)
        view = server.client.request(
            "POST",
            "/api/views",
            body={
                "op": "create",
                "name": "Red rows",
                "q": "",
                "sort": {"by": 0, "dir": "asc"},
                "filter": {"field": 1, "value": "Red"},
            },
            cookie=cookie,
            extra_headers=scope("alice", APP),
        )
        expect(view.status == 200, "v0.16 saved view create failed", failures)
        view_id = int((json_of(view) or {}).get("id") or 0)
        expect(view_id > 0, "v0.16 saved view id missing", failures)
        rows = all_records(server.client, cookie)
        expect(len(rows) == 2, "v0.16 did not keep two seed records", failures)
        history = history_titles(server.client, cookie)
        expect(any(title == RENAMED_TITLE for _, title in history), "v0.16 history missing renamed title", failures)
        return {
            "key": designer_key,
            "parent": parent,
            "child": child,
            "view_id": view_id,
            "history": history,
            "revision": int((json_of(renamed) or {}).get("revision") or revision),
        }
    finally:
        server.stop()


def check_ids_on_form(form: dict[str, Any], failures: list[str], label: str) -> list[dict[str, Any]]:
    fields = form.get("fields") if isinstance(form.get("fields"), list) else []
    expect(ids_ok(fields), f"{label} fields lacked unique isv.* ids", failures)
    expect(WEB["fields_match"](fields, FIELDS), f"{label} field cores mismatch", failures)
    return [field for field in fields if isinstance(field, dict)]


def refuse_save(
    client: Any,
    cookie: str,
    title: str,
    fields: list[dict[str, Any]],
    before: dict[str, Any],
    before_rows: list[tuple[Any, Any, Any]],
    failures: list[str],
    label: str,
    allowed: set[int],
) -> None:
    refused = save_form(client, cookie, "alice", APP, title, fields)
    expect(denied(refused, allowed), f"{label} was not refused", failures)
    after = get_form(client, cookie)
    expect(after.get("revision") == before.get("revision"), f"{label} changed the form revision", failures)
    expect(after.get("fields") == before.get("fields"), f"{label} changed the form fields", failures)
    expect(record_snapshot(all_records(client, cookie)) == before_rows, f"{label} changed stored records", failures)


def check_upgrade(
    exe: str,
    root: Path,
    tls: Path,
    context: ssl.SSLContext,
    servers: list[Any],
    failures: list[str],
) -> None:
    global UPGRADE_NOTE
    host = "ids.test"
    port = WEB["free_port"]()
    origin = WEB["origin_for"](host, port)
    cert, key = WEB["write_server_cert"](tls, tls / "ca.pem", host)
    db = root / "upgrade.db"
    v016 = obtain_v016(root)
    expect(bool(v016), "v0.16.0 binary was not built from git archive", failures)
    if not v016:
        UPGRADE_NOTE = "upgrade: v0.16.0 binary was not built"
        return

    UPGRADE_NOTE = "upgrade: schema 6 from v0.16.0 binary"
    seeded = seed_legacy(v016, db, "ids", origin, cert, key, host, port, context, failures)
    version = sqlite_query(db, "PRAGMA user_version")
    expect(version == [(6,)], f"v0.16 database user_version was {version}", failures)
    stored_form = sqlite_query(db, f"SELECT body FROM forms WHERE app='{APP}'")
    if stored_form:
        try:
            body = json.loads(stored_form[0][0])
        except (TypeError, json.JSONDecodeError):
            body = {}
        fields = body.get("fields") if isinstance(body, dict) else None
        expect(
            isinstance(fields, list) and all(isinstance(field, dict) and "id" not in field for field in fields),
            "v0.16 stored form already had field ids",
            failures,
        )
    records_before = sqlite_query(db, "SELECT id,app,version,body FROM records ORDER BY id")
    history_before = sqlite_query(db, "SELECT app,revision,body FROM form_history ORDER BY app,revision")
    views_before = sqlite_query(db, "SELECT id,app,name,query,revision FROM saved_views ORDER BY id")

    server = WEB["Server"](exe, db, "ids", "DEV", origin, cert, key, host, port, context)
    servers.append(server)
    server.start()
    cookie = login_ok(server.client, seeded["key"], failures, "upgraded designer")
    form = get_form(server.client, cookie)
    fields = check_ids_on_form(form, failures, "upgraded")
    expect(form.get("title") == RENAMED_TITLE, "upgrade lost the form title", failures)
    expect(form.get("revision") == seeded["revision"], "upgrade changed the form revision", failures)

    parent = seeded["parent"]
    child = seeded["child"]
    after_rows = all_records(server.client, cookie)
    expect(
        record_snapshot(after_rows)
        == record_snapshot(
            [
                {"id": parent["id"], "version": parent["version"], "values": parent["values"]},
                {"id": child["id"], "version": child["version"], "values": child["values"]},
            ]
        ),
        "upgrade lost or changed records",
        failures,
    )
    child_row = next((row for row in after_rows if row.get("id") == child["id"]), {})
    expect((child_row.get("values") or [None, None, None, None])[3] == parent["id"], "upgrade lost the child reference", failures)

    history = history_titles(server.client, cookie)
    expect(history == seeded["history"] or set(history) >= set(seeded["history"]), "upgrade lost form history", failures)
    detail = json_of(server.client.request("GET", "/api/history?revision=2", cookie=cookie, origin=None)) or {}
    expect(WEB["fields_match"](detail.get("fields"), FIELDS), "upgrade history revision 2 fields mismatch", failures)

    views = listed_views(server.client, cookie)
    match = next((item for item in views if item.get("id") == seeded["view_id"]), {})
    expect(bool(match), "upgrade lost the saved view", failures)
    expect(match.get("valid") is True, "upgraded saved view was not valid", failures)
    expect(match.get("sort") == {"by": 0, "dir": "asc"}, "upgraded view sort wire mismatch", failures)
    expect(match.get("filter") == {"field": 1, "value": "Red"}, "upgraded view filter wire mismatch", failures)
    filtered = json_of(
        server.client.request(
            "GET",
            "/api/records?" + urlencode({"page": "1", "field": "1", "value": "Red", "sort": "0", "dir": "asc"}),
            cookie=cookie,
            origin=None,
        )
    ) or {}
    filtered_ids = [row.get("id") for row in (filtered.get("records") or []) if isinstance(row, dict)]
    expect(parent["id"] in filtered_ids and child["id"] not in filtered_ids, "upgraded positional view query mismatch", failures)

    check_positional_readers(
        server.client,
        cookie,
        FIELDS,
        [
            {"id": parent["id"], "version": parent["version"], "values": parent["values"]},
            {"id": child["id"], "version": child["version"], "values": child["values"]},
        ],
        failures,
        "upgraded",
    )

    # Legacy ID-free clients can still save the same field order.
    legacy = save_form(server.client, cookie, "alice", APP, RENAMED_TITLE, clone_fields(FIELDS))
    expect(legacy.status == 200, "legacy ID-free save after upgrade failed", failures)
    legacy_form = form_after(legacy, server.client, cookie)
    expect(field_ids(legacy_form.get("fields")) == field_ids(fields), "legacy save changed persisted field ids", failures)

    current = get_form(server.client, cookie)
    current_fields = [field for field in (current.get("fields") or []) if isinstance(field, dict)]
    before_rows = record_snapshot(all_records(server.client, cookie))
    expect(len(current_fields) >= 2, "upgraded form did not keep enough fields for reorder checks", failures)
    if len(current_fields) < 2:
        server.stop()
        return

    # Detectable ID-free shuffle with records stays refused.
    shuffled = strip_ids([current_fields[1], current_fields[0], *current_fields[2:]])
    refused_legacy = save_form(server.client, cookie, "alice", APP, RENAMED_TITLE, shuffled)
    expect(denied(refused_legacy, {409}), "legacy ID-free reorder was not 409", failures)
    expect(error_text(refused_legacy) == LOCKED, f"legacy reorder error was {error_text(refused_legacy)!r}", failures)
    after_legacy = get_form(server.client, cookie)
    expect(after_legacy.get("revision") == current.get("revision"), "legacy ID-free reorder changed the form revision", failures)
    expect(after_legacy.get("fields") == current.get("fields"), "legacy ID-free reorder changed the form fields", failures)
    expect(record_snapshot(all_records(server.client, cookie)) == before_rows, "legacy ID-free reorder changed stored records", failures)
    current = after_legacy

    # Invalid / ambiguous IDs.
    dup = clone_fields(current_fields)
    if len(dup) >= 2:
        dup[1]["id"] = dup[0].get("id")
    refuse_save(server.client, cookie, RENAMED_TITLE, dup, current, before_rows, failures, "duplicate field ids", {409, 422})

    unknown = clone_fields(current_fields)
    unknown[0]["id"] = "isv.does-not-exist"
    refuse_save(server.client, cookie, RENAMED_TITLE, unknown, current, before_rows, failures, "unknown field id", {409, 422})

    invalid = clone_fields(current_fields)
    invalid[0]["id"] = "loc.not-issued"
    refuse_save(server.client, cookie, RENAMED_TITLE, invalid, current, before_rows, failures, "invalid field id namespace", {409, 422})

    empty = clone_fields(current_fields)
    empty[0]["id"] = ""
    refuse_save(server.client, cookie, RENAMED_TITLE, empty, current, before_rows, failures, "empty field id", {409, 422})

    mixed = clone_fields(current_fields)
    mixed[0].pop("id", None)
    refuse_save(server.client, cookie, RENAMED_TITLE, mixed, current, before_rows, failures, "mixed id and id-free fields", {409, 422})

    # ID-aware rename keeps ids and record arrays.
    renamed_fields = clone_fields(current_fields)
    renamed_fields[0]["label"] = "Item"
    renamed = save_form(server.client, cookie, "alice", APP, RENAMED_TITLE, renamed_fields)
    expect(renamed.status == 200, "ID-aware rename failed", failures)
    renamed_form = form_after(renamed, server.client, cookie)
    expect(field_ids(renamed_form.get("fields")) == field_ids(current_fields), "rename changed field ids", failures)
    expect((renamed_form.get("fields") or [{}])[0].get("label") == "Item", "rename did not persist the new label", failures)
    expect(record_snapshot(all_records(server.client, cookie)) == before_rows, "rename changed record arrays", failures)

    # ID-aware reorder remaps positional arrays, reports, CSV, export and views.
    current = get_form(server.client, cookie)
    current_fields = [field for field in (current.get("fields") or []) if isinstance(field, dict)]
    reordered = [current_fields[1], current_fields[0], *current_fields[2:]]
    moved = save_form(server.client, cookie, "alice", APP, RENAMED_TITLE, reordered)
    expect(moved.status == 200, "ID-aware reorder failed", failures)
    moved_form = form_after(moved, server.client, cookie)
    expect(field_ids(moved_form.get("fields")) == [current_fields[1].get("id"), current_fields[0].get("id"), *[field.get("id") for field in current_fields[2:]]], "reorder did not keep field ids", failures)
    expect([field.get("label") for field in (moved_form.get("fields") or [])] == ["Colour", "Item", "Done", "Parent"], "reorder labels mismatch", failures)

    stale_headers = {**scope("alice", APP), "X-Formalys-Form-Revision": str(current["revision"])}
    for target in ("/api/records?sort=0", "/api/report?sort=0", "/api/report.csv?sort=0", "/api/report/summary"):
        stale = server.client.request("GET", target, cookie=cookie, extra_headers=stale_headers, origin=None)
        expect(stale.status == 409, f"{target} accepted stale field positions", failures)
    stale_view = server.client.request(
        "POST",
        "/api/views",
        body={"op": "create", "name": "Stale sort", "q": "", "sort": {"by": 0, "dir": "asc"}, "filter": None},
        cookie=cookie,
        extra_headers=stale_headers,
    )
    expect(stale_view.status == 409, "creating a view accepted stale field positions", failures)
    stale_view_body = server.client.request(
        "POST",
        "/api/views",
        body={"op": "create", "name": "Stale sort", "revision": current["revision"], "q": "", "sort": {"by": 0, "dir": "asc"}, "filter": None},
        cookie=cookie,
        extra_headers=scope("alice", APP),
    )
    expect(stale_view_body.status == 409, "view creation ignored its body revision", failures)

    remapped_parent = ["Red", "parent-keep", True, None]
    remapped_child = ["Blue", "child-keep", True, parent["id"]]
    remapped_rows = [
        {"id": parent["id"], "version": parent["version"], "values": remapped_parent},
        {"id": child["id"], "version": child["version"], "values": remapped_child},
    ]
    check_positional_readers(server.client, cookie, strip_ids(moved_form.get("fields")), remapped_rows, failures, "reordered")

    views = listed_views(server.client, cookie)
    match = next((item for item in views if item.get("id") == seeded["view_id"]), {})
    expect(match.get("valid") is True, "saved view became invalid after ID-aware reorder", failures)
    expect(match.get("filter") == {"field": 0, "value": "Red"}, f"reordered view filter wire was {match.get('filter')!r}", failures)
    expect(match.get("sort") == {"by": 1, "dir": "asc"}, f"reordered view sort wire was {match.get('sort')!r}", failures)
    filtered = json_of(
        server.client.request(
            "GET",
            "/api/records?" + urlencode({"page": "1", "field": "0", "value": "Red", "sort": "1", "dir": "asc"}),
            cookie=cookie,
            origin=None,
        )
    ) or {}
    filtered_ids = [row.get("id") for row in (filtered.get("records") or []) if isinstance(row, dict)]
    expect(parent["id"] in filtered_ids and child["id"] not in filtered_ids, "reordered positional view query mismatch", failures)

    for source_form, expected_rows in ((renamed_form, before_rows), (moved_form, record_snapshot(remapped_rows))):
        current = get_form(server.client, cookie)
        restored = server.client.request(
            "POST",
            "/api/restore",
            body={"revision": current["revision"], "source": source_form["revision"]},
            cookie=cookie,
            extra_headers=scope("alice", APP),
        )
        expect(restored.status == 200, "compatible restore after reorder failed", failures)
        restored_form = form_after(restored, server.client, cookie)
        expect(field_ids(restored_form.get("fields")) == field_ids(source_form.get("fields")), "restore changed field identities", failures)
        expect(
            record_snapshot(all_records(server.client, cookie)) == expected_rows,
            "restore attached record values to the wrong fields",
            failures,
        )

    # Optional field insertion with records, ID-aware, anywhere.
    current = get_form(server.client, cookie)
    current_fields = [field for field in (current.get("fields") or []) if isinstance(field, dict)]
    inserted = [current_fields[0], {"label": "Note", "kind": "text", "required": False}, *current_fields[1:]]
    added = save_form(server.client, cookie, "alice", APP, RENAMED_TITLE, inserted)
    expect(added.status == 200, "ID-aware optional insertion failed", failures)
    added_form = form_after(added, server.client, cookie)
    added_fields = [field for field in (added_form.get("fields") or []) if isinstance(field, dict)]
    expect(ids_ok(added_fields), "inserted form lacked unique isv.* ids", failures)
    expect(
        len(added_fields) > 1 and added_fields[1].get("id") not in field_ids(current_fields),
        "inserted field reused an existing id",
        failures,
    )
    padded_parent = ["Red", None, "parent-keep", True, None]
    padded_child = ["Blue", None, "child-keep", True, parent["id"]]
    check_positional_readers(
        server.client,
        cookie,
        strip_ids(added_fields),
        [
            {"id": parent["id"], "version": parent["version"], "values": padded_parent},
            {"id": child["id"], "version": child["version"], "values": padded_child},
        ],
        failures,
        "inserted",
    )

    # The older revision lacks the optional field, so restoring it is a removal.
    current = get_form(server.client, cookie)
    source = int(legacy_form.get("revision") or 0)
    restored = server.client.request(
        "POST",
        "/api/restore",
        body={"revision": int(current.get("revision") or 0), "source": source},
        cookie=cookie,
        extra_headers=scope("alice", APP),
    )
    # Restoring a revision without the inserted optional field is a removal and stays 409.
    expect(denied(restored, {409}), "restore that drops the inserted field was not 409", failures)

    server.stop()
    version = sqlite_query(db, "PRAGMA user_version")
    expect(version == [(10,)], f"upgraded user_version was {version}", failures)
    records_after = sqlite_query(db, "SELECT id,app,version,body FROM records ORDER BY id")
    expect(
        [(row[0], row[1], row[2]) for row in records_after] == [(row[0], row[1], row[2]) for row in records_before],
        "upgrade changed stored record ids or versions",
        failures,
    )
    expected_values = {parent["id"]: padded_parent, child["id"]: padded_child}
    ids = field_ids(added_fields)
    for record_id, _, _, raw in records_after:
        body = json.loads(raw)
        expect(
            isinstance(body, dict)
            and set(body) <= set(ids)
            and [body.get(field_id) for field_id in ids] == expected_values[record_id],
            f"record {record_id} was not stored by field ID",
            failures,
        )
    history_after = {
        (app, revision): json.loads(body)
        for app, revision, body in sqlite_query(db, "SELECT app,revision,body FROM form_history ORDER BY app,revision")
    }
    for app, revision, raw in history_before:
        snapshot = history_after.get((app, revision), {})
        before = json.loads(raw)
        expect(ids_ok(snapshot.get("fields")), f"historical revision {revision} lacks field IDs", failures)
        snapshot["fields"] = strip_ids(snapshot.get("fields"))
        expect(snapshot == before, f"upgrade changed content of historical revision {revision}", failures)
    views_after = sqlite_query(db, "SELECT id,app,name FROM saved_views ORDER BY id")
    expect(
        [(row[0], row[1], row[2]) for row in views_after] == [(row[0], row[1], row[2]) for row in views_before],
        "upgrade changed saved view identity",
        failures,
    )


def run_suite(exe: str) -> list[str]:
    failures: list[str] = []
    servers: list[Any] = []
    with tempfile.TemporaryDirectory(prefix="formalys-field-ids-smoke-") as tmp:
        root = Path(tmp)
        tls = root / "tls"
        tls.mkdir()
        WEB["write_ca"](tls)
        context = WEB["ssl_context"](tls / "ca.pem")
        try:
            check_upgrade(exe, root, tls, context, servers, failures)
        except Exception as exc:
            failures.append(f"smoke crashed: {type(exc).__name__}")
        finally:
            for item in reversed(servers):
                item.stop()
    return failures


def main(argv: list[str]) -> int:
    if len(argv) != 2 or argv[1] in {"-h", "--help"}:
        print("usage: field-ids-smoke.py EXECUTABLE", file=sys.stderr)
        print("local synthetic HTTPS field ID smoke; tempdir; loopback; no live targets", file=sys.stderr)
        return 2 if len(argv) != 2 else 0
    exe = os.path.abspath(argv[1])
    if not os.path.isfile(exe) or not os.access(exe, os.X_OK):
        die(f"executable not found or not executable: {exe}")
    if not WEB["shutil_which_openssl"]():
        die("openssl is required")

    print("formalys local synthetic field ID smoke")
    print("scope: local tempdir loopback only; custom CA; no live targets")
    print(f"executable: {exe}")
    failures = run_suite(exe)
    if UPGRADE_NOTE:
        print(UPGRADE_NOTE)
    if failures:
        print("summary: fail")
        for reason in failures:
            print(f"  check: {WEB['redact'](reason)}")
        return 1
    print("summary: pass")
    print("checks: schema-6 v0.16 upgrade, preserved records/history/views,")
    print("        isv.* ids, ID-aware rename/reorder/insert, positional readers,")
    print("        legacy ID-free contract, invalid ID rejection")
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv))
