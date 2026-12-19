#!/usr/bin/env python3
"""Synthetic loopback HTTPS checks for portable ISV cores (Formalys 0.19).

Extends scripts/shared-cores-smoke.py: two isolated instances, distinct
databases, real loopback HTTPS, operator export/import and token apply.
Python stdlib + openssl. Temporary directory outside the repo.
Never logs credentials. No live targets.

Agreed operator interface:
  core-export CORE VERSION     JSON on stdout
  core-import FILE
  core-change-preview APP CORE VERSION
                               expiring single-use token and impact
  core-change-apply TOKEN

Agreed designer review:
  POST /api/core-review  DEV bound designer, matching X-Formalys-Scope
  {}                     {core, current_version, versions:[n]}
  {version:n}            same plus impact
  other apps / readers denied; no global catalog
"""

from __future__ import annotations

import argparse
import copy
import json
import runpy
import sqlite3
import tempfile
from pathlib import Path
from typing import Any

WEB = runpy.run_path(str(Path(__file__).with_name("web-smoke.py").resolve()))
IDS = runpy.run_path(str(Path(__file__).with_name("field-ids-smoke.py").resolve()))

ENV = "DEV"
VENDOR = "vendor"
SITE = "site"
VENDOR_HOST = "vendor.test"
SITE_HOST = "site.test"

ASSET_V1 = {
    "core": "asset",
    "version": 1,
    "title": "Asset",
    "fields": [
        {
            "key": "state",
            "label": "State",
            "kind": "choice",
            "required": False,
            "options": ["New", "Used"],
        }
    ],
}
ASSET_V2 = {
    "core": "asset",
    "version": 2,
    "title": "Asset",
    "fields": [
        {
            "key": "state",
            "label": "State",
            "kind": "choice",
            "required": False,
            "options": ["New", "Used", "Retired"],
        },
        {"key": "checked", "label": "Checked on", "kind": "date", "required": False},
    ],
}
DEVICE_V1 = {
    "core": "device",
    "version": 1,
    "title": "Device",
    "fields": [
        {
            "key": "kind",
            "label": "Kind",
            "kind": "choice",
            "required": False,
            "options": ["Laptop", "Phone"],
        }
    ],
}
ASSET_V1_CLASH = {
    "core": "asset",
    "version": 1,
    "title": "Asset clash",
    "fields": [
        {
            "key": "state",
            "label": "State",
            "kind": "choice",
            "required": False,
            "options": ["New", "Used"],
        }
    ],
}
ASSET_V2_CLASH = {
    "core": "asset",
    "version": 2,
    "title": "Asset clash two",
    "fields": copy.deepcopy(ASSET_V2["fields"]),
}
ASSET_V3_BREAK = {
    "core": "asset",
    "version": 3,
    "title": "Asset",
    "fields": [
        {
            "key": "state",
            "label": "State",
            "kind": "text",
            "required": False,
        }
    ],
}

TENANT_MARKERS = (
    "vendor row",
    "alpha row",
    "beta row",
    "gamma row",
    "By Item",
    "Local note",
    "Designer note",
    "Customer state",
    "vendor-designer",
    "alpha-designer",
    "beta-designer",
    "gamma-designer",
    "alpha-viewer",
    "alpha-admin",
)
TENANT_KEYS = {
    "records",
    "views",
    "overlays",
    "principals",
    "bindings",
    "sessions",
    "history",
    "apps",
    "instance",
    "origin",
    "members",
    "audit",
}


def die(msg: str, code: int = 2) -> None:
    WEB["die"](msg, code)


def snapshot(db: Path) -> dict:
    queries = {
        "forms": "SELECT app,body FROM forms ORDER BY app",
        "history": "SELECT * FROM form_history ORDER BY app,revision",
        "records": "SELECT * FROM records ORDER BY id",
        "views": "SELECT * FROM saved_views ORDER BY id",
        "principals": "SELECT user,role,app FROM principals ORDER BY user",
        "cores": "SELECT name,version,body FROM cores ORDER BY name,version",
        "bindings": "SELECT app,core,version FROM bindings ORDER BY app",
        "overlays": "SELECT app,layer,body FROM overlays ORDER BY app,layer",
    }
    with sqlite3.connect(db) as conn:
        present = {
            row[0]
            for row in conn.execute("SELECT name FROM sqlite_master WHERE type='table'")
        }
        out = {}
        for name, sql in queries.items():
            table = sql.split(" FROM ", 1)[1].split()[0]
            out[name] = conn.execute(sql).fetchall() if table in present else []
        return out


def login(client, key: str) -> str:
    response, cookie, _ = WEB["login"](client, key)
    assert response.status == 200 and cookie, "synthetic designer login failed"
    return cookie


def read(client, path: str, cookie: str) -> dict:
    response = client.request("GET", path, cookie=cookie, origin=None)
    assert response.status == 200, f"{path} returned {response.status}"
    payload = response.json()
    assert isinstance(payload, dict), f"{path} did not return an object"
    return payload


def scope(user: str, app: str) -> dict[str, str]:
    return {"X-Formalys-Scope": f"{user}/{app}"}


def core_body(package: dict) -> dict:
    assert set(package) == {"format", "lineage", "core", "versions"}
    assert package["format"] == "formalys.core.v2"
    versions = package["versions"]
    assert versions and all(body["core"] == package["core"] for body in versions)
    assert [body["version"] for body in versions] == sorted({body["version"] for body in versions})
    return versions[-1]


def walk(value: Any):
    yield value
    if isinstance(value, dict):
        for item in value.values():
            yield from walk(item)
    elif isinstance(value, list):
        for item in value:
            yield from walk(item)


def assert_no_tenant_state(package: dict, exported: str) -> None:
    body = core_body(package)
    assert body["fields"], "exported core has no fields"
    for node in walk(package):
        if isinstance(node, dict):
            leaked = TENANT_KEYS.intersection(node)
            assert not leaked, f"export included tenant keys {sorted(leaked)}"
    lowered = exported.lower()
    for marker in TENANT_MARKERS:
        assert marker.lower() not in lowered, f"export included tenant marker {marker!r}"
    dumped = json.dumps(body, sort_keys=True)
    for marker in TENANT_MARKERS:
        assert marker not in dumped, f"core body included tenant marker {marker!r}"


def validate_fixtures() -> None:
    packages = {
        "asset-v1": ASSET_V1,
        "asset-v2": ASSET_V2,
        "device-v1": DEVICE_V1,
        "asset-v1-clash": ASSET_V1_CLASH,
        "asset-v2-clash": ASSET_V2_CLASH,
        "asset-v3-break": ASSET_V3_BREAK,
    }
    for name, package in packages.items():
        encoded = json.dumps(package, separators=(",", ":")).encode("utf-8")
        assert encoded, f"{name} fixture is empty"
        loaded = json.loads(encoded)
        assert loaded["core"] and loaded["version"] >= 1 and loaded["fields"]
        keys = [field["key"] for field in loaded["fields"]]
        assert len(keys) == len(set(keys)), f"{name} has duplicate field keys"
        assert len(encoded) <= 32_768, f"{name} exceeds the 32 KiB core limit"
    v1_keys = {(field["key"], field["kind"]) for field in ASSET_V1["fields"]}
    v2_keys = {(field["key"], field["kind"]) for field in ASSET_V2["fields"]}
    assert v1_keys <= v2_keys, "asset v2 must keep v1 field keys and kinds"
    assert ASSET_V1["fields"][0]["options"] == ASSET_V2["fields"][0]["options"][:2]
    assert ASSET_V2["fields"][1]["required"] is False
    assert ASSET_V1_CLASH["title"] != ASSET_V1["title"]
    assert ASSET_V2_CLASH["title"] != ASSET_V2["title"]
    assert ASSET_V3_BREAK["fields"][0]["kind"] != ASSET_V1["fields"][0]["kind"]
    assert DEVICE_V1["core"] != ASSET_V1["core"]
    assert DEVICE_V1["version"] == ASSET_V1["version"]


class Instance:
    def __init__(
        self,
        exe: str,
        root: Path,
        name: str,
        host: str,
        ca: Path,
        context,
    ) -> None:
        self.exe = exe
        self.name = name
        self.host = host
        self.db = root / f"{name}.db"
        self.tls = ca.parent
        self.cert, self.key = WEB["write_server_cert"](self.tls, ca, host)
        self.context = context
        self.port = WEB["free_port"]()
        self.origin = WEB["origin_for"](host, self.port)
        self.identity = (self.db, name, ENV, self.origin)
        self.cli = WEB["Cli"](exe)
        self.server: Any = None
        self.keys: dict[str, str] = {}

    def init(self) -> None:
        self.cli.init(*self.identity)

    def issue(self, user: str, role: str, app: str) -> str:
        key = self.cli.issue(*self.identity, user, role, app)
        self.keys[user] = key
        return key

    def start(self) -> None:
        self.server = WEB["Server"](
            self.exe, *self.identity, self.cert, self.key, self.host, self.port, self.context
        )
        self.server.start()

    def stop(self) -> None:
        if self.server is not None:
            self.server.stop()
            self.server = None

    @property
    def client(self):
        assert self.server is not None
        return self.server.client

    def operator(self, command: str, *args, success: bool = True, parse: bool = True):
        result = self.cli.run([command, *map(str, self.identity), *map(str, args)])
        if success:
            assert result.returncode == 0, (
                f"{self.name} {command}: {WEB['redact'](result.stderr.strip() or result.stdout.strip())}"
            )
            if not parse:
                return result.stdout
            text = result.stdout.strip()
            if not text:
                return {}
            return json.loads(text)
        assert result.returncode != 0, f"{self.name} {command} succeeded unexpectedly"
        return result

    def publish(self, root: Path, package: dict) -> dict:
        path = root / f"{self.name}-{package['core']}-{package['version']}-{package['title']}.json"
        path.write_text(json.dumps(package), encoding="utf-8")
        return self.operator("core-publish", path)

    def export(self, core: str, version: int) -> tuple[dict, str]:
        raw = self.operator("core-export", core, version, parse=False)
        package = json.loads(raw)
        assert isinstance(package, dict), "core-export did not emit a JSON object"
        body = core_body(package)
        assert body["core"] == core and body["version"] == version
        return package, raw

    def import_file(self, path: Path, *, success: bool = True):
        return self.operator("core-import", path, success=success)

    def bind(self, app: str, core: str, version: int) -> dict:
        preview = self.change_preview(app, core, version)
        self.change_apply(preview["token"])
        return preview

    def change_preview(self, app: str, core: str, version: int, *, success: bool = True):
        result = self.operator("core-change-preview", app, core, version, success=success)
        if not success:
            return result
        assert isinstance(result.get("token"), str) and result["token"], (
            "core-change-preview did not issue a token"
        )
        impact = result.get("impact", result)
        assert isinstance(impact, dict), "core-change-preview impact is not an object"
        return result

    def change_apply(self, token: str, *, success: bool = True):
        result = self.operator("core-change-apply", token, success=success)
        if success:
            assert result.get("ok") is True, "core-change-apply did not return ok"
        return result


def seed_app(server_client, cookie: str, app: str, user: str) -> None:
    form = read(server_client, "/api/form", cookie)
    changed = server_client.request(
        "POST",
        "/api/form",
        body=WEB["form_payload"](form["revision"], app, form["fields"]),
        cookie=cookie,
        extra_headers=scope(user, app),
    )
    assert changed.status == 200, f"{app} fixture form save failed"
    form = changed.json()
    failures: list[str] = []
    IDS["create_row"](
        server_client, cookie, user, app, form["revision"], [f"{app} row"], failures, app
    )
    assert not failures, failures
    view = server_client.request(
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
        extra_headers=scope(user, app),
    )
    assert view.status == 200, f"{app} fixture saved view failed"


def form_of(instance: Instance, cookie: str, layer: str = "") -> dict:
    query = f"?layer={layer}" if layer else ""
    return read(instance.client, "/api/form" + query, cookie)


def edit_layer(instance: Instance, cookie: str, app: str, layer: str, draft: dict, status: int = 200) -> None:
    query = f"?layer={layer}" if layer else ""
    result = instance.client.request(
        "POST",
        "/api/form" + query,
        cookie=cookie,
        body=WEB["form_payload"](draft["revision"], draft["title"], draft["fields"]),
        extra_headers=scope(f"{app}-designer", app),
    )
    assert result.status == status, f"{app} {layer or 'unscoped'} returned {result.status}"


def field_values(form: dict, mapping: dict[str, Any]) -> list[Any]:
    values = []
    for field in form["fields"]:
        if field["label"] in mapping:
            values.append(mapping[field["label"]])
        elif field.get("required"):
            values.append(f"{form['app']} row")
        else:
            values.append(None)
    return values


def create_mapped_row(instance: Instance, cookie: str, app: str, mapping: dict[str, Any]) -> None:
    form = form_of(instance, cookie)
    failures: list[str] = []
    IDS["create_row"](
        instance.client,
        cookie,
        f"{app}-designer",
        app,
        form["revision"],
        field_values(form, mapping),
        failures,
        app,
    )
    assert not failures, failures


def review(instance: Instance, cookie: str, user: str, app: str, body: dict, status: int = 200):
    response = instance.client.request(
        "POST",
        "/api/core-review",
        cookie=cookie,
        body=body,
        extra_headers=scope(user, app),
    )
    assert response.status == status, (
        f"{user}/{app} core-review {body} returned {response.status}"
    )
    if status == 200:
        payload = response.json()
        assert isinstance(payload, dict)
        return payload
    return response


def assert_review_catalog(payload: dict, core: str, current: int, versions: list[int]) -> None:
    assert payload.get("core") == core
    assert payload.get("current_version") == current
    got = payload.get("versions")
    assert isinstance(got, list) and [int(item) for item in got] == versions


def assert_intact(instance: Instance, cookies: dict[str, str], before: dict, apps: tuple[str, ...]) -> None:
    after = snapshot(instance.db)
    for name in ("records", "views", "principals"):
        assert after[name] == before[name], f"{instance.name} core change rewrote {name}"
    assert set(before["history"]) <= set(after["history"]), f"{instance.name} historical snapshots changed"
    for app in apps:
        cookie = cookies[app]
        effective = form_of(instance, cookie)
        rows = IDS["all_records"](instance.client, cookie)
        assert rows, f"{app} lost records"
        views = read(instance.client, "/api/views", cookie)["views"]
        assert views and all(view["valid"] for view in views), f"{app} saved view is no longer valid"
        failures: list[str] = []
        IDS["check_positional_readers"](
            instance.client,
            cookie,
            IDS["strip_ids"](effective["fields"]),
            rows,
            failures,
            app,
        )
        assert not failures, failures


def check_review_denials(site: Instance, cookies: dict[str, str]) -> None:
    alpha = cookies["alpha-designer"]
    listed = review(site, alpha, "alpha-designer", "alpha", {})
    assert_review_catalog(listed, "asset", 1, [1, 2])
    assert "device" not in json.dumps(listed), "core-review leaked another core family"
    impact = review(site, alpha, "alpha-designer", "alpha", {"version": 2})
    assert_review_catalog(impact, "asset", 1, [1, 2])
    assert "impact" in impact or any(
        key in impact for key in ("added", "removed", "options_added", "from_version", "to_version")
    ), "core-review {version:n} did not add impact"

    denied_cases = [
        (cookies["alpha-viewer"], "alpha-viewer", "alpha", {403}),
        (cookies["alpha-admin"], "alpha-admin", "alpha", {403}),
        (cookies["plain-designer"], "plain-designer", "plain", {403, 409}),
        (cookies["beta-designer"], "beta-designer", "beta", {200}),
    ]
    for cookie, user, app, allowed in denied_cases:
        response = site.client.request(
            "POST",
            "/api/core-review",
            cookie=cookie,
            body={},
            extra_headers=scope(user, app),
        )
        if 200 in allowed:
            assert response.status == 200, f"{user} bound review failed"
            payload = response.json()
            assert payload.get("core") == "asset"
            assert "device" not in json.dumps(payload)
        else:
            assert response.status in allowed, f"{user} core-review returned {response.status}"

    wrong_scope = site.client.request(
        "POST",
        "/api/core-review",
        cookie=alpha,
        body={},
        extra_headers=scope("beta-designer", "beta"),
    )
    assert wrong_scope.status == 412, "mismatched scope was not refused"

    anonymous = site.client.request("POST", "/api/core-review", body={}, origin=site.origin)
    assert anonymous.status in {401, 403}

    for path in ("/api/cores", "/api/core-list", "/api/core-review", "/api/core"):
        catalog = site.client.request("GET", path, cookie=alpha, origin=None)
        assert catalog.status in {404, 405, 422}, f"GET {path} exposed a catalog ({catalog.status})"


def run(exe: str, root: Path) -> None:
    validate_fixtures()
    tls = root / "tls"
    tls.mkdir()
    ca = WEB["write_ca"](tls)
    context = WEB["ssl_context"](ca)
    vendor = Instance(exe, root, VENDOR, VENDOR_HOST, ca, context)
    site = Instance(exe, root, SITE, SITE_HOST, ca, context)
    clash = Instance(exe, root, "clash", "clash.test", ca, context)

    vendor.init()
    site.init()
    clash.init()
    vendor.issue("vendor-designer", "designer", "vendor")
    for app in ("alpha", "beta", "gamma"):
        site.issue(f"{app}-designer", "designer", app)
    site.issue("alpha-viewer", "viewer", "alpha")
    site.issue("alpha-admin", "app-admin", "alpha")
    site.issue("plain-designer", "designer", "plain")

    vendor.start()
    site.start()
    try:
        seed_app(vendor.client, login(vendor.client, vendor.keys["vendor-designer"]), "vendor", "vendor-designer")
        for app in ("alpha", "beta", "gamma", "plain"):
            seed_app(
                site.client,
                login(site.client, site.keys[f"{app}-designer"]),
                app,
                f"{app}-designer",
            )

        vendor.publish(root, ASSET_V1)
        vendor.publish(root, ASSET_V2)
        vendor.publish(root, DEVICE_V1)
        vendor.bind("vendor", "asset", 1)
        vendor.operator("layer-grant", "vendor-designer", "vendor", "LOC")
        vendor.operator("layer-grant", "vendor-designer", "vendor", "CUS")
        vendor_cookie = login(vendor.client, vendor.keys["vendor-designer"])
        loc = form_of(vendor, vendor_cookie, "LOC")
        loc["fields"].append({"label": "Local note", "kind": "text", "required": False})
        edit_layer(vendor, vendor_cookie, "vendor", "LOC", loc)
        exported_v1, raw_v1 = vendor.export("asset", 1)
        exported_v2, raw_v2 = vendor.export("asset", 2)
        exported_device, raw_device = vendor.export("device", 1)
        for package, raw in (
            (exported_v1, raw_v1),
            (exported_v2, raw_v2),
            (exported_device, raw_device),
        ):
            assert_no_tenant_state(package, raw)
        vendor_before = snapshot(vendor.db)

        pkg_v1 = root / "export-asset-v1.json"
        pkg_v2 = root / "export-asset-v2.json"
        pkg_device = root / "export-device-v1.json"
        pkg_v1.write_text(raw_v1, encoding="utf-8")
        pkg_v2.write_text(raw_v2, encoding="utf-8")
        pkg_device.write_text(raw_device, encoding="utf-8")

        clash.publish(root, ASSET_V1_CLASH)
        clash_before = snapshot(clash.db)
        clash.import_file(pkg_v1, success=False)
        assert snapshot(clash.db)["cores"] == clash_before["cores"], "colliding import mutated cores"
        clash.import_file(pkg_device)
        clash_cores = {(name, version) for name, version, _body in snapshot(clash.db)["cores"]}
        assert ("asset", 1) in clash_cores and ("device", 1) in clash_cores
        clash.publish(root, ASSET_V2_CLASH)
        clash.import_file(pkg_v2, success=False)
        break_path = root / "asset-v3-break.json"
        break_path.write_text(json.dumps(ASSET_V3_BREAK), encoding="utf-8")
        clash.import_file(break_path, success=False)

        # A good package padded past 4 MiB: only its size is wrong.
        oversize = root / "oversize-asset-v1.json"
        oversize.write_bytes(raw_v1.encode("utf-8").ljust(4 * 1024 * 1024 + 1))
        listed_before = site.operator("core-list")
        refused = site.import_file(oversize, success=False)
        assert "4 MiB" in refused.stderr, "oversize package was not refused for its size"
        assert site.operator("core-list") == listed_before, "oversize import changed core-list"

        site.import_file(pkg_v1)
        imported_once = snapshot(site.db)
        site.import_file(pkg_v1)
        assert snapshot(site.db)["cores"] == imported_once["cores"], "exact retry changed stored cores"
        tampered = root / "tampered-asset-v1.json"
        tampered.write_text(json.dumps({**exported_v1, "versions": [ASSET_V1_CLASH]}), encoding="utf-8")
        site.import_file(tampered, success=False)
        assert snapshot(site.db)["cores"] == imported_once["cores"], "tampered retry mutated cores"
        site.import_file(pkg_device)
        site.import_file(pkg_v2)
        site.import_file(pkg_v2)
        tampered_v2 = root / "tampered-asset-v2.json"
        tampered_v2.write_text(json.dumps({**exported_v2, "versions": [ASSET_V1, ASSET_V2_CLASH]}), encoding="utf-8")
        site.import_file(tampered_v2, success=False)
        listed = site.operator("core-list")
        families = {(item["core"], item["version"]) for item in listed["cores"]}
        assert {("asset", 1), ("asset", 2), ("device", 1)} <= families

        cookies = {
            user: login(site.client, key)
            for user, key in site.keys.items()
        }
        for app in ("alpha", "beta", "gamma"):
            site.bind(app, "asset", 1)
            assert form_of(site, cookies[f"{app}-designer"])["layers"]["version"] == 1

        site.operator("layer-grant", "alpha-designer", "alpha", "LOC")
        site.operator("layer-grant", "alpha-designer", "alpha", "CUS")
        loc = form_of(site, cookies["alpha-designer"], "LOC")
        loc["fields"].append({"label": "Local note", "kind": "text", "required": False})
        edit_layer(site, cookies["alpha-designer"], "alpha", "LOC", loc)
        dev = form_of(site, cookies["alpha-designer"], "DEV")
        dev["fields"].append({"label": "Designer note", "kind": "text", "required": False})
        edit_layer(site, cookies["alpha-designer"], "alpha", "DEV", dev)
        cus = form_of(site, cookies["alpha-designer"], "CUS")
        field = next(item for item in cus["fields"] if item["id"] == "isv.asset.state")
        field["label"] = "Customer state"
        field["options"].append("Reserved")
        edit_layer(site, cookies["alpha-designer"], "alpha", "CUS", cus)

        check_review_denials(site, cookies)

        beta_before = form_of(site, cookies["beta-designer"])
        gamma_before = form_of(site, cookies["gamma-designer"])
        site_before_change = snapshot(site.db)
        site.change_preview("alpha", "asset", 2)
        assert form_of(site, cookies["alpha-designer"])["layers"]["version"] == 1
        assert snapshot(site.db)["bindings"] == site_before_change["bindings"]
        stale = site.change_preview("alpha", "asset", 2)
        changed = form_of(site, cookies["alpha-designer"], "DEV")
        changed["title"] = "Alpha display"
        edit_layer(site, cookies["alpha-designer"], "alpha", "DEV", changed)
        after_edit = form_of(site, cookies["alpha-designer"])
        site.change_apply(stale["token"], success=False)
        assert form_of(site, cookies["alpha-designer"]) == after_edit, "stale apply changed the form"

        fresh = site.change_preview("alpha", "asset", 2)
        site.change_apply(fresh["token"])
        site.change_apply(fresh["token"], success=False)
        alpha = form_of(site, cookies["alpha-designer"])
        assert alpha["layers"]["version"] == 2
        labels = {item["label"]: item for item in alpha["fields"]}
        assert labels["Customer state"]["id"] == "isv.asset.state"
        assert "Retired" in labels["Customer state"]["options"]
        assert "Reserved" in labels["Customer state"]["options"]
        assert labels["Checked on"]["id"] == "isv.asset.checked"
        assert alpha["layers"]["owners"][labels["Local note"]["id"]] == "LOC"
        assert alpha["layers"]["owners"][labels["Designer note"]["id"]] == "DEV"
        assert form_of(site, cookies["beta-designer"]) == beta_before, "upgrade changed another app"
        assert form_of(site, cookies["gamma-designer"]) == gamma_before, "upgrade changed gamma"
        vendor.change_apply(fresh["token"], success=False)

        upgraded_review = review(site, cookies["alpha-designer"], "alpha-designer", "alpha", {})
        assert_review_catalog(upgraded_review, "asset", 2, [1, 2])

        rollback_preview = site.change_preview("alpha", "asset", 1)
        site.change_apply(rollback_preview["token"])
        rolled = form_of(site, cookies["alpha-designer"])
        assert rolled["layers"]["version"] == 1
        rolled_labels = {item["label"]: item for item in rolled["fields"]}
        assert "Checked on" not in rolled_labels
        assert rolled_labels["Customer state"]["label"] == "Customer state"
        assert "Reserved" in rolled_labels["Customer state"]["options"]
        assert "Local note" in rolled_labels and "Designer note" in rolled_labels
        assert form_of(site, cookies["beta-designer"])["layers"]["version"] == 1

        site.change_apply(site.change_preview("gamma", "asset", 2)["token"])
        create_mapped_row(site, cookies["gamma-designer"], "gamma", {"State": "Retired"})
        blocked_preview = site.cli.run(
            ["core-change-preview", *map(str, site.identity), "gamma", "asset", "1"]
        )
        if blocked_preview.returncode == 0:
            token = json.loads(blocked_preview.stdout)["token"]
            site.change_apply(token, success=False)
        else:
            assert blocked_preview.returncode != 0
        assert form_of(site, cookies["gamma-designer"])["layers"]["version"] == 2, (
            "in-use choice rollback changed gamma"
        )

        create_mapped_row(
            site,
            cookies["alpha-designer"],
            "alpha",
            {"Customer state": "Reserved"},
        )
        # Re-upgrade alpha, fill the v2 field, then refuse rollback while it is in use.
        site.change_apply(site.change_preview("alpha", "asset", 2)["token"])
        create_mapped_row(
            site,
            cookies["alpha-designer"],
            "alpha",
            {"Customer state": "New", "Checked on": "2026-12-19"},
        )
        blocked_field = site.cli.run(
            ["core-change-preview", *map(str, site.identity), "alpha", "asset", "1"]
        )
        if blocked_field.returncode == 0:
            site.change_apply(json.loads(blocked_field.stdout)["token"], success=False)
        assert form_of(site, cookies["alpha-designer"])["layers"]["version"] == 2, (
            "in-use field rollback changed alpha"
        )

        intact_before = snapshot(site.db)
        # Records grew after the earlier snapshot; compare current rows to themselves
        # after a no-op exact import retry and a refused replay.
        site.import_file(pkg_v1)
        site.change_apply(fresh["token"], success=False)
        assert_intact(
            site,
            {app: cookies[f"{app}-designer"] for app in ("alpha", "beta", "gamma")},
            intact_before,
            ("alpha", "beta", "gamma"),
        )
        after = snapshot(site.db)
        for name in ("overlays", "history", "views", "principals"):
            if name == "history":
                assert set(intact_before["history"]) <= set(after["history"])
            elif name == "overlays":
                assert after["overlays"] == intact_before["overlays"]
            else:
                assert after[name] == intact_before[name]
        alpha_rows = IDS["all_records"](site.client, cookies["alpha-designer"])
        assert any("Reserved" in (row.get("values") or []) for row in alpha_rows)
        assert any("2026-12-19" in (row.get("values") or []) for row in alpha_rows)

        assert snapshot(vendor.db)["cores"] == vendor_before["cores"]
        assert snapshot(vendor.db)["bindings"] == vendor_before["bindings"]
        assert snapshot(vendor.db)["records"] == vendor_before["records"]
        vendor_form = form_of(vendor, vendor_cookie)
        assert vendor_form["layers"]["version"] == 1
        vendor_families = {
            (item["core"], item["version"]) for item in vendor.operator("core-list")["cores"]
        }
        assert ("asset", 1) in vendor_families
        assert ("device", 1) in vendor_families
    finally:
        vendor.stop()
        site.stop()


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "executable",
        nargs="?",
        type=lambda path: str(Path(path).resolve()),
        help="formalys-web binary for the combined 0.19 build",
    )
    parser.add_argument(
        "--fixtures-only",
        action="store_true",
        help="validate synthetic core fixtures and exit",
    )
    args = parser.parse_args()
    validate_fixtures()
    if args.fixtures_only:
        print("PASS portable core fixtures")
        return
    if not args.executable:
        parser.error("executable is required unless --fixtures-only is set")
    with tempfile.TemporaryDirectory(prefix="formalys-portable-cores-") as work:
        run(args.executable, Path(work))
    print(
        "PASS portable cores: two-instance export/import, collisions, retry, "
        "review denials, upgrade, rollback, in-use limits, isolation"
    )


if __name__ == "__main__":
    try:
        main()
    except AssertionError as error:
        die(str(error) or "assertion failed", 1)
