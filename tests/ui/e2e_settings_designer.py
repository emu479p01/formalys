#!/usr/bin/env python3
"""
Layout of System settings, My account and the Designer against a real server:
the panel lists the settings sections on a wide screen, the tab row serves a closed
panel and a phone, the Designer tree, editor and inspector scroll apart, record states
use one neutral label, and tables and dialogs fit a phone.

Screenshots go to $FORMALYS_UI_SCREENSHOTS.
"""

import os
import sys
from pathlib import Path

from playwright.sync_api import expect, sync_playwright

sys.path.insert(0, str(Path(__file__).resolve().parent))
from e2e_access_ai import api, apply_ops, run_wizard, tid, upsert, visit
from real_server import RealFormalysServer, login_owner

SHOTS = Path(os.environ.get("FORMALYS_UI_SCREENSHOTS", "/tmp/formalys-settings-designer-screenshots"))
DESKTOP = {"width": 1440, "height": 900}
PHONE = {"width": 390, "height": 844}
BASE = {"app": "sales", "model": "core", "layer": "DEV"}
TABLE = "/designer/app/sales/model/core/table/SALES_Wide"


def shot(page, name):
    SHOTS.mkdir(parents=True, exist_ok=True)
    page.wait_for_timeout(200)
    page.screenshot(path=str(SHOTS / f"{name}.png"))


def seed(page, origin):
    run_wizard(page, origin)
    fields = [{"name": f"f{n}", "type": "string", "label": f"Field {n}"} for n in range(40)]
    apply_ops(page, "Layout fixtures", [upsert(a) for a in (
        {**BASE, "kind": "table", "name": "SALES_Wide", "label": "Wide", "titleField": "f0", "fields": fields},
        {**BASE, "kind": "view", "name": "SALES_WideView", "label": "Wide view",
         "source": {"table": "SALES_Wide", "alias": "t"},
         "columns": [{"name": "id", "label": "ID", "expression": {"type": "field", "ref": "t.id"}}]})])
    res = api(page, "POST", "/api/system/security/users", {
        "email": "a.rather.long.address@example.test", "displayName": "Test Person",
        "password": "PersonPassphrase123!", "roles": ["SALES_User"],
        "openApps": ["sales"], "customizeApps": []})
    assert res["status"] == 201, res


def box(page, selector):
    return page.locator(selector).first.bounding_box()


def top_of(page, selector):
    return page.eval_on_selector(selector, "n => n.scrollTop")


def fits(page, label):
    over = page.evaluate("document.documentElement.scrollWidth - document.documentElement.clientWidth")
    assert over <= 1, f"{label}: page scrolls sideways by {over}px"


def settings_navigation(page, origin):
    page.set_viewport_size(DESKTOP)
    visit(page, origin, "/settings/users", "users-table")
    tabs, panel = page.locator(tid("settings-tabs")), page.locator(tid("settings-nav-mail"))
    expect(panel).to_be_visible()
    expect(tabs).to_be_hidden()
    page.locator(tid("panel-toggle")).click()
    expect(tabs).to_be_visible()
    page.locator(tid("settings-tab-mail")).click()
    page.wait_for_url(f"{origin}/settings/mail")
    page.locator(tid("panel-toggle")).click()
    expect(tabs).to_be_hidden()
    # Browsing an app's menu beside a settings page brings the tab row back.
    page.locator(tid("rail-app-sales")).click()
    expect(tabs).to_be_visible()
    page.set_viewport_size(PHONE)
    visit(page, origin, "/settings/users", "users-table")
    expect(tabs).to_be_visible()


def states_and_tables(page, origin):
    page.set_viewport_size(DESKTOP)
    visit(page, origin, "/settings/users", "users-table")
    state = page.locator(tid("users-table")).get_by_text("Enabled", exact=True).first
    assert "status-pill" in state.get_attribute("class"), state.get_attribute("class")
    page.set_viewport_size(PHONE)
    for section in ("users", "roles", "applications", "instance", "data", "view-tokens"):
        page.goto(f"{origin}/settings/{section}", wait_until="networkidle")
        page.wait_for_timeout(300)
        fits(page, section)
        bad = page.eval_on_selector_all(
            ".shell-main table.data-table td",
            "cells => cells.filter(c => c.offsetParent && getComputedStyle(c, '::before').content === 'none').length")
        assert bad == 0, f"{section}: {bad} table cells without a label on a phone"
        shot(page, f"{section}-390")
    visit(page, origin, "/settings/users", "users-table")
    width = page.locator(tid("users-table")).get_by_text("Enabled", exact=True).first.bounding_box()["width"]
    assert width < 120, f"state label stretches: {width}"


def phone_details(page, origin):
    page.set_viewport_size(PHONE)
    visit(page, origin, "/settings/instance", "settings-tabs")
    page.wait_for_timeout(300)
    tab = box(page, tid("settings-tab-instance"))
    assert tab["x"] >= 0 and tab["x"] + tab["width"] <= 390, f"the open tab is out of view: {tab}"
    visit(page, origin, "/settings/applications", "settings-tabs")
    page.wait_for_timeout(500)
    buttons = page.locator(".shell-main .btn:visible")
    for n in range(buttons.count()):
        assert buttons.nth(n).bounding_box()["height"] >= 44, buttons.nth(n).inner_text()
    visit(page, origin, TABLE, "designer-artifact-editor")
    page.fill(tid("artifact-label-input"), "Wide changed")
    page.click(tid("btn-validate-save"))
    diff = page.locator(tid("changeset-diff-table"))
    diff.wait_for()
    assert diff.locator("thead").is_hidden(), "the change table is not stacked on a phone"
    shot(page, "review-390")
    page.keyboard.press("Escape")
    page.on("dialog", lambda d: d.accept())


def token_dialog_rows(page, origin):
    page.set_viewport_size(PHONE)
    visit(page, origin, "/settings/view-tokens", "btn-token-create")
    page.locator(tid("btn-token-create")).click()
    rows = page.locator(".modal-card label.checkbox-row, .modal-card label.radio-row")
    rows.first.wait_for()
    for n in range(rows.count()):
        assert rows.nth(n).bounding_box()["height"] >= 44, rows.nth(n).inner_text()
    fits(page, "token dialog")
    shot(page, "token-dialog-390")
    page.keyboard.press("Escape")


TAB_ROW = """row => {
    const shown = row.getBoundingClientRect();
    const current = row.querySelector('[aria-current="page"]').getBoundingClientRect();
    const focused = document.activeElement.closest('.settings-tab')?.getBoundingClientRect();
    const fade = 32;
    const left = row.scrollLeft > 1, right = row.scrollWidth - row.clientWidth - row.scrollLeft > 1;
    const clear = tab => tab.left >= shown.left + (left ? fade : 0) - 1 && tab.right <= shown.right - (right ? fade : 0) + 1;
    return {
        hidden: [left, right],
        faded: [row.hasAttribute('data-more-left'), row.hasAttribute('data-more-right')],
        mask: getComputedStyle(row).maskImage !== 'none',
        current: clear(current),
        focused: focused ? clear(focused) : null,
    };
}"""


def settled_row(page):
    page.wait_for_timeout(300)
    return page.locator(tid("settings-tabs")).evaluate(TAB_ROW)


def phone_tab_fades(page, origin):
    """The row fades each side that hides tabs, and the open tab stays clear of the fade."""
    for language in ("en", "th"):
        page.set_viewport_size(DESKTOP)
        visit(page, origin, "/settings/users", "users-table")
        res = api(page, "PATCH", "/api/me/locale", {"locale": language})
        assert res["status"] == 200, res
        page.reload(wait_until="networkidle")
        sections = page.locator(tid("settings-tabs")).locator("a").evaluate_all(
            "tabs => tabs.map(tab => tab.getAttribute('href'))")
        for width in (360, 390):
            page.set_viewport_size({"width": width, "height": 844})
            for place, href, hidden in (("first", sections[0], [False, True]),
                                        ("middle", sections[len(sections) // 2], [True, True]),
                                        ("last", sections[-1], [True, False])):
                name = f"tabs-{language}-{width}-{place}"
                page.goto(f"{origin}{href}", wait_until="networkidle")
                row = settled_row(page)
                shot(page, name)
                assert row["hidden"] == hidden and row["faded"] == hidden, f"{name}: {row}"
                assert row["mask"] and row["current"], f"{name}: {row}"
                fits(page, name)
        # A tab that shows only its edge opens with one press.
        page.goto(f"{origin}{sections[0]}", wait_until="networkidle")
        settled_row(page)
        edge = page.locator(tid("settings-tabs")).evaluate("""row => {
            const tab = [...row.children].find(tab => tab.offsetLeft > row.clientWidth);
            row.scrollLeft = tab.offsetLeft - row.clientWidth + 20;
            const box = tab.getBoundingClientRect();
            return { href: tab.getAttribute('href'), x: box.left + 10, y: box.top + box.height / 2 };
        }""")
        page.mouse.move(edge["x"], edge["y"])
        page.mouse.down()
        page.wait_for_timeout(100)
        page.mouse.up()
        page.wait_for_url(f"{origin}{edge['href']}")
        # Keyboard focus walks the whole row in both directions.
        page.goto(f"{origin}{sections[0]}", wait_until="networkidle")
        settled_row(page)
        page.locator(tid("settings-tabs")).locator("a").first.focus()
        for key in ["Tab"] * (len(sections) - 1) + ["Shift+Tab"] * (len(sections) - 1):
            page.keyboard.press(key)
            row = page.locator(tid("settings-tabs")).evaluate(TAB_ROW)
            assert row["focused"], f"{language} {key}: {row}"
            assert row["faded"] == row["hidden"] or settled_row(page)["faded"] == row["hidden"], row
        shot(page, f"tabs-{language}-focus")
    # A wide row hides nothing and has no fade.
    page.set_viewport_size(DESKTOP)
    visit(page, origin, "/settings/users", "users-table")
    page.locator(tid("panel-toggle")).click()
    row = settled_row(page)
    assert row["faded"] == [False, False] and not row["mask"], row
    page.locator(tid("panel-toggle")).click()
    res = api(page, "PATCH", "/api/me/locale", {"locale": "en"})
    assert res["status"] == 200, res


def designer_scrolling(page, origin):
    page.set_viewport_size({"width": 1440, "height": 700})
    visit(page, origin, TABLE, "designer-artifact-editor")
    tree, main = ".tree-scroll", "#main-content"
    page.wait_for_selector(tid("table-field-row-0"))
    assert page.eval_on_selector(tree, "n => getComputedStyle(n).overflowY") == "auto"
    page.eval_on_selector(main, "n => { n.scrollTop = 600 }")
    assert top_of(page, main) > 300
    # The tree, the save button and the field properties stay in view while the editor moves.
    for name, selector in (("tree", tid("designer-tree")), ("save", tid("btn-validate-save")),
                           ("inspector", tid("table-field-panel"))):
        place = box(page, selector)
        assert 40 <= place["y"] < 300, f"{name} left the view: {place}"
    assert box(page, tid("designer-tree"))["height"] <= 700
    inspector = page.eval_on_selector(tid("table-field-panel"), "n => getComputedStyle(n).overflowY")
    assert inspector == "auto", inspector
    shot(page, "designer-scrolled-1440")
    for width, height in ((390, 844), (360, 780), (768, 1024), (1024, 768)):
        page.set_viewport_size({"width": width, "height": height})
        visit(page, origin, TABLE, "designer-artifact-editor")
        page.wait_for_selector(tid("table-field-row-0"))
        fits(page, f"designer-{width}")
        shot(page, f"designer-{width}")


def main():
    errors = []
    with RealFormalysServer(instance="settings-designer") as origin:
        with sync_playwright() as p:
            browser = p.chromium.launch()
            context = browser.new_context(viewport=DESKTOP, ignore_https_errors=True, reduced_motion="reduce")
            page = context.new_page()
            page.on("pageerror", lambda e: errors.append(str(e)))
            login_owner(page, origin)
            seed(page, origin)
            failed = []
            for check in (settings_navigation, states_and_tables, token_dialog_rows, phone_details, phone_tab_fades, designer_scrolling):
                try:
                    check(page, origin)
                    print(f"  PASS {check.__name__}")
                except Exception as error:  # every area reports
                    failed.append(check.__name__)
                    print(f"  FAIL {check.__name__}: {str(error).splitlines()[0]}")
            browser.close()
    assert not errors, errors
    assert not failed, failed
    print("ALL SETTINGS AND DESIGNER LAYOUT E2E TESTS PASSED")


if __name__ == "__main__":
    main()
