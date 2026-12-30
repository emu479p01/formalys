#!/usr/bin/env python3
"""
The Designer tree against a real server: collapsible applications, models and kinds, the state
that is kept per person and application, search, keyboard, blocked storage and the phone, and
the application switcher: an address that names an application shows only that one.
Two made-up applications with two models and more than 30 items each.

Set FORMALYS_UI_SCREENSHOTS to choose where the screenshots go.
"""

import os
import sys
from pathlib import Path

from playwright.sync_api import expect, sync_playwright

sys.path.insert(0, str(Path(__file__).resolve().parent))
from e2e_designer import confirm_change_modal
from e2e_work import apply_artifacts, check_no_hscroll
from real_server import RealFormalysServer, login_owner

SHOTS = Path(os.environ.get("FORMALYS_UI_SCREENSHOTS", "/tmp/formalys-designer-tree"))
APPS = (("crm", "CRM", "CRM"), ("stock", "Stock", "STOCK"))


def artifacts():
    out = []
    for app, label, prefix in APPS:
        out.append({"kind": "app", "name": app, "label": label, "defaultLocale": "en", "models": [
            {"name": "core", "label": f"{label} core", "layer": "DEV"},
            {"name": "local", "label": f"{label} local", "layer": "CUS"},
        ]})
        for model, enums, functions in (("core", 18, 8), ("local", 8, 3)):
            base = {"app": app, "model": model}
            base["layer"] = "DEV" if model == "core" else "CUS"
            tag = "" if model == "core" else "Local"
            out += [{**base, "kind": "enum", "name": f"{prefix}_{tag}List{n:02d}", "label": f"{label} {tag} list {n}",
                     "values": [{"name": "Open", "value": 0, "label": "Open"}]} for n in range(enums)]
            out += [{**base, "kind": "function", "name": f"{prefix}_{tag}Task{n:02d}", "label": f"{label} {tag} task {n}",
                     "executionMode": "transactional", "privileges": [], "code": "return { ok: true };\n"}
                    for n in range(functions)]
    return out


def tid(name):
    return f'[data-testid="{name}"]'


def toggle(page, *node):
    kind = {1: "app", 2: "model", 3: "kind"}[len(node)]
    return page.get_by_test_id(f"tree-toggle-{kind}-{'-'.join(node)}")


def expanded(page, value, *node):
    expect(toggle(page, *node)).to_have_attribute("aria-expanded", "true" if value else "false")


def item(page, kind, name):
    return page.get_by_test_id(f"tree-artifact-{kind}-{name}")


def address(app, model, kind, name):
    return f"/designer/app/{app}/model/{model}/{kind}/{name}"


def visit(page, origin, path, ready="designer-tree"):
    page.goto(f"{origin}{path}")
    page.get_by_test_id(ready).wait_for(state="attached", timeout=10000)


def switcher(page):
    return page.get_by_test_id("designer-app-switcher")


def scoped_to(page, app):
    """The switcher names `app` and the tree holds it alone; an empty `app` means all of them."""
    expect(switcher(page)).to_have_value(app)
    for other, _, _ in APPS:
        expect(page.get_by_test_id(f"tree-app-{other}")).to_have_count(1 if app in ("", other) else 0)


def shot(page, name):
    SHOTS.mkdir(parents=True, exist_ok=True)
    page.wait_for_timeout(250)
    page.screenshot(path=str(SHOTS / f"{name}.png"))


def tree_top(page):
    return page.eval_on_selector(".tree-scroll", "n => Math.round(n.scrollTop)")


def check_compact_and_ancestors(page, origin):
    visit(page, origin, "/designer")
    scoped_to(page, "")
    assert switcher(page).locator("option").all_inner_texts() == ["All applications", "CRM", "Stock"]
    for app, _, _ in APPS:
        expanded(page, False, app)
        expect(page.get_by_test_id(f"tree-app-link-{app}")).to_be_visible()
        expect(page.get_by_test_id(f"tree-app-{app}").locator(".tree-count").first).to_have_text("37")
    expect(item(page, "function", "CRM_Task00")).to_be_hidden()
    shot(page, "tree-compact-1440")

    visit(page, origin, address("crm", "core", "function", "CRM_Task02"), "designer-artifact-editor")
    for node in (("crm",), ("crm", "core"), ("crm", "core", "function")):
        expanded(page, True, *node)
    for node in (("crm", "local"), ("crm", "core", "enum")):
        expanded(page, False, *node)
    scoped_to(page, "crm")
    expect(item(page, "function", "CRM_Task02")).to_be_visible()
    shot(page, "tree-scoped-1440")


def check_two_apps(page, origin):
    """Close one application, switch to the other, find a function by group and by search, edit it."""
    toggle(page, "crm").click()
    expanded(page, False, "crm")
    expect(item(page, "function", "CRM_Task02")).to_be_hidden()
    switcher(page).select_option("stock")
    page.wait_for_url(f"**{origin}/designer/app/stock")
    scoped_to(page, "stock")
    expanded(page, True, "stock")
    # The search stays inside the application.
    search = page.get_by_test_id("designer-tree-search")
    search.fill("CRM_Task05")
    expect(item(page, "function", "CRM_Task05")).to_have_count(0)
    search.fill("")
    toggle(page, "stock", "core").click()
    toggle(page, "stock", "core", "function").click()
    item(page, "function", "STOCK_Task03").click()
    page.wait_for_url(f"**{address('stock', 'core', 'function', 'STOCK_Task03')}")
    page.get_by_test_id("designer-artifact-editor").wait_for()
    scoped_to(page, "stock")
    expanded(page, True, "stock", "core", "function")

    # All applications leads to the start page, where the search reaches into closed groups
    # and leaves the saved state alone.
    switcher(page).select_option("")
    page.wait_for_url(f"**{origin}/designer")
    scoped_to(page, "")
    expanded(page, False, "crm")
    search.fill("CRM_Task05")
    expect(item(page, "function", "CRM_Task05")).to_be_visible()
    expect(page.get_by_test_id("tree-expand-all")).to_be_disabled()
    toggle(page, "crm").click()
    expanded(page, False, "crm")
    search.fill("")
    expanded(page, False, "crm")
    expanded(page, True, "stock", "core", "function")
    search.fill("CRM_Task05")
    item(page, "function", "CRM_Task05").click()
    page.wait_for_url(f"**{address('crm', 'core', 'function', 'CRM_Task05')}")
    scoped_to(page, "crm")
    expanded(page, True, "crm", "core", "function")
    expect(item(page, "function", "CRM_Task05")).to_be_in_viewport()

    page.get_by_test_id("artifact-label-input").fill("CRM task five")
    page.get_by_test_id("btn-validate-save").click()
    confirm_change_modal(page, expect_op="update", high_risk=True)
    expect(item(page, "function", "CRM_Task05")).to_contain_text("CRM task five")

    # A redraw of the same page leaves a group that was just closed alone.
    toggle(page, "crm", "core", "function").click()
    search.fill("zzz")
    search.fill("")
    expanded(page, False, "crm", "core", "function")
    page.get_by_test_id("toolbar-reload-btn").click()
    page.wait_for_timeout(800)
    expanded(page, False, "crm", "core", "function")
    scoped_to(page, "crm")

    # An address of another application shows that one; back, forward and refresh follow the address.
    visit(page, origin, address("stock", "core", "function", "STOCK_Task03"), "designer-artifact-editor")
    scoped_to(page, "stock")
    expanded(page, True, "stock", "core", "function")
    expanded(page, False, "stock", "local")
    page.go_back()
    scoped_to(page, "crm")
    page.go_forward()
    scoped_to(page, "stock")
    page.reload()
    page.get_by_test_id("designer-artifact-editor").wait_for()
    scoped_to(page, "stock")
    expanded(page, True, "stock", "core", "function")

    # Switching asks about unsaved changes; staying keeps the old application.
    label = page.get_by_test_id("artifact-label-input")
    label.fill("Not saved")
    switcher(page).select_option("crm")
    page.get_by_role("button", name="Stay on page").click()
    scoped_to(page, "stock")
    assert page.url.endswith(address("stock", "core", "function", "STOCK_Task03")), page.url
    expect(label).to_have_value("Not saved")
    switcher(page).select_option("crm")
    page.get_by_role("button", name="Discard and leave").click()
    page.wait_for_url(f"**{origin}/designer/app/crm")
    scoped_to(page, "crm")


def check_all_actions_and_scroll(page, origin):
    visit(page, origin, "/designer")
    page.get_by_test_id("tree-expand-all").click()
    for node in (("crm",), ("crm", "local"), ("crm", "local", "enum"), ("stock", "core", "enum")):
        expanded(page, True, *node)
    page.get_by_test_id("tree-collapse-all").click()
    expanded(page, False, "crm")
    expanded(page, False, "stock", "local", "function")
    page.get_by_test_id("tree-expand-all").click()

    # The place in the tree of one application is kept while working in it.
    visit(page, origin, "/designer/app/crm")
    page.get_by_test_id("tree-expand-all").click()
    page.eval_on_selector(".tree-scroll", "n => { n.scrollTop = 500 }")
    page.wait_for_timeout(100)
    target = page.evaluate("""() => {
        const box = document.querySelector('.tree-scroll').getBoundingClientRect();
        return [...document.querySelectorAll('.tree-artifact-link')].find((a) => {
            const r = a.getBoundingClientRect();
            return r.top > box.top + 40 && r.bottom < box.bottom - 40;
        }).dataset.testid;
    }""")
    page.get_by_test_id(target).click()
    page.get_by_test_id("designer-artifact-editor").wait_for()
    page.wait_for_timeout(300)
    assert tree_top(page) == 500, ("select", tree_top(page))
    page.get_by_test_id("toolbar-reload-btn").click()
    page.wait_for_timeout(800)
    assert tree_top(page) == 500, ("refresh", tree_top(page))
    search = page.get_by_test_id("designer-tree-search")
    search.fill("task")
    search.fill("")
    page.wait_for_timeout(300)
    assert tree_top(page) == 500, ("search", tree_top(page))
    switcher(page).select_option("stock")
    scoped_to(page, "stock")
    page.go_back()
    scoped_to(page, "crm")
    page.wait_for_timeout(300)
    assert tree_top(page) == 500, ("switch and back", tree_top(page))
    shot(page, "tree-open-1440")

    # Headers hold no other control; add and edit stay buttons and links of their own.
    assert page.locator(".tree-toggle :is(a, button), .tree-kind-heading :is(a, button)").count() == 0
    expect(page.get_by_test_id("tree-add-model-crm")).to_be_visible()
    expect(page.get_by_test_id("tree-edit-app-crm")).to_be_visible()


def check_keyboard(page, origin):
    visit(page, origin, "/designer")
    page.get_by_test_id("tree-collapse-all").click()
    button = toggle(page, "stock")
    assert button.evaluate("n => n.tagName") == "BUTTON"
    assert page.locator(f"#{button.get_attribute('aria-controls')}").count() == 1
    button.focus()
    page.keyboard.press("Enter")
    expanded(page, True, "stock")
    page.keyboard.press("Space")
    expanded(page, False, "stock")
    page.keyboard.press("Enter")
    for _ in range(8):
        page.keyboard.press("Tab")
        if page.evaluate("document.activeElement.dataset.testid") == "tree-toggle-model-stock-core":
            break
    else:
        raise AssertionError("the model header is not reached with Tab")
    page.keyboard.press("Enter")
    expanded(page, True, "stock", "core")

    # The switcher is run by the keyboard and keeps it.
    switcher(page).focus()
    page.keyboard.press("ArrowDown")
    page.wait_for_url(f"**{origin}/designer/app/crm")
    scoped_to(page, "crm")
    expect(switcher(page)).to_be_focused()


def check_blocked_storage(browser, origin, errors):
    context = browser.new_context(viewport={"width": 1440, "height": 900}, ignore_https_errors=True)
    context.add_init_script(
        "for (const m of ['getItem', 'setItem']) Storage.prototype[m] = () => { throw new Error('blocked') }")
    page = context.new_page()
    page.on("pageerror", lambda e: errors.append(str(e)))
    login_owner(page, origin)
    visit(page, origin, address("crm", "core", "function", "CRM_Task00"), "designer-artifact-editor")
    expanded(page, True, "crm", "core", "function")
    toggle(page, "crm").click()
    expanded(page, False, "crm")
    search = page.get_by_test_id("designer-tree-search")
    search.fill("zzz")
    search.fill("")
    expanded(page, False, "crm")
    context.close()


def check_phone(page, origin):
    page.set_viewport_size({"width": 390, "height": 844})
    visit(page, origin, "/designer")
    page.get_by_test_id("tree-collapse-all").click()
    shot(page, "tree-compact-390")
    toggle(page, "crm").click()
    toggle(page, "crm", "core").click()
    for control in (toggle(page, "crm"), toggle(page, "crm", "core"), toggle(page, "crm", "core", "enum"),
                    page.get_by_test_id("tree-expand-all"), page.get_by_test_id("tree-collapse-all"),
                    page.get_by_test_id("tree-edit-app-crm"), switcher(page)):
        size = control.bounding_box()
        assert size["height"] >= 44 and size["width"] >= 44, (control, size)
    check_no_hscroll(page, "tree-390")
    shot(page, "tree-open-390")
    toggle(page, "crm", "core", "function").click()
    item(page, "function", "CRM_Task07").click()
    page.get_by_test_id("designer-artifact-editor").wait_for()
    page.get_by_test_id("designer-mobile-back").click()
    expect(item(page, "function", "CRM_Task07")).to_be_in_viewport()
    check_no_hscroll(page, "tree-back-390")
    shot(page, "tree-back-390")

    switcher(page).select_option("stock")
    page.wait_for_url(f"**{origin}/designer/app/stock")
    page.get_by_test_id("designer-mobile-back").click()
    scoped_to(page, "stock")
    check_no_hscroll(page, "tree-switched-390")
    shot(page, "tree-switched-390")


def main():
    errors = []
    with RealFormalysServer(instance="designer-tree") as origin:
        with sync_playwright() as p:
            browser = p.chromium.launch()
            context = browser.new_context(
                viewport={"width": 1440, "height": 900}, ignore_https_errors=True, reduced_motion="reduce")
            page = context.new_page()
            page.on("pageerror", lambda e: errors.append(str(e)))
            page.on("console", lambda m: errors.append(m.text) if "Content Security Policy" in m.text else None)
            login_owner(page, origin)
            apply_artifacts(page, "Tree fixtures", artifacts())
            for name, check in (("compact and ancestors", check_compact_and_ancestors),
                                ("two applications", check_two_apps),
                                ("expand all and scroll", check_all_actions_and_scroll),
                                ("keyboard", check_keyboard),
                                ("phone", check_phone)):
                check(page, origin)
                print(f"  PASS {name}")
            check_blocked_storage(browser, origin, errors)
            print("  PASS blocked storage")
            browser.close()
    assert not errors, errors
    print("ALL DESIGNER TREE E2E TESTS PASSED")


if __name__ == "__main__":
    main()
