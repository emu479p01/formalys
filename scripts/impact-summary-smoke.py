#!/usr/bin/env python3
"""Synthetic loopback HTTPS checks for the 0.21 operator core impact summary.

Reuses scripts/impact-smoke.py (and, through it, scripts/web-smoke.py,
scripts/field-ids-smoke.py and scripts/portable-cores-smoke.py) via runpy.
Real loopback HTTPS, operator CLI subprocesses, temporary directory outside
the repo. Synthetic data only. Never logs credentials or tokens.

core-change-impact CORE VERSION must match each bound app's Designer
POST /api/core-review {"version":n} assessment and the core-change-preview
verdict, leave every sqlite table unchanged, redact record values, view
names and tokens, omit unrelated apps, and refuse UAT and unknown versions.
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

IMPACT = runpy.run_path(str(Path(__file__).with_name("impact-smoke.py").resolve()))
WEB = runpy.run_path(str(Path(__file__).with_name("web-smoke.py").resolve()))
IDS = runpy.run_path(str(Path(__file__).with_name("field-ids-smoke.py").resolve()))
PORTABLE = runpy.run_path(str(Path(__file__).with_name("portable-cores-smoke.py").resolve()))

ENV = "DEV"
HOST = "impact-summary.test"
INSTANCE = "impactsum"
CORE = IMPACT["CORE"]
OTHER_CORE = "tool"
TARGET = 2
HEX64_RE = IMPACT["HEX64_RE"]

ASSET_V1 = IMPACT["ASSET_V1"]
ASSET_V2 = IMPACT["ASSET_V2"]
ASSET_V3 = IMPACT["ASSET_V3"]
TOOL_V1 = {
    "core": OTHER_CORE,
    "version": 1,
    "title": "Tool",
    "fields": [{"key": "code", "label": "Code", "kind": "text", "required": False}],
}

NEXT_STEP = (
    "Read only. Move one app at a time with core-change-preview APP CORE VERSION, "
    "then core-change-apply TOKEN."
)
ACTIONS = {
    "data": (
        "Clear, migrate or fill the named field values in the app's records, "
        "or keep the current version."
    ),
    "views": "Update or delete the saved views that use the named field or option.",
    "layers": (
        "Adjust the named LOC, DEV or CUS layer of the app so it composes "
        "with this core version."
    ),
    "unsupported": (
        "Not supported by a core change; keep the current version or publish "
        "a compatible core."
    ),
}
TOP_KEYS = [
    "ok",
    "core",
    "version",
    "read_only",
    "apps_total",
    "counts",
    "blocker_categories",
    "apps",
    "next_step",
]
APP_KEYS = [
    "app",
    "from_version",
    "app_revision",
    "direction",
    "outcome",
    "blockers",
    "categories",
]
CATEGORY_KEYS = ["category", "apps", "blockers", "action"]

# Bound to asset: archive unchanged, clash layer-blocked, fleet safe, repairs
# blocked by data and views. inventory is unbound; other uses the tool core.
BOUND = ("archive", "clash", "fleet", "repairs")
UNRELATED = ("inventory", "other")
DESIGNERS = BOUND + UNRELATED

REPAIRS_RECORD = "SENTINEL-REPAIRS-RECORD-VALUE-4c91"
REPAIRS_OWNER = "SENTINEL-REPAIRS-OWNER-VALUE-8a20"
REPAIRS_VIEW = "SENTINEL-REPAIRS-VIEW-NAME-1e77"
ARCHIVE_RECORD = "SENTINEL-ARCHIVE-RECORD-VALUE-2b55"
ARCHIVE_VIEW = "SENTINEL-ARCHIVE-VIEW-NAME-9d03"
FLEET_RECORD = "SENTINEL-FLEET-RECORD-VALUE-6f18"
CLASH_RECORD = "SENTINEL-CLASH-RECORD-VALUE-0a44"
INVENTORY_RECORD = "SENTINEL-INVENTORY-RECORD-VALUE-7c12"
INVENTORY_VIEW = "SENTINEL-INVENTORY-VIEW-NAME-3e90"
OTHER_RECORD = "SENTINEL-OTHER-RECORD-VALUE-5d61"
OTHER_VIEW = "SENTINEL-OTHER-VIEW-NAME-8b27"
SENTINELS = (
    REPAIRS_RECORD,
    REPAIRS_OWNER,
    REPAIRS_VIEW,
    ARCHIVE_RECORD,
    ARCHIVE_VIEW,
    FLEET_RECORD,
    CLASH_RECORD,
    INVENTORY_RECORD,
    INVENTORY_VIEW,
    OTHER_RECORD,
    OTHER_VIEW,
    "2026-12-18",
    "2026-12-19",
    "SN-REPAIRS",
    "SN-ARCHIVE",
    "SN-FLEET",
    "SN-CLASH",
)
VIEW_NAMES = (REPAIRS_VIEW, ARCHIVE_VIEW, INVENTORY_VIEW, OTHER_VIEW)

SUMMARY_BODIES: list[str] = []
SEEN_TOKENS: list[str] = []


def die(msg: str, code: int = 2) -> None:
    WEB["die"](msg, code)


def login(client, key: str) -> str:
    return IMPACT["login"](client, key)


def form_of(instance, cookie: str, layer: str = "") -> dict:
    return IMPACT["form_of"](instance, cookie, layer)


def scope(user: str, app: str) -> dict[str, str]:
    return IMPACT["scope"](user, app)


def create_row(instance, cookie: str, app: str, mapping: dict[str, Any]) -> None:
    IMPACT["create_row"](instance, cookie, app, mapping)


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
    IMPACT["create_view"](
        instance,
        cookie,
        app,
        name,
        sort_label=sort_label,
        filter_label=filter_label,
        filter_value=filter_value,
    )


def seed_unbound(instance, cookie: str, app: str) -> None:
    IMPACT["seed_unbound"](instance, cookie, app)


def add_overlay_field(instance, cookie: str, app: str, layer: str, label: str) -> None:
    IMPACT["add_overlay_field"](instance, cookie, app, layer, label)


def cli_error(result) -> str:
    return IMPACT["cli_error"](result)


def review_ok(instance, cookie: str, user: str, app: str, body: dict) -> dict:
    return IMPACT["review_ok"](instance, cookie, user, app, body)


def remember_token(preview: dict) -> str:
    IMPACT["remember_token"](preview)
    token = preview["token"]
    SEEN_TOKENS.append(token)
    return token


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


def remember_summary(text: str) -> dict:
    SUMMARY_BODIES.append(text)
    for sentinel in SENTINELS:
        assert sentinel not in text, "core-change-impact output included a record or date sentinel"
    for name in VIEW_NAMES:
        assert name not in text, "core-change-impact output included a saved-view name"
    assert '"token"' not in text, "core-change-impact output included a token key"
    leaked = HEX64_RE.findall(text)
    assert not leaked, "core-change-impact output included a 64-hex secret"
    for token in SEEN_TOKENS:
        assert token not in text, "core-change-impact output included a change-preview token"
    payload = json.loads(text)
    assert isinstance(payload, dict)
    return payload


def impact_ok(site, version: int = TARGET) -> dict:
    raw = site.operator("core-change-impact", CORE, version, parse=False)
    return remember_summary(raw.strip())


def impact_cli(site, *args, env: str = ENV, db: Path | None = None, success: bool = True):
    identity = (db or site.db, site.name, env, site.origin)
    result = site.cli.run(["core-change-impact", *map(str, identity), *map(str, args)])
    if success:
        assert result.returncode == 0, (
            f"{site.name} core-change-impact: "
            f"{WEB['redact'](result.stderr.strip() or result.stdout.strip())}"
        )
        return remember_summary(result.stdout.strip())
    assert result.returncode == 1, f"{site.name} core-change-impact exit was {result.returncode}"
    return result


def entry(reply: dict, app: str) -> dict:
    found = next((item for item in reply["apps"] if item.get("app") == app), None)
    assert isinstance(found, dict), f"summary omitted bound app {app}"
    return found


def list_records(instance, cookie: str) -> list[dict[str, Any]]:
    return IDS["all_records"](instance.client, cookie)


def list_views(instance, cookie: str) -> list[dict[str, Any]]:
    payload = IMPACT["read"](instance.client, "/api/views", cookie)
    views = payload.get("views")
    assert isinstance(views, list)
    return [item for item in views if isinstance(item, dict)]


def clear_owner_values(instance, cookie: str, app: str) -> None:
    form = form_of(instance, cookie)
    owner_at = IMPACT["field_index"](form, "Owner")
    for row in list_records(instance, cookie):
        values = list(row.get("values") or [])
        if owner_at >= len(values) or values[owner_at] in (None, ""):
            continue
        values[owner_at] = None
        updated = instance.client.request(
            "POST",
            "/api/records",
            body={
                "op": "update",
                "id": row["id"],
                "version": row["version"],
                "revision": form["revision"],
                "values": values,
            },
            cookie=cookie,
            extra_headers=scope(f"{app}-designer", app),
        )
        assert updated.status == 200, f"{app} owner clear returned {updated.status}"


def drop_named_views(instance, cookie: str, app: str, names: tuple[str, ...]) -> None:
    wanted = set(names)
    for view in list_views(instance, cookie):
        if view.get("name") not in wanted:
            continue
        deleted = instance.client.request(
            "POST",
            "/api/views",
            body={"op": "delete", "id": int(view["id"])},
            cookie=cookie,
            extra_headers=scope(f"{app}-designer", app),
        )
        assert deleted.status == 200, f"{app} view delete returned {deleted.status}"


def assert_shape(reply: dict) -> None:
    assert set(reply) == set(TOP_KEYS), f"top-level keys were {list(reply)}"
    assert reply["ok"] is True
    assert reply["core"] == CORE
    assert reply["version"] == TARGET
    assert reply["read_only"] is True
    assert reply["next_step"] == NEXT_STEP
    assert set(reply["counts"]) == {"safe", "blocked", "unchanged"}
    names = [item["app"] for item in reply["apps"]]
    assert names == sorted(names), f"apps were not ordered by name: {names}"
    assert names == list(BOUND), f"listed apps were {names}"
    assert reply["apps_total"] == len(BOUND)
    for item in reply["apps"]:
        assert set(item) == set(APP_KEYS), f"{item.get('app')} keys were {list(item)}"
        assert "impact" not in item
        assert "layers" not in item
    for category in reply["blocker_categories"]:
        assert set(category) == set(CATEGORY_KEYS)
        assert category["action"] == ACTIONS[category["category"]]
    dumped = json.dumps(reply)
    for app in UNRELATED:
        assert f'"{app}"' not in dumped, f"unrelated app {app} appeared in the summary"


def assert_mixed(reply: dict) -> None:
    assert_shape(reply)
    assert reply["counts"] == {"safe": 1, "blocked": 2, "unchanged": 1}
    assert reply["blocker_categories"] == [
        {"category": "data", "apps": 1, "blockers": 1, "action": ACTIONS["data"]},
        {"category": "views", "apps": 1, "blockers": 1, "action": ACTIONS["views"]},
        {"category": "layers", "apps": 1, "blockers": 1, "action": ACTIONS["layers"]},
    ]
    archive = entry(reply, "archive")
    assert archive["from_version"] == 2
    assert archive["direction"] == "unchanged"
    assert archive["outcome"] == "unchanged"
    assert archive["blockers"] == []
    assert archive["categories"] == []
    fleet = entry(reply, "fleet")
    assert fleet["from_version"] == 1
    assert fleet["direction"] == "upgrade"
    assert fleet["outcome"] == "safe"
    assert fleet["blockers"] == []
    assert fleet["categories"] == []
    clash = entry(reply, "clash")
    assert clash["from_version"] == 1
    assert clash["direction"] == "upgrade"
    assert clash["outcome"] == "blocked"
    assert clash["categories"] == ["layers"]
    assert [item["code"] for item in clash["blockers"]] == ["layer_conflict"]
    assert clash["blockers"][0]["layer"] == "DEV"
    assert clash["blockers"][0]["message"] == "label collision between layers"
    repairs = entry(reply, "repairs")
    assert repairs["from_version"] == 3
    assert repairs["direction"] == "rollback"
    assert repairs["outcome"] == "blocked"
    assert repairs["categories"] == ["data", "views"]
    assert [item["code"] for item in repairs["blockers"]] == [
        "removed_field_has_values",
        "removed_field_in_view",
    ]
    assert repairs["blockers"][0]["records"] == 1
    assert repairs["blockers"][0]["label"] == "Owner"
    assert repairs["blockers"][1]["views"] == 1
    assert repairs["blockers"][1]["label"] == "Owner"


def assert_parity(site, cookies: dict[str, str], reply: dict) -> None:
    for item in reply["apps"]:
        app = item["app"]
        review = review_ok(
            site, cookies[f"{app}-designer"], f"{app}-designer", app, {"version": TARGET}
        )
        assessment = review["assessment"]
        for key in ("from_version", "app_revision", "direction", "outcome", "blockers"):
            assert item[key] == assessment[key], f"{app} {key} differed from Designer review"


def assert_preview_parity(site, reply: dict) -> None:
    for item in reply["apps"]:
        app = item["app"]
        outcome = item["outcome"]
        if outcome == "safe":
            preview = site.change_preview(app, CORE, TARGET)
            remember_token(preview)
            continue
        refused = site.change_preview(app, CORE, TARGET, success=False)
        assert refused.returncode == 1, f"{app} preview exit was {refused.returncode}"
        if outcome == "unchanged":
            assert refused.stderr.strip() == "app is already at this core version", (
                f"{app} unchanged preview stderr differed"
            )
            continue
        assert outcome == "blocked"
        message = item["blockers"][0]["message"]
        stderr = refused.stderr.strip()
        if stderr != message:
            assert cli_error(refused) == message, (
                f"{app} blocked preview refusal differed from blockers[0].message"
            )


def run(exe: str, root: Path) -> None:
    tls = root / "tls"
    tls.mkdir()
    ca = WEB["write_ca"](tls)
    context = WEB["ssl_context"](ca)
    site = PORTABLE["Instance"](exe, root, INSTANCE, HOST, ca, context)
    site.init()
    for app in DESIGNERS:
        site.issue(f"{app}-designer", "designer", app)

    site.start()
    try:
        cookies = {user: login(site.client, key) for user, key in site.keys.items()}
        for app in ("archive", "clash", "fleet", "repairs", "other"):
            seed_unbound(site, cookies[f"{app}-designer"], app)

        site.publish(root, ASSET_V1)
        site.publish(root, ASSET_V2)
        site.publish(root, ASSET_V3)
        site.publish(root, TOOL_V1)

        site.bind("fleet", CORE, 1)
        site.bind("clash", CORE, 1)
        site.bind("archive", CORE, 2)
        site.bind("repairs", CORE, 3)
        site.bind("other", OTHER_CORE, 1)

        add_overlay_field(site, cookies["clash-designer"], "clash", "DEV", "Bought")

        create_row(
            site,
            cookies["fleet-designer"],
            "fleet",
            {"Item": FLEET_RECORD, "Serial": "SN-FLEET", "State": "New"},
        )
        create_row(
            site,
            cookies["clash-designer"],
            "clash",
            {"Item": CLASH_RECORD, "Serial": "SN-CLASH", "State": "Used"},
        )
        create_row(
            site,
            cookies["archive-designer"],
            "archive",
            {
                "Item": ARCHIVE_RECORD,
                "Serial": "SN-ARCHIVE",
                "State": "Used",
                "Bought": "2026-12-18",
            },
        )
        create_view(site, cookies["archive-designer"], "archive", ARCHIVE_VIEW, sort_label="Item")
        create_row(
            site,
            cookies["repairs-designer"],
            "repairs",
            {
                "Item": REPAIRS_RECORD,
                "Serial": "SN-REPAIRS",
                "State": "New",
                "Bought": "2026-12-19",
                "Owner": REPAIRS_OWNER,
            },
        )
        create_view(
            site, cookies["repairs-designer"], "repairs", REPAIRS_VIEW, sort_label="Owner"
        )
        create_row(
            site,
            cookies["inventory-designer"],
            "inventory",
            {"Item": INVENTORY_RECORD},
        )
        create_view(
            site, cookies["inventory-designer"], "inventory", INVENTORY_VIEW, sort_label="Item"
        )
        create_row(
            site,
            cookies["other-designer"],
            "other",
            {"Item": OTHER_RECORD, "Code": "TOOL-1"},
        )
        create_view(site, cookies["other-designer"], "other", OTHER_VIEW, sort_label="Item")

        def read_only_impact() -> dict:
            rows = dump_tables(site.db)
            body = impact_ok(site)
            assert dump_tables(site.db) == rows, "core-change-impact mutated sqlite table rows"
            return body

        before = dump_tables(site.db)
        first = impact_ok(site)
        after = dump_tables(site.db)
        assert after == before, "core-change-impact mutated sqlite table rows"
        assert_mixed(first)
        assert_parity(site, cookies, first)
        assert dump_tables(site.db) == before, "Designer core-review mutated sqlite table rows"

        # Previews write change_previews; run them after the read-only check.
        assert_preview_parity(site, first)
        held = read_only_impact()
        assert_mixed(held)

        unknown = impact_cli(site, CORE, 9, success=False)
        assert unknown.stderr.strip() == "unknown core version"
        missing = impact_cli(site, "missing", 1, success=False)
        assert missing.stderr.strip() == "unknown core version"

        uat_db = root / "uat-copy.db"
        copy_db(site.db, uat_db)
        with sqlite3.connect(uat_db) as conn:
            conn.execute("UPDATE web_identity SET env='UAT'")
            conn.commit()
        uat_rows = dump_tables(uat_db)
        uat = impact_cli(site, CORE, TARGET, env="UAT", db=uat_db, success=False)
        assert uat.stderr.strip() == "layer changes are allowed in DEV only"
        assert dump_tables(uat_db) == uat_rows, "refused UAT run mutated sqlite table rows"

        fleet_before = entry(first, "fleet")["app_revision"]
        preview = site.change_preview("fleet", CORE, TARGET)
        token = remember_token(preview)
        site.change_apply(token)
        moved = read_only_impact()
        fleet = entry(moved, "fleet")
        assert fleet["outcome"] == "unchanged"
        assert fleet["from_version"] == 2
        assert fleet["app_revision"] > fleet_before
        assert moved["counts"] == {"safe": 0, "blocked": 2, "unchanged": 2}
        assert_parity(site, cookies, moved)

        repairs_before = entry(moved, "repairs")
        clear_owner_values(site, cookies["repairs-designer"], "repairs")
        drop_named_views(site, cookies["repairs-designer"], "repairs", (REPAIRS_VIEW,))
        cleared = read_only_impact()
        repairs = entry(cleared, "repairs")
        assert repairs["outcome"] == "safe"
        assert repairs["blockers"] == []
        assert repairs["app_revision"] == repairs_before["app_revision"]
        assert cleared["counts"]["blocked"] == 1
        assert [item["category"] for item in cleared["blocker_categories"]] == ["layers"]
        assert_parity(site, cookies, cleared)
        preview = site.change_preview("repairs", CORE, TARGET)
        remember_token(preview)

        joined = "\n".join(SUMMARY_BODIES)
        for sentinel in SENTINELS:
            assert sentinel not in joined, "a core-change-impact body leaked a sentinel"
        for name in VIEW_NAMES:
            assert name not in joined, "a core-change-impact body leaked a view name"
        for token in SEEN_TOKENS:
            assert token not in joined, "a core-change-impact body leaked a preview token"
        assert not HEX64_RE.search(joined), "a core-change-impact body leaked a 64-hex secret"
    finally:
        site.stop()
        for leftover in root.glob("*.db"):
            leftover.unlink(missing_ok=True)
        shutil.rmtree(tls, ignore_errors=True)


def main() -> None:
    if not __debug__:
        raise SystemExit("impact-summary-smoke: run without -O; its checks are assert statements")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "executable",
        nargs="?",
        type=lambda path: str(Path(path).resolve()),
        help="formalys-web binary for the combined 0.21 build",
    )
    args = parser.parse_args()
    if not args.executable:
        parser.error("executable is required")
    with tempfile.TemporaryDirectory(prefix="formalys-impact-summary-") as work:
        run(args.executable, Path(work))
    print(
        "PASS impact-summary: mixed counts, Designer and preview parity, "
        "read-only rows, redaction, stale re-run, UAT and unknown version"
    )


if __name__ == "__main__":
    try:
        main()
    except AssertionError as error:
        die(str(error) or "assertion failed", 1)
