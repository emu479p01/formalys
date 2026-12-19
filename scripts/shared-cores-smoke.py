#!/usr/bin/env python3
"""Synthetic loopback HTTPS checks for shared form cores and schema 7 upgrades."""

from __future__ import annotations

import argparse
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
    for app, key in keys.items():
        user = f"{app}-designer"
        cookie = login(server.client, key)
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


def run(exe: str, legacy: str, root: Path) -> None:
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
        assert version(db) == 8, "new server did not migrate to schema 8"
        assert snapshot(db) == before, "upgrade changed existing app data"
        for app, key in keys.items():
            cookie = login(current.client, key)
            form = read(current.client, "/api/form", cookie)
            assert "layers" not in form, f"{app} was bound implicitly"
            failures = []
            rows = IDS["all_records"](current.client, cookie)
            assert [record["values"] for record in rows] == [[f"{app} row"]]
            IDS["check_positional_readers"](
                current.client, cookie, IDS["strip_ids"](form["fields"]), rows, failures, app
            )
            assert not failures, failures
    finally:
        current.stop()


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("executable", type=lambda path: str(Path(path).resolve()))
    parser.add_argument("v017_executable", type=lambda path: str(Path(path).resolve()))
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="formalys-shared-cores-") as work:
        run(args.executable, args.v017_executable, Path(work))
    print("PASS schema 7 upgrade, app isolation, reports and record transfer")


if __name__ == "__main__":
    main()
