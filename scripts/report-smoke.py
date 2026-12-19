#!/usr/bin/env python3
"""Local synthetic HTTPS acceptance smoke for GET /api/report.

Reuses scripts/web-smoke.py via runpy. Python stdlib + openssl.
Loopback TLS only. Temporary directory. Never logs credentials or keys.
The 2 MiB byte limit is not exercised here: a text value is capped at
500 characters and a form at 32 fields, so 250 rows cannot reach 2 MiB
through the public API. The 250-match limit is exercised end to end.
"""

from __future__ import annotations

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


def create(client: Any, cookie: str, revision: int, vals: list[Any], failures: list[str]) -> None:
    resp = client.request(
        "POST",
        "/api/records",
        body={"op": "create", "revision": revision, "values": vals},
        cookie=cookie,
        extra_headers=scope("alice", "inventory"),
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
        if name == "ledger designer":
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
            check_limit(client, alice, revision, failures)
            check_audit(client, alice, failures)
            out = client.request("POST", "/api/logout", body={}, cookie=alice)
            expect(out.status == 200, "logout failed", failures)
            expect(denied(report(client, alice), {401}), "report after logout was not 401", failures)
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
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv))
