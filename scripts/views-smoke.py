#!/usr/bin/env python3
"""Local synthetic HTTPS smoke harness for the 0.13 saved views contract.

Reuses scripts/web-smoke.py via runpy. Python stdlib + openssl.
Loopback TLS only. Temporary directory. Never logs credentials.
Upgrade prefers a schema-5 database made by the v0.12.0 binary.
If that binary cannot be built, schema 5 is produced from SQL by
rewinding a current database to positional records, forms without field
IDs, and the schema-5 table set. The current binary then migrates that
file through schema 9.
"""

from __future__ import annotations

import io
import json
import os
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

APP = "viewsapp"
TITLE = "Views smoke form"
FIELDS = [
    {"label": "Name", "kind": "text", "required": True},
    {"label": "Colour", "kind": "choice", "required": False, "options": ["Red", "Blue", "Green"]},
    {"label": "Done", "kind": "checkbox", "required": False},
]
STALE_APP = "staleapp"
STALE_TITLE = "Stale views form"
STALE_FIELDS = [
    {"label": "Name", "kind": "text", "required": True},
    {"label": "Colour", "kind": "choice", "required": False, "options": ["Red", "Blue"]},
    {"label": "Done", "kind": "checkbox", "required": False},
]
STALE_NEXT = [
    {"label": "Name", "kind": "text", "required": True},
    {"label": "Colour", "kind": "choice", "required": False, "options": ["Red", "Green"]},
]
LIMIT_APP = "limitapp"
VALIDATE_APP = "validapp"
AUDIT_APP = "auditapp"
NAME_MARK = "Secret View Quux"
Q_MARK = "view-q-secret-91bc"
FILTER_MARK = "Green"
VIEW_KEYS = {"id", "name", "q", "sort", "filter", "revision", "valid"}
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
    failures: list[str],
    label: str,
) -> dict[str, Any]:
    form = get_form(client, cookie)
    saved = client.request(
        "POST",
        "/api/form",
        body=WEB["form_payload"](int(form.get("revision", 1)), title, fields),
        cookie=cookie,
        extra_headers=scope(user, app),
    )
    expect(saved.status == 200, f"{label} form save failed", failures)
    payload = json_of(saved) or {}
    expect(WEB["fields_match"](payload.get("fields"), fields), f"{label} saved fields mismatch", failures)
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


def views_get(client: Any, cookie: str | None, raw: str | None = None) -> Any:
    path = "/api/views" if raw is None else "/api/views" + raw
    return client.request("GET", path, cookie=cookie, origin=None)


def views_post(
    client: Any,
    cookie: str | None,
    user: str,
    app: str,
    body: dict[str, Any],
    origin: str | None | object = ...,
) -> Any:
    return client.request(
        "POST",
        "/api/views",
        body=body,
        cookie=cookie,
        origin=origin,
        extra_headers=scope(user, app) if cookie else None,
    )


def create_view(
    client: Any,
    cookie: str,
    user: str,
    app: str,
    name: str,
    q: str = "",
    sort: dict[str, Any] | None = None,
    filt: Any = None,
) -> Any:
    return views_post(
        client,
        cookie,
        user,
        app,
        {
            "op": "create",
            "name": name,
            "q": q,
            "sort": sort or {"by": "id", "dir": "desc"},
            "filter": filt,
        },
    )


def listed_views(client: Any, cookie: str) -> list[dict[str, Any]]:
    payload = json_of(views_get(client, cookie))
    views = payload.get("views") if isinstance(payload, dict) else None
    if not isinstance(views, list):
        return []
    return [item for item in views if isinstance(item, dict)]


def view_by_name(views: list[dict[str, Any]], name: str) -> dict[str, Any]:
    return next((item for item in views if item.get("name") == name), {})


def view_shape_ok(item: Any) -> bool:
    if not isinstance(item, dict) or set(item) != VIEW_KEYS:
        return False
    sort = item.get("sort")
    if not isinstance(sort, dict) or set(sort) != {"by", "dir"}:
        return False
    if sort.get("dir") not in {"asc", "desc"}:
        return False
    by = sort.get("by")
    if by != "id" and not (isinstance(by, int) and not isinstance(by, bool)):
        return False
    filt = item.get("filter")
    if filt is not None:
        if not isinstance(filt, dict) or "field" not in filt:
            return False
        keys = set(filt)
        if keys not in ({"field", "value"}, {"field", "blank"}):
            return False
    return (
        isinstance(item.get("id"), int)
        and isinstance(item.get("name"), str)
        and isinstance(item.get("q"), str)
        and isinstance(item.get("revision"), int)
        and isinstance(item.get("valid"), bool)
    )


def apply_params(view: dict[str, Any], page: int) -> dict[str, str]:
    params = {"page": str(page)}
    q = view.get("q")
    if isinstance(q, str) and q:
        params["q"] = q
    sort = view.get("sort") if isinstance(view.get("sort"), dict) else {}
    by = sort.get("by", "id")
    params["sort"] = "id" if by == "id" else str(by)
    params["dir"] = str(sort.get("dir") or "desc")
    filt = view.get("filter")
    if isinstance(filt, dict):
        params["field"] = str(filt.get("field"))
        if filt.get("blank") is True:
            params["blank"] = "true"
        elif filt.get("value") is True:
            params["value"] = "true"
        elif filt.get("value") is False:
            params["value"] = "false"
        else:
            params["value"] = str(filt.get("value"))
    return params


def list_with_params(client: Any, cookie: str, params: dict[str, str]) -> tuple[list[dict[str, Any]], dict[str, Any]]:
    rows: list[dict[str, Any]] = []
    page = 1
    last: dict[str, Any] = {}
    while page <= 40:
        query = dict(params)
        query["page"] = str(page)
        resp = client.request("GET", "/api/records?" + urlencode(query), cookie=cookie, origin=None)
        payload = json_of(resp) if resp.status == 200 else {}
        last = payload if isinstance(payload, dict) else {}
        chunk = last.get("records") if isinstance(last.get("records"), list) else []
        rows.extend(row for row in chunk if isinstance(row, dict))
        total = int(last.get("total") or 0)
        if not chunk or len(rows) >= total:
            break
        page += 1
    return rows, last


def all_records(client: Any, cookie: str) -> list[dict[str, Any]]:
    rows, _ = list_with_params(client, cookie, {})
    return rows


def cell_text(value: Any) -> str | None:
    if value is None:
        return None
    if value is True:
        return "true"
    if value is False:
        return "false"
    return str(value)


def matches_q(row: dict[str, Any], q: str) -> bool:
    if not q:
        return True
    needle = q.lower()
    values = row.get("values") if isinstance(row.get("values"), list) else []
    for value in values:
        text = cell_text(value)
        if text is not None and needle in text.lower():
            return True
    return False


def matches_filter(row: dict[str, Any], filt: Any) -> bool:
    if not isinstance(filt, dict):
        return True
    values = row.get("values") if isinstance(row.get("values"), list) else []
    field = int(filt.get("field") or 0)
    cell = values[field] if field < len(values) else None
    if filt.get("blank") is True:
        return cell is None
    return cell == filt.get("value")


def field_value(row: dict[str, Any], index: int) -> Any:
    values = row.get("values") if isinstance(row.get("values"), list) else []
    return values[index] if index < len(values) else None


def expected_ids(
    rows: list[dict[str, Any]],
    fields: list[Any],
    q: str,
    sort: dict[str, Any],
    filt: Any,
) -> list[int]:
    matched = [row for row in rows if matches_q(row, q) and matches_filter(row, filt)]
    by = sort.get("by", "id")
    reverse = sort.get("dir") != "asc"
    present = [row for row in matched if isinstance(row.get("id"), int)]
    if by == "id":
        return [row["id"] for row in sorted(present, key=lambda row: row["id"], reverse=reverse)]
    index = int(by)
    field = fields[index] if index < len(fields) and isinstance(fields[index], dict) else {}
    kind = str(field.get("kind") or "")
    filled = [row for row in present if field_value(row, index) is not None]
    missing = [row for row in present if field_value(row, index) is None]

    def typed(row: dict[str, Any]) -> tuple[Any, ...]:
        value = field_value(row, index)
        if kind in {"text", "choice"}:
            text = str(value)
            return (text.lower(), text, row["id"])
        if kind == "checkbox":
            return (bool(value), row["id"])
        return (value, row["id"])

    filled.sort(key=typed, reverse=reverse)
    missing.sort(key=lambda row: row["id"], reverse=reverse)
    return [row["id"] for row in filled + missing]


def apply_view(client: Any, cookie: str, view: dict[str, Any]) -> tuple[list[int], dict[str, Any]]:
    rows, meta = list_with_params(client, cookie, apply_params(view, 1))
    return [int(row["id"]) for row in rows if isinstance(row.get("id"), int)], meta


def audit_payload(client: Any, cookie: str) -> Any:
    return json_of(client.request("GET", "/api/audit", cookie=cookie, origin=None))


def sqlite_query(path: Path, sql: str) -> list[tuple[Any, ...]]:
    db = sqlite3.connect(f"file:{path}?mode=ro", uri=True)
    try:
        return list(db.execute(sql))
    finally:
        db.close()


SCHEMA_5_TABLES = {
    "web_identity",
    "forms",
    "principals",
    "sessions",
    "events",
    "records",
    "catalogs",
    "import_previews",
    "form_history",
}
SCHEMA_5_INDEXES = {"by_app", "records_by_app"}
SCHEMA_5_TRIGGERS = {"form_history_keep_update", "form_history_keep_delete"}
HISTORY_LOCK = """
CREATE TRIGGER form_history_keep_update BEFORE UPDATE ON form_history
BEGIN SELECT RAISE(ABORT,'form history is immutable'); END;
CREATE TRIGGER form_history_keep_delete BEFORE DELETE ON form_history
BEGIN SELECT RAISE(ABORT,'form history is immutable'); END;
"""


def without_field_ids(body: str) -> str:
    form = json.loads(body)
    fields = form.get("fields") if isinstance(form, dict) else None
    if isinstance(fields, list):
        for field in fields:
            if isinstance(field, dict):
                field.pop("id", None)
    return json.dumps(form, ensure_ascii=False)


def positional_record(form: Any, body: str) -> str:
    stored = json.loads(body)
    if isinstance(stored, list):
        return json.dumps(stored, ensure_ascii=False)
    fields = form.get("fields") if isinstance(form, dict) else None
    values: list[Any] = []
    if isinstance(stored, dict) and isinstance(fields, list):
        for field in fields:
            fid = field.get("id") if isinstance(field, dict) else None
            values.append(stored.get(fid) if isinstance(fid, str) else None)
    return json.dumps(values, ensure_ascii=False)


def rewind_to_schema_5(path: Path) -> None:
    """Turn a current database into a schema-5 fixture the upgrade can read.

    Schema 7 stores ID-keyed record objects and schema 8/9 add layer tables.
    Dropping saved_views and resetting user_version is not a schema-5 file.
    """
    db = sqlite3.connect(str(path))
    try:
        db.execute("PRAGMA foreign_keys=OFF")
        forms = {
            app: json.loads(body) for app, body in db.execute("SELECT app, body FROM forms")
        }
        for rec_id, app, body in list(db.execute("SELECT id, app, body FROM records")):
            db.execute(
                "UPDATE records SET body=? WHERE id=?",
                (positional_record(forms.get(app), body), rec_id),
            )
        for app, body in list(db.execute("SELECT app, body FROM forms")):
            db.execute("UPDATE forms SET body=? WHERE app=?", (without_field_ids(body), app))
        db.execute("DROP TRIGGER IF EXISTS form_history_keep_update")
        db.execute("DROP TRIGGER IF EXISTS form_history_keep_delete")
        for app, revision, body in list(
            db.execute("SELECT app, revision, body FROM form_history")
        ):
            db.execute(
                "UPDATE form_history SET body=? WHERE app=? AND revision=?",
                (without_field_ids(body), app, revision),
            )
        db.executescript(HISTORY_LOCK)
        extras = [
            name
            for (name,) in db.execute(
                "SELECT name FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%'"
            )
            if name not in SCHEMA_5_TABLES
        ]
        for name in extras:
            db.execute(f'DROP TABLE IF EXISTS "{name}"')
        for kind, name in list(
            db.execute(
                "SELECT type, name FROM sqlite_master WHERE type IN ('index','trigger') AND name NOT LIKE 'sqlite_%'"
            )
        ):
            if kind == "index" and name not in SCHEMA_5_INDEXES:
                db.execute(f'DROP INDEX IF EXISTS "{name}"')
            elif kind == "trigger" and name not in SCHEMA_5_TRIGGERS:
                db.execute(f'DROP TRIGGER IF EXISTS "{name}"')
        db.execute("PRAGMA user_version=5")
        db.commit()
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


def obtain_v012(root: Path) -> str | None:
    env_bin = os.environ.get("FORMALYS_V012", "").strip()
    if env_bin and os.path.isfile(env_bin) and os.access(env_bin, os.X_OK):
        return os.path.abspath(env_bin)
    cargo = cargo_bin()
    repo = Path(__file__).resolve().parent.parent
    if cargo is None or not git_out(["rev-parse", "--verify", "v0.12.0"], repo):
        return None
    src = root / "v012-src"
    target = root / "v012-target"
    binary = target / "debug" / "formalys-web"
    try:
        archived = subprocess.run(
            ["git", "archive", "--format=tar", "v0.12.0"],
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


def check_unauthenticated(client: Any, failures: list[str]) -> None:
    expect(denied(views_get(client, None), {401}), "GET /api/views without session was not 401", failures)
    bare = client.request("POST", "/api/views", body={"op": "create", "name": "x", "q": "", "sort": {"by": "id", "dir": "desc"}, "filter": None})
    expect(denied(bare, {401}), "POST /api/views without session was not 401", failures)


def check_query_keys(client: Any, cookie: str, failures: list[str]) -> None:
    for raw in ("?page=1", "?q=x", "?unknown=1", "?sort=id"):
        resp = views_get(client, cookie, raw=raw)
        expect(denied(resp, {422}), f"GET /api/views{raw} was not 422", failures)
        expect(error_text(resp) == "invalid query", f"GET /api/views{raw} error was {error_text(resp)!r}", failures)


def check_create_list_apply(
    client: Any,
    cookie: str,
    user: str,
    app: str,
    fields: list[dict[str, Any]],
    revision: int,
    failures: list[str],
) -> dict[str, dict[str, Any]]:
    empty = views_get(client, cookie)
    expect(empty.status == 200, "GET /api/views failed", failures)
    payload = json_of(empty)
    expect(isinstance(payload, dict) and payload.get("views") == [], "fresh app views were not empty", failures)

    created = {
        "Needle Blue": create_view(
            client,
            cookie,
            user,
            app,
            "Needle Blue",
            q=Q_MARK,
            sort={"by": 0, "dir": "asc"},
            filt={"field": 1, "value": "Blue"},
        ),
        "Done yes": create_view(
            client,
            cookie,
            user,
            app,
            "Done yes",
            sort={"by": "id", "dir": "asc"},
            filt={"field": 2, "value": True},
        ),
        "Blank colour": create_view(
            client,
            cookie,
            user,
            app,
            "Blank colour",
            sort={"by": 1, "dir": "desc"},
            filt={"field": 1, "blank": True},
        ),
        "zeta": create_view(client, cookie, user, app, "zeta"),
        "Mu": create_view(client, cookie, user, app, "Mu", sort={"by": 0, "dir": "desc"}),
        "alpha-view": create_view(client, cookie, user, app, "alpha-view"),
    }
    ids: dict[str, int] = {}
    for name, resp in created.items():
        expect(resp.status == 200, f"create view {name!r} failed", failures)
        body = json_of(resp) or {}
        expect(body.get("ok") is True and isinstance(body.get("id"), int), f"create view {name!r} reply mismatch", failures)
        ids[name] = int(body.get("id") or 0)

    listed = listed_views(client, cookie)
    expect(all(view_shape_ok(item) for item in listed), "listed view shape mismatch", failures)
    names = [item.get("name") for item in listed]
    expect(
        names == sorted(names, key=lambda name: (str(name).lower(), ids.get(str(name), 0))),
        "views were not ordered by name case-insensitively",
        failures,
    )
    expect(names[:3] == ["alpha-view", "Blank colour", "Done yes"], f"case-insensitive name order mismatch: {names}", failures)
    expect(all(item.get("valid") is True for item in listed), "fresh views were not valid", failures)
    expect(all(item.get("revision") == revision for item in listed), "stored view revision mismatch", failures)

    rows = all_records(client, cookie)
    stored = {item.get("name"): item for item in listed}
    for name in ("Needle Blue", "Done yes", "Blank colour", "Mu"):
        view = stored.get(name) or {}
        want = expected_ids(rows, fields, str(view.get("q") or ""), view.get("sort") or {}, view.get("filter"))
        got, meta = apply_view(client, cookie, view)
        expect(got == want, f"applied view {name!r} rows differed from expected", failures)
        expect(meta.get("sort") == view.get("sort"), f"applied view {name!r} sort key mismatch", failures)
        expect(meta.get("filter") == view.get("filter"), f"applied view {name!r} filter key mismatch", failures)
        direct, _ = list_with_params(client, cookie, apply_params(view, 1))
        expect(
            [row.get("id") for row in direct] == got,
            f"applied view {name!r} differed from the same records query",
            failures,
        )
        if name == "Needle Blue":
            expect(len(want) >= 1, "Needle Blue view matched no rows", failures)
            expect(
                all(Q_MARK in str((row.get("values") or [""])[0]) for row in rows if row.get("id") in want),
                "Needle Blue expected rows missed the q marker",
                failures,
            )
    return stored


def check_permissions(
    client: Any,
    designer: str,
    viewer: str,
    admin: str,
    view_id: int,
    failures: list[str],
) -> None:
    for label, cookie, user in (("viewer", viewer, "bob"), ("app-admin", admin, "dana")):
        listed = views_get(client, cookie)
        expect(listed.status == 200, f"{label} GET /api/views failed", failures)
        expect(bool(listed_views(client, cookie)), f"{label} GET /api/views returned no views", failures)
        created = create_view(client, cookie, user, APP, f"{label}-denied")
        expect(denied(created, {403}), f"{label} POST create was not 403", failures)
        deleted = views_post(client, cookie, user, APP, {"op": "delete", "id": view_id})
        expect(denied(deleted, {403}), f"{label} POST delete was not 403", failures)
    still = listed_views(client, designer)
    expect(any(item.get("id") == view_id for item in still), "denied delete removed a view", failures)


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
    viewer_key = cli.issue(db, instance, env, origin, "bob", "viewer", "inventory")
    server = WEB["Server"](exe, db, instance, env, origin, cert, key, host, port, context)
    servers.append(server)
    server.start()
    designer = login_ok(server.client, designer_key, failures, f"{env} designer")
    listed = views_get(server.client, designer)
    expect(listed.status == 200, f"{env} designer GET /api/views failed", failures)
    created = create_view(server.client, designer, "alice", "inventory", f"{env} view")
    expect(denied(created, {403}), f"{env} designer POST create was not 403", failures)
    deleted = views_post(server.client, designer, "alice", "inventory", {"op": "delete", "id": 1})
    expect(denied(deleted, {403}), f"{env} designer POST delete was not 403", failures)
    viewer = login_ok(server.client, viewer_key, failures, f"{env} viewer")
    viewer_list = views_get(server.client, viewer)
    expect(viewer_list.status == 200, f"{env} viewer GET /api/views failed", failures)
    viewer_create = create_view(server.client, viewer, "bob", "inventory", f"{env} viewer view")
    expect(denied(viewer_create, {403}), f"{env} viewer POST create was not 403", failures)


def check_conflicts_and_limits(
    client: Any,
    cookie: str,
    user: str,
    app: str,
    failures: list[str],
) -> None:
    first = create_view(client, cookie, user, app, "Open items")
    expect(first.status == 200, "limit app first view failed", failures)
    dup = create_view(client, cookie, user, app, "open items")
    expect(denied(dup, {409}), "case-insensitive duplicate name was not 409", failures)
    expect(error_text(dup) == "view name already exists", f"duplicate error was {error_text(dup)!r}", failures)
    listed = listed_views(client, cookie)
    expect(len(listed) == 1, "duplicate create changed the view count", failures)
    for n in range(1, 20):
        made = create_view(client, cookie, user, app, f"limit-{n:02d}")
        expect(made.status == 200, f"limit view {n} failed", failures)
    expect(len(listed_views(client, cookie)) == 20, "app did not hold 20 views", failures)
    overflow = create_view(client, cookie, user, app, "one more")
    expect(denied(overflow, {409}), "21st view was not 409", failures)
    expect(error_text(overflow) == "too many views", f"limit error was {error_text(overflow)!r}", failures)
    victim = listed_views(client, cookie)[0]
    deleted = views_post(client, cookie, user, app, {"op": "delete", "id": int(victim.get("id") or 0)})
    expect(deleted.status == 200 and (json_of(deleted) or {}).get("ok") is True, "delete to free a slot failed", failures)
    again = create_view(client, cookie, user, app, "one more")
    expect(again.status == 200, "create after freeing a slot failed", failures)


def check_validation(client: Any, cookie: str, user: str, app: str, failures: list[str]) -> None:
    def refuse(body: dict[str, Any], label: str) -> None:
        resp = views_post(client, cookie, user, app, body)
        expect(denied(resp, {422}), f"invalid view {label} was not 422", failures)

    base = {"op": "create", "name": "probe", "q": "", "sort": {"by": "id", "dir": "desc"}, "filter": None}
    for name, label in (
        ("", "empty name"),
        (" x", "leading space"),
        ("x ", "trailing space"),
        ("a\nb", "control in name"),
        ("x" * 61, "name over 60"),
    ):
        body = dict(base)
        body["name"] = name
        refuse(body, label)
    ok_name = dict(base)
    ok_name["name"] = "n" * 60
    made = views_post(client, cookie, user, app, ok_name)
    expect(made.status == 200, "60-character name was refused", failures)
    if made.status == 200:
        views_post(client, cookie, user, app, {"op": "delete", "id": int((json_of(made) or {}).get("id") or 0)})

    cases = [
        ({**base, "q": "q" * 101}, "q over 100"),
        ({**base, "q": "a\nb"}, "q control"),
        ({**base, "sort": {"by": "name", "dir": "asc"}}, "bad sort by"),
        ({**base, "sort": {"by": 9, "dir": "asc"}}, "sort index past form"),
        ({**base, "sort": {"by": 0, "dir": "up"}}, "bad sort dir"),
        ({**base, "sort": {"by": 0}}, "sort missing dir"),
        ({**base, "filter": {"field": 0, "value": "Name"}}, "filter on text field"),
        ({**base, "filter": {"field": 1, "value": "Nope"}}, "unknown choice"),
        ({**base, "filter": {"field": 1, "value": True}}, "bool on choice"),
        ({**base, "filter": {"field": 2, "value": "true"}}, "text on checkbox"),
        ({**base, "filter": {"field": 1, "value": "Red", "blank": True}}, "value and blank"),
        ({**base, "filter": {"field": 1, "blank": False}}, "blank false"),
        ({**base, "extra": 1}, "unknown create key"),
        ({**base, "sort": {"by": 0, "dir": "asc", "x": 1}}, "unknown sort key"),
        ({"op": "create"}, "missing create fields"),
        ({"op": "delete"}, "missing delete id"),
        ({"op": "delete", "id": "1"}, "delete id as string"),
        ({"op": "delete", "id": 1, "x": 1}, "unknown delete key"),
        ({"op": "update", "id": 1}, "unknown op"),
    ]
    for body, label in cases:
        refuse(body, label)
    no_origin = views_post(client, cookie, user, app, base, origin=None)
    expect(denied(no_origin, {400, 401, 403}), "create without Origin was not denied", failures)


def check_isolation(
    client: Any,
    alice: str,
    carol: str,
    inventory_id: int,
    failures: list[str],
) -> None:
    ledger = listed_views(client, carol)
    expect(ledger == [], "ledger listed inventory views", failures)
    same = create_view(client, carol, "carol", "ledger", "Needle Blue")
    expect(same.status == 200, "same view name on another app was refused", failures)
    stolen = views_post(client, carol, "carol", "ledger", {"op": "delete", "id": inventory_id})
    expect(denied(stolen, {404}), "delete of another app view was not 404", failures)
    expect(error_text(stolen) == "view not found", f"foreign delete error was {error_text(stolen)!r}", failures)
    still = listed_views(client, alice)
    expect(any(item.get("id") == inventory_id for item in still), "foreign delete removed the inventory view", failures)
    missing = views_post(client, alice, "alice", APP, {"op": "delete", "id": 99999})
    expect(denied(missing, {404}), "delete of a missing view was not 404", failures)
    ledger_after = listed_views(client, carol)
    expect(len(ledger_after) == 1 and ledger_after[0].get("name") == "Needle Blue", "ledger view isolation failed", failures)


def check_valid_flag(
    client: Any,
    cookie: str,
    user: str,
    app: str,
    failures: list[str],
) -> None:
    saved = save_form(client, cookie, user, app, STALE_TITLE, STALE_FIELDS, failures, "stale")
    revision = int(saved.get("revision") or 2)
    blue = create_view(
        client,
        cookie,
        user,
        app,
        "Blue only",
        sort={"by": 2, "dir": "asc"},
        filt={"field": 1, "value": "Blue"},
    )
    expect(blue.status == 200, "stale fixture view create failed", failures)
    listed = listed_views(client, cookie)
    expect(listed and listed[0].get("valid") is True, "stale fixture view was not valid", failures)
    form = get_form(client, cookie)
    changed = client.request(
        "POST",
        "/api/form",
        body=WEB["form_payload"](int(form.get("revision", revision)), STALE_TITLE, STALE_NEXT),
        cookie=cookie,
        extra_headers=scope(user, app),
    )
    expect(changed.status == 200, "option change on a form with no records failed", failures)
    after = listed_views(client, cookie)
    stale = view_by_name(after, "Blue only")
    expect(bool(stale), "view disappeared after the form change", failures)
    expect(stale.get("valid") is False, "valid flag stayed true after the option change", failures)
    expect(stale.get("revision") == revision, "stored view revision changed after the form save", failures)
    restored = client.request(
        "POST",
        "/api/form",
        body=WEB["form_payload"](int((json_of(changed) or {}).get("revision") or 3), STALE_TITLE, STALE_FIELDS),
        cookie=cookie,
        extra_headers=scope(user, app),
    )
    expect(restored.status == 200, "restoring fitting options failed", failures)
    again = view_by_name(listed_views(client, cookie), "Blue only")
    expect(again.get("valid") is False, "re-adding a field rebound the view to a new identity", failures)
    original = client.request(
        "POST",
        "/api/restore",
        body={"revision": (json_of(restored) or {}).get("revision"), "source": revision},
        cookie=cookie,
        extra_headers=scope(user, app),
    )
    expect(original.status == 200, "restoring the original field identity failed", failures)
    again = view_by_name(listed_views(client, cookie), "Blue only")
    expect(again.get("valid") is True, "restoring the original field identity did not revive its view", failures)


def check_audit(client: Any, cookie: str, user: str, app: str, failures: list[str]) -> None:
    made = create_view(
        client,
        cookie,
        user,
        app,
        NAME_MARK,
        q=Q_MARK,
        sort={"by": 0, "dir": "asc"},
        filt={"field": 1, "value": FILTER_MARK},
    )
    expect(made.status == 200, "audit fixture view create failed", failures)
    view_id = int((json_of(made) or {}).get("id") or 0)
    dup = create_view(client, cookie, user, app, NAME_MARK.lower(), q=Q_MARK, filt={"field": 1, "value": FILTER_MARK})
    expect(denied(dup, {409}), "audit duplicate create was not 409", failures)
    deleted = views_post(client, cookie, user, app, {"op": "delete", "id": view_id})
    expect(deleted.status == 200, "audit fixture view delete failed", failures)
    payload = audit_payload(client, cookie)
    events = payload.get("events") if isinstance(payload, dict) else None
    expect(isinstance(events, list), "audit events missing", failures)
    events = events if isinstance(events, list) else []
    creates = [event for event in events if isinstance(event, dict) and event.get("action") == "view.create"]
    deletes = [event for event in events if isinstance(event, dict) and event.get("action") == "view.delete"]
    expect(any(event.get("ok") is True for event in creates), "audit missing successful view.create", failures)
    expect(any(event.get("ok") is False for event in creates), "audit missing refused view.create", failures)
    expect(any(event.get("ok") is True for event in deletes), "audit missing successful view.delete", failures)
    success = next((event for event in creates if event.get("ok") is True), None)
    if success is not None:
        expect(success.get("target") in {view_id, str(view_id)}, "view.create audit target was not the view id", failures)
        expect(isinstance(success.get("revision"), int), "view.create audit revision missing", failures)
    gone = next((event for event in deletes if event.get("ok") is True), None)
    if gone is not None:
        expect(gone.get("target") in {view_id, str(view_id)}, "view.delete audit target was not the view id", failures)
    blob = json.dumps([event for event in events if isinstance(event, dict) and str(event.get("action") or "").startswith("view.")], ensure_ascii=True)
    for needle, label in ((NAME_MARK, "view name"), (NAME_MARK.lower(), "view name case"), (Q_MARK, "q"), (FILTER_MARK, "filter value")):
        expect(needle not in blob, f"view audit leaked the {label}", failures)
    whole = json.dumps(payload, ensure_ascii=True)
    expect(NAME_MARK not in whole and Q_MARK not in whole, "audit payload leaked a view name or q", failures)


def seed_upgrade_db(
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
    label: str,
) -> tuple[str, list[dict[str, Any]]]:
    cli = WEB["Cli"](exe)
    cli.init(db, instance, "DEV", origin)
    designer_key = cli.issue(db, instance, "DEV", origin, "alice", "designer", "inventory")
    server = WEB["Server"](exe, db, instance, "DEV", origin, cert, key, host, port, context)
    try:
        server.start()
        cookie = login_ok(server.client, designer_key, failures, f"{label} designer")
        saved = save_form(server.client, cookie, "alice", "inventory", "Upgrade form", FIELDS, failures, label)
        revision = int(saved.get("revision") or 2)
        create_row(server.client, cookie, "alice", "inventory", revision, ["keep-alpha", "Red", True], failures, label)
        create_row(server.client, cookie, "alice", "inventory", revision, ["keep-beta", "Blue", False], failures, label)
        rows = all_records(server.client, cookie)
        expect(len(rows) == 2, f"{label} did not keep two seed records", failures)
        return designer_key, rows
    finally:
        server.stop()


def check_upgrade(
    exe: str,
    root: Path,
    tls: Path,
    context: ssl.SSLContext,
    servers: list[Any],
    failures: list[str],
) -> None:
    global UPGRADE_NOTE
    host = "upgrade.test"
    port = WEB["free_port"]()
    origin = WEB["origin_for"](host, port)
    cert, key = WEB["write_server_cert"](tls, tls / "ca.pem", host)
    db = root / "upgrade.db"
    v012 = obtain_v012(root)
    if v012:
        UPGRADE_NOTE = "upgrade: schema 5 from v0.12.0 binary"
        designer_key, before = seed_upgrade_db(
            v012, db, "upgrade", origin, cert, key, host, port, context, failures, "v0.12"
        )
        version = sqlite_query(db, "PRAGMA user_version")
        expect(version == [(5,)], f"v0.12 database user_version was {version}", failures)
        tables = {row[0] for row in sqlite_query(db, "SELECT name FROM sqlite_master WHERE type='table'")}
        expect("saved_views" not in tables, "v0.12 database already had saved_views", failures)
        records_before = sqlite_query(db, "SELECT id,app,version,form_revision FROM records ORDER BY id")
    else:
        UPGRADE_NOTE = "upgrade: schema 5 from SQL fallback; v0.12.0 binary was not built"
        designer_key, before = seed_upgrade_db(
            exe, db, "upgrade", origin, cert, key, host, port, context, failures, "sql-fallback"
        )
        records_before = sqlite_query(db, "SELECT id,app,version,form_revision FROM records ORDER BY id")
        rewind_to_schema_5(db)
        version = sqlite_query(db, "PRAGMA user_version")
        expect(version == [(5,)], f"SQL fallback user_version was {version}", failures)
        tables = {row[0] for row in sqlite_query(db, "SELECT name FROM sqlite_master WHERE type='table'")}
        expect("saved_views" not in tables, "SQL fallback database already had saved_views", failures)
        expect("cores" not in tables, "SQL fallback database still had schema 8 tables", failures)
        record_bodies = sqlite_query(db, "SELECT body FROM records ORDER BY id")
        expect(
            all(isinstance(json.loads(body), list) for (body,) in record_bodies),
            "SQL fallback records were not positional arrays",
            failures,
        )
        form_bodies = [json.loads(body) for (body,) in sqlite_query(db, "SELECT body FROM forms")]
        expect(
            all(
                isinstance(form.get("fields"), list)
                and all("id" not in field for field in form["fields"] if isinstance(field, dict))
                for form in form_bodies
                if isinstance(form, dict)
            )
            and all(isinstance(form, dict) for form in form_bodies),
            "SQL fallback forms still had field ids",
            failures,
        )

    server = WEB["Server"](exe, db, "upgrade", "DEV", origin, cert, key, host, port, context)
    servers.append(server)
    server.start()
    cookie = login_ok(server.client, designer_key, failures, "upgraded designer")
    after = all_records(server.client, cookie)
    expect(
        [(row.get("id"), row.get("values")) for row in after] == [(row.get("id"), row.get("values")) for row in before],
        "upgrade lost or changed records",
        failures,
    )
    listed = views_get(server.client, cookie)
    expect(listed.status == 200, "GET /api/views after upgrade failed", failures)
    expect((json_of(listed) or {}).get("views") == [], "upgraded database views were not empty", failures)
    made = create_view(server.client, cookie, "alice", "inventory", "After upgrade")
    expect(made.status == 200, "create view after upgrade failed", failures)
    server.stop()
    version = sqlite_query(db, "PRAGMA user_version")
    expect(version == [(10,)], f"upgraded user_version was {version}", failures)
    tables = {row[0] for row in sqlite_query(db, "SELECT name FROM sqlite_master WHERE type='table'")}
    expect("saved_views" in tables, "upgraded database missing saved_views", failures)
    records_after = sqlite_query(db, "SELECT id,app,version,form_revision FROM records ORDER BY id")
    expect(records_after == records_before, "upgrade changed record identities or revisions", failures)
    views = sqlite_query(db, "SELECT name FROM saved_views ORDER BY id")
    expect(views == [("After upgrade",)], "upgraded saved_views row mismatch", failures)


def run_suite(exe: str) -> list[str]:
    failures: list[str] = []
    servers: list[Any] = []
    with tempfile.TemporaryDirectory(prefix="formalys-views-smoke-") as tmp:
        root = Path(tmp)
        tls = root / "tls"
        tls.mkdir()
        ca_pem = WEB["write_ca"](tls)
        context = WEB["ssl_context"](ca_pem)
        cli = WEB["Cli"](exe)
        host, port = "views.test", WEB["free_port"]()
        origin = WEB["origin_for"](host, port)
        cert, key = WEB["write_server_cert"](tls, ca_pem, host)
        db = root / "views.db"
        if db.exists():
            die("refusing existing database path")
        cli.init(db, "views", "DEV", origin)
        keys = {
            "designer": cli.issue(db, "views", "DEV", origin, "alice", "designer", APP),
            "viewer": cli.issue(db, "views", "DEV", origin, "bob", "viewer", APP),
            "admin": cli.issue(db, "views", "DEV", origin, "dana", "app-admin", APP),
            "ledger": cli.issue(db, "views", "DEV", origin, "carol", "designer", "ledger"),
            "stale": cli.issue(db, "views", "DEV", origin, "erin", "designer", STALE_APP),
            "limit": cli.issue(db, "views", "DEV", origin, "finn", "designer", LIMIT_APP),
            "validate": cli.issue(db, "views", "DEV", origin, "hank", "designer", VALIDATE_APP),
            "audit": cli.issue(db, "views", "DEV", origin, "gina", "designer", AUDIT_APP),
        }
        server = WEB["Server"](exe, db, "views", "DEV", origin, cert, key, host, port, context)
        servers.append(server)
        try:
            server.start()
            client = server.client
            cookies = {name: login_ok(client, issued, failures, name) for name, issued in keys.items()}
            alice = cookies["designer"]
            check_unauthenticated(client, failures)
            saved = save_form(client, alice, "alice", APP, TITLE, FIELDS, failures, "views")
            revision = int(saved.get("revision") or 2)
            fixtures = [
                ["alpha-keep", "Red", True],
                ["beta-keep", "Blue", False],
                ["gamma-other", "Green", None],
                ["ALPHA-keep", "Red", True],
                [Q_MARK, "Blue", True],
                ["blank-colour", None, None],
                [f"{Q_MARK}-two", "Blue", False],
            ]
            for values in fixtures:
                create_row(client, alice, "alice", APP, revision, values, failures, "views")
            check_query_keys(client, alice, failures)
            stored = check_create_list_apply(client, alice, "alice", APP, FIELDS, revision, failures)
            view_id = int((stored.get("Needle Blue") or {}).get("id") or 0)
            check_permissions(client, alice, cookies["viewer"], cookies["admin"], view_id, failures)
            check_isolation(client, alice, cookies["ledger"], view_id, failures)
            check_conflicts_and_limits(client, cookies["limit"], "finn", LIMIT_APP, failures)
            save_form(client, cookies["validate"], "hank", VALIDATE_APP, TITLE, FIELDS, failures, "validate")
            check_validation(client, cookies["validate"], "hank", VALIDATE_APP, failures)
            check_valid_flag(client, cookies["stale"], "erin", STALE_APP, failures)
            audit_form = save_form(client, cookies["audit"], "gina", AUDIT_APP, TITLE, FIELDS, failures, "audit")
            create_row(
                client,
                cookies["audit"],
                "gina",
                AUDIT_APP,
                int(audit_form.get("revision") or 2),
                ["audit-row", FILTER_MARK, True],
                failures,
                "audit",
            )
            check_audit(client, cookies["audit"], "gina", AUDIT_APP, failures)
            check_readonly_env(cli, root, tls, context, exe, "UAT", "uat.test", "uatviews", servers, failures)
            check_readonly_env(cli, root, tls, context, exe, "PROD", "prod.test", "prodviews", servers, failures)
            check_upgrade(exe, root, tls, context, servers, failures)
        finally:
            for item in reversed(servers):
                item.stop()
    return failures


def main(argv: list[str]) -> int:
    if len(argv) != 2 or argv[1] in {"-h", "--help"}:
        print("usage: views-smoke.py EXECUTABLE", file=sys.stderr)
        print("local synthetic HTTPS saved views smoke; tempdir; loopback; no live targets", file=sys.stderr)
        return 2 if len(argv) != 2 else 0
    exe = os.path.abspath(argv[1])
    if not os.path.isfile(exe) or not os.access(exe, os.X_OK):
        die(f"executable not found or not executable: {exe}")
    if not WEB["shutil_which_openssl"]():
        die("openssl is required")

    print("formalys local synthetic views smoke")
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
    print("checks: create list apply order permissions 409 422 404 limit,")
    print("        valid flag audit-without-values schema-5 upgrade to 10")
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv))
