#!/usr/bin/env python3
"""Local synthetic HTTPS smoke harness for the 0.16 compatible form evolution contract.

Reuses scripts/web-smoke.py via runpy. Python stdlib + openssl.
Loopback TLS only. Temporary directory. Never logs credentials.
"""

from __future__ import annotations

import copy
import csv
import io
import os
import runpy
import ssl
import sys
import tempfile
from pathlib import Path
from typing import Any
from urllib.parse import urlencode

WEB = runpy.run_path(str(Path(__file__).resolve().parent / "web-smoke.py"))

APP = "evolveapp"
TITLE = "Evolve smoke form"
LOCKED = "fields locked while records exist"
BOM = b"\xef\xbb\xbf"
BASE_FIELDS = [
    {"label": "Name", "kind": "text", "required": True},
    {"label": "Colour", "kind": "choice", "required": False, "options": ["Red", "Blue"]},
    {"label": "Done", "kind": "checkbox", "required": True},
    {"label": "Note", "kind": "text", "required": False},
]
OLD_ROWS = [
    ["alpha-keep", "Red", True, None],
    ["beta-keep", None, True, "keep-note"],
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


def get_form(client: Any, cookie: str) -> dict[str, Any]:
    payload = json_of(client.request("GET", "/api/form", cookie=cookie, origin=None))
    return payload if isinstance(payload, dict) else {}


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


def restore(
    client: Any,
    cookie: str,
    user: str,
    app: str,
    revision: int,
    source: int,
) -> Any:
    return client.request(
        "POST",
        "/api/restore",
        body={"revision": revision, "source": source},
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


def report_rows(client: Any, cookie: str) -> list[dict[str, Any]]:
    payload = json_of(client.request("GET", "/api/report", cookie=cookie, origin=None))
    rows = payload.get("rows") if isinstance(payload, dict) else None
    if not isinstance(rows, list):
        return []
    return [row for row in rows if isinstance(row, dict)]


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


def csv_cell(kind: str, value: Any) -> str:
    if value is None:
        return ""
    if kind == "checkbox":
        return "Yes" if value is True else "No"
    return str(value)


def listed_views(client: Any, cookie: str) -> list[dict[str, Any]]:
    payload = json_of(client.request("GET", "/api/views", cookie=cookie, origin=None))
    views = payload.get("views") if isinstance(payload, dict) else None
    if not isinstance(views, list):
        return []
    return [item for item in views if isinstance(item, dict)]


def accept_save(
    client: Any,
    cookie: str,
    title: str,
    fields: list[dict[str, Any]],
    failures: list[str],
    label: str,
) -> dict[str, Any]:
    before = get_form(client, cookie)
    saved = save_form(client, cookie, "alice", APP, title, fields)
    expect(saved.status == 200, f"{label} was not accepted", failures)
    payload = json_of(saved) or {}
    expect(WEB["fields_match"](payload.get("fields"), fields), f"{label} saved fields mismatch", failures)
    expect(payload.get("title") == title, f"{label} saved title mismatch", failures)
    expect(
        int(payload.get("revision") or 0) == int(before.get("revision") or 0) + 1,
        f"{label} did not advance the form revision",
        failures,
    )
    return payload if isinstance(payload, dict) else get_form(client, cookie)


def refuse_save(
    client: Any,
    cookie: str,
    title: str,
    fields: list[dict[str, Any]],
    before_form: dict[str, Any],
    before_rows: list[tuple[Any, Any, Any]],
    failures: list[str],
    label: str,
) -> None:
    refused = save_form(client, cookie, "alice", APP, title, fields)
    expect(denied(refused, {409}), f"{label} was not 409", failures)
    expect(error_text(refused) == LOCKED, f"{label} error was {error_text(refused)!r}", failures)
    after = get_form(client, cookie)
    expect(after.get("revision") == before_form.get("revision"), f"{label} changed the form revision", failures)
    expect(after.get("fields") == before_form.get("fields"), f"{label} changed the form fields", failures)
    expect(after.get("title") == before_form.get("title"), f"{label} changed the form title", failures)
    expect(record_snapshot(all_records(client, cookie)) == before_rows, f"{label} changed stored records", failures)


def check_old_rows_padded(
    client: Any,
    cookie: str,
    old_ids: set[int],
    width: int,
    fields: list[dict[str, Any]],
    failures: list[str],
) -> None:
    listed = all_records(client, cookie)
    old = [row for row in listed if row.get("id") in old_ids]
    expect(len(old) == len(old_ids), "old records missing from /api/records", failures)
    for row in old:
        values = row.get("values") if isinstance(row.get("values"), list) else []
        expect(len(values) == width, f"record {row.get('id')} /api/records width mismatch", failures)
        expect(values[len(BASE_FIELDS) :] == [None] * (width - len(BASE_FIELDS)), f"record {row.get('id')} new columns were not null", failures)

    reported = report_rows(client, cookie)
    old_report = [row for row in reported if row.get("id") in old_ids]
    expect(len(old_report) == len(old_ids), "old records missing from /api/report", failures)
    for row in old_report:
        values = row.get("values") if isinstance(row.get("values"), list) else []
        expect(len(values) == width, f"record {row.get('id')} /api/report width mismatch", failures)
        expect(values[len(BASE_FIELDS) :] == [None] * (width - len(BASE_FIELDS)), f"record {row.get('id')} report new columns were not null", failures)

    csv_resp = client.request("GET", "/api/report.csv", cookie=cookie, origin=None)
    expect(csv_resp.status == 200, "GET /api/report.csv failed", failures)
    table = parse_csv(csv_resp)
    expect(bool(table), "/api/report.csv did not parse", failures)
    if table:
        expect(table[0] == ["ID"] + [str(field["label"]) for field in fields], "/api/report.csv header mismatch", failures)
        by_id = {row[0]: row for row in table[1:] if row}
        for rec in old:
            line = by_id.get(str(rec.get("id")))
            expect(line is not None, f"record {rec.get('id')} missing from /api/report.csv", failures)
            if line is None:
                continue
            expect(len(line) == width + 1, f"record {rec.get('id')} CSV width mismatch", failures)
            values = rec.get("values") if isinstance(rec.get("values"), list) else []
            for index, field in enumerate(fields):
                want = csv_cell(str(field.get("kind") or ""), values[index] if index < len(values) else None)
                got = line[index + 1] if index + 1 < len(line) else None
                expect(got == want, f"record {rec.get('id')} CSV column {index} mismatch", failures)
            for index in range(len(BASE_FIELDS), width):
                got = line[index + 1] if index + 1 < len(line) else None
                expect(got == "", f"record {rec.get('id')} CSV new column {index} was not blank", failures)


def check_view_valid(client: Any, cookie: str, view_id: int, failures: list[str], label: str) -> None:
    views = listed_views(client, cookie)
    match = next((item for item in views if item.get("id") == view_id), {})
    expect(bool(match), f"{label} saved view missing", failures)
    expect(match.get("valid") is True, f"{label} saved view was not valid", failures)
    listed = client.request(
        "GET",
        "/api/records?"
        + urlencode({"page": "1", "field": "1", "value": "Red", "sort": "0", "dir": "asc"}),
        cookie=cookie,
        origin=None,
    )
    expect(listed.status == 200, f"{label} applying the saved view filter failed", failures)
    rows = (json_of(listed) or {}).get("records") or []
    expect(
        any(isinstance(row, dict) and (row.get("values") or [None])[0] == "alpha-keep" for row in rows),
        f"{label} saved view filter missed the Red row",
        failures,
    )


def check_readonly_save(
    cli: Any,
    root: Path,
    tls: Path,
    context: ssl.SSLContext,
    exe: str,
    servers: list[Any],
    failures: list[str],
) -> None:
    host, instance, env = "uat.test", "uatevolve", "UAT"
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
    form = get_form(server.client, cookie)
    expect(form.get("editable") is False, "UAT form is not read-only", failures)
    blocked = save_form(
        server.client,
        cookie,
        "alice",
        "inventory",
        "UAT rewrite",
        list(form.get("fields") or BASE_FIELDS),
    )
    expect(denied(blocked, {403}), "UAT designer form save was not 403", failures)
    after = get_form(server.client, cookie)
    expect(after.get("revision") == form.get("revision"), "UAT save mutated the form revision", failures)
    expect(after.get("title") == form.get("title"), "UAT save mutated the form title", failures)


def run_suite(exe: str) -> list[str]:
    failures: list[str] = []
    servers: list[Any] = []
    with tempfile.TemporaryDirectory(prefix="formalys-designer-evolve-smoke-") as tmp:
        root = Path(tmp)
        tls = root / "tls"
        tls.mkdir()
        ca_pem = WEB["write_ca"](tls)
        context = WEB["ssl_context"](ca_pem)
        cli = WEB["Cli"](exe)
        host, port = "evolve.test", WEB["free_port"]()
        origin = WEB["origin_for"](host, port)
        cert, key = WEB["write_server_cert"](tls, ca_pem, host)
        db = root / "evolve.db"
        if db.exists():
            die("refusing existing database path")
        cli.init(db, "evolve", "DEV", origin)
        designer_key = cli.issue(db, "evolve", "DEV", origin, "alice", "designer", APP)
        viewer_key = cli.issue(db, "evolve", "DEV", origin, "bob", "viewer", APP)
        server = WEB["Server"](exe, db, "evolve", "DEV", origin, cert, key, host, port, context)
        servers.append(server)
        try:
            server.start()
            client = server.client
            alice = login_ok(client, designer_key, failures, "designer")
            bob = login_ok(client, viewer_key, failures, "viewer")

            starter = get_form(client, alice)
            saved = accept_save(client, alice, TITLE, clone_fields(BASE_FIELDS), failures, "base form save")
            base_revision = int(saved.get("revision") or 2)
            expect(base_revision == int(starter.get("revision") or 1) + 1, "base form revision mismatch", failures)

            created = [
                create_row(client, alice, "alice", APP, base_revision, values, failures, f"seed {values[0]}")
                for values in OLD_ROWS
            ]
            old_ids = {int(row["id"]) for row in created}
            expect(len(all_records(client, alice)) == 2, "seed records were not stored", failures)

            view = client.request(
                "POST",
                "/api/views",
                body={
                    "op": "create",
                    "name": "Red rows",
                    "q": "",
                    "sort": {"by": 0, "dir": "asc"},
                    "filter": {"field": 1, "value": "Red"},
                },
                cookie=alice,
                extra_headers=scope("alice", APP),
            )
            expect(view.status == 200, "saved view create failed", failures)
            view_id = int((json_of(view) or {}).get("id") or 0)
            expect(view_id > 0, "saved view id missing", failures)
            check_view_valid(client, alice, view_id, failures, "fresh")

            fields = clone_fields(BASE_FIELDS)
            fields[0]["label"] = "Item"
            current = accept_save(client, alice, TITLE, fields, failures, "rename label")
            check_view_valid(client, alice, view_id, failures, "after rename")

            fields = clone_fields(fields)
            fields[1]["options"] = ["Red", "Blue", "Green"]
            current = accept_save(client, alice, TITLE, fields, failures, "append choice option")
            check_view_valid(client, alice, view_id, failures, "after choice append")

            fields = clone_fields(fields)
            fields.append({"label": "Extra", "kind": "text", "required": False})
            current = accept_save(client, alice, TITLE, fields, failures, "append optional text")

            fields = clone_fields(fields)
            fields.append({"label": "Flag", "kind": "checkbox", "required": False})
            current = accept_save(client, alice, TITLE, fields, failures, "append optional checkbox")

            fields = clone_fields(fields)
            fields[2]["required"] = False
            current = accept_save(client, alice, TITLE, fields, failures, "required to optional")
            evolved_revision = int(current.get("revision") or 0)
            evolved_fields = clone_fields(fields)

            before_form = get_form(client, alice)
            before_rows = record_snapshot(all_records(client, alice))
            refused = [
                (evolved_fields[:-1], "remove field"),
                # Legacy ID-free clients still send positional fields; a detectable shuffle stays 409.
                ([evolved_fields[1], evolved_fields[0], *evolved_fields[2:]], "reorder fields"),
                ([{**evolved_fields[0], "kind": "choice", "options": ["a", "b"]}, *evolved_fields[1:]], "kind change"),
                (
                    [{**field, "required": True} if i == 3 else field for i, field in enumerate(evolved_fields)],
                    "optional to required",
                ),
                (
                    [
                        {**field, "options": ["Red", "Azure", "Green"]} if i == 1 else field
                        for i, field in enumerate(evolved_fields)
                    ],
                    "choice option rename",
                ),
                (evolved_fields + [{"label": "Must", "kind": "text", "required": True}], "append required field"),
            ]
            for next_fields, label in refused:
                refuse_save(client, alice, TITLE, clone_fields(next_fields), before_form, before_rows, failures, label)

            width = len(evolved_fields)
            check_old_rows_padded(client, alice, old_ids, width, evolved_fields, failures)
            check_view_valid(client, alice, view_id, failures, "after refused saves")

            new_values = ["gamma-new", "Green", False, "fresh-note", "extra-value", True]
            created_new = create_row(
                client,
                alice,
                "alice",
                APP,
                evolved_revision,
                new_values,
                failures,
                "new fields",
            )
            listed = all_records(client, alice)
            match = next((row for row in listed if row.get("id") == created_new["id"]), {})
            expect(match.get("values") == new_values, "new record did not keep the appended field values", failures)
            reported = next((row for row in report_rows(client, alice) if row.get("id") == created_new["id"]), {})
            expect(reported.get("values") == new_values, "new record report values mismatch", failures)
            check_old_rows_padded(client, alice, old_ids, width, evolved_fields, failures)
            check_view_valid(client, alice, view_id, failures, "after new record")

            before_restore = get_form(client, alice)
            before_restore_rows = record_snapshot(all_records(client, alice))
            shorter = restore(client, alice, "alice", APP, int(before_restore.get("revision") or 0), base_revision)
            expect(denied(shorter, {409}), "restore of a shorter revision was not 409", failures)
            expect(error_text(shorter) == LOCKED, f"shorter restore error was {error_text(shorter)!r}", failures)
            after_short = get_form(client, alice)
            expect(after_short.get("revision") == before_restore.get("revision"), "shorter restore changed the form revision", failures)
            expect(after_short.get("fields") == before_restore.get("fields"), "shorter restore changed the form fields", failures)
            expect(record_snapshot(all_records(client, alice)) == before_restore_rows, "shorter restore changed stored records", failures)

            titled = accept_save(client, alice, "Evolve title only", evolved_fields, failures, "title-only save")
            compatible = restore(
                client,
                alice,
                "alice",
                APP,
                int(titled.get("revision") or 0),
                evolved_revision,
            )
            expect(compatible.status == 200, "restore of a compatible revision failed", failures)
            reply = json_of(compatible) or {}
            expect(reply.get("ok") is True, "compatible restore reply ok was not true", failures)
            restored = get_form(client, alice)
            expect(restored.get("title") == TITLE, "compatible restore did not apply the source title", failures)
            expect(WEB["fields_match"](restored.get("fields"), evolved_fields), "compatible restore changed evolved fields", failures)
            expect(int(restored.get("revision") or 0) == int(titled.get("revision") or 0) + 1, "compatible restore did not advance revision", failures)
            check_old_rows_padded(client, alice, old_ids, width, evolved_fields, failures)
            check_view_valid(client, alice, view_id, failures, "after compatible restore")

            viewer_form = get_form(client, bob)
            expect(viewer_form.get("editable") is False, "viewer form is not read-only", failures)
            viewer_save = save_form(client, bob, "bob", APP, "Viewer rewrite", evolved_fields)
            expect(denied(viewer_save, {403}), "viewer form save was not 403", failures)
            still = get_form(client, alice)
            expect(still.get("revision") == restored.get("revision"), "viewer save mutated the form revision", failures)
            expect(still.get("title") == restored.get("title"), "viewer save mutated the form title", failures)

            check_readonly_save(cli, root, tls, context, exe, servers, failures)
        finally:
            for item in reversed(servers):
                item.stop()
    return failures


def main(argv: list[str]) -> int:
    if len(argv) != 2 or argv[1] in {"-h", "--help"}:
        print("usage: designer-evolve-smoke.py EXECUTABLE", file=sys.stderr)
        print("local synthetic HTTPS designer evolve smoke; tempdir; loopback; no live targets", file=sys.stderr)
        return 2 if len(argv) != 2 else 0
    exe = os.path.abspath(argv[1])
    if not os.path.isfile(exe) or not os.access(exe, os.X_OK):
        die(f"executable not found or not executable: {exe}")
    if not WEB["shutil_which_openssl"]():
        die("openssl is required")

    print("formalys local synthetic designer evolve smoke")
    print("scope: local tempdir loopback only; custom CA; no live targets")
    print(f"executable: {exe}")
    failures = run_suite(exe)
    if failures:
        print("summary: fail")
        for reason in failures:
            print(f"  check: {WEB['redact'](reason)}")
        return 1
    print("summary: pass")
    print("checks: compatible saves, refused 409, padded readers,")
    print("        new record, saved view, restore, viewer UAT 403")
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv))
