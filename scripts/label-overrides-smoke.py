#!/usr/bin/env python3
"""Synthetic loopback HTTPS checks for the 0.24 designer label-overrides inventory.

Reuses scripts/label-inherit-smoke.py helpers (and, through them,
scripts/provenance-smoke.py, scripts/impact-smoke.py, scripts/web-smoke.py,
scripts/field-ids-smoke.py and scripts/portable-cores-smoke.py) via runpy.
Real loopback HTTPS, operator CLI subprocesses, temporary directory outside
the repo. Synthetic data only. Never logs credentials or tokens.

GET /api/layer-label-overrides?layer=L must list only the session app's saved
local label overrides on L, include redundant explicit overrides, exclude
owner definitions and options-only patches, hide higher-layer labels and
fields, keep published field order, refuse missing/wrong scope, stale or
invalid revision, invalid query, non-designers and unbound apps, allow a
UAT designer, drop a reverted DEV override after inherit_labels, and write
zero audit rows without bumping the form revision.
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
from urllib.parse import quote

INHERIT = runpy.run_path(str(Path(__file__).with_name("label-inherit-smoke.py").resolve()))
PROV = INHERIT["PROV"]
WEB = INHERIT["WEB"]
PORTABLE = INHERIT["PORTABLE"]

ENV = "DEV"
HOST = "overrides.test"
INSTANCE = "overrides"
CORE = "asset"
STATUS = "isv.asset.status"
SERIAL = "isv.asset.serial"
PRIORITY = "isv.asset.priority"
SITE = "isv.asset.site"
HEX64_RE = INHERIT["HEX64_RE"]
LAYERS = ("ISV", "LOC", "DEV", "CUS")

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
        {
            "key": "priority",
            "label": "Priority",
            "kind": "choice",
            "required": False,
            "options": ["Low", "High"],
        },
        {"key": "site", "label": "Site", "kind": "text", "required": False},
    ],
}

ALPHA_SERIAL = "SENTINEL-ALPHA-SERIAL-3c18"
ALPHA_KEEPER = "SENTINEL-ALPHA-KEEPER-7a42"
ALPHA_NOTE = "SENTINEL-ALPHA-NOTE-9e05"
GAMMA_ITEM = "SENTINEL-GAMMA-ITEM-1d66"
SENTINELS = (ALPHA_SERIAL, ALPHA_KEEPER, ALPHA_NOTE, GAMMA_ITEM)

TOP_KEYS = (
    "ok",
    "app",
    "revision",
    "core",
    "version",
    "layer",
    "saved_state",
    "overrides",
)
OVERRIDE_KEYS = ("field", "current_label", "inherited_label", "redundant")
FIELD_KEYS = ("id", "owner", "kind", "required")
INHERITED_KEYS = ("label", "layer")

BODIES: list[str] = []
UAT_NOTE = "UAT not started"


def die(msg: str, code: int = 2) -> None:
    WEB["die"](msg, code)


def login(client, key: str) -> str:
    return INHERIT["login"](client, key)


def form_of(instance, cookie: str, layer: str = "") -> dict:
    return INHERIT["form_of"](instance, cookie, layer)


def scope(user: str, app: str) -> dict[str, str]:
    return INHERIT["scope"](user, app)


def seed_unbound(instance, cookie: str, app: str) -> None:
    INHERIT["seed_unbound"](instance, cookie, app)


def create_row(instance, cookie: str, app: str, mapping: dict[str, Any]) -> None:
    INHERIT["create_row"](instance, cookie, app, mapping)


def field_by_id(form: dict, field_id: str) -> dict:
    return INHERIT["field_by_id"](form, field_id)


def field_by_label(form: dict, label: str) -> dict:
    return INHERIT["field_by_label"](form, label)


def copy_db(src: Path, dest: Path) -> None:
    INHERIT["copy_db"](src, dest)


def dump_tables(db: Path) -> dict[str, list[tuple[Any, ...]]]:
    return PROV["dump_tables"](db)


def patch_choice(
    instance,
    cookie: str,
    app: str,
    layer: str,
    field_id: str,
    *,
    label: str | None = None,
    append: str | None = None,
) -> None:
    INHERIT["patch_choice"](
        instance, cookie, app, layer, field_id, label=label, append=append
    )


def add_text(instance, cookie: str, app: str, layer: str, label: str) -> str:
    return INHERIT["add_text"](instance, cookie, app, layer, label)


def relabel(instance, cookie: str, app: str, layer: str, field_id: str, label: str) -> None:
    INHERIT["relabel"](instance, cookie, app, layer, field_id, label)


def save_inherit(
    instance,
    cookie: str,
    user: str,
    app: str,
    layer: str,
    draft: dict,
    inherit: list[str],
) -> dict:
    return INHERIT["save_inherit"](instance, cookie, user, app, layer, draft, inherit)


def remember(text: str) -> None:
    BODIES.append(text)
    for sentinel in SENTINELS:
        assert sentinel not in text, "layer-label-overrides response included a record sentinel"
    leaked = HEX64_RE.findall(text)
    assert not leaked, "layer-label-overrides response included a 64-hex secret"


def error_of(response) -> str:
    remember(response.text())
    try:
        payload = response.json()
    except Exception as exc:
        raise AssertionError(f"error body was not JSON ({response.status})") from exc
    assert isinstance(payload, dict) and isinstance(payload.get("error"), str)
    return payload["error"]


def overrides_path(layer: str) -> str:
    return f"/api/layer-label-overrides?layer={quote(layer, safe='')}"


def call(
    instance,
    cookie: str | None,
    path: str,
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
    response = instance.client.request(
        method,
        path,
        cookie=cookie,
        body=body,
        extra_headers=headers,
        origin=instance.origin if method == "POST" else None,
    )
    remember(response.text())
    return response


def event_count(db: Path) -> int:
    with sqlite3.connect(db, timeout=5) as conn:
        row = conn.execute("SELECT COUNT(*) FROM events").fetchone()
    assert row is not None
    return int(row[0])


def form_revision(instance, cookie: str) -> int:
    return int(form_of(instance, cookie)["revision"])


def overrides_ok(
    instance,
    cookie: str,
    user: str,
    app: str,
    layer: str,
    *,
    revision: int | None = None,
) -> dict:
    extra = scope(user, app)
    if revision is not None:
        extra = {**extra, "X-Formalys-Form-Revision": str(revision)}
    response = call(instance, cookie, overrides_path(layer), extra=extra)
    assert response.status == 200, (
        f"{user}/{app} layer-label-overrides {layer} returned {response.status}"
    )
    payload = response.json()
    assert isinstance(payload, dict)
    return payload


def override_ids(reply: dict) -> list[str]:
    return [item["field"]["id"] for item in reply["overrides"]]


def assert_shape(reply: dict, app: str, layer: str, form: dict) -> None:
    assert set(reply) == set(TOP_KEYS), f"top-level keys were {list(reply)}"
    assert reply["ok"] is True
    assert reply["app"] == app
    assert reply["core"] == CORE
    assert reply["version"] == 1
    assert reply["layer"] == layer
    assert reply["saved_state"] is True
    assert reply["revision"] == form["revision"]
    assert isinstance(reply["overrides"], list)
    published = [field["id"] for field in form_fields_through(form, layer)]
    listed = override_ids(reply)
    assert listed == [field_id for field_id in published if field_id in listed], (
        f"{layer} overrides were not in published field order: {listed}"
    )
    for item in reply["overrides"]:
        assert set(item) == set(OVERRIDE_KEYS), f"override keys were {list(item)}"
        assert set(item["field"]) == set(FIELD_KEYS)
        assert set(item["inherited_label"]) == set(INHERITED_KEYS)
        assert item["field"]["owner"] in LAYERS
        assert item["inherited_label"]["layer"] in LAYERS
        assert isinstance(item["redundant"], bool)
        assert item["redundant"] is (item["current_label"] == item["inherited_label"]["label"])


def form_fields_through(form: dict, layer: str) -> list[dict]:
    # GET /api/form?layer=L is the published view through L; callers pass that view
    # when they already loaded it. This helper is only used with a through-layer form.
    assert form.get("fields")
    return form["fields"]


def assert_hidden(reply: dict, markers: tuple[str, ...], layer: str) -> None:
    dumped = json.dumps(reply)
    for marker in markers:
        assert marker not in dumped, f"{layer} overrides leaked {marker}"


def grant_editor(instance, cookie: str, user: str, app: str, target: str) -> None:
    granted = call(
        instance,
        cookie,
        "/api/members",
        user=user,
        app=app,
        method="POST",
        body={"user": target, "editor": True},
    )
    assert granted.status == 200, f"editor grant returned {granted.status}"
    payload = granted.json()
    assert isinstance(payload, dict) and payload.get("ok") is True


def check_inventory(site, cookies: dict[str, str], ids: dict[str, str]) -> None:
    cookie = cookies["alpha-designer"]
    user, app = "alpha-designer", "alpha"
    published = form_of(site, cookie)
    revision = published["revision"]

    isv_form = form_of(site, cookie, "ISV")
    isv = overrides_ok(site, cookie, user, app, "ISV", revision=revision)
    assert_shape(isv, app, "ISV", isv_form)
    assert isv["overrides"] == []

    loc_form = form_of(site, cookie, "LOC")
    loc = overrides_ok(site, cookie, user, app, "LOC", revision=revision)
    assert_shape(loc, app, "LOC", loc_form)
    assert override_ids(loc) == [STATUS, SERIAL, SITE]
    assert loc["overrides"][0] == {
        "field": {"id": STATUS, "owner": "ISV", "kind": "choice", "required": True},
        "current_label": "Estado",
        "inherited_label": {"label": "Status", "layer": "ISV"},
        "redundant": False,
    }
    assert loc["overrides"][1]["current_label"] == "Temp serial"
    assert loc["overrides"][1]["inherited_label"] == {"label": "Serial", "layer": "ISV"}
    assert loc["overrides"][2]["current_label"] == "Sitio"
    assert loc["overrides"][2]["inherited_label"] == {"label": "Site", "layer": "ISV"}
    assert_hidden(
        loc,
        (
            "Asset tag",
            "Condition",
            "Serial no",
            "Urgency",
            "Location",
            "Keeper",
            "Custodian",
            "Note",
            ids["alpha_keeper"],
            ids["alpha_note"],
            "DEV",
            "CUS",
            "Urgent",
        ),
        "LOC",
    )

    dev_form = form_of(site, cookie, "DEV")
    first = overrides_ok(site, cookie, user, app, "DEV", revision=revision)
    second = overrides_ok(site, cookie, user, app, "DEV", revision=revision)
    assert json.dumps(first, sort_keys=True) == json.dumps(second, sort_keys=True)
    assert_shape(first, app, "DEV", dev_form)
    assert override_ids(first) == [STATUS, SERIAL]
    assert first["overrides"][0] == {
        "field": {"id": STATUS, "owner": "ISV", "kind": "choice", "required": True},
        "current_label": "Asset tag",
        "inherited_label": {"label": "Estado", "layer": "LOC"},
        "redundant": False,
    }
    assert first["overrides"][1] == {
        "field": {"id": SERIAL, "owner": "ISV", "kind": "text", "required": False},
        "current_label": "Temp serial",
        "inherited_label": {"label": "Temp serial", "layer": "LOC"},
        "redundant": True,
    }
    assert PRIORITY not in override_ids(first)
    assert ids["alpha_keeper"] not in override_ids(first)
    assert_hidden(
        first,
        (
            "Condition",
            "Serial no",
            "Urgency",
            "Location",
            "Custodian",
            "Note",
            ids["alpha_note"],
            "CUS",
            "Urgent",
            "Keeper",
        ),
        "DEV",
    )

    cus_form = form_of(site, cookie, "CUS")
    cus = overrides_ok(site, cookie, user, app, "CUS", revision=revision)
    assert_shape(cus, app, "CUS", cus_form)
    assert override_ids(cus) == [STATUS, SERIAL, PRIORITY, SITE, ids["alpha_keeper"]]
    by_id = {item["field"]["id"]: item for item in cus["overrides"]}
    assert by_id[STATUS]["current_label"] == "Condition"
    assert by_id[STATUS]["inherited_label"] == {"label": "Asset tag", "layer": "DEV"}
    assert by_id[SERIAL]["current_label"] == "Serial no"
    assert by_id[SERIAL]["inherited_label"] == {"label": "Temp serial", "layer": "DEV"}
    assert by_id[PRIORITY]["current_label"] == "Urgency"
    assert by_id[PRIORITY]["inherited_label"] == {"label": "Priority", "layer": "ISV"}
    assert by_id[SITE]["current_label"] == "Location"
    assert by_id[SITE]["inherited_label"] == {"label": "Sitio", "layer": "LOC"}
    assert by_id[ids["alpha_keeper"]]["current_label"] == "Custodian"
    assert by_id[ids["alpha_keeper"]]["inherited_label"] == {
        "label": "Keeper",
        "layer": "DEV",
    }
    assert ids["alpha_note"] not in override_ids(cus)
    sources = {item["inherited_label"]["layer"] for item in cus["overrides"]}
    assert sources == {"DEV", "LOC", "ISV"}


def check_revert(site, cookies: dict[str, str], ids: dict[str, str]) -> None:
    cookie = cookies["alpha-designer"]
    draft = form_of(site, cookie, "DEV")
    field_by_id(draft, STATUS)["label"] = "Estado"
    save_inherit(site, cookie, "alpha-designer", "alpha", "DEV", draft, [STATUS])
    remaining = overrides_ok(site, cookie, "alpha-designer", "alpha", "DEV")
    assert override_ids(remaining) == [SERIAL], (
        f"DEV overrides after revert were {override_ids(remaining)}"
    )
    assert remaining["overrides"][0]["redundant"] is True
    assert remaining["overrides"][0]["current_label"] == "Temp serial"
    assert STATUS not in override_ids(remaining)
    assert ids["alpha_keeper"] not in override_ids(remaining)
    assert field_by_id(form_of(site, cookie, "DEV"), STATUS)["label"] == "Estado"
    assert field_by_id(form_of(site, cookie), STATUS)["label"] == "Condition"


def check_readonly_reads(site, cookies: dict[str, str]) -> None:
    cookie = cookies["alpha-designer"]
    before_tables = dump_tables(site.db)
    before_events = event_count(site.db)
    before_revision = form_revision(site, cookie)
    for layer in LAYERS:
        overrides_ok(site, cookie, "alpha-designer", "alpha", layer)
    assert dump_tables(site.db) == before_tables, "layer-label-overrides mutated sqlite table rows"
    assert event_count(site.db) == before_events, "layer-label-overrides wrote audit rows"
    assert form_revision(site, cookie) == before_revision, "layer-label-overrides bumped revision"


def check_denials(site, cookies: dict[str, str]) -> None:
    cookie = cookies["alpha-designer"]
    good = overrides_path("DEV")
    before_tables = dump_tables(site.db)
    before_events = event_count(site.db)
    before_revision = form_revision(site, cookie)

    missing = call(site, cookie, good)
    assert missing.status == 400, f"missing scope returned {missing.status}"
    assert error_of(missing) == "scope required"

    wrong = call(site, cookie, good, extra=scope("gamma-designer", "gamma"))
    assert wrong.status == 412, f"wrong scope returned {wrong.status}"
    assert error_of(wrong) == "session changed"

    form = form_of(site, cookie)
    matching = call(
        site,
        cookie,
        good,
        extra={
            **scope("alpha-designer", "alpha"),
            "X-Formalys-Form-Revision": str(form["revision"]),
        },
    )
    assert matching.status == 200, f"matching revision returned {matching.status}"
    remember(matching.text())

    stale = call(
        site,
        cookie,
        good,
        extra={
            **scope("alpha-designer", "alpha"),
            "X-Formalys-Form-Revision": str(int(form["revision"]) + 1),
        },
    )
    assert stale.status == 409, f"stale revision returned {stale.status}"
    assert error_of(stale) == "form changed, reload to see label overrides"

    for raw in ("0", "x", "-1"):
        invalid = call(
            site,
            cookie,
            good,
            extra={
                **scope("alpha-designer", "alpha"),
                "X-Formalys-Form-Revision": raw,
            },
        )
        assert invalid.status == 400, f"revision {raw!r} returned {invalid.status}"
        assert error_of(invalid) == "invalid form revision"

    invalid_queries = [
        "/api/layer-label-overrides",
        "/api/layer-label-overrides?",
        "/api/layer-label-overrides?layer=",
        "/api/layer-label-overrides?layer=dev",
        "/api/layer-label-overrides?layer=SYS",
        "/api/layer-label-overrides?field=isv.asset.status",
        "/api/layer-label-overrides?layer=DEV&app=gamma",
        "/api/layer-label-overrides?layer=DEV&layer=CUS",
        "/api/layer-label-overrides?layer=DEV&field=isv.asset.status",
    ]
    for path in invalid_queries:
        refused = call(site, cookie, path, user="alpha-designer", app="alpha")
        assert refused.status == 422, f"{path} returned {refused.status}"
        assert error_of(refused) == "invalid query"

    unbound = call(
        site,
        cookies["gamma-designer"],
        good,
        user="gamma-designer",
        app="gamma",
    )
    assert unbound.status == 409, f"unbound overrides returned {unbound.status}"
    assert error_of(unbound) == "form is not layered"

    for user in ("alpha-viewer", "alpha-editor", "alpha-admin"):
        denied = call(site, cookies[user], good, user=user, app="alpha")
        assert denied.status == 403, f"{user} overrides returned {denied.status}"
        assert error_of(denied) == "permission denied"

    assert dump_tables(site.db) == before_tables, "a refused overrides read mutated sqlite"
    assert event_count(site.db) == before_events, "a refused overrides read wrote audit rows"
    assert form_revision(site, cookie) == before_revision, "a refused overrides read bumped revision"


def check_uat(exe: str, root: Path, ca: Path, context, source_db: Path, key: str) -> None:
    global UAT_NOTE
    host = "overridesuat.test"
    instance = "overridesuat"
    env = "UAT"
    port = WEB["free_port"]()
    origin = WEB["origin_for"](host, port)
    cert, tls_key = WEB["write_server_cert"](ca.parent, ca, host)
    db = root / "uat.db"
    copy_db(source_db, db)
    with sqlite3.connect(db) as conn:
        conn.execute(
            "UPDATE web_identity SET instance=?, env=?, origin=?",
            (instance, env, origin),
        )
        conn.commit()
    server = WEB["Server"](exe, db, instance, env, origin, cert, tls_key, host, port, context)
    server.start()
    try:
        cookie = login(server.client, key)
        form = PORTABLE["read"](server.client, "/api/form", cookie)
        assert form.get("editable") is False, "UAT form was not read-only"
        extra = scope("alpha-designer", "alpha")
        before = dump_tables(db)
        before_events = event_count(db)
        response = server.client.request(
            "GET", overrides_path("DEV"), cookie=cookie, origin=None, extra_headers=extra
        )
        remember(response.text())
        assert response.status == 200, f"UAT designer overrides returned {response.status}"
        payload = response.json()
        assert payload["app"] == "alpha"
        assert payload["layer"] == "DEV"
        assert payload["saved_state"] is True
        assert SERIAL in override_ids(payload)
        denied = server.client.request(
            "GET", overrides_path("DEV"), cookie=cookie, origin=None, extra_headers=None
        )
        remember(denied.text())
        assert denied.status == 400
        assert dump_tables(db) == before, "UAT overrides read mutated sqlite table rows"
        assert event_count(db) == before_events, "UAT overrides read wrote audit rows"
        UAT_NOTE = "UAT read-only designer allowed"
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
    site.issue("alpha-designer", "designer", "alpha")
    site.issue("alpha-viewer", "viewer", "alpha")
    site.issue("alpha-editor", "viewer", "alpha")
    site.issue("alpha-admin", "app-admin", "alpha")
    site.issue("gamma-designer", "designer", "gamma")

    site.start()
    try:
        cookies = {user: login(site.client, key) for user, key in site.keys.items()}
        seed_unbound(site, cookies["alpha-designer"], "alpha")
        seed_unbound(site, cookies["gamma-designer"], "gamma")
        grant_editor(site, cookies["alpha-admin"], "alpha-admin", "alpha", "alpha-editor")

        site.publish(root, ASSET_V1)
        site.bind("alpha", CORE, 1)
        site.operator("layer-grant", "alpha-designer", "alpha", "LOC")
        site.operator("layer-grant", "alpha-designer", "alpha", "CUS")

        patch_choice(
            site,
            cookies["alpha-designer"],
            "alpha",
            "LOC",
            STATUS,
            label="Estado",
            append="Refurbished",
        )
        relabel(site, cookies["alpha-designer"], "alpha", "LOC", SITE, "Sitio")
        # CUS publishes Serial as Serial no so a later LOC save can store the
        # same Temp serial label that DEV already holds.
        relabel(site, cookies["alpha-designer"], "alpha", "CUS", SERIAL, "Serial no")
        relabel(site, cookies["alpha-designer"], "alpha", "DEV", STATUS, "Asset tag")
        relabel(site, cookies["alpha-designer"], "alpha", "DEV", SERIAL, "Temp serial")
        relabel(site, cookies["alpha-designer"], "alpha", "LOC", SERIAL, "Temp serial")
        patch_choice(
            site,
            cookies["alpha-designer"],
            "alpha",
            "DEV",
            PRIORITY,
            append="Urgent",
        )
        alpha_keeper = add_text(site, cookies["alpha-designer"], "alpha", "DEV", "Keeper")
        relabel(site, cookies["alpha-designer"], "alpha", "CUS", STATUS, "Condition")
        relabel(site, cookies["alpha-designer"], "alpha", "CUS", PRIORITY, "Urgency")
        relabel(site, cookies["alpha-designer"], "alpha", "CUS", SITE, "Location")
        relabel(site, cookies["alpha-designer"], "alpha", "CUS", alpha_keeper, "Custodian")
        alpha_note = add_text(site, cookies["alpha-designer"], "alpha", "CUS", "Note")

        ids = {"alpha_keeper": alpha_keeper, "alpha_note": alpha_note}

        create_row(
            site,
            cookies["alpha-designer"],
            "alpha",
            {
                "Condition": "New",
                "Serial no": ALPHA_SERIAL,
                "Urgency": "Low",
                "Location": "Lab",
                "Custodian": ALPHA_KEEPER,
                "Note": ALPHA_NOTE,
            },
        )
        create_row(
            site,
            cookies["gamma-designer"],
            "gamma",
            {"Item": GAMMA_ITEM},
        )

        assert form_of(site, cookies["alpha-designer"])["layers"]["history"] is True
        check_inventory(site, cookies, ids)
        check_readonly_reads(site, cookies)
        check_revert(site, cookies, ids)
        check_denials(site, cookies)
        check_uat(exe, root, ca, context, site.db, site.keys["alpha-designer"])

        joined = "\n".join(BODIES)
        for sentinel in SENTINELS:
            assert sentinel not in joined, "a layer-label-overrides body leaked a sentinel"
        assert not HEX64_RE.search(joined), "a layer-label-overrides body leaked a 64-hex secret"
    finally:
        site.stop()
        for leftover in root.glob("*.db"):
            leftover.unlink(missing_ok=True)
        shutil.rmtree(tls, ignore_errors=True)


def main() -> None:
    if not __debug__:
        raise SystemExit("label-overrides-smoke: run without -O; its checks are assert statements")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "executable",
        nargs="?",
        type=lambda path: str(Path(path).resolve()),
        help="formalys-web binary for the combined 0.24 build",
    )
    args = parser.parse_args()
    if not args.executable:
        parser.error("executable is required")
    with tempfile.TemporaryDirectory(prefix="formalys-label-overrides-") as work:
        run(args.executable, Path(work))
    print(
        "PASS label-overrides: ISV empty, LOC/DEV/CUS inventory, redundant DEV "
        "override, owner/options-only excluded, higher-layer hidden, inherit "
        f"revert, scope 400/412, revision 200/409/400, invalid 422, unbound 409, "
        f"non-designer 403, read-only rows, {UAT_NOTE}"
    )


if __name__ == "__main__":
    try:
        main()
    except AssertionError as error:
        die(str(error) or "assertion failed", 1)
