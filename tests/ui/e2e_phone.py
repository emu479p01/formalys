#!/usr/bin/env python3
"""
Phone layout of Work (up to 640px) against a real server, with touch emulation:
list (menu, search, filters, selection, details, states), form, lookup sheet, line list and
panel, save, drawer, and crossing 640px with unsaved changes. Ten synthetic customers.

Set FORMALYS_PHONE_SHOTS to choose where the screenshots go. WebKit with an iPhone profile
runs as well when Playwright has it installed.
"""

import os
import re
import sys
from pathlib import Path

from playwright.sync_api import expect, sync_playwright

sys.path.insert(0, str(Path(__file__).resolve().parent))
from e2e_work import api_json, apply_artifacts, check_no_hscroll
from real_server import RealFormalysServer, login_owner

SHOTS = Path(os.environ.get("FORMALYS_PHONE_SHOTS", "/tmp/formalys-phone-screenshots"))
BASE = {"app": "shop", "model": "core", "layer": "DEV"}
CUSTOMERS = [
    ("C-0001", "Northwind Traders Co.", 1, "14850", "Bangkok", True),
    ("C-0002", "Harbor Supply Ltd.", 2, "42300.5", "Chiang Mai", True),
    ("C-0003", "Greenfield Retail Group", 3, "6120", "Khon Kaen", False),
    ("C-0004", "Silverline Logistics", 1, "18900", "Phuket", True),
    ("C-0005", "Cedarbrook Hardware with a very long trading name that cannot fit on one line", 2, "9475.25", "Hat Yai", True),
    ("C-0006", "บริษัท ตัวอย่างการค้า จำกัด (สำนักงานใหญ่)", 3, "27640", "กรุงเทพฯ", True),
    ("C-0007", "Meadowview Office", 1, None, "", False),
    ("C-0008", "Clearwater Studio", 2, "11050.75", "Rayong", True),
    ("C-0009", "Summit Packaging", 3, "31880", "Nakhon Pathom", True),
    ("C-0010", "Riverbend Parts", 1, "5430", "Udon Thani", True),
]


def seed(page):
    text = lambda name, label, **kw: {"name": name, "type": "string", "label": label, **kw}
    real = lambda name, label: {"name": name, "type": "real", "label": label}
    ref = lambda name, label, table, **kw: {
        "name": name, "type": "reference", "label": label, "reference": {"table": table, "onDelete": "setNull"}, **kw}
    apply_artifacts(page, "Phone layout fixtures", [
        {"kind": "app", "name": "shop", "label": "Shop", "defaultLocale": "en",
         "models": [{"name": "core", "label": "Core", "layer": "DEV"}]},
        {**BASE, "kind": "enum", "name": "SHOP_Group", "label": "Group", "values": [
            {"name": "retail", "value": 1, "label": "Retail"},
            {"name": "wholesale", "value": 2, "label": "Wholesale"},
            {"name": "partner", "value": 3, "label": "Partner"},
        ]},
        {**BASE, "kind": "table", "name": "SHOP_Customer", "label": "Customers", "titleField": "code", "fields": [
            text("code", "Code", mandatory=True), text("name", "Name"),
            {"name": "group", "type": "enum", "enumName": "SHOP_Group", "label": "Group"},
            real("credit", "Credit limit"), text("city", "City"), {"name": "active", "type": "boolean", "label": "Active"},
        ]},
        {**BASE, "kind": "table", "name": "SHOP_Product", "label": "Products", "titleField": "name", "fields": [
            text("name", "Name", mandatory=True),
        ]},
        {**BASE, "kind": "table", "name": "SHOP_Order", "label": "Sales orders", "titleField": "orderNo", "fields": [
            text("orderNo", "Order no.", mandatory=True), ref("customer", "Customer", "SHOP_Customer"),
            {"name": "orderDate", "type": "date", "label": "Order date"}, real("total", "Total"),
            text("note", "Delivery note", multiline=True),
        ]},
        {**BASE, "kind": "table", "name": "SHOP_OrderLine", "label": "Order lines", "fields": [
            {"name": "orderId", "type": "reference", "label": "Order", "reference": {"table": "SHOP_Order", "onDelete": "cascade"}},
            ref("product", "Product", "SHOP_Product"), {"name": "qty", "type": "int", "label": "Qty"},
            real("price", "Unit price"), real("amount", "Amount"),
        ]},
        {**BASE, "kind": "form", "name": "SHOP_CustomerForm", "label": "Customers", "table": "SHOP_Customer",
         "listFields": ["code", "name", "group", "credit", "city", "active"],
         "filterFields": ["code", "name", "group"]},
        {**BASE, "kind": "form", "name": "SHOP_ProductForm", "label": "Product", "table": "SHOP_Product"},
        {**BASE, "kind": "form", "name": "SHOP_OrderForm", "label": "Sales order", "table": "SHOP_Order",
         "listFields": ["orderNo", "customer", "orderDate", "total"],
         "groups": [{"id": "main", "label": "Order details", "fields": ["orderNo", "customer", "orderDate", "total", "note"]}],
         "lines": [{"id": "ln", "label": "Order lines", "table": "SHOP_OrderLine", "refField": "orderId",
                    "fields": ["product", "qty", "price", "amount"],
                    "aggregates": [{"fn": "count"}, {"fn": "sum", "field": "amount"}]}]},
        {**BASE, "kind": "report", "name": "SHOP_CustomerReport", "label": "Customer report",
         "dataSource": "SHOP_Customer", "bands": [{"kind": "detail", "height": 16, "elements": []}]},
        {**BASE, "kind": "menu", "name": "SHOP_Menu", "label": "Shop", "items": [
            {"id": "m-c", "label": "Customers", "form": "SHOP_CustomerForm"},
            {"id": "m-o", "label": "Sales orders", "form": "SHOP_OrderForm"},
        ]},
    ])

    def create(table, record):
        res = api_json(page, "POST", f"/api/data/{table}", record)
        assert res["status"] in (200, 201), res
        return res["json"]["id"]

    ids = {}
    for code, name, group, credit, city, active in CUSTOMERS:
        ids[code] = create("SHOP_Customer", {
            "code": code, "name": name, "group": group, "credit": credit, "city": city, "active": active})
    products = [create("SHOP_Product", {"name": n}) for n in ("Corrugated box (M)", "Packing tape 48mm", "Pallet wrap film")]
    lines = [{"product": p, "qty": q, "price": pr, "amount": a}
             for p, q, pr, a in zip(products, (50, 40, 10), ("120", "45", "310"), ("6000", "1800", "3100"))]
    order = create("SHOP_Order", {
        "orderNo": "SO-2026-0412", "customer": ids["C-0001"], "orderDate": "2026-12-28", "total": "10900",
        "note": "Deliver before noon.", "_fw_lines": {"SHOP_OrderLine": lines}})
    return ids, order


def shot(page, name):
    SHOTS.mkdir(parents=True, exist_ok=True)
    page.wait_for_timeout(200)
    page.screenshot(path=str(SHOTS / f"{name}.png"))


def box_height(locator):
    return locator.bounding_box()["height"]


def full_rows(page):
    """Rows wholly inside the window, with the page at its top."""
    return page.evaluate("""() => [...document.querySelectorAll('.phone-list > li')]
        .filter((r) => r.getBoundingClientRect().bottom <= window.innerHeight).length""")


def focused(page):
    return page.evaluate("document.activeElement.dataset.testid || document.activeElement.className")


def check_list(page, origin, width, ids):
    url = f"{origin}/app/shop/form/SHOP_CustomerForm"
    page.goto(url)
    first = ids["C-0001"]
    page.get_by_test_id(f"list-row-{first}").wait_for(timeout=10000)
    check_no_hscroll(page, f"list-{width}")
    assert page.locator(".phone-list > li").count() == 10
    for target in ("btn-new-record", "list-overflow", "list-search-input", "list-filter-toggle",
                   f"open-row-{first}", f"row-details-{first}", "pager-next"):
        assert box_height(page.get_by_test_id(target)) >= 44, target
    link = page.get_by_test_id(f"open-row-{first}")
    assert link.get_attribute("aria-label") == "C-0001" and link.get_attribute("href").endswith(f"/{first}")
    text = page.get_by_test_id(f"list-row-{first}").inner_text()
    for part in ("C-0001", "Northwind", "Bangkok", "14,850.00", "Retail"):
        assert part in text, (part, text)
    visible = full_rows(page)
    print(f"  {width}: {visible} full rows, row height {box_height(page.locator('.phone-list > li').nth(0))}")
    shot(page, f"list-{width}")

    # Menu: every action, a dialog that Escape closes, focus given back, page held still.
    page.get_by_test_id("list-overflow").tap()
    menu = page.locator(".modal-card.sheet-menu")
    for name in ("Export CSV", "Export Excel", "Import", "Customer report", "Columns", "Save filter", "Select"):
        item = menu.get_by_text(name, exact=False).first
        assert item.is_visible() and box_height(item) >= 44, name
    assert page.evaluate("getComputedStyle(document.documentElement).overflow") == "hidden"
    shot(page, f"list-menu-{width}")
    page.keyboard.press("Escape")
    menu.wait_for(state="detached")
    assert focused(page) == "list-overflow"

    for opener in ("Columns", "Save filter", "Import"):
        page.get_by_test_id("list-overflow").tap()
        menu.get_by_text(opener, exact=False).first.tap()
        dialog = page.locator(".modal-card")
        dialog.wait_for()
        assert page.locator(".modal-card").count() == 1, opener
        check_no_hscroll(page, f"{opener}-{width}")
        shot(page, f"dialog-{opener.split()[0].lower()}-{width}")
        page.keyboard.press("Escape")
        dialog.wait_for(state="detached")
        assert focused(page) == "list-overflow", (opener, focused(page))
    with page.expect_download():
        page.get_by_test_id("list-overflow").tap()
        page.get_by_test_id("btn-export-csv").tap()

    # Filters: a sheet with the same controls, the count on the button, removable chips.
    page.get_by_test_id("list-filter-toggle").tap()
    page.get_by_test_id("list-filter-field").select_option("group")
    page.get_by_test_id("list-filter-value").select_option("2")
    shot(page, f"list-filters-{width}")
    page.get_by_test_id("list-apply-filter").tap()
    page.get_by_test_id("active-filter-chips").wait_for()
    assert page.locator(".modal-card").count() == 0
    assert page.locator(".phone-list > li").count() == 3
    assert "(1)" in page.get_by_test_id("list-filter-toggle").inner_text()
    remove = page.locator(".chip-remove-btn")
    assert box_height(remove) >= 24
    shot(page, f"list-chips-{width}")
    remove.tap()
    expect(page.locator(".phone-list > li")).to_have_count(10)
    assert "(" not in page.get_by_test_id("list-filter-toggle").inner_text()

    # Search on Enter, no matches, and clear.
    search = page.get_by_test_id("list-search-input")
    search.fill("zzz-nothing")
    search.press("Enter")
    page.get_by_test_id("work-state-empty").wait_for()
    shot(page, f"list-nomatch-{width}")
    page.get_by_test_id("work-state-empty").get_by_role("button").tap()
    expect(page.locator(".phone-list > li")).to_have_count(10)

    # Row details: every chosen column, without opening the record.
    page.get_by_test_id(f"row-details-{first}").tap()
    details = page.get_by_test_id("row-details")
    for label in ("Code", "Name", "Group", "Credit limit", "City", "Active"):
        assert label in details.inner_text(), label
    assert page.url == url
    shot(page, f"list-details-{width}")
    page.keyboard.press("Escape")
    assert focused(page) == f"row-details-{first}"

    # Selection mode: ticks, select page, clear, done.
    assert page.get_by_test_id(f"select-row-{first}").count() == 0
    page.get_by_test_id("list-overflow").tap()
    page.get_by_test_id("list-select-mode").tap()
    page.get_by_test_id(f"select-row-{first}").check()
    bar = page.get_by_test_id("list-selection-bar")
    assert "1" in bar.inner_text()
    page.get_by_test_id("list-select-all").tap()
    assert "10" in bar.inner_text()
    check_no_hscroll(page, f"select-{width}")
    shot(page, f"list-select-{width}")
    page.get_by_test_id("list-select-done").tap()
    assert bar.is_hidden() and page.get_by_test_id(f"select-row-{first}").count() == 0

    page.get_by_test_id(f"open-row-{first}").tap()
    page.get_by_test_id("view-work-form").wait_for()
    assert page.url.endswith(f"/{first}")
    return visible


def check_order(page, origin, width, ids, order_id):
    url = f"{origin}/app/shop/form/SHOP_OrderForm/{order_id}"
    page.goto(url)
    page.get_by_test_id("line-open-SHOP_OrderLine-0").wait_for(timeout=10000)
    check_no_hscroll(page, f"order-{width}")
    assert page.locator(".line-grid-table").count() == 0
    for target in ("btn-cancel-record", "btn-save-record-bottom"):
        box = page.get_by_test_id(target).bounding_box()
        assert box["height"] >= 44 and box["y"] + box["height"] <= page.viewport_size["height"], (target, box)
    assert page.get_by_test_id("btn-save-record").is_hidden()
    assert page.get_by_test_id("field-input-orderNo").evaluate("e => getComputedStyle(e).fontSize") == "16px"
    shot(page, f"order-{width}")

    # Lookup: a sheet with the same search, Clear and Open; the choice returns to the field.
    picker = page.get_by_test_id("field-input-customer")
    picker.tap()
    sheet = page.locator(".modal-card.sheet-lookup")
    sheet.get_by_role("option").first.wait_for()
    assert sheet.get_by_test_id("lookup-clear-customer").is_visible()
    assert sheet.get_by_test_id("lookup-open-customer").is_visible()
    check_no_hscroll(page, f"lookup-{width}")
    shot(page, f"order-lookup-{width}")
    picker.fill("C-0002")
    sheet.get_by_role("option", name="C-0002").tap()
    sheet.wait_for(state="detached")
    assert picker.input_value() == "C-0002"
    assert focused(page) == "field-input-customer"
    # Tap again opens it again; Escape keeps the chosen record.
    picker.tap()
    sheet.wait_for()
    picker.fill("zz")
    page.keyboard.press("Escape")
    sheet.wait_for(state="detached")
    assert picker.input_value() == "C-0002" and focused(page) == "field-input-customer"

    # Lines: the list opens the panel; Enter on its last field adds a line.
    page.get_by_test_id("line-grid-SHOP_OrderLine").evaluate("e => e.scrollIntoView({block: 'start'})")
    row = page.get_by_test_id("line-row-SHOP_OrderLine-0")
    expect(row).to_contain_text("Corrugated box")
    expect(row).to_contain_text("6,000.00")
    check_no_hscroll(page, f"order-lines-{width}")
    shot(page, f"order-lines-{width}")
    page.get_by_test_id("line-open-SHOP_OrderLine-2").tap()
    panel = page.locator(".modal-card.line-panel")
    panel.wait_for()
    assert panel.bounding_box()["width"] == page.viewport_size["width"]
    check_no_hscroll(page, f"panel-{width}")
    shot(page, f"order-editor-{width}")
    panel.get_by_test_id("field-input-amount").press("Enter")
    assert page.get_by_test_id("line-panel-position").inner_text() == "Line 4 of 4"
    product = panel.get_by_test_id("field-input-product")
    product.tap()
    lookup = page.locator(".modal-card.sheet-lookup")
    lookup.get_by_role("option", name="Pallet wrap film").tap()
    lookup.wait_for(state="detached")
    assert product.input_value() == "Pallet wrap film"
    panel.get_by_test_id("field-input-qty").fill("2")
    panel.get_by_test_id("field-input-amount").fill("620")
    page.get_by_test_id("line-panel-copy").tap()
    assert page.get_by_test_id("line-panel-position").inner_text() == "Line 5 of 5"
    page.get_by_test_id("line-panel-remove").tap()
    page.get_by_test_id("line-panel-done").tap()
    panel.wait_for(state="detached")
    assert page.locator('[data-testid^="line-row-"]').count() == 4
    page.get_by_test_id("line-add-SHOP_OrderLine").tap()
    panel.wait_for()
    page.get_by_test_id("line-panel-done").tap()
    page.get_by_test_id("line-undo-SHOP_OrderLine").tap()
    assert page.locator('[data-testid^="line-row-"]').count() == 4

    # Across 640px with unsaved changes: typed values, lines and focus stay.
    note = page.get_by_test_id("field-input-note")
    note.fill("Typed and not saved")
    size = page.viewport_size
    page.set_viewport_size({"width": 844, "height": size["width"]})
    page.locator(".line-grid-table").wait_for()
    assert note.input_value() == "Typed and not saved" and focused(page) == "field-input-note"
    assert picker.input_value() == "C-0002"
    assert page.get_by_test_id("line-row-SHOP_OrderLine-3").get_by_test_id("field-input-amount").input_value() == "620.00"
    page.set_viewport_size(size)
    expect(page.locator(".line-grid-table")).to_have_count(0)
    assert note.input_value() == "Typed and not saved"

    # Cancel asks before unsaved changes are lost.
    page.get_by_test_id("btn-cancel-record").tap()
    ask = page.get_by_role("dialog")
    ask.wait_for()
    shot(page, f"order-leave-{width}")
    page.keyboard.press("Escape")
    ask.wait_for(state="detached")
    assert page.url == url

    page.get_by_test_id("btn-save-record-bottom").tap()
    page.get_by_text("Changes saved.").first.wait_for(timeout=10000)
    stored = api_json(page, "GET", f"/api/data/SHOP_OrderLine?filter.orderId.eq={order_id}&sort=id:asc")["json"]["data"]
    assert len(stored) == 4 and float(stored[3]["amount"]) == 620, stored
    api_json(page, "DELETE", f"/api/data/SHOP_OrderLine/{stored[3]['id']}")

    # A new order: validation keeps the sheet closed, then lookup and save.
    page.goto(f"{origin}/app/shop/form/SHOP_OrderForm/new")
    page.get_by_test_id("field-input-orderNo").wait_for()
    page.get_by_test_id("btn-save-record-bottom").tap()
    page.get_by_test_id("form-error-summary").wait_for()
    page.get_by_test_id("field-input-orderNo").fill(f"SO-NEW-{width}")
    page.get_by_test_id("field-input-customer").tap()
    sheet.get_by_role("option", name="C-0004").tap()
    page.get_by_test_id("btn-save-record-bottom").tap()
    expect(page).to_have_url(re.compile(r"/SHOP_OrderForm/\d+$"))


def check_drawer_and_width(page, origin, width, ids):
    page.goto(f"{origin}/app/shop/form/SHOP_CustomerForm")
    page.get_by_test_id(f"list-row-{ids['C-0001']}").wait_for()
    toggle = page.get_by_test_id("nav-toggle")
    assert box_height(toggle) >= 44
    toggle.tap()
    close = page.get_by_test_id("nav-close")
    close.wait_for()
    assert focused(page) == "nav-close"
    for _ in range(25):
        page.keyboard.press("Tab")
        assert page.evaluate("Boolean(document.activeElement.closest('.shell-sidebar'))")
    shot(page, f"list-drawer-{width}")
    close.tap()
    assert page.get_by_test_id("shell-sidebar").is_hidden() and focused(page) == "nav-toggle"
    toggle.tap()
    page.keyboard.press("Escape")
    assert focused(page) == "nav-toggle"

    # Across 640px on the list: search, filters and ticks stay.
    search = page.get_by_test_id("list-search-input")
    search.fill("C-000")
    search.press("Enter")
    expect(page.locator(".phone-list > li")).to_have_count(9)
    page.get_by_test_id("list-overflow").tap()
    page.get_by_test_id("list-select-mode").tap()
    page.get_by_test_id(f"select-row-{ids['C-0002']}").check()
    search.focus()
    size = page.viewport_size
    page.set_viewport_size({"width": 844, "height": size["width"]})
    page.locator(".work-list-table thead").wait_for()
    assert search.input_value() == "C-000" and focused(page) == "list-search-input"
    assert page.get_by_test_id(f"select-row-{ids['C-0002']}").is_checked()
    assert page.locator(".work-list-table tbody tr").count() == 9
    assert page.get_by_test_id("btn-export-csv").is_visible()
    page.set_viewport_size(size)
    page.get_by_test_id("list-overflow").wait_for()
    assert page.get_by_test_id(f"select-row-{ids['C-0002']}").is_checked()
    # An open sheet closes when the window leaves the phone width.
    page.get_by_test_id("list-filter-toggle").tap()
    page.set_viewport_size({"width": 844, "height": size["width"]})
    page.locator(".modal-card").wait_for(state="detached")
    assert page.get_by_test_id("list-filter-value").count() == 0 and page.get_by_test_id("list-filter-field").is_visible()
    page.set_viewport_size(size)


def check_states_and_thai(page, origin, width, ids):
    url = f"{origin}/app/shop/form/SHOP_CustomerForm"
    held = []
    pattern = "**/api/data/SHOP_Customer?*"
    page.route(pattern, lambda route: held.append(route))
    page.goto(url)
    page.locator(".phone-skeleton").wait_for()
    shot(page, f"list-loading-{width}")
    held[0].fulfill(status=500, content_type="application/json", body='{"error":"The database is busy."}')
    page.get_by_test_id("work-state-error").wait_for()
    assert box_height(page.get_by_test_id("btn-retry-list")) >= 44
    shot(page, f"list-error-{width}")
    page.unroute(pattern)
    page.route(pattern, lambda route: route.fulfill(status=200, content_type="application/json", body='{"data":[],"total":0}'))
    page.get_by_test_id("btn-retry-list").tap()
    page.get_by_test_id("work-state-empty").wait_for()
    shot(page, f"list-empty-{width}")
    page.unroute(pattern)

    page.goto(url)
    page.get_by_test_id(f"list-row-{ids['C-0001']}").wait_for()
    page.locator(".app-switcher-trigger").tap()
    check_no_hscroll(page, f"apps-{width}")
    shot(page, f"list-apps-{width}")
    api_json(page, "PATCH", "/api/me/locale", {"locale": "th"})
    page.goto(url)
    page.get_by_test_id(f"list-row-{ids['C-0001']}").wait_for()
    check_no_hscroll(page, f"list-th-{width}")
    shot(page, f"list-th-{width}")
    api_json(page, "PATCH", "/api/me/locale", {"locale": "en"})


def body_locks(page):
    return page.evaluate("['has-drawer', 'has-sheet'].filter((c) => document.body.classList.contains(c))")


def check_drawer_keeps_edits(page, origin, width, ids):
    """Every way of closing the drawer closes it in place: what was typed stays."""
    size = page.viewport_size
    page.on("dialog", lambda d: d.accept())
    for window in (size, {"width": 844, "height": size["width"]}):
        page.set_viewport_size(window)
        page.goto(f"{origin}/app/shop/form/SHOP_CustomerForm/{ids['C-0001']}")
        name = page.get_by_test_id("field-input-name")
        name.wait_for(timeout=10000)
        name.fill("Typed and not saved")
        toggle = page.get_by_test_id("nav-toggle")
        toggle.tap()
        page.keyboard.press("Escape")
        assert name.input_value() == "Typed and not saved", ("escape", window)
        assert focused(page) == "nav-toggle", focused(page)
        assert toggle.get_attribute("aria-expanded") == "false" and not body_locks(page)
        toggle.tap()
        page.locator(".drawer-backdrop").tap(position={"x": window["width"] - 10, "y": 300})
        assert name.input_value() == "Typed and not saved", ("backdrop", window)
        if window == size:
            toggle.tap()
            page.get_by_test_id("nav-close").tap()
            assert name.input_value() == "Typed and not saved", ("close", window)
            # Marking a favourite draws the menu again, not the page.
            toggle.tap()
            star = page.get_by_test_id("shell-sidebar").locator(".nav-fav-btn").first  # the rail buttons are pressed buttons too
            before = star.get_attribute("aria-pressed")
            star.tap()
            expect(star).not_to_have_attribute("aria-pressed", before)
            assert name.input_value() == "Typed and not saved", ("favourite", window)
            page.get_by_test_id("nav-close").tap()
            assert toggle.get_attribute("aria-expanded") == "false" and not body_locks(page)
    page.set_viewport_size(size)


def check_locks_end(page, origin, width, ids):
    """No scroll lock is left behind by a drawer link or by a change of width."""
    page.goto(f"{origin}/app/shop/form/SHOP_CustomerForm")
    page.get_by_test_id(f"list-row-{ids['C-0001']}").wait_for()
    page.get_by_test_id("nav-toggle").tap()
    page.get_by_test_id("shell-sidebar").get_by_text("Sales orders").last.tap()
    page.locator(".phone-list > li").first.wait_for()
    assert page.url.endswith("/SHOP_OrderForm") and not body_locks(page), body_locks(page)
    size = page.viewport_size
    page.get_by_test_id("nav-toggle").tap()
    assert body_locks(page) == ["has-drawer"]
    # The drawer stays up to 899px (1.8.0); from 900px the rail and panel take its place.
    page.set_viewport_size({"width": 1000, "height": size["width"]})
    expect(page.locator("body")).not_to_have_class(re.compile("has-drawer"))
    assert page.get_by_test_id("nav-close").is_hidden()
    page.set_viewport_size(size)
    page.get_by_test_id("nav-close").wait_for()
    assert body_locks(page) == ["has-drawer"]


def check_sheets_end_with_their_page(page, origin, width, order_id):
    """A sheet does not outlive the field or page it belongs to."""
    url = f"{origin}/app/shop/form/SHOP_OrderForm/{order_id}"
    sheet = page.locator(".modal-card.sheet-lookup")

    def ended():
        sheet.wait_for(state="detached", timeout=5000)
        assert page.locator(".modal-card").count() == 0 and not body_locks(page), body_locks(page)

    # The form is taken out from under the open sheet, as a rebuild of it does.
    page.goto(url)
    page.get_by_test_id("field-input-customer").tap()
    sheet.get_by_role("option").first.wait_for()
    page.get_by_test_id("view-work-form").evaluate("e => e.remove()")
    ended()

    # The session ends while the sheet is open.
    page.goto(url)
    page.get_by_test_id("field-input-customer").wait_for()
    pattern = "**/api/data/SHOP_Customer?*lookup=1*"
    page.route(pattern, lambda route: route.fulfill(
        status=401, content_type="application/json", body='{"error":"Sign in again."}'))
    page.get_by_test_id("field-input-customer").tap()
    page.wait_for_url("**/expired")
    ended()
    page.unroute(pattern)


def check_late_answers(page, origin, width, ids):
    """Only the latest list request shows, and a page that was left does not come back."""
    url = f"{origin}/app/shop/form/SHOP_CustomerForm"
    page.goto(url)
    page.get_by_test_id(f"list-row-{ids['C-0001']}").wait_for()
    held = []
    pattern = "**/api/data/SHOP_Customer?*"
    page.route(pattern, lambda route: held.append(route))
    search = page.get_by_test_id("list-search-input")
    for code in ("C-0001", "C-0002"):
        search.fill(code)
        search.press("Enter")
        page.wait_for_timeout(200)
    held[1].continue_()
    page.get_by_test_id(f"list-row-{ids['C-0002']}").wait_for()
    held[0].continue_()
    page.wait_for_timeout(500)
    expect(page.locator(".phone-list > li")).to_have_count(1)
    assert page.get_by_test_id(f"list-row-{ids['C-0002']}").is_visible()
    page.unroute(pattern)

    # Another page is opened while the metadata of the first load is still on its way.
    held.clear()
    page.route("**/api/metadata", lambda route: held.append(route))
    page.goto(f"{url}/{ids['C-0001']}")
    for _ in range(100):
        if held:
            break
        page.wait_for_timeout(100)
    page.evaluate("""() => {
        history.pushState({}, '', '/app/shop/form/SHOP_CustomerForm');
        dispatchEvent(new PopStateEvent('popstate'));
    }""")
    page.wait_for_timeout(200)
    held[0].continue_()
    page.get_by_test_id("view-work-list").wait_for(timeout=5000)
    page.wait_for_timeout(500)
    assert page.get_by_test_id("view-work-form").count() == 0
    assert page.title().startswith("Customers |"), page.title()
    page.unroute("**/api/metadata")


def check_phone_sort_and_conditions(page, origin, width, ids):
    page.goto(f"{origin}/app/shop/form/SHOP_CustomerForm")
    first = page.locator(".phone-list > li").first
    first.wait_for()
    toggle = page.get_by_test_id("list-filter-toggle")
    toggle.tap()
    page.get_by_test_id("list-sort-field").select_option("credit", timeout=5000)
    page.get_by_test_id("list-sort-dir").select_option("desc")
    page.get_by_test_id("list-apply-filter").tap()
    expect(first).to_have_attribute("data-testid", f"list-row-{ids['C-0002']}")
    # The sheet shows the sort in use.
    toggle.tap()
    assert page.get_by_test_id("list-sort-field").input_value() == "credit"
    assert page.get_by_test_id("list-sort-dir").input_value() == "desc"
    shot(page, f"list-sort-{width}")
    page.keyboard.press("Escape")

    # The same field and operator again replaces the earlier condition.
    for value in ("Northwind", "Harbor"):
        toggle.tap()
        page.get_by_test_id("list-filter-field").select_option("name")
        page.get_by_test_id("list-filter-value").fill(value)
        page.get_by_test_id("list-apply-filter").tap()
        expect(page.locator(".phone-list > li")).to_have_count(1)
    chips = page.locator(".filter-chip")
    expect(chips).to_have_count(1)
    assert "Harbor" in chips.inner_text()


def check_report_and_assistant(page, origin, width):
    page.goto(f"{origin}/report/SHOP_CustomerReport")
    page.get_by_test_id("report-launch-btn").wait_for()
    check_no_hscroll(page, f"report-{width}")
    assert box_height(page.get_by_test_id("report-launch-btn")) >= 44


def main():
    errors = []
    with RealFormalysServer(instance="phone-e2e") as origin:
        with sync_playwright() as p:
            browser = p.chromium.launch()
            desktop = browser.new_context(viewport={"width": 1280, "height": 800}, ignore_https_errors=True)
            setup = desktop.new_page()
            login_owner(setup, origin)
            ids, order_id = seed(setup)
            state = desktop.storage_state()
            desktop.close()

            runs = [("chromium", browser, {"viewport": {"width": w, "height": h}, "has_touch": True, "is_mobile": True}, w)
                    for w, h in ((360, 780), (390, 844), (430, 932))]
            try:
                webkit = p.webkit.launch()
                runs.append(("webkit", webkit, p.devices["iPhone 13"], 390))
            except Exception as err:  # not installed: say so instead of passing silently
                print("  SKIP WebKit (not installed):", str(err).splitlines()[0])

            for name, engine, options, width in runs:
                context = engine.new_context(**options, ignore_https_errors=True, storage_state=state)
                page = context.new_page()
                page.on("pageerror", lambda e: errors.append(str(e)))
                page.on("console", lambda m: errors.append(m.text) if "Content Security Policy" in m.text else None)
                label = width if name == "chromium" else f"{name}-{width}"
                check_list(page, origin, label, ids)
                check_order(page, origin, label, ids, order_id)
                check_drawer_and_width(page, origin, label, ids)
                check_states_and_thai(page, origin, label, ids)
                check_report_and_assistant(page, origin, label)
                check_drawer_keeps_edits(page, origin, label, ids)
                check_locks_end(page, origin, label, ids)
                check_late_answers(page, origin, label, ids)
                check_phone_sort_and_conditions(page, origin, label, ids)
                # Last: it ends the page's session.
                check_sheets_end_with_their_page(page, origin, label, order_id)
                print(f"  PASS {name} {width}")
                context.close()
            browser.close()
    assert not errors, errors
    print("ALL PHONE E2E TESTS PASSED")


if __name__ == "__main__":
    main()
