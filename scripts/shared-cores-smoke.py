#!/usr/bin/env python3
"""Synthetic loopback HTTPS checks for shared form cores and schema 7 upgrades."""

from __future__ import annotations

import argparse
import json
import runpy
import sqlite3
import tempfile
from pathlib import Path

WEB = runpy.run_path(str(Path(__file__).with_name("web-smoke.py").resolve()))
IDS = runpy.run_path(str(Path(__file__).with_name("field-ids-smoke.py").resolve()))
INSTANCE = "cores"
HOST = "cores.test"
ENV = "DEV"


def snapshot(db: Path) -> dict:
    queries = {
        "forms": "SELECT app,body FROM forms ORDER BY app",
        "history": "SELECT * FROM form_history ORDER BY app,revision",
        "records": "SELECT * FROM records ORDER BY id",
        "views": "SELECT * FROM saved_views ORDER BY id",
        "principals": "SELECT * FROM principals ORDER BY user",
    }
    with sqlite3.connect(db) as conn:
        return {name: conn.execute(sql).fetchall() for name, sql in queries.items()}


def version(db: Path) -> int:
    with sqlite3.connect(db) as conn:
        return conn.execute("PRAGMA user_version").fetchone()[0]


def login(client, key: str) -> str:
    response, cookie, _ = WEB["login"](client, key)
    assert response.status == 200 and cookie, "synthetic designer login failed"
    return cookie


def read(client, path: str, cookie: str):
    response = client.request("GET", path, cookie=cookie, origin=None)
    assert response.status == 200, f"{path} returned {response.status}"
    return response.json()


def seed(server, keys: dict[str, str]) -> None:
    for app, designer_key in keys.items():
        user = f"{app}-designer"
        cookie = login(server.client, designer_key)
        form = read(server.client, "/api/form", cookie)
        scope = {"X-Formalys-Scope": f"{user}/{app}"}
        changed = server.client.request(
            "POST",
            "/api/form",
            body=WEB["form_payload"](form["revision"], app, form["fields"]),
            cookie=cookie,
            extra_headers=scope,
        )
        assert changed.status == 200, f"{app} fixture form save failed"
        form = changed.json()
        failures = []
        IDS["create_row"](
            server.client, cookie, user, app, form["revision"], [f"{app} row"], failures, app
        )
        assert not failures, failures
        view = server.client.request(
            "POST",
            "/api/views",
            body={
                "op": "create",
                "name": "By Item",
                "q": "",
                "sort": {"by": 0, "dir": "asc"},
                "filter": None,
            },
            cookie=cookie,
            extra_headers=scope,
        )
        assert view.status == 200, f"{app} fixture saved view failed"


def check_shared_core(server, cli, identity: tuple, keys: dict, root: Path, before: dict) -> None:
    client = server.client
    cookies = {app: login(client, key) for app, key in keys.items()}
    db = identity[0]

    def operator(command: str, *args, success: bool = True):
        result = cli.run([command, *map(str, identity), *map(str, args)])
        if success:
            assert result.returncode == 0, f"{command}: {WEB['redact'](result.stderr.strip())}"
            return json.loads(result.stdout)
        assert result.returncode != 0, f"{command} accepted a stale preview"

    def publish(version: int, fields: list[dict]) -> None:
        package = root / f"core-{version}.json"
        package.write_text(json.dumps({
            "core": "asset", "version": version, "title": "Asset", "fields": fields
        }), encoding="utf-8")
        assert operator("core-publish", package)["version"] == version

    def apply(preview: dict, *, success: bool = True):
        return operator(
            "core-apply", preview["app"], preview["core"], preview["to_version"],
            preview["from_version"], preview["app_revision"], success=success,
        )

    def form(app: str, layer: str = "") -> dict:
        query = f"?layer={layer}" if layer else ""
        return read(client, "/api/form" + query, cookies[app])

    def edit(app: str, layer: str, draft: dict, status: int = 200) -> None:
        query = f"?layer={layer}" if layer else ""
        result = client.request(
            "POST", "/api/form" + query, cookie=cookies[app],
            body=WEB["form_payload"](draft["revision"], draft["title"], draft["fields"]),
            extra_headers={"X-Formalys-Scope": f"{app}-designer/{app}"},
        )
        assert result.status == status, f"{app} {layer or 'unscoped'} returned {result.status}"

    choice = {
        "key": "state", "label": "State", "kind": "choice",
        "required": False, "options": ["New", "Used"],
    }
    publish(1, [choice])
    for app in keys:
        old_form = form(app)
        preview = operator("core-preview", app, "asset", 1)
        assert preview["from_version"] == 0 and preview["records"] == 1
        assert form(app) == old_form, "bind preview changed the effective form"
        assert apply(preview)["ok"]
        assert form(app)["layers"]["owners"]["isv.asset.state"] == "ISV"

    edit("alpha", "", form("alpha"), status=409)
    edit("alpha", "LOC", form("alpha", "LOC"), status=403)
    operator("layer-grant", "alpha-designer", "alpha", "LOC")
    operator("layer-grant", "alpha-designer", "alpha", "CUS")

    loc = form("alpha", "LOC")
    loc["fields"].append({"label": "Local note", "kind": "text", "required": False})
    edit("alpha", "LOC", loc)
    dev = form("alpha", "DEV")
    dev["fields"].append({"label": "Designer note", "kind": "text", "required": False})
    edit("alpha", "DEV", dev)
    cus = form("alpha", "CUS")
    field = next(field for field in cus["fields"] if field["id"] == "isv.asset.state")
    field["label"] = "Customer state"
    field["options"].append("Reserved")
    edit("alpha", "CUS", cus)

    beta = form("beta", "DEV")
    beta["fields"].append({"label": "Other app note", "kind": "text", "required": False})
    edit("beta", "DEV", beta)
    assert "Local note" not in {field["label"] for field in form("beta")["fields"]}
    edit("beta", "CUS", form("beta", "CUS"), status=403)

    date = {"key": "checked", "label": "Checked on", "kind": "date", "required": False}
    publish(2, [{**choice, "options": [*choice["options"], "Retired", "Reserved"]}, date])
    alpha_before = form("alpha")
    beta_before = form("beta")
    stale = operator("core-preview", "alpha", "asset", 2)
    assert form("alpha") == alpha_before, "upgrade preview changed the effective form"
    changed = form("alpha", "DEV")
    changed["title"] = "Alpha display"
    edit("alpha", "DEV", changed)
    changed = form("alpha")
    apply(stale, success=False)
    assert form("alpha") == changed, "stale apply changed the effective form"

    assert apply(operator("core-preview", "alpha", "asset", 2))["ok"]
    assert form("beta") == beta_before, "app upgrade changed another binding"
    alpha = form("alpha")
    alpha_fields = {field["label"]: field for field in alpha["fields"]}
    assert alpha["layers"]["version"] == 2
    assert alpha_fields["Customer state"]["id"] == "isv.asset.state"
    assert alpha_fields["Customer state"]["options"] == ["New", "Used", "Reserved", "Retired"]
    assert alpha["layers"]["owners"][alpha_fields["Local note"]["id"]] == "LOC"
    assert alpha["layers"]["owners"][alpha_fields["Designer note"]["id"]] == "DEV"
    assert alpha_fields["Checked on"]["id"] == "isv.asset.checked"

    assert apply(operator("core-preview", "beta", "asset", 2))["ok"]
    beta = form("beta")
    beta_fields = {field["label"]: field for field in beta["fields"]}
    assert beta["layers"]["version"] == 2
    assert beta_fields["Checked on"]["id"] == alpha_fields["Checked on"]["id"]
    assert beta_fields["State"]["options"] == ["New", "Used", "Retired", "Reserved"]

    operator("layer-revoke", "alpha-designer", "alpha", "CUS")
    edit("alpha", "CUS", form("alpha", "CUS"), status=403)
    wrong_scope = client.request(
        "POST", "/api/form?layer=DEV", cookie=cookies["alpha"],
        body=WEB["form_payload"](beta["revision"], beta["title"], beta["fields"]),
        extra_headers={"X-Formalys-Scope": "beta-designer/beta"},
    )
    assert wrong_scope.status == 412
    restore = client.request(
        "POST", "/api/restore", cookie=cookies["alpha"],
        body={"revision": form("alpha")["revision"], "source": 1},
        extra_headers={"X-Formalys-Scope": "alpha-designer/alpha"},
    )
    assert restore.status == 409

    after = snapshot(db)
    for name in ("records", "views", "principals"):
        assert after[name] == before[name], f"shared core changed {name}"
    assert set(before["history"]) <= set(after["history"]), "historical snapshots changed"
    for app, cookie in cookies.items():
        effective = form(app)
        old = json.loads(next(body for name, body in before["forms"] if name == app))
        values = [f"{app} row" if field["id"] == old["fields"][0]["id"] else None
                  for field in effective["fields"]]
        rows = IDS["all_records"](client, cookie)
        assert [record["values"] for record in rows] == [values], f"{app} record values changed"
        assert all(view["valid"] for view in read(client, "/api/views", cookie)["views"])
        failures = []
        IDS["check_positional_readers"](
            client, cookie, IDS["strip_ids"](effective["fields"]), rows, failures, app
        )
        assert not failures, failures


def check_readonly(exe: str, db: Path, tls: Path, ca: Path, context, designer_key: str) -> None:
    for env in ("UAT", "PROD"):
        host = f"{env.lower()}.{HOST}"
        port = WEB["free_port"]()
        origin = WEB["origin_for"](host, port)
        cert, key = WEB["write_server_cert"](tls, ca, host)
        copy = db.with_name(f"{env.lower()}.db")
        with sqlite3.connect(db) as source, sqlite3.connect(copy) as target:
            source.backup(target)
            # The synthetic copy exercises a bound app in a read-only environment.
            target.execute("UPDATE web_identity SET env=?,origin=?", (env, origin))
            target.execute("DELETE FROM sessions")

        identity = (copy, INSTANCE, env, origin)
        before = snapshot(copy)
        server = WEB["Server"](exe, *identity, cert, key, host, port, context)
        try:
            server.start()
            cookie = login(server.client, designer_key)
            layer = read(server.client, "/api/form?layer=DEV", cookie)
            assert layer["layers"]["version"] == 2 and not layer["layers"]["editable"]
            denied = server.client.request(
                "POST", "/api/form?layer=DEV", cookie=cookie,
                body=WEB["form_payload"](layer["revision"], "Read-only test", layer["fields"]),
                extra_headers={"X-Formalys-Scope": "alpha-designer/alpha"},
            )
            assert denied.status == 403, f"{env} accepted a layer edit"
            cli = WEB["Cli"](exe)
            command = ("layer-grant", *map(str, identity), "alpha-designer", "alpha", "CUS")
            assert cli.run(list(command)).returncode != 0, f"{env} granted a layer"
        finally:
            server.stop()
        assert snapshot(copy) == before, f"{env} changed a bound app"


def run(exe: str, legacy: str, root: Path, *, schema: int = 10, upgrade: str | None = None) -> None:
    db = root / "web.db"
    tls = root / "tls"
    tls.mkdir()
    ca = WEB["write_ca"](tls)
    cert, key = WEB["write_server_cert"](tls, ca, HOST)
    context = WEB["ssl_context"](ca)
    port = WEB["free_port"]()
    origin = WEB["origin_for"](HOST, port)
    identity = (db, INSTANCE, ENV, origin)
    cli = WEB["Cli"](legacy)
    cli.init(*identity)
    keys = {
        app: cli.issue(*identity, f"{app}-designer", "designer", app)
        for app in ("alpha", "beta")
    }

    old = WEB["Server"](legacy, *identity, cert, key, HOST, port, context)
    try:
        old.start()
        seed(old, keys)
    finally:
        old.stop()
    assert version(db) == 7, "fixture binary must create schema 7"
    before = snapshot(db)

    current = WEB["Server"](exe, *identity, cert, key, HOST, port, context)
    try:
        current.start()
        assert version(db) == schema, f"new server did not migrate to schema {schema}"
        assert snapshot(db) == before, "upgrade changed existing app data"
        for app, designer_key in keys.items():
            cookie = login(current.client, designer_key)
            form = read(current.client, "/api/form", cookie)
            assert "layers" not in form, f"{app} was bound implicitly"
            failures = []
            rows = IDS["all_records"](current.client, cookie)
            assert [record["values"] for record in rows] == [[f"{app} row"]]
            IDS["check_positional_readers"](
                current.client, cookie, IDS["strip_ids"](form["fields"]), rows, failures, app
            )
            assert not failures, failures
        check_shared_core(current, WEB["Cli"](exe), identity, keys, root, before)
    finally:
        current.stop()
    check_readonly(exe, db, tls, ca, context, keys["alpha"])

    if upgrade:
        check_bound_migration(upgrade, identity, cert, key, port, context, keys)


def check_bound_migration(exe: str, identity: tuple, cert, key, port, context, keys: dict) -> None:
    db = identity[0]
    before = snapshot(db)
    tables = ("cores", "bindings", "overlays", "layer_grants")

    def layer_state():
        with sqlite3.connect(db) as conn:
            return {table: set(conn.execute(f"SELECT * FROM {table}")) for table in tables}

    before_layers = layer_state()
    assert version(db) == 8 and all(before_layers[table] for table in tables)
    current = WEB["Server"](exe, *identity, cert, key, HOST, port, context)
    try:
        current.start()
        assert version(db) == 10, "new server did not migrate a schema 8 database"
        assert snapshot(db) == before, "migration changed app data"
        assert layer_state() == before_layers, "migration changed shared core or layer data"
        for app, designer_key in keys.items():
            form = read(current.client, "/api/form", login(current.client, designer_key))
            assert form["layers"]["version"] == 2
            assert any(field["id"] == "isv.asset.checked" for field in form["fields"])
    finally:
        current.stop()


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("executable", type=lambda path: str(Path(path).resolve()))
    parser.add_argument("v017_executable", type=lambda path: str(Path(path).resolve()))
    parser.add_argument("--v018-executable", type=lambda path: str(Path(path).resolve()))
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="formalys-shared-cores-") as work:
        run(args.executable, args.v017_executable, Path(work))
    print("PASS schema 7 upgrade, two shared core bindings, overlays, denials, reports and transfer")
    if args.v018_executable:
        with tempfile.TemporaryDirectory(prefix="formalys-bound-schema8-") as work:
            run(args.v018_executable, args.v017_executable, Path(work), schema=8, upgrade=args.executable)
        print("PASS schema 8 upgrade with existing bound apps, core versions, layers and grants")


if __name__ == "__main__":
    main()
