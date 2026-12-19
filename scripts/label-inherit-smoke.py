#!/usr/bin/env python3
"""Synthetic loopback HTTPS checks for the 0.23 designer inherit-labels save.

Reuses scripts/provenance-smoke.py helpers (and, through them,
scripts/impact-smoke.py, scripts/web-smoke.py, scripts/field-ids-smoke.py
and scripts/portable-cores-smoke.py) via runpy. Real loopback HTTPS,
operator CLI subprocesses, temporary directory outside the repo.
Synthetic data only. Never logs credentials or tokens.

GET /api/field-provenance?layer=DEV must report inherited_label from layers
strictly below DEV, hide CUS and other-app fields as unknown, and
POST /api/form?layer=DEV with inherit_labels must clear a DEV label
override (including a redundant one), keep options, other patches, CUS,
field IDs and records, propagate later LOC and ISV label changes, and
refuse stale, colliding, unknown, own-layer, mismatched, unbound and
read-only saves without leaking record values.
"""

from __future__ import annotations

import argparse
import json
import os
import runpy
import shutil
import sqlite3
import tempfile
from pathlib import Path
from typing import Any
from urllib.parse import quote

PROV = runpy.run_path(str(Path(__file__).with_name("provenance-smoke.py").resolve()))
IMPACT = PROV["IMPACT"]
WEB = PROV["WEB"]
PORTABLE = PROV["PORTABLE"]
IDS = runpy.run_path(str(Path(__file__).with_name("field-ids-smoke.py").resolve()))

ENV = "DEV"
HOST = "inherit.test"
INSTANCE = "inherit"
CORE = "asset"
STATUS = "isv.asset.status"
SERIAL = "isv.asset.serial"
HEX64_RE = IMPACT["HEX64_RE"]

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
        {"key": "serial", "label": "Serial number", "kind": "text", "required": False},
    ],
}

ALPHA_SERIAL = "SENTINEL-ALPHA-SERIAL-9a11"
ALPHA_KEEPER = "SENTINEL-ALPHA-KEEPER-2c70"
ALPHA_NOTE = "SENTINEL-ALPHA-NOTE-5d38"
BETA_SERIAL = "SENTINEL-BETA-SERIAL-1e64"
BETA_KEEPER = "SENTINEL-BETA-KEEPER-8b29"
GAMMA_ITEM = "SENTINEL-GAMMA-ITEM-4f07"
SENTINELS = (
    ALPHA_SERIAL,
    ALPHA_KEEPER,
    ALPHA_NOTE,
    BETA_SERIAL,
    BETA_KEEPER,
    GAMMA_ITEM,
)

BODIES: list[str] = []
UAT_NOTE = "UAT not started"


def die(msg: str, code: int = 2) -> None:
    WEB["die"](msg, code)


def login(client, key: str) -> str:
    return PROV["login"](client, key)


def form_of(instance, cookie: str, layer: str = "") -> dict:
    return PROV["form_of"](instance, cookie, layer)


def scope(user: str, app: str) -> dict[str, str]:
    return PROV["scope"](user, app)


def edit_layer(instance, cookie: str, app: str, layer: str, draft: dict) -> None:
    PROV["edit_layer"](instance, cookie, app, layer, draft)


def seed_unbound(instance, cookie: str, app: str) -> None:
    PROV["seed_unbound"](instance, cookie, app)


def create_row(instance, cookie: str, app: str, mapping: dict[str, Any]) -> None:
    PROV["create_row"](instance, cookie, app, mapping)


def field_by_id(form: dict, field_id: str) -> dict:
    return PROV["field_by_id"](form, field_id)


def field_by_label(form: dict, label: str) -> dict:
    return PROV["field_by_label"](form, label)


def copy_db(src: Path, dest: Path) -> None:
    PROV["copy_db"](src, dest)


def remember(text: str) -> None:
    BODIES.append(text)
    for sentinel in SENTINELS:
        assert sentinel not in text, "label-inherit response included a record sentinel"
    leaked = HEX64_RE.findall(text)
    assert not leaked, "label-inherit response included a 64-hex secret"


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
) -> dict:
    response = call(
        instance,
        cookie,
        provenance_path(layer, field),
        user=user,
        app=app,
    )
    assert response.status == 200, (
        f"{user}/{app} provenance {layer} {field} returned {response.status}"
    )
    payload = response.json()
    assert isinstance(payload, dict)
    return payload


def overlay_of(db: Path, app: str, layer: str) -> dict:
    with sqlite3.connect(db, timeout=5) as conn:
        row = conn.execute(
            "SELECT body FROM overlays WHERE app=? AND layer=?",
            (app, layer),
        ).fetchone()
    assert row is not None, f"missing {app} {layer} overlay"
    payload = json.loads(row[0])
    assert isinstance(payload, dict)
    return payload


def records_of(instance, cookie: str) -> list[tuple[Any, Any, Any]]:
    return IDS["record_snapshot"](IDS["all_records"](instance.client, cookie))


def audit_events(instance, cookie: str) -> list[dict]:
    response = call(instance, cookie, "/api/audit")
    assert response.status == 200, f"GET /api/audit returned {response.status}"
    payload = response.json()
    events = payload.get("events") if isinstance(payload, dict) else None
    assert isinstance(events, list)
    return [event for event in events if isinstance(event, dict)]


def last_layer_save(instance, cookie: str) -> dict:
    found = next(
        (event for event in audit_events(instance, cookie) if event.get("action") == "layer.save"),
        None,
    )
    assert isinstance(found, dict), "audit missing layer.save"
    return found


def assert_audit_clean(instance, cookie: str) -> None:
    blob = json.dumps(audit_events(instance, cookie))
    for sentinel in SENTINELS:
        assert sentinel not in blob, "audit leaked a record sentinel"
    assert not HEX64_RE.search(blob), "audit leaked a 64-hex secret"


def layer_payload(draft: dict, inherit: list[str] | None = None) -> dict:
    body = WEB["form_payload"](draft["revision"], draft["title"], draft["fields"])
    if inherit is not None:
        body["inherit_labels"] = inherit
    return body


def post_layer(
    instance,
    cookie: str,
    user: str,
    app: str,
    layer: str,
    draft: dict,
    inherit: list[str] | None = None,
    *,
    revision: int | None = None,
):
    body = layer_payload(draft, inherit)
    if revision is not None:
        body["revision"] = revision
    return call(
        instance,
        cookie,
        f"/api/form?layer={quote(layer, safe='')}",
        user=user,
        app=app,
        method="POST",
        body=body,
    )


def save_inherit(
    instance,
    cookie: str,
    user: str,
    app: str,
    layer: str,
    draft: dict,
    inherit: list[str],
) -> dict:
    response = post_layer(instance, cookie, user, app, layer, draft, inherit)
    assert response.status == 200, (
        f"{user}/{app} inherit save {layer} returned {response.status}: {error_of(response)}"
    )
    payload = response.json()
    assert isinstance(payload, dict)
    return payload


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
    PROV["patch_choice"](
        instance, cookie, app, layer, field_id, label=label, append=append
    )


def add_text(instance, cookie: str, app: str, layer: str, label: str) -> str:
    return PROV["add_text"](instance, cookie, app, layer, label)


def relabel(instance, cookie: str, app: str, layer: str, field_id: str, label: str) -> None:
    PROV["relabel"](instance, cookie, app, layer, field_id, label)


def field_ids(form: dict) -> list[str]:
    return [field["id"] for field in form["fields"]]


def check_provenance(site, cookies: dict[str, str], ids: dict[str, str]) -> None:
    cookie = cookies["alpha-designer"]
    status = provenance_ok(site, cookie, "alpha-designer", "alpha", "DEV", STATUS)
    assert status["inherited_label"] == {"label": "Estado", "layer": "LOC"}
    assert status["field"]["owner"] == "ISV"
    assert status["steps"][-1]["layer"] == "DEV"
    assert status["steps"][-1]["label_override"] == "Asset tag"
    assert status["effective"]["label"] == "Asset tag"
    dumped = json.dumps(status)
    assert "Condition" not in dumped, "DEV provenance leaked the CUS Status label"
    assert "Custodian" not in dumped
    assert "Note" not in dumped

    serial = provenance_ok(site, cookie, "alpha-designer", "alpha", "DEV", SERIAL)
    assert serial["inherited_label"] == {"label": "Serial", "layer": "ISV"}
    assert serial["steps"][-1]["label_override"] == "Asset serial"

    keeper = provenance_ok(
        site, cookie, "alpha-designer", "alpha", "DEV", ids["alpha_keeper"]
    )
    assert keeper["field"]["owner"] == "DEV"
    assert keeper["inherited_label"] is None
    assert keeper["effective"]["label"] == "Keeper"

    bodies: list[bytes] = []
    for field in (ids["alpha_note"], "cus.f0000000000000000", ids["beta_keeper"], "no such field"):
        response = call(
            site,
            cookie,
            provenance_path("DEV", field),
            user="alpha-designer",
            app="alpha",
        )
        assert response.status == 404, f"DEV {field} returned {response.status}"
        assert error_of(response) == "unknown field"
        bodies.append(response.body)
    assert len(set(bodies)) == 1, "404 bodies for CUS, unknown and other-app fields differed"

    stolen = call(
        site,
        cookies["beta-designer"],
        provenance_path("DEV", ids["alpha_keeper"]),
        user="beta-designer",
        app="beta",
    )
    assert stolen.status == 404
    assert error_of(stolen) == "unknown field"


def audit_events(site, cookie: str) -> list[dict]:
    reply = site.client.request("GET", "/api/audit", cookie=cookie, origin=None)
    assert reply.status == 200, f"GET /api/audit returned {reply.status}"
    events = reply.json().get("events") or []
    assert isinstance(events, list)
    return events


def assert_fresh_denied_audit(
    before: list[dict],
    after: list[dict],
    *,
    user: str,
    layer: str,
    revision: int,
) -> None:
    assert len(after) == len(before) + 1, (
        f"expected 1 fresh audit row, got {len(after) - len(before)}"
    )
    event = after[0]
    assert event.get("action") == "layer.save", f"unexpected action {event}"
    assert event.get("ok") is False, f"expected denied audit row, got {event}"
    assert event.get("user") == user, f"unexpected user {event}"
    assert event.get("target") == layer, f"unexpected target {event}"
    assert event.get("revision") == revision, f"unexpected revision {event}"


def check_validation(site, cookies: dict[str, str], ids: dict[str, str]) -> None:
    cookie = cookies["alpha-designer"]
    before = overlay_of(site.db, "alpha", "DEV")
    records = records_of(site, cookie)
    draft = form_of(site, cookie, "DEV")
    cur_rev = int(draft["revision"])
    field_by_id(draft, STATUS)["label"] = "Estado"

    hidden_bodies: list[bytes] = []
    for field in ("no-such-field", ids["beta_keeper"], ids["alpha_note"]):
        ev_before = audit_events(site, cookie)
        refused = post_layer(
            site, cookie, "alpha-designer", "alpha", "DEV", draft, [field]
        )
        assert refused.status == 422, f"inherit {field} returned {refused.status}"
        assert error_of(refused) == "unknown or duplicate field id"
        hidden_bodies.append(refused.body)
        assert_fresh_denied_audit(
            ev_before,
            audit_events(site, cookie),
            user="alpha-designer",
            layer="DEV",
            revision=cur_rev,
        )
    assert len(set(hidden_bodies)) == 1, "hidden-layer inherit refusals were distinguishable"

    ev_before = audit_events(site, cookie)
    own = post_layer(
        site,
        cookie,
        "alpha-designer",
        "alpha",
        "DEV",
        draft,
        [ids["alpha_keeper"]],
    )
    assert own.status == 422, f"own-layer inherit returned {own.status}"
    assert error_of(own) == "only lower-layer fields can inherit labels"
    assert_fresh_denied_audit(
        ev_before,
        audit_events(site, cookie),
        user="alpha-designer",
        layer="DEV",
        revision=cur_rev,
    )

    ev_before = audit_events(site, cookie)
    mismatched = form_of(site, cookie, "DEV")
    mismatch = post_layer(
        site, cookie, "alpha-designer", "alpha", "DEV", mismatched, [STATUS]
    )
    assert mismatch.status == 422, f"mismatched inherit returned {mismatch.status}"
    assert error_of(mismatch) == "inherited field label must match the inherited label"
    assert_fresh_denied_audit(
        ev_before,
        audit_events(site, cookie),
        user="alpha-designer",
        layer="DEV",
        revision=cur_rev,
    )

    ev_before = audit_events(site, cookie)
    unrelated_dup = form_of(site, cookie, "DEV")
    field_by_id(unrelated_dup, STATUS)["label"] = "Estado"
    field_by_id(unrelated_dup, SERIAL)["label"] = "Dup"
    field_by_id(unrelated_dup, ids["alpha_keeper"])["label"] = "Dup"
    dup_refused = post_layer(
        site, cookie, "alpha-designer", "alpha", "DEV", unrelated_dup, [STATUS]
    )
    assert dup_refused.status == 422, f"unrelated duplicate returned {dup_refused.status}"
    assert error_of(dup_refused) == "check title, labels and field types"
    assert_fresh_denied_audit(
        ev_before,
        audit_events(site, cookie),
        user="alpha-designer",
        layer="DEV",
        revision=cur_rev,
    )

    unbound = form_of(site, cookies["gamma-designer"])
    unbound_rev = int(unbound["revision"])
    unbound_ev_before = audit_events(site, cookies["gamma-designer"])
    unbound_body = layer_payload(unbound, [STATUS])
    refused = call(
        site,
        cookies["gamma-designer"],
        "/api/form",
        user="gamma-designer",
        app="gamma",
        method="POST",
        body=unbound_body,
    )
    assert refused.status == 422, f"unbound inherit_labels returned {refused.status}"
    assert error_of(refused) == "check title, labels and field types"
    unbound_ev_after = audit_events(site, cookies["gamma-designer"])
    assert len(unbound_ev_after) == len(unbound_ev_before) + 1
    assert unbound_ev_after[0]["ok"] is False
    assert unbound_ev_after[0]["user"] == "gamma-designer"
    assert unbound_ev_after[0]["revision"] == unbound_rev
    remember(refused.text())

    loc = form_of(site, cookies["alpha-peer"], "LOC")
    field_by_id(loc, STATUS)["label"] = "Status"
    ev_before = audit_events(site, cookie)
    peer = post_layer(
        site,
        cookies["alpha-peer"],
        "alpha-peer",
        "alpha",
        "LOC",
        loc,
        [STATUS],
    )
    assert peer.status == 403, f"LOC without grant returned {peer.status}"
    assert error_of(peer) == "read-only form"
    assert_fresh_denied_audit(
        ev_before,
        audit_events(site, cookie),
        user="alpha-peer",
        layer="LOC",
        revision=cur_rev,
    )

    ev_before = audit_events(site, cookie)
    viewer = post_layer(
        site,
        cookies["alpha-viewer"],
        "alpha-viewer",
        "alpha",
        "DEV",
        draft,
        [STATUS],
    )
    assert viewer.status == 403, f"member inherit save returned {viewer.status}"
    assert error_of(viewer) == "read-only form"
    assert_fresh_denied_audit(
        ev_before,
        audit_events(site, cookie),
        user="alpha-viewer",
        layer="DEV",
        revision=cur_rev,
    )

    assert overlay_of(site.db, "alpha", "DEV") == before, "a refused inherit mutated DEV"
    assert records_of(site, cookie) == records, "a refused inherit changed records"
    assert_audit_clean(site, cookie)


def check_conflicts(site, cookies: dict[str, str], ids: dict[str, str]) -> None:
    cookie = cookies["alpha-designer"]
    records = records_of(site, cookie)
    draft = form_of(site, cookie, "DEV")
    cur_rev = int(draft["revision"])
    field_by_id(draft, STATUS)["label"] = "Estado"
    ev_before = audit_events(site, cookie)
    stale = post_layer(
        site,
        cookie,
        "alpha-designer",
        "alpha",
        "DEV",
        draft,
        [STATUS],
        revision=cur_rev - 1,
    )
    assert stale.status == 409, f"stale inherit save returned {stale.status}"
    assert error_of(stale) == "form changed, reload before saving"
    assert_fresh_denied_audit(
        ev_before,
        audit_events(site, cookie),
        user="alpha-designer",
        layer="DEV",
        revision=cur_rev,
    )

    # Same-layer (DEV) label collision on revert -> 409 LABEL_CLASH + rollback + fresh denied audit.
    relabel(site, cookie, "alpha", "DEV", ids["alpha_keeper"], "Estado")
    same_before = {
        layer: overlay_of(site.db, "alpha", layer) for layer in ("LOC", "DEV", "CUS")
    }
    same_draft = form_of(site, cookie, "DEV")
    same_rev = int(same_draft["revision"])
    field_by_id(same_draft, STATUS)["label"] = "Estado"
    ev_before = audit_events(site, cookie)
    same_clash = post_layer(
        site, cookie, "alpha-designer", "alpha", "DEV", same_draft, [STATUS]
    )
    assert same_clash.status == 409, f"same-layer label collision returned {same_clash.status}"
    assert error_of(same_clash) == "label collision between layers"
    assert_fresh_denied_audit(
        ev_before,
        audit_events(site, cookie),
        user="alpha-designer",
        layer="DEV",
        revision=same_rev,
    )
    assert {
        layer: overlay_of(site.db, "alpha", layer) for layer in ("LOC", "DEV", "CUS")
    } == same_before, "same-layer label collision did not roll back overlays"
    relabel(site, cookie, "alpha", "DEV", ids["alpha_keeper"], "Keeper")

    relabel(site, cookie, "alpha", "CUS", STATUS, "Asset tag")
    relabel(site, cookie, "alpha", "CUS", ids["alpha_note"], "Estado")
    before = {
        layer: overlay_of(site.db, "alpha", layer) for layer in ("LOC", "DEV", "CUS")
    }
    clash_records = records_of(site, cookie)
    clash_draft = form_of(site, cookie, "DEV")
    clash_rev = int(clash_draft["revision"])
    field_by_id(clash_draft, STATUS)["label"] = "Estado"
    ev_before = audit_events(site, cookie)
    clash = post_layer(
        site, cookie, "alpha-designer", "alpha", "DEV", clash_draft, [STATUS]
    )
    assert clash.status == 409, f"higher-layer label collision returned {clash.status}"
    assert error_of(clash) == "label collision between layers"
    assert_fresh_denied_audit(
        ev_before,
        audit_events(site, cookie),
        user="alpha-designer",
        layer="DEV",
        revision=clash_rev,
    )
    after = {
        layer: overlay_of(site.db, "alpha", layer) for layer in ("LOC", "DEV", "CUS")
    }
    assert after == before, "label collision did not roll back overlays"
    assert records_of(site, cookie) == clash_records, "label collision changed records"
    assert records_of(site, cookie) == records, "collision setup changed seeded record values"

    relabel(site, cookie, "alpha", "CUS", ids["alpha_note"], "Note")
    relabel(site, cookie, "alpha", "CUS", STATUS, "Condition")
    assert field_by_id(form_of(site, cookie), STATUS)["label"] == "Condition"
    assert field_by_id(form_of(site, cookie), ids["alpha_note"])["label"] == "Note"
    assert ids["alpha_note"].startswith("cus.")
    assert_audit_clean(site, cookie)


def check_revert(site, cookies: dict[str, str], ids: dict[str, str]) -> None:
    cookie = cookies["alpha-designer"]
    before_ids = field_ids(form_of(site, cookie))
    records = records_of(site, cookie)
    loc_before = overlay_of(site.db, "alpha", "LOC")
    cus_before = overlay_of(site.db, "alpha", "CUS")
    draft = form_of(site, cookie, "DEV")
    field_by_id(draft, STATUS)["label"] = "Estado"
    draft["title"] = "Desk"
    saved = save_inherit(
        site, cookie, "alpha-designer", "alpha", "DEV", draft, [STATUS]
    )
    # POST with nonempty inherit_labels returns the view through DEV only
    # (no CUS-only fields or CUS label overrides disclosed).
    saved_ids = field_ids(saved)
    assert ids["alpha_note"] not in saved_ids, "CUS field leaked in DEV inherit save response"
    assert ids["alpha_note"] not in (saved.get("layers") or {}).get("owners", {}), (
        "CUS owner leaked in DEV inherit save response"
    )
    assert field_by_id(saved, STATUS)["label"] == "Estado"
    assert field_by_id(saved, STATUS)["options"] == ["New", "Spare", "Refurbished", "Lost"]
    assert field_by_id(saved, SERIAL)["label"] == "Asset serial"
    assert field_by_id(saved, ids["alpha_keeper"])["label"] == "Keeper"

    dev = form_of(site, cookie, "DEV")
    assert field_by_id(dev, STATUS)["label"] == "Estado"
    assert field_by_id(dev, STATUS)["options"] == ["New", "Spare", "Refurbished", "Lost"]
    assert field_by_id(dev, SERIAL)["label"] == "Asset serial"
    assert field_by_id(dev, ids["alpha_keeper"])["label"] == "Keeper"
    assert dev["title"] == "Desk"

    status = provenance_ok(site, cookie, "alpha-designer", "alpha", "DEV", STATUS)
    assert status["inherited_label"] == {"label": "Estado", "layer": "LOC"}
    assert status["steps"][-1]["label_override"] is None
    assert status["effective"]["label"] == "Estado"
    assert status["effective"]["label_layer"] == "LOC"

    serial = provenance_ok(site, cookie, "alpha-designer", "alpha", "DEV", SERIAL)
    assert serial["steps"][-1]["label_override"] == "Asset serial"
    assert serial["effective"]["label"] == "Asset serial"

    full = form_of(site, cookie)
    assert field_by_id(full, STATUS)["label"] == "Condition"
    assert field_by_id(full, ids["alpha_keeper"])["label"] == "Custodian"
    assert field_by_id(full, ids["alpha_note"])["label"] == "Note"
    assert field_ids(full) == before_ids
    assert records_of(site, cookie) == records, "inherit save changed seeded records"

    dev_overlay = overlay_of(site.db, "alpha", "DEV")
    status_patch = (dev_overlay.get("patches") or {}).get(STATUS) or {}
    assert status_patch.get("label") is None
    assert status_patch.get("options") == ["Lost"]
    serial_patch = (dev_overlay.get("patches") or {}).get(SERIAL) or {}
    assert serial_patch.get("label") == "Asset serial"
    assert overlay_of(site.db, "alpha", "LOC") == loc_before
    assert overlay_of(site.db, "alpha", "CUS") == cus_before
    assert (cus_before.get("patches") or {}).get(STATUS, {}).get("label") == "Condition"
    assert (cus_before.get("patches") or {}).get(ids["alpha_keeper"], {}).get("label") == (
        "Custodian"
    )

    done = last_layer_save(site, cookie)
    assert done["ok"] is True
    assert done["target"] == "DEV"
    assert done["action"] == "layer.save"
    assert_audit_clean(site, cookie)
    remember(json.dumps(saved))


def check_redundant(site, cookies: dict[str, str]) -> None:
    cookie = cookies["alpha-designer"]
    # CUS still publishes Status as Condition, so LOC can take a label that
    # already matches DEV's override without looking unchanged to Stack::edit.
    relabel(site, cookie, "alpha", "DEV", STATUS, "Local status")
    relabel(site, cookie, "alpha", "LOC", STATUS, "Local status")
    status = provenance_ok(site, cookie, "alpha-designer", "alpha", "DEV", STATUS)
    assert status["inherited_label"] == {"label": "Local status", "layer": "LOC"}
    assert status["steps"][-1]["label_override"] == "Local status"
    assert status["effective"]["label"] == "Local status"

    draft = form_of(site, cookie, "DEV")
    assert field_by_id(draft, STATUS)["label"] == "Local status"
    save_inherit(site, cookie, "alpha-designer", "alpha", "DEV", draft, [STATUS])
    status = provenance_ok(site, cookie, "alpha-designer", "alpha", "DEV", STATUS)
    assert status["steps"][-1]["label_override"] is None
    assert status["effective"]["label"] == "Local status"
    status_patch = (overlay_of(site.db, "alpha", "DEV").get("patches") or {}).get(STATUS) or {}
    assert status_patch.get("label") is None
    assert status_patch.get("options") == ["Lost"]
    assert last_layer_save(site, cookie)["ok"] is True

    serial_draft = form_of(site, cookie, "DEV")
    field_by_id(serial_draft, SERIAL)["label"] = "Serial"
    save_inherit(site, cookie, "alpha-designer", "alpha", "DEV", serial_draft, [SERIAL])
    serial = provenance_ok(site, cookie, "alpha-designer", "alpha", "DEV", SERIAL)
    assert serial["inherited_label"] == {"label": "Serial", "layer": "ISV"}
    assert serial["steps"][-1]["label_override"] is None
    assert serial["effective"]["label"] == "Serial"
    assert (overlay_of(site.db, "alpha", "DEV").get("patches") or {}).get(SERIAL) is None
    assert_audit_clean(site, cookie)


def check_propagation(site, cookies: dict[str, str], root: Path) -> None:
    cookie = cookies["alpha-designer"]
    records = records_of(site, cookie)
    relabel(site, cookie, "alpha", "LOC", STATUS, "Etiqueta")
    dev = form_of(site, cookie, "DEV")
    assert field_by_id(dev, STATUS)["label"] == "Etiqueta"
    status = provenance_ok(site, cookie, "alpha-designer", "alpha", "DEV", STATUS)
    assert status["inherited_label"] == {"label": "Etiqueta", "layer": "LOC"}
    assert status["steps"][-1]["label_override"] is None
    assert status["effective"]["label"] == "Etiqueta"
    assert field_by_id(form_of(site, cookie), STATUS)["label"] == "Condition"

    site.bind("alpha", CORE, 2)
    assert form_of(site, cookie)["layers"]["version"] == 2
    serial_dev = field_by_id(form_of(site, cookie, "DEV"), SERIAL)
    assert serial_dev["label"] == "Serial number"
    serial = provenance_ok(site, cookie, "alpha-designer", "alpha", "DEV", SERIAL)
    assert serial["inherited_label"] == {"label": "Serial number", "layer": "ISV"}
    assert serial["steps"][-1]["label_override"] is None
    assert serial["effective"]["label"] == "Serial number"
    assert field_by_id(form_of(site, cookie), SERIAL)["label"] == "Serial number"
    assert field_by_id(form_of(site, cookie, "DEV"), STATUS)["options"] == [
        "New",
        "Spare",
        "Refurbished",
        "Lost",
        "Used",
    ]
    assert records_of(site, cookie) == records, "core upgrade changed seeded records"
    assert_audit_clean(site, cookie)
    assert root.exists()


def check_readonly_env(
    exe: str, root: Path, ca: Path, context, source_db: Path, key: str, env: str
) -> None:
    host = f"inherit{env.lower()}.test"
    instance = f"inherit{env.lower()}"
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
        conn.execute("DELETE FROM sessions")
        conn.commit()
    server = WEB["Server"](exe, db, instance, env, origin, cert, tls_key, host, port, context)
    server.start()
    try:
        cookie = login(server.client, key)
        form = PORTABLE["read"](server.client, "/api/form?layer=DEV", cookie)
        cur_rev = int(form["revision"])
        assert form.get("editable") is False or form["layers"]["editable"] == []
        before_audit = server.client.request(
            "GET", "/api/audit", cookie=cookie, origin=None
        )
        assert before_audit.status == 200
        ev_before = before_audit.json().get("events") or []
        extra = scope("alpha-designer", "alpha")
        body = layer_payload(form, [STATUS])
        denied = server.client.request(
            "POST",
            "/api/form?layer=DEV",
            cookie=cookie,
            body=body,
            extra_headers=extra,
        )
        remember(denied.text())
        assert denied.status == 403, f"{env} inherit save returned {denied.status}"
        assert error_of(denied) == "read-only form"
        audit = server.client.request(
            "GET", "/api/audit", cookie=cookie, origin=None
        )
        remember(audit.text())
        assert audit.status == 200
        ev_after = audit.json().get("events") or []
        assert_fresh_denied_audit(
            ev_before,
            ev_after,
            user="alpha-designer",
            layer="DEV",
            revision=cur_rev,
        )
    finally:
        server.stop()
        db.unlink(missing_ok=True)


def check_uat(exe: str, root: Path, ca: Path, context, source_db: Path, key: str) -> None:
    global UAT_NOTE
    check_readonly_env(exe, root, ca, context, source_db, key, "UAT")
    check_readonly_env(exe, root, ca, context, source_db, key, "PROD")
    UAT_NOTE = "UAT/PROD designer inherit save denied"


def default_executable() -> str | None:
    roots: list[Path] = []
    cargo_target = os.environ.get("CARGO_TARGET_DIR")
    if cargo_target:
        roots.append(Path(cargo_target))
    roots.append(Path.home() / ".local/share/formalys-build/target")
    roots.append(Path(__file__).resolve().parents[1] / "target")
    found: list[Path] = []
    seen: set[Path] = set()
    for root in roots:
        for kind in ("debug", "release"):
            path = (root / kind / "formalys-web").resolve()
            if path in seen or not path.is_file():
                continue
            seen.add(path)
            found.append(path)
    if not found:
        return None
    newest = max(found, key=lambda item: item.stat().st_mtime)
    return str(newest)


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
    site.issue("alpha-peer", "designer", "alpha")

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
        patch_choice(
            site,
            cookies["alpha-designer"],
            "alpha",
            "DEV",
            STATUS,
            label="Asset tag",
            append="Lost",
        )
        relabel(site, cookies["alpha-designer"], "alpha", "DEV", SERIAL, "Asset serial")
        alpha_keeper = add_text(site, cookies["alpha-designer"], "alpha", "DEV", "Keeper")
        patch_choice(
            site,
            cookies["alpha-designer"],
            "alpha",
            "CUS",
            STATUS,
            label="Condition",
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
                "Asset serial": ALPHA_SERIAL,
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

        check_provenance(site, cookies, ids)
        check_validation(site, cookies, ids)
        check_conflicts(site, cookies, ids)
        check_revert(site, cookies, ids)
        check_redundant(site, cookies)
        check_propagation(site, cookies, root)

        check_uat(exe, root, ca, context, site.db, site.keys["alpha-designer"])

        joined = "\n".join(BODIES)
        for sentinel in SENTINELS:
            assert sentinel not in joined, "a label-inherit body leaked a sentinel"
        assert not HEX64_RE.search(joined), "a label-inherit body leaked a 64-hex secret"
    finally:
        site.stop()
        for leftover in root.glob("*.db"):
            leftover.unlink(missing_ok=True)
        shutil.rmtree(tls, ignore_errors=True)


def main() -> None:
    if not __debug__:
        raise SystemExit("label-inherit-smoke: run without -O; its checks are assert statements")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "executable",
        nargs="?",
        type=lambda path: str(Path(path).resolve()),
        help="formalys-web binary; defaults to the newest debug/release build",
    )
    args = parser.parse_args()
    executable = args.executable or default_executable()
    if not executable:
        parser.error("executable is required when no debug/release formalys-web is built")
    with tempfile.TemporaryDirectory(prefix="formalys-label-inherit-") as work:
        run(executable, Path(work))
    print(
        "PASS label-inherit: provenance inherited_label, DEV revert, redundant "
        "override, options/CUS/IDs/records preserved, LOC and ISV propagation, "
        f"409 conflict, 422 hidden-layer/own/mismatch/unbound, 403 read-only, {UAT_NOTE}"
    )


if __name__ == "__main__":
    try:
        main()
    except AssertionError as error:
        die(str(error) or "assertion failed", 1)
