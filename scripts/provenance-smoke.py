#!/usr/bin/env python3
"""Synthetic loopback HTTPS checks for the 0.22 designer field provenance read.

Reuses scripts/impact-smoke.py (and, through it, scripts/web-smoke.py,
scripts/field-ids-smoke.py and scripts/portable-cores-smoke.py) via runpy.
Real loopback HTTPS, operator CLI subprocesses, temporary directory outside
the repo. Synthetic data only. Never logs credentials or tokens.

GET /api/field-provenance?layer=L&field=ID must show only the session app's
saved contributions from the field owner through L, match GET /api/form?layer=L
for the effective field (including option order), hide higher-layer and other
app fields as unknown, refuse missing/wrong scope, stale revision, non-designers
and unbound apps, leave every sqlite table unchanged, and redact record values
and 64-hex tokens.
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

IMPACT = runpy.run_path(str(Path(__file__).with_name("impact-smoke.py").resolve()))
WEB = runpy.run_path(str(Path(__file__).with_name("web-smoke.py").resolve()))
PORTABLE = runpy.run_path(str(Path(__file__).with_name("portable-cores-smoke.py").resolve()))

ENV = "DEV"
HOST = "provenance.test"
INSTANCE = "provenance"
CORE = "asset"
STATUS = "isv.asset.status"
SERIAL = "isv.asset.serial"
HEX64_RE = IMPACT["HEX64_RE"]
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
    ],
}
ASSET_V2 = {
    "core": CORE,
    "version": 2,
    "title": "Asset",
    "fields": [
        {
            "key": "status",
            "label": "Status",
            "kind": "choice",
            "required": True,
            "options": ["New", "Spare", "Used"],
        },
        {"key": "serial", "label": "Serial", "kind": "text", "required": False},
    ],
}

ALPHA_SERIAL = "SENTINEL-ALPHA-SERIAL-7c21"
ALPHA_KEEPER = "SENTINEL-ALPHA-KEEPER-4e90"
ALPHA_NOTE = "SENTINEL-ALPHA-NOTE-1b55"
BETA_SERIAL = "SENTINEL-BETA-SERIAL-8d03"
BETA_KEEPER = "SENTINEL-BETA-KEEPER-6f18"
GAMMA_ITEM = "SENTINEL-GAMMA-ITEM-0a44"
SENTINELS = (
    ALPHA_SERIAL,
    ALPHA_KEEPER,
    ALPHA_NOTE,
    BETA_SERIAL,
    BETA_KEEPER,
    GAMMA_ITEM,
)

TOP_KEYS = (
    "ok",
    "app",
    "revision",
    "core",
    "version",
    "through",
    "field",
    "steps",
    "effective",
    "saved_state",
    "inherited_label",
)
FIELD_KEYS = ("id", "owner", "kind", "required")
STEP_KEYS = (
    "layer",
    "contribution",
    "label_override",
    "options_appended",
    "options_already_present",
    "result",
)
EFFECTIVE_KEYS = ("label", "label_layer", "kind", "required", "options")

BODIES: list[str] = []
POST_STATUS: int | None = None
UAT_NOTE = "UAT not started"


def die(msg: str, code: int = 2) -> None:
    WEB["die"](msg, code)


def login(client, key: str) -> str:
    return IMPACT["login"](client, key)


def form_of(instance, cookie: str, layer: str = "") -> dict:
    return IMPACT["form_of"](instance, cookie, layer)


def scope(user: str, app: str) -> dict[str, str]:
    return IMPACT["scope"](user, app)


def edit_layer(instance, cookie: str, app: str, layer: str, draft: dict) -> None:
    IMPACT["edit_layer"](instance, cookie, app, layer, draft)


def seed_unbound(instance, cookie: str, app: str) -> None:
    IMPACT["seed_unbound"](instance, cookie, app)


def create_row(instance, cookie: str, app: str, mapping: dict[str, Any]) -> None:
    IMPACT["create_row"](instance, cookie, app, mapping)


def encode_cell(value: Any) -> Any:
    if isinstance(value, bytes):
        return value.hex()
    return value


def dump_tables(db: Path) -> dict[str, list[tuple[Any, ...]]]:
    with sqlite3.connect(db, timeout=5) as conn:
        tables = [
            row[0]
            for row in conn.execute(
                "SELECT name FROM sqlite_master WHERE type='table' ORDER BY name"
            )
        ]
        dumped: dict[str, list[tuple[Any, ...]]] = {}
        for table in tables:
            quoted = '"' + table.replace('"', '""') + '"'
            rows = [
                tuple(encode_cell(cell) for cell in row)
                for row in conn.execute(f"SELECT * FROM {quoted}")
            ]
            dumped[table] = sorted(rows, key=lambda item: json.dumps(item, default=str))
        return dumped


def copy_db(src: Path, dest: Path) -> None:
    with sqlite3.connect(src, timeout=5) as source, sqlite3.connect(dest) as target:
        source.backup(target)


def field_by_id(form: dict, field_id: str) -> dict:
    found = next((item for item in form["fields"] if item.get("id") == field_id), None)
    assert isinstance(found, dict), f"form has no field {field_id}"
    return found


def field_by_label(form: dict, label: str) -> dict:
    found = next((item for item in form["fields"] if item.get("label") == label), None)
    assert isinstance(found, dict), f"form has no field labeled {label!r}"
    return found


def remember(text: str) -> None:
    BODIES.append(text)
    for sentinel in SENTINELS:
        assert sentinel not in text, "field-provenance response included a record sentinel"
    leaked = HEX64_RE.findall(text)
    assert not leaked, "field-provenance response included a 64-hex secret"


def error_of(response) -> str:
    remember(response.text())
    try:
        payload = response.json()
    except Exception as exc:
        raise AssertionError(f"error body was not JSON ({response.status})") from exc
    assert isinstance(payload, dict) and isinstance(payload.get("error"), str)
    return payload["error"]


def provenance_path(layer: str, field: str) -> str:
    return f"/api/field-provenance?layer={quote(layer, safe='')}&field={quote(field, safe='')}"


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


def provenance_ok(
    instance,
    cookie: str,
    user: str,
    app: str,
    layer: str,
    field: str,
    *,
    revision: int | None = None,
) -> dict:
    extra = scope(user, app)
    if revision is not None:
        extra = {**extra, "X-Formalys-Form-Revision": str(revision)}
    response = call(
        instance,
        cookie,
        provenance_path(layer, field),
        extra=extra,
    )
    assert response.status == 200, (
        f"{user}/{app} provenance {layer} {field} returned {response.status}"
    )
    payload = response.json()
    assert isinstance(payload, dict)
    return payload


def assert_shape(reply: dict, app: str, through: str) -> None:
    assert set(reply) == set(TOP_KEYS), f"top-level keys were {list(reply)}"
    assert reply["ok"] is True
    assert reply["app"] == app
    assert reply["core"] == CORE
    assert reply["through"] == through
    assert reply["saved_state"] is True
    assert set(reply["field"]) == set(FIELD_KEYS)
    assert set(reply["effective"]) == set(EFFECTIVE_KEYS)
    owner = reply["field"]["owner"]
    expected = list(LAYERS[LAYERS.index(owner) : LAYERS.index(through) + 1])
    steps = reply["steps"]
    assert [step["layer"] for step in steps] == expected, (
        f"steps for {reply['field']['id']} through {through} were "
        f"{[step['layer'] for step in steps]}"
    )
    for index, step in enumerate(steps):
        keys = set(step)
        if index == 0:
            assert keys == set(STEP_KEYS) | {"defined"}, f"owner step keys were {list(step)}"
            assert step["contribution"] == "defined"
            assert step["label_override"] is None
            assert step["options_appended"] == []
            assert step["options_already_present"] == []
            defined = step["defined"]
            assert set(defined) == {"label", "kind", "required", "options"}
            assert defined["kind"] == reply["field"]["kind"]
            assert defined["required"] == reply["field"]["required"]
        else:
            assert keys == set(STEP_KEYS), f"higher step keys were {list(step)}"
            assert step["contribution"] in {"patched", "none"}
            if step["contribution"] == "none":
                assert step["label_override"] is None
                assert step["options_appended"] == []
                assert step["options_already_present"] == []
        assert set(step["result"]) == {"label", "options"}


def assert_effective_matches_form(instance, cookie: str, layer: str, reply: dict) -> None:
    view = form_of(instance, cookie, layer)
    field = field_by_id(view, reply["field"]["id"])
    effective = reply["effective"]
    for key in ("label", "kind", "required"):
        assert effective[key] == field[key], f"{layer} {key} differed from GET /api/form"
    if field.get("kind") == "choice":
        values = [item["value"] for item in effective["options"]]
        assert values == field["options"], f"{layer} option order differed from GET /api/form"
        for item in effective["options"]:
            assert set(item) == {"value", "layer"}
            assert item["layer"] in LAYERS
    else:
        assert effective["options"] is None
        assert "options" not in field
    assert view["layers"]["owners"][field["id"]] == reply["field"]["owner"]
    assert view["revision"] == reply["revision"]
    last = reply["steps"][-1]["result"]
    assert last["label"] == field["label"]
    assert last["options"] == field.get("options")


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
    draft = form_of(instance, cookie, layer)
    field = field_by_id(draft, field_id)
    if label is not None:
        field["label"] = label
    if append is not None:
        field["options"].append(append)
    edit_layer(instance, cookie, app, layer, draft)


def add_text(instance, cookie: str, app: str, layer: str, label: str) -> str:
    IMPACT["add_overlay_field"](instance, cookie, app, layer, label)
    return field_by_label(form_of(instance, cookie, layer), label)["id"]


def relabel(instance, cookie: str, app: str, layer: str, field_id: str, label: str) -> None:
    draft = form_of(instance, cookie, layer)
    field_by_id(draft, field_id)["label"] = label
    edit_layer(instance, cookie, app, layer, draft)


def check_layers(site, cookies: dict[str, str], ids: dict[str, str]) -> None:
    cookie = cookies["alpha-designer"]
    user, app = "alpha-designer", "alpha"
    form = form_of(site, cookie)
    revision = form["revision"]

    for through in LAYERS:
        reply = provenance_ok(site, cookie, user, app, through, STATUS, revision=revision)
        assert_shape(reply, app, through)
        assert reply["field"] == {
            "id": STATUS,
            "owner": "ISV",
            "kind": "choice",
            "required": True,
        }
        assert_effective_matches_form(site, cookie, through, reply)
        dumped = json.dumps(reply)
        if through != "CUS":
            assert "Condition" not in dumped, f"{through} leaked the CUS label"
            assert "Custodian" not in dumped
        if through == "ISV":
            assert "Refurbished" not in dumped
            assert "Estado" not in dumped

    cus = provenance_ok(site, cookie, user, app, "CUS", STATUS)
    assert [step["contribution"] for step in cus["steps"]] == [
        "defined",
        "patched",
        "none",
        "patched",
    ]
    assert cus["steps"][0]["defined"]["label"] == "Status"
    assert cus["steps"][0]["defined"]["options"] == ["New", "Spare", "Used"]
    assert cus["steps"][1]["label_override"] == "Estado"
    assert cus["steps"][1]["options_appended"] == ["Refurbished"]
    assert cus["steps"][1]["options_already_present"] == []
    assert cus["steps"][2]["contribution"] == "none"
    assert cus["steps"][3]["label_override"] == "Condition"
    assert cus["steps"][3]["options_appended"] == []
    assert cus["steps"][3]["options_already_present"] == ["Used"]
    assert cus["effective"]["label"] == "Condition"
    assert cus["effective"]["label_layer"] == "CUS"
    origins = {item["value"]: item["layer"] for item in cus["effective"]["options"]}
    assert origins["New"] == "ISV"
    assert origins["Spare"] == "ISV"
    assert origins["Refurbished"] == "LOC"
    # After the core upgrade, Used is supplied by ISV; CUS still names it.
    assert origins["Used"] == "ISV"

    loc = provenance_ok(site, cookie, user, app, "LOC", STATUS)
    assert loc["effective"]["label"] == "Estado"
    assert loc["effective"]["label_layer"] == "LOC"
    assert [step["layer"] for step in loc["steps"]] == ["ISV", "LOC"]

    serial = provenance_ok(site, cookie, user, app, "CUS", SERIAL)
    assert_shape(serial, app, "CUS")
    assert serial["field"]["kind"] == "text"
    assert serial["effective"]["options"] is None
    assert serial["steps"][0]["defined"]["options"] is None
    assert_effective_matches_form(site, cookie, "CUS", serial)

    keeper = provenance_ok(site, cookie, user, app, "CUS", ids["alpha_keeper"])
    assert_shape(keeper, app, "CUS")
    assert keeper["field"]["owner"] == "DEV"
    assert [step["layer"] for step in keeper["steps"]] == ["DEV", "CUS"]
    assert keeper["steps"][0]["defined"]["options"] is None
    assert keeper["effective"]["label"] == "Custodian"
    assert keeper["effective"]["label_layer"] == "CUS"
    assert_effective_matches_form(site, cookie, "CUS", keeper)

    note = provenance_ok(site, cookie, user, app, "CUS", ids["alpha_note"])
    assert_shape(note, app, "CUS")
    assert note["field"]["owner"] == "CUS"
    assert [step["layer"] for step in note["steps"]] == ["CUS"]
    assert_effective_matches_form(site, cookie, "CUS", note)

    through_dev = provenance_ok(site, cookie, user, app, "DEV", ids["alpha_keeper"])
    assert_shape(through_dev, app, "DEV")
    assert through_dev["field"]["owner"] == "DEV"
    assert [step["layer"] for step in through_dev["steps"]] == ["DEV"]
    assert through_dev["effective"]["label"] == "Keeper"
    assert_effective_matches_form(site, cookie, "DEV", through_dev)


def check_unknown_bodies(site, cookies: dict[str, str], ids: dict[str, str]) -> None:
    cookie = cookies["alpha-designer"]
    random_id = "cus.f0000000000000000"
    cases = [
        ("DEV", ids["alpha_note"]),
        ("LOC", ids["alpha_keeper"]),
        ("ISV", ids["alpha_keeper"]),
        ("CUS", random_id),
        ("DEV", random_id),
        ("CUS", ids["beta_keeper"]),
        ("CUS", "no such field"),
        ("CUS", "isv.asset.statu"),
    ]
    bodies: list[bytes] = []
    for layer, field in cases:
        response = call(
            site,
            cookie,
            provenance_path(layer, field),
            user="alpha-designer",
            app="alpha",
        )
        assert response.status == 404, f"{layer} {field} returned {response.status}"
        assert error_of(response) == "unknown field"
        bodies.append(response.body)
    assert len(set(bodies)) == 1, "404 bodies for hidden, random and other-app fields differed"


def check_isolation(site, cookies: dict[str, str], ids: dict[str, str]) -> None:
    alpha = provenance_ok(
        site, cookies["alpha-designer"], "alpha-designer", "alpha", "CUS", STATUS
    )
    beta = provenance_ok(
        site, cookies["beta-designer"], "beta-designer", "beta", "CUS", STATUS
    )
    alpha_text = json.dumps(alpha)
    beta_text = json.dumps(beta)
    assert alpha["app"] == "alpha"
    assert beta["app"] == "beta"
    assert alpha["steps"][1]["label_override"] == "Estado"
    assert beta["steps"][1]["label_override"] == "Order status"
    assert beta["steps"][1]["options_appended"] == ["Returned"]
    for marker in ("Order status", "Returned", "Other keeper", "beta"):
        assert marker not in alpha_text, f"alpha provenance included {marker}"
    for marker in ("Estado", "Condition", "Refurbished", "Keeper", "Custodian", "Note", "alpha"):
        assert marker not in beta_text, f"beta provenance included {marker}"
    stolen = call(
        site,
        cookies["beta-designer"],
        provenance_path("CUS", ids["alpha_keeper"]),
        user="beta-designer",
        app="beta",
    )
    assert stolen.status == 404
    assert error_of(stolen) == "unknown field"


def check_denials(site, cookies: dict[str, str], ids: dict[str, str]) -> None:
    global POST_STATUS
    cookie = cookies["alpha-designer"]
    good = provenance_path("CUS", STATUS)

    missing = call(site, cookie, good)
    assert missing.status == 400, f"missing scope returned {missing.status}"
    assert error_of(missing) == "scope required"

    wrong = call(
        site,
        cookie,
        good,
        extra=scope("beta-designer", "beta"),
    )
    assert wrong.status == 412, f"wrong scope returned {wrong.status}"
    assert error_of(wrong) == "session changed"

    form = form_of(site, cookie)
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
    assert error_of(stale) == "form changed, reload to see provenance"

    member = call(
        site,
        cookies["alpha-viewer"],
        good,
        user="alpha-viewer",
        app="alpha",
    )
    assert member.status == 403, f"member provenance returned {member.status}"
    assert error_of(member) == "permission denied"

    unbound_form = form_of(site, cookies["gamma-designer"])
    unbound_id = unbound_form["fields"][0]["id"]
    unbound = call(
        site,
        cookies["gamma-designer"],
        provenance_path("CUS", unbound_id),
        user="gamma-designer",
        app="gamma",
    )
    assert unbound.status == 409, f"unbound provenance returned {unbound.status}"
    assert error_of(unbound) == "form is not layered"

    long = "x" * 201
    invalid = [
        "/api/field-provenance",
        "/api/field-provenance?",
        "/api/field-provenance?layer=CUS",
        f"/api/field-provenance?field={STATUS}",
        "/api/field-provenance?layer=CUS&field=",
        f"/api/field-provenance?layer=CUS&field={long}",
        f"/api/field-provenance?layer=cus&field={STATUS}",
        f"/api/field-provenance?layer=SYS&field={STATUS}",
        f"/api/field-provenance?layer=CUS&field={STATUS}&app=beta",
        f"/api/field-provenance?layer=CUS&layer=DEV&field={STATUS}",
        f"/api/field-provenance?layer=CUS&field={STATUS}&field={SERIAL}",
    ]
    for path in invalid:
        refused = call(site, cookie, path, user="alpha-designer", app="alpha")
        assert refused.status == 422, f"{path} returned {refused.status}"
        assert error_of(refused) == "invalid query"

    edge = call(
        site,
        cookie,
        provenance_path("CUS", "x" * 200),
        user="alpha-designer",
        app="alpha",
    )
    assert edge.status == 404, f"200-byte field returned {edge.status}"
    assert error_of(edge) == "unknown field"

    posted = call(
        site,
        cookie,
        good,
        user="alpha-designer",
        app="alpha",
        method="POST",
        body={},
    )
    POST_STATUS = posted.status
    assert posted.status == 405, f"POST /api/field-provenance returned {posted.status}"
    remember(posted.text())

    # Keep ids live so a missing CUS field cannot be confused with a grant error.
    assert ids["alpha_note"].startswith("cus.")


def check_uat(exe: str, root: Path, ca: Path, context, source_db: Path, key: str) -> None:
    global UAT_NOTE
    host = "provuat.test"
    instance = "provuat"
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
        assert form["layers"]["history"] is True, "UAT designer lacks layers.history"
        extra = scope("alpha-designer", "alpha")
        path = provenance_path("CUS", STATUS)
        before = dump_tables(db)
        response = server.client.request(
            "GET", path, cookie=cookie, origin=None, extra_headers=extra
        )
        remember(response.text())
        assert response.status == 200, f"UAT designer provenance returned {response.status}"
        payload = response.json()
        assert payload["app"] == "alpha"
        assert payload["effective"]["label"] == "Condition"
        denied = server.client.request(
            "GET", path, cookie=cookie, origin=None, extra_headers=None
        )
        remember(denied.text())
        assert denied.status == 400
        assert dump_tables(db) == before, "UAT provenance denial mutated sqlite table rows"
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
    for app in ("alpha", "beta", "gamma"):
        site.issue(f"{app}-designer", "designer", app)
    site.issue("alpha-viewer", "viewer", "alpha")

    site.start()
    try:
        cookies = {user: login(site.client, key) for user, key in site.keys.items()}
        for app in ("alpha", "beta", "gamma"):
            seed_unbound(site, cookies[f"{app}-designer"], app)

        site.publish(root, ASSET_V1)
        site.publish(root, ASSET_V2)
        site.bind("alpha", CORE, 1)
        site.bind("beta", CORE, 1)

        for app in ("alpha", "beta"):
            site.operator("layer-grant", f"{app}-designer", app, "LOC")
            site.operator("layer-grant", f"{app}-designer", app, "CUS")

        patch_choice(
            site,
            cookies["alpha-designer"],
            "alpha",
            "LOC",
            STATUS,
            label="Estado",
            append="Refurbished",
        )
        alpha_keeper = add_text(site, cookies["alpha-designer"], "alpha", "DEV", "Keeper")
        patch_choice(
            site,
            cookies["alpha-designer"],
            "alpha",
            "CUS",
            STATUS,
            label="Condition",
            append="Used",
        )
        relabel(site, cookies["alpha-designer"], "alpha", "CUS", alpha_keeper, "Custodian")
        alpha_note = add_text(site, cookies["alpha-designer"], "alpha", "CUS", "Note")

        patch_choice(
            site,
            cookies["beta-designer"],
            "beta",
            "LOC",
            STATUS,
            label="Order status",
            append="Returned",
        )
        beta_keeper = add_text(site, cookies["beta-designer"], "beta", "DEV", "Other keeper")

        site.bind("alpha", CORE, 2)
        site.bind("beta", CORE, 2)

        ids = {
            "alpha_keeper": alpha_keeper,
            "alpha_note": alpha_note,
            "beta_keeper": beta_keeper,
        }

        create_row(
            site,
            cookies["alpha-designer"],
            "alpha",
            {
                "Condition": "New",
                "Serial": ALPHA_SERIAL,
                "Custodian": ALPHA_KEEPER,
                "Note": ALPHA_NOTE,
            },
        )
        create_row(
            site,
            cookies["beta-designer"],
            "beta",
            {
                "Order status": "Spare",
                "Serial": BETA_SERIAL,
                "Other keeper": BETA_KEEPER,
            },
        )
        create_row(
            site,
            cookies["gamma-designer"],
            "gamma",
            {"Item": GAMMA_ITEM},
        )

        assert form_of(site, cookies["alpha-designer"])["layers"]["history"] is True
        assert form_of(site, cookies["alpha-viewer"])["layers"]["history"] is False
        before = dump_tables(site.db)
        check_layers(site, cookies, ids)
        check_unknown_bodies(site, cookies, ids)
        check_isolation(site, cookies, ids)
        check_denials(site, cookies, ids)
        after = dump_tables(site.db)
        assert after == before, "field-provenance calls mutated sqlite table rows"

        check_uat(exe, root, ca, context, site.db, site.keys["alpha-designer"])

        joined = "\n".join(BODIES)
        for sentinel in SENTINELS:
            assert sentinel not in joined, "a field-provenance body leaked a sentinel"
        assert not HEX64_RE.search(joined), "a field-provenance body leaked a 64-hex secret"
    finally:
        site.stop()
        for leftover in root.glob("*.db"):
            leftover.unlink(missing_ok=True)
        shutil.rmtree(tls, ignore_errors=True)


def main() -> None:
    if not __debug__:
        raise SystemExit("provenance-smoke: run without -O; its checks are assert statements")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "executable",
        nargs="?",
        type=lambda path: str(Path(path).resolve()),
        help="formalys-web binary for the combined 0.22 build",
    )
    args = parser.parse_args()
    if not args.executable:
        parser.error("executable is required")
    with tempfile.TemporaryDirectory(prefix="formalys-provenance-") as work:
        run(args.executable, Path(work))
    post = POST_STATUS if POST_STATUS is not None else "unreported"
    print(
        "PASS provenance: layers through L, effective form parity, isolation, "
        f"scope 400/412, member 403, unbound 409, invalid 422, POST {post}, "
        f"read-only rows, redaction, {UAT_NOTE}"
    )


if __name__ == "__main__":
    try:
        main()
    except AssertionError as error:
        die(str(error) or "assertion failed", 1)
