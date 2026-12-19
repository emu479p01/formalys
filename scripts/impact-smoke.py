#!/usr/bin/env python3
"""Synthetic loopback HTTPS checks for the 0.20 designer core-change assessment.

Reuses scripts/web-smoke.py, scripts/field-ids-smoke.py and
scripts/portable-cores-smoke.py via runpy. Real loopback HTTPS, operator CLI
subprocesses, temporary directory outside the repo. Synthetic data only.
Never logs credentials or tokens.

POST /api/core-review {"version":n} must match operator
core-change-preview APP CORE n: safe impact JSON, blocked first-message
parity, layer conflicts without impact, read-only storage, isolation and
redaction.
"""

from __future__ import annotations

import argparse
import json
import re
import runpy
import sqlite3
import tempfile
from pathlib import Path
from typing import Any

WEB = runpy.run_path(str(Path(__file__).with_name("web-smoke.py").resolve()))
IDS = runpy.run_path(str(Path(__file__).with_name("field-ids-smoke.py").resolve()))
PORTABLE = runpy.run_path(str(Path(__file__).with_name("portable-cores-smoke.py").resolve()))

ENV = "DEV"
HOST = "impact.test"
INSTANCE = "impact"
CORE = "asset"
HEX64_RE = re.compile(r"\b[0-9a-f]{64}\b")

ASSET_V1 = {
    "core": CORE,
    "version": 1,
    "title": "Asset",
    "fields": [
        {"key": "serial", "label": "Serial", "kind": "text", "required": False},
        {
            "key": "state",
            "label": "State",
            "kind": "choice",
            "required": False,
            "options": ["New", "Used"],
        },
    ],
}
ASSET_V2 = {
    "core": CORE,
    "version": 2,
    "title": "Asset",
    "fields": [
        {"key": "serial", "label": "Serial", "kind": "text", "required": False},
        {
            "key": "state",
            "label": "State",
            "kind": "choice",
            "required": False,
            "options": ["New", "Used", "Retired"],
        },
        {"key": "bought", "label": "Bought", "kind": "date", "required": False},
    ],
}
ASSET_V3 = {
    "core": CORE,
    "version": 3,
    "title": "Asset",
    "fields": [
        {"key": "serial", "label": "Serial", "kind": "text", "required": False},
        {
            "key": "state",
            "label": "State",
            "kind": "choice",
            "required": False,
            "options": ["New", "Used", "Retired"],
        },
        {"key": "bought", "label": "Bought", "kind": "date", "required": False},
        {"key": "owner", "label": "Owner", "kind": "text", "required": False},
    ],
}

# Distinctive sentinels stored in records and saved-view names. They must never
# appear in a core-review response body.
ALPHA_RECORD = "SENTINEL-ALPHA-RECORD-VALUE-9f3a"
ALPHA_VIEW = "SENTINEL-ALPHA-VIEW-NAME-7c2b"
ALPHA_OPTION_VIEW = "SENTINEL-ALPHA-OPTION-VIEW-2e11"
BETA_RECORD = "SENTINEL-BETA-RECORD-VALUE-1d8e"
BETA_VIEW = "SENTINEL-BETA-VIEW-NAME-4a91"
BETA_SERIAL = "SENTINEL-BETA-SERIAL-6b70"
SENTINELS = (
    ALPHA_RECORD,
    ALPHA_VIEW,
    ALPHA_OPTION_VIEW,
    BETA_RECORD,
    BETA_VIEW,
    BETA_SERIAL,
)

REVIEW_BODIES: list[str] = []
SEEN_TOKENS: list[str] = []


def die(msg: str, code: int = 2) -> None:
    WEB["die"](msg, code)


def login(client, key: str) -> str:
    return PORTABLE["login"](client, key)


def read(client, path: str, cookie: str) -> dict:
    return PORTABLE["read"](client, path, cookie)


def scope(user: str, app: str) -> dict[str, str]:
    return PORTABLE["scope"](user, app)


def form_of(instance, cookie: str, layer: str = "") -> dict:
    return PORTABLE["form_of"](instance, cookie, layer)


def edit_layer(instance, cookie: str, app: str, layer: str, draft: dict, status: int = 200) -> None:
    PORTABLE["edit_layer"](instance, cookie, app, layer, draft, status)


def field_index(form: dict, label: str) -> int:
    for index, field in enumerate(form["fields"]):
        if field.get("label") == label:
            return index
    raise AssertionError(f"form has no field labeled {label!r}")


def values_for(form: dict, mapping: dict[str, Any]) -> list[Any]:
    values = []
    for field in form["fields"]:
        if field["label"] in mapping:
            values.append(mapping[field["label"]])
        elif field.get("required"):
            values.append(f"{form['app']} row")
        else:
            values.append(None)
    return values


def create_row(instance, cookie: str, app: str, mapping: dict[str, Any]) -> None:
    form = form_of(instance, cookie)
    failures: list[str] = []
    IDS["create_row"](
        instance.client,
        cookie,
        f"{app}-designer",
        app,
        form["revision"],
        values_for(form, mapping),
        failures,
        app,
    )
    assert not failures, failures


def create_view(
    instance,
    cookie: str,
    app: str,
    name: str,
    *,
    sort_label: str | None = None,
    filter_label: str | None = None,
    filter_value: str | None = None,
) -> None:
    form = form_of(instance, cookie)
    sort_by: Any = "id"
    if sort_label is not None:
        sort_by = field_index(form, sort_label)
    filt = None
    if filter_label is not None:
        filt = {"field": field_index(form, filter_label), "value": filter_value}
    response = instance.client.request(
        "POST",
        "/api/views",
        body={
            "op": "create",
            "name": name,
            "q": "",
            "sort": {"by": sort_by, "dir": "asc"},
            "filter": filt,
        },
        cookie=cookie,
        extra_headers=scope(f"{app}-designer", app),
    )
    assert response.status == 200, f"{app} saved view create returned {response.status}"


def remember_review(response) -> str:
    body = response.body.decode("utf-8", "replace")
    REVIEW_BODIES.append(body)
    for sentinel in SENTINELS:
        assert sentinel not in body, "core-review response included a record or view sentinel"
    assert '"token"' not in body, "core-review response included a token key"
    leaked = HEX64_RE.findall(body)
    assert not leaked, "core-review response included a 64-hex secret"
    for token in SEEN_TOKENS:
        assert token not in body, "core-review response included a change-preview token"
    return body


def review_raw(instance, cookie: str | None, user: str | None, app: str | None, body: dict, extra=None):
    headers = extra
    if headers is None and user and app:
        headers = scope(user, app)
    response = instance.client.request(
        "POST",
        "/api/core-review",
        cookie=cookie,
        body=body,
        extra_headers=headers,
        origin=instance.origin if cookie is None else ...,
    )
    remember_review(response)
    return response


def review_ok(instance, cookie: str, user: str, app: str, body: dict) -> dict:
    response = review_raw(instance, cookie, user, app, body)
    assert response.status == 200, f"{user}/{app} core-review {body} returned {response.status}"
    payload = response.json()
    assert isinstance(payload, dict)
    return payload


def cli_error(result) -> str:
    # The operator prints Error text on stderr. Layer clashes also emit a
    # pre-existing diagnostic line (`reason: detail`) before that refusal.
    lines = [line.strip() for line in (result.stderr or "").splitlines() if line.strip()]
    return lines[-1] if lines else ""


def remember_token(preview: dict) -> None:
    token = preview.get("token")
    assert isinstance(token, str) and token, "core-change-preview did not issue a token"
    SEEN_TOKENS.append(token)


def db_counts(db: Path) -> dict[str, Any]:
    queries = {
        "events": "SELECT COUNT(*) FROM events",
        "change_previews": "SELECT COUNT(*) FROM change_previews",
        "bindings": "SELECT COUNT(*) FROM bindings",
        "forms": "SELECT COUNT(*) FROM forms",
        "form_history": "SELECT COUNT(*) FROM form_history",
        "records": "SELECT COUNT(*) FROM records",
        "saved_views": "SELECT COUNT(*) FROM saved_views",
    }
    with sqlite3.connect(db, timeout=5) as conn:
        present = {
            row[0]
            for row in conn.execute("SELECT name FROM sqlite_master WHERE type='table'")
        }
        for table in (
            "events",
            "change_previews",
            "bindings",
            "forms",
            "form_history",
            "records",
            "saved_views",
        ):
            assert table in present, f"missing table {table}"
        out: dict[str, Any] = {name: conn.execute(sql).fetchone()[0] for name, sql in queries.items()}
        out["revisions"] = conn.execute(
            "SELECT app, json_extract(body,'$.revision') FROM forms ORDER BY app"
        ).fetchall()
        out["binding_rows"] = conn.execute(
            "SELECT app, core, version FROM bindings ORDER BY app"
        ).fetchall()
        return out


def app_binding(db: Path, app: str) -> tuple[Any, ...]:
    with sqlite3.connect(db, timeout=5) as conn:
        row = conn.execute(
            "SELECT core, version FROM bindings WHERE app=?", (app,)
        ).fetchone()
        form = conn.execute("SELECT body FROM forms WHERE app=?", (app,)).fetchone()
    assert row is not None and form is not None, f"{app} binding or form missing"
    revision = json.loads(form[0])["revision"]
    return (row[0], row[1], revision)


def assert_layers(assessment: dict) -> None:
    layers = assessment.get("layers")
    assert isinstance(layers, list) and [item.get("layer") for item in layers] == [
        "LOC",
        "DEV",
        "CUS",
    ], "assessment layers are not LOC, DEV, CUS"


def assert_safe_catalog(payload: dict, current: int) -> None:
    assert payload.get("core") == CORE
    assert payload.get("current_version") == current
    assert payload.get("versions") == [1, 2, 3]


def seed_unbound(instance, cookie: str, app: str) -> None:
    form = read(instance.client, "/api/form", cookie)
    changed = instance.client.request(
        "POST",
        "/api/form",
        body=WEB["form_payload"](form["revision"], app, form["fields"]),
        cookie=cookie,
        extra_headers=scope(f"{app}-designer", app),
    )
    assert changed.status == 200, f"{app} fixture form save failed"


def add_overlay_field(instance, cookie: str, app: str, layer: str, label: str) -> None:
    draft = form_of(instance, cookie, layer)
    draft["fields"].append({"label": label, "kind": "text", "required": False})
    edit_layer(instance, cookie, app, layer, draft)


def drop_overlay_field(instance, cookie: str, app: str, layer: str, label: str) -> None:
    draft = form_of(instance, cookie, layer)
    draft["fields"] = [field for field in draft["fields"] if field.get("label") != label]
    edit_layer(instance, cookie, app, layer, draft)


def check_denials(instance, cookies: dict[str, str]) -> None:
    reader = review_raw(
        instance, cookies["alpha-viewer"], "alpha-viewer", "alpha", {"version": 2}
    )
    assert reader.status == 403, f"viewer core-review returned {reader.status}"
    admin = review_raw(
        instance, cookies["alpha-admin"], "alpha-admin", "alpha", {"version": 2}
    )
    assert admin.status == 403, f"app-admin core-review returned {admin.status}"
    anonymous = review_raw(instance, None, None, None, {"version": 2}, extra=scope("alpha-designer", "alpha"))
    assert anonymous.status == 401, f"anonymous core-review returned {anonymous.status}"
    unknown = review_raw(
        instance, cookies["alpha-designer"], "alpha-designer", "alpha", {"version": 9}
    )
    assert unknown.status == 404, f"unknown version core-review returned {unknown.status}"
    mismatch = review_raw(
        instance,
        cookies["beta-designer"],
        "alpha-designer",
        "alpha",
        {"version": 2},
        extra=scope("alpha-designer", "alpha"),
    )
    assert mismatch.status == 412, f"scope mismatch core-review returned {mismatch.status}"
    other = review_ok(instance, cookies["beta-designer"], "beta-designer", "beta", {"version": 2})
    dumped = json.dumps(other)
    assert "alpha" not in dumped, "beta designer review included alpha"
    assert other.get("core") == CORE


def run(exe: str, root: Path) -> None:
    tls = root / "tls"
    tls.mkdir()
    ca = WEB["write_ca"](tls)
    context = WEB["ssl_context"](ca)
    site = PORTABLE["Instance"](exe, root, INSTANCE, HOST, ca, context)
    site.init()
    for app in ("alpha", "beta", "clash"):
        site.issue(f"{app}-designer", "designer", app)
    site.issue("alpha-viewer", "viewer", "alpha")
    site.issue("alpha-admin", "app-admin", "alpha")

    site.start()
    try:
        cookies = {user: login(site.client, key) for user, key in site.keys.items()}
        for app in ("alpha", "beta", "clash"):
            seed_unbound(site, cookies[f"{app}-designer"], app)

        site.publish(root, ASSET_V1)
        site.publish(root, ASSET_V2)
        site.publish(root, ASSET_V3)
        for app in ("alpha", "beta", "clash"):
            site.bind(app, CORE, 1)
            assert form_of(site, cookies[f"{app}-designer"])["layers"]["version"] == 1

        site.operator("layer-grant", "alpha-designer", "alpha", "LOC")
        add_overlay_field(site, cookies["alpha-designer"], "alpha", "LOC", "Local note")
        add_overlay_field(site, cookies["alpha-designer"], "alpha", "DEV", "Designer note")
        add_overlay_field(site, cookies["clash-designer"], "clash", "DEV", "Bought")

        create_row(
            site,
            cookies["beta-designer"],
            "beta",
            {"Item": BETA_RECORD, "Serial": BETA_SERIAL, "State": "Used"},
        )
        create_view(site, cookies["beta-designer"], "beta", BETA_VIEW, sort_label="Item")

        # 8. Denials unchanged.
        check_denials(site, cookies)

        # 7. Read only: reviews write nothing.
        before_reviews = db_counts(site.db)
        review_ok(site, cookies["alpha-designer"], "alpha-designer", "alpha", {})
        review_ok(site, cookies["alpha-designer"], "alpha-designer", "alpha", {"version": 1})
        review_ok(site, cookies["alpha-designer"], "alpha-designer", "alpha", {"version": 2})
        review_ok(site, cookies["alpha-designer"], "alpha-designer", "alpha", {"version": 3})
        review_raw(site, cookies["alpha-designer"], "alpha-designer", "alpha", {"version": 9})
        review_raw(site, cookies["alpha-viewer"], "alpha-viewer", "alpha", {})
        after_reviews = db_counts(site.db)
        assert after_reviews == before_reviews, "core-review mutated the database"

        # 1. Safe upgrade: designer impact equals CLI preview impact.
        safe = review_ok(site, cookies["alpha-designer"], "alpha-designer", "alpha", {"version": 2})
        assert_safe_catalog(safe, 1)
        assessment = safe["assessment"]
        assert assessment["direction"] == "upgrade"
        assert assessment["outcome"] == "safe"
        assert assessment["from_version"] == 1
        assert assessment["blockers"] == []
        assert_layers(assessment)
        assert "impact" in safe, "safe upgrade omitted impact"
        preview = site.change_preview("alpha", CORE, 2)
        remember_token(preview)
        assert safe["impact"] == preview["impact"], "safe upgrade impact differed from CLI preview"
        # Leave that token unused; a later preview replaces it.

        # 3. Layer conflict: DEV label collides with the field v2 adds.
        before_clash = db_counts(site.db)
        clash = review_ok(site, cookies["clash-designer"], "clash-designer", "clash", {"version": 2})
        assert db_counts(site.db) == before_clash, "layer-conflict review mutated the database"
        clash_assessment = clash["assessment"]
        assert clash_assessment["outcome"] == "blocked"
        assert clash_assessment["direction"] == "upgrade"
        blockers = clash_assessment["blockers"]
        assert len(blockers) == 1
        assert blockers[0]["code"] == "layer_conflict"
        assert blockers[0]["layer"] == "DEV"
        assert blockers[0]["message"] == "label collision between layers"
        assert blockers[0].get("label") == "Bought"
        assert "impact" not in clash, "layer conflict included impact"
        assert_layers(clash_assessment)
        dev_layer = next(item for item in clash_assessment["layers"] if item["layer"] == "DEV")
        assert dev_layer["conflict"] is True
        refused = site.change_preview("clash", CORE, 2, success=False)
        assert cli_error(refused) == blockers[0]["message"], (
            "CLI layer-conflict refusal differed from blockers[0].message"
        )
        drop_overlay_field(site, cookies["clash-designer"], "clash", "DEV", "Bought")

        # Isolation snapshot of beta before alpha review and apply.
        beta_before = app_binding(site.db, "beta")
        beta_form_before = form_of(site, cookies["beta-designer"])

        # 4. Apply a safe change, re-review, then roll back (regression).
        stale = site.change_preview("alpha", CORE, 2)
        remember_token(stale)
        fresh = site.change_preview("alpha", CORE, 2)
        remember_token(fresh)
        site.change_apply(stale["token"], success=False)
        site.change_apply(fresh["token"])
        assert form_of(site, cookies["alpha-designer"])["layers"]["version"] == 2
        after_upgrade = review_ok(
            site, cookies["alpha-designer"], "alpha-designer", "alpha", {"version": 2}
        )
        assert after_upgrade["current_version"] == 2
        assert after_upgrade["assessment"]["direction"] == "unchanged"
        assert after_upgrade["assessment"]["outcome"] == "unchanged"
        assert app_binding(site.db, "beta") == beta_before, "alpha apply changed beta's binding"
        assert (
            form_of(site, cookies["beta-designer"])["revision"] == beta_form_before["revision"]
        ), "alpha apply changed beta's form"
        rollback_safe = review_ok(
            site, cookies["alpha-designer"], "alpha-designer", "alpha", {"version": 1}
        )
        assert rollback_safe["assessment"]["direction"] == "rollback"
        assert rollback_safe["assessment"]["outcome"] == "safe"
        rollback_preview = site.change_preview("alpha", CORE, 1)
        remember_token(rollback_preview)
        assert rollback_safe["impact"] == rollback_preview["impact"]
        site.change_apply(rollback_preview["token"])
        rolled = review_ok(site, cookies["alpha-designer"], "alpha-designer", "alpha", {})
        assert rolled["current_version"] == 1
        again = review_ok(site, cookies["alpha-designer"], "alpha-designer", "alpha", {"version": 2})
        assert again["assessment"]["direction"] == "upgrade"
        assert again["assessment"]["outcome"] == "safe"
        site.change_apply(site.change_preview("alpha", CORE, 2)["token"])
        assert form_of(site, cookies["alpha-designer"])["layers"]["version"] == 2

        # 2. Blocked rollback: values and views on a v2-only field, plus removed option.
        create_row(
            site,
            cookies["alpha-designer"],
            "alpha",
            {
                "Item": ALPHA_RECORD,
                "Serial": "SN-ALPHA",
                "State": "Retired",
                "Bought": "2026-12-19",
            },
        )
        create_row(
            site,
            cookies["alpha-designer"],
            "alpha",
            {"Item": "plain-alpha", "Serial": "SN-TWO", "State": "New", "Bought": "2026-12-18"},
        )
        create_view(
            site,
            cookies["alpha-designer"],
            "alpha",
            ALPHA_VIEW,
            sort_label="Bought",
        )
        create_view(
            site,
            cookies["alpha-designer"],
            "alpha",
            ALPHA_OPTION_VIEW,
            filter_label="State",
            filter_value="Retired",
        )
        # Beta holds more of the same v2-only data; alpha counts must ignore it.
        site.change_apply(site.change_preview("beta", CORE, 2)["token"])
        for day in ("2026-01-01", "2026-01-02", "2026-01-03"):
            create_row(
                site,
                cookies["beta-designer"],
                "beta",
                {
                    "Item": BETA_RECORD,
                    "Serial": BETA_SERIAL,
                    "State": "Retired",
                    "Bought": day,
                },
            )
        create_view(site, cookies["beta-designer"], "beta", "beta-bought-view", sort_label="Bought")
        create_view(
            site,
            cookies["beta-designer"],
            "beta",
            "beta-retired-view",
            filter_label="State",
            filter_value="Retired",
        )
        beta_mid = app_binding(site.db, "beta")

        before_blocked = db_counts(site.db)
        blocked = review_ok(
            site, cookies["alpha-designer"], "alpha-designer", "alpha", {"version": 1}
        )
        assert db_counts(site.db) == before_blocked, "blocked review mutated the database"
        blocked_assessment = blocked["assessment"]
        assert blocked_assessment["direction"] == "rollback"
        assert blocked_assessment["outcome"] == "blocked"
        found = blocked_assessment["blockers"]
        codes = [item["code"] for item in found]
        assert codes == [
            "removed_option_stored",
            "removed_option_in_view",
            "removed_field_has_values",
            "removed_field_in_view",
        ], f"blocked rollback codes were {codes}"
        by_code = {item["code"]: item for item in found}
        assert by_code["removed_option_stored"]["records"] == 1
        assert by_code["removed_option_stored"]["option"] == "Retired"
        assert by_code["removed_option_in_view"]["views"] == 1
        assert by_code["removed_field_has_values"]["records"] == 2
        assert by_code["removed_field_has_values"]["field"] == "isv.asset.bought"
        assert by_code["removed_field_in_view"]["views"] == 1
        assert "impact" in blocked, "stranding block omitted impact"
        refused_rollback = site.change_preview("alpha", CORE, 1, success=False)
        assert cli_error(refused_rollback) == found[0]["message"], (
            "CLI blocked rollback refusal differed from blockers[0].message"
        )

        # 5. Multi-app isolation after alpha review (and later apply of clash).
        beta_review = review_ok(
            site, cookies["beta-designer"], "beta-designer", "beta", {"version": 1}
        )
        beta_blockers = {item["code"]: item for item in beta_review["assessment"]["blockers"]}
        assert beta_blockers["removed_field_has_values"]["records"] == 3
        assert app_binding(site.db, "beta") == beta_mid
        check_denials(site, cookies)
        site.change_apply(site.change_preview("clash", CORE, 2)["token"])
        assert app_binding(site.db, "beta")[0:2] == beta_mid[0:2]
        assert form_of(site, cookies["beta-designer"])["revision"] == beta_mid[2]
        assert form_of(site, cookies["alpha-designer"])["layers"]["version"] == 2

        # 6. Redaction across every collected core-review body.
        joined = "\n".join(REVIEW_BODIES)
        for sentinel in SENTINELS:
            assert sentinel not in joined, "a core-review body leaked a sentinel"
        for token in SEEN_TOKENS:
            assert token not in joined, "a core-review body leaked a preview token"
        assert "2026-12-19" not in joined
        assert "2026-12-18" not in joined
        assert "2026-01-01" not in joined
    finally:
        site.stop()


def main() -> None:
    if not __debug__:
        raise SystemExit("impact-smoke: run without -O; its checks are assert statements")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "executable",
        nargs="?",
        type=lambda path: str(Path(path).resolve()),
        help="formalys-web binary for the combined 0.20 build",
    )
    args = parser.parse_args()
    if not args.executable:
        parser.error("executable is required")
    with tempfile.TemporaryDirectory(prefix="formalys-impact-") as work:
        run(args.executable, Path(work))
    print(
        "PASS impact: safe CLI parity, blocked rollback, layer conflict, "
        "apply/re-review, isolation, redaction, read-only, denials"
    )


if __name__ == "__main__":
    try:
        main()
    except AssertionError as error:
        die(str(error) or "assertion failed", 1)
