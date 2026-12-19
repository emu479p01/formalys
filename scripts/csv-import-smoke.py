#!/usr/bin/env python3
"""Local synthetic HTTPS smoke harness for the 0.14 CSV record import contract.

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

APP = "csvapp"
TITLE = "CSV import smoke form"
FIELDS = [
    {"label": "CsvNameHdr91", "kind": "text", "required": True},
    {"label": "CsvQtyHdr82", "kind": "number", "required": False},
    {"label": "CsvColHdr73", "kind": "choice", "required": False, "options": ["Red", "Blue", "Green"]},
    {"label": "CsvFlagHdr64", "kind": "checkbox", "required": False},
    {"label": "CsvRefHdr55", "kind": "reference", "required": False},
]
LABELS = [str(field["label"]) for field in FIELDS]
HEADER = ",".join(LABELS)
CELL_MARK = "csvcellsecret7f3a"
QUOTE_MARK = 'say "hi", there csvcellsecret7f3a'
DIALECT_MARK = "csv dialect row"
HASH_MARK = "csv hash ref"
BARE_MARK = "csv bare ref"
PERM_MARK = "csvpermrow"
TOKEN_MARK = "csvtokenrow"
CHANGED_MARK = "csvchangedrow"
AUDIT_MARK = "csvauditcell91"
BAD_HEADER = "CsvWrongHdr00"
BAD_NUMBER = "not-a-number-zz"
BAD_CHECK = "maybe-zz"
BAD_REF = "nope-ref-zz"
MISSING_REF = "999991"
BOM = "\ufeff"
PREVIEW_KEYS = {"token", "count", "revision", "ignored_id_column"}
APPLY_KEYS = {"ok", "imported", "revision"}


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


def get_form(client: Any, cookie: str) -> dict[str, Any]:
    payload = json_of(client.request("GET", "/api/form", cookie=cookie, origin=None))
    return payload if isinstance(payload, dict) else {}


def save_form(
    client: Any,
    cookie: str,
    user: str,
    app: str,
    failures: list[str],
    label: str,
) -> dict[str, Any]:
    form = get_form(client, cookie)
    saved = client.request(
        "POST",
        "/api/form",
        body=WEB["form_payload"](int(form.get("revision", 1)), TITLE, FIELDS),
        cookie=cookie,
        extra_headers=scope(user, app),
    )
    expect(saved.status == 200, f"{label} form save failed", failures)
    payload = json_of(saved) or {}
    expect(WEB["fields_match"](payload.get("fields"), FIELDS), f"{label} saved fields mismatch", failures)
    return payload if isinstance(payload, dict) else form


def create_row(
    client: Any,
    cookie: str,
    user: str,
    app: str,
    revision: int,
    values: list[Any],
    failures: list[str],
    label: str,
) -> int:
    created = client.request(
        "POST",
        "/api/records",
        body={"op": "create", "revision": revision, "values": values},
        cookie=cookie,
        extra_headers=scope(user, app),
    )
    expect(created.status == 200, f"{label} record create failed", failures)
    rec_id = int((json_of(created) or {}).get("id") or 0)
    expect(rec_id > 0, f"{label} record id missing", failures)
    return rec_id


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
        payload = payload if isinstance(payload, dict) else {}
        chunk = payload.get("records") if isinstance(payload.get("records"), list) else []
        rows.extend(row for row in chunk if isinstance(row, dict))
        total = int(payload.get("total") or 0)
        if not chunk or len(rows) >= total:
            break
        page += 1
    return rows


def snapshot(client: Any, cookie: str) -> dict[int, Any]:
    return {
        int(row["id"]): row.get("values")
        for row in all_records(client, cookie)
        if isinstance(row.get("id"), int)
    }


def record_total(client: Any, cookie: str) -> int:
    payload = json_of(client.request("GET", "/api/records?page=1", cookie=cookie, origin=None)) or {}
    return int(payload.get("total") or 0) if isinstance(payload, dict) else -1


def import_csv(
    client: Any,
    cookie: str | None,
    user: str,
    app: str,
    csv: str,
    token: str | None = None,
    origin: str | None | object = ...,
) -> Any:
    body: dict[str, Any] = {"csv": csv}
    if token is not None:
        body["token"] = token
    return client.request(
        "POST",
        "/api/import-csv",
        body=body,
        cookie=cookie,
        origin=origin,
        extra_headers=scope(user, app) if cookie else None,
    )


def json_import(
    client: Any,
    cookie: str,
    user: str,
    app: str,
    package: Any,
    token: str | None = None,
) -> Any:
    body: dict[str, Any] = {"package": package}
    if token is not None:
        body["token"] = token
    return client.request(
        "POST",
        "/api/import",
        body=body,
        cookie=cookie,
        extra_headers=scope(user, app),
    )


def members_set(client: Any, cookie: str, user: str, app: str, target: str, editor: bool) -> Any:
    return client.request(
        "POST",
        "/api/members",
        body={"user": target, "editor": editor},
        cookie=cookie,
        extra_headers=scope(user, app),
    )


def report_csv(client: Any, cookie: str) -> Any:
    return client.request("GET", "/api/report.csv", cookie=cookie, origin=None)


def export_package(client: Any, cookie: str) -> Any:
    return json_of(client.request("GET", "/api/export", cookie=cookie, origin=None))


def audit_payload(client: Any, cookie: str) -> Any:
    return json_of(client.request("GET", "/api/audit", cookie=cookie, origin=None))


def csv_quote(cell: str) -> str:
    return '"' + cell.replace('"', '""') + '"'


def csv_line(cells: list[str], newline: str = "\n") -> str:
    return ",".join(csv_quote(cell) for cell in cells) + newline


def data_csv(rows: list[list[str]], header: str = HEADER, newline: str = "\n") -> str:
    return header + newline + "".join(",".join(row) + newline for row in rows)


def preview_ok(resp: Any, failures: list[str], label: str, count: int, revision: int, ignored: bool) -> str:
    expect(resp.status == 200, f"{label} preview was not 200", failures)
    body = json_of(resp)
    expect(isinstance(body, dict) and set(body) == PREVIEW_KEYS, f"{label} preview keys mismatch", failures)
    body = body if isinstance(body, dict) else {}
    expect(body.get("count") == count, f"{label} preview count mismatch", failures)
    expect(body.get("revision") == revision, f"{label} preview revision mismatch", failures)
    expect(body.get("ignored_id_column") is ignored, f"{label} ignored_id_column mismatch", failures)
    token = body.get("token")
    expect(isinstance(token, str) and bool(token), f"{label} preview token missing", failures)
    return str(token or "")


def apply_ok(resp: Any, failures: list[str], label: str, count: int, revision: int) -> None:
    expect(resp.status == 200, f"{label} apply was not 200", failures)
    body = json_of(resp)
    expect(isinstance(body, dict) and set(body) == APPLY_KEYS, f"{label} apply keys mismatch", failures)
    body = body if isinstance(body, dict) else {}
    expect(body.get("ok") is True, f"{label} apply ok was not true", failures)
    expect(body.get("imported") == count, f"{label} apply imported mismatch", failures)
    expect(body.get("revision") == revision, f"{label} apply revision mismatch", failures)


def values_equal(left: Any, right: Any) -> bool:
    if isinstance(left, list) and isinstance(right, list):
        return len(left) == len(right) and all(values_equal(a, b) for a, b in zip(left, right))
    if isinstance(left, bool) or isinstance(right, bool):
        return left is right
    if isinstance(left, (int, float)) and isinstance(right, (int, float)):
        return float(left) == float(right)
    return left == right


def kept_untouched(before: dict[int, Any], after_rows: list[dict[str, Any]], failures: list[str], label: str) -> None:
    after = {
        int(row["id"]): row.get("values")
        for row in after_rows
        if isinstance(row.get("id"), int)
    }
    expect(set(before) <= set(after), f"{label} lost an existing record id", failures)
    for rec_id, values in before.items():
        expect(values_equal(after.get(rec_id), values), f"{label} changed existing record {rec_id}", failures)


def no_cell_echo(resp: Any, needles: tuple[str, ...], failures: list[str], label: str) -> None:
    blob = resp.text() if hasattr(resp, "text") else ""
    err = error_text(resp)
    for needle in needles:
        expect(needle not in err, f"{label} error echoed {needle!r}", failures)
        expect(needle not in blob, f"{label} body echoed {needle!r}", failures)


def check_export_round_trip(
    client: Any,
    cookie: str,
    user: str,
    app: str,
    revision: int,
    failures: list[str],
) -> dict[int, Any]:
    exported = report_csv(client, cookie)
    expect(exported.status == 200, "GET /api/report.csv failed", failures)
    expect(exported.header("content-type") == "text/csv; charset=utf-8", "CSV export Content-Type mismatch", failures)
    raw = exported.body or b""
    expect(raw.startswith(b"\xef\xbb\xbf"), "CSV export missing UTF-8 BOM", failures)
    try:
        csv_text = raw.decode("utf-8")
    except UnicodeDecodeError:
        expect(False, "CSV export was not UTF-8", failures)
        csv_text = ""
    expect(csv_text.startswith(BOM), "decoded CSV export missing BOM character", failures)
    expect('"ID"' in csv_text, "CSV export header missing ID", failures)
    for label in LABELS:
        expect(label in csv_text, f"CSV export missing header {label}", failures)
    expect(CELL_MARK in csv_text, "CSV export missing the cell marker", failures)
    expect("#" in csv_text, "CSV export missing a hashed reference", failures)
    before = snapshot(client, cookie)
    expect(len(before) >= 2, "round-trip fixture lacked existing records", failures)
    preview = import_csv(client, cookie, user, app, csv_text)
    token = preview_ok(preview, failures, "export round-trip", len(before), revision, True)
    expect(record_total(client, cookie) == len(before), "CSV preview wrote records", failures)
    applied = import_csv(client, cookie, user, app, csv_text, token=token)
    apply_ok(applied, failures, "export round-trip", len(before), revision)
    after_rows = all_records(client, cookie)
    expect(len(after_rows) == len(before) * 2, "CSV apply did not append the exported rows", failures)
    kept_untouched(before, after_rows, failures, "export round-trip")
    before_values = list(before.values())
    new_values = [
        row.get("values")
        for row in after_rows
        if isinstance(row.get("id"), int) and int(row["id"]) not in before
    ]
    unmatched = list(new_values)
    matched = True
    for values in before_values:
        found = next((item for item in unmatched if values_equal(item, values)), None)
        if found is None:
            matched = False
            break
        unmatched.remove(found)
    expect(matched and not unmatched, "imported CSV rows differed from the existing records", failures)
    return snapshot(client, cookie)


def check_dialect_import(
    client: Any,
    cookie: str,
    user: str,
    app: str,
    revision: int,
    parent_id: int,
    failures: list[str],
) -> None:
    csv_text = (
        BOM
        + csv_line(LABELS, "\r\n")
        + csv_line([QUOTE_MARK, "2.5", "Red", "Yes", ""], "\r\n")
        + csv_line([HASH_MARK, "1", "Blue", "No", f"#{parent_id}"], "\r\n")
        + csv_line([BARE_MARK, "", "Green", "true", str(parent_id)], "\r\n")
        + csv_line([DIALECT_MARK, "0", "", "false", ""], "\r\n")
    )
    before = snapshot(client, cookie)
    preview = import_csv(client, cookie, user, app, csv_text)
    token = preview_ok(preview, failures, "dialect CSV", 4, revision, False)
    applied = import_csv(client, cookie, user, app, csv_text, token=token)
    apply_ok(applied, failures, "dialect CSV", 4, revision)
    after_rows = all_records(client, cookie)
    expect(len(after_rows) == len(before) + 4, "dialect CSV apply did not append four rows", failures)
    kept_untouched(before, after_rows, failures, "dialect CSV")
    imported = [row for row in after_rows if isinstance(row.get("id"), int) and int(row["id"]) not in before]
    by_name = {
        (row.get("values") or [None])[0]: row.get("values")
        for row in imported
        if isinstance(row.get("values"), list)
    }
    expect(values_equal(by_name.get(QUOTE_MARK), [QUOTE_MARK, 2.5, "Red", True, None]), "quoted dialect row mismatch", failures)
    expect(values_equal(by_name.get(HASH_MARK), [HASH_MARK, 1, "Blue", False, parent_id]), "hashed reference row mismatch", failures)
    expect(values_equal(by_name.get(BARE_MARK), [BARE_MARK, None, "Green", True, parent_id]), "bare reference row mismatch", failures)
    expect(values_equal(by_name.get(DIALECT_MARK), [DIALECT_MARK, 0, None, False, None]), "dialect blank row mismatch", failures)


def check_permissions(
    client: Any,
    designer: str,
    viewer: str,
    admin: str,
    user_admin: str,
    app: str,
    revision: int,
    failures: list[str],
) -> None:
    csv_text = data_csv([[PERM_MARK, "", "", "", ""]])
    before = record_total(client, designer)
    bare = import_csv(client, None, "alice", app, csv_text)
    expect(denied(bare, {401}), "unauthenticated CSV preview was not 401", failures)
    bare_apply = import_csv(client, None, "alice", app, csv_text, token="x")
    expect(denied(bare_apply, {401}), "unauthenticated CSV apply was not 401", failures)
    for label, cookie, user in (("viewer", viewer, "bob"), ("app-admin", admin, user_admin)):
        preview = import_csv(client, cookie, user, app, csv_text)
        expect(denied(preview, {403}), f"{label} CSV preview was not 403", failures)
        expect(error_text(preview) == "permission denied", f"{label} CSV preview error mismatch", failures)
        apply = import_csv(client, cookie, user, app, csv_text, token="x")
        expect(denied(apply, {403}), f"{label} CSV apply was not 403", failures)
    expect(record_total(client, designer) == before, "denied CSV import wrote records", failures)
    granted_preview = import_csv(client, designer, "alice", app, csv_text)
    preview_ok(granted_preview, failures, "designer permission fixture", 1, revision, False)


def check_editor_grant(
    client: Any,
    designer: str,
    viewer: str,
    admin: str,
    app: str,
    revision: int,
    failures: list[str],
) -> None:
    csv_text = data_csv([["csv editor row", "3", "Red", "1", ""]])
    granted = members_set(client, admin, "dana", app, "bob", True)
    expect(granted.status == 200 and (json_of(granted) or {}).get("ok") is True, "editor grant failed", failures)
    before = snapshot(client, designer)
    preview = import_csv(client, viewer, "bob", app, csv_text)
    token = preview_ok(preview, failures, "granted viewer", 1, revision, False)
    applied = import_csv(client, viewer, "bob", app, csv_text, token=token)
    apply_ok(applied, failures, "granted viewer", 1, revision)
    after_rows = all_records(client, designer)
    expect(len(after_rows) == len(before) + 1, "granted viewer apply did not append", failures)
    kept_untouched(before, after_rows, failures, "granted viewer")
    revoked = members_set(client, admin, "dana", app, "bob", False)
    expect(revoked.status == 200, "editor revoke failed", failures)
    blocked = import_csv(client, viewer, "bob", app, csv_text)
    expect(denied(blocked, {403}), "revoked viewer CSV preview was not 403", failures)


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
    failures: list[str],
) -> None:
    port = WEB["free_port"]()
    origin = WEB["origin_for"](host, port)
    db = root / f"{instance}.db"
    cert, key = WEB["write_server_cert"](tls, tls / "ca.pem", host)
    cli.init(db, instance, env, origin)
    designer_key = cli.issue(db, instance, env, origin, "alice", "designer", "inventory")
    server = WEB["Server"](exe, db, instance, env, origin, cert, key, host, port, context)
    servers.append(server)
    server.start()
    designer = login_ok(server.client, designer_key, failures, f"{env} designer")
    csv_text = "Item\nreadonly-row\n"
    preview = import_csv(server.client, designer, "alice", "inventory", csv_text)
    expect(denied(preview, {403}), f"{env} designer CSV preview was not 403", failures)
    apply = import_csv(server.client, designer, "alice", "inventory", csv_text, token="x")
    expect(denied(apply, {403}), f"{env} designer CSV apply was not 403", failures)


def check_tokens(
    client: Any,
    cookie: str,
    user: str,
    app: str,
    revision: int,
    failures: list[str],
) -> None:
    csv_text = data_csv([[TOKEN_MARK, "", "", "", ""]])
    changed = data_csv([[CHANGED_MARK, "", "", "", ""]])
    before = snapshot(client, cookie)
    preview = import_csv(client, cookie, user, app, csv_text)
    token = preview_ok(preview, failures, "token fixture", 1, revision, False)
    mutated = import_csv(client, cookie, user, app, changed, token=token)
    expect(denied(mutated, {409}), "apply with a modified CSV was not 409", failures)
    expect(
        error_text(mutated) == "preview expired or changed, preview again",
        f"modified CSV error was {error_text(mutated)!r}",
        failures,
    )
    expect(record_total(client, cookie) == len(before), "modified CSV apply wrote records", failures)
    applied = import_csv(client, cookie, user, app, csv_text, token=token)
    apply_ok(applied, failures, "token fixture", 1, revision)
    replay = import_csv(client, cookie, user, app, csv_text, token=token)
    expect(denied(replay, {409}), "replayed CSV token was not 409", failures)
    expect(record_total(client, cookie) == len(before) + 1, "replayed CSV token wrote records", failures)

    package = export_package(client, cookie)
    expect(isinstance(package, dict), "GET /api/export failed", failures)
    json_preview = json_import(client, cookie, user, app, package)
    expect(json_preview.status == 200, "JSON import preview failed", failures)
    json_token = str((json_of(json_preview) or {}).get("token") or "")
    expect(bool(json_token), "JSON import preview token missing", failures)
    cross_csv = import_csv(client, cookie, user, app, csv_text, token=json_token)
    expect(denied(cross_csv, {409}), "JSON import token on /api/import-csv was not 409", failures)
    json_apply = json_import(client, cookie, user, app, package, token=json_token)
    expect(json_apply.status == 200, "JSON token was consumed by the CSV cross-replay", failures)

    csv_preview = import_csv(client, cookie, user, app, csv_text)
    csv_token = preview_ok(csv_preview, failures, "cross-replay CSV", 1, revision, False)
    package_after = export_package(client, cookie)
    expect(isinstance(package_after, dict), "GET /api/export after JSON apply failed", failures)
    cross_json = json_import(client, cookie, user, app, package_after, token=csv_token)
    expect(denied(cross_json, {409}), "CSV import token on /api/import was not 409", failures)
    still = import_csv(client, cookie, user, app, csv_text, token=csv_token)
    apply_ok(still, failures, "CSV token after JSON cross-replay", 1, revision)
    kept_untouched(before, all_records(client, cookie), failures, "token security")


def refuse_csv(
    client: Any,
    cookie: str,
    user: str,
    app: str,
    csv_text: str,
    status: int,
    message: str,
    needles: tuple[str, ...],
    before: int,
    failures: list[str],
    label: str,
) -> None:
    resp = import_csv(client, cookie, user, app, csv_text)
    expect(denied(resp, {status}), f"{label} was not {status}", failures)
    expect(error_text(resp) == message, f"{label} error was {error_text(resp)!r}", failures)
    no_cell_echo(resp, needles, failures, label)
    expect(record_total(client, cookie) == before, f"{label} wrote records", failures)


def check_validation(
    client: Any,
    cookie: str,
    user: str,
    app: str,
    failures: list[str],
) -> None:
    before = record_total(client, cookie)
    refuse_csv(
        client,
        cookie,
        user,
        app,
        data_csv([[CELL_MARK, "", "", "", ""]], header=f"{BAD_HEADER},{','.join(LABELS[1:])}"),
        422,
        "csv headers do not match form fields",
        (BAD_HEADER, CELL_MARK),
        before,
        failures,
        "bad header",
    )
    refuse_csv(
        client,
        cookie,
        user,
        app,
        HEADER + "\n" + CELL_MARK + ",1\n",
        422,
        "csv row column count mismatch",
        (CELL_MARK,),
        before,
        failures,
        "column count mismatch",
    )
    refuse_csv(
        client,
        cookie,
        user,
        app,
        HEADER + '\n"unclosed-' + CELL_MARK + "\n",
        422,
        "invalid csv syntax",
        (CELL_MARK, "unclosed"),
        before,
        failures,
        "invalid syntax",
    )
    refuse_csv(
        client,
        cookie,
        user,
        app,
        data_csv([[CELL_MARK, BAD_NUMBER, "", "", ""]]),
        422,
        "invalid number in csv",
        (CELL_MARK, BAD_NUMBER),
        before,
        failures,
        "invalid number",
    )
    refuse_csv(
        client,
        cookie,
        user,
        app,
        data_csv([[CELL_MARK, "", "", BAD_CHECK, ""]]),
        422,
        "invalid checkbox in csv",
        (CELL_MARK, BAD_CHECK),
        before,
        failures,
        "invalid checkbox",
    )
    refuse_csv(
        client,
        cookie,
        user,
        app,
        data_csv([[CELL_MARK, "", "", "", BAD_REF]]),
        422,
        "invalid reference in csv",
        (CELL_MARK, BAD_REF),
        before,
        failures,
        "invalid reference",
    )
    refuse_csv(
        client,
        cookie,
        user,
        app,
        data_csv([[CELL_MARK, "", "", "", f"#{MISSING_REF}"]]),
        422,
        "referenced record does not exist",
        (CELL_MARK, MISSING_REF),
        before,
        failures,
        "missing reference target",
    )
    refuse_csv(
        client,
        cookie,
        user,
        app,
        HEADER + "\n",
        422,
        "csv has no records",
        tuple(LABELS),
        before,
        failures,
        "zero rows",
    )
    over_rows = data_csv([[f"row-{n}", "", "", "", ""] for n in range(101)])
    refuse_csv(
        client,
        cookie,
        user,
        app,
        over_rows,
        422,
        "csv import is limited to 100 rows",
        ("row-0", "row-100"),
        before,
        failures,
        "over 100 rows",
    )
    refuse_csv(
        client,
        cookie,
        user,
        app,
        "x" * 24_001,
        413,
        "csv import is larger than 24000 bytes",
        (),
        before,
        failures,
        "over 24000 bytes",
    )
    failed_apply = import_csv(client, cookie, user, app, HEADER + "\n", token="missing-token")
    expect(denied(failed_apply, {409, 422}), "apply of an empty CSV was accepted", failures)
    expect(record_total(client, cookie) == before, "refused CSV apply wrote records", failures)


def csv_events(payload: Any) -> list[dict[str, Any]]:
    events = payload.get("events") if isinstance(payload, dict) else None
    if not isinstance(events, list):
        return []
    return [
        event
        for event in events
        if isinstance(event, dict) and str(event.get("action") or "").startswith("record.import_csv")
    ]


def check_audit_success(client: Any, cookie: str, revision: int, failures: list[str]) -> None:
    payload = audit_payload(client, cookie)
    events = csv_events(payload)
    expect(any(event.get("action") == "record.import_csv.preview" and event.get("ok") is True for event in events), "audit missing successful record.import_csv.preview", failures)
    expect(any(event.get("action") == "record.import_csv.apply" and event.get("ok") is True for event in events), "audit missing successful record.import_csv.apply", failures)
    expect(all(event.get("target") is None for event in events), "CSV import audit target was not null", failures)
    expect(all(event.get("revision") == revision for event in events), "CSV import audit revision mismatch", failures)
    blob = json.dumps(payload, ensure_ascii=True)
    for needle, label in (
        (CELL_MARK, "cell marker"),
        (QUOTE_MARK, "quoted cell"),
        ("CsvNameHdr91", "header"),
        ("CsvQtyHdr82", "header"),
        ("CsvColHdr73", "header"),
        ("CsvFlagHdr64", "header"),
        ("CsvRefHdr55", "header"),
        (TITLE, "form title"),
    ):
        expect(needle not in blob, f"audit leaked the {label}", failures)


def check_audit_refusals(client: Any, cookie: str, user: str, app: str, failures: list[str]) -> None:
    csv_text = data_csv([[AUDIT_MARK, "", "", "", ""]])
    preview = import_csv(client, cookie, user, app, csv_text)
    expect(preview.status == 200, "audit fixture preview failed", failures)
    refused_preview = import_csv(client, cookie, user, app, HEADER + "\n")
    expect(denied(refused_preview, {422}), "audit refused preview was not 422", failures)
    refused_apply = import_csv(client, cookie, user, app, csv_text, token="stale-audit-token")
    expect(denied(refused_apply, {409}), "audit refused apply was not 409", failures)
    payload = audit_payload(client, cookie)
    events = csv_events(payload)
    expect(any(event.get("action") == "record.import_csv.preview" and event.get("ok") is False for event in events), "audit missing refused record.import_csv.preview", failures)
    expect(any(event.get("action") == "record.import_csv.apply" and event.get("ok") is False for event in events), "audit missing refused record.import_csv.apply", failures)
    blob = json.dumps(payload, ensure_ascii=True)
    for needle, label in (
        (AUDIT_MARK, "audit cell"),
        (CELL_MARK, "cell marker"),
        (BAD_HEADER, "bad header"),
        (BAD_NUMBER, "bad number"),
        (BAD_CHECK, "bad checkbox"),
        (BAD_REF, "bad reference"),
        (MISSING_REF, "missing reference"),
        ("CsvNameHdr91", "header"),
        (PERM_MARK, "permission cell"),
        (TOKEN_MARK, "token cell"),
        (CHANGED_MARK, "changed cell"),
    ):
        expect(needle not in blob, f"audit leaked the {label}", failures)


def run_suite(exe: str) -> list[str]:
    failures: list[str] = []
    servers: list[Any] = []
    with tempfile.TemporaryDirectory(prefix="formalys-csv-import-smoke-") as tmp:
        root = Path(tmp)
        tls = root / "tls"
        tls.mkdir()
        ca_pem = WEB["write_ca"](tls)
        context = WEB["ssl_context"](ca_pem)
        cli = WEB["Cli"](exe)
        host, port = "csv.test", WEB["free_port"]()
        origin = WEB["origin_for"](host, port)
        cert, key = WEB["write_server_cert"](tls, ca_pem, host)
        db = root / "csv.db"
        if db.exists():
            die("refusing existing database path")
        cli.init(db, "csvimp", "DEV", origin)
        keys = {
            "designer": cli.issue(db, "csvimp", "DEV", origin, "alice", "designer", APP),
            "viewer": cli.issue(db, "csvimp", "DEV", origin, "bob", "viewer", APP),
            "admin": cli.issue(db, "csvimp", "DEV", origin, "dana", "app-admin", APP),
        }
        server = WEB["Server"](exe, db, "csvimp", "DEV", origin, cert, key, host, port, context)
        servers.append(server)
        try:
            server.start()
            client = server.client
            cookies = {name: login_ok(client, issued, failures, name) for name, issued in keys.items()}
            alice = cookies["designer"]
            saved = save_form(client, alice, "alice", APP, failures, "csv")
            revision = int(saved.get("revision") or 2)
            parent = create_row(
                client,
                alice,
                "alice",
                APP,
                revision,
                [CELL_MARK, 1, "Red", True, None],
                failures,
                "parent",
            )
            create_row(
                client,
                alice,
                "alice",
                APP,
                revision,
                [QUOTE_MARK, 2.5, "Blue", False, parent],
                failures,
                "child",
            )
            check_export_round_trip(client, alice, "alice", APP, revision, failures)
            check_audit_success(client, alice, revision, failures)
            check_dialect_import(client, alice, "alice", APP, revision, parent, failures)
            check_permissions(client, alice, cookies["viewer"], cookies["admin"], "dana", APP, revision, failures)
            check_editor_grant(client, alice, cookies["viewer"], cookies["admin"], APP, revision, failures)
            check_tokens(client, alice, "alice", APP, revision, failures)
            check_validation(client, alice, "alice", APP, failures)
            check_audit_refusals(client, alice, "alice", APP, failures)
            check_readonly_env(cli, root, tls, context, exe, "UAT", "uat.test", "uatcsv", servers, failures)
            check_readonly_env(cli, root, tls, context, exe, "PROD", "prod.test", "prodcsv", servers, failures)
        finally:
            for item in reversed(servers):
                item.stop()
    return failures


def main(argv: list[str]) -> int:
    if len(argv) != 2 or argv[1] in {"-h", "--help"}:
        print("usage: csv-import-smoke.py EXECUTABLE", file=sys.stderr)
        print("local synthetic HTTPS CSV import smoke; tempdir; loopback; no live targets", file=sys.stderr)
        return 2 if len(argv) != 2 else 0
    exe = os.path.abspath(argv[1])
    if not os.path.isfile(exe) or not os.access(exe, os.X_OK):
        die(f"executable not found or not executable: {exe}")
    if not WEB["shutil_which_openssl"]():
        die("openssl is required")

    print("formalys local synthetic csv import smoke")
    print("scope: local tempdir loopback only; custom CA; no live targets")
    print(f"executable: {exe}")
    failures = run_suite(exe)
    if failures:
        print("summary: fail")
        for reason in failures:
            print(f"  check: {WEB['redact'](reason)}")
        return 1
    print("summary: pass")
    print("checks: export preview apply append, BOM CRLF quotes references,")
    print("        permissions 401 403 editor, token replay 409, validation 422 413,")
    print("        audit-without-values")
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv))
