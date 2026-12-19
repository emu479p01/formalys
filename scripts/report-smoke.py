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
FQ_MARK = "flt-q-marker-2b90"
FV_MARK = "flt-value-secret-c4e1"
TITLE = "Report smoke form"
TOP_KEYS = {"app", "title", "revision", "fields", "sort", "filter", "rows"}
DEFAULT_SORT = {"by": "id", "dir": "desc"}
SORT_APP = "sortkinds"
SORT_TITLE = "Sort kinds form"
SORT_FIELDS = [
    {"label": "Name", "kind": "text", "required": False},
    {"label": "Qty", "kind": "number", "required": False},
    {"label": "Due", "kind": "date", "required": False},
    {"label": "Done", "kind": "checkbox", "required": False},
    {"label": "Colour", "kind": "choice", "required": False, "options": ["Red", "red", "Blue"]},
    {"label": "Parent", "kind": "reference", "required": False},
]
SORT_KIND_INDEX = {"text": 0, "number": 1, "date": 2, "checkbox": 3, "choice": 4, "reference": 5}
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
SUM_TOP = {"app", "title", "revision", "total", "filter", "fields"}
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
    expect(WEB["fields_match"](body.get("fields"), FIELDS), "report fields mismatch", failures)
    expect(body.get("sort") == DEFAULT_SORT, "report default sort key mismatch", failures)
    expect(body.get("filter") is None, "unfiltered report filter was not null", failures)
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
        expect(got.get("filter") is None, f"unfiltered records page {page} filter was not null", failures)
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
    expect(none.get("rows") == [] and WEB["fields_match"](none.get("fields"), FIELDS), "empty match did not return empty rows with fields", failures)


def check_roles(client: Any, cookies: dict[str, str], all_ids: list[int], failures: list[str]) -> None:
    for name, cookie in cookies.items():
        if name in {
            "ledger designer",
            "csv designer",
            "csv viewer",
            "summary designer",
            "summary viewer",
            "sort designer",
            "sort viewer",
        }:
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
    expect("filter" in body, f"{label} summary missing filter key", failures)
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
    expect(report_body.get("filter") is None, f"{label} unfiltered report filter was not null", failures)
    expect(summary_body.get("filter") is None, f"{label} unfiltered summary filter was not null", failures)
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


def sort_raw(
    q: str | None = None,
    sort: str | None = None,
    direction: str | None = None,
    page: int | None = None,
) -> str:
    query: dict[str, str] = {}
    if page is not None:
        query["page"] = str(page)
    if q is not None:
        query["q"] = q
    if sort is not None:
        query["sort"] = sort
    if direction is not None:
        query["dir"] = direction
    return ("?" + urlencode(query)) if query else ""


def expected_sort(sort: str | None, direction: str | None) -> dict[str, Any]:
    by: Any = "id" if sort in {None, "id"} else int(sort)
    dir_value = "asc" if direction == "asc" else "desc"
    return {"by": by, "dir": dir_value}


def field_value(row: dict[str, Any], index: int) -> Any:
    values = row.get("values") if isinstance(row.get("values"), list) else []
    return values[index] if index < len(values) else None


def expected_sorted_ids(rows: list[dict[str, Any]], fields: list[Any], sort: str | None, direction: str | None) -> list[int]:
    reverse = direction != "asc"
    present_rows = [r for r in rows if isinstance(r, dict) and isinstance(r.get("id"), int)]
    if sort in {None, "id"}:
        return [r["id"] for r in sorted(present_rows, key=lambda r: r["id"], reverse=reverse)]
    index = int(sort)
    field = fields[index] if index < len(fields) and isinstance(fields[index], dict) else {}
    kind = str(field.get("kind") or "")
    filled = [r for r in present_rows if field_value(r, index) is not None]
    missing = [r for r in present_rows if field_value(r, index) is None]

    def typed(row: dict[str, Any]) -> tuple[Any, ...]:
        value = field_value(row, index)
        if kind in {"text", "choice"}:
            text = str(value)
            return (text.lower(), text, row["id"])
        if kind == "checkbox":
            return (bool(value), row["id"])
        return (value, row["id"])

    filled.sort(key=typed, reverse=reverse)
    missing.sort(key=lambda r: r["id"], reverse=reverse)
    return [r["id"] for r in filled + missing]


def report_rows(client: Any, cookie: str, failures: list[str], label: str, raw: str = "") -> tuple[dict[str, Any], list[dict[str, Any]]]:
    resp = report(client, cookie, raw=raw or None)
    expect(resp.status == 200, f"{label} report GET failed", failures)
    body = json_of(resp) if resp.status == 200 else {}
    body = body if isinstance(body, dict) else {}
    rows = [r for r in (body.get("rows") or []) if isinstance(r, dict)]
    return body, rows


def records_concat(
    client: Any,
    cookie: str,
    failures: list[str],
    label: str,
    q: str | None = None,
    sort: str | None = None,
    direction: str | None = None,
    extra: dict[str, str] | None = None,
    want_filter: Any = None,
) -> tuple[list[int], dict[str, Any]]:
    ids: list[int] = []
    page = 1
    sort_obj: dict[str, Any] = {}
    total = 0
    while True:
        raw = sort_raw(q=q, sort=sort, direction=direction, page=page)
        if extra:
            raw = (raw + "&" if raw else "?") + urlencode(extra)
        resp = client.request("GET", "/api/records" + raw, cookie=cookie, origin=None)
        expect(resp.status == 200, f"{label} records page {page} failed", failures)
        body = json_of(resp) if resp.status == 200 else {}
        body = body if isinstance(body, dict) else {}
        sort_obj = body.get("sort") if isinstance(body.get("sort"), dict) else {}
        if extra is not None or want_filter is not None:
            expect(body.get("filter") == want_filter, f"{label} records page {page} filter key mismatch", failures)
        total = int(body.get("total") or 0)
        rows = body.get("records") or []
        expect(isinstance(rows, list), f"{label} records page {page} missing rows", failures)
        page_ids = [r.get("id") for r in rows if isinstance(r, dict)]
        ids += [i for i in page_ids if isinstance(i, int)]
        if not rows or len(ids) >= total:
            break
        page += 1
        if page > 40:
            expect(False, f"{label} records paging did not terminate", failures)
            break
    expect(len(ids) == total, f"{label} records pages length differed from total", failures)
    expect(len(ids) == len(set(ids)), f"{label} records pages had duplicate ids", failures)
    return ids, sort_obj


def csv_ids(client: Any, cookie: str, failures: list[str], label: str, raw: str) -> list[int]:
    resp = report_csv(client, cookie, raw=raw or None)
    body = json_of(report(client, cookie, raw=raw or None)) or {}
    body = body if isinstance(body, dict) else {}
    csv_success_headers(resp, str(body.get("app") or ""), int(body.get("revision") or 0), failures, label)
    parsed = parse_csv(resp, failures, label)
    ids: list[int] = []
    for row in parsed[1:]:
        try:
            ids.append(int(row[0]))
        except (IndexError, ValueError):
            expect(False, f"{label} CSV id was not an integer", failures)
    return ids


def setup_sort_kinds(client: Any, cookies: dict[str, str], failures: list[str]) -> tuple[str, int]:
    jade = cookies["sort designer"]
    form = json_of(client.request("GET", "/api/form", cookie=jade, origin=None)) or {}
    saved = client.request(
        "POST",
        "/api/form",
        body=WEB["form_payload"](int(form.get("revision", 1)), SORT_TITLE, SORT_FIELDS),
        cookie=jade,
        extra_headers=scope("jade", SORT_APP),
    )
    expect(saved.status == 200, "sort kinds form save failed", failures)
    revision = int((json_of(saved) or {}).get("revision", 2))
    create(client, jade, revision, ["parent-a", None, None, None, None, None], failures, user="jade", app=SORT_APP)
    create(client, jade, revision, ["parent-b", None, None, None, None, None], failures, user="jade", app=SORT_APP)
    parents = [r.get("id") for r in ((json_of(report(client, jade)) or {}).get("rows") or []) if isinstance(r, dict)]
    expect(len(parents) == 2 and all(isinstance(i, int) for i in parents), "sort kinds parent ids missing", failures)
    parent_b = int(parents[0]) if parents else 2
    parent_a = int(parents[1]) if len(parents) > 1 else 1
    fixtures = [
        ["beta", 10, "2024-03-01", True, "Blue", parent_a],
        ["Alpha", 2, "2023-01-01", False, "Red", parent_b],
        ["alpha", 2, "2024-03-01", True, "red", parent_a],
        ["BETA", None, None, None, None, None],
        [None, -3, "2025-12-19", False, "Blue", parent_b],
        ["gamma", 2.5, "2023-01-01", True, "Red", None],
        [None, None, None, None, None, None],
        ["beta", 10, "2024-03-01", False, "red", parent_a],
    ]
    for vals in fixtures:
        create(client, jade, revision, vals, failures, user="jade", app=SORT_APP)
    return jade, revision


def check_sort_case(
    client: Any,
    cookie: str,
    failures: list[str],
    label: str,
    fields: list[Any],
    base_rows: list[dict[str, Any]],
    sort: str | None,
    direction: str | None,
    q: str | None = None,
) -> list[int]:
    raw = sort_raw(q=q, sort=sort, direction=direction)
    want_sort = expected_sort(sort, direction)
    matching = base_rows
    if q:
        _, matching = report_rows(client, cookie, failures, f"{label} q source", raw=sort_raw(q=q))
    want = expected_sorted_ids(matching, fields, sort, direction)
    body, rows = report_rows(client, cookie, failures, label, raw=raw)
    got = [r.get("id") for r in rows]
    expect(body.get("sort") == want_sort, f"{label} report sort key mismatch", failures)
    expect(got == want, f"{label} report order mismatch", failures)
    rec_ids, rec_sort = records_concat(client, cookie, failures, label, q=q, sort=sort, direction=direction)
    expect(rec_sort == want_sort, f"{label} records sort key mismatch", failures)
    expect(rec_ids == want, f"{label} records pages differed from expected order", failures)
    expect(csv_ids(client, cookie, failures, label, raw) == want, f"{label} CSV order mismatch", failures)
    return want


def check_sorting(client: Any, cookies: dict[str, str], failures: list[str]) -> None:
    alice = cookies["designer"]
    jade = cookies["sort designer"]
    inventory_body, inventory_rows = report_rows(client, alice, failures, "inventory default")
    expect(inventory_body.get("sort") == DEFAULT_SORT, "inventory default report sort changed", failures)
    default_ids = [r.get("id") for r in inventory_rows]
    expect(default_ids == sorted(default_ids, reverse=True), "inventory default order changed", failures)
    listed = json_of(client.request("GET", "/api/records?page=1", cookie=alice, origin=None)) or {}
    expect(listed.get("sort") == DEFAULT_SORT, "records default sort key mismatch", failures)
    expect(listed.get("filter") is None, "unfiltered records filter was not null", failures)
    for raw, sort, direction in (
        ("", None, None),
        ("?sort=id", "id", None),
        ("?dir=desc", None, "desc"),
        ("?sort=id&dir=desc", "id", "desc"),
        ("?dir=asc", None, "asc"),
        ("?sort=id&dir=asc", "id", "asc"),
    ):
        check_sort_case(
            client,
            alice,
            failures,
            f"inventory {raw or 'default'}",
            inventory_body.get("fields") or FIELDS,
            inventory_rows,
            sort,
            direction,
        )

    sort_body, sort_rows = report_rows(client, jade, failures, "sortkinds default")
    expect(WEB["fields_match"](sort_body.get("fields"), SORT_FIELDS), "sortkinds fields mismatch", failures)
    expect(sort_body.get("sort") == DEFAULT_SORT, "sortkinds default sort key mismatch", failures)
    fields = sort_body.get("fields") if isinstance(sort_body.get("fields"), list) else SORT_FIELDS
    values = [v for r in sort_rows for v in (r.get("values") or [])]
    expect(None in values, "sortkinds fixture lacked a null cell", failures)
    expect(True in values and False in values, "sortkinds fixture lacked both checkbox values", failures)
    expect("Red" in values and "red" in values, "sortkinds fixture lacked case-variant choices", failures)
    for kind, index in SORT_KIND_INDEX.items():
        column = [field_value(r, index) for r in sort_rows]
        expect(None in column, f"sortkinds {kind} fixture lacked a null", failures)
        expect(len({v for v in column if v is not None}) < sum(1 for v in column if v is not None), f"sortkinds {kind} fixture lacked a tie", failures)
        for direction in ("asc", "desc"):
            check_sort_case(
                client,
                jade,
                failures,
                f"sortkinds {kind} {direction}",
                fields,
                sort_rows,
                str(index),
                direction,
            )

    expect(len(inventory_rows) > 20, "inventory sort fixture did not span records pages", failures)
    for sort, direction in (("0", "asc"), ("1", "desc"), ("id", "asc")):
        check_sort_case(
            client,
            alice,
            failures,
            f"inventory pages sort={sort} dir={direction}",
            inventory_body.get("fields") or FIELDS,
            inventory_rows,
            sort,
            direction,
        )
        check_sort_case(
            client,
            alice,
            failures,
            f"inventory q=page- sort={sort} dir={direction}",
            inventory_body.get("fields") or FIELDS,
            inventory_rows,
            sort,
            direction,
            q="page-",
        )

    invalid = (
        "?sort=ASC",
        "?dir=ASC",
        "?sort=01",
        "?sort=%2B1",
        "?sort=4",
        "?sort=99",
        "?sort=",
        "?dir=",
        "?sort=0&sort=1",
        "?dir=asc&dir=desc",
        "?sort=id&sort=id",
    )
    for raw in invalid:
        rec = client.request("GET", "/api/records" + raw, cookie=alice, origin=None)
        expect(denied(rec, {422}), f"records {raw} was not 422", failures)
        expect(denied(report(client, alice, raw=raw), {422}), f"report {raw} was not 422", failures)
        expect(csv_refusal(report_csv(client, alice, raw=raw), {422}), f"CSV {raw} was not 422 JSON", failures)
    for raw in ("?sort=id", "?dir=asc", "?sort=0&dir=desc", "?q=page-&sort=0"):
        expect(denied(report_summary(client, alice, raw=raw), {422}), f"summary {raw} was not 422", failures)
    expect(report_summary(client, alice, q="page-1").status == 200, "summary without sort was refused", failures)

    viewer = cookies["viewer"]
    want = check_sort_case(
        client,
        viewer,
        failures,
        "inventory viewer sort",
        inventory_body.get("fields") or FIELDS,
        inventory_rows,
        "0",
        "asc",
    )
    designer_sorted = expected_sorted_ids(inventory_rows, inventory_body.get("fields") or FIELDS, "0", "asc")
    expect(want == designer_sorted, "viewer sorted ids differed from designer", failures)
    sort_viewer = cookies["sort viewer"]
    check_sort_case(
        client,
        sort_viewer,
        failures,
        "sortkinds viewer sort",
        fields,
        sort_rows,
        "4",
        "desc",
    )


def error_text(resp: Any) -> str:
    body = json_of(resp)
    if isinstance(body, dict) and isinstance(body.get("error"), str):
        return str(body.get("error"))
    return ""


def value_filter_raw(
    *,
    field: str | None = None,
    value: str | None = None,
    blank: str | None = None,
    q: str | None = None,
    sort: str | None = None,
    direction: str | None = None,
    page: int | None = None,
) -> str:
    query: dict[str, str] = {}
    if page is not None:
        query["page"] = str(page)
    if q is not None:
        query["q"] = q
    if sort is not None:
        query["sort"] = sort
    if direction is not None:
        query["dir"] = direction
    if field is not None:
        query["field"] = field
    if value is not None:
        query["value"] = value
    if blank is not None:
        query["blank"] = blank
    return ("?" + urlencode(query)) if query else ""


def expected_filter_json(field: int, value: Any = None, blank: bool = False) -> dict[str, Any]:
    if blank:
        return {"field": field, "blank": True}
    return {"field": field, "value": value}


def rows_matching_filter(
    rows: list[dict[str, Any]],
    field: int,
    value: Any = None,
    blank: bool = False,
) -> list[dict[str, Any]]:
    matched: list[dict[str, Any]] = []
    for row in rows:
        cell = field_value(row, field)
        if blank:
            if cell is None:
                matched.append(row)
        elif cell == value:
            matched.append(row)
    return matched


def extra_filter_query(field: int, value: Any = None, blank: bool = False) -> dict[str, str]:
    extra = {"field": str(field)}
    if blank:
        extra["blank"] = "true"
    elif value is True:
        extra["value"] = "true"
    elif value is False:
        extra["value"] = "false"
    else:
        extra["value"] = str(value)
    return extra


def check_value_case(
    client: Any,
    cookie: str,
    failures: list[str],
    label: str,
    fields: list[Any],
    field: int,
    value: Any = None,
    blank: bool = False,
    q: str | None = None,
    sort: str | None = None,
    direction: str | None = None,
) -> list[int]:
    want_filter = expected_filter_json(field, value=value, blank=blank)
    extra = extra_filter_query(field, value=value, blank=blank)
    _, q_rows = report_rows(client, cookie, failures, f"{label} q source", raw=sort_raw(q=q) or None)
    matched = rows_matching_filter(q_rows, field, value=value, blank=blank)
    want = expected_sorted_ids(matched, fields, sort, direction)
    raw = value_filter_raw(
        field=str(field),
        value=extra.get("value"),
        blank=extra.get("blank"),
        q=q,
        sort=sort,
        direction=direction,
    )
    body, rows = report_rows(client, cookie, failures, label, raw=raw)
    got = [r.get("id") for r in rows]
    expect(body.get("filter") == want_filter, f"{label} report filter key mismatch", failures)
    expect(got == want, f"{label} report ids differed from Python tally", failures)
    expect(
        all(
            (field_value(r, field) is None) if blank else (field_value(r, field) == value)
            for r in rows
        ),
        f"{label} report row failed the filter predicate",
        failures,
    )
    rec_ids, rec_sort = records_concat(
        client,
        cookie,
        failures,
        label,
        q=q,
        sort=sort,
        direction=direction,
        extra=extra,
        want_filter=want_filter,
    )
    expect(rec_sort == expected_sort(sort, direction), f"{label} records sort key mismatch", failures)
    expect(rec_ids == want, f"{label} records pages differed from Python tally", failures)
    expect(csv_ids(client, cookie, failures, label, raw) == want, f"{label} CSV ids differed from Python tally", failures)
    sum_raw = value_filter_raw(
        field=str(field),
        value=extra.get("value"),
        blank=extra.get("blank"),
        q=q,
    )
    sum_resp = report_summary(client, cookie, raw=sum_raw)
    expect(sum_resp.status == 200, f"{label} summary GET failed", failures)
    summary_body = check_summary_shape(
        json_of(sum_resp),
        str(body.get("app") or ""),
        str(body.get("title") or ""),
        int(body.get("revision") or 0),
        failures,
        label,
    )
    expect(summary_body.get("filter") == want_filter, f"{label} summary filter key mismatch", failures)
    expect(summary_body.get("total") == len(want), f"{label} summary total differed from Python tally", failures)
    tally_body = {"fields": fields, "rows": matched}
    expect(summary_body.get("fields") == tally_report(tally_body), f"{label} summary counts differed from Python tally", failures)
    return want


def refuse_filter(client: Any, cookie: str, failures: list[str], raw: str, records_error: str) -> None:
    rec = client.request("GET", "/api/records" + raw, cookie=cookie, origin=None)
    expect(denied(rec, {422}), f"records {raw} was not 422", failures)
    expect(error_text(rec) == records_error, f"records {raw} error was {error_text(rec)!r}", failures)
    expect("records" not in (json_of(rec) or {}), f"records {raw} 422 body carried records", failures)
    rep = report(client, cookie, raw=raw)
    expect(denied(rep, {422}), f"report {raw} was not 422", failures)
    expect("rows" not in (json_of(rep) or {}), f"report {raw} 422 body carried rows", failures)
    csv_resp = report_csv(client, cookie, raw=raw)
    expect(csv_refusal(csv_resp, {422}), f"CSV {raw} was not 422 JSON", failures)
    summ = report_summary(client, cookie, raw=raw)
    expect(denied(summ, {422}), f"summary {raw} was not 422", failures)
    expect("fields" not in (json_of(summ) or {}), f"summary {raw} 422 body carried fields", failures)
    if records_error == "invalid filter":
        expect(error_text(rep) == "invalid filter", f"report {raw} error was {error_text(rep)!r}", failures)
        expect(error_text(csv_resp) == "invalid filter", f"CSV {raw} error was {error_text(csv_resp)!r}", failures)
        expect(error_text(summ) == "invalid filter", f"summary {raw} error was {error_text(summ)!r}", failures)


def check_value_filters(client: Any, cookies: dict[str, str], failures: list[str]) -> None:
    jade = cookies["sort designer"]
    kyle = cookies["sort viewer"]
    alice = cookies["designer"]
    form = json_of(client.request("GET", "/api/form", cookie=jade, origin=None)) or {}
    revision = int(form.get("revision") or 0)
    short = client.request(
        "POST",
        "/api/records",
        body={"op": "create", "revision": revision, "values": ["short-body"]},
        cookie=jade,
        extra_headers=scope("jade", SORT_APP),
    )
    expect(short.status == 422, "public records API accepted a body shorter than the form", failures)
    short_import = client.request(
        "POST",
        "/api/import",
        body={
            "package": {
                "format": "formalys.records.v1",
                "app": SORT_APP,
                "fields": SORT_FIELDS,
                "rows": [{"id": 1, "values": ["short-body"]}],
            }
        },
        cookie=jade,
        extra_headers=scope("jade", SORT_APP),
    )
    expect(short_import.status == 422, "public import API accepted a body shorter than the form", failures)
    for n in range(22):
        name = FQ_MARK if n < 4 else f"flt-page-{n}"
        done: Any = True if n % 3 == 0 else (False if n % 3 == 1 else None)
        create(
            client,
            jade,
            revision,
            [name, n, None, done, "Red", None],
            failures,
            user="jade",
            app=SORT_APP,
        )
    for n in range(4):
        create(
            client,
            jade,
            revision,
            [FQ_MARK if n < 2 else f"flt-blue-{n}", n, None, False, "Blue", None],
            failures,
            user="jade",
            app=SORT_APP,
        )
    create(
        client,
        jade,
        revision,
        [FV_MARK, None, None, None, None, None],
        failures,
        user="jade",
        app=SORT_APP,
    )
    sort_body, sort_rows = report_rows(client, jade, failures, "sortkinds unfiltered for value filter")
    expect(sort_body.get("filter") is None, "unfiltered sortkinds report filter was not null", failures)
    fields = sort_body.get("fields") if isinstance(sort_body.get("fields"), list) else SORT_FIELDS
    expect(any(field_value(r, 4) is None for r in sort_rows), "sortkinds lacked a blank choice for filter", failures)
    expect(any(field_value(r, 3) is None for r in sort_rows), "sortkinds lacked a blank checkbox for filter", failures)
    expect(any(field_value(r, 4) == "Red" for r in sort_rows), "sortkinds lacked choice Red", failures)
    expect(any(field_value(r, 4) == "red" for r in sort_rows), "sortkinds lacked choice red", failures)
    expect(len([r for r in sort_rows if field_value(r, 4) == "Red"]) > 20, "choice Red filter did not span records pages", failures)

    cases: list[tuple[str, int, Any, bool]] = [
        ("choice Red", 4, "Red", False),
        ("choice red", 4, "red", False),
        ("choice Blue", 4, "Blue", False),
        ("checkbox true", 3, True, False),
        ("checkbox false", 3, False, False),
        ("choice blank", 4, None, True),
        ("checkbox blank", 3, None, True),
    ]
    for name, field, value, blank in cases:
        check_value_case(client, jade, failures, f"sortkinds {name}", fields, field, value=value, blank=blank)
        check_value_case(
            client,
            jade,
            failures,
            f"sortkinds {name} q={FQ_MARK}",
            fields,
            field,
            value=value,
            blank=blank,
            q=FQ_MARK,
        )
        check_value_case(
            client,
            jade,
            failures,
            f"sortkinds {name} sort=0 asc",
            fields,
            field,
            value=value,
            blank=blank,
            sort="0",
            direction="asc",
        )
        check_value_case(
            client,
            jade,
            failures,
            f"sortkinds {name} q={FQ_MARK} sort=id asc",
            fields,
            field,
            value=value,
            blank=blank,
            q=FQ_MARK,
            sort="id",
            direction="asc",
        )

    inventory_body, inventory_rows = report_rows(client, alice, failures, "inventory unfiltered for value filter")
    inventory_fields = inventory_body.get("fields") if isinstance(inventory_body.get("fields"), list) else FIELDS
    expect(len(inventory_rows) > 20, "inventory checkbox filter fixture did not span records pages", failures)
    check_value_case(
        client,
        alice,
        failures,
        "inventory checkbox true",
        inventory_fields,
        3,
        value=True,
    )
    check_value_case(
        client,
        alice,
        failures,
        "inventory checkbox true q=page- sort=0 desc",
        inventory_fields,
        3,
        value=True,
        q="page-",
        sort="0",
        direction="desc",
    )
    check_value_case(
        client,
        alice,
        failures,
        "inventory checkbox false",
        inventory_fields,
        3,
        value=False,
    )

    viewer_want = check_value_case(
        client,
        kyle,
        failures,
        "sortkinds viewer choice Red",
        fields,
        4,
        value="Red",
        q=FQ_MARK,
        sort="0",
        direction="desc",
    )
    designer_want = expected_sorted_ids(
        rows_matching_filter(
            report_rows(client, jade, failures, "sortkinds viewer source", raw=sort_raw(q=FQ_MARK))[1],
            4,
            value="Red",
        ),
        fields,
        "0",
        "desc",
    )
    expect(viewer_want == designer_want, "viewer filtered ids differed from designer", failures)
    inv_viewer = check_value_case(
        client,
        cookies["viewer"],
        failures,
        "inventory viewer checkbox true",
        inventory_fields,
        3,
        value=True,
    )
    expect(
        inv_viewer
        == expected_sorted_ids(
            rows_matching_filter(inventory_rows, 3, value=True),
            inventory_fields,
            None,
            None,
        ),
        "inventory viewer filtered ids differed from designer",
        failures,
    )

    bad_filter = (
        "?field=0&value=beta",
        "?field=1&value=10",
        "?field=2&blank=true",
        "?field=5&value=1",
        "?field=6&value=Red",
        "?field=99&value=Red",
        "?field=04&value=Red",
        "?field=00&blank=true",
        "?field=-1&value=Red",
        "?field=%2B4&value=Red",
        "?field=&value=Red",
        "?field=x&value=Red",
        "?field=4.0&value=Red",
        "?field=4",
        "?field=4&value=",
        "?field=4&value=Redd",
        "?field=4&value=red%20",
        "?field=4&value=Green",
        "?field=4&value=Red&blank=true",
        "?field=4&blank=false",
        "?field=4&blank=",
        "?field=4&blank=1",
        "?field=4&blank=TRUE",
        "?field=3&value=True",
        "?field=3&value=yes",
        "?field=3&value=1",
        "?field=3&value=",
        "?field=3&value=true&blank=true",
        "?value=Red",
        "?blank=true",
        "?value=Red&blank=true",
    )
    for raw in bad_filter:
        refuse_filter(client, jade, failures, raw, "invalid filter")
    for raw in (
        "?field=4&field=3&value=Red",
        "?field=4&value=Red&value=Blue",
        "?field=4&blank=true&blank=true",
    ):
        refuse_filter(client, jade, failures, raw, "invalid query")
        rec = client.request("GET", "/api/records" + raw, cookie=jade, origin=None)
        expect(error_text(rec) == "invalid query", f"records duplicate {raw} was not invalid query", failures)
    for raw in ("?field=0&value=Alpha", "?field=1&blank=true", "?field=2&value=2026-12-19"):
        refuse_filter(client, alice, failures, raw, "invalid filter")
    for raw in ("?field=4&value=Red&sort=1", "?field=4&value=Red&dir=asc", "?field=3&blank=true&sort=id"):
        expect(denied(report_summary(client, jade, raw=raw), {422}), f"summary {raw} was not 422", failures)
    expect(report_summary(client, jade, raw="?field=4&value=Red").status == 200, "summary choice filter was refused", failures)

    report(client, jade, raw=f"?q={FQ_MARK}&field=4&value=Red")
    report_csv(client, jade, raw="?field=3&blank=true")
    report_summary(client, jade, raw="?field=4&value=Blue")
    report(client, jade, raw="?field=4&value=Nope")
    payload = audit_payload(client, jade)
    blob = json.dumps(payload, ensure_ascii=True)
    expect(FQ_MARK not in blob, "audit leaked the filter q marker", failures)
    expect(FV_MARK not in blob, "audit leaked a filtered row value", failures)
    expect("field=" not in blob, "audit leaked a filter field marker", failures)
    expect("blank=true" not in blob, "audit leaked a blank filter marker", failures)
    expect('"filter"' not in blob, "audit leaked a filter key", failures)
    expect(SORT_TITLE not in blob, "audit leaked the sort form title after value filter", failures)
    events = payload.get("events") if isinstance(payload, dict) else []
    events = events if isinstance(events, list) else []
    reads = [e for e in events if isinstance(e, dict) and e.get("action") == "report.read"]
    expect(any(e.get("ok") is True for e in reads), "audit missing successful filtered report.read", failures)
    expect(any(e.get("ok") is False for e in reads), "audit missing refused filtered report.read", failures)
    expect(all(e.get("target") is None for e in reads), "audit filtered report.read target was not null", failures)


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
            "sort designer": cli.issue(db, "report", "DEV", origin, "jade", "designer", SORT_APP),
            "sort viewer": cli.issue(db, "report", "DEV", origin, "kyle", "viewer", SORT_APP),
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
            expect(empty.get("rows") == [] and WEB["fields_match"](empty.get("fields"), FIELDS) and empty.get("title") == TITLE, "empty app report mismatch", failures)
            expect(empty.get("sort") == DEFAULT_SORT, "empty app report sort key mismatch", failures)
            expect(empty.get("filter") is None, "empty app report filter was not null", failures)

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
            setup_sort_kinds(client, cookies, failures)
            check_sorting(client, cookies, failures)
            check_value_filters(client, cookies, failures)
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
    print("        sort default kinds nulls ties pages q csv 422 summary viewer")
    print("        value filter choice checkbox blank q sort pages csv summary 422 audit viewer")
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv))
