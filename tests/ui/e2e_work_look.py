#!/usr/bin/env python3
"""
The look of the Work screens, Home and the form against a real server: rows on screen, the
list scrolling under a fixed head, the back button, one main button per screen, grey status
labels and, on a phone, the form's bar at the very bottom. Made-up data only.

Set FORMALYS_LOOK_SHOTS to choose where the screenshots go.
"""

import os
import sys
from pathlib import Path

from playwright.sync_api import expect, sync_playwright

sys.path.insert(0, str(Path(__file__).resolve().parent))
from e2e_work import api_json, apply_artifacts, check_no_hscroll
from real_server import RealFormalysServer, login_owner

SHOTS = Path(os.environ.get("FORMALYS_LOOK_SHOTS", "/tmp/formalys-look-screenshots"))
S = {"app": "sales", "model": "core", "layer": "DEV"}
LIST = "/app/sales/form/SALES_OrderForm"
EMPTY = "/app/sales/form/SALES_EmptyForm"
LONG_STATUS = "Waiting for the customer to approve the order"


def seed(page):
    apply_artifacts(page, "Look fixtures", [
        {"kind": "app", "name": "sales", "label": "Sales", "icon": "chart", "defaultLocale": "en",
         "models": [{"name": "core", "label": "Core", "layer": "DEV"}]},
        {**S, "kind": "enum", "name": "SALES_Stage", "label": "Stage",
         "values": [{"name": "draft", "value": 0, "label": "Draft"}, {"name": "sent", "value": 1, "label": "Sent"},
            {"name": "waiting", "value": 2, "label": LONG_STATUS}]},
        {**S, "kind": "table", "name": "SALES_Order", "label": "Orders", "titleField": "code", "fields": [
            {"name": "code", "type": "string", "label": "Order no."},
            {"name": "status", "type": "string", "label": "Status text"},
            {"name": "stage", "type": "enum", "enumName": "SALES_Stage", "label": "Stage"},
            {"name": "total", "type": "real", "label": "Total"},
        ]},
        {**S, "kind": "table", "name": "SALES_Empty", "label": "Quotations",
         "fields": [{"name": "code", "type": "string", "label": "Code"}]},
        {**S, "kind": "report", "name": "SALES_Print", "label": "Sales order", "dataSource": "SALES_Order",
         "bands": [{"kind": "detail", "height": 16, "elements": []}]},
        {**S, "kind": "form", "name": "SALES_OrderForm", "label": "Orders", "table": "SALES_Order",
         "actions": [{"type": "report", "target": "SALES_Print", "label": "Print"}]},
        {**S, "kind": "form", "name": "SALES_EmptyForm", "label": "Quotations", "table": "SALES_Empty"},
        {**S, "kind": "menu", "name": "SALES_Menu", "label": "Daily work", "items": [
            {"id": "o", "label": "Orders", "form": "SALES_OrderForm"},
            {"id": "q", "label": "Quotations", "form": "SALES_EmptyForm"}]},
    ])
    last = None
    for n in range(40):
        res = api_json(page, "POST", "/api/data/SALES_Order",
                       {"code": f"SO-{n:03d}", "status": "Draft", "stage": 2 if n == 38 else n % 2, "total": str(n * 10)})
        assert res["status"] in (200, 201), res
        last = res["json"]["id"]
    return last


def go(page, origin, path, testid):
    page.goto(origin + path)
    page.get_by_test_id(testid).first.wait_for(timeout=10000)
    page.wait_for_timeout(300)


def shot(page, name):
    SHOTS.mkdir(parents=True, exist_ok=True)
    page.screenshot(path=str(SHOTS / f"{name}.png"))


def primaries(page):
    return page.locator(".btn-primary:visible").all_inner_texts()


def check_desktop(page, origin, last):
    page.set_viewport_size({"width": 1440, "height": 900})
    go(page, origin, LIST, f"list-row-{last}")
    shot(page, "list-1440")
    scroller = "#main-content [data-page-scroll]"
    frame = page.locator(scroller).bounding_box()
    boxes = [r.bounding_box() for r in page.locator(".work-list-row").all()]
    whole = [b for b in boxes if b["y"] + b["height"] <= frame["y"] + frame["height"] + 1]
    assert len(whole) >= 13, f"only {len(whole)} whole rows"
    assert abs(boxes[0]["height"] - 42) <= 1, boxes[0]["height"]
    title = page.get_by_role("heading", level=1).bounding_box()
    new = page.get_by_test_id("btn-new-record").bounding_box()
    assert abs((title["y"] + title["height"] / 2) - (new["y"] + new["height"] / 2)) < 12, (title, new)
    head = page.locator(".work-list-table thead th").first
    top = head.bounding_box()["y"]
    page.eval_on_selector(scroller, "n => { n.scrollTop = 300 }")
    assert abs(head.bounding_box()["y"] - top) <= 1, "the column names moved"
    expect(page.get_by_test_id("list-pager")).to_be_in_viewport()
    assert page.eval_on_selector("#main-content", "n => n.scrollTop") == 0
    cell = page.get_by_test_id(f"list-row-{last}")
    expect(cell.locator(".status-pill")).to_have_text("Sent")
    assert primaries(page) == ["New record"], primaries(page)
    check_edges(page)

    # Back returns to the same place in the list.
    page.locator(".work-list-row").nth(9).click()
    page.get_by_test_id("btn-save-record").wait_for()
    page.go_back()
    page.wait_for_function(
        "s => document.querySelector(s)?.scrollTop === 300", arg=scroller, timeout=8000)

    go(page, origin, f"{LIST}/{last}", "work-history-panel")
    shot(page, "form-1440")
    assert primaries(page) == ["Save"], primaries(page)
    go(page, origin, EMPTY, "work-state-empty")
    shot(page, "empty-1440")
    assert primaries(page) == ["New record"], primaries(page)
    go(page, origin, "/", "view-home")
    shot(page, "home-1440")
    assert primaries(page) == ["Create application"], primaries(page)


def edges(page, selector):
    box = page.locator(selector).first.bounding_box()
    return box["x"], box["x"] + box["width"]


def check_edges(page):
    """The pager keeps the toolbar's gutter and New record ends where the rows below it end."""
    search = edges(page, ".list-search-input")
    count = edges(page, "[data-testid=list-total-count]")
    assert abs(count[0] - search[0]) <= 1, (count, search)
    new = edges(page, "[data-testid=btn-new-record]")
    following = edges(page, "[data-testid=pager-next]")
    assert abs(new[1] - following[1]) <= 1, (new, following)
    box = page.locator(".work-list-table input[type=checkbox]").first
    assert box.evaluate("n => getComputedStyle(n).accentColor") == "rgb(28, 29, 31)"


def check_phone_row(page, width):
    more = edges(page, "[data-testid=list-overflow], .phone-menu-btn")
    filters = edges(page, ".phone-search-row .btn")
    assert abs(more[1] - filters[1]) <= 1, (width, more, filters)
    # A status too long for its place is shortened with an ellipsis.
    pill = page.locator(".phone-row-right .status-pill", has_text="Waiting").first
    cut = pill.evaluate("""n => ({ cut: n.scrollWidth > n.clientWidth,
        overflow: getComputedStyle(n).textOverflow, display: getComputedStyle(n).display,
        inside: n.getBoundingClientRect().right <= n.closest('.phone-row-right').getBoundingClientRect().right + 1 })""")
    assert cut["inside"] and cut["overflow"] == "ellipsis" and cut["display"] in ("block", "inline-block"), (width, cut)


def check_phone(page, origin, last, width):
    page.set_viewport_size({"width": width, "height": 844})
    for path, ready in ((f"{LIST}/{last}", "work-history-panel"), (f"{LIST}/new", "field-input-code")):
        go(page, origin, path, ready)
        bar = page.get_by_test_id("form-sticky-bar")
        for place in (0, 99999):
            page.eval_on_selector("#main-content", "(n, top) => { n.scrollTop = top }", place)
            box = bar.bounding_box()
            assert abs(box["y"] + box["height"] - 844) <= 1, f"{path} at {place}: bar ends at {box['y'] + box['height']}"
        page.eval_on_selector("#main-content", "n => { n.scrollTop = 0 }")
        check_no_hscroll(page, f"form-{width}")
        shot(page, f"form-{'new-' if path.endswith('new') else ''}{width}")
    go(page, origin, f"{LIST}/{last}", "work-history-panel")
    title = page.get_by_role("heading", level=1).bounding_box()
    delete = page.get_by_test_id("btn-delete-record").bounding_box()
    assert delete["height"] >= 44, delete
    assert delete["y"] < title["y"] + title["height"], f"Delete has its own row: {title} {delete}"
    go(page, origin, LIST, f"list-row-{last}")
    check_no_hscroll(page, f"list-{width}")
    shot(page, f"list-{width}")
    check_phone_row(page, width)


def main():
    errors = []
    with RealFormalysServer(instance="look-e2e") as origin:
        with sync_playwright() as p:
            browser = p.chromium.launch()
            context = browser.new_context(
                viewport={"width": 1440, "height": 900}, ignore_https_errors=True, reduced_motion="reduce")
            page = context.new_page()
            page.on("pageerror", lambda e: errors.append(str(e)))
            login_owner(page, origin)
            last = seed(page)
            check_desktop(page, origin, last)
            for width in (360, 390):
                check_phone(page, origin, last, width)
            browser.close()
    assert not errors, errors
    print("Work look: OK")


if __name__ == "__main__":
    main()
