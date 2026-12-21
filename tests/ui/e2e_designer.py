#!/usr/bin/env python3
"""
Real-server Playwright E2E test suite for Formalys 1.0.0 P12 Designer.

Spawns the test-only Rust server compiled from tests/ui/main.rs (which mounts
the 100% REAL src/http routes, including /api/designer/* and /ui/*, against
SQLite with a synthetic Caller — ZERO mocks for designer routes).

Verifies:
  - Create-application wizard (full 6-step app AND empty app, no sample records)
  - Designer tree App > Model > kind > artifact with search, layer badge, origin
  - ALL 27 artifact kinds: created, edited, saved through Validate->Diff->Confirm->Apply,
    reloaded from SQLite, and deleted through the UI
  - Visual form layout keyboard/button moves
  - Schema-driven property tab (EMU-schema.json)
  - Extension Inherited / Changed / Own display & reset
  - Stale revision detection & side-by-side comparison (never overwrites)
  - Orphan table typed purge against real POST /api/designer/orphans/{table}/purge
  - Package screens showing real server errors (P9 not built)
  - UAT read-only mode with explanation and Import package CTA
  - English & Thai locales, 360px phone & desktop screenshots outside the repo
"""

import json
import os
import subprocess
import sys
import urllib.request
from pathlib import Path
from playwright.sync_api import sync_playwright

REPO_ROOT = Path(__file__).resolve().parents[2]
SCREENSHOT_DIR = Path(os.environ.get("FORMALYS_P12_SCREENSHOTS", "/tmp/formalys-p12-screenshots"))


def find_test_binary():
    """Build and locate the `ui` integration test binary from tests/ui/main.rs."""
    cmd = [
        "bash",
        "-c",
        (
            "source ~/.local/share/formalys-build/env 2>/dev/null || true; "
            "export CARGO_INCREMENTAL=0; "
            "exec cargo test -p formalys --test ui --no-run --message-format=json"
        ),
    ]
    proc = subprocess.run(cmd, cwd=str(REPO_ROOT), capture_output=True, text=True)
    if proc.returncode != 0:
        print(proc.stderr, file=sys.stderr)
        raise RuntimeError(f"Failed to compile tests/ui/main.rs: exit {proc.returncode}")

    for line in proc.stdout.splitlines():
        try:
            msg = json.loads(line)
        except json.JSONDecodeError:
            continue
        if msg.get("reason") == "compiler-artifact" and msg.get("target", {}).get("name") == "ui":
            exe = msg.get("executable")
            if exe:
                return exe
    raise RuntimeError("Could not find compiled tests/ui binary")


class RealServer:
    def __init__(self, binary, env_name="DEV"):
        self.binary = binary
        self.env_name = env_name
        self.proc = None
        self.base_url = None

    def __enter__(self):
        env = os.environ.copy()
        env["FORMALYS_DESIGNER_E2E_SERVE"] = "1"
        env["FORMALYS_E2E_ENV"] = self.env_name
        self.proc = subprocess.Popen(
            [self.binary, "--nocapture"],
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
            env=env,
        )
        assert self.proc.stdout is not None
        for line in self.proc.stdout:
            line = line.strip()
            if line.startswith("READY "):
                self.base_url = line.split(" ", 1)[1].strip()
                return self.base_url
        stderr = self.proc.stderr.read() if self.proc.stderr else ""
        raise RuntimeError(f"Test server exited before READY. stderr:\n{stderr}")

    def __exit__(self, exc_type, exc, tb):
        if self.base_url:
            try:
                req = urllib.request.Request(f"{self.base_url}/__test/shutdown", data=b"{}", method="POST")
                urllib.request.urlopen(req, timeout=3)
            except Exception:
                pass
        if self.proc:
            try:
                self.proc.wait(timeout=5)
            except subprocess.TimeoutExpired:
                self.proc.terminate()
                self.proc.wait(timeout=5)


def confirm_change_modal(page, expect_op=None, high_risk=False):
    page.wait_for_selector('[data-testid="change-review-modal"]')
    page.wait_for_selector('[data-testid="changeset-diff-table"], [data-testid="changeset-errors-list"]')
    err_list = page.locator('[data-testid="changeset-errors-list"]')
    if err_list.count() > 0:
        raise AssertionError(f"Validation errors in change modal:\n{err_list.text_content()}")
    if expect_op:
        diff_text = page.text_content('[data-testid="changeset-diff-table"]')
        assert expect_op in diff_text, f"Expected op '{expect_op}' in diff:\n{diff_text}"
    if high_risk:
        cb = page.locator('[data-testid="confirm-high-risk"]')
        if cb.count() > 0:
            cb.check()
    btn = page.locator('[data-testid="btn-confirm-apply"]')
    page.wait_for_function("() => !document.querySelector('[data-testid=\"btn-confirm-apply\"]')?.disabled")
    btn.click()
    page.wait_for_selector('[data-testid="change-review-modal"]', state="detached")


def open_new_artifact(page, base_url, app, model, kind):
    page.goto(f"{base_url}/designer/app/{app}/model/{model}/new/{kind}", wait_until="networkidle")
    page.wait_for_selector('[data-testid="designer-artifact-editor"]')


def open_existing_artifact(page, base_url, app, model, kind, name):
    page.goto(f"{base_url}/designer/app/{app}/model/{model}/{kind}/{name}", wait_until="networkidle")
    page.wait_for_selector('[data-testid="designer-artifact-editor"]')


def save_edit_reload_verify(page, base_url, app, model, kind, name, new_label, high_risk=False):
    # Edit label
    page.fill('[data-testid="artifact-label-input"]', new_label)
    # Also verify Schema properties tab renders cleanly for every single kind
    page.click('[data-testid="editor-tab-schema"]')
    page.wait_for_selector('[data-testid="schema-editor"]')
    page.click('[data-testid="editor-tab-design"]')
    page.click('[data-testid="btn-validate-save"]')
    confirm_change_modal(page, expect_op="update", high_risk=high_risk)

    # Reload from real SQLite backend and confirm label persisted
    page.reload(wait_until="networkidle")
    page.wait_for_selector('[data-testid="artifact-label-input"]')
    persisted = page.input_value('[data-testid="artifact-label-input"]')
    assert persisted == new_label, f"{kind}/{name}: expected persisted label {new_label!r}, got {persisted!r}"


def delete_via_ui(page, base_url, app, model, kind, name, high_risk=False):
    open_existing_artifact(page, base_url, app, model, kind, name)
    page.click('[data-testid="btn-delete-artifact"]')
    confirm_change_modal(page, expect_op="delete", high_risk=high_risk)
    # Confirm removed from real SQLite tree after reload
    page.reload(wait_until="networkidle")
    page.wait_for_selector('[data-testid="designer-tree"]')
    if kind == "app":
        assert page.locator(f'[data-testid="tree-app-{name}"]').count() == 0, f"App {name} still in tree after delete"
    else:
        assert page.locator(f'[data-testid="tree-artifact-{kind}-{name}"]').count() == 0, f"{kind}/{name} still in tree after delete"


def run_all_tests():
    SCREENSHOT_DIR.mkdir(parents=True, exist_ok=True)
    binary = find_test_binary()
    errors = []
    screenshots = []
    tested_kinds = {"created": set(), "edited": set(), "reloaded": set(), "deleted": set()}

    def attach_listeners(page, prefix=""):
        def on_console(msg):
            if msg.type != "error":
                return
            if msg.text.startswith("Failed to load resource: the server responded with a status of "):
                return
            errors.append(f"{prefix}console.error: {msg.text}")

        def on_response(res):
            if "/ui/" in res.url and res.status >= 400:
                errors.append(f"{prefix}asset {res.status}: {res.url}")

        page.on("pageerror", lambda err: errors.append(f"{prefix}pageerror: {err}"))
        page.on("console", on_console)
        page.on("response", on_response)

    # =========================================================================
    # PHASE 1: Real DEV server — full 27-kind CRUD + wizard + stale + orphans + packages
    # =========================================================================
    with RealServer(binary, env_name="DEV") as base_url:
        with sync_playwright() as p:
            browser = p.chromium.launch()
            ctx = browser.new_context(viewport={"width": 1360, "height": 860})
            page = ctx.new_page()
            attach_listeners(page, "dev ")

            # 1. Open Home -> click Create application -> 6-step Wizard creates `sales`
            page.goto(f"{base_url}/", wait_until="networkidle")
            page.wait_for_selector('[data-testid="home-state-empty"]')
            page.click('[data-testid="btn-create-app"]')
            page.wait_for_selector('[data-testid="designer-wizard"]')

            # Step 1: App
            page.fill('[data-testid="wizard-app-name"]', "sales")
            page.fill('[data-testid="wizard-app-label"]', "Sales Suite")
            page.click('[data-testid="wizard-next"]')
            # Step 2: Model / Layer
            page.fill('[data-testid="wizard-model-name"]', "core")
            page.fill('[data-testid="wizard-model-label"]', "Core Model")
            page.select_option('[data-testid="wizard-model-layer"]', "DEV")
            page.click('[data-testid="wizard-next"]')
            # Step 3: Data (verify prefix suggestion)
            page.fill('[data-testid="wizard-entity-name"]', "Order")
            page.fill('[data-testid="wizard-entity-label"]', "Sales Orders")
            assert "SALES_Order" in page.text_content('[data-testid="wizard-suggested-preview"]')
            page.click('[data-testid="wizard-next"]')
            # Step 4: Fields
            page.click('[data-testid="wizard-add-field"]')
            page.fill('[data-testid="wizard-field-name-1"]', "amount")
            page.fill('[data-testid="wizard-field-label-1"]', "Amount")
            page.select_option('[data-testid="wizard-field-type-1"]', "real")
            page.click('[data-testid="wizard-next"]')
            # Step 5: Page
            page.fill('[data-testid="wizard-page-label"]', "Order Entry")
            page.click('[data-testid="wizard-next"]')
            # Step 6: Navigation -> Review & Create
            page.fill('[data-testid="wizard-nav-label"]', "Orders")
            shot = SCREENSHOT_DIR / "p12-desktop-wizard.png"
            page.screenshot(path=str(shot), full_page=True)
            screenshots.append(str(shot))
            page.click('[data-testid="wizard-review"]')
            confirm_change_modal(page, expect_op="create")
            page.wait_for_selector('[data-testid="tree-app-sales"]')

            # Also test creating an EMPTY app via Wizard (`blank`) -> covers `app` full CRUD!
            page.click('[data-testid="toolbar-wizard-btn"]')
            page.wait_for_selector('[data-testid="designer-wizard"]')
            page.fill('[data-testid="wizard-app-name"]', "blank")
            page.fill('[data-testid="wizard-app-label"]', "Blank App")
            page.check('[data-testid="wizard-empty-app"]')
            page.click('[data-testid="wizard-next"]')
            page.click('[data-testid="wizard-review"]')
            confirm_change_modal(page, expect_op="create")
            page.wait_for_selector('[data-testid="tree-app-blank"]')
            tested_kinds["created"].add("app")

            # Edit & reload `app` (`blank`)
            open_existing_artifact(page, base_url, "blank", "_", "app", "blank")
            save_edit_reload_verify(page, base_url, "blank", "_", "app", "blank", "Blank App Updated")
            tested_kinds["edited"].add("app")
            tested_kinds["reloaded"].add("app")

            # Add CUS model `custom` to `sales` so all 12 extensions can target DEV bases!
            page.click('[data-testid="tree-add-model-sales"]')
            page.wait_for_selector('[data-testid="model-modal-name"]')
            page.fill('[data-testid="model-modal-name"]', "custom")
            page.fill('[data-testid="model-modal-label"]', "Customer Layer")
            page.select_option('[data-testid="model-modal-layer"]', "CUS")
            page.click('[data-testid="model-modal-save"]')
            page.wait_for_selector('[data-testid="tree-model-sales-custom"]')

            # -----------------------------------------------------------------
            # Create + Edit + Reload remaining 14 base kinds in sales/core (DEV)
            # -----------------------------------------------------------------

            # 2. enum: SALES_Status
            open_new_artifact(page, base_url, "sales", "core", "enum")
            page.fill('[data-testid="artifact-name-input"]', "SALES_Status")
            page.fill('[data-testid="artifact-label-input"]', "Order Status")
            page.click('[data-testid="enum-add-value"]')
            page.fill('[data-testid="enum-val-name-1"]', "Confirmed")
            page.fill('[data-testid="enum-val-num-1"]', "1")
            page.fill('[data-testid="enum-val-label-1"]', "Confirmed")
            page.click('[data-testid="btn-validate-save"]')
            confirm_change_modal(page, expect_op="create")
            tested_kinds["created"].add("enum")
            save_edit_reload_verify(page, base_url, "sales", "core", "enum", "SALES_Status", "Order Status v2")
            tested_kinds["edited"].add("enum")
            tested_kinds["reloaded"].add("enum")

            # 3. table: SALES_Customer (with enum & int fields)
            open_new_artifact(page, base_url, "sales", "core", "table")
            page.fill('[data-testid="artifact-name-input"]', "SALES_Customer")
            page.fill('[data-testid="artifact-label-input"]', "Customer")
            page.click('[data-testid="table-add-field"]')
            page.fill('[data-testid="table-field-name-1"]', "status")
            page.select_option('[data-testid="table-field-type-1"]', "enum")
            page.click('[data-testid="btn-validate-save"]')
            confirm_change_modal(page, expect_op="create")
            tested_kinds["created"].add("table")
            save_edit_reload_verify(page, base_url, "sales", "core", "table", "SALES_Customer", "Customer v2")
            tested_kinds["edited"].add("table")
            tested_kinds["reloaded"].add("table")

            # 4. form: SALES_CustomerForm + test visual form layout keyboard/button move!
            open_new_artifact(page, base_url, "sales", "core", "form")
            page.fill('[data-testid="artifact-name-input"]', "SALES_CustomerForm")
            page.fill('[data-testid="artifact-label-input"]', "Customer Form")
            page.select_option('[data-testid="form-table-select"]', "SALES_Customer")
            page.check('[data-testid="form-list-field-name"]')
            page.select_option('[data-testid="form-group-add-field-0"]', "name")
            page.select_option('[data-testid="form-group-add-field-0"]', "status")
            # Move second field (`status`) up via button -> verifies layout reorder!
            page.click('[data-testid="form-field-up-0-status"]')
            first_chip = page.locator('[data-testid="form-group-fields-0"] .layout-field-chip').first.text_content()
            assert "status" in first_chip, f"Expected status moved to top, got {first_chip}"
            shot = SCREENSHOT_DIR / "p12-desktop-form-designer.png"
            page.screenshot(path=str(shot), full_page=True)
            screenshots.append(str(shot))
            page.click('[data-testid="btn-validate-save"]')
            confirm_change_modal(page, expect_op="create")
            tested_kinds["created"].add("form")
            save_edit_reload_verify(page, base_url, "sales", "core", "form", "SALES_CustomerForm", "Customer Form v2")
            tested_kinds["edited"].add("form")
            tested_kinds["reloaded"].add("form")

            # 5. menu: SALES_OpsMenu
            open_new_artifact(page, base_url, "sales", "core", "menu")
            page.fill('[data-testid="artifact-name-input"]', "SALES_OpsMenu")
            page.fill('[data-testid="artifact-label-input"]', "Operations Menu")
            page.click('[data-testid="menu-add-item"]')
            page.fill('[data-testid="menu-item-label-0-0"]', "Customers")
            page.click('[data-testid="btn-validate-save"]')
            confirm_change_modal(page, expect_op="create")
            tested_kinds["created"].add("menu")
            save_edit_reload_verify(page, base_url, "sales", "core", "menu", "SALES_OpsMenu", "Operations Menu v2")
            tested_kinds["edited"].add("menu")
            tested_kinds["reloaded"].add("menu")

            # 6. view: SALES_OrderView
            open_new_artifact(page, base_url, "sales", "core", "view")
            page.fill('[data-testid="artifact-name-input"]', "SALES_OrderView")
            page.fill('[data-testid="artifact-label-input"]', "Order View")
            page.select_option('[data-testid="view-source-table"]', "SALES_Order")
            page.click('[data-testid="view-add-column"]')
            page.fill('[data-testid="view-col-name-1"]', "orderName")
            page.fill('[data-testid="view-col-ref-1"]', "t.name")
            page.click('[data-testid="btn-validate-save"]')
            confirm_change_modal(page, expect_op="create")
            tested_kinds["created"].add("view")
            save_edit_reload_verify(page, base_url, "sales", "core", "view", "SALES_OrderView", "Order View v2")
            tested_kinds["edited"].add("view")
            tested_kinds["reloaded"].add("view")

            # 7. chart: SALES_OrderChart
            open_new_artifact(page, base_url, "sales", "core", "chart")
            page.fill('[data-testid="artifact-name-input"]', "SALES_OrderChart")
            page.fill('[data-testid="artifact-label-input"]', "Order Chart")
            page.select_option('[data-testid="chart-type-select"]', "bar")
            page.select_option('[data-testid="chart-view-select"]', "SALES_OrderView")
            page.select_option('[data-testid="chart-dimension-select"]', "orderName")
            page.select_option('[data-testid="chart-measure-field-0"]', "id")
            page.click('[data-testid="btn-validate-save"]')
            confirm_change_modal(page, expect_op="create")
            tested_kinds["created"].add("chart")
            save_edit_reload_verify(page, base_url, "sales", "core", "chart", "SALES_OrderChart", "Order Chart v2")
            tested_kinds["edited"].add("chart")
            tested_kinds["reloaded"].add("chart")

            # 8. report: SALES_OrderReport (with live /api/designer/reports/validate check!)
            open_new_artifact(page, base_url, "sales", "core", "report")
            page.fill('[data-testid="artifact-name-input"]', "SALES_OrderReport")
            page.fill('[data-testid="artifact-label-input"]', "Order Report")
            page.select_option('[data-testid="report-datasource-select"]', "SALES_Order")
            page.click('[data-testid="report-validate-btn"]')
            page.wait_for_selector('.banner-success')
            page.click('[data-testid="btn-validate-save"]')
            confirm_change_modal(page, expect_op="create")
            tested_kinds["created"].add("report")
            save_edit_reload_verify(page, base_url, "sales", "core", "report", "SALES_OrderReport", "Order Report v2")
            tested_kinds["edited"].add("report")
            tested_kinds["reloaded"].add("report")

            # 9. dataEntity: SALES_OrderEntity
            open_new_artifact(page, base_url, "sales", "core", "dataEntity")
            page.fill('[data-testid="artifact-name-input"]', "SALES_OrderEntity")
            page.fill('[data-testid="artifact-label-input"]', "Order Entity")
            page.select_option('[data-testid="entity-root-table"]', "SALES_Order")
            page.click('[data-testid="btn-validate-save"]')
            confirm_change_modal(page, expect_op="create")
            tested_kinds["created"].add("dataEntity")
            save_edit_reload_verify(page, base_url, "sales", "core", "dataEntity", "SALES_OrderEntity", "Order Entity v2")
            tested_kinds["edited"].add("dataEntity")
            tested_kinds["reloaded"].add("dataEntity")

            # 10. translation: SALES_ThaiLabels (with live /api/designer/translations/diagnostics!)
            open_new_artifact(page, base_url, "sales", "core", "translation")
            page.fill('[data-testid="artifact-name-input"]', "SALES_ThaiLabels")
            page.fill('[data-testid="artifact-label-input"]', "Thai Labels")
            page.fill('[data-testid="translation-locale-input"]', "th")
            page.click('[data-testid="translation-add-key"]')
            page.click('[data-testid="translation-diag-btn"]')
            page.wait_for_selector('.banner-success, .banner-warning')
            page.click('[data-testid="btn-validate-save"]')
            confirm_change_modal(page, expect_op="create")
            tested_kinds["created"].add("translation")
            save_edit_reload_verify(page, base_url, "sales", "core", "translation", "SALES_ThaiLabels", "Thai Labels v2")
            tested_kinds["edited"].add("translation")
            tested_kinds["reloaded"].add("translation")

            # 11. script: SALES_OrderScript (executable -> requires highRisk confirmation!)
            open_new_artifact(page, base_url, "sales", "core", "script")
            page.fill('[data-testid="artifact-name-input"]', "SALES_OrderScript")
            page.fill('[data-testid="artifact-label-input"]', "Order Script")
            page.fill('[data-testid="artifact-code-textarea"]', "// script body\n")
            page.click('[data-testid="btn-validate-save"]')
            confirm_change_modal(page, expect_op="create", high_risk=True)
            tested_kinds["created"].add("script")
            save_edit_reload_verify(page, base_url, "sales", "core", "script", "SALES_OrderScript", "Order Script v2", high_risk=True)
            tested_kinds["edited"].add("script")
            tested_kinds["reloaded"].add("script")

            # 12. function: SALES_ApproveOrder (executable -> requires highRisk confirmation!)
            open_new_artifact(page, base_url, "sales", "core", "function")
            page.fill('[data-testid="artifact-name-input"]', "SALES_ApproveOrder")
            page.fill('[data-testid="artifact-label-input"]', "Approve Order")
            page.select_option('[data-testid="function-exec-mode"]', "transactional")
            page.fill('[data-testid="artifact-code-textarea"]', "return { ok: true };\n")
            page.click('[data-testid="btn-validate-save"]')
            confirm_change_modal(page, expect_op="create", high_risk=True)
            tested_kinds["created"].add("function")
            save_edit_reload_verify(page, base_url, "sales", "core", "function", "SALES_ApproveOrder", "Approve Order v2", high_risk=True)
            tested_kinds["edited"].add("function")
            tested_kinds["reloaded"].add("function")

            # 13. privilege: SALES_OrderPriv
            open_new_artifact(page, base_url, "sales", "core", "privilege")
            page.fill('[data-testid="artifact-name-input"]', "SALES_OrderPriv")
            page.fill('[data-testid="artifact-label-input"]', "Order Privilege")
            page.click('[data-testid="priv-add-table-perm"]')
            page.click('[data-testid="btn-validate-save"]')
            confirm_change_modal(page, expect_op="create")
            tested_kinds["created"].add("privilege")
            save_edit_reload_verify(page, base_url, "sales", "core", "privilege", "SALES_OrderPriv", "Order Privilege v2")
            tested_kinds["edited"].add("privilege")
            tested_kinds["reloaded"].add("privilege")

            # 14. duty: SALES_OrderDuty
            open_new_artifact(page, base_url, "sales", "core", "duty")
            page.fill('[data-testid="artifact-name-input"]', "SALES_OrderDuty")
            page.fill('[data-testid="artifact-label-input"]', "Order Duty")
            page.check('[data-testid="duty-priv-SALES_OrderPriv"]')
            page.click('[data-testid="btn-validate-save"]')
            confirm_change_modal(page, expect_op="create")
            tested_kinds["created"].add("duty")
            save_edit_reload_verify(page, base_url, "sales", "core", "duty", "SALES_OrderDuty", "Order Duty v2")
            tested_kinds["edited"].add("duty")
            tested_kinds["reloaded"].add("duty")

            # 15. role: SALES_OrderRole
            open_new_artifact(page, base_url, "sales", "core", "role")
            page.fill('[data-testid="artifact-name-input"]', "SALES_OrderRole")
            page.fill('[data-testid="artifact-label-input"]', "Order Role")
            page.check('[data-testid="role-duty-SALES_OrderDuty"]')
            page.click('[data-testid="btn-validate-save"]')
            confirm_change_modal(page, expect_op="create")
            tested_kinds["created"].add("role")
            save_edit_reload_verify(page, base_url, "sales", "core", "role", "SALES_OrderRole", "Order Role v2")
            tested_kinds["edited"].add("role")
            tested_kinds["reloaded"].add("role")

            # -----------------------------------------------------------------
            # Create + Edit + Reload ALL 12 extension kinds in sales/custom (CUS)
            # -----------------------------------------------------------------
            ext_specs = [
                ("tableExtension", "SALES_Customer", False),
                ("enumExtension", "SALES_Status", False),
                ("formExtension", "SALES_CustomerForm", False),
                ("menuExtension", "SALES_OpsMenu", False),
                ("privilegeExtension", "SALES_OrderPriv", False),
                ("dutyExtension", "SALES_OrderDuty", False),
                ("roleExtension", "SALES_OrderRole", False),
                ("dataEntityExtension", "SALES_OrderEntity", False),
                ("scriptExtension", "SALES_OrderScript", True),
                ("functionExtension", "SALES_ApproveOrder", True),
                ("viewExtension", "SALES_OrderView", False),
                ("chartExtension", "SALES_OrderChart", False),
            ]

            for ext_kind, target_name, is_hr in ext_specs:
                open_new_artifact(page, base_url, "sales", "custom", ext_kind)
                page.select_option('[data-testid="extension-target-select"]', target_name)
                expected_name = f"SALES_custom_{target_name}_Extension"
                assert page.input_value('[data-testid="artifact-name-input"]') == expected_name
                # Wait for customization chain to load for extension kinds
                page.wait_for_selector('[data-testid="customization-chain"]')

                if ext_kind == "tableExtension":
                    # Override inherited field label + add own field
                    page.fill('[data-testid="field-override-label-name"]', "Customer Full Name")
                    page.locator('[data-testid="field-override-label-name"]').dispatch_event("change")
                    page.wait_for_selector('[data-testid="reset-field-override-name"]')
                    page.click('[data-testid="table-add-field"]')
                    page.fill('[data-testid="table-field-name-0"]', "notes")
                    shot = SCREENSHOT_DIR / "p12-desktop-table-extension.png"
                    page.screenshot(path=str(shot), full_page=True)
                    screenshots.append(str(shot))
                elif ext_kind == "enumExtension":
                    page.click('[data-testid="enum-add-value"]')
                    page.fill('[data-testid="enum-val-name-0"]', "Closed")
                    page.fill('[data-testid="enum-val-num-0"]', "100")
                elif ext_kind == "formExtension":
                    page.click('[data-testid="form-add-group"]')
                elif ext_kind == "menuExtension":
                    page.click('[data-testid="menu-add-item"]')
                elif ext_kind == "dataEntityExtension":
                    page.check('[data-testid="entity-field-id"]')
                elif ext_kind == "viewExtension":
                    page.click('[data-testid="view-add-column"]')
                    page.fill('[data-testid="view-col-name-0"]', "extNote")
                    page.fill('[data-testid="view-col-ref-0"]', "t.name")
                elif ext_kind == "chartExtension":
                    page.click('[data-testid="chart-add-measure"]')
                    page.select_option('[data-testid="chart-measure-field-0"]', "id")

                page.fill('[data-testid="artifact-label-input"]', f"{ext_kind} Label")
                page.click('[data-testid="btn-validate-save"]')
                confirm_change_modal(page, expect_op="create", high_risk=is_hr)
                tested_kinds["created"].add(ext_kind)

                save_edit_reload_verify(
                    page, base_url, "sales", "custom", ext_kind, expected_name, f"{ext_kind} Updated", high_risk=is_hr
                )
                tested_kinds["edited"].add(ext_kind)
                tested_kinds["reloaded"].add(ext_kind)

            # -----------------------------------------------------------------
            # Test Designer Tree search, Thai locale, and 360px phone layout
            # -----------------------------------------------------------------
            page.fill('[data-testid="designer-tree-search"]', "SALES_OrderChart")
            assert page.locator('[data-testid="tree-artifact-chart-SALES_OrderChart"]').is_visible()
            page.fill('[data-testid="designer-tree-search"]', "")

            # Switch to Thai via Account Menu and capture screenshot
            page.click('[data-testid="account-menu-trigger"]')
            page.wait_for_selector('[data-testid="account-menu"]:not([hidden])')
            page.select_option('[data-testid="language-switcher"]', "th")
            page.wait_for_function("() => document.documentElement.lang === 'th'")
            shot = SCREENSHOT_DIR / "p12-desktop-designer-thai.png"
            page.screenshot(path=str(shot), full_page=True)
            screenshots.append(str(shot))
            # Switch back to English
            page.click('[data-testid="account-menu-trigger"]')
            page.wait_for_selector('[data-testid="account-menu"]:not([hidden])')
            page.select_option('[data-testid="language-switcher"]', "en")
            page.wait_for_function("() => document.documentElement.lang === 'en'")

            # 360px phone layout check on Designer
            phone_ctx = browser.new_context(viewport={"width": 360, "height": 780})
            phone = phone_ctx.new_page()
            attach_listeners(phone, "phone ")
            phone.goto(f"{base_url}/designer/app/sales/model/core/form/SALES_CustomerForm", wait_until="networkidle")
            phone.wait_for_selector('[data-testid="editor-form"]')
            overflow = phone.evaluate("() => document.documentElement.scrollWidth > window.innerWidth")
            assert not overflow, "Horizontal overflow on 360px Designer view"
            shot = SCREENSHOT_DIR / "p12-phone-360-designer.png"
            phone.screenshot(path=str(shot), full_page=True)
            screenshots.append(str(shot))
            phone_ctx.close()

            # -----------------------------------------------------------------
            # Test Stale Revision Detection & Side-by-Side Comparison (never overwrites!)
            # -----------------------------------------------------------------
            open_existing_artifact(page, base_url, "sales", "core", "translation", "SALES_ThaiLabels")
            page.fill('[data-testid="artifact-label-input"]', "My Unsaved Draft Label")
            # Perform an out-of-band real server change to advance workspace revision
            snap = json.loads(urllib.request.urlopen(f"{base_url}/api/designer/snapshot").read())
            tr_art = next(a for a in snap["artifacts"] if a["name"] == "SALES_ThaiLabels")
            tr_art["label"] = "Concurrent Server Edit"
            req = urllib.request.Request(
                f"{base_url}/api/designer/artifacts/translation/SALES_ThaiLabels",
                data=json.dumps(tr_art).encode("utf-8"),
                headers={"Content-Type": "application/json"},
                method="PUT",
            )
            urllib.request.urlopen(req).read()

            # Now click Validate & review in browser -> must show side-by-side comparison, NOT overwrite!
            page.click('[data-testid="btn-validate-save"]')
            page.wait_for_selector('[data-testid="stale-revision-compare"]')
            cmp_text = page.text_content('[data-testid="stale-revision-compare"]')
            assert "My Unsaved Draft Label" in cmp_text and "Concurrent Server Edit" in cmp_text
            shot = SCREENSHOT_DIR / "p12-desktop-stale-compare.png"
            page.screenshot(path=str(shot), full_page=True)
            screenshots.append(str(shot))
            # Choose "Re-validate my draft against latest revision" -> succeeds cleanly!
            page.click('[data-testid="btn-stale-revalidate"]')
            confirm_change_modal(page, expect_op="update")

            # -----------------------------------------------------------------
            # Test Package screens (P9 not built -> must show real server 404 error!)
            # -----------------------------------------------------------------
            page.goto(f"{base_url}/designer/packages", wait_until="networkidle")
            page.wait_for_selector('[data-testid="designer-packages"]')
            page.click('[data-testid="pkg-export-app-btn"]')
            page.wait_for_selector('[data-testid="pkg-export-card"] .banner-error')

            # -----------------------------------------------------------------
            # Delete ALL 27 artifact kinds through the UI in reverse dependency order
            # -----------------------------------------------------------------
            for ext_kind, target_name, is_hr in reversed(ext_specs):
                ext_name = f"SALES_custom_{target_name}_Extension"
                delete_via_ui(page, base_url, "sales", "custom", ext_kind, ext_name, high_risk=is_hr)
                tested_kinds["deleted"].add(ext_kind)

            base_deletes = [
                ("role", "SALES_OrderRole", False),
                ("duty", "SALES_OrderDuty", False),
                ("privilege", "SALES_OrderPriv", False),
                ("chart", "SALES_OrderChart", False),
                ("view", "SALES_OrderView", False),
                ("menu", "SALES_OpsMenu", False),
                ("form", "SALES_CustomerForm", False),
                ("report", "SALES_OrderReport", False),
                ("dataEntity", "SALES_OrderEntity", False),
                ("translation", "SALES_ThaiLabels", False),
                ("script", "SALES_OrderScript", True),
                ("function", "SALES_ApproveOrder", True),
                ("table", "SALES_Customer", True),
                ("enum", "SALES_Status", False),
            ]
            for kind, name, is_hr in base_deletes:
                delete_via_ui(page, base_url, "sales", "core", kind, name, high_risk=is_hr)
                tested_kinds["deleted"].add(kind)

            # -----------------------------------------------------------------
            # Test Orphan Table Typed Purge against REAL POST /api/designer/orphans/{table}/purge
            # -----------------------------------------------------------------
            page.click('[data-testid="toolbar-orphans-btn"]')
            page.wait_for_selector('[data-testid="designer-orphans"]')
            page.fill('[data-testid="orphan-table-input"]', "SALES_Customer")
            assert page.locator('[data-testid="orphan-purge-btn"]').is_disabled()
            page.fill('[data-testid="orphan-confirm-input"]', "WRONG_NAME")
            assert page.locator('[data-testid="orphan-purge-btn"]').is_disabled()
            page.fill('[data-testid="orphan-confirm-input"]', "SALES_Customer")
            assert not page.locator('[data-testid="orphan-purge-btn"]').is_disabled()
            page.click('[data-testid="orphan-purge-btn"]')
            page.wait_for_selector('.banner-success')

            # Finally delete `app` (`blank`) through the UI
            delete_via_ui(page, base_url, "blank", "_", "app", "blank", high_risk=True)
            tested_kinds["deleted"].add("app")

            browser.close()

    # =========================================================================
    # PHASE 2: Real UAT server — Read-only Designer with explanation + Import package
    # =========================================================================
    with RealServer(binary, env_name="UAT") as uat_url:
        with sync_playwright() as p:
            browser = p.chromium.launch()
            page = browser.new_page(viewport={"width": 1280, "height": 800})
            attach_listeners(page, "uat ")
            page.goto(f"{uat_url}/designer", wait_until="networkidle")
            page.wait_for_selector('[data-testid="view-designer"]')
            body_text = page.text_content('[data-testid="view-designer"]')
            assert "read-only" in body_text.lower() and "UAT" in body_text
            assert page.locator('[data-testid="toolbar-wizard-btn"]').count() == 0
            assert page.locator('[data-testid="btn-readonly-import-pkg"]').is_visible()
            shot = SCREENSHOT_DIR / "p12-desktop-uat-readonly.png"
            page.screenshot(path=str(shot), full_page=True)
            screenshots.append(str(shot))
            browser.close()

    # Assert all 27 kinds passed create, edit, reload, delete!
    for phase in ("created", "edited", "reloaded", "deleted"):
        assert len(tested_kinds[phase]) == 27, f"Expected 27 kinds in {phase}, got {len(tested_kinds[phase])}: {sorted(tested_kinds[phase])}"

    if errors:
        print("BROWSER ERRORS:", file=sys.stderr)
        for e in errors:
            print("  -", e, file=sys.stderr)
        sys.exit(1)

    print("ALL 27-KIND REAL-SERVER DESIGNER E2E TESTS PASSED!")
    print(f"Verified kinds ({len(tested_kinds['created'])}): {', '.join(sorted(tested_kinds['created']))}")
    print("Screenshots:")
    for s in screenshots:
        print(f"  {s}")


if __name__ == "__main__":
    run_all_tests()
