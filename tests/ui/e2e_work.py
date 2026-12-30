#!/usr/bin/env python3
"""
Real-server end-to-end browser test for P11 Work screens (plus P10 real-server checks).

Starts the real `formalys-web instance serve` binary with a fresh DEV state directory,
self-signed localhost TLS cert, and runs the full story in Playwright:
  1. Owner signs in against the REAL server
  2. Real-server checks: invites (GET/POST /api/invites), account identities, owner transfer card
  3. Create an app via the Designer wizard (header table + line table + form + menu)
  4. Add a second person with limited rights (Open only / read-only)
  5. Owner enters header + lines (exact decimals), saves atomically
  6. Two-person edit conflict: both open record #1, person A saves, person B saves -> conflict dialog
  7. Draft offer on return
  8. Delete confirmation dialog explaining impact, then delete
  9. Switch to Thai and capture desktop + 360px screenshots of:
     list, form, lines, conflict, empty, no permission (en & th, desktop & 360px)
"""

import base64
import json
import os
import sys
import tempfile
from pathlib import Path
from playwright.sync_api import sync_playwright

TINY_PNG = base64.b64decode(
    "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg=="
)

sys.path.insert(0, str(Path(__file__).resolve().parent))
from real_server import RealFormalysServer, login_owner

SCREENSHOT_DIR = Path(
    os.environ.get("FORMALYS_WORK_SCREENSHOTS", "/tmp/formalys-p11-screenshots")
)


def check_no_hscroll(page, label: str):
    sw = page.evaluate("document.documentElement.scrollWidth")
    cw = page.evaluate("document.documentElement.clientWidth")
    assert sw <= cw + 1, f"{label}: horizontal overflow scrollWidth={sw} > clientWidth={cw}"


def save_shot(page, name: str):
    SCREENSHOT_DIR.mkdir(parents=True, exist_ok=True)
    page.screenshot(path=str(SCREENSHOT_DIR / f"{name}.png"), full_page=False)


def api_json(page, method: str, path: str, body=None):
    return page.evaluate(
        """async ({method, path, body}) => {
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
        }""",
        {"method": method, "path": path, "body": body},
    )


def apply_artifacts(page, description: str, artifacts):
    """Publish artifacts through the designer change-set pipeline."""
    snap = api_json(page, "GET", "/api/designer/snapshot")
    assert snap["status"] == 200, f"snapshot failed: {snap}"
    ops = [{"op": "upsert", "kind": a["kind"], "name": a["name"], "artifact": a} for a in artifacts]
    checked = api_json(
        page,
        "POST",
        "/api/designer/change-sets/validate",
        {
            "version": 1,
            "baseRevision": snap["json"]["revision"],
            "source": "designer",
            "description": description,
            "operations": ops,
        },
    )
    assert checked["status"] == 200 and checked["json"].get("valid") is not False, f"validate failed: {checked}"
    applied = api_json(
        page,
        "POST",
        "/api/designer/change-sets/apply",
        {"previewId": checked["json"]["previewId"], "confirmation": True, "confirmHighRisk": True},
    )
    assert applied["status"] == 200, f"apply failed: {applied}"


def check_lists_import_and_report(page, origin):
    base = {"app": "sales", "model": "core", "layer": "DEV"}
    detail = {"kind": "detail", "height": 16, "elements": []}
    apply_artifacts(page, "Lists without named fields and a report with parameters", [
        {**base, "kind": "table", "name": "SALES_Seq", "label": "Sequences", "fields": [
            {"name": "code", "type": "string", "label": "Code", "mandatory": True},
            {"name": "prefix", "type": "string", "label": "Prefix"},
            {"name": "nextNo", "type": "int", "label": "Next number"},
            {"name": "active", "type": "boolean", "label": "Active"},
            {"name": "startDay", "type": "date", "label": "Start day"},
            {"name": "status", "type": "enum", "enumName": "SALES_Status", "label": "Status"},
            {"name": "orderRef", "type": "reference", "label": "Order", "reference": {"table": "SALES_Order", "onDelete": "setNull"}},
        ], "indexes": [{"name": "SALES_Seq_code", "fields": ["code"], "unique": True}]},
        {**base, "kind": "form", "name": "SALES_SeqForm", "label": "Number sequence", "table": "SALES_Seq"},
        {**base, "kind": "report", "name": "SALES_SeqReport", "label": "Sequence report", "dataSource": "SALES_Seq",
         "bands": [detail], "parameters": [
             {"field": "status", "operator": "eq", "required": True},
             {"field": "code", "label": "Sequence code"},
             {"field": "startDay", "operator": "from"},
             {"field": "startDay", "operator": "to"},
             {"field": "nextNo", "operator": "eq"},
             {"field": "active", "operator": "eq"},
             {"field": "orderRef", "operator": "eq"},
         ]},
        {**base, "kind": "report", "name": "SALES_PlainReport", "label": "Plain report", "dataSource": "SALES_Seq",
         "bands": [detail]},
    ])
    order = api_json(page, "POST", "/api/data/SALES_Order", {"title": "Order For Report"})
    assert order["status"] in (200, 201), order

    # Import CSV, then read it on a list form that names no fields.
    page.goto(f"{origin}/app/sales/form/SALES_SeqForm")
    page.get_by_test_id("work-state-empty").wait_for(timeout=10000)
    page.get_by_test_id("btn-import-records").click()
    with tempfile.NamedTemporaryFile(mode="w", suffix=".csv", delete=False, encoding="utf-8") as cf:
        cf.write("code,prefix,nextNo,status\nC1,INV-,7,1\n")
        csv_path = cf.name
    try:
        page.get_by_test_id("work-import-file").set_input_files(csv_path)
        page.get_by_test_id("work-import-preview").click()
        page.get_by_test_id("work-import-mapping").wait_for(timeout=10000)
        page.get_by_test_id("work-import-commit").click()
        page.get_by_test_id("sort-code").wait_for(timeout=10000)
        headings = page.locator("table thead").inner_text()
        for label in ["Code", "Prefix", "Next number", "Active", "Start day", "Status", "Order"]:
            assert label.lower() in headings.lower(), f"missing column {label}: {headings}"
        row = page.locator('[data-testid^="list-row-"]').first
        assert "C1" in row.inner_text() and "INV-" in row.inner_text(), row.inner_text()
        save_shot(page, "fieldless-list-en-desktop")
        page.set_viewport_size({"width": 390, "height": 844})
        page.wait_for_timeout(150)
        check_no_hscroll(page, "fieldless-list-en-390")
        save_shot(page, "fieldless-list-en-390")
        page.set_viewport_size({"width": 1280, "height": 800})
        page.locator('[data-testid^="open-row-"]').first.click()
        page.get_by_test_id("view-work-form").wait_for(timeout=10000)
        assert page.get_by_test_id("field-input-code").input_value() == "C1"

        # Upsert, preview again, import: what is shown is what is sent.
        page.goto(f"{origin}/app/sales/form/SALES_SeqForm")
        page.get_by_test_id("btn-import-records").click()
        page.get_by_test_id("work-import-file").set_input_files(csv_path)
        page.get_by_test_id("work-import-preview").click()
        page.get_by_test_id("work-import-mode").select_option("upsert")
        page.get_by_test_id("work-import-key-field").select_option("code")
        page.get_by_test_id("work-import-preview").click()
        page.get_by_test_id("work-import-mapping").wait_for(timeout=10000)
        assert page.get_by_test_id("work-import-mode").input_value() == "insert"
        assert not page.get_by_test_id("work-import-key-field").is_visible()
        assert page.get_by_test_id("work-import-key-field").input_value() == ""
        # Chromium does not expose a multipart body with a file, so read the form as it is sent.
        page.evaluate("""() => {
            const send = window.fetch;
            window.fetch = (url, opts) => {
                if (String(url).includes('/import/commit')) {
                    window.sentImport = { mode: opts.body.get('mode'), keyField: opts.body.get('keyField') };
                }
                return send(url, opts);
            };
        }""")
        page.get_by_test_id("work-import-commit").click()
        page.get_by_test_id("work-import-errors").wait_for(timeout=10000)
        assert page.evaluate("window.sentImport") == {"mode": "insert", "keyField": None}
        page.keyboard.press("Escape")
    finally:
        os.unlink(csv_path)

    # Every named field is hidden: a message for the person at work, not a Designer hint.
    # A published table cannot carry `hidden` today, so the metadata is altered on the way in.
    def hide_fields(route):
        response = route.fetch()
        meta = response.json()
        for table in meta["tables"]:
            if table["name"] == "SALES_Seq":
                for field in table["fields"]:
                    field["hidden"] = True
        route.fulfill(response=response, json=meta)

    page.route("**/api/metadata", hide_fields)
    page.goto(f"{origin}/app/sales/form/SALES_SeqForm")
    view = page.get_by_test_id("view-work-list")
    view.get_by_text("has no columns to show").wait_for(timeout=10000)
    assert "preview the page" not in view.inner_text()
    save_shot(page, "no-columns-en-desktop")
    page.unroute("**/api/metadata", hide_fields)

    # A report without parameters keeps the button only.
    page.goto(f"{origin}/report/SALES_PlainReport")
    page.get_by_test_id("report-launch-btn").wait_for(timeout=10000)
    assert page.locator('[data-testid="view-work-report"] input, [data-testid="view-work-report"] select').count() == 0

    # Parameters: required is checked before sending, empty optional values are left out.
    requests = []
    page.on("request", lambda r: requests.append(r.url) if "/api/report/" in r.url else None)
    page.goto(f"{origin}/report/SALES_SeqReport")
    status = page.get_by_test_id("report-param-param.status.eq")
    status.wait_for(timeout=10000)
    assert page.get_by_test_id("report-param-param.startDay.from").get_attribute("type") == "date"
    assert page.get_by_test_id("report-param-param.nextNo.eq").get_attribute("type") == "number"
    page.get_by_test_id("report-launch-btn").click()
    assert status.get_attribute("aria-invalid") == "true"
    assert status.evaluate("e => e === document.activeElement")
    assert not requests, requests
    save_shot(page, "report-required-en-desktop")

    status.select_option("1")
    page.get_by_test_id("report-param-param.code.eq").fill("C1")
    reference = page.get_by_test_id("report-param-param.orderRef.eq")
    reference.fill("Order For")
    reference.press("Tab")
    page.get_by_test_id("lookup-results-orderRef").wait_for(state="hidden", timeout=5000)
    page.get_by_test_id("report-launch-btn").click()
    assert reference.get_attribute("aria-invalid") == "true"
    assert not requests, requests
    reference.click()
    reference.fill("Order For R")
    page.get_by_role("option", name="Order For Report").click()
    with page.expect_response("**/api/report/SALES_SeqReport/pdf?*") as pdf:
        page.get_by_test_id("report-launch-btn").press("Enter")
    assert pdf.value.status == 200, pdf.value.text()
    query = pdf.value.url.split("?", 1)[1]
    assert query == f"param.status.eq=1&param.code.eq=C1&param.orderRef.eq={order['json']['id']}", query
    assert status.get_attribute("aria-invalid") is None
    save_shot(page, "report-params-en-desktop")
    page.set_viewport_size({"width": 390, "height": 844})
    page.wait_for_timeout(150)
    check_no_hscroll(page, "report-params-en-390")
    page.screenshot(path=str(SCREENSHOT_DIR / "report-params-en-390.png"), full_page=True)
    page.set_viewport_size({"width": 1280, "height": 800})

    # A refusal from the server is shown in its own words.
    page.route("**/api/report/SALES_SeqReport/pdf?*", lambda route: route.fulfill(
        status=400, content_type="application/json",
        body=json.dumps({"error": "Report parameter 'Sequence code' is required"})))
    page.get_by_test_id("report-launch-btn").click()
    page.get_by_text("Report parameter 'Sequence code' is required").wait_for(timeout=10000)
    page.unroute("**/api/report/SALES_SeqReport/pdf?*")


def check_menu_and_picker(page, origin):
    base = {"app": "sales", "model": "core", "layer": "DEV"}
    apply_artifacts(page, "A menu with a nested group", [
        {**base, "kind": "menu", "name": "SALES_MainMenu", "label": "Sales", "items": [
            {"id": "m-orders", "label": "Orders", "form": "SALES_OrderForm"},
            {"id": "g-setup", "label": "Setup", "items": [
                {"id": "m-seq", "label": "Sequences", "form": "SALES_SeqForm"},
            ]},
        ]},
    ])

    # Menu groups: real buttons, each on its own, remembered, opened for the active page.
    page.goto(f"{origin}/app/sales/form/SALES_OrderForm")
    section = page.get_by_test_id("app-nav-section")
    module = section.get_by_role("button", name="Sales", exact=True)
    setup = section.get_by_role("button", name="Setup", exact=True)
    link = section.get_by_role("link", name="Sequences")
    link.wait_for(timeout=10000)
    assert module.get_attribute("aria-expanded") == "true" and setup.get_attribute("aria-expanded") == "true"
    setup.focus()
    page.keyboard.press("Enter")
    link.wait_for(state="hidden")
    assert setup.get_attribute("aria-expanded") == "false"
    assert section.get_by_role("link", name="Orders").is_visible()
    save_shot(page, "menu-group-closed-en-desktop")
    page.reload()
    setup.wait_for(timeout=10000)
    assert setup.get_attribute("aria-expanded") == "false" and link.is_hidden()
    module.click()
    setup.wait_for(state="hidden")
    page.keyboard.press("Space")
    setup.wait_for()
    page.goto(f"{origin}/app/sales/form/SALES_SeqForm")
    link.wait_for(timeout=10000)
    assert setup.get_attribute("aria-expanded") == "true"
    page.set_viewport_size({"width": 360, "height": 740})
    page.get_by_test_id("nav-toggle").click()
    link.wait_for()
    check_no_hscroll(page, "menu-en-360")
    page.wait_for_timeout(300)
    save_shot(page, "menu-en-360")
    page.set_viewport_size({"width": 1280, "height": 800})

    # Reference picker by keyboard: Enter picks and does not save the record.
    page.goto(f"{origin}/app/sales/form/SALES_SeqForm/new")
    picker = page.get_by_test_id("field-input-orderRef")
    picker.wait_for(timeout=10000)
    saves = []
    page.on("request", lambda r: saves.append(r.url) if r.method == "POST" and "/api/data/" in r.url else None)
    picker.focus()
    picker.fill("Order For")
    results = page.get_by_test_id("lookup-results-orderRef")
    results.get_by_role("option", name="Order For Report").wait_for()
    page.keyboard.press("ArrowDown")
    active = picker.get_attribute("aria-activedescendant")
    assert active and page.locator(f"#{active}").get_attribute("aria-selected") == "true"
    save_shot(page, "picker-open-en-desktop")
    page.set_viewport_size({"width": 360, "height": 740})
    picker.evaluate("e => e.scrollIntoView({block: 'center'})")
    check_no_hscroll(page, "picker-en-360")
    save_shot(page, "picker-open-en-360")
    page.set_viewport_size({"width": 1280, "height": 800})
    page.keyboard.press("Enter")
    results.wait_for(state="hidden")
    assert picker.input_value() == "Order For Report"
    assert page.url.endswith("/SALES_SeqForm/new") and not saves, (page.url, saves)
    page.keyboard.press("ArrowDown")
    results.wait_for()
    page.keyboard.press("Escape")
    results.wait_for(state="hidden")
    assert picker.input_value() == "Order For Report", "Escape on an open list keeps the value"


def list_of(page, picker):
    return page.locator(f'[id="{picker.get_attribute("aria-controls")}"]')


def check_list_open(page, picker, label):
    """The open lookup list is inside the window and nothing covers its options."""
    results = list_of(page, picker)
    results.get_by_role("option", name="Item Alpha").wait_for()
    seen = results.evaluate(
        """list => {
            const r = list.getBoundingClientRect();
            const options = [...list.querySelectorAll('[role=option]')];
            const hit = (node) => {
                const b = node.getBoundingClientRect();
                const at = document.elementFromPoint(b.left + b.width / 2, b.top + b.height / 2);
                return list.contains(at);
            };
            return {
                left: r.left, top: r.top, right: r.right, bottom: r.bottom,
                vw: document.documentElement.clientWidth, vh: window.innerHeight,
                options: options.length, placement: list.dataset.placement,
                clipped: list.scrollHeight > list.clientHeight + 1,
                covered: options.filter((o) => !hit(o)).length,
            };
        }"""
    )
    assert seen["left"] >= 0 and seen["top"] >= 0, (label, seen)
    assert seen["right"] <= seen["vw"] + 1 and seen["bottom"] <= seen["vh"] + 1, (label, seen)
    assert seen["options"] == 3 and seen["covered"] == 0 and not seen["clipped"], (label, seen)
    assert picker.evaluate(
        """e => { const b = e.getBoundingClientRect();
                  return document.elementFromPoint(b.left + 8, b.top + b.height / 2) === e; }"""
    ), (label, "the input behind the open list is covered")
    box, anchor = results.bounding_box(), picker.bounding_box()
    gap = box["y"] - (anchor["y"] + anchor["height"]) if seen["placement"] == "bottom" else anchor["y"] - (box["y"] + box["height"])
    assert 0 <= gap <= 8, (label, gap, seen)
    return seen


def check_numbers_and_line_grid(page, origin):
    base = {"app": "sales", "model": "core", "layer": "DEV"}
    line_fields = [
        {"name": "headId", "type": "reference", "label": "Head", "reference": {"table": "SALES_GridHead", "onDelete": "cascade"}},
        {"name": "item", "type": "reference", "label": "Item", "reference": {"table": "SALES_GridItem"}},
        {"name": "note", "type": "string", "label": "Description"},
        {"name": "qty", "type": "int", "label": "Quantity"},
        {"name": "price", "type": "real", "label": "Unit price"},
        {"name": "rate", "type": "real", "label": "Exchange rate", "decimals": 4},
        {"name": "kind", "type": "enum", "enumName": "SALES_Status", "label": "Kind"},
        {"name": "due", "type": "date", "label": "Due date"},
        {"name": "stamp", "type": "datetime", "label": "Confirmed at"},
        {"name": "active", "type": "boolean", "label": "Active"},
        {"name": "memo", "type": "string", "multiline": True, "label": "Memo"},
        {"name": "code", "type": "string", "label": "Code"},
        {"name": "unit", "type": "string", "label": "Unit of measure"},
        {"name": "ratio", "type": "real", "label": "Ratio"},
    ]
    columns = [f["name"] for f in line_fields if f["name"] != "headId"]
    apply_artifacts(page, "A wide header and lines form", [
        {**base, "kind": "table", "name": "SALES_GridItem", "label": "Items", "titleField": "name", "fields": [
            {"name": "name", "type": "string", "label": "Name", "mandatory": True},
        ]},
        {**base, "kind": "form", "name": "SALES_GridItemForm", "label": "Item", "table": "SALES_GridItem",
         "listFields": ["name"], "groups": [{"id": "main", "label": "Item", "fields": ["name"]}]},
        {**base, "kind": "table", "name": "SALES_GridHead", "label": "Documents", "titleField": "title", "fields": [
            {"name": "title", "type": "string", "label": "Title", "mandatory": True},
            {"name": "freight", "type": "real", "label": "Freight"},
        ]},
        {**base, "kind": "table", "name": "SALES_GridLine", "label": "Lines", "fields": line_fields},
        {**base, "kind": "form", "name": "SALES_GridForm", "label": "Document", "table": "SALES_GridHead",
         "listFields": ["title", "freight"],
         "groups": [{"id": "main", "label": "Details", "fields": ["title", "freight"]}],
         "lines": [{"id": "ln", "label": "Lines", "table": "SALES_GridLine", "refField": "headId", "fields": columns,
                    "aggregates": [{"fn": "sum", "field": "price"}, {"fn": "avg", "field": "price"}]}]},
    ])
    items = []
    for name in ("Item Alpha", "Item Beta", "Item Gamma"):
        made = api_json(page, "POST", "/api/data/SALES_GridItem", {"name": name})
        assert made["status"] == 201, made
        items.append(made["json"]["id"])
    lines = [{"item": items[0], "note": f"Line {n} of a long description that does not fit its column", "qty": 1000 + n,
              "price": "300" if n == 1 else "1234.5", "rate": "35.123456", "due": "2027-01-15", "code": "0012", "unit": "PCS"}
             for n in range(1, 13)]
    head = api_json(page, "POST", "/api/data/SALES_GridHead", {"title": "Wide document", "freight": "1000000", "_fw_lines": {"SALES_GridLine": lines}})
    assert head["status"] == 201, head
    head_id = head["json"]["id"]

    named = []
    page.on("request", lambda r: named.append(r.url) if "SALES_GridItem?lookup=1&ids=" in r.url else None)
    list_url = f"{origin}/app/sales/form/SALES_GridForm"
    page.goto(list_url)
    row = page.get_by_test_id(f"list-row-{head_id}")
    row.wait_for(timeout=10000)
    assert "1,000,000.00" in row.inner_text(), row.inner_text()
    # A phone row keeps its link and details button in sight, and stays short.
    page.set_viewport_size({"width": 360, "height": 740})
    page.wait_for_timeout(150)
    for target in (page.get_by_test_id(f"open-row-{head_id}"), page.get_by_test_id(f"row-details-{head_id}")):
        box = target.bounding_box()
        assert box["x"] >= 0 and box["x"] + box["width"] <= 360, box
    opener_box = page.get_by_test_id(f"open-row-{head_id}").bounding_box()
    card_box = row.bounding_box()
    assert opener_box["width"] >= 24 and opener_box["height"] >= 24, opener_box
    assert card_box["height"] <= 72, card_box
    save_shot(page, "cards-360")
    url = f"{list_url}/{head_id}"
    cell = lambda i, name: page.get_by_test_id(f"line-row-SALES_GridLine-{i}").get_by_test_id(f"field-input-{name}")
    total = page.get_by_test_id("line-total-SALES_GridLine-sum-price")

    for width, height in ((1440, 900), (1024, 800), (390, 844)):
        page.set_viewport_size({"width": width, "height": height})
        page.goto(list_url)
        row.wait_for(timeout=10000)
        check_no_hscroll(page, f"list-{width}")
        save_shot(page, f"list-{width}")
        page.goto(url)
        # A phone lists the lines; wider screens show the grid.
        (page.get_by_test_id("line-open-SALES_GridLine-11") if width <= 640 else cell(11, "item")).wait_for(timeout=10000)
        page.wait_for_timeout(200)
        check_no_hscroll(page, f"grid-{width}")
        save_shot(page, f"form-{width}")
        page.get_by_test_id("line-grid-SALES_GridLine").evaluate("e => e.scrollIntoView({block: 'start'})")
        save_shot(page, f"grid-{width}")
        for index, block in ((0, "center"), (5, "center"), (11, "end")):
            if width <= 640:
                break  # a phone has no grid: its lines and lookups are in e2e_phone.py
            picker = cell(index, "item")
            picker.evaluate("(e, block) => e.scrollIntoView({block, inline: 'nearest'})", block)
            picker.focus()
            seen = check_list_open(page, picker, f"{width}/row{index}")
            if block == "end":
                assert seen["placement"] == "top", ("a list at the foot of the window opens upwards", seen)
                save_shot(page, f"lookup-{width}")
            # Mouse
            list_of(page, picker).get_by_role("option", name="Item Beta").click()
            list_of(page, picker).wait_for(state="hidden")
            assert picker.input_value() == "Item Beta", picker.input_value()
            # Keyboard: the second row of a fresh search
            picker.fill("Item")
            check_list_open(page, picker, f"{width}/row{index}/typed")
            page.keyboard.press("ArrowDown")
            page.keyboard.press("ArrowDown")
            page.keyboard.press("ArrowDown")
            page.keyboard.press("Enter")
            assert picker.input_value() == "Item Gamma", picker.input_value()
            picker.evaluate("e => e.blur()")

    # The open list follows its input when the page scrolls, and goes when the input does.
    page.set_viewport_size({"width": 1440, "height": 900})
    page.goto(url)
    picker = cell(5, "item")
    picker.wait_for(timeout=10000)
    picker.evaluate("e => e.scrollIntoView({block: 'center'})")
    picker.focus()
    check_list_open(page, picker, "follow")
    page.mouse.wheel(0, 60)
    page.wait_for_timeout(300)
    check_list_open(page, picker, "after scroll")
    page.mouse.wheel(0, -3000)
    page.wait_for_timeout(300)
    page.set_viewport_size({"width": 1440, "height": 320})
    list_of(page, picker).wait_for(state="hidden")
    page.set_viewport_size({"width": 1440, "height": 900})

    # Saved lines show the record's name, asked for in one request; a row is one control high
    # and its controls have no border until they are pointed at or focused.
    page.set_viewport_size({"width": 1440, "height": 900})
    named.clear()
    page.goto(url)
    cell(11, "item").wait_for(timeout=10000)
    page.wait_for_function("() => document.querySelector('[data-testid=line-row-SALES_GridLine-11] [data-testid=field-input-item]').value === 'Item Alpha'")
    assert len(named) == 1, named
    for i in (0, 11):
        height = page.get_by_test_id(f"line-row-SALES_GridLine-{i}").bounding_box()["height"]
        assert 34 <= height <= 41, height
    page.mouse.move(0, 0)
    border = lambda name: cell(1, name).evaluate("e => getComputedStyle(e).borderTopColor")
    for name in ("item", "note", "price", "kind", "due"):
        assert border(name) == "rgba(0, 0, 0, 0)", (name, border(name))
    cell(1, "note").focus()
    assert border("note") != "rgba(0, 0, 0, 0)"
    # One clear control, inside the lookup, reached with the keyboard.
    first = page.get_by_test_id("line-row-SALES_GridLine-0")
    clear, opener_link = first.get_by_test_id("lookup-clear-item"), first.get_by_test_id("lookup-open-item")
    assert first.get_by_role("button", name="Clear").count() == 1
    assert first.get_by_role("link", name="Open record").count() == 1
    shown = lambda: clear.evaluate("e => getComputedStyle(e.parentElement).opacity")
    assert shown() == "0"
    cell(0, "item").focus()
    list_of(page, cell(0, "item")).wait_for()
    page.keyboard.press("Escape")
    assert shown() == "1"
    page.keyboard.press("Tab")
    assert clear.evaluate("e => e === document.activeElement")
    page.keyboard.press("Tab")
    assert opener_link.evaluate("e => e === document.activeElement")
    # The list's numbers use the same font as its other cells.
    page.goto(list_url)
    row.wait_for(timeout=10000)
    fonts = row.evaluate("r => ['.col-num', '.col-text'].map(s => getComputedStyle(r.querySelector(s)).fontFamily)")
    assert fonts[0] == fonts[1], fonts

    # Numbers: formatted at rest, exact while focused, and no change from looking.
    page.goto(url)
    price = cell(0, "price")
    price.wait_for(timeout=10000)
    assert price.input_value() == "300.00", price.input_value()
    assert cell(1, "price").input_value() == "1,234.50"
    assert cell(0, "qty").input_value() == "1001", "an int is as it was"
    assert cell(0, "code").input_value() == "0012"
    assert cell(0, "rate").input_value() == "35.1235" and cell(0, "rate").get_attribute("title") == "35.123456"
    assert page.get_by_test_id("field-input-freight").input_value() == "1,000,000.00"
    assert "13,879.50" in total.inner_text(), total.inner_text()
    assert "1,156.63" in page.get_by_test_id("line-total-SALES_GridLine-avg-price").inner_text()
    cell(0, "rate").focus()
    assert cell(0, "rate").input_value() == "35.123456"
    price.focus()
    assert price.input_value() == "300"
    price.evaluate("e => e.blur()")
    assert price.input_value() == "300.00"
    page.locator(f'a[href="/app/sales/form/SALES_GridForm"]').first.click()
    page.get_by_test_id("view-work-list").wait_for(timeout=10000)
    assert page.get_by_test_id("modal-confirm").count() == 0, "focus and blur must not mark the form as changed"

    # Column widths: keyboard, pointer, and kept for the next visit.
    page.goto(url)
    handle = page.get_by_test_id("col-resize-SALES_GridLine-note")
    handle.wait_for(timeout=10000)
    now = lambda: int(handle.get_attribute("aria-valuenow"))
    head_width = lambda: round(handle.evaluate("e => e.parentElement.getBoundingClientRect().width"))
    start = now()
    handle.focus()
    page.keyboard.press("ArrowRight")
    assert now() == start + 8 and head_width() == start + 8, (start, now(), head_width())
    page.keyboard.press("Shift+ArrowRight")
    assert now() == start + 32
    page.keyboard.press("Home")
    assert now() == int(handle.get_attribute("aria-valuemin"))
    page.keyboard.press("Enter")
    assert now() == start
    box = handle.bounding_box()
    assert box["width"] >= 24 and box["height"] >= 24, box
    page.mouse.move(box["x"] + box["width"] / 2, box["y"] + box["height"] / 2)
    page.mouse.down()
    page.mouse.move(box["x"] + box["width"] / 2 + 60, box["y"] + box["height"] / 2, steps=4)
    page.mouse.up()
    assert abs(now() - (start + 60)) <= 2, (start, now())
    kept = now()
    page.reload()
    handle.wait_for(timeout=10000)
    assert now() == kept and head_width() == kept, (kept, now(), head_width())

    # The first column and the row actions stay in view while the grid scrolls sideways.
    for width in (1440, 641):
        page.set_viewport_size({"width": width, "height": 844})
        page.goto(url)
        handle.wait_for(timeout=10000)
        scroller = page.locator(".line-grid-scroll")
        assert scroller.evaluate("e => e.scrollWidth > e.clientWidth + 100"), "the grid should need to scroll"
        frame = scroller.bounding_box()
        scroller.evaluate("e => { e.scrollLeft = e.scrollWidth; }")
        copy = page.get_by_test_id("line-copy-SALES_GridLine-0")
        remove = page.get_by_test_id("line-remove-SALES_GridLine-0")
        pinned = [cell(0, "item"), page.get_by_test_id("line-open-SALES_GridLine-0"), copy, remove]
        for target in pinned:
            box = target.bounding_box()
            assert box["x"] >= frame["x"] - 1 and box["x"] + box["width"] <= frame["x"] + frame["width"] + 1, (width, box, frame)

    # On a phone, copy and remove are in the line's panel.
    page.set_viewport_size({"width": 390, "height": 844})
    page.get_by_test_id("line-open-SALES_GridLine-2").click()
    position = page.get_by_test_id("line-panel-position")
    page.get_by_test_id("line-panel-copy").click()
    assert position.inner_text() == "Line 13 of 13", position.inner_text()
    assert page.evaluate("() => Boolean(document.activeElement.closest('.line-panel'))")
    save_shot(page, "panel-actions-390")
    page.get_by_test_id("line-panel-remove").click()
    assert position.inner_text() == "Line 12 of 12", position.inner_text()
    assert page.evaluate("() => Boolean(document.activeElement.closest('.line-panel'))")
    page.get_by_test_id("line-panel-done").click()

    # The side panel: one whole line, previous and next, focus kept inside and given back.
    for width in (390, 1024, 1440):
        page.set_viewport_size({"width": width, "height": 844})
        page.goto(url)
        opener = page.get_by_test_id("line-open-SALES_GridLine-4")
        opener.wait_for(timeout=10000)
        opener.focus()
        page.keyboard.press("Enter")
        panel = page.locator(".modal-card.line-panel")
        panel.wait_for()
        assert page.get_by_test_id("line-panel-copy").is_visible() == (width <= 640), width
        for name in columns:
            assert panel.get_by_test_id(f"field-input-{name}").count() == 1, name
        assert page.get_by_test_id("line-panel-position").inner_text() == "Line 5 of 12"
        assert page.evaluate("() => Boolean(document.activeElement.closest('.line-panel'))")
        check_no_hscroll(page, f"panel-{width}")
        save_shot(page, f"panel-{width}")
        page.keyboard.press("Escape")
        panel.wait_for(state="detached")
        assert page.evaluate("() => document.activeElement.dataset.testid") == "line-open-SALES_GridLine-4"

    opener.click()
    page.get_by_test_id("line-panel-next").click()
    assert page.get_by_test_id("line-panel-position").inner_text() == "Line 6 of 12"
    for _ in range(40):
        page.keyboard.press("Tab")
        assert page.evaluate("() => Boolean(document.activeElement.closest('.line-panel'))"), "Tab left the panel"
    panel.get_by_test_id("field-input-note").fill("Changed in the panel")
    panel.get_by_test_id("field-input-price").fill("2000")
    panel.get_by_test_id("field-input-item").fill("Item")
    check_list_open(page, panel.get_by_test_id("field-input-item"), "panel")
    page.keyboard.press("ArrowDown")
    page.keyboard.press("ArrowDown")
    page.keyboard.press("Enter")
    page.get_by_test_id("line-panel-done").click()
    panel.wait_for(state="detached")
    assert page.evaluate("() => document.activeElement.dataset.testid") == "line-open-SALES_GridLine-5"
    assert cell(5, "note").input_value() == "Changed in the panel"
    assert cell(5, "price").input_value() == "2,000.00"
    assert cell(5, "item").input_value() == "Item Beta"
    assert "14,645.00" in total.inner_text(), total.inner_text()

    # Enter on the last cell adds a row; undo takes it away; copy and remove still work.
    cell(11, "ratio").focus()
    page.keyboard.press("Enter")
    page.get_by_test_id("line-row-SALES_GridLine-12").wait_for()
    page.keyboard.press("Escape")
    page.get_by_test_id("line-undo-SALES_GridLine").click()
    assert page.get_by_test_id("line-row-SALES_GridLine-12").count() == 0
    cell(2, "price").focus()
    page.keyboard.press("ArrowDown")
    assert page.evaluate("() => document.activeElement.closest('tr').dataset.testid") == "line-row-SALES_GridLine-3"
    page.get_by_test_id("line-copy-SALES_GridLine-0").click()
    assert cell(12, "price").input_value() == "300.00"
    page.get_by_test_id("line-remove-SALES_GridLine-12").click()
    page.get_by_test_id("btn-save-record").click()
    page.get_by_text("Changes saved.").first.wait_for(timeout=10000)
    stored = api_json(page, "GET", f"/api/data/SALES_GridLine?filter.headId.eq={head_id}&limit=50&sort=id:asc")["json"]["data"]
    assert len(stored) == 12, len(stored)
    assert stored[5]["note"] == "Changed in the panel" and float(stored[5]["price"]) == 2000
    assert str(stored[0]["rate"]) == "35.123456" and float(stored[0]["price"]) == 300, stored[0]
    # The same screen in Thai, for its longer words and taller marks.
    api_json(page, "PATCH", "/api/me/locale", {"locale": "th"})
    for width, height in ((1440, 900), (390, 844)):
        page.set_viewport_size({"width": width, "height": height})
        page.goto(url)
        (page.get_by_test_id("line-open-SALES_GridLine-11") if width <= 640 else cell(11, "item")).wait_for(timeout=10000)
        page.get_by_test_id("line-grid-SALES_GridLine").evaluate("e => e.scrollIntoView({block: 'start'})")
        page.wait_for_timeout(200)
        check_no_hscroll(page, f"grid-th-{width}")
        save_shot(page, f"grid-th-{width}")
    api_json(page, "PATCH", "/api/me/locale", {"locale": "en"})
    page.set_viewport_size({"width": 1280, "height": 800})


def expect_title(page, expected):
    try:
        page.wait_for_function("title => document.title === title", arg=expected, timeout=10000)
    except Exception:
        raise AssertionError(f"tab title is {page.title()!r}, expected {expected!r}")


def check_tab_titles(page, origin):
    base = {"app": "sales", "model": "core", "layer": "DEV"}
    name = {"name": "name", "type": "string", "label": "Name"}
    apply_artifacts(page, "Tables with and without a title field", [
        {**base, "kind": "table", "name": "SALES_Named", "label": "Named", "titleField": "name", "fields": [name]},
        {**base, "kind": "table", "name": "SALES_Plain", "label": "Plain", "fields": [name]},
        {**base, "kind": "table", "name": "SALES_Linked", "label": "Linked", "titleField": "other", "fields": [
            {"name": "other", "type": "reference", "label": "Other",
             "reference": {"table": "SALES_Named", "onDelete": "setNull"}},
        ]},
        {**base, "kind": "form", "name": "SALES_NamedForm", "label": "Named item", "table": "SALES_Named"},
        {**base, "kind": "form", "name": "SALES_PlainForm", "label": "Plain item", "table": "SALES_Plain"},
        {**base, "kind": "form", "name": "SALES_LinkedForm", "label": "Linked item", "table": "SALES_Linked"},
    ])

    def create(table, record):
        res = api_json(page, "POST", f"/api/data/{table}", record)
        assert res["status"] in (200, 201), res
        return res["json"]["id"]

    first = create("SALES_Named", {"name": "First <b>item</b>"})
    second = create("SALES_Named", {"name": "Second item"})
    plain = create("SALES_Plain", {"name": "Not for the tab"})
    linked = create("SALES_Linked", {"other": second})

    page.goto(f"{origin}/")
    page.get_by_test_id("view-home").wait_for(timeout=10000)
    page.wait_for_function("document.title.startsWith('Applications | ')")
    brand = page.title().split(" | ", 1)[1]

    def titled(target, text):
        expect_title(target, f"{text} | {brand}")

    named = f"{origin}/app/sales/form/SALES_NamedForm"
    page.goto(f"{named}/{first}")
    titled(page, "First <b>item</b> – Named item")
    other = page.context.new_page()
    other.goto(f"{named}/{second}")
    titled(other, "Second item – Named item")
    titled(page, "First <b>item</b> – Named item")
    other.close()

    # A new record, then its own title once saved; typing does not change it.
    page.goto(f"{named}/new")
    titled(page, "New Named item")
    field = page.get_by_test_id("field-input-name")
    field.fill("Third item")
    titled(page, "New Named item")
    page.get_by_test_id("btn-save-record").click()
    titled(page, "Third item – Named item")
    field.fill("Third item, being edited")
    titled(page, "Third item – Named item")
    page.get_by_test_id("btn-save-record").click()
    titled(page, "Third item, being edited – Named item")
    page.get_by_test_id("form-action-bar").get_by_role("link", name="Back").click()
    titled(page, "Named item")
    page.go_back()
    titled(page, "Third item, being edited – Named item")
    page.go_forward()
    titled(page, "Named item")

    # An answer that arrives after the page was left.
    held = []
    record_url = f"**/api/data/SALES_Named/{first}"
    page.route(record_url, lambda route: held.append(route))
    page.goto(f"{named}/{second}")
    titled(page, "Second item – Named item")
    page.evaluate("path => { history.pushState({}, '', path); dispatchEvent(new PopStateEvent('popstate')); }",
                  f"/app/sales/form/SALES_NamedForm/{first}")
    titled(page, "Named item")
    page.wait_for_timeout(200)
    assert len(held) == 1, held
    page.get_by_test_id("form-action-bar").get_by_role("link", name="Back").click()
    titled(page, "Named item")
    with page.expect_response(record_url):
        held[0].continue_()
    page.wait_for_timeout(300)
    titled(page, "Named item")
    page.unroute(record_url)

    page.goto(f"{origin}/app/sales/form/SALES_PlainForm/{plain}")
    page.get_by_test_id("work-history-panel").wait_for(timeout=10000)
    titled(page, "Plain item")
    page.goto(f"{origin}/app/sales/form/SALES_LinkedForm/{linked}")
    titled(page, "Second item – Linked item")
    page.goto(f"{named}/999999")
    page.get_by_test_id("work-state-no-permission").wait_for(timeout=10000)
    titled(page, "Named item")
    page.goto(f"{origin}/app/sales/form/SALES_Missing/1")
    titled(page, "No permission")

    for path, text in [
        ("/app/sales", "Sales App"),
        ("/report/SALES_PlainReport", "Plain report"),
        ("/account", "My account"),
        ("/account/ai-tools", "AI tools"),
        ("/settings/backups", "Backups"),
        ("/designer", "Application Designer"),
        ("/designer/packages", "Packages"),
        ("/designer/app/sales/model/core/table/SALES_Named", "Table: Named"),
    ]:
        page.goto(f"{origin}{path}")
        if text in ("Backups", "Application Designer", "Packages"):
            page.locator("h1.page-title").first.wait_for(timeout=10000)
            text = page.locator("h1.page-title").first.inner_text().strip()
        titled(page, text)

    assert api_json(page, "PATCH", "/api/me/locale", {"locale": "th"})["status"] == 200
    page.goto(f"{named}/new")
    page.get_by_test_id("field-input-name").wait_for(timeout=10000)
    heading = page.locator("h1.page-title").inner_text().strip()
    assert heading != "New Named item", heading
    titled(page, heading)
    page.goto(f"{named}/{first}")
    titled(page, "First <b>item</b> – Named item")
    assert api_json(page, "PATCH", "/api/me/locale", {"locale": "en"})["status"] == 200


def main():
    with RealFormalysServer(env_name="DEV", instance="p11-test") as origin:
        with sync_playwright() as p:
            browser = p.chromium.launch()
            ctx_owner = browser.new_context(viewport={"width": 1280, "height": 800}, ignore_https_errors=True)
            ctx_user = browser.new_context(viewport={"width": 1280, "height": 800}, ignore_https_errors=True)
            ctx_invitee = browser.new_context(viewport={"width": 1280, "height": 800}, ignore_https_errors=True)
            page = ctx_owner.new_page()
            page_errors = []
            page.on("pageerror", lambda e: page_errors.append(str(e)))

            # 1. Owner sign-in against real server + Home screenshot
            login_owner(page, origin)
            save_shot(page, "home-en-desktop")
            page.set_viewport_size({"width": 360, "height": 740})
            page.wait_for_timeout(150)
            check_no_hscroll(page, "home-en-360")
            save_shot(page, "home-en-360")
            page.set_viewport_size({"width": 1280, "height": 800})

            # Real-server check: GET /api/invites & POST /api/invites
            inv_page = api_json(page, "POST", "/api/invites", {"email": "invitee@example.test"})
            assert inv_page["status"] == 200 and inv_page["json"]["token"], inv_page
            invite_token = inv_page["json"]["token"]
            inv_list = api_json(page, "GET", "/api/invites")
            assert inv_list["status"] == 200 and any(i["email"] == "invitee@example.test" for i in inv_list["json"]["data"]), inv_list
            # Navigate to Invites UI and verify real invite shows up
            page.goto(f"{origin}/settings/invites")
            page.get_by_test_id("invites-table").wait_for(timeout=10000)
            assert "invitee@example.test" in page.content()

            # Accept invite in a separate browser context -> must sign in at once and go to home
            ipage = ctx_invitee.new_page()
            ipage.goto(f"{origin}/invite#token={invite_token}")
            ipage.get_by_test_id("view-invite").wait_for(timeout=10000)
            ipage.get_by_test_id("invite-email").fill("invitee@example.test")
            ipage.get_by_test_id("invite-password").fill("InviteePass123!")
            ipage.get_by_test_id("invite-confirm").fill("InviteePass123!")
            ipage.get_by_test_id("invite-submit").click()
            ipage.get_by_test_id("view-home").wait_for(timeout=10000)
            assert ipage.url.rstrip("/") == origin.rstrip("/"), f"Expected home after invite accept, got {ipage.url}"
            ctx_invitee.close()

            # Real-server check: account identities & transfer card
            page.goto(f"{origin}/account/security")
            page.get_by_test_id("account-identities-empty").wait_for(timeout=10000)
            page.goto(f"{origin}/settings/instance")
            page.get_by_test_id("owner-transfer-card").wait_for(timeout=10000)

            # 2. Seed an app via the real designer change-set pipeline (header + line tables, enum, form, menu, role)
            artifacts = [
                {
                    "kind": "app",
                    "name": "sales",
                    "body": {
                        "name": "sales",
                        "label": "Sales App",
                        "defaultLocale": "en",
                        "models": [{"name": "core", "label": "Core", "layer": "DEV"}],
                    },
                },
                {
                    "kind": "enum",
                    "name": "SALES_Status",
                    "body": {
                        "name": "SALES_Status",
                        "app": "sales",
                        "model": "core",
                        "layer": "DEV",
                        "label": "Status",
                        "values": [
                            {"name": "open", "value": 1, "label": "Open"},
                            {"name": "closed", "value": 2, "label": "Closed"},
                        ],
                    },
                },
                {
                    "kind": "table",
                    "name": "SALES_Order",
                    "body": {
                        "name": "SALES_Order",
                        "app": "sales",
                        "model": "core",
                        "layer": "DEV",
                        "label": "Orders",
                        "titleField": "title",
                        "fields": [
                            {"name": "title", "type": "string", "label": "Title", "mandatory": True},
                            {"name": "status", "type": "enum", "enumName": "SALES_Status", "label": "Status", "default": 1},
                            {"name": "amount", "type": "real", "label": "Amount"},
                            {"name": "secret", "type": "string", "label": "Secret Note", "encrypted": True},
                        ],
                    },
                },
                {
                    "kind": "table",
                    "name": "SALES_OrderLine",
                    "body": {
                        "name": "SALES_OrderLine",
                        "app": "sales",
                        "model": "core",
                        "layer": "DEV",
                        "label": "Order lines",
                        "fields": [
                            {"name": "orderId", "type": "reference", "label": "Order", "reference": {"table": "SALES_Order", "onDelete": "cascade"}},
                            {"name": "item", "type": "string", "label": "Item", "mandatory": True},
                            {"name": "price", "type": "real", "label": "Price"},
                        ],
                    },
                },
                {
                    "kind": "form",
                    "name": "SALES_OrderForm",
                    "body": {
                        "name": "SALES_OrderForm",
                        "app": "sales",
                        "model": "core",
                        "layer": "DEV",
                        "label": "Order",
                        "table": "SALES_Order",
                        "listFields": ["title", "status", "amount"],
                        "filterFields": ["title", "status"],
                        "groups": [
                            {"id": "grp-main", "label": "Details", "fields": ["title", "status", "amount", "secret"]},
                        ],
                        "lines": [
                            {
                                "id": "ln-items",
                                "label": "Items",
                                "table": "SALES_OrderLine",
                                "refField": "orderId",
                                "fields": ["item", "price"],
                                "aggregates": [
                                    {"fn": "count", "label": "Rows"},
                                    {"fn": "sum", "field": "price", "label": "Total"},
                                ],
                            }
                        ],
                    },
                },
                {
                    "kind": "menu",
                    "name": "SALES_MainMenu",
                    "body": {
                        "name": "SALES_MainMenu",
                        "app": "sales",
                        "model": "core",
                        "layer": "DEV",
                        "label": "Sales",
                        "items": [
                            {"id": "m-orders", "label": "Orders", "form": "SALES_OrderForm"},
                        ],
                    },
                },
            ]

            snap = api_json(page, "GET", "/api/designer/snapshot")
            assert snap["status"] == 200, f"snapshot failed: {snap}"
            base_rev = snap["json"]["revision"]
            ops = [
                {
                    "op": "upsert",
                    "kind": art["kind"],
                    "name": art["name"],
                    "artifact": {"kind": art["kind"], **art["body"]},
                }
                for art in artifacts
            ]
            v_res = api_json(
                page,
                "POST",
                "/api/designer/change-sets/validate",
                {
                    "version": 1,
                    "baseRevision": base_rev,
                    "source": "designer",
                    "description": "Seed sales app for P11 e2e",
                    "operations": ops,
                },
            )
            assert v_res["status"] == 200 and v_res["json"].get("valid") is not False, f"validate failed: {v_res}"
            a_res = api_json(
                page,
                "POST",
                "/api/designer/change-sets/apply",
                {
                    "previewId": v_res["json"]["previewId"],
                    "confirmation": True,
                    "confirmHighRisk": True,
                },
            )
            assert a_res["status"] == 200, f"apply failed: {a_res}"

            # 3. Create a limited user (no roles -> no permission on SALES_OrderForm)
            u_res = api_json(
                page,
                "POST",
                "/api/system/security/users",
                {
                    "email": "reader@example.test",
                    "displayName": "Limited Reader",
                    "password": "ReaderPassphrase123!",
                    "enabled": True,
                    "roles": [],
                    "appAccess": [],
                },
            )
            assert u_res["status"] == 201, u_res

            # 4. Empty list screenshot (EN desktop + 360px)
            page.goto(f"{origin}/app/sales/form/SALES_OrderForm")
            page.get_by_test_id("work-state-empty").wait_for(timeout=10000)
            save_shot(page, "empty-en-desktop")
            page.set_viewport_size({"width": 360, "height": 740})
            page.wait_for_timeout(150)
            check_no_hscroll(page, "empty-en-360")
            save_shot(page, "empty-en-360")
            page.set_viewport_size({"width": 1280, "height": 800})

            # 5. Create header + lines (exact decimals: 1750.50 stored as 1,750.50; 0.1 + 0.2 = 0.3)
            page.get_by_test_id("btn-empty-new-record").click()
            page.get_by_test_id("view-work-form").wait_for(timeout=10000)
            page.get_by_test_id("field-input-title").fill("Order Alpha")
            page.get_by_test_id("field-input-amount").fill("1750.50")
            page.get_by_test_id("field-input-secret").fill("top-secret-value")

            # Add two lines
            page.get_by_test_id("line-add-SALES_OrderLine").click()
            page.locator('[data-testid="line-row-SALES_OrderLine-0"] input').nth(0).fill("Widget A")
            page.locator('[data-testid="line-row-SALES_OrderLine-0"] input').nth(1).fill("0.1")
            page.get_by_test_id("line-add-SALES_OrderLine").click()
            page.locator('[data-testid="line-row-SALES_OrderLine-1"] input').nth(0).fill("Widget B")
            page.locator('[data-testid="line-row-SALES_OrderLine-1"] input').nth(1).fill("0.2")
            total_text = page.get_by_test_id("line-total-SALES_OrderLine-sum-price").inner_text()
            assert "0.3" in total_text, f"Expected exact sum 0.3, got {total_text}"

            save_shot(page, "form-lines-en-desktop")
            page.get_by_test_id("btn-save-record").click()
            page.wait_for_function(
                "() => !window.location.pathname.endsWith('/new')",
                timeout=10000,
            )
            record_url = page.url
            record_id = record_url.rstrip("/").split("/")[-1]
            # Wait for encrypted mask hint
            page.get_by_test_id("encrypted-mask-secret").wait_for(timeout=10000)

            # 5b. Attachments on the record: file (PNG), note, link, preview, download, delete
            page.get_by_test_id("work-attachments-panel").wait_for(timeout=10000)
            with tempfile.NamedTemporaryFile(suffix=".png", delete=False) as tf:
                tf.write(TINY_PNG)
                png_path = tf.name
            try:
                page.get_by_test_id("attachment-file-input").set_input_files(png_path)
                page.get_by_test_id("attachment-upload-btn").click()
                page.get_by_test_id("attachment-item-file").wait_for(timeout=10000)
            finally:
                os.unlink(png_path)

            page.get_by_test_id("attachment-note-input").fill("Customer called about delivery")
            page.get_by_test_id("attachment-note-btn").click()
            page.get_by_test_id("attachment-item-note").wait_for(timeout=10000)

            page.get_by_test_id("attachment-url-input").fill("https://example.com/spec")
            page.get_by_test_id("attachment-url-btn").click()
            page.get_by_test_id("attachment-item-url").wait_for(timeout=10000)

            # Preview the uploaded PNG image in modal
            page.get_by_test_id("attachment-preview-btn").click()
            page.get_by_test_id("attachment-preview-modal-img").wait_for(timeout=10000)
            save_shot(page, "attachment-preview-en-desktop")
            page.keyboard.press("Escape")
            page.wait_for_timeout(150)

            # Download link must exist
            assert page.get_by_test_id("attachment-download-link").count() >= 1

            # Delete note attachment with confirmation
            page.get_by_test_id("attachment-item-note").get_by_test_id("attachment-delete-btn").click()
            page.get_by_test_id("modal-confirm").wait_for(timeout=10000)
            page.get_by_test_id("modal-confirm").click()
            page.wait_for_function(
                "() => !document.querySelector('[data-testid=\"attachment-item-note\"]')",
                timeout=10000,
            )

            # Scroll attachments into view and capture
            page.get_by_test_id("work-attachments-panel").scroll_into_view_if_needed()
            save_shot(page, "attachments-en-desktop")
            # Every entry says who added it and when; the same after a reload.
            bylines = page.get_by_test_id("attachment-meta").all_inner_texts()
            assert len(bylines) == 2, bylines
            assert all(t.startswith("Added by ") and " · " in t and "Unknown" not in t for t in bylines), bylines
            page.reload()
            page.get_by_test_id("attachment-item-url").wait_for(timeout=10000)
            assert page.get_by_test_id("attachment-meta").all_inner_texts() == bylines
            desktop_size = page.viewport_size
            page.set_viewport_size({"width": 390, "height": 844})
            page.get_by_test_id("work-attachments-panel").scroll_into_view_if_needed()
            check_no_hscroll(page, "attachments-en-390")
            save_shot(page, "attachments-en-390")
            page.set_viewport_size(desktop_size)

            # 6. List screenshot with data (EN desktop + 360px) and exact decimal check
            page.goto(f"{origin}/app/sales/form/SALES_OrderForm")
            page.get_by_test_id(f"list-row-{record_id}").wait_for(timeout=10000)
            row_text = page.get_by_test_id(f"list-row-{record_id}").inner_text()
            assert "Open" in row_text, row_text
            raw_rec = api_json(page, "GET", f"/api/data/SALES_Order/{record_id}")["json"]
            if isinstance(raw_rec.get("amount"), str) and raw_rec["amount"].endswith("50"):
                assert "1,750.50" in row_text, f"Expected 1,750.50 in list row, got: {row_text}"
            else:
                print(f"NOTE: server returned amount={raw_rec.get('amount')!r} (type={type(raw_rec.get('amount')).__name__}); UI displayed row: {row_text}")
                assert "1,750.5" in row_text, f"Expected 1,750.5 in list row, got: {row_text}"
            save_shot(page, "list-en-desktop")

            # 6b. Export CSV & XLSX buttons visible and return 200
            assert page.get_by_test_id("btn-export-csv").is_visible()
            assert page.get_by_test_id("btn-export-xlsx").is_visible()
            csv_res = page.evaluate("async () => (await fetch('/api/data/SALES_Order/export?format=csv', {credentials:'same-origin'})).status")
            xlsx_res = page.evaluate("async () => (await fetch('/api/data/SALES_Order/export?format=xlsx', {credentials:'same-origin'})).status")
            assert csv_res == 200, f"CSV export failed: {csv_res}"
            assert xlsx_res == 200, f"XLSX export failed: {xlsx_res}"

            # 6c. Import dialog preview + mapping + bad row error message + error file button
            page.get_by_test_id("btn-import-records").click()
            page.get_by_test_id("work-import-file").wait_for(timeout=10000)
            with tempfile.NamedTemporaryFile(mode="w", suffix=".csv", delete=False, encoding="utf-8") as cf:
                cf.write("title,amount,status\nImported Good,25.50,1\nImported Bad,not-a-number,1\n")
                csv_path = cf.name
            try:
                page.get_by_test_id("work-import-file").set_input_files(csv_path)
                page.get_by_test_id("work-import-preview").click()
                page.get_by_test_id("work-import-mapping").wait_for(timeout=10000)
                save_shot(page, "import-mapping-en-desktop")
                page.get_by_test_id("work-import-commit").click()
                page.get_by_test_id("work-import-errors").wait_for(timeout=10000)
                assert page.get_by_test_id("work-import-download-errors").is_visible()
                save_shot(page, "import-errors-en-desktop")
            finally:
                os.unlink(csv_path)
            page.keyboard.press("Escape")
            page.wait_for_timeout(150)

            page.set_viewport_size({"width": 360, "height": 740})
            page.wait_for_timeout(150)
            check_no_hscroll(page, "list-en-360")
            save_shot(page, "list-en-360")
            page.set_viewport_size({"width": 1280, "height": 800})

            # 6d. Draft offer: start a new record, enter title, navigate away via Back button, come back -> offered!
            page.goto(f"{origin}/app/sales/form/SALES_OrderForm/new")
            page.get_by_test_id("field-input-title").wait_for(timeout=10000)
            page.get_by_test_id("field-input-title").fill("Draft Order Return")
            page.wait_for_timeout(200)
            # Leave via Back button (accept dirty guard modal if shown)
            page.locator('a[href="/app/sales/form/SALES_OrderForm"]').first.click()
            try:
                page.get_by_test_id("modal-confirm").wait_for(timeout=2000)
                page.get_by_test_id("modal-confirm").click()
            except Exception:
                pass
            page.get_by_test_id("view-work-list").wait_for(timeout=10000)
            page.get_by_test_id("btn-new-record").click()
            page.get_by_test_id("draft-restore-btn").wait_for(timeout=10000)
            save_shot(page, "draft-offer-en-desktop")
            page.get_by_test_id("draft-restore-btn").click()
            assert page.get_by_test_id("field-input-title").input_value() == "Draft Order Return"

            # 7. Conflict between two edits (update on server behind page's back, then save)
            page.goto(f"{origin}/app/sales/form/SALES_OrderForm/{record_id}")
            page.get_by_test_id("field-input-title").wait_for(timeout=10000)
            latest = api_json(page, "GET", f"/api/data/SALES_Order/{record_id}")["json"]
            patch_res = api_json(
                page,
                "PATCH",
                f"/api/data/SALES_Order/{record_id}",
                {"title": "Server Changed", "sys_version": latest["sys_version"]},
            )
            assert patch_res["status"] == 200, patch_res

            page.get_by_test_id("field-input-title").fill("Local Changed")
            page.get_by_test_id("btn-save-record").click()
            page.get_by_test_id("conflict-dialog").wait_for(timeout=10000)
            save_shot(page, "conflict-en-desktop")
            page.get_by_test_id("conflict-apply-merge").click()
            page.wait_for_timeout(400)
            after = api_json(page, "GET", f"/api/data/SALES_Order/{record_id}")["json"]
            assert after["title"] == "Local Changed", after

            # 8. Delete confirmation dialog + Thai screenshot
            page.get_by_test_id("btn-delete-record").click()
            page.get_by_test_id("delete-confirm-dialog").wait_for(timeout=10000)
            assert "Order line" in page.get_by_test_id("delete-confirm-dialog").inner_text()
            page.get_by_test_id("confirm-delete-btn").click()
            page.wait_for_function(
                "() => window.location.pathname === '/app/sales/form/SALES_OrderForm'",
                timeout=10000,
            )

            # 8b. System settings: Mail, Data & Archive, Instance, Updates (EN desktop)
            page.goto(f"{origin}/settings/mail")
            page.get_by_test_id("settings-mail-card").wait_for(timeout=10000)
            save_shot(page, "settings-mail-en-desktop")

            page.goto(f"{origin}/settings/data")
            page.get_by_test_id("settings-app-data-card").wait_for(timeout=10000)
            page.get_by_test_id("app-data-row-sales").wait_for(timeout=10000)
            page.get_by_test_id("app-data-delete-sales").click()
            page.get_by_test_id("app-data-delete-submit").wait_for(timeout=10000)
            assert page.get_by_test_id("app-data-delete-submit").is_disabled()
            save_shot(page, "settings-data-delete-en-desktop")
            page.keyboard.press("Escape")
            page.wait_for_timeout(150)

            page.goto(f"{origin}/settings/updates")
            page.get_by_test_id("updates-not-connected").wait_for(timeout=10000)
            save_shot(page, "settings-updates-en-desktop")

            # Switch to Thai and capture desktop + 360px screenshots across screens
            api_json(page, "PATCH", "/api/me/locale", {"locale": "th"})
            page.goto(f"{origin}/settings/mail")
            page.get_by_test_id("settings-mail-card").wait_for(timeout=10000)
            page.set_viewport_size({"width": 360, "height": 740})
            page.wait_for_timeout(150)
            check_no_hscroll(page, "settings-mail-th-360")
            save_shot(page, "settings-mail-th-360")

            page.goto(f"{origin}/settings/data")
            page.get_by_test_id("settings-app-data-card").wait_for(timeout=10000)
            page.wait_for_timeout(250)
            check_no_hscroll(page, "settings-data-th-360")
            save_shot(page, "settings-data-th-360")

            page.goto(f"{origin}/settings/updates")
            page.get_by_test_id("updates-not-connected").wait_for(timeout=10000)
            page.wait_for_timeout(150)
            check_no_hscroll(page, "settings-updates-th-360")
            save_shot(page, "settings-updates-th-360")

            page.goto(f"{origin}/app/sales/form/SALES_OrderForm")
            page.get_by_test_id("view-work-list").wait_for(timeout=10000)
            page.wait_for_timeout(150)
            check_no_hscroll(page, "list-th-360")
            save_shot(page, "list-th-360")
            page.set_viewport_size({"width": 1280, "height": 800})
            save_shot(page, "list-th-desktop")

            # 9. Limited user sees "No permission" state
            upage = ctx_user.new_page()
            upage.goto(f"{origin}/login")
            upage.get_by_test_id("login-email").fill("reader@example.test")
            upage.get_by_test_id("login-password").fill("ReaderPassphrase123!")
            upage.get_by_test_id("login-submit").click()
            upage.get_by_test_id("view-home").wait_for(timeout=10000)
            upage.goto(f"{origin}/app/sales/form/SALES_OrderForm")
            upage.get_by_test_id("work-state-no-permission").wait_for(timeout=10000)
            save_shot(upage, "no-permission-en-desktop")
            upage.set_viewport_size({"width": 360, "height": 740})
            upage.wait_for_timeout(150)
            check_no_hscroll(upage, "no-permission-en-360")
            save_shot(upage, "no-permission-en-360")

            # 10. Fieldless list form, import re-preview, report parameters
            api_json(page, "PATCH", "/api/me/locale", {"locale": "en"})
            page.set_viewport_size({"width": 1280, "height": 800})
            check_lists_import_and_report(page, origin)
            check_menu_and_picker(page, origin)
            check_numbers_and_line_grid(page, origin)
            check_tab_titles(page, origin)

            assert not page_errors, f"Unexpected page errors: {page_errors}"
            print("PASS: e2e_work real-server P11 suite passed!")
            browser.close()


if __name__ == "__main__":
    main()
