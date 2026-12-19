#!/usr/bin/env python3
"""Local synthetic HTTPS acceptance smoke for GET /api/report, /api/report.csv and /api/report/summary.

Reuses scripts/web-smoke.py via runpy. Python stdlib + openssl.
Loopback TLS only. Temporary directory. Never logs credentials or keys.
The 2 MiB byte limit is not exercised here: a text value is capped at
500 characters and a form at 32 fields, so 250 rows cannot reach 2 MiB
through the public API. The 250-match limit is exercised end to end.
Text values cannot contain control characters, so an embedded newline
cannot be planted through the public records API; CSV quoting is still
parsed with the csv module after the BOM is stripped.
"""

from __future__ import annotations

import csv
import io
import json
import os
import runpy
import sys
import tempfile
from pathlib import Path
from typing import Any
from urllib.parse import urlencode

WEB = runpy.run_path(str(Path(__file__).resolve().parent / "web-smoke.py"))

FIELDS = [
    {"label": "Item", "kind": "text", "required": True},
    {"label": "Qty", "kind": "number", "required": False},
    {"label": "Due", "kind": "date", "required": False},
    {"label": "Done", "kind": "checkbox", "required": True},
]
Q_MARK = "rpt-q-marker-7f3a"
V_MARK = "rpt-value-secret-91bc"
TITLE = "Report smoke form"
TOP_KEYS = {"app", "title", "revision", "fields", "rows"}
CSV_APP = "csvkinds"
CSV_TITLE = "CSV kinds form"
CSV_FIELDS = [
    {"label": "=Name", "kind": "text", "required": True},
    {"label": "Qty", "kind": "number", "required": False},
    {"label": "Done", "kind": "checkbox", "required": False},
    {"label": "Parent", "kind": "reference", "required": False},
]
FORMULA_PREFIX = ("=", "+", "-", "@", "\t", "\r")
BOM = b"\xef\xbb\xbf"
SUM_APP = "sumkinds"
SUM_TITLE = "Summary kinds form"
SUM_FIELDS = [
    {"label": "Name", "kind": "text", "required": True},
    {"label": "Colour", "kind": "choice", "required": False, "options": ["Red", "Green", "Blue"]},
    {"label": "Flag", "kind": "checkbox", "required": False},
]
SUM_TOP = {"app", "title", "revision", "total", "fields"}
SUM_FIELD_KEYS = {"index", "label", "kind", "counts"}
SUM_COUNT_KEYS = {"value", "count"}
SUM_LABELS = ("Item", "Qty", "Due", "Done", "=Name", "Parent", "Name", "Colour", "Flag")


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


def report(client: Any, cookie: str | None, q: str | None = None, raw: str | None = None, **kw: Any) -> Any:
    path = "/api/report"
    if raw is not None:
        path += raw
    elif q is not None:
        path += "?" + urlencode({"q": q})
    return client.request("GET", path, cookie=cookie, origin=kw.pop("origin", None), **kw)


def report_csv(client: Any, cookie: str | None, q: str | None = None, raw: str | None = None, **kw: Any) -> Any:
    path = "/api/report.csv"
    if raw is not None:
        path += raw
    elif q is not None:
        path += "?" + urlencode({"q": q})
    return client.request("GET", path, cookie=cookie, origin=kw.pop("origin", None), **kw)


def report_summary(client: Any, cookie: str | None, q: str | None = None, raw: str | None = None, **kw: Any) -> Any:
    path = "/api/report/summary"
    if raw is not None:
        path += raw
    elif q is not None:
        path += "?" + urlencode({"q": q})
    return client.request("GET", path, cookie=cookie, origin=kw.pop("origin", None), **kw)


def records_ids(client: Any, cookie: str, q: str | None = None) -> list[int]:
    ids: list[int] = []
    page = 1
    while True:
        query = {"page": str(page)}
        if q is not None:
            query["q"] = q
        body = json_of(client.request("GET", "/api/records?" + urlencode(query), cookie=cookie, origin=None)) or {}
        rows = body.get("records") or []
        ids += [r["id"] for r in rows if isinstance(r, dict)]
        if len(ids) >= int(body.get("total") or 0) or not rows:
            return ids
        page += 1


def create(
    client: Any,
    cookie: str,
    revision: int,
    vals: list[Any],
    failures: list[str],
    user: str = "alice",
    app: str = "inventory",
) -> None:
    resp = client.request(
        "POST",
        "/api/records",
        body={"op": "create", "revision": revision, "values": vals},
        cookie=cookie,
        extra_headers=scope(user, app),
    )
    expect(resp.status == 200, "record create failed", failures)


def audit_payload(client: Any, cookie: str) -> Any:
    return json_of(client.request("GET", "/api/audit", cookie=cookie, origin=None))


def check_denials(client: Any, alice: str, failures: list[str]) -> None:
    expect(denied(report(client, None), {401}), "report without session was not 401", failures)
    expect(denied(report(client, "bogus-session"), {401}), "report with bogus session was not 401", failures)
    bad_origin = report(client, alice, origin="https://evil.test")
    expect(bad_origin.status in {400, 401, 403} and "rows" not in (json_of(bad_origin) or {}), "foreign Origin was not refused", failures)
    bad_host = report(client, alice, host_header="evil.test:1")
    expect(bad_host.status in {400, 401, 403, 421} and "rows" not in (json_of(bad_host) or {}), "foreign Host was not refused", failures)
    mismatch = report(client, alice, extra_headers=scope("bob", "inventory"))
    expect(denied(mismatch, {412}), "mismatched X-Formalys-Scope was not 412", failures)
    wrong_app = report(client, alice, extra_headers=scope("alice", "ledger"))
    expect(denied(wrong_app, {412}), "wrong-app X-Formalys-Scope was not 412", failures)
    ok_scope = report(client, alice, extra_headers=scope("alice", "inventory"))
    expect(ok_scope.status == 200, "matching X-Formalys-Scope was refused", failures)
    expect(denied(report(client, alice, raw="?unknown=1"), {422}), "unknown query key was not 422", failures)
    expect(denied(report(client, alice, raw="?q=a&extra=1"), {422}), "q plus unknown key was not 422", failures)
    expect(denied(report(client, alice, raw="?page=1"), {422}), "page key was not 422", failures)
    expect(denied(report(client, alice, q="q" * 101), {422}), "q over 100 chars was not 422", failures)
    expect(report(client, alice, q="q" * 100).status == 200, "q of exactly 100 chars was refused", failures)
    expect(denied(report(client, alice, raw="?q=%00"), {422}), "q with control char was not 422", failures)
    post = client.request("POST", "/api/report", body={}, cookie=alice)
    expect(post.status != 200, "POST /api/report was accepted", failures)


def check_shape(client: Any, alice: str, revision: int, failures: list[str]) -> dict[str, Any]:
    resp = report(client, alice)
    expect(resp.status == 200, "report GET failed", failures)
    body = json_of(resp)
    expect(isinstance(body, dict), "report body is not an object", failures)
    body = body if isinstance(body, dict) else {}
    expect(set(body) == TOP_KEYS, f"report keys mismatch: {sorted(body)}", failures)
    expect(body.get("app") == "inventory", "report app mismatch", failures)
    expect(body.get("title") == TITLE, "report title mismatch", failures)
    expect(body.get("revision") == revision, "report revision mismatch", failures)
    expect(body.get("fields") == FIELDS, "report fields mismatch", failures)
    rows = body.get("rows")
    expect(isinstance(rows, list) and bool(rows), "report rows missing", failures)
    rows = rows if isinstance(rows, list) else []
    expect(all(isinstance(r, dict) and set(r) == {"id", "values"} for r in rows), "report row shape mismatch", failures)
    expect(all(isinstance(r.get("values"), list) and len(r["values"]) == len(FIELDS) for r in rows if isinstance(r, dict)), "report row value count mismatch", failures)
    ids = [r.get("id") for r in rows if isinstance(r, dict)]
    expect(ids == sorted(ids, reverse=True), "report rows were not newest first", failures)
    # Same ids, same order, same values as the paged records API.
    paged = records_ids(client, alice)
    expect(len(paged) > 20, "fixture did not span more than one records page", failures)
    expect(ids == paged, "report ids differ from all records pages", failures)
    listed: dict[int, Any] = {}
    page = 1
    while len(listed) < len(paged):
        got = json_of(client.request("GET", f"/api/records?page={page}", cookie=alice, origin=None)) or {}
        for r in got.get("records") or []:
            listed[r["id"]] = r["values"]
        page += 1
    expect(all(listed.get(r.get("id")) == r.get("values") for r in rows), "report values differ from records API", failures)
    return body


def check_filter(client: Any, alice: str, failures: list[str]) -> None:
    for q in ("page-1", "100%", "ALPHA", "_", "%", "rpt-value", "zzz-no-match", ""):
        resp = report(client, alice, q=q)
        expect(resp.status == 200, f"report q={q!r} failed", failures)
        got = [r.get("id") for r in ((json_of(resp) or {}).get("rows") or [])]
        expect(got == records_ids(client, alice, q=q), f"report q={q!r} differs from records search", failures)
    lit = [r["values"][0] for r in ((json_of(report(client, alice, q="100%")) or {}).get("rows") or [])]
    expect(lit == ["100%"], "report q was not a literal substring", failures)
    none = json_of(report(client, alice, q="zzz-no-match")) or {}
    expect(none.get("rows") == [] and none.get("fields") == FIELDS, "empty match did not return empty rows with fields", failures)


def check_roles(client: Any, cookies: dict[str, str], all_ids: list[int], failures: list[str]) -> None:
    for name, cookie in cookies.items():
        if name in {"ledger designer", "csv designer", "csv viewer", "summary designer", "summary viewer"}:
            continue
        resp = report(client, cookie)
        expect(resp.status == 200, f"{name} report was refused", failures)
        ids = [r.get("id") for r in ((json_of(resp) or {}).get("rows") or [])]
        expect(ids == all_ids, f"{name} report rows mismatch", failures)
    foreign = json_of(report(client, cookies["ledger designer"])) or {}
    expect(foreign.get("app") == "ledger" and [r.get("values") for r in foreign.get("rows") or []] == [["ledger-only"]], "ledger report leaked inventory rows", failures)


def check_limit(client: Any, alice: str, revision: int, failures: list[str]) -> None:
    total = len(records_ids(client, alice))
    for n in range(total, 250):
        create(client, alice, revision, [f"fill-{n}", None, None, True], failures)
    expect(len(records_ids(client, alice)) == 250, "could not reach exactly 250 rows", failures)
    ok = report(client, alice)
    expect(ok.status == 200 and len((json_of(ok) or {}).get("rows") or []) == 250, "250 matches were not returned whole", failures)
    create(client, alice, revision, ["fill-251", None, None, True], failures)
    over = report(client, alice)
    expect(denied(over, {413}), "251 matches were not refused with 413", failures)
    expect("rows" not in (json_of(over) or {}) and V_MARK not in over.text(), "413 body carried rows", failures)
    narrowed = report(client, alice, q="fill-251")
    expect(narrowed.status == 200 and len((json_of(narrowed) or {}).get("rows") or []) == 1, "narrowed report after 413 failed", failures)
    paged = json_of(client.request("GET", "/api/records?page=1", cookie=alice, origin=None)) or {}
    expect(paged.get("total") == 251, "records API changed after report refusal", failures)


def json_content_type(resp: Any) -> bool:
    ctype = (resp.header("content-type") or "").split(";")[0].strip().lower()
    return ctype == "application/json"


def csv_refusal(resp: Any, allowed: set[int]) -> bool:
    body = resp.body or b""
    return (
        denied(resp, allowed)
        and json_content_type(resp)
        and not body.startswith(BOM)
        and b"text/csv" not in body
        and b'"ID"' not in body
    )


def every_cell_quoted(payload: str) -> bool:
    i = 0
    n = len(payload)
    if n == 0 or not payload.endswith("\r\n"):
        return False
    while i < n:
        first = True
        while True:
            if not first:
                if i >= n or payload[i] != ",":
                    return False
                i += 1
            first = False
            if i >= n or payload[i] != '"':
                return False
            i += 1
            closed = False
            while i < n:
                if payload[i] == '"':
                    if i + 1 < n and payload[i + 1] == '"':
                        i += 2
                        continue
                    i += 1
                    closed = True
                    break
                i += 1
            if not closed:
                return False
            if i < n and payload[i] == ",":
                continue
            break
        if payload[i : i + 2] != "\r\n":
            return False
        i += 2
    return True


def parse_csv(resp: Any, failures: list[str], label: str) -> list[list[str]]:
    raw = resp.body or b""
    expect(raw.startswith(BOM), f"{label} CSV missing UTF-8 BOM", failures)
    payload = raw[len(BOM) :] if raw.startswith(BOM) else raw
    expect(b"\n" not in payload.replace(b"\r\n", b""), f"{label} CSV had a bare LF", failures)
    try:
        text = payload.decode("utf-8")
    except UnicodeDecodeError:
        expect(False, f"{label} CSV was not UTF-8", failures)
        return []
    expect(every_cell_quoted(text), f"{label} CSV cells were not all double-quoted with CRLF", failures)
    try:
        rows = list(csv.reader(io.StringIO(text)))
    except csv.Error:
        expect(False, f"{label} CSV did not parse", failures)
        return []
    return rows


def render_cell(kind: str, value: Any) -> str:
    if value is None:
        return ""
    if kind == "reference":
        return f"#{value}"
    if kind == "checkbox":
        return "Yes" if value is True else "No"
    if isinstance(value, str):
        return value
    return str(value)


def guarded(cell: str, numeric: bool) -> str:
    if not numeric and cell.startswith(FORMULA_PREFIX):
        return "'" + cell
    return cell


def expected_csv_rows(body: dict[str, Any]) -> list[list[str]]:
    fields = body.get("fields") if isinstance(body.get("fields"), list) else []
    header = ["ID"] + [str(f.get("label") or "") for f in fields if isinstance(f, dict)]
    rows = [[guarded(cell, False) for cell in header]]
    for row in body.get("rows") or []:
        if not isinstance(row, dict):
            continue
        values = row.get("values") if isinstance(row.get("values"), list) else []
        cells = [str(row.get("id"))]
        for i, field in enumerate(fields):
            if not isinstance(field, dict):
                continue
            value = values[i] if i < len(values) else None
            kind = str(field.get("kind") or "")
            rendered = render_cell(kind, value)
            numeric = kind == "number" and isinstance(value, (int, float)) and not isinstance(value, bool)
            cells.append(guarded(rendered, numeric))
        rows.append(cells)
    return rows


def csv_success_headers(resp: Any, app: str, revision: int, failures: list[str], label: str) -> None:
    expect(resp.status == 200, f"{label} CSV GET failed", failures)
    expect(resp.header("content-type") == "text/csv; charset=utf-8", f"{label} CSV Content-Type mismatch", failures)
    expect(
        resp.header("content-disposition") == f'attachment; filename="{app}-records-r{revision}.csv"',
        f"{label} CSV Content-Disposition mismatch",
        failures,
    )
    expect(resp.header("cache-control") == "no-store", f"{label} CSV missing no-store", failures)
    expect(resp.header("x-content-type-options") == "nosniff", f"{label} CSV missing nosniff", failures)
    expect(bool(resp.header("content-security-policy")), f"{label} CSV missing CSP", failures)


def check_csv_equal(client: Any, cookie: str, failures: list[str], label: str, q: str | None = None) -> dict[str, Any]:
    json_resp = report(client, cookie, q=q)
    csv_resp = report_csv(client, cookie, q=q)
    body = json_of(json_resp) if json_resp.status == 200 else {}
    body = body if isinstance(body, dict) else {}
    app = str(body.get("app") or "")
    revision = int(body.get("revision") or 0)
    csv_success_headers(csv_resp, app, revision, failures, label)
    parsed = parse_csv(csv_resp, failures, label)
    expect(parsed == expected_csv_rows(body), f"{label} CSV rows differ from JSON report", failures)
    if parsed:
        expect(parsed[0][:1] == ["ID"], f"{label} CSV header did not start with ID", failures)
        labels = [str(f.get("label") or "") for f in (body.get("fields") or []) if isinstance(f, dict)]
        expect(parsed[0] == [guarded(cell, False) for cell in ["ID", *labels]], f"{label} CSV header labels mismatch", failures)
        ids = [r.get("id") for r in (body.get("rows") or []) if isinstance(r, dict)]
        expect([row[0] for row in parsed[1:]] == [str(i) for i in ids], f"{label} CSV ids/order mismatch", failures)
    return body


def check_csv_denials(client: Any, alice: str, failures: list[str]) -> None:
    expect(csv_refusal(report_csv(client, None), {401}), "CSV without session was not 401 JSON", failures)
    expect(csv_refusal(report_csv(client, "bogus-session"), {401}), "CSV with bogus session was not 401 JSON", failures)
    bad_origin = report_csv(client, alice, origin="https://evil.test")
    expect(
        bad_origin.status in {400, 401, 403} and csv_refusal(bad_origin, {400, 401, 403}),
        "CSV foreign Origin was not refused as JSON",
        failures,
    )
    unknown = report_csv(client, alice, raw="?unknown=1")
    expect(csv_refusal(unknown, {422}), "CSV unknown query key was not 422 JSON", failures)
    long_q = report_csv(client, alice, q="q" * 101)
    expect(csv_refusal(long_q, {422}), "CSV q over 100 chars was not 422 JSON", failures)
    extra = report_csv(client, alice, raw="?q=a&extra=1")
    expect(csv_refusal(extra, {422}), "CSV q plus unknown key was not 422 JSON", failures)


def check_csv_inventory(client: Any, cookies: dict[str, str], revision: int, failures: list[str]) -> None:
    alice = cookies["designer"]
    check_csv_denials(client, alice, failures)
    body = check_csv_equal(client, alice, failures, "inventory")
    expect(body.get("revision") == revision, "inventory CSV revision mismatch", failures)
    values = [v for r in (body.get("rows") or []) if isinstance(r, dict) for v in (r.get("values") or [])]
    expect(None in values, "inventory CSV fixture lacked a null cell", failures)
    expect(True in values, "inventory CSV fixture lacked a Yes checkbox", failures)
    viewer = report_csv(client, cookies["viewer"])
    csv_success_headers(viewer, "inventory", revision, failures, "viewer")
    expect(parse_csv(viewer, failures, "viewer") == expected_csv_rows(body), "viewer CSV differed from designer report", failures)
    for q in ("page-1", "100%", "ALPHA", "_", "%", "rpt-value", "zzz-no-match", ""):
        filtered = check_csv_equal(client, alice, failures, f"inventory q={q!r}", q=q)
        json_ids = [r.get("id") for r in ((json_of(report(client, alice, q=q)) or {}).get("rows") or [])]
        csv_ids = [r.get("id") for r in (filtered.get("rows") or [])]
        expect(csv_ids == json_ids, f"CSV q={q!r} ids differ from JSON report", failures)
    # Formula, quoting and negative-number fixtures on the inventory text/number fields.
    create(client, alice, revision, ['=1+1', None, None, True], failures)
    create(client, alice, revision, ["+plus", None, None, True], failures)
    create(client, alice, revision, ["-minus", None, None, True], failures)
    create(client, alice, revision, ["@at", None, None, True], failures)
    create(client, alice, revision, ['say "hi", there', -3, None, True], failures)
    parsed = parse_csv(report_csv(client, alice), failures, "inventory fixtures")
    flat = [cell for row in parsed for cell in row]
    expect("'=1+1" in flat, "CSV did not guard text starting with =", failures)
    expect("'+plus" in flat, "CSV did not guard text starting with +", failures)
    expect("'-minus" in flat, "CSV did not guard text starting with -", failures)
    expect("'@at" in flat, "CSV did not guard text starting with @", failures)
    expect('say "hi", there' in flat, "CSV did not unescape doubled inner quotes", failures)
    expect("-3" in flat and "'-3" not in flat, "CSV prefixed a negative number field", failures)
    raw = (report_csv(client, alice).body or b"").decode("utf-8", "replace")
    expect('"say ""hi"", there"' in raw, "CSV inner quotes were not doubled", failures)
    newline = client.request(
        "POST",
        "/api/records",
        body={"op": "create", "revision": revision, "values": ["line1\nline2", None, None, True]},
        cookie=alice,
        extra_headers=scope("alice", "inventory"),
    )
    expect(newline.status == 422, "records API accepted a text newline", failures)
    report_csv(client, alice, q=Q_MARK)
    report_csv(client, alice, q=V_MARK)


def setup_csv_kinds(client: Any, cookies: dict[str, str], failures: list[str]) -> tuple[str, int]:
    erin = cookies["csv designer"]
    form = json_of(client.request("GET", "/api/form", cookie=erin, origin=None)) or {}
    saved = client.request(
        "POST",
        "/api/form",
        body=WEB["form_payload"](int(form.get("revision", 1)), CSV_TITLE, CSV_FIELDS),
        cookie=erin,
        extra_headers=scope("erin", CSV_APP),
    )
    expect(saved.status == 200, "csv kinds form save failed", failures)
    revision = int((json_of(saved) or {}).get("revision", 2))
    create(client, erin, revision, ["parent-row", 1, True, None], failures, user="erin", app=CSV_APP)
    parent_ids = [r.get("id") for r in ((json_of(report(client, erin)) or {}).get("rows") or [])]
    expect(len(parent_ids) == 1 and isinstance(parent_ids[0], int), "csv kinds parent id missing", failures)
    parent = int(parent_ids[0]) if parent_ids else 1
    create(client, erin, revision, ["=1+1", -3, False, parent], failures, user="erin", app=CSV_APP)
    create(client, erin, revision, ["-text", None, None, None], failures, user="erin", app=CSV_APP)
    create(client, erin, revision, ['quote "x"', 0, True, parent], failures, user="erin", app=CSV_APP)
    return erin, revision


def check_csv_kinds(client: Any, cookies: dict[str, str], revision: int, failures: list[str]) -> None:
    erin = cookies["csv designer"]
    body = check_csv_equal(client, erin, failures, "csvkinds")
    expect(body.get("app") == CSV_APP and body.get("revision") == revision, "csvkinds report identity mismatch", failures)
    parsed = parse_csv(report_csv(client, erin), failures, "csvkinds")
    expect(parsed and parsed[0][1] == "'=Name", "CSV did not guard a label starting with =", failures)
    flat_rows = parsed[1:] if parsed else []
    rendered_refs = [cell for row in flat_rows for cell in row if cell.startswith("#")]
    expect(bool(rendered_refs), "CSV missing reference #id rendering", failures)
    expect(any("No" in row for row in flat_rows), "CSV missing boolean No", failures)
    expect(any("Yes" in row for row in flat_rows), "CSV missing boolean Yes", failures)
    expect(any(row.count("") >= 1 for row in flat_rows), "CSV missing empty null cell", failures)
    expect(any("-3" in row and "'-3" not in row for row in flat_rows), "CSV kinds prefixed a negative number", failures)
    expect(any("'-text" in row for row in flat_rows), "CSV kinds did not guard text starting with -", failures)
    expect(any("'=1+1" in row for row in flat_rows), "CSV kinds did not guard text starting with =", failures)
    viewer = report_csv(client, cookies["csv viewer"])
    csv_success_headers(viewer, CSV_APP, revision, failures, "csvkinds viewer")
    expect(parse_csv(viewer, failures, "csvkinds viewer") == parsed, "csvkinds viewer CSV mismatch", failures)
    raw = (report_csv(client, erin).body or b"").decode("utf-8", "replace")
    expect('"quote ""x"""' in raw, "csvkinds inner quotes were not doubled", failures)
    # Parent JSON values stay numeric ids; CSV renders them as #id.
    parents = [r.get("values", [None, None, None, None])[3] for r in (body.get("rows") or []) if isinstance(r, dict)]
    expect(any(isinstance(v, int) for v in parents), "JSON report reference was not a numeric id", failures)
    expect(all((v is None) or (f"#{v}" in [cell for row in flat_rows for cell in row]) for v in parents), "CSV reference cells mismatch", failures)


def check_csv_limit(client: Any, alice: str, failures: list[str]) -> None:
    over = report_csv(client, alice)
    expect(csv_refusal(over, {413}), "CSV 251 matches were not refused with 413 JSON", failures)
    expect(V_MARK not in over.text() and not (over.body or b"").startswith(BOM), "CSV 413 body carried CSV or a value", failures)
    narrowed = report_csv(client, alice, q="fill-251")
    csv_success_headers(narrowed, "inventory", int((json_of(report(client, alice, q="fill-251")) or {}).get("revision") or 0), failures, "narrowed CSV")
    parsed = parse_csv(narrowed, failures, "narrowed CSV")
    expect(len(parsed) == 2, "narrowed CSV after 413 did not return one data row", failures)
    report_csv(client, alice, q=Q_MARK)
    report_csv(client, alice, q=V_MARK)


def check_csv_audit(client: Any, alice: str, failures: list[str]) -> None:
    payload = audit_payload(client, alice)
    events = payload.get("events") if isinstance(payload, dict) else None
    expect(isinstance(events, list), "audit events missing for CSV", failures)
    events = events if isinstance(events, list) else []
    exports = [e for e in events if isinstance(e, dict) and e.get("action") == "report.export"]
    expect(any(e.get("ok") is True for e in exports), "audit missing successful report.export", failures)
    expect(any(e.get("ok") is False for e in exports), "audit missing refused report.export", failures)
    blob = json.dumps(payload, ensure_ascii=True)
    expect(Q_MARK not in blob, "audit leaked the CSV q value", failures)
    expect(V_MARK not in blob, "audit leaked a CSV row value", failures)
    expect(TITLE not in blob, "audit leaked the form title after CSV export", failures)


def tally_report(body: dict[str, Any]) -> list[dict[str, Any]]:
    fields = body.get("fields") if isinstance(body.get("fields"), list) else []
    rows = body.get("rows") if isinstance(body.get("rows"), list) else []
    tallied: list[dict[str, Any]] = []
    for index, field in enumerate(fields):
        if not isinstance(field, dict):
            continue
        kind = str(field.get("kind") or "")
        if kind not in {"choice", "checkbox"}:
            continue
        values: list[Any] = []
        for row in rows:
            vals = row.get("values") if isinstance(row, dict) else None
            values.append(vals[index] if isinstance(vals, list) and index < len(vals) else None)
        counts: list[dict[str, Any]] = []
        if kind == "choice":
            options = [str(opt) for opt in (field.get("options") or [])]
            for option in options:
                counts.append({"value": option, "count": sum(1 for value in values if value == option)})
            other = sum(1 for value in values if value is not None and value not in options)
        else:
            counts.append({"value": True, "count": sum(1 for value in values if value is True)})
            counts.append({"value": False, "count": sum(1 for value in values if value is False)})
            other = sum(1 for value in values if value is not None and value is not True and value is not False)
        blank = sum(1 for value in values if value is None)
        if other:
            counts.append({"value": "(other)", "count": other})
        if blank:
            counts.append({"value": None, "count": blank})
        tallied.append({"index": index, "label": field.get("label"), "kind": kind, "counts": counts})
    return tallied


def check_summary_shape(body: Any, app: str, title: str, revision: int, failures: list[str], label: str) -> dict[str, Any]:
    expect(isinstance(body, dict), f"{label} summary body is not an object", failures)
    body = body if isinstance(body, dict) else {}
    expect(set(body) == SUM_TOP, f"{label} summary keys mismatch: {sorted(body)}", failures)
    expect(body.get("app") == app, f"{label} summary app mismatch", failures)
    expect(body.get("title") == title, f"{label} summary title mismatch", failures)
    expect(body.get("revision") == revision, f"{label} summary revision mismatch", failures)
    total = body.get("total")
    expect(isinstance(total, int) and not isinstance(total, bool) and total >= 0, f"{label} summary total mismatch", failures)
    fields = body.get("fields")
    expect(isinstance(fields, list), f"{label} summary fields missing", failures)
    fields = fields if isinstance(fields, list) else []
    prev = -1
    for field in fields:
        expect(isinstance(field, dict) and set(field) == SUM_FIELD_KEYS, f"{label} summary field shape mismatch", failures)
        if not isinstance(field, dict):
            continue
        index = field.get("index")
        expect(isinstance(index, int) and not isinstance(index, bool) and index > prev, f"{label} summary field index mismatch", failures)
        prev = index if isinstance(index, int) else prev
        expect(field.get("kind") in {"choice", "checkbox"}, f"{label} summary listed a non choice/checkbox field", failures)
        counts = field.get("counts")
        expect(isinstance(counts, list) and bool(counts), f"{label} summary counts missing", failures)
        for entry in counts if isinstance(counts, list) else []:
            expect(isinstance(entry, dict) and set(entry) == SUM_COUNT_KEYS, f"{label} summary count shape mismatch", failures)
            if isinstance(entry, dict):
                count = entry.get("count")
                expect(isinstance(count, int) and not isinstance(count, bool) and count >= 0, f"{label} summary count value mismatch", failures)
    return body


def check_summary_matches_report(
    client: Any,
    cookie: str,
    failures: list[str],
    label: str,
    q: str | None = None,
) -> dict[str, Any]:
    json_resp = report(client, cookie, q=q)
    sum_resp = report_summary(client, cookie, q=q)
    expect(json_resp.status == 200, f"{label} report GET failed", failures)
    expect(sum_resp.status == 200, f"{label} summary GET failed", failures)
    report_body = json_of(json_resp) if json_resp.status == 200 else {}
    report_body = report_body if isinstance(report_body, dict) else {}
    summary_body = check_summary_shape(
        json_of(sum_resp),
        str(report_body.get("app") or ""),
        str(report_body.get("title") or ""),
        int(report_body.get("revision") or 0),
        failures,
        label,
    )
    rows = report_body.get("rows") if isinstance(report_body.get("rows"), list) else []
    expect(summary_body.get("total") == len(rows), f"{label} summary total differs from report rows", failures)
    expect(summary_body.get("fields") == tally_report(report_body), f"{label} summary counts differ from report tally", failures)
    return summary_body


def setup_summary_kinds(client: Any, cookies: dict[str, str], failures: list[str]) -> tuple[str, int]:
    hank = cookies["summary designer"]
    form = json_of(client.request("GET", "/api/form", cookie=hank, origin=None)) or {}
    saved = client.request(
        "POST",
        "/api/form",
        body=WEB["form_payload"](int(form.get("revision", 1)), SUM_TITLE, SUM_FIELDS),
        cookie=hank,
        extra_headers=scope("hank", SUM_APP),
    )
    expect(saved.status == 200, "summary kinds form save failed", failures)
    revision = int((json_of(saved) or {}).get("revision", 2))
    empty = check_summary_matches_report(client, hank, failures, "summary empty")
    colour = next((f for f in (empty.get("fields") or []) if isinstance(f, dict) and f.get("label") == "Colour"), {})
    expect(
        [c.get("value") for c in (colour.get("counts") or [])] == ["Red", "Green", "Blue"]
        and all(c.get("count") == 0 for c in (colour.get("counts") or [])),
        "empty summary did not list choice options in order with zero counts",
        failures,
    )
    flag = next((f for f in (empty.get("fields") or []) if isinstance(f, dict) and f.get("label") == "Flag"), {})
    expect(
        flag.get("counts") == [{"value": True, "count": 0}, {"value": False, "count": 0}],
        "empty summary checkbox counts were not true then false",
        failures,
    )
    create(client, hank, revision, ["alpha-sum", "Red", True], failures, user="hank", app=SUM_APP)
    create(client, hank, revision, ["beta-sum", "Blue", False], failures, user="hank", app=SUM_APP)
    create(client, hank, revision, ["gamma-sum", None, None], failures, user="hank", app=SUM_APP)
    create(client, hank, revision, ["delta-sum", "Red", True], failures, user="hank", app=SUM_APP)
    create(client, hank, revision, [f"{V_MARK}-sum", "Blue", False], failures, user="hank", app=SUM_APP)
    return hank, revision


def check_summary_kinds(client: Any, cookies: dict[str, str], revision: int, failures: list[str]) -> None:
    hank = cookies["summary designer"]
    body = check_summary_matches_report(client, hank, failures, "summary kinds")
    expect(body.get("app") == SUM_APP and body.get("revision") == revision, "summary kinds identity mismatch", failures)
    fields = body.get("fields") if isinstance(body.get("fields"), list) else []
    expect([f.get("index") for f in fields if isinstance(f, dict)] == [1, 2], "summary kinds field order mismatch", failures)
    colour = next((f for f in fields if isinstance(f, dict) and f.get("kind") == "choice"), {})
    colour_counts = colour.get("counts") if isinstance(colour.get("counts"), list) else []
    expect(
        [c.get("value") for c in colour_counts] == ["Red", "Green", "Blue", None],
        "summary choice counts were not option order then blank",
        failures,
    )
    expect(any(c.get("value") == "Green" and c.get("count") == 0 for c in colour_counts), "summary omitted a zero-count option", failures)
    expect(any(c.get("value") is None and int(c.get("count") or 0) > 0 for c in colour_counts), "summary omitted a blank choice count", failures)
    flag = next((f for f in fields if isinstance(f, dict) and f.get("kind") == "checkbox"), {})
    flag_counts = flag.get("counts") if isinstance(flag.get("counts"), list) else []
    expect(
        [c.get("value") for c in flag_counts[:2]] == [True, False],
        "summary checkbox counts were not true then false",
        failures,
    )
    expect(any(c.get("value") is True and int(c.get("count") or 0) > 0 for c in flag_counts), "summary missing checkbox true", failures)
    expect(any(c.get("value") is False and int(c.get("count") or 0) > 0 for c in flag_counts), "summary missing checkbox false", failures)
    expect(any(c.get("value") is None and int(c.get("count") or 0) > 0 for c in flag_counts), "summary missing checkbox blank", failures)
    for q in ("alpha-sum", "Red", "true", "Blue", "zzz-no-match", ""):
        filtered = check_summary_matches_report(client, hank, failures, f"summary q={q!r}", q=q)
        report_ids = [r.get("id") for r in ((json_of(report(client, hank, q=q)) or {}).get("rows") or [])]
        expect(filtered.get("total") == len(report_ids), f"summary q={q!r} total differs from report", failures)
    none = check_summary_matches_report(client, hank, failures, "summary no match", q="zzz-no-match")
    expect(none.get("total") == 0, "summary no-match total was not 0", failures)
    viewer = check_summary_matches_report(client, cookies["summary viewer"], failures, "summary viewer")
    expect(viewer.get("fields") == body.get("fields") and viewer.get("total") == body.get("total"), "summary viewer differed from designer", failures)
    report_summary(client, hank, q=Q_MARK)
    report_summary(client, hank, q=V_MARK)


def check_summary_csvkinds(client: Any, cookies: dict[str, str], failures: list[str]) -> None:
    body = check_summary_matches_report(client, cookies["csv designer"], failures, "csvkinds summary")
    fields = body.get("fields") if isinstance(body.get("fields"), list) else []
    expect(len(fields) == 1 and fields[0].get("kind") == "checkbox", "csvkinds summary fields mismatch", failures)
    counts = fields[0].get("counts") if fields and isinstance(fields[0], dict) else []
    expect([c.get("value") for c in counts[:2]] == [True, False], "csvkinds summary checkbox order mismatch", failures)
    expect(any(c.get("value") is True and int(c.get("count") or 0) > 0 for c in counts), "csvkinds summary missing true", failures)
    expect(any(c.get("value") is False and int(c.get("count") or 0) > 0 for c in counts), "csvkinds summary missing false", failures)
    expect(any(c.get("value") is None and int(c.get("count") or 0) > 0 for c in counts), "csvkinds summary missing blank", failures)
    viewer = check_summary_matches_report(client, cookies["csv viewer"], failures, "csvkinds summary viewer")
    expect(viewer.get("fields") == fields, "csvkinds summary viewer differed from designer", failures)


def check_summary_empty_fields(client: Any, cookies: dict[str, str], failures: list[str]) -> None:
    body = check_summary_matches_report(client, cookies["ledger designer"], failures, "ledger summary")
    expect(body.get("fields") == [], "ledger summary fields were not empty", failures)
    expect(body.get("total") == 1, "ledger summary total mismatch", failures)
    report_body = json_of(report(client, cookies["ledger designer"])) or {}
    expect(tally_report(report_body if isinstance(report_body, dict) else {}) == [], "ledger report tally was not empty", failures)


def check_summary_denials(client: Any, alice: str, failures: list[str]) -> None:
    expect(denied(report_summary(client, None), {401}), "summary without session was not 401", failures)
    expect(denied(report_summary(client, "bogus-session"), {401}), "summary with bogus session was not 401", failures)
    bad_origin = report_summary(client, alice, origin="https://evil.test")
    expect(
        bad_origin.status in {400, 401, 403} and "fields" not in (json_of(bad_origin) or {}),
        "summary foreign Origin was not refused",
        failures,
    )
    mismatch = report_summary(client, alice, extra_headers=scope("bob", "inventory"))
    expect(denied(mismatch, {412}), "summary mismatched X-Formalys-Scope was not 412", failures)
    expect(denied(report_summary(client, alice, raw="?unknown=1"), {422}), "summary unknown query key was not 422", failures)
    expect(denied(report_summary(client, alice, q="q" * 101), {422}), "summary q over 100 chars was not 422", failures)
    ok_scope = report_summary(client, alice, extra_headers=scope("alice", "inventory"))
    expect(ok_scope.status == 200, "summary matching X-Formalys-Scope was refused", failures)


def check_summary_limit(client: Any, cookies: dict[str, str], failures: list[str]) -> None:
    alice = cookies["designer"]
    over = report(client, alice)
    expect(denied(over, {413}), "summary limit fixture report was not 413", failures)
    summ = report_summary(client, alice)
    expect(summ.status == 200, "summary over 250 matches was refused", failures)
    body = check_summary_shape(
        json_of(summ),
        "inventory",
        TITLE,
        int((json_of(client.request("GET", "/api/form", cookie=alice, origin=None)) or {}).get("revision") or 0),
        failures,
        "inventory over 250",
    )
    total = int(body.get("total") or 0)
    expect(total > 250, "summary total was not greater than 250", failures)
    expect(total == len(records_ids(client, alice)), "summary total differed from records API", failures)
    expect(denied(report(client, alice), {413}), "report stopped returning 413 after summary", failures)
    narrowed = check_summary_matches_report(client, alice, failures, "inventory q=fill-251", q="fill-251")
    expect(narrowed.get("total") == 1, "narrowed summary after 413 did not return one match", failures)
    check_summary_matches_report(client, alice, failures, "inventory q=page-1", q="page-1")
    viewer = report_summary(client, cookies["viewer"])
    expect(viewer.status == 200, "inventory viewer summary was refused", failures)
    expect((json_of(viewer) or {}).get("total") == total, "inventory viewer summary total mismatch", failures)
    report_summary(client, alice, q=Q_MARK)
    report_summary(client, alice, q=V_MARK)
    report_summary(client, alice, raw="?unknown=1")
    report_summary(client, alice, q="q" * 101)


def check_summary_audit(client: Any, alice: str, failures: list[str]) -> None:
    payload = audit_payload(client, alice)
    events = payload.get("events") if isinstance(payload, dict) else None
    expect(isinstance(events, list), "audit events missing for summary", failures)
    events = events if isinstance(events, list) else []
    reads = [e for e in events if isinstance(e, dict) and e.get("action") == "report.summary"]
    expect(any(e.get("ok") is True for e in reads), "audit missing successful report.summary", failures)
    expect(any(e.get("ok") is False for e in reads), "audit missing refused report.summary", failures)
    expect(all(e.get("target") is None for e in reads), "audit report.summary target was not null", failures)
    blob = json.dumps(payload, ensure_ascii=True)
    expect(Q_MARK not in blob, "audit leaked the summary q value", failures)
    expect(V_MARK not in blob, "audit leaked a summary row value", failures)
    expect(TITLE not in blob, "audit leaked the form title after summary", failures)
    expect(SUM_TITLE not in blob, "audit leaked the summary form title", failures)
    expect(CSV_TITLE not in blob, "audit leaked the CSV form title after summary", failures)
    for label in SUM_LABELS:
        expect(label not in blob, f"audit leaked the field label {label}", failures)


def check_audit(client: Any, alice: str, failures: list[str]) -> None:
    payload = audit_payload(client, alice)
    events = payload.get("events") if isinstance(payload, dict) else None
    expect(isinstance(events, list), "audit events missing", failures)
    events = events if isinstance(events, list) else []
    reads = [e for e in events if isinstance(e, dict) and e.get("action") == "report.read"]
    expect(any(e.get("ok") is True for e in reads), "audit missing successful report.read", failures)
    expect(any(e.get("ok") is False for e in reads), "audit missing refused report.read", failures)
    blob = json.dumps(payload, ensure_ascii=True)
    expect(Q_MARK not in blob, "audit leaked the q value", failures)
    expect(V_MARK not in blob, "audit leaked a row value", failures)
    expect(TITLE not in blob, "audit leaked the form title", failures)


def run_suite(exe: str) -> list[str]:
    failures: list[str] = []
    with tempfile.TemporaryDirectory(prefix="formalys-report-smoke-") as tmp:
        root = Path(tmp)
        tls = root / "tls"
        tls.mkdir()
        ca_pem = WEB["write_ca"](tls)
        context = WEB["ssl_context"](ca_pem)
        cli = WEB["Cli"](exe)
        host, port = "report.test", WEB["free_port"]()
        origin = WEB["origin_for"](host, port)
        cert, key = WEB["write_server_cert"](tls, ca_pem, host)
        db = root / "report.db"
        cli.init(db, "report", "DEV", origin)
        keys = {
            "designer": cli.issue(db, "report", "DEV", origin, "alice", "designer", "inventory"),
            "viewer": cli.issue(db, "report", "DEV", origin, "bob", "viewer", "inventory"),
            "admin": cli.issue(db, "report", "DEV", origin, "dana", "app-admin", "inventory"),
            "ledger designer": cli.issue(db, "report", "DEV", origin, "carol", "designer", "ledger"),
            "csv designer": cli.issue(db, "report", "DEV", origin, "erin", "designer", CSV_APP),
            "csv viewer": cli.issue(db, "report", "DEV", origin, "gina", "viewer", CSV_APP),
            "summary designer": cli.issue(db, "report", "DEV", origin, "hank", "designer", SUM_APP),
            "summary viewer": cli.issue(db, "report", "DEV", origin, "iris", "viewer", SUM_APP),
        }
        server = WEB["Server"](exe, db, "report", "DEV", origin, cert, key, host, port, context)
        try:
            server.start()
            client = server.client
            cookies = {name: login_ok(client, k, failures, name) for name, k in keys.items()}
            alice = cookies["designer"]
            form = json_of(client.request("GET", "/api/form", cookie=alice, origin=None)) or {}
            saved = client.request(
                "POST",
                "/api/form",
                body=WEB["form_payload"](int(form.get("revision", 1)), TITLE, FIELDS),
                cookie=alice,
                extra_headers=scope("alice", "inventory"),
            )
            expect(saved.status == 200, "typed form save failed", failures)
            revision = int((json_of(saved) or {}).get("revision", 2))

            empty = json_of(report(client, alice)) or {}
            expect(empty.get("rows") == [] and empty.get("fields") == FIELDS and empty.get("title") == TITLE, "empty app report mismatch", failures)

            names = ["Alpha", "alphabet", "100%", "1000", f"{V_MARK}-row", "under_score"]
            names += [f"page-{i}" for i in range(1, 25)]
            for i, name in enumerate(names):
                create(client, alice, revision, [name, i if i % 2 else None, "2026-12-19" if i % 3 == 0 else None, True], failures)
            ledger = client.request(
                "POST",
                "/api/records",
                body={"op": "create", "revision": 1, "values": ["ledger-only"]},
                cookie=cookies["ledger designer"],
                extra_headers=scope("carol", "ledger"),
            )
            expect(ledger.status == 200, "ledger record create failed", failures)
            body = check_shape(client, alice, revision, failures)
            all_ids = [r["id"] for r in body.get("rows") or []]
            expect(len(all_ids) == len(names), "report row count mismatch", failures)
            check_denials(client, alice, failures)
            check_filter(client, alice, failures)
            # Marker in q, hitting nothing and something, for the audit check.
            report(client, alice, q=Q_MARK)
            report(client, alice, q=V_MARK)
            check_roles(client, cookies, all_ids, failures)
            # Old record APIs still work.
            listed = json_of(client.request("GET", "/api/records?page=2", cookie=alice, origin=None)) or {}
            expect(listed.get("page") == 2 and listed.get("total") == len(names), "records API pagination broke", failures)
            expect(client.request("GET", "/api/form", cookie=alice, origin=None).status == 200, "form API broke", failures)
            expect(client.request("GET", "/api/members", cookie=cookies["admin"], origin=None).status == 200, "members API broke", failures)
            _, csv_revision = setup_csv_kinds(client, cookies, failures)
            check_csv_inventory(client, cookies, revision, failures)
            check_csv_kinds(client, cookies, csv_revision, failures)
            check_limit(client, alice, revision, failures)
            check_csv_limit(client, alice, failures)
            check_audit(client, alice, failures)
            check_csv_audit(client, alice, failures)
            _, sum_revision = setup_summary_kinds(client, cookies, failures)
            check_summary_kinds(client, cookies, sum_revision, failures)
            check_summary_csvkinds(client, cookies, failures)
            check_summary_empty_fields(client, cookies, failures)
            check_summary_denials(client, alice, failures)
            check_summary_limit(client, cookies, failures)
            check_summary_audit(client, alice, failures)
            out = client.request("POST", "/api/logout", body={}, cookie=alice)
            expect(out.status == 200, "logout failed", failures)
            expect(denied(report(client, alice), {401}), "report after logout was not 401", failures)
            expect(csv_refusal(report_csv(client, alice), {401}), "CSV after logout was not 401 JSON", failures)
            expect(denied(report_summary(client, alice), {401}), "summary after logout was not 401", failures)
        finally:
            server.stop()
    return failures


def main(argv: list[str]) -> int:
    if len(argv) != 2 or argv[1] in {"-h", "--help"}:
        print("usage: report-smoke.py EXECUTABLE", file=sys.stderr)
        print("local synthetic HTTPS report smoke; tempdir; loopback; no live targets", file=sys.stderr)
        return 2 if len(argv) != 2 else 0
    exe = os.path.abspath(argv[1])
    if not os.path.isfile(exe) or not os.access(exe, os.X_OK):
        die(f"executable not found or not executable: {exe}")
    if not WEB["shutil_which_openssl"]():
        die("openssl is required")

    print("formalys local synthetic report smoke")
    print("scope: local tempdir loopback only; custom CA; no live targets")
    print(f"executable: {exe}")
    failures = run_suite(exe)
    if failures:
        print("summary: fail")
        for reason in failures:
            print(f"  check: {WEB['redact'](reason)}")
        return 1
    print("summary: pass")
    print("checks: shape newest-first multi-page filter limit 413 roles")
    print("        guards audit-without-values old-api compatibility")
    print("        csv headers BOM CRLF quoting formula-guard q 422 413 401 origin viewer audit")
    print("        summary shape tally q zero blank checkbox 250+ 422 401 origin 412 viewer audit")
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv))
