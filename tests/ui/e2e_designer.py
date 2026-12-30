#!/usr/bin/env python3
"""
Real-server Playwright E2E test suite for Formalys 1.0.0 Designer (P12 + C1–C9 + P12c).

Spawns the test-only Rust server compiled from tests/ui/main.rs using the per-worktree
target directory ($CARGO_TARGET_DIR ending in target-w3), mounting 100% REAL
src/http routes (/api/designer/* and /ui/*) against SQLite.

Verifies:
  - Create-application wizard (full 6-step app AND empty app, label->name auto-suggestion,
    field-name regex validation, non-boolean titleField, no sample records)
  - Plain-language Designer (C1–C9): plain kind names, Details disclosure, Design + Advanced tabs,
    Show system fields toggle, Form live preview using field labels, per-env DEV/UAT start page
    with single main action, grouped +Add palette (6 categories), 360px list/editor view with Back
  - ALL 27 artifact kinds: created, edited on a KIND-SPECIFIC PROPERTY (P12 #7, not just label!),
    saved through Validate -> Diff -> Confirm -> Apply, reloaded from SQLite, verified that the
    kind-specific property persisted, and deleted through the UI
  - P12 #1 Stale conflict field-by-field merge: concurrent server edit SURVIVES!
  - P12 #3 Form actions (function/report/picker), #4 formExtension inherited listFields disabled,
    #5 dataEntityExtension inherited fields disabled, #6 Refresh dirty guard, #9 model review modal,
    #10 chartExtension tri-state legend/stacked + measureOverrides, #11 formExtension line/chart overrides,
    #12 menuExtension deep insertions, #13 & #19 view/report Design controls & Custom page size
  - Security kinds (role/duty/privilege & extensions) read-only for non-Master-Admin
  - Viewport-only screenshots (desktop + 360px, EN + TH):
    designer-start, table-editor, form-editor-preview, extension-editor, uat
"""

import json
import os
import sys
from pathlib import Path
from playwright.sync_api import sync_playwright

sys.path.insert(0, str(Path(__file__).resolve().parent))
from real_server import RealFormalysServer, find_web_binary, login_owner

REPO_ROOT = Path(__file__).resolve().parents[2]
SCREENSHOT_DIR = Path(os.environ.get("FORMALYS_UI_SCREENSHOTS", "/tmp/formalys-ui-r3-screenshots"))


def fetch_snapshot_artifact(page, kind, name):
    snap = page.evaluate("""async () => {
        const res = await fetch('/api/designer/snapshot', { credentials: 'same-origin' });
        if (!res.ok) throw new Error('snapshot failed: ' + res.status);
        return await res.json();
    }""")
    for a in snap.get("artifacts", []):
        if a.get("kind") == kind and a.get("name") == name:
            return a
    return None


def page_api(page, method, path, body=None):
    return page.evaluate("""async ({ method, path, body }) => {
        const opts = { method, credentials: 'same-origin', headers: {} };
        if (body !== undefined && body !== null) {
            opts.headers['Content-Type'] = 'application/json';
            opts.body = JSON.stringify(body);
        }
        const res = await fetch(path, opts);
        const text = await res.text();
        let json = null;
        try { json = JSON.parse(text); } catch {}
        return { status: res.status, json, text };
    }""", {"method": method, "path": path, "body": body})


def confirm_change_modal(page, expect_op=None, high_risk=False):
    page.wait_for_selector('[data-testid="change-review-modal"]')
    page.wait_for_selector('[data-testid="changeset-diff-table"], [data-testid="changeset-errors-list"]')
    err_list = page.locator('[data-testid="changeset-errors-list"]')
    if err_list.count() > 0:
        raise AssertionError(f"Validation errors in change modal:\n{err_list.text_content()}")
    if expect_op:
        rows = page.locator(f'[data-testid="changeset-diff-table"] tr[data-op="{expect_op}"]')
        assert rows.count() > 0, f"Expected op '{expect_op}' in diff table"
    # The server decides what is high risk, for example a new privilege.
    cb = page.locator('[data-testid="confirm-high-risk"]')
    if high_risk:
        assert cb.count() > 0, "Expected the high-risk confirmation"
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


def verify_advanced_tab(page):
    page.click('[data-testid="editor-tab-advanced"]')
    page.wait_for_selector('[data-testid="schema-editor"]')
    page.click('[data-testid="editor-tab-design"]')


def save_reload_assert_prop(page, base_url, kind, name, edit_fn, assert_after_reload_fn, high_risk=False):
    """P12 #7: Edits a KIND-SPECIFIC property, saves, reloads from SQLite, and verifies it persisted."""
    page.wait_for_function(
        "n => (document.querySelector('[data-testid=\"artifact-name-input\"]')?.value || '') === n",
        arg=name,
    )
    edit_fn(page)
    verify_advanced_tab(page)
    page.click('[data-testid="btn-validate-save"]')
    confirm_change_modal(page, expect_op="update", high_risk=high_risk)

    page.reload(wait_until="networkidle")
    page.wait_for_selector('[data-testid="designer-artifact-editor"]')
    art = fetch_snapshot_artifact(page, kind, name)
    assert art is not None, f"{kind}/{name} missing from real SQLite snapshot after reload"
    assert_after_reload_fn(page, art)


def check_slow_reload(page, base_url, name):
    """Nothing can be typed into the editor between confirming a save and the saved item."""
    open_existing_artifact(page, base_url, "sales", "core", "table", name)
    label = page.locator('[data-testid="artifact-label-input"]')
    saved = label.input_value() + " list"
    label.fill(saved)
    held, released = [], []
    page.route("**/api/metadata", lambda r: r.continue_() if released else held.append(r))
    page.click('[data-testid="btn-validate-save"]')
    page.wait_for_selector('[data-testid="changeset-diff-table"]')
    high_risk = page.locator('[data-testid="confirm-high-risk"]')
    if high_risk.count() > 0:
        high_risk.check()
    page.click('[data-testid="btn-confirm-apply"]')
    page.wait_for_timeout(1500)
    assert held, "the reload did not start"
    page.keyboard.press("Escape")
    assert page.locator('[data-testid="change-review-modal"]').is_visible(), "the dialog left too early"
    on_top = label.evaluate("""n => { const r = n.getBoundingClientRect();
        return Boolean(document.elementFromPoint(r.x + r.width / 2, r.y + r.height / 2)?.closest('#modal-root')); }""")
    assert on_top, "the editor of before can be reached"
    released.append(True)
    for route in held:
        route.continue_()
    page.wait_for_selector('[data-testid="change-review-modal"]', state="detached")
    page.wait_for_function(
        "v => document.querySelector('[data-testid=\"artifact-label-input\"]')?.value === v", arg=saved)
    page.unroute("**/api/metadata")


def delete_via_ui(page, base_url, app, model, kind, name, high_risk=False):
    open_existing_artifact(page, base_url, app, model, kind, name)
    page.click('[data-testid="btn-delete-artifact"]')
    confirm_change_modal(page, expect_op="delete", high_risk=high_risk)
    page.reload(wait_until="networkidle")
    page.wait_for_selector('[data-testid="designer-tree"]')
    if kind == "app":
        assert page.locator(f'[data-testid="tree-app-{name}"]').count() == 0
    else:
        assert page.locator(f'[data-testid="tree-artifact-{kind}-{name}"]').count() == 0


def apply_upserts(page, artifacts):
    snap = page_api(page, "GET", "/api/designer/snapshot")
    checked = page_api(page, "POST", "/api/designer/change-sets/validate", {
        "version": 1,
        "baseRevision": snap["json"]["revision"],
        "source": "designer",
        "description": "decimal places check",
        "operations": [{"op": "upsert", "kind": a["kind"], "name": a["name"], "artifact": a} for a in artifacts],
    })
    assert checked["status"] == 200 and checked["json"].get("valid") is not False, checked
    res = page_api(page, "POST", "/api/designer/change-sets/apply",
                   {"previewId": checked["json"]["previewId"], "confirmation": True, "confirmHighRisk": True})
    assert res["status"] == 200, res


def check_decimal_places(page, base_url, shot):
    """Decimal places set in the Designer decide what Work shows, on a table and on an extension."""
    base = {"app": "sales", "model": "core", "layer": "DEV"}
    apply_upserts(page, [
        {**base, "kind": "table", "name": "SALES_Price", "label": "Prices", "titleField": "name", "fields": [
            {"name": "name", "type": "string", "label": "Name"},
            {"name": "amount", "type": "real", "label": "Amount"},
        ]},
        {**base, "kind": "form", "name": "SALES_PriceForm", "label": "Price", "table": "SALES_Price",
         "listFields": ["name", "amount"], "groups": [{"id": "main", "label": "Price", "fields": ["name", "amount"]}]},
    ])
    made = page_api(page, "POST", "/api/data/SALES_Price", {"name": "One", "amount": "1234.5"})
    assert made["status"] == 201, made
    record = f"{base_url}/app/sales/form/SALES_PriceForm/{made['json']['id']}"

    def work_shows(text):
        page.goto(f"{base_url}/app/sales/form/SALES_PriceForm", wait_until="networkidle")
        row = page.get_by_test_id(f"list-row-{made['json']['id']}")
        row.wait_for()
        assert text in row.inner_text().split(), (text, row.inner_text())
        page.goto(record, wait_until="networkidle")
        page.wait_for_function("t => document.querySelector('[data-testid=field-input-amount]')?.value === t", arg=text)

    def save(kind, name, op="update"):
        page.click('[data-testid="btn-validate-save"]')
        confirm_change_modal(page, expect_op=op)

    def field_of(name):
        return fetch_snapshot_artifact(page, "table", "SALES_Price")["fields"][1].get(name)

    open_existing_artifact(page, base_url, "sales", "core", "table", "SALES_Price")
    assert page.locator('[data-testid="table-field-decimals-0"]').count() == 0, "text has no decimals"
    page.click('[data-testid="table-field-row-1"]')
    places = page.locator('[data-testid="table-field-decimals-1"]')
    assert places.input_value() == ""
    assert places.locator("option").count() == 32
    example = page.locator('[data-testid="table-field-decimals-1-example"]')
    assert "1,234.50" in example.inner_text(), example.inner_text()
    places.focus()
    places.select_option("3")
    assert "1,234.500" in example.inner_text(), example.inner_text()
    assert places.evaluate("e => e === document.activeElement"), "choosing keeps focus"
    assert "3" in page.locator('[data-testid="table-field-row-1"]').locator("xpath=ancestor::tr").inner_text()
    # Another type takes the property away, and coming back starts at automatic.
    page.select_option('[data-testid="table-field-type-1"]', "int")
    assert places.count() == 0
    page.select_option('[data-testid="table-field-type-1"]', "real")
    assert places.input_value() == ""
    places.select_option("3")
    # The same editor in the three widths, and in Thai.
    assert page_api(page, "PATCH", "/api/me/locale", {"locale": "th"})["status"] == 200
    for width, height in ((1440, 900), (1024, 800), (390, 844)):
        page.set_viewport_size({"width": width, "height": height})
        open_existing_artifact(page, base_url, "sales", "core", "table", "SALES_Price")
        page.click('[data-testid="table-field-row-1"]')
        page.locator('[data-testid="table-field-decimals-1"]').select_option("3")
        page.locator('[data-testid="table-fields-editor"]').evaluate("e => e.scrollIntoView({block: 'start'})")
        assert page.evaluate("document.documentElement.scrollWidth <= document.documentElement.clientWidth + 1"), width
        shot(f"field-decimals-th-{width}")
    assert page_api(page, "PATCH", "/api/me/locale", {"locale": "en"})["status"] == 200
    for width, height in ((1440, 900), (1024, 800), (390, 844)):
        page.set_viewport_size({"width": width, "height": height})
        open_existing_artifact(page, base_url, "sales", "core", "table", "SALES_Price")
        page.click('[data-testid="table-field-row-1"]')
        page.locator('[data-testid="table-field-decimals-1"]').select_option("3")
        page.locator('[data-testid="table-fields-editor"]').evaluate("e => e.scrollIntoView({block: 'start'})")
        assert page.evaluate("document.documentElement.scrollWidth <= document.documentElement.clientWidth + 1"), width
        shot(f"field-decimals-{width}")
        page.evaluate("window.scrollTo(0, 0)")
        shot(f"table-editor-{width}")
    page.set_viewport_size({"width": 1280, "height": 800})
    save("table", "SALES_Price")
    assert field_of("decimals") == 3
    work_shows("1,234.500")

    open_existing_artifact(page, base_url, "sales", "core", "table", "SALES_Price")
    page.click('[data-testid="table-field-row-1"]')
    page.locator('[data-testid="table-field-decimals-1"]').select_option("")
    save("table", "SALES_Price")
    assert field_of("decimals") is None
    work_shows("1,234.50")

    ext = "SALES_custom_SALES_Price_Extension"
    open_new_artifact(page, base_url, "sales", "custom", "tableExtension")
    page.select_option('[data-testid="extension-target-select"]', "SALES_Price")
    page.wait_for_selector('[data-testid="customization-chain"]')
    assert page.locator('[data-testid="field-override-decimals-name"]').count() == 0
    page.locator('[data-testid="field-override-decimals-amount"]').select_option("0")
    page.wait_for_selector('[data-testid="reset-field-override-amount"]')
    page.fill('[data-testid="artifact-label-input"]', "Whole prices")
    save("tableExtension", ext, "create")
    assert fetch_snapshot_artifact(page, "tableExtension", ext)["fieldOverrides"] == [{"field": "amount", "decimals": 0}]
    work_shows("1,235")

    open_existing_artifact(page, base_url, "sales", "custom", "tableExtension", ext)
    page.wait_for_selector('[data-testid="field-override-decimals-amount"]')
    page.locator('[data-testid="field-override-decimals-amount"]').select_option("")
    assert page.locator('[data-testid="reset-field-override-amount"]').count() == 0, "an empty override is dropped"
    save("tableExtension", ext)
    assert not fetch_snapshot_artifact(page, "tableExtension", ext).get("fieldOverrides")
    work_shows("1,234.50")


def capture(page, name, screenshots):
    shot = SCREENSHOT_DIR / f"{name}.png"
    page.screenshot(path=str(shot), full_page=False)
    screenshots.append(str(shot))


def set_lang(page, lang):
    page.click('[data-testid="account-menu-trigger"]')
    page.wait_for_selector('[data-testid="account-menu"]:not([hidden])')
    page.select_option('[data-testid="language-switcher"]', lang)
    page.wait_for_function(f"() => document.documentElement.lang === '{lang}'")
    if lang == "th":
        page.wait_for_function("() => /[\\u0E00-\\u0E7F]/.test(document.querySelector('#skip-link')?.textContent || '')")
        page.wait_for_function("() => /[\\u0E00-\\u0E7F]/.test(document.querySelector('.shell-main')?.textContent || '')")
    else:
        page.wait_for_function("() => !/[\\u0E00-\\u0E7F]/.test(document.querySelector('#skip-link')?.textContent || '')")
    page.wait_for_load_state("networkidle")


def run_all_tests():
    SCREENSHOT_DIR.mkdir(parents=True, exist_ok=True)
    binary = find_web_binary()
    errors = []
    screenshots = []
    tested_kinds = {"created": set(), "edited": set(), "reloaded": set(), "deleted": set()}

    def attach(page, prefix=""):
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
    # PHASE 1: Real DEV server — full 27-kind CRUD + C1–C9 + P12c findings
    # =========================================================================
    with RealFormalysServer(binary=binary, env_name="DEV", instance="designer-dev") as base_url:
        with sync_playwright() as p:
            browser = p.chromium.launch()
            ctx = browser.new_context(viewport={"width": 1280, "height": 800}, ignore_https_errors=True)
            page = ctx.new_page()
            attach(page, "dev ")
            login_owner(page, base_url)

            # 0. Designer start page (C5: single main CTA, no "all 27 artifact kinds", no repeated Packages)
            page.goto(f"{base_url}/designer", wait_until="networkidle")
            page.wait_for_selector('[data-testid="designer-start-card"]')
            start_text = page.text_content('[data-testid="view-designer"]')
            assert "27" not in start_text, "Designer start page should not mention 'all 27 artifact kinds'"
            assert page.locator('[data-testid="overview-open-packages"]').count() == 0, "Duplicate Packages button in start card"
            capture(page, "desktop-en-designer-start", screenshots)
            set_lang(page, "th")
            capture(page, "desktop-th-designer-start", screenshots)
            set_lang(page, "en")

            # 1. 6-step Wizard creates `sales` (test label->slug suggestion + field name regex P12 #16)
            page.click('[data-testid="overview-launch-wizard"]')
            page.wait_for_selector('[data-testid="designer-wizard"]')
            page.fill('[data-testid="wizard-app-label"]', "Sales Suite")
            assert page.input_value('[data-testid="wizard-app-name"]') == "sales-suite"
            page.fill('[data-testid="wizard-app-name"]', "sales")
            page.click('[data-testid="wizard-next"]')
            page.fill('[data-testid="wizard-model-label"]', "Core Model")
            page.fill('[data-testid="wizard-model-name"]', "core")
            page.select_option('[data-testid="wizard-model-layer"]', "DEV")
            page.click('[data-testid="wizard-next"]')
            page.fill('[data-testid="wizard-entity-label"]', "Sales Orders")
            page.fill('[data-testid="wizard-entity-name"]', "Order")
            assert "SALES_Order" in page.text_content('[data-testid="wizard-suggested-preview"]')
            page.click('[data-testid="wizard-next"]')
            # Test P12 #16 invalid field name blocked before review!
            page.click('[data-testid="wizard-add-field"]')
            page.fill('[data-testid="wizard-field-label-1"]', "Order Amount")
            assert page.input_value('[data-testid="wizard-field-name-1"]') == "orderAmount"
            page.fill('[data-testid="wizard-field-name-1"]', "Bad Name")
            page.click('[data-testid="wizard-next"]')
            page.wait_for_selector('.banner-error')
            page.fill('[data-testid="wizard-field-name-1"]', "amount")
            page.select_option('[data-testid="wizard-field-type-1"]', "real")
            page.click('[data-testid="wizard-next"]')
            page.fill('[data-testid="wizard-page-label"]', "Order Entry")
            page.click('[data-testid="wizard-next"]')
            page.fill('[data-testid="wizard-nav-label"]', "Orders")
            page.click('[data-testid="wizard-review"]')
            confirm_change_modal(page, expect_op="create")
            page.wait_for_selector('[data-testid="tree-app-sales"]')
            page.wait_for_selector('[data-testid="add-group-data"]')

            # Verify C6 grouped Add palette has all 6 groups!
            for g in ("data", "pages", "navigation", "access", "logic", "reports"):
                assert page.locator(f'[data-testid="add-group-{g}"]').is_visible(), f"Missing Add group {g}"

            # 2. Empty app via Wizard (`blank`) -> covers `app` kind-specific property (`icon`)!
            page.click('[data-testid="toolbar-wizard-btn"]')
            page.wait_for_selector('[data-testid="designer-wizard"]')
            page.fill('[data-testid="wizard-app-label"]', "Blank App")
            page.fill('[data-testid="wizard-app-name"]', "blank")
            page.check('[data-testid="wizard-empty-app"]')
            page.click('[data-testid="wizard-next"]')
            page.click('[data-testid="wizard-review"]')
            confirm_change_modal(page, expect_op="create")
            page.wait_for_selector('[data-testid="tree-app-blank"]')
            tested_kinds["created"].add("app")

            open_existing_artifact(page, base_url, "blank", "_", "app", "blank")
            save_reload_assert_prop(
                page, base_url, "app", "blank",
                lambda pg: pg.select_option('[data-testid="app-icon"]', "chart"),
                lambda pg, art: assert_eq(art.get("icon"), "chart", "app.icon"),
            )
            tested_kinds["edited"].add("app")
            tested_kinds["reloaded"].add("app")

            # Add CUS model `custom` to `sales` -> verifies P12 #9 model review modal!
            # The tree shows the application of the page only; switch back to `sales`.
            assert page.locator('[data-testid="tree-app-sales"]').count() == 0
            page.select_option('[data-testid="designer-app-switcher"]', "sales")
            page.click('[data-testid="tree-add-model-sales"]')
            page.wait_for_selector('[data-testid="model-modal-name"]')
            page.fill('[data-testid="model-modal-label"]', "Customer Layer")
            page.fill('[data-testid="model-modal-name"]', "custom")
            page.select_option('[data-testid="model-modal-layer"]', "CUS")
            page.click('[data-testid="model-modal-save"]')
            # Finding 2 + P12 #9: model create goes through the unified revision-bound change-set review modal!
            confirm_change_modal(page, expect_op="update")
            page.wait_for_selector('[data-testid="tree-model-sales-custom"]')

            # -----------------------------------------------------------------
            # Create + Edit KIND-SPECIFIC PROPERTY + Reload all 14 other base kinds
            # -----------------------------------------------------------------

            # 2. enum: SALES_Status (edit: add value Archived=2)
            open_new_artifact(page, base_url, "sales", "core", "enum")
            page.fill('[data-testid="artifact-label-input"]', "Order Status")
            # C9: verify technical name auto-suggested with prefix!
            assert page.input_value('[data-testid="artifact-name-input"]') == "SALES_OrderStatus"
            page.fill('[data-testid="artifact-name-input"]', "SALES_Status")
            page.click('[data-testid="enum-add-value"]')
            page.fill('[data-testid="enum-val-name-1"]', "Confirmed")
            page.fill('[data-testid="enum-val-num-1"]', "1")
            page.fill('[data-testid="enum-val-label-1"]', "Confirmed")
            page.click('[data-testid="btn-validate-save"]')
            confirm_change_modal(page, expect_op="create")
            tested_kinds["created"].add("enum")
            save_reload_assert_prop(
                page, base_url, "enum", "SALES_Status",
                lambda pg: (pg.click('[data-testid="enum-add-value"]'), pg.fill('[data-testid="enum-val-name-2"]', "Archived"), pg.fill('[data-testid="enum-val-num-2"]', "2")),
                lambda pg, art: assert_true(any(v["name"] == "Archived" and v["value"] == 2 for v in art["values"]), "enum.values"),
            )
            tested_kinds["edited"].add("enum")
            tested_kinds["reloaded"].add("enum")

            # 3. table: SALES_Customer (edit: add field phone, capture table-editor screenshots!)
            open_new_artifact(page, base_url, "sales", "core", "table")
            page.fill('[data-testid="artifact-label-input"]', "Customer")
            assert page.input_value('[data-testid="artifact-name-input"]') == "SALES_Customer"
            page.click('[data-testid="table-add-field"]')
            page.fill('[data-testid="table-field-label-1"]', "Account Status")
            page.fill('[data-testid="table-field-name-1"]', "status")
            page.select_option('[data-testid="table-field-type-1"]', "enum")
            page.click('[data-testid="btn-validate-save"]')
            confirm_change_modal(page, expect_op="create")
            tested_kinds["created"].add("table")
            save_reload_assert_prop(
                page, base_url, "table", "SALES_Customer",
                lambda pg: (pg.click('[data-testid="table-add-field"]'), pg.fill('[data-testid="table-field-label-2"]', "Phone Number"), pg.fill('[data-testid="table-field-name-2"]', "phone")),
                lambda pg, art: assert_true(any(f["name"] == "phone" for f in art["fields"]), "table.fields"),
            )
            tested_kinds["edited"].add("table")
            tested_kinds["reloaded"].add("table")
            check_slow_reload(page, base_url, "SALES_Customer")
            # C2: verify technical details are inside closed <details> disclosure, not cluttering header
            assert page.locator('[data-testid="editor-tech-details"]').count() == 1
            capture(page, "desktop-en-table-editor", screenshots)
            set_lang(page, "th")
            capture(page, "desktop-th-table-editor", screenshots)
            set_lang(page, "en")

            # 4. form: SALES_CustomerForm (C3 system fields hidden, C4 live preview uses field labels, P12 #7 reorder survives reload!)
            open_new_artifact(page, base_url, "sales", "core", "form")
            page.fill('[data-testid="artifact-label-input"]', "Customer Page")
            page.fill('[data-testid="artifact-name-input"]', "SALES_CustomerForm")
            page.select_option('[data-testid="form-table-select"]', "SALES_Customer")
            # C3: system field createdBy hidden by default until Show system fields toggled!
            assert page.locator('[data-testid="form-list-field-createdBy"]').count() == 0
            page.check('[data-testid="toggle-system-fields"]')
            assert page.locator('[data-testid="form-list-field-createdBy"]').is_visible()
            page.uncheck('[data-testid="toggle-system-fields"]')
            page.check('[data-testid="form-list-field-name"]')
            page.select_option('[data-testid="form-group-add-field-0"]', "name")
            page.select_option('[data-testid="form-group-add-field-0"]', "status")
            # C4: live preview shows human field label "Account Status"
            preview_text = page.text_content('[data-testid="form-live-preview"]')
            assert "Account Status" in preview_text, f"Live preview missing human label: {preview_text}"
            # P12 #3: verify form action types are schema-valid (function, report, picker — no 'form')
            page.click('[data-testid="form-add-action"]')
            action_opts = page.locator('[data-testid="form-action-type-0"] option').evaluate_all("els => els.map(e => e.value)")
            assert action_opts == ["function", "report", "picker"], f"Unexpected action types: {action_opts}"
            page.locator('[data-testid="editor-form"] button:has-text("Remove")').last.click()
            page.click('[data-testid="btn-validate-save"]')
            confirm_change_modal(page, expect_op="create")
            tested_kinds["created"].add("form")
            # Edit: move `status` BEFORE `name` -> reload -> verify group field order persisted!
            save_reload_assert_prop(
                page, base_url, "form", "SALES_CustomerForm",
                lambda pg: pg.click('[data-testid="form-field-up-0-status"]'),
                lambda pg, art: assert_eq(art["groups"][0]["fields"][:2], ["status", "name"], "form.groups[0].fields order"),
            )
            tested_kinds["edited"].add("form")
            tested_kinds["reloaded"].add("form")
            capture(page, "desktop-en-form-editor-preview", screenshots)
            set_lang(page, "th")
            capture(page, "desktop-th-form-editor-preview", screenshots)
            set_lang(page, "en")

            # 5. menu: SALES_OpsMenu (edit: add second item)
            open_new_artifact(page, base_url, "sales", "core", "menu")
            page.fill('[data-testid="artifact-label-input"]', "Operations")
            page.fill('[data-testid="artifact-name-input"]', "SALES_OpsMenu")
            page.click('[data-testid="menu-add-item"]')
            page.fill('[data-testid="menu-item-label-0-0"]', "Customers Folder")
            page.click('[data-testid="btn-validate-save"]')
            confirm_change_modal(page, expect_op="create")
            tested_kinds["created"].add("menu")
            save_reload_assert_prop(
                page, base_url, "menu", "SALES_OpsMenu",
                lambda pg: (pg.click('[data-testid="menu-add-item"]'), pg.fill('[data-testid="menu-item-label-0-1"]', "Reports Folder")),
                lambda pg, art: assert_true(any(it.get("label") == "Reports Folder" for it in art["items"]), "menu.items"),
            )
            tested_kinds["edited"].add("menu")
            tested_kinds["reloaded"].add("menu")

            # 6. view: SALES_OrderView (edit: add filter + parameter + orderBy — P12 #13!)
            open_new_artifact(page, base_url, "sales", "core", "view")
            page.fill('[data-testid="artifact-label-input"]', "Order View")
            page.fill('[data-testid="artifact-name-input"]', "SALES_OrderView")
            page.select_option('[data-testid="view-source-table"]', "SALES_Order")
            page.click('[data-testid="view-add-column"]')
            page.fill('[data-testid="view-col-name-1"]', "orderName")
            page.fill('[data-testid="view-col-ref-1"]', "t.name")
            page.click('[data-testid="btn-validate-save"]')
            confirm_change_modal(page, expect_op="create")
            tested_kinds["created"].add("view")
            save_reload_assert_prop(
                page, base_url, "view", "SALES_OrderView",
                lambda pg: (
                    pg.click('[data-testid="view-add-param"]'),
                    pg.fill('[data-testid="view-param-name-0"]', "statusFilter"),
                    pg.click('[data-testid="view-add-order"]'),
                    pg.fill('[data-testid="view-order-col-0"]', "orderName"),
                ),
                lambda pg, art: (
                    assert_true(any(pr["name"] == "statusFilter" for pr in art.get("parameters", [])), "view.parameters"),
                    assert_true(any(o["column"] == "orderName" for o in art.get("orderBy", [])), "view.orderBy"),
                ),
            )
            tested_kinds["edited"].add("view")
            tested_kinds["reloaded"].add("view")

            # 7. chart: SALES_OrderChart (edit: switch chart type bar -> line)
            open_new_artifact(page, base_url, "sales", "core", "chart")
            page.fill('[data-testid="artifact-label-input"]', "Order Chart")
            page.fill('[data-testid="artifact-name-input"]', "SALES_OrderChart")
            page.select_option('[data-testid="chart-type-select"]', "bar")
            page.select_option('[data-testid="chart-view-select"]', "SALES_OrderView")
            page.select_option('[data-testid="chart-dimension-select"]', "orderName")
            page.select_option('[data-testid="chart-measure-field-0"]', "id")
            page.click('[data-testid="btn-validate-save"]')
            confirm_change_modal(page, expect_op="create")
            tested_kinds["created"].add("chart")
            save_reload_assert_prop(
                page, base_url, "chart", "SALES_OrderChart",
                lambda pg: pg.select_option('[data-testid="chart-type-select"]', "line"),
                lambda pg, art: assert_eq(art.get("type"), "line", "chart.type"),
            )
            tested_kinds["edited"].add("chart")
            tested_kinds["reloaded"].add("chart")

            # 8. report: SALES_OrderReport (edit: Custom page size width/height + numeric margin — P12 #13, #19!)
            open_new_artifact(page, base_url, "sales", "core", "report")
            page.fill('[data-testid="artifact-label-input"]', "Order Report")
            page.fill('[data-testid="artifact-name-input"]', "SALES_OrderReport")
            page.select_option('[data-testid="report-datasource-select"]', "SALES_Order")
            page.click('[data-testid="report-validate-btn"]')
            page.wait_for_selector('.banner-success')
            page.click('[data-testid="btn-validate-save"]')
            confirm_change_modal(page, expect_op="create")
            tested_kinds["created"].add("report")
            save_reload_assert_prop(
                page, base_url, "report", "SALES_OrderReport",
                lambda pg: (
                    pg.select_option('[data-testid="report-unit-select"]', "pt"),
                    pg.select_option('[data-testid="report-page-size"]', "Custom"),
                    pg.fill('[data-testid="report-custom-width"]', "215"),
                    pg.fill('[data-testid="report-margin-0"]', "25"),
                ),
                lambda pg, art: (
                    assert_eq(art["page"]["size"], "Custom", "report.page.size"),
                    assert_eq(art["page"]["width"], 215, "report.page.width"),
                    assert_eq(art["page"]["margins"][0], 25, "report.page.margins[0]"),
                ),
            )
            tested_kinds["edited"].add("report")
            tested_kinds["reloaded"].add("report")

            # 9. dataEntity: SALES_OrderEntity (edit: archiveEligible=true + businessDateField=createdAt)
            open_new_artifact(page, base_url, "sales", "core", "dataEntity")
            page.fill('[data-testid="artifact-label-input"]', "Order Entity")
            page.fill('[data-testid="artifact-name-input"]', "SALES_OrderEntity")
            page.select_option('[data-testid="entity-root-table"]', "SALES_Order")
            page.click('[data-testid="btn-validate-save"]')
            confirm_change_modal(page, expect_op="create")
            tested_kinds["created"].add("dataEntity")
            save_reload_assert_prop(
                page, base_url, "dataEntity", "SALES_OrderEntity",
                lambda pg: (
                    pg.check('[data-testid="toggle-system-fields"]'),
                    pg.select_option('[data-testid="entity-business-date"]', "createdAt"),
                    pg.check('[data-testid="entity-archive-eligible"]'),
                ),
                lambda pg, art: (
                    assert_eq(art.get("archiveEligible"), True, "dataEntity.archiveEligible"),
                    assert_eq(art.get("businessDateField"), "createdAt", "dataEntity.businessDateField"),
                ),
            )
            tested_kinds["edited"].add("dataEntity")
            tested_kinds["reloaded"].add("dataEntity")

            # 10. translation: SALES_ThaiLabels (edit: set translated value)
            open_new_artifact(page, base_url, "sales", "core", "translation")
            page.fill('[data-testid="artifact-label-input"]', "Thai Labels")
            page.fill('[data-testid="artifact-name-input"]', "SALES_ThaiLabels")
            page.fill('[data-testid="translation-locale-input"]', "th")
            page.click('[data-testid="translation-add-key"]')
            page.click('[data-testid="translation-diag-btn"]')
            page.wait_for_selector('.banner-success, .banner-warning')
            page.click('[data-testid="btn-validate-save"]')
            confirm_change_modal(page, expect_op="create")
            tested_kinds["created"].add("translation")
            save_reload_assert_prop(
                page, base_url, "translation", "SALES_ThaiLabels",
                lambda pg: pg.fill('[data-testid="translation-val-label.item_1"]', "รายการสั่งซื้อ"),
                lambda pg, art: assert_eq(art["resources"].get("label.item_1"), "รายการสั่งซื้อ", "translation.resources"),
            )
            tested_kinds["edited"].add("translation")
            tested_kinds["reloaded"].add("translation")

            # 11. script: SALES_OrderScript (edit: code)
            open_new_artifact(page, base_url, "sales", "core", "script")
            page.fill('[data-testid="artifact-label-input"]', "Order Script")
            page.fill('[data-testid="artifact-name-input"]', "SALES_OrderScript")
            page.fill('[data-testid="artifact-code-textarea"]', "// v1\n")
            page.click('[data-testid="btn-validate-save"]')
            confirm_change_modal(page, expect_op="create", high_risk=True)
            tested_kinds["created"].add("script")
            save_reload_assert_prop(
                page, base_url, "script", "SALES_OrderScript",
                lambda pg: pg.fill('[data-testid="artifact-code-textarea"]', "// v2 persisted\n"),
                lambda pg, art: assert_true("v2 persisted" in art.get("code", ""), "script.code"),
                high_risk=True,
            )
            tested_kinds["edited"].add("script")
            tested_kinds["reloaded"].add("script")

            # 12. function: SALES_ApproveOrder (edit: executionMode -> async)
            open_new_artifact(page, base_url, "sales", "core", "function")
            page.fill('[data-testid="artifact-label-input"]', "Approve Order")
            page.fill('[data-testid="artifact-name-input"]', "SALES_ApproveOrder")
            page.select_option('[data-testid="function-exec-mode"]', "transactional")
            page.fill('[data-testid="artifact-code-textarea"]', "return { ok: true };\n")
            page.click('[data-testid="btn-validate-save"]')
            confirm_change_modal(page, expect_op="create", high_risk=True)
            tested_kinds["created"].add("function")
            save_reload_assert_prop(
                page, base_url, "function", "SALES_ApproveOrder",
                lambda pg: pg.select_option('[data-testid="function-exec-mode"]', "async"),
                lambda pg, art: assert_eq(art.get("executionMode"), "async", "function.executionMode"),
                high_risk=True,
            )
            tested_kinds["edited"].add("function")
            tested_kinds["reloaded"].add("function")

            # 13. privilege: SALES_OrderPriv (edit: grant create on table + form access)
            open_new_artifact(page, base_url, "sales", "core", "privilege")
            page.fill('[data-testid="artifact-label-input"]', "Order Access")
            page.fill('[data-testid="artifact-name-input"]', "SALES_OrderPriv")
            page.click('[data-testid="priv-add-table-perm"]')
            page.click('[data-testid="btn-validate-save"]')
            confirm_change_modal(page, expect_op="create")
            tested_kinds["created"].add("privilege")
            save_reload_assert_prop(
                page, base_url, "privilege", "SALES_OrderPriv",
                lambda pg: pg.check('[data-testid="priv-table-create-0"]'),
                lambda pg, art: assert_eq(art["tablePermissions"][0].get("create"), True, "privilege.tablePermissions[0].create"),
            )
            tested_kinds["edited"].add("privilege")
            tested_kinds["reloaded"].add("privilege")

            # Secondary privilege so dutyExtension can add a distinct privilege
            open_new_artifact(page, base_url, "sales", "core", "privilege")
            page.fill('[data-testid="artifact-label-input"]', "Extra Access")
            page.fill('[data-testid="artifact-name-input"]', "SALES_ExtraPriv")
            page.click('[data-testid="btn-validate-save"]')
            confirm_change_modal(page, expect_op="create")

            # 14. duty: SALES_OrderDuty (edit: grant SALES_OrderPriv)
            open_new_artifact(page, base_url, "sales", "core", "duty")
            page.fill('[data-testid="artifact-label-input"]', "Order Duty")
            page.fill('[data-testid="artifact-name-input"]', "SALES_OrderDuty")
            page.click('[data-testid="btn-validate-save"]')
            confirm_change_modal(page, expect_op="create")
            tested_kinds["created"].add("duty")
            save_reload_assert_prop(
                page, base_url, "duty", "SALES_OrderDuty",
                lambda pg: pg.check('[data-testid="duty-priv-SALES_OrderPriv"]'),
                lambda pg, art: assert_true("SALES_OrderPriv" in art.get("privileges", []), "duty.privileges"),
            )
            tested_kinds["edited"].add("duty")
            tested_kinds["reloaded"].add("duty")

            # 15. role: SALES_OrderRole (edit: assign SALES_OrderDuty)
            open_new_artifact(page, base_url, "sales", "core", "role")
            page.fill('[data-testid="artifact-label-input"]', "Order Role")
            page.fill('[data-testid="artifact-name-input"]', "SALES_OrderRole")
            page.click('[data-testid="btn-validate-save"]')
            confirm_change_modal(page, expect_op="create")
            tested_kinds["created"].add("role")
            save_reload_assert_prop(
                page, base_url, "role", "SALES_OrderRole",
                lambda pg: pg.check('[data-testid="role-duty-SALES_OrderDuty"]'),
                lambda pg, art: assert_true("SALES_OrderDuty" in art.get("duties", []), "role.duties"),
            )
            tested_kinds["edited"].add("role")
            tested_kinds["reloaded"].add("role")

            # -----------------------------------------------------------------
            # Create + Edit KIND-SPECIFIC PROPERTY + Reload ALL 12 extension kinds (CUS)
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
                page.wait_for_selector('[data-testid="customization-chain"]')

                if ext_kind == "tableExtension":
                    page.fill('[data-testid="field-override-label-name"]', "Customer Full Name")
                    page.locator('[data-testid="field-override-label-name"]').dispatch_event("change")
                    page.wait_for_selector('[data-testid="reset-field-override-name"]')
                    page.click('[data-testid="table-add-field"]')
                    page.fill('[data-testid="table-field-name-0"]', "notes")
                elif ext_kind == "enumExtension":
                    page.click('[data-testid="enum-add-value"]')
                    page.fill('[data-testid="enum-val-name-0"]', "Closed")
                    page.fill('[data-testid="enum-val-num-0"]', "100")
                elif ext_kind == "formExtension":
                    # P12 #4: inherited listField `name` must be checked & disabled!
                    assert page.locator('[data-testid="form-list-field-name"]').is_disabled()
                    page.click('[data-testid="form-add-group"]')
                elif ext_kind == "menuExtension":
                    page.click('[data-testid="menu-add-item"]')
                elif ext_kind == "dataEntityExtension":
                    # P12 #5: inherited field `name` must be disabled!
                    assert page.locator('[data-testid="entity-field-name"]').is_disabled()
                    page.check('[data-testid="toggle-system-fields"]')
                    page.check('[data-testid="entity-field-id"]')
                elif ext_kind == "viewExtension":
                    page.click('[data-testid="view-add-column"]')
                    page.fill('[data-testid="view-col-name-0"]', "extNote")
                    page.fill('[data-testid="view-col-ref-0"]', "t.name")
                elif ext_kind == "chartExtension":
                    # P12 #10: legend/stacked stay inherited (not written as own values) unless changed!
                    assert page.input_value('[data-testid="chart-ext-legend"]') == "inherit"
                    page.click('[data-testid="chart-add-measure"]')
                    page.select_option('[data-testid="chart-measure-field-0"]', "id")

                page.fill('[data-testid="artifact-label-input"]', f"{ext_kind} Custom")
                page.click('[data-testid="btn-validate-save"]')
                confirm_change_modal(page, expect_op="create", high_risk=is_hr)
                tested_kinds["created"].add(ext_kind)
                # The dialog closes before the saved item is loaded again: an edit made
                # in the editor of the new item would be dropped with it.
                page.wait_for_url(f"**/{ext_kind}/{expected_name}")
                page.wait_for_selector('[data-testid="btn-delete-artifact"]')

                # Kind-specific edit + reload verification for EVERY extension kind (P12 #7)!
                if ext_kind == "tableExtension":
                    save_reload_assert_prop(
                        page, base_url, ext_kind, expected_name,
                        lambda pg: (pg.click('[data-testid="table-add-field"]'), pg.fill('[data-testid="table-field-name-1"]', "vipCode")),
                        lambda pg, art: assert_true(any(f["name"] == "vipCode" for f in art["fields"]), "tableExtension.fields"),
                    )
                    capture(page, "desktop-en-extension-editor", screenshots)
                    set_lang(page, "th")
                    capture(page, "desktop-th-extension-editor", screenshots)
                    set_lang(page, "en")
                elif ext_kind == "enumExtension":
                    save_reload_assert_prop(
                        page, base_url, ext_kind, expected_name,
                        lambda pg: (pg.click('[data-testid="enum-add-value"]'), pg.fill('[data-testid="enum-val-name-1"]', "Suspended"), pg.fill('[data-testid="enum-val-num-1"]', "101")),
                        lambda pg, art: assert_true(any(v["name"] == "Suspended" for v in art["values"]), "enumExtension.values"),
                    )
                elif ext_kind == "formExtension":
                    save_reload_assert_prop(
                        page, base_url, ext_kind, expected_name,
                        lambda pg: pg.check('[data-testid="form-list-field-phone"]'),
                        lambda pg, art: assert_true("phone" in art.get("listFields", []) and "name" not in art.get("listFields", []), "formExtension.listFields"),
                    )
                elif ext_kind == "menuExtension":
                    # P12 #12: test deep insertion into inherited folder and verify label + placement!
                    save_reload_assert_prop(
                        page, base_url, ext_kind, expected_name,
                        lambda pg: (pg.click('[data-testid="menu-ext-add-insertion"]'), pg.fill('[data-testid="menu-ext-insertions"] input[type="text"]', "Inserted Item")),
                        lambda pg, art: assert_true(
                            len(art.get("insertions", [])) == 1
                            and isinstance(art["insertions"][0].get("path"), list)
                            and len(art["insertions"][0].get("path", [])) >= 1
                            and len(art["insertions"][0].get("items", [])) == 1
                            and art["insertions"][0]["items"][0].get("label") == "Inserted Item",
                            "menuExtension.insertions path and items[0].label",
                        ),
                    )
                elif ext_kind == "privilegeExtension":
                    save_reload_assert_prop(
                        page, base_url, ext_kind, expected_name,
                        lambda pg: pg.check('[data-testid="priv-form-SALES_CustomerForm"]'),
                        lambda pg, art: assert_true("SALES_CustomerForm" in art.get("forms", []), "privilegeExtension.forms"),
                    )
                elif ext_kind == "dutyExtension":
                    save_reload_assert_prop(
                        page, base_url, ext_kind, expected_name,
                        lambda pg: pg.check('[data-testid="duty-priv-SALES_ExtraPriv"]'),
                        lambda pg, art: assert_true("SALES_ExtraPriv" in art.get("privileges", []) and "SALES_OrderPriv" not in art.get("privileges", []), "dutyExtension.privileges"),
                    )
                elif ext_kind == "roleExtension":
                    save_reload_assert_prop(
                        page, base_url, ext_kind, expected_name,
                        lambda pg: pg.check('[data-testid="role-priv-SALES_OrderPriv"]'),
                        lambda pg, art: assert_true("SALES_OrderPriv" in art.get("privileges", []), "roleExtension.privileges"),
                    )
                elif ext_kind == "dataEntityExtension":
                    save_reload_assert_prop(
                        page, base_url, ext_kind, expected_name,
                        lambda pg: pg.check('[data-testid="entity-field-amount"]'),
                        lambda pg, art: assert_true("amount" in art.get("fields", []) and "name" not in art.get("fields", []), "dataEntityExtension.fields"),
                    )
                elif ext_kind == "scriptExtension":
                    save_reload_assert_prop(
                        page, base_url, ext_kind, expected_name,
                        lambda pg: pg.fill('[data-testid="artifact-code-textarea"]', "// ext script v2\n"),
                        lambda pg, art: assert_true("ext script v2" in art.get("code", ""), "scriptExtension.code"),
                        high_risk=True,
                    )
                elif ext_kind == "functionExtension":
                    save_reload_assert_prop(
                        page, base_url, ext_kind, expected_name,
                        lambda pg: pg.fill('[data-testid="artifact-code-textarea"]', "return { ...next(args), ext: true };\n"),
                        lambda pg, art: assert_true("ext: true" in art.get("code", ""), "functionExtension.code"),
                        high_risk=True,
                    )
                elif ext_kind == "viewExtension":
                    save_reload_assert_prop(
                        page, base_url, ext_kind, expected_name,
                        lambda pg: (pg.click('[data-testid="view-add-order"]'), pg.fill('[data-testid="view-order-col-0"]', "extNote")),
                        lambda pg, art: assert_true(any(o["column"] == "extNote" for o in art.get("orderBy", [])), "viewExtension.orderBy"),
                    )
                elif ext_kind == "chartExtension":
                    save_reload_assert_prop(
                        page, base_url, ext_kind, expected_name,
                        lambda pg: (pg.fill('[data-testid="chart-measure-override-label-id"]', "Total Count"), pg.locator('[data-testid="chart-measure-override-label-id"]').dispatch_event("change")),
                        lambda pg, art: (
                            assert_true(any(mo["label"] == "Total Count" for mo in art.get("measureOverrides", [])), "chartExtension.measureOverrides"),
                            assert_true("legend" not in art, "chartExtension must not write untouched legend"),
                        ),
                    )

                tested_kinds["edited"].add(ext_kind)
                tested_kinds["reloaded"].add(ext_kind)

            # -----------------------------------------------------------------
            # Test P12 #1: Stale Revision Field-by-Field Merge (Concurrent Server Edit SURVIVES!)
            # -----------------------------------------------------------------
            open_existing_artifact(page, base_url, "sales", "core", "translation", "SALES_ThaiLabels")
            # Person A edits resource value locally
            page.click('[data-testid="translation-add-key"]')
            page.fill('[data-testid="translation-val-label.item_2"]', "ข้อความใหม่จากคน A")
            # Person B concurrently updates `label` on the real server
            tr_art = fetch_snapshot_artifact(page, "translation", "SALES_ThaiLabels")
            tr_art["label"] = "Concurrent Label By Person B"
            put_res = page_api(page, "PUT", "/api/designer/artifacts/translation/SALES_ThaiLabels", tr_art)
            assert put_res["status"] == 200, put_res

            # Person A clicks Review & save -> sees stale conflict merge table!
            page.click('[data-testid="btn-validate-save"]')
            page.wait_for_selector('[data-testid="stale-merge-table"]')
            # Default for `label` is "Keep server" (Person B's value survives!).
            # Person A explicitly chooses "Keep mine" for `resources.label.item_2` (P12 #1 deep field merge)!
            page.click('[data-testid="stale-choice-mine-resources.label.item_2"]')
            page.click('[data-testid="btn-stale-merge"]')
            confirm_change_modal(page, expect_op="update")

            # Verify BOTH Person B's label AND Person A's resource key survived in SQLite!
            merged_art = fetch_snapshot_artifact(page, "translation", "SALES_ThaiLabels")
            assert merged_art["label"] == "Concurrent Label By Person B", f"Person B edit was lost! {merged_art}"
            assert merged_art["resources"].get("label.item_2") == "ข้อความใหม่จากคน A", f"Person A edit was lost! {merged_art}"

            # -----------------------------------------------------------------
            # Test P12 #6: Toolbar Refresh prompts when editor has unsaved changes
            # -----------------------------------------------------------------
            open_existing_artifact(page, base_url, "sales", "core", "table", "SALES_Customer")
            page.fill('[data-testid="artifact-label-input"]', "Unsaved Table Name")
            page.click('[data-testid="toolbar-reload-btn"]')
            page.wait_for_selector('[data-testid="modal-confirm"]')
            page.keyboard.press("Escape")
            assert page.input_value('[data-testid="artifact-label-input"]') == "Unsaved Table Name"

            # -----------------------------------------------------------------
            # Test P12 #15 (non-owner without Customize gets forbidden) +
            # non-owner WITH Customize grant (real accounts via invite & grant API)
            # -----------------------------------------------------------------
            # 1) Non-owner with NO customize grant -> Forbidden (invited via API)
            inv_viewer = page_api(page, "POST", "/api/invites", {"email": "viewer@example.test"})
            assert inv_viewer["status"] == 200 and inv_viewer["json"].get("token"), inv_viewer
            v_ctx = browser.new_context(viewport={"width": 1280, "height": 800}, ignore_https_errors=True)
            v_page = v_ctx.new_page()
            v_page.goto(f"{base_url}/login", wait_until="networkidle")
            v_acc = page_api(v_page, "POST", "/api/invites/accept", {
                "token": inv_viewer["json"]["token"],
                "email": "viewer@example.test",
                "password": "ViewerPassphrase123!",
            })
            assert v_acc["status"] == 200, v_acc
            v_page.goto(f"{base_url}/", wait_until="networkidle")
            v_page.get_by_test_id("view-home").wait_for(timeout=10000)
            v_page.goto(f"{base_url}/designer/app/sales/model/core/table/SALES_Customer", wait_until="networkidle")
            v_page.wait_for_selector('[data-testid="view-forbidden"], .banner-error')
            assert v_page.locator('[data-testid="view-forbidden"], .banner-error').count() >= 1, "Non-owner without Customize must see a forbidden state"
            assert v_page.locator('[data-testid="btn-validate-save"]').count() == 0, "Non-owner without Customize must be blocked"
            v_ctx.close()

            # 2) Non-owner WITH Customize grant on `sales` -> can open Designer & edit non-security artifact,
            #    while security kinds (role) stay read-only
            inv_custom = page_api(page, "POST", "/api/invites", {"email": "customizer@example.test"})
            assert inv_custom["status"] == 200 and inv_custom["json"].get("token"), inv_custom
            c_ctx = browser.new_context(viewport={"width": 1280, "height": 800}, ignore_https_errors=True)
            c_page = c_ctx.new_page()
            c_page.goto(f"{base_url}/login", wait_until="networkidle")
            c_acc = page_api(c_page, "POST", "/api/invites/accept", {
                "token": inv_custom["json"]["token"],
                "email": "customizer@example.test",
                "password": "CustomPassphrase123!",
            })
            assert c_acc["status"] == 200, c_acc
            users_res = page_api(page, "GET", "/api/system/security/users")
            assert users_res["status"] == 200, users_res
            custom_user = next(u for u in users_res["json"]["data"] if u["email"] == "customizer@example.test")
            grant_res = page_api(
                page,
                "PATCH",
                f"/api/system/security/users/{custom_user['id']}",
                {"appAccess": [{"appName": "sales", "canOpen": True, "canCustomize": True}]},
            )
            assert grant_res["status"] == 200, grant_res
            c_page.goto(f"{base_url}/designer/app/sales/model/core/table/SALES_Customer", wait_until="networkidle")
            c_page.wait_for_selector('[data-testid="editor-table"]', timeout=10000)
            assert c_page.locator('[data-testid="btn-validate-save"]').count() >= 1, "Non-owner with Customize grant must be able to save table edits"
            # Security kinds must be read-only for non-Master-Admin with Customize grant
            c_page.goto(f"{base_url}/designer/app/sales/model/core/role/SALES_OrderRole", wait_until="networkidle")
            c_page.wait_for_selector('[data-testid="editor-role"]', timeout=10000)
            assert c_page.locator('[data-testid="btn-validate-save"]').count() == 0, "Security kinds must be read-only for non-Master-Admin"
            c_ctx.close()

            # -----------------------------------------------------------------
            check_decimal_places(page, base_url, lambda name: capture(page, name, screenshots))

            # 360px Phone Designer (C8 list/editor views + Back button + screenshots EN & TH)
            # -----------------------------------------------------------------
            phone_ctx = browser.new_context(viewport={"width": 360, "height": 780}, ignore_https_errors=True)
            phone = phone_ctx.new_page()
            attach(phone, "phone ")
            login_owner(phone, base_url)

            # Designer start 360px
            phone.goto(f"{base_url}/designer", wait_until="networkidle")
            phone.wait_for_selector('[data-testid="designer-start-card"]')
            assert not phone.evaluate("() => document.documentElement.scrollWidth > window.innerWidth")
            capture(phone, "phone-360-en-designer-start", screenshots)
            set_lang(phone, "th")
            capture(phone, "phone-360-th-designer-start", screenshots)
            set_lang(phone, "en")

            # Table editor 360px (C8: tree hidden, editor starts near top, Back to list visible!)
            phone.goto(f"{base_url}/designer/app/sales/model/core/table/SALES_Customer", wait_until="networkidle")
            phone.wait_for_selector('[data-testid="editor-table"]')
            assert phone.locator('[data-testid="designer-mobile-back"]').is_visible()
            editor_top = phone.evaluate("() => document.querySelector('[data-testid=\"designer-artifact-editor\"]').getBoundingClientRect().top")
            assert editor_top < 320, f"Editor starts too far down on 360px: top={editor_top}"
            assert not phone.evaluate("() => document.documentElement.scrollWidth > window.innerWidth")
            capture(phone, "phone-360-en-table-editor", screenshots)
            set_lang(phone, "th")
            capture(phone, "phone-360-th-table-editor", screenshots)
            set_lang(phone, "en")
            # A language change draws the Designer again; wait for the editor.
            phone.wait_for_selector('[data-testid="editor-table"]')

            # Click Back to list -> tree becomes visible!
            phone.click('[data-testid="designer-mobile-back"]')
            assert phone.locator('[data-testid="designer-tree"]').is_visible()
            phone.click('[data-testid="designer-mobile-return-editor"]')
            assert phone.locator('[data-testid="editor-table"]').is_visible()

            # Form editor + preview 360px
            phone.goto(f"{base_url}/designer/app/sales/model/core/form/SALES_CustomerForm", wait_until="networkidle")
            phone.wait_for_selector('[data-testid="form-live-preview"]')
            assert not phone.evaluate("() => document.documentElement.scrollWidth > window.innerWidth")
            capture(phone, "phone-360-en-form-editor-preview", screenshots)
            set_lang(phone, "th")
            capture(phone, "phone-360-th-form-editor-preview", screenshots)
            set_lang(phone, "en")

            # Extension editor 360px
            phone.goto(f"{base_url}/designer/app/sales/model/custom/tableExtension/SALES_custom_SALES_Customer_Extension", wait_until="networkidle")
            phone.wait_for_selector('[data-testid="editor-tableExtension"]')
            assert not phone.evaluate("() => document.documentElement.scrollWidth > window.innerWidth")
            capture(phone, "phone-360-en-extension-editor", screenshots)
            set_lang(phone, "th")
            capture(phone, "phone-360-th-extension-editor", screenshots)
            set_lang(phone, "en")
            phone_ctx.close()

            # -----------------------------------------------------------------
            # Export an app from the package screen
            # -----------------------------------------------------------------
            page.goto(f"{base_url}/designer/packages", wait_until="networkidle")
            page.wait_for_selector('[data-testid="designer-packages"]')
            with page.expect_download() as download:
                page.click('[data-testid="pkg-export-app-btn"]')
            assert Path(download.value.path()).stat().st_size > 0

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

            # Orphan table typed purge
            page.click('[data-testid="toolbar-orphans-btn"]')
            page.wait_for_selector('[data-testid="designer-orphans"]')
            page.fill('[data-testid="orphan-table-input"]', "SALES_Customer")
            assert page.locator('[data-testid="orphan-purge-btn"]').is_disabled()
            page.fill('[data-testid="orphan-confirm-input"]', "SALES_Customer")
            assert not page.locator('[data-testid="orphan-purge-btn"]').is_disabled()
            page.click('[data-testid="orphan-purge-btn"]')
            page.wait_for_selector('.banner-success')

            # Delete `app` (`blank`)
            delete_via_ui(page, base_url, "blank", "_", "app", "blank", high_risk=True)
            tested_kinds["deleted"].add("app")

            browser.close()

    # =========================================================================
    # PHASE 2: Real UAT server — C5 UAT copy, ONE Import action, no wizard text, EN + TH, desktop + 360px
    # =========================================================================
    with RealFormalysServer(binary=binary, env_name="UAT", instance="designer-uat") as uat_url:
        with sync_playwright() as p:
            browser = p.chromium.launch()
            u_ctx = browser.new_context(viewport={"width": 1280, "height": 800}, ignore_https_errors=True)
            page = u_ctx.new_page()
            attach(page, "uat ")
            login_owner(page, uat_url)
            page.goto(f"{uat_url}/designer", wait_until="networkidle")
            page.wait_for_selector('[data-testid="designer-start-card"]')
            body_text = page.text_content('[data-testid="view-designer"]')
            assert "UAT" in body_text
            assert "wizard" not in body_text.lower(), f"UAT must not mention wizard: {body_text}"
            assert page.locator('[data-testid="toolbar-wizard-btn"]').count() == 0
            assert page.locator('[data-testid="toolbar-packages-btn"]').count() == 0, "Do not repeat Packages in toolbar on UAT start page"
            assert page.locator('[data-testid="btn-readonly-import-pkg"]').is_visible()
            capture(page, "desktop-en-uat", screenshots)
            set_lang(page, "th")
            capture(page, "desktop-th-uat", screenshots)
            set_lang(page, "en")

            phone_ctx = browser.new_context(viewport={"width": 360, "height": 780}, ignore_https_errors=True)
            phone = phone_ctx.new_page()
            attach(phone, "uat-phone ")
            login_owner(phone, uat_url)
            phone.goto(f"{uat_url}/designer", wait_until="networkidle")
            phone.wait_for_selector('[data-testid="designer-start-card"]')
            assert not phone.evaluate("() => document.documentElement.scrollWidth > window.innerWidth")
            capture(phone, "phone-360-en-uat", screenshots)
            set_lang(phone, "th")
            capture(phone, "phone-360-th-uat", screenshots)
            phone_ctx.close()
            browser.close()

    for phase in ("created", "edited", "reloaded", "deleted"):
        assert len(tested_kinds[phase]) == 27, f"Expected 27 kinds in {phase}, got {len(tested_kinds[phase])}: {sorted(tested_kinds[phase])}"

    if errors:
        print("BROWSER ERRORS:", file=sys.stderr)
        for e in errors:
            print("  -", e, file=sys.stderr)
        sys.exit(1)

    print("ALL 27-KIND REAL-SERVER DESIGNER & P12C E2E TESTS PASSED!")
    print(f"Verified kinds ({len(tested_kinds['created'])}): {', '.join(sorted(tested_kinds['created']))}")
    print("Screenshots:")
    for s in screenshots:
        print(f"  {s}")


def assert_eq(a, b, msg=""):
    assert a == b, f"{msg}: expected {b!r}, got {a!r}"


def assert_true(cond, msg=""):
    assert cond, f"Assertion failed: {msg}"


if __name__ == "__main__":
    run_all_tests()
