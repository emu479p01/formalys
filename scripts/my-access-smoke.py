#!/usr/bin/env python3
"""Synthetic loopback HTTPS checks for the 0.25 read-only My Access panel.

Reuses scripts/label-overrides-smoke.py helpers (and, through them,
scripts/label-inherit-smoke.py, scripts/provenance-smoke.py,
scripts/impact-smoke.py, scripts/web-smoke.py, scripts/field-ids-smoke.py
and scripts/portable-cores-smoke.py) via runpy. Real loopback HTTPS,
operator CLI subprocesses, temporary directory outside the repo.
Synthetic data only. Never logs credentials or tokens.

GET /api/my-access must report the current session's identity, role,
effective capabilities and per-layer editing access for unbound and bound
apps in DEV, UAT and PROD; reflect live App Admin editor grants and
operator layer-grant/layer-revoke changes without relogin; refuse missing
sessions, missing or mismatched scope, any query string and POST; hide
dormant layer grants in read-only environments; leak no secrets; and
write zero audit rows on both 200 and 4xx.
"""

from __future__ import annotations

import argparse
import json
import runpy
import shutil
import sqlite3
import tempfile
from pathlib import Path
from typing import Any

OVERRIDES = runpy.run_path(str(Path(__file__).with_name("label-overrides-smoke.py").resolve()))
INHERIT = OVERRIDES["INHERIT"]
PROV = OVERRIDES["PROV"]
WEB = OVERRIDES["WEB"]
PORTABLE = OVERRIDES["PORTABLE"]

HOST = "myaccess.test"
INSTANCE = "myaccess"
CORE = "asset"
HEX64_RE = OVERRIDES["HEX64_RE"]
LAYERS = ("ISV", "LOC", "DEV", "CUS")
PLAIN = "plain"
LAYERED = "layered"
TOP_KEYS = (
    "user",
    "app",
    "instance",
    "env",
    "role",
    "editor",
    "app_admin",
    "access",
    "layered",
    "core",
    "layers",
)
ACCESS_KEYS = (
    "designer_edit",
    "designer_history",
    "record_write",
    "app_admin_view",
    "app_admin_manage",
    "sso_linked",
)
LAYER_KEYS = ("layer", "editable", "reason")
CORE_KEYS = ("name", "version")
FORBIDDEN_KEYS = (
    "token",
    "key",
    "digest",
    "expires",
    "origin",
    "cookie",
    "members",
    "users",
)
ASSET_V1 = {
    "core": CORE,
    "version": 1,
    "title": "Asset",
    "fields": [
        {
            "key": "status",
            "label": "Status",
            "kind": "choice",
            "required": True,
            "options": ["New", "Spare"],
        },
        {"key": "serial", "label": "Serial", "kind": "text", "required": False},
    ],
}

BODIES: list[str] = []
SECRETS: list[str] = []


def die(msg: str, code: int = 2) -> None:
    WEB["die"](msg, code)


def login(client, key: str) -> str:
    cookie = INHERIT["login"](client, key)
    remember_secret(cookie)
    if "=" in cookie:
        remember_secret(cookie.split("=", 1)[1])
    return cookie


def scope(user: str, app: str) -> dict[str, str]:
    return INHERIT["scope"](user, app)


def copy_db(src: Path, dest: Path) -> None:
    INHERIT["copy_db"](src, dest)


def remember_secret(value: str) -> None:
    if value and value not in SECRETS:
        SECRETS.append(value)


def remember(text: str) -> None:
    BODIES.append(text)
    for secret in SECRETS:
        assert secret not in text, "my-access response included a credential or token"
    leaked = HEX64_RE.findall(text)
    assert not leaked, "my-access response included a 64-hex secret"


def walk(value: Any):
    yield value
    if isinstance(value, dict):
        for item in value.values():
            yield from walk(item)
    elif isinstance(value, list):
        for item in value:
            yield from walk(item)


def assert_no_sensitive(payload: Any, text: str) -> None:
    remember(text)
    for node in walk(payload):
        if isinstance(node, dict):
            leaked = [name for name in FORBIDDEN_KEYS if name in node]
            assert not leaked, f"my-access JSON included sensitive keys {leaked}"
    for secret in SECRETS:
        assert secret not in text, "my-access JSON included a raw access key or session token"


def error_of(response) -> str:
    remember(response.text())
    try:
        payload = response.json()
    except Exception as exc:
        raise AssertionError(f"error body was not JSON ({response.status})") from exc
    assert isinstance(payload, dict) and isinstance(payload.get("error"), str)
    assert_no_sensitive(payload, response.text())
    return payload["error"]


def event_count(db: Path) -> int:
    with sqlite3.connect(db, timeout=5) as conn:
        row = conn.execute("SELECT COUNT(*) FROM events").fetchone()
    assert row is not None
    return int(row[0])


def grant_rows(db: Path) -> list[tuple[str, str, str]]:
    with sqlite3.connect(db, timeout=5) as conn:
        rows = conn.execute(
            "SELECT user, app, layer FROM layer_grants ORDER BY user, app, layer"
        ).fetchall()
    return [(str(user), str(app), str(layer)) for user, app, layer in rows]


def call(
    instance,
    cookie: str | None,
    path: str = "/api/my-access",
    *,
    user: str | None = None,
    app: str | None = None,
    extra: dict[str, str] | None = None,
    method: str = "GET",
    body: Any = None,
):
    headers = extra
    if headers is None and user and app:
        headers = scope(user, app)
    before = event_count(instance.db)
    response = instance.client.request(
        method,
        path,
        cookie=cookie,
        body=body,
        extra_headers=headers,
        origin=instance.origin if method == "POST" else None,
    )
    remember(response.text())
    assert event_count(instance.db) == before, (
        f"{method} {path} wrote audit rows ({before} -> {event_count(instance.db)})"
    )
    cache = response.header("Cache-Control")
    assert cache == "no-store", f"{method} {path} Cache-Control was {cache!r}"
    return response


def access_ok(instance, cookie: str, user: str, app: str) -> dict:
    response = call(instance, cookie, user=user, app=app)
    assert response.status == 200, f"{user}/{app} my-access returned {response.status}"
    payload = response.json()
    assert isinstance(payload, dict)
    assert_no_sensitive(payload, response.text())
    assert_shape(payload)
    return payload


def assert_shape(reply: dict) -> None:
    assert set(reply) == set(TOP_KEYS), f"top-level keys were {list(reply)}"
    assert set(reply["access"]) == set(ACCESS_KEYS), f"access keys were {list(reply['access'])}"
    assert isinstance(reply["user"], str) and reply["user"]
    assert isinstance(reply["app"], str) and reply["app"]
    assert isinstance(reply["instance"], str) and reply["instance"]
    assert reply["env"] in {"DEV", "UAT", "PROD"}
    assert reply["role"] in {"designer", "viewer", "app-admin"}
    assert isinstance(reply["editor"], bool)
    assert isinstance(reply["app_admin"], bool)
    for key in ACCESS_KEYS:
        assert isinstance(reply["access"][key], bool), f"access.{key} was not a boolean"
    assert isinstance(reply["layered"], bool)
    if reply["layered"]:
        assert isinstance(reply["core"], dict)
        assert set(reply["core"]) == set(CORE_KEYS)
        assert reply["core"]["name"] == CORE
        assert reply["core"]["version"] == 1
        assert isinstance(reply["layers"], list) and len(reply["layers"]) == 4
        assert [row["layer"] for row in reply["layers"]] == list(LAYERS)
        for row in reply["layers"]:
            assert set(row) == set(LAYER_KEYS)
            assert isinstance(row["editable"], bool)
            assert isinstance(row["reason"], str) and row["reason"]
    else:
        assert reply["core"] is None
        assert reply["layers"] == []


def expected_access(
    *,
    designer_edit: bool,
    designer_history: bool,
    record_write: bool,
    app_admin_view: bool,
    app_admin_manage: bool,
    sso_linked: bool = False,
) -> dict[str, bool]:
    return {
        "designer_edit": designer_edit,
        "designer_history": designer_history,
        "record_write": record_write,
        "app_admin_view": app_admin_view,
        "app_admin_manage": app_admin_manage,
        "sso_linked": sso_linked,
    }


def assert_identity(
    reply: dict,
    *,
    user: str,
    app: str,
    instance: str,
    env: str,
    role: str,
    editor: bool,
    app_admin: bool,
    access: dict[str, bool],
) -> None:
    assert reply["user"] == user
    assert reply["app"] == app
    assert reply["instance"] == instance
    assert reply["env"] == env
    assert reply["role"] == role
    assert reply["editor"] is editor
    assert reply["app_admin"] is app_admin
    assert reply["access"] == access


def assert_unbound(reply: dict) -> None:
    assert reply["layered"] is False
    assert reply["core"] is None
    assert reply["layers"] == []


def layer_map(reply: dict) -> dict[str, dict]:
    return {row["layer"]: row for row in reply["layers"]}


def assert_layers(reply: dict, expected: dict[str, tuple[bool, str]]) -> None:
    assert reply["layered"] is True
    rows = layer_map(reply)
    assert set(rows) == set(LAYERS)
    for layer, (editable, reason) in expected.items():
        assert rows[layer]["editable"] is editable, (
            f"{layer} editable was {rows[layer]['editable']}, expected {editable}"
        )
        assert rows[layer]["reason"] == reason, (
            f"{layer} reason was {rows[layer]['reason']!r}, expected {reason!r}"
        )


def seed_unbound(instance, cookie: str, user: str, app: str) -> None:
    form = PORTABLE["read"](instance.client, "/api/form", cookie)
    changed = instance.client.request(
        "POST",
        "/api/form",
        body=WEB["form_payload"](form["revision"], app, form["fields"]),
        cookie=cookie,
        extra_headers=scope(user, app),
    )
    assert changed.status == 200, f"{app} fixture form save failed"


def grant_editor(instance, cookie: str, user: str, app: str, target: str, editor: bool) -> None:
    granted = instance.client.request(
        "POST",
        "/api/members",
        cookie=cookie,
        body={"user": target, "editor": editor},
        extra_headers=scope(user, app),
    )
    assert granted.status == 200, f"editor {'grant' if editor else 'revoke'} returned {granted.status}"
    payload = granted.json()
    assert isinstance(payload, dict) and payload.get("ok") is True


def check_unbound_dev(site, cookies: dict[str, str]) -> None:
    designer = access_ok(site, cookies["plain-designer"], "plain-designer", PLAIN)
    assert_identity(
        designer,
        user="plain-designer",
        app=PLAIN,
        instance=INSTANCE,
        env="DEV",
        role="designer",
        editor=False,
        app_admin=False,
        access=expected_access(
            designer_edit=True,
            designer_history=True,
            record_write=True,
            app_admin_view=False,
            app_admin_manage=False,
        ),
    )
    assert_unbound(designer)

    viewer = access_ok(site, cookies["plain-viewer"], "plain-viewer", PLAIN)
    assert_identity(
        viewer,
        user="plain-viewer",
        app=PLAIN,
        instance=INSTANCE,
        env="DEV",
        role="viewer",
        editor=False,
        app_admin=False,
        access=expected_access(
            designer_edit=False,
            designer_history=False,
            record_write=False,
            app_admin_view=False,
            app_admin_manage=False,
        ),
    )
    assert_unbound(viewer)

    editor = access_ok(site, cookies["plain-editor"], "plain-editor", PLAIN)
    assert_identity(
        editor,
        user="plain-editor",
        app=PLAIN,
        instance=INSTANCE,
        env="DEV",
        role="viewer",
        editor=True,
        app_admin=False,
        access=expected_access(
            designer_edit=False,
            designer_history=False,
            record_write=True,
            app_admin_view=False,
            app_admin_manage=False,
        ),
    )
    assert_unbound(editor)

    admin = access_ok(site, cookies["plain-admin"], "plain-admin", PLAIN)
    assert_identity(
        admin,
        user="plain-admin",
        app=PLAIN,
        instance=INSTANCE,
        env="DEV",
        role="app-admin",
        editor=False,
        app_admin=True,
        access=expected_access(
            designer_edit=False,
            designer_history=False,
            record_write=False,
            app_admin_view=True,
            app_admin_manage=True,
        ),
    )
    assert_unbound(admin)


def check_bound_dev(site, cookies: dict[str, str]) -> None:
    designer = access_ok(site, cookies["layered-designer"], "layered-designer", LAYERED)
    assert_identity(
        designer,
        user="layered-designer",
        app=LAYERED,
        instance=INSTANCE,
        env="DEV",
        role="designer",
        editor=False,
        app_admin=False,
        access=expected_access(
            designer_edit=True,
            designer_history=True,
            record_write=True,
            app_admin_view=False,
            app_admin_manage=False,
        ),
    )
    assert_layers(
        designer,
        {
            "ISV": (False, "operator_only"),
            "LOC": (False, "no_grant"),
            "DEV": (True, "designer_dev"),
            "CUS": (False, "no_grant"),
        },
    )

    site.operator("layer-grant", "layered-designer", LAYERED, "LOC")
    loc = access_ok(site, cookies["layered-designer"], "layered-designer", LAYERED)
    assert_layers(
        loc,
        {
            "ISV": (False, "operator_only"),
            "LOC": (True, "granted"),
            "DEV": (True, "designer_dev"),
            "CUS": (False, "no_grant"),
        },
    )

    site.operator("layer-grant", "layered-designer", LAYERED, "CUS")
    both = access_ok(site, cookies["layered-designer"], "layered-designer", LAYERED)
    assert_layers(
        both,
        {
            "ISV": (False, "operator_only"),
            "LOC": (True, "granted"),
            "DEV": (True, "designer_dev"),
            "CUS": (True, "granted"),
        },
    )

    site.operator("layer-revoke", "layered-designer", LAYERED, "LOC")
    revoked = access_ok(site, cookies["layered-designer"], "layered-designer", LAYERED)
    assert_layers(
        revoked,
        {
            "ISV": (False, "operator_only"),
            "LOC": (False, "no_grant"),
            "DEV": (True, "designer_dev"),
            "CUS": (True, "granted"),
        },
    )

    hidden = {
        "ISV": (False, "operator_only"),
        "LOC": (False, "not_designer"),
        "DEV": (False, "not_designer"),
        "CUS": (False, "not_designer"),
    }
    for user, role, editor, admin, record_write, admin_view, admin_manage in (
        ("layered-viewer", "viewer", False, False, False, False, False),
        ("layered-editor", "viewer", True, False, True, False, False),
        ("layered-admin", "app-admin", False, True, False, True, True),
    ):
        seen = access_ok(site, cookies[user], user, LAYERED)
        assert_identity(
            seen,
            user=user,
            app=LAYERED,
            instance=INSTANCE,
            env="DEV",
            role=role,
            editor=editor,
            app_admin=admin,
            access=expected_access(
                designer_edit=False,
                designer_history=False,
                record_write=record_write,
                app_admin_view=admin_view,
                app_admin_manage=admin_manage,
            ),
        )
        assert_layers(seen, hidden)
        dumped = json.dumps(seen)
        assert "granted" not in dumped and "no_grant" not in dumped, (
            f"{user} bound my-access disclosed a dormant or designer grant reason"
        )


def check_live_editor(site, cookies: dict[str, str]) -> None:
    before = access_ok(site, cookies["plain-viewer"], "plain-viewer", PLAIN)
    assert before["editor"] is False
    assert before["access"]["record_write"] is False
    grant_editor(site, cookies["plain-admin"], "plain-admin", PLAIN, "plain-viewer", True)
    granted = access_ok(site, cookies["plain-viewer"], "plain-viewer", PLAIN)
    assert granted["role"] == "viewer"
    assert granted["editor"] is True
    assert granted["access"]["record_write"] is True
    grant_editor(site, cookies["plain-admin"], "plain-admin", PLAIN, "plain-viewer", False)
    revoked = access_ok(site, cookies["plain-viewer"], "plain-viewer", PLAIN)
    assert revoked["editor"] is False
    assert revoked["access"]["record_write"] is False


def check_denials(site, cookies: dict[str, str]) -> None:
    cookie = cookies["layered-designer"]
    user, app = "layered-designer", LAYERED

    missing_cookie = call(site, None, user=user, app=app)
    assert missing_cookie.status == 401, f"missing cookie returned {missing_cookie.status}"
    assert error_of(missing_cookie) == "sign in required"

    missing_scope = call(site, cookie)
    assert missing_scope.status == 400, f"missing scope returned {missing_scope.status}"
    assert error_of(missing_scope) == "scope required"

    for bad_scope in ("malformed", "alice/", "/inventory", "alice/inv/extra", "ALICE/app"):
        bad = call(site, cookie, extra={"X-Formalys-Scope": bad_scope})
        assert bad.status == 400, f"malformed scope {bad_scope!r} returned {bad.status}"
        assert error_of(bad) == "invalid scope"

    wrong = call(site, cookie, extra=scope("other", "app"))
    assert wrong.status == 412, f"wrong scope returned {wrong.status}"
    assert error_of(wrong) == "session changed"

    for path in (
        "/api/my-access?user=alice",
        "/api/my-access?app=other",
        "/api/my-access?layer=DEV",
        "/api/my-access?",
    ):
        refused = call(site, cookie, path, user=user, app=app)
        assert refused.status == 422, f"{path} returned {refused.status}"
        assert error_of(refused) == "invalid query"

    headed = call(site, cookie, user=user, app=app, method="HEAD")
    assert headed.status == 405, f"HEAD my-access returned {headed.status}"
    head_allow = dict((k.lower(), v) for k, v in headed.headers).get("allow")
    assert head_allow == "GET", f"HEAD Allow was {head_allow!r}"

    posted = call(site, cookie, user=user, app=app, method="POST", body={})
    assert posted.status == 405, f"POST my-access returned {posted.status}"
    post_allow = dict((k.lower(), v) for k, v in posted.headers).get("allow")
    assert post_allow == "GET", f"POST Allow was {post_allow!r}"
    remember(posted.text())

    posted_plain = site.client.request(
        "POST",
        "/api/my-access",
        cookie=cookie,
        extra_headers=scope(user, app),
    )
    assert posted_plain.status == 405, f"plain POST my-access returned {posted_plain.status}"
    plain_allow = dict((k.lower(), v) for k, v in posted_plain.headers).get("allow")
    assert plain_allow == "GET", f"plain POST Allow was {plain_allow!r}"
    remember(posted_plain.text())

    logged_out = site.client.request("POST", "/api/logout", body={}, cookie=cookie)
    remember(logged_out.text())
    assert logged_out.status == 200, f"logout returned {logged_out.status}"
    after = call(site, cookie, user=user, app=app)
    assert after.status == 401, f"my-access after logout returned {after.status}"
    error_of(after)
    cookies[user] = login(site.client, site.keys[user])


def check_readonly_env(
    exe: str,
    root: Path,
    ca: Path,
    context,
    source_db: Path,
    keys: dict[str, str],
    env: str,
) -> None:
    host = f"myaccess{env.lower()}.test"
    instance = f"myaccess{env.lower()}"
    port = WEB["free_port"]()
    origin = WEB["origin_for"](host, port)
    cert, tls_key = WEB["write_server_cert"](ca.parent, ca, host)
    db = root / f"{env.lower()}.db"
    copy_db(source_db, db)
    with sqlite3.connect(db) as conn:
        conn.execute(
            "UPDATE web_identity SET instance=?, env=?, origin=?",
            (instance, env, origin),
        )
        conn.commit()
    dormant = grant_rows(db)
    assert ("layered-designer", LAYERED, "CUS") in dormant, (
        f"{env} copy lost the dormant CUS layer grant"
    )
    server = WEB["Server"](exe, db, instance, env, origin, cert, tls_key, host, port, context)
    server.start()
    site = type("EnvSite", (), {"client": server.client, "db": db, "origin": origin})()
    try:
        cookies = {
            user: login(server.client, keys[user])
            for user in (
                "plain-designer",
                "plain-viewer",
                "plain-editor",
                "plain-admin",
                "layered-designer",
                "layered-viewer",
                "layered-editor",
                "layered-admin",
            )
        }

        unbound_designer = access_ok(site, cookies["plain-designer"], "plain-designer", PLAIN)
        assert_identity(
            unbound_designer,
            user="plain-designer",
            app=PLAIN,
            instance=instance,
            env=env,
            role="designer",
            editor=False,
            app_admin=False,
            access=expected_access(
                designer_edit=False,
                designer_history=True,
                record_write=False,
                app_admin_view=False,
                app_admin_manage=False,
            ),
        )
        assert_unbound(unbound_designer)

        for user, editor_flag in (("plain-viewer", False), ("plain-editor", True)):
            seen = access_ok(site, cookies[user], user, PLAIN)
            assert_identity(
                seen,
                user=user,
                app=PLAIN,
                instance=instance,
                env=env,
                role="viewer",
                editor=editor_flag,
                app_admin=False,
                access=expected_access(
                    designer_edit=False,
                    designer_history=False,
                    record_write=False,
                    app_admin_view=False,
                    app_admin_manage=False,
                ),
            )
            assert_unbound(seen)

        unbound_admin = access_ok(site, cookies["plain-admin"], "plain-admin", PLAIN)
        assert_identity(
            unbound_admin,
            user="plain-admin",
            app=PLAIN,
            instance=instance,
            env=env,
            role="app-admin",
            editor=False,
            app_admin=True,
            access=expected_access(
                designer_edit=False,
                designer_history=False,
                record_write=False,
                app_admin_view=True,
                app_admin_manage=False,
            ),
        )
        assert_unbound(unbound_admin)

        bound_designer = access_ok(
            site, cookies["layered-designer"], "layered-designer", LAYERED
        )
        assert_identity(
            bound_designer,
            user="layered-designer",
            app=LAYERED,
            instance=instance,
            env=env,
            role="designer",
            editor=False,
            app_admin=False,
            access=expected_access(
                designer_edit=False,
                designer_history=True,
                record_write=False,
                app_admin_view=False,
                app_admin_manage=False,
            ),
        )
        assert_layers(
            bound_designer,
            {
                "ISV": (False, "operator_only"),
                "LOC": (False, "read_only_env"),
                "DEV": (False, "read_only_env"),
                "CUS": (False, "read_only_env"),
            },
        )
        dumped = json.dumps(bound_designer)
        assert "granted" not in dumped and "no_grant" not in dumped, (
            f"{env} designer my-access disclosed a dormant layer grant"
        )
        assert grant_rows(db) == dormant, f"{env} my-access mutated layer_grants"

        for user, editor_flag in (("layered-viewer", False), ("layered-editor", True)):
            seen = access_ok(site, cookies[user], user, LAYERED)
            assert_identity(
                seen,
                user=user,
                app=LAYERED,
                instance=instance,
                env=env,
                role="viewer",
                editor=editor_flag,
                app_admin=False,
                access=expected_access(
                    designer_edit=False,
                    designer_history=False,
                    record_write=False,
                    app_admin_view=False,
                    app_admin_manage=False,
                ),
            )
            assert_layers(
                seen,
                {
                    "ISV": (False, "operator_only"),
                    "LOC": (False, "not_designer"),
                    "DEV": (False, "not_designer"),
                    "CUS": (False, "not_designer"),
                },
            )

        bound_admin = access_ok(site, cookies["layered-admin"], "layered-admin", LAYERED)
        assert_identity(
            bound_admin,
            user="layered-admin",
            app=LAYERED,
            instance=instance,
            env=env,
            role="app-admin",
            editor=False,
            app_admin=True,
            access=expected_access(
                designer_edit=False,
                designer_history=False,
                record_write=False,
                app_admin_view=True,
                app_admin_manage=False,
            ),
        )
        assert_layers(
            bound_admin,
            {
                "ISV": (False, "operator_only"),
                "LOC": (False, "not_designer"),
                "DEV": (False, "not_designer"),
                "CUS": (False, "not_designer"),
            },
        )
    finally:
        server.stop()
        db.unlink(missing_ok=True)


def run(exe: str, root: Path) -> None:
    tls = root / "tls"
    tls.mkdir()
    ca = WEB["write_ca"](tls)
    context = WEB["ssl_context"](ca)
    site = PORTABLE["Instance"](exe, root, INSTANCE, HOST, ca, context)
    site.init()
    for user, role, app in (
        ("plain-designer", "designer", PLAIN),
        ("plain-viewer", "viewer", PLAIN),
        ("plain-editor", "viewer", PLAIN),
        ("plain-admin", "app-admin", PLAIN),
        ("layered-designer", "designer", LAYERED),
        ("layered-viewer", "viewer", LAYERED),
        ("layered-editor", "viewer", LAYERED),
        ("layered-admin", "app-admin", LAYERED),
    ):
        remember_secret(site.issue(user, role, app))

    site.start()
    try:
        cookies = {user: login(site.client, key) for user, key in site.keys.items()}
        seed_unbound(site, cookies["plain-designer"], "plain-designer", PLAIN)
        seed_unbound(site, cookies["layered-designer"], "layered-designer", LAYERED)
        grant_editor(site, cookies["plain-admin"], "plain-admin", PLAIN, "plain-editor", True)
        grant_editor(
            site, cookies["layered-admin"], "layered-admin", LAYERED, "layered-editor", True
        )

        check_unbound_dev(site, cookies)

        site.publish(root, ASSET_V1)
        site.bind(LAYERED, CORE, 1)
        check_bound_dev(site, cookies)
        check_live_editor(site, cookies)
        check_denials(site, cookies)

        source_keys = dict(site.keys)
        check_readonly_env(exe, root, ca, context, site.db, source_keys, "UAT")
        check_readonly_env(exe, root, ca, context, site.db, source_keys, "PROD")

        joined = "\n".join(BODIES)
        for secret in SECRETS:
            assert secret not in joined, "a my-access body leaked a credential or token"
        assert not HEX64_RE.search(joined), "a my-access body leaked a 64-hex secret"
    finally:
        site.stop()
        for leftover in root.glob("*.db"):
            leftover.unlink(missing_ok=True)
        shutil.rmtree(tls, ignore_errors=True)


def parse_executable(argv: list[str] | None = None) -> str:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--bin",
        dest="bin_path",
        type=lambda path: str(Path(path).resolve()),
        help="formalys-web binary",
    )
    parser.add_argument(
        "executable",
        nargs="?",
        type=lambda path: str(Path(path).resolve()),
        help="formalys-web binary (positional fallback)",
    )
    args = parser.parse_args(argv)
    executable = args.bin_path or args.executable
    if not executable:
        parser.error("--bin formalys-web is required")
    if not Path(executable).is_file():
        die("formalys-web binary was not found")
    return executable


def main() -> None:
    if not __debug__:
        raise SystemExit("my-access-smoke: run without -O; its checks are assert statements")
    executable = parse_executable()
    with tempfile.TemporaryDirectory(prefix="formalys-my-access-") as work:
        run(executable, Path(work))
    print(
        "PASS my-access: unbound DEV roles, bound DEV designer grants, "
        "non-designer layers hidden, UAT/PROD read-only including dormant "
        "grants, live editor grant/revoke, 401/400/412/422/405, logout 401, "
        "no-store, no secrets, zero audit rows"
    )


if __name__ == "__main__":
    try:
        main()
    except AssertionError as error:
        die(str(error) or "assertion failed", 1)
