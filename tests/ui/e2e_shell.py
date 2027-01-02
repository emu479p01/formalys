#!/usr/bin/env python3
"""
The shell against a real server: rail and menu panel, the drawer, page search, separate
scrolling, the back button, printing, and unsaved input that stays while the menu is used.
Two made-up applications; one menu is large and has long English and Thai names.

Set FORMALYS_SHELL_SHOTS to choose where the screenshots go.
"""

import os
import re
import sys
from pathlib import Path

from playwright.sync_api import expect, sync_playwright

sys.path.insert(0, str(Path(__file__).resolve().parent))
from e2e_work import api_json, apply_artifacts, check_no_hscroll
from real_server import RealFormalysServer, login_owner

SHOTS = Path(os.environ.get("FORMALYS_SHELL_SHOTS", "/tmp/formalys-shell-screenshots"))
SALES = {"app": "sales", "model": "core", "layer": "DEV"}
HR = {"app": "hr", "model": "core", "layer": "DEV"}
LONG_EN = "Quarterly consolidated intercompany sales adjustments and rebate settlements"
LONG_TH = "รายงานการปรับปรุงยอดขายระหว่างบริษัทและการชำระเงินคืนประจำไตรมาสที่ผ่านการอนุมัติแล้ว"


def seed(page):
    names = ["Orders", "Quotations", LONG_EN, LONG_TH] + [f"Sales page {n}" for n in range(1, 13)]
    forms = [{**SALES, "kind": "form", "name": f"SALES_Form{n}", "label": label, "table": "SALES_Order"}
             for n, label in enumerate(names)]
    item = lambda n: {"id": f"i{n}", "label": names[n], "form": f"SALES_Form{n}"}
    apply_artifacts(page, "Shell fixtures", [
        {"kind": "app", "name": "sales", "label": "Sales", "icon": "chart", "defaultLocale": "en",
         "models": [{"name": "core", "label": "Core", "layer": "DEV"}]},
        {"kind": "app", "name": "hr", "label": "People", "defaultLocale": "en",
         "models": [{"name": "core", "label": "Core", "layer": "DEV"}]},
        {**SALES, "kind": "table", "name": "SALES_Order", "label": "Orders", "titleField": "code",
         "fields": [{"name": "code", "type": "string", "label": "Code"},
                    *[{"name": f"note{n}", "type": "string", "label": f"Note {n}"} for n in range(1, 25)]]},
        {**HR, "kind": "table", "name": "HR_Person", "label": "People", "titleField": "name",
         "fields": [{"name": "name", "type": "string", "label": "Name"}]},
        *forms,
        {**HR, "kind": "form", "name": "HR_PersonForm", "label": "Staff", "table": "HR_Person"},
        {**SALES, "kind": "menu", "name": "SALES_Menu", "label": "Daily work", "items": [
            {"id": "g-orders", "label": "Order desk", "items": [item(n) for n in range(0, 8)]},
            {"id": "g-more", "label": "Settlement and follow up", "items": [item(n) for n in range(8, 16)]},
        ]},
        {**HR, "kind": "menu", "name": "HR_Menu", "label": "Staff",
         "items": [{"id": "p", "label": "Staff list", "form": "HR_PersonForm"}]},
    ])
    ids = []
    for n in range(60):
        res = api_json(page, "POST", "/api/data/SALES_Order", {"code": f"SO-{n:03d}"})
        assert res["status"] in (200, 201), res
        ids.append(res["json"]["id"])
    return ids


def shot(page, name):
    SHOTS.mkdir(parents=True, exist_ok=True)
    page.wait_for_timeout(250)
    page.screenshot(path=str(SHOTS / f"{name}.png"))


def scroll_of(page, selector):
    return page.eval_on_selector(selector, "n => n.scrollTop")


def set_scroll(page, selector, top):
    page.eval_on_selector(selector, "(n, top) => { n.scrollTop = top }", top)


def focused(page):
    return page.evaluate("document.activeElement.dataset.testid || document.activeElement.className")


def list_url(origin, n=0):
    return f"{origin}/app/sales/form/SALES_Form{n}"


def open_list(page, origin, n=0):
    page.goto(list_url(origin, n))
    page.get_by_test_id("view-work-list").get_by_text("SO-059").first.wait_for(timeout=10000)


def group(page, label):
    return page.get_by_test_id("nav-panel").get_by_role("button", name=label)


def check_scrolling(page, origin):
    page.set_viewport_size({"width": 1440, "height": 560})
    open_list(page, origin)
    expect(page.get_by_test_id("panel-toggle")).to_have_attribute("aria-expanded", "true")
    expect(page.get_by_test_id("nav-close")).to_be_hidden()
    expect(page.get_by_test_id("nav-toggle")).to_be_hidden()
    # A large menu starts closed apart from the group of the current page.
    expect(group(page, "Order desk")).to_have_attribute("aria-expanded", "true")
    expect(group(page, "Settlement and follow up")).to_have_attribute("aria-expanded", "false")
    page.get_by_test_id("nav-expand-all").click()
    menu, main = ".nav-panel-scroll", "#main-content [data-page-scroll]"  # the records' own area
    set_scroll(page, menu, 150)
    assert scroll_of(page, menu) == 150 and scroll_of(page, main) == 0
    set_scroll(page, main, 400)
    assert scroll_of(page, menu) == 150 and scroll_of(page, main) == 400
    assert page.evaluate("window.scrollY") == 0
    assert page.evaluate("document.scrollingElement.scrollHeight <= window.innerHeight")

    # A new page starts at the top and the menu keeps its place; back returns to the row.
    page.get_by_test_id("app-nav-section").get_by_role("link", name="Quotations").click()
    page.wait_for_url(list_url(origin, 1))
    page.get_by_test_id("view-work-list").get_by_text("SO-059").first.wait_for()
    assert scroll_of(page, main) == 0
    assert scroll_of(page, menu) > 0
    page.route("**/api/data/SALES_Order?*", lambda r: (page.wait_for_timeout(700), r.continue_()))
    page.go_back()
    page.wait_for_function("s => document.querySelector(s)?.scrollTop === 400", arg=main, timeout=8000)
    page.unroute("**/api/data/SALES_Order?*")

    # Scroll keys with nothing focused move the page.
    set_scroll(page, main, 0)
    page.evaluate("document.activeElement.blur()")
    page.keyboard.press("PageDown")
    page.wait_for_function("s => document.querySelector(s).scrollTop > 0", arg=main)


def check_draft_and_panel(page, origin, ids):
    page.set_viewport_size({"width": 1440, "height": 900})
    page.goto(f"{list_url(origin)}/{ids[0]}")
    field = page.get_by_test_id("field-input-note1")
    field.wait_for(timeout=10000)
    field.fill("Typed and not saved")
    set_scroll(page, "#main-content", 120)
    top = scroll_of(page, "#main-content")

    def kept(what):
        assert field.input_value() == "Typed and not saved", what
        assert scroll_of(page, "#main-content") == top, (what, scroll_of(page, "#main-content"), top)

    toggle = page.get_by_test_id("panel-toggle")
    toggle.click()
    expect(page.get_by_test_id("nav-panel")).to_be_hidden()
    kept("panel closed")
    toggle.click()
    expect(page.get_by_test_id("nav-panel")).to_be_visible()
    kept("panel open")

    find = page.get_by_test_id("nav-find-page")
    find.fill("settlement")
    expect(page.get_by_test_id("nav-search-results").get_by_role("option")).to_have_count(9)  # eight by group name, one by its own
    find.fill("quarterly")
    expect(page.get_by_test_id("nav-search-results").get_by_role("option")).to_have_count(1)
    find.fill("zzz")
    expect(page.get_by_test_id("nav-search-empty")).to_be_visible()
    find.press("Escape")
    assert find.input_value() == "" and focused(page) == "nav-find-page"
    kept("search")

    page.get_by_test_id("rail-app-hr").click()
    expect(page.get_by_test_id("app-nav-section").get_by_role("link", name="Staff list")).to_be_visible()
    assert page.url.endswith(f"/{ids[0]}")
    page.get_by_test_id("rail-app-sales").click()
    kept("other app's menu")

    # The skip link moves focus without drawing the page again.
    url = page.url
    page.locator("#skip-link").focus()
    page.keyboard.press("Enter")
    assert page.url == url and page.evaluate("document.activeElement.id") == "main-content"
    assert field.input_value() == "Typed and not saved"

    # Printing gives the whole page, without the navigation.
    page.emulate_media(media="print")
    assert page.get_by_test_id("shell-sidebar").is_hidden() and page.get_by_test_id("shell-header").is_hidden()
    assert page.evaluate("document.scrollingElement.scrollHeight > window.innerHeight")
    page.emulate_media(media="screen")


def check_favourite(page, origin):
    page.set_viewport_size({"width": 1440, "height": 900})
    page.goto(f"{origin}/app/hr/form/HR_PersonForm/new")
    field = page.get_by_test_id("field-input-name")
    field.wait_for(timeout=10000)
    field.fill("Typed and not saved")
    star = page.get_by_test_id("app-nav-section").locator(".nav-fav-btn").first
    before = star.get_attribute("aria-pressed")
    star.focus()
    page.keyboard.press("Enter")
    expect(star).not_to_have_attribute("aria-pressed", before)
    assert field.input_value() == "Typed and not saved"
    expect(page.get_by_test_id("nav-favorites").get_by_role("link", name="Staff list")).to_be_visible()
    assert page.evaluate("document.activeElement.classList.contains('nav-fav-btn')")


def check_overlay(page, origin):
    page.set_viewport_size({"width": 1024, "height": 720})
    open_list(page, origin)
    panel = page.get_by_test_id("nav-panel")
    expect(panel).to_be_hidden()
    rail = page.get_by_test_id("rail-app-sales")
    rail.click()
    expect(panel).to_be_visible()
    assert focused(page) == "nav-find-page"
    for _ in range(30):
        page.keyboard.press("Tab")
        assert page.evaluate("Boolean(document.activeElement.closest('.nav-panel'))")
    shot(page, "overlay-1024")
    page.keyboard.press("Escape")
    expect(panel).to_be_hidden()
    assert focused(page) == "rail-app-sales"
    rail.press("Enter")
    expect(panel).to_be_visible()
    page.mouse.click(900, 400)
    expect(panel).to_be_hidden()
    rail.click()
    page.get_by_test_id("app-nav-section").get_by_role("link", name="Quotations").click()
    page.wait_for_url(list_url(origin, 1))
    expect(page.get_by_test_id("nav-panel")).to_be_hidden()
    check_no_hscroll(page, "list-1024")
    shot(page, "list-1024")


def check_drawer(page, origin, width, height):
    page.set_viewport_size({"width": width, "height": height})
    open_list(page, origin)
    sidebar = page.get_by_test_id("shell-sidebar")
    expect(sidebar).to_be_hidden()
    expect(page.get_by_test_id("panel-toggle")).to_be_hidden()
    check_no_hscroll(page, f"list-{width}")
    toggle = page.get_by_test_id("nav-toggle")
    toggle.click()
    expect(sidebar).to_be_visible()
    assert focused(page) == "nav-close"
    check_no_hscroll(page, f"drawer-{width}")
    shot(page, f"drawer-{width}")
    # The app chooser is at the top, and it browses without leaving the page.
    url = page.url
    page.get_by_test_id("rail-app-hr").click()
    expect(page.get_by_test_id("app-nav-section").get_by_role("link", name="Staff list")).to_be_visible()
    assert page.url == url
    page.get_by_test_id("rail-app-sales").click()
    for target in ("rail-app-sales", "nav-find-page", "nav-close", "rail-home"):
        assert page.get_by_test_id(target).bounding_box()["height"] >= 44, target
    find = page.get_by_test_id("nav-find-page")
    find.fill(LONG_TH[:12])
    expect(sidebar.get_by_role("option")).to_have_count(1)
    find.press("Enter")
    page.wait_for_url(list_url(origin, 3))
    expect(sidebar).to_be_hidden()
    assert not page.evaluate("document.body.classList.contains('has-drawer')")
    check_no_hscroll(page, f"list-long-{width}")
    shot(page, f"list-long-th-{width}")


def check_designer_rail(page, origin):
    """In the Designer one entry is the current place; an app whose menu is open is marked quietly."""
    address = f"{origin}/app/sales/form/SALES_Form0"
    active = page.locator(".nav-rail .rail-btn.is-active")
    app = page.get_by_test_id("rail-app-sales")

    def marked(open_menu):
        expect(active).to_have_count(1)
        expect(active).to_have_attribute("data-testid", "rail-designer")
        expect(page.get_by_test_id("rail-designer")).to_have_attribute("aria-current", "page")
        expect(app).to_have_attribute("aria-pressed", "true" if open_menu else "false")
        expect(page.locator(".nav-rail .rail-btn.is-open")).to_have_count(1 if open_menu else 0)
        assert app.get_attribute("aria-current") is None

    for width, height in ((1440, 900), (1024, 720), (390, 844)):
        page.set_viewport_size({"width": width, "height": height})
        page.goto(f"{origin}/designer/app/sales/model/core/table/SALES_Order")
        page.get_by_test_id("designer-tree").wait_for(state="attached", timeout=10000)
        if width < 900:
            page.get_by_test_id("nav-toggle").click()
        marked(False)
        shot(page, f"designer-rail-{width}")
        app.click()
        marked(True)
        expect(page.get_by_test_id("app-nav-section")).to_be_visible()
        shot(page, f"designer-rail-menu-{width}")
        page.keyboard.press("Escape")
        if width < 900:
            page.get_by_test_id("nav-toggle").click()
        marked(False)

    # A resize that closes the menu takes its mark along, in both directions.
    page.set_viewport_size({"width": 1440, "height": 900})
    page.goto(f"{origin}/designer/app/sales/model/core/table/SALES_Order")
    page.get_by_test_id("designer-tree").wait_for(state="attached", timeout=10000)
    app.click()
    marked(True)
    page.set_viewport_size({"width": 390, "height": 844})
    expect(page.get_by_test_id("nav-panel")).to_be_hidden()
    marked(False)
    page.get_by_test_id("nav-toggle").click()
    app.click()
    marked(True)
    page.set_viewport_size({"width": 1440, "height": 900})
    expect(page.get_by_test_id("nav-panel")).to_be_hidden()
    marked(False)

    # A work page keeps its look: the app is the current place.
    page.set_viewport_size({"width": 1440, "height": 900})
    page.goto(address)
    expect(app).to_have_class(re.compile(r"\bis-active\b"))
    expect(app).to_have_attribute("aria-pressed", "true")


def check_areas(page, origin, ids):
    """Home, Settings, Designer and a form, at desktop and phone width."""
    for width, height in ((1440, 900), (390, 844)):
        page.set_viewport_size({"width": width, "height": height})
        for name, path, ready in (
            ("home", "/", "view-home"),
            ("list", "/app/sales/form/SALES_Form0", "view-work-list"),
            ("form", f"/app/sales/form/SALES_Form0/{ids[0]}", "field-input-note1"),
            ("settings", "/settings/users", "settings-tabs"),
            ("designer", "/designer/app/sales/model/core", "shell-sidebar" if width > 900 else "shell-header"),
        ):
            page.goto(f"{origin}{path}")
            page.get_by_test_id(ready).wait_for(state="attached", timeout=10000)
            page.wait_for_timeout(800)
            check_no_hscroll(page, f"{name}-{width}")
            shot(page, f"{name}-{width}")
    page.set_viewport_size({"width": 1440, "height": 900})
    page.goto(f"{origin}/settings/mail")
    expect(page.get_by_test_id("settings-nav-mail")).to_have_attribute("aria-current", "page")
    page.get_by_test_id("settings-nav-roles").click()
    page.wait_for_url(f"{origin}/settings/roles")


def check_dialog_over_menu(page, origin, ids):
    """The unsaved changes question over the open menu: it takes the keys, and Stay changes nothing."""
    posted = []

    def seen(request):
        if request.method == "POST" and request.url.endswith("/api/navigation/recent"):
            posted.append(request.url)

    page.on("request", seen)
    for width, height in ((1024, 720), (390, 844)):
        page.set_viewport_size({"width": width, "height": height})
        page.goto(f"{list_url(origin)}/{ids[0]}")
        field = page.get_by_test_id("field-input-note1")
        field.wait_for(timeout=10000)
        field.fill("Typed and not saved")
        opener = page.get_by_test_id("rail-app-sales" if width > 900 else "nav-toggle")
        menu = page.get_by_test_id("nav-panel" if width > 900 else "shell-sidebar")
        link = page.get_by_test_id("app-nav-section").get_by_role("link", name="Quotations")
        dialog = page.locator("#modal-root .modal-card")
        posted.clear()
        opener.click()
        link.click()
        expect(dialog).to_be_visible()
        for _ in range(5):
            page.keyboard.press("Tab")
            assert page.evaluate("Boolean(document.activeElement.closest('.modal-card'))"), width
        page.keyboard.press("Escape")
        expect(dialog).to_have_count(0)
        expect(menu).to_be_visible()
        page.wait_for_timeout(300)
        assert not posted, (width, posted)
        assert field.input_value() == "Typed and not saved"
        page.keyboard.press("Escape")
        expect(menu).to_be_hidden()
        opener.click()
        link.click()
        page.get_by_test_id("modal-confirm").click()
        page.wait_for_url(list_url(origin, 1))
        expect(menu).to_be_hidden()
        page.wait_for_timeout(500)
        assert len(posted) == 1, (width, posted)
    page.remove_listener("request", seen)


def check_drawer_place(page, origin):
    """The drawer keeps its place when it is closed and after a page is chosen in it."""
    page.set_viewport_size({"width": 390, "height": 520})
    open_list(page, origin)
    toggle = page.get_by_test_id("nav-toggle")
    toggle.click()
    page.get_by_test_id("nav-expand-all").click()
    set_scroll(page, ".shell-sidebar", 260)
    page.wait_for_timeout(200)
    page.get_by_test_id("nav-close").click()
    toggle.click()
    assert scroll_of(page, ".shell-sidebar") == 260, scroll_of(page, ".shell-sidebar")
    link = page.get_by_test_id("app-nav-section").get_by_role("link", name="Sales page 3", exact=True)
    link.scroll_into_view_if_needed()
    page.wait_for_timeout(200)
    place = scroll_of(page, ".shell-sidebar")
    link.click()
    page.wait_for_url(list_url(origin, 6))
    page.get_by_test_id("view-work-list").wait_for()
    toggle.click()
    assert place > 0 and scroll_of(page, ".shell-sidebar") == place, (scroll_of(page, ".shell-sidebar"), place)
    page.get_by_test_id("nav-close").click()


def check_back_places(page, origin):
    """Back restores the page and the list area each, also after Retry and a long wait."""
    main, area = "#main-content", "#main-content [data-page-scroll]"
    page.set_viewport_size({"width": 1440, "height": 420})
    open_list(page, origin)
    set_scroll(page, area, 200)
    set_scroll(page, main, 60)
    places = (scroll_of(page, main), scroll_of(page, area))
    assert places[0] > 0 and places[1] == 200, places
    quotations = page.get_by_test_id("app-nav-section").get_by_role("link", name="Quotations")
    quotations.evaluate("n => n.click()")
    page.wait_for_url(list_url(origin, 1))
    page.get_by_test_id("view-work-list").get_by_text("SO-059").first.wait_for()
    pattern = "**/api/data/SALES_Order?*"
    page.route(pattern, lambda r: r.fulfill(status=500, content_type="application/json",
                                            body='{"error": "Try again.", "code": "internal"}'))
    page.go_back()
    retry = page.get_by_test_id("btn-retry-list")
    retry.wait_for()
    page.wait_for_timeout(9000)
    page.unroute(pattern)
    retry.click()
    page.wait_for_function(
        "([m, a, p]) => document.querySelector(m).scrollTop === p[0] && document.querySelector(a).scrollTop === p[1]",
        arg=[main, area, list(places)], timeout=8000)


def check_thai(page, origin):
    api_json(page, "PATCH", "/api/me/locale", {"locale": "th"})
    for width, height in ((1440, 900), (360, 780)):
        page.set_viewport_size({"width": width, "height": height})
        open_list(page, origin, 3)
        if width < 900:
            page.get_by_test_id("nav-toggle").click()
        else:
            page.get_by_test_id("nav-expand-all").click()
        check_no_hscroll(page, f"thai-{width}")
        shot(page, f"menu-th-{width}")
    api_json(page, "PATCH", "/api/me/locale", {"locale": "en"})


def switch_language(page, code):
    page.get_by_test_id("account-menu-trigger").click()
    page.get_by_test_id("language-switcher").select_option(code)


def check_language_switch(page, origin, ids):
    """An open list, report page and form show translated labels without a reload."""
    page.set_viewport_size({"width": 1440, "height": 900})
    apply_artifacts(page, "Translations and a report", [
        {**SALES, "kind": "report", "name": "SALES_Orders", "label": "Order report", "dataSource": "SALES_Order",
         "parameters": [{"field": "code", "operator": "from"}, {"field": "code", "operator": "to"}],
         "bands": [{"kind": "detail", "height": 16, "elements": []}]},
        {**SALES, "kind": "translation", "name": "SALES_Th", "locale": "th", "resources": {
            "menu.SALES_Menu.item.g-orders.label": "โต๊ะรับคำสั่งซื้อ",
            "form.SALES_Form0.label": "คำสั่งซื้อ",
            "table.SALES_Order.field.code.label": "รหัส",
            "report.SALES_Orders.label": "รายงานคำสั่งซื้อ",
            "report.SALES_Orders.parameter.code.from.label": "ตั้งแต่รหัส",
        }},
    ])
    page.reload()
    open_list(page, origin)
    page.evaluate("window.stayed = true")
    title = page.locator("#main-content h1")
    expect(title).to_have_text("Orders")
    switch_language(page, "th")
    expect(title).to_have_text("คำสั่งซื้อ")
    expect(page.get_by_test_id("view-work-list")).to_contain_text("รหัส")
    expect(group(page, "โต๊ะรับคำสั่งซื้อ")).to_be_visible()
    switch_language(page, "en")
    expect(title).to_have_text("Orders")
    assert page.evaluate("window.stayed") is True, "the page was loaded again"

    page.goto(f"{origin}/report/SALES_Orders")
    report = page.get_by_test_id("view-work-report")
    expect(report).to_contain_text("Code (from)")
    switch_language(page, "th")
    expect(title).to_have_text("รายงานคำสั่งซื้อ")
    expect(report).to_contain_text("ตั้งแต่รหัส")
    expect(report).to_contain_text("รหัส (ถึง)")
    switch_language(page, "en")

    # A form with unsaved input keeps it, as before.
    page.goto(f"{list_url(origin)}/{ids[1]}")
    field = page.get_by_test_id("field-input-note1")
    field.wait_for(timeout=10000)
    field.fill("Typed and not saved")
    switch_language(page, "th")
    page.wait_for_load_state("networkidle")
    assert field.input_value() == "Typed and not saved"
    switch_language(page, "en")
    page.wait_for_load_state("networkidle")
    assert field.input_value() == "Typed and not saved"


def main():
    errors = []
    with RealFormalysServer(instance="shell-e2e") as origin:
        with sync_playwright() as p:
            browser = p.chromium.launch()
            context = browser.new_context(
                viewport={"width": 1440, "height": 900}, ignore_https_errors=True, reduced_motion="reduce")
            page = context.new_page()
            page.on("pageerror", lambda e: errors.append(str(e)))
            page.on("console", lambda m: errors.append(m.text) if "Content Security Policy" in m.text else None)
            page.goto(f"{origin}/login")
            page.get_by_test_id("login-email").wait_for()
            shot(page, "sign-in-1440")
            login_owner(page, origin)
            ids = seed(page)
            page.on("dialog", lambda d: d.accept())
            for check in (check_scrolling, check_overlay):
                check(page, origin)
                print(f"  PASS {check.__name__}")
            for width, height in ((768, 1024), (390, 844), (360, 780)):
                check_drawer(page, origin, width, height)
                print(f"  PASS drawer {width}")
            check_thai(page, origin)
            print("  PASS thai")
            check_designer_rail(page, origin)
            check_areas(page, origin, ids)
            print("  PASS areas")
            check_favourite(page, origin)
            print("  PASS favourite")
            for check in (check_back_places, check_drawer_place):
                check(page, origin)
                print(f"  PASS {check.__name__}")
            check_dialog_over_menu(page, origin, ids)
            print("  PASS dialog over menu")
            check_draft_and_panel(page, origin, ids)
            print("  PASS draft and panel")
            check_language_switch(page, origin, ids)
            print("  PASS language switch")
            browser.close()
    assert not errors, errors
    print("ALL SHELL E2E TESTS PASSED")


if __name__ == "__main__":
    main()
