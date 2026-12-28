#!/usr/bin/env python3
"""
Real-server Playwright E2E suite for Settings -> View Tokens, without mocks:
  create a token, read a view with it, revoke it, see the use refused; at 1440 and 390 px.
  An App Admin and a member see no section and get 403.
  The shipped fonts load from the server.

One step is not driven through the product: to reach the fresh sign-in prompt without
waiting five minutes, the test ages the owner's session in its own temporary database.

Screenshots go to $FORMALYS_UI_SCREENSHOTS.
"""

import os
import sys
from pathlib import Path

from playwright.sync_api import sync_playwright

sys.path.insert(0, str(Path(__file__).resolve().parent))
from e2e_access_ai import (  # noqa: E402
    BASE,
    PERSON_EMAIL,
    PERSON_PASSWORD,
    age_owner_session,
    api,
    apply_ops,
    bearer,
    check,
    check_fits,
    failures,
    open_user_editor,
    run_wizard,
    save_user,
    sign_in,
    step,
    tid,
    upsert,
    visit,
    watch,
)
from real_server import OWNER_PASSWORD, RealFormalysServer, find_web_binary, login_owner

SCREENSHOT_DIR = Path(
    os.environ.get("FORMALYS_UI_SCREENSHOTS", "/tmp/formalys-view-token-screenshots")
)
DESKTOP = {"width": 1440, "height": 900}
PHONE = {"width": 390, "height": 844}
VIEW = "SALES_OrderView"
LONG_VIEW = "SALES_LongNameView"
TOKENS_API = "/api/system/view-tokens"
SECTION = "/settings/view-tokens"


def shot(page, name):
    page.wait_for_timeout(150)
    page.screenshot(path=str(SCREENSHOT_DIR / f"{name}.png"), full_page=False)


def view(name, label):
    return {
        "kind": "view", "name": name, **BASE, "label": label,
        "source": {"table": "SALES_Order", "alias": "t"},
        "columns": [
            {"name": "id", "label": "ID", "expression": {"type": "field", "ref": "t.id"}},
            {"name": "orderName", "label": "Name", "expression": {"type": "field", "ref": "t.name"}},
        ],
    }


def read_view(origin, secret):
    return bearer(origin, "GET", f"/api/views/{VIEW}/data", secret)


def create_and_revoke(page, origin, server, label, name, aged=False):
    step(f"create, use and revoke at {label}")
    visit(page, origin, SECTION, "btn-token-create")
    check("View Tokens" in page.title(), f"{label}: tab title {page.title()}")
    crumbs = page.inner_text(tid("breadcrumbs")) if page.locator(tid("breadcrumbs")).is_visible() else ""
    check(not crumbs or "View Tokens" in crumbs, f"{label}: breadcrumb {crumbs}")
    if aged:
        age_owner_session(server)
    page.click(tid("btn-token-create"))
    page.fill(tid("token-name"), name)
    page.fill(tid("token-view-search"), "order list")
    check(page.locator(tid(f"token-view-{LONG_VIEW}")).count() == 0, f"{label}: search keeps every view")
    page.check(tid(f"token-view-{VIEW}"))
    page.fill(tid("token-view-search"), "")
    check(page.is_checked(tid(f"token-view-{VIEW}")), f"{label}: the choice is lost after a search")
    check(page.input_value(tid("token-expiry")) == "90", f"{label}: default expiry")
    page.select_option(tid("token-expiry"), "none")
    check(page.is_visible(tid("token-no-expiry-warning")), f"{label}: no warning without expiry")
    check_fits(page, f"{label} create")
    shot(page, f"token-create-{label}")
    page.select_option(tid("token-expiry"), "date")
    page.fill(tid("token-date"), "2031-05-20")
    page.click(tid("btn-token-submit"))
    if aged:
        page.wait_for_selector(tid("reauth-password"))
        page.fill(tid("reauth-password"), OWNER_PASSWORD)
        page.click(tid("reauth-submit"))
    page.wait_for_selector(tid("token-secret"))
    secret = page.input_value(tid("token-secret"))
    check(secret.startswith("emu_view_"), f"{label}: unexpected secret shape")
    check_fits(page, f"{label} secret")
    copy_box = page.locator(tid("btn-token-copy")).bounding_box()
    check(copy_box and copy_box["y"] + copy_box["height"] < page.viewport_size["height"] / 2 + 150,
          f"{label}: Copy sits low, under a keyboard: {copy_box}")
    shot(page, f"token-secret-{label}")

    page.keyboard.press("Escape")
    page.wait_for_selector(tid("token-discard-confirm"))
    page.click(tid("btn-token-discard-back"))
    check(page.input_value(tid("token-secret")) == secret, f"{label}: secret lost after going back")
    page.context.grant_permissions(["clipboard-read", "clipboard-write"], origin=origin)
    page.click(tid("btn-token-copy"))
    page.wait_for_function(
        "() => document.querySelector('[data-testid=\"token-copy-status\"]').textContent !== ''"
    )
    check(page.evaluate("navigator.clipboard.readText()") == secret, f"{label}: Copy did not copy")
    page.click(tid("btn-token-secret-done"))
    page.wait_for_selector(tid("token-secret"), state="detached")

    status, body = read_view(origin, secret)
    check(status == 200, f"{label}: the new token cannot read the view: {status} {body}")

    listed = api(page, "GET", TOKENS_API)
    token_id = next(t["id"] for t in listed["json"]["data"] if t["name"] == name)
    row = tid(f"token-row-{token_id}")
    page.wait_for_selector(row)
    text = page.inner_text(row)
    check(all(part in text for part in (name, "Order list", "Active", "2031")), f"{label}: row {text}")
    expires = next(t["expiresAt"] for t in listed["json"]["data"] if t["id"] == token_id)
    check(expires == "2031-05-20T16:59:59Z", f"{label}: end of the chosen day here: {expires}")
    check(secret not in listed["text"] and secret not in page.content(), f"{label}: secret still around")
    stored = page.evaluate("JSON.stringify([{...localStorage}, {...sessionStorage}]) + location.href")
    check(secret not in stored, f"{label}: secret kept in the browser")
    check_fits(page, f"{label} list")
    shot(page, f"token-list-{label}")

    page.click(tid(f"btn-token-revoke-{token_id}"))
    check(name in page.inner_text(".modal-card:not([hidden])"), f"{label}: revoke does not name the token")
    page.click(tid("modal-confirm"))
    page.wait_for_function(
        f"() => document.querySelector('{row}')?.textContent.includes('Revoked')"
    )
    status, _ = read_view(origin, secret)
    check(status == 401, f"{label}: a revoked token still answers {status}")


def leaving_asks_about_the_secret(page, origin):
    step("back button with the secret open")
    visit(page, origin, "/settings/users", "btn-new-user")
    page.click(tid("settings-nav-view-tokens"))
    page.click(tid("btn-token-create"))
    page.fill(tid("token-name"), "Leave test")
    page.check(tid(f"token-view-{VIEW}"))
    page.click(tid("btn-token-submit"))
    page.wait_for_selector(tid("token-secret"))
    secret = page.input_value(tid("token-secret"))
    page.go_back()
    page.wait_for_selector(tid("token-discard-confirm"))
    page.click(tid("btn-token-discard-back"))
    check(page.input_value(tid("token-secret")) == secret, "secret lost after staying")
    check(page.url.endswith(SECTION), f"left the section: {page.url}")
    page.go_back()
    page.click(tid("btn-token-discard"))
    page.wait_for_selector(tid("btn-new-user"))
    check(page.locator(tid("token-secret")).count() == 0, "the secret stays after leaving the page")
    check(secret not in page.content(), "the secret is in the page after leaving")


def no_section(person, origin, who):
    step(f"no section for a {who}")
    person.goto(f"{origin}{SECTION}", wait_until="networkidle")
    person.wait_for_selector(tid("view-forbidden"))
    check(person.locator(tid("settings-tab-view-tokens")).count() == 0, f"{who}: tab shown")
    check(person.locator(tid("settings-nav-view-tokens")).count() == 0, f"{who}: menu entry shown")
    check(person.locator(tid("btn-token-create")).count() == 0, f"{who}: create shown")
    status = api(person, "GET", TOKENS_API)["status"]
    check(status == 403, f"{who}: list answers {status}")
    status = api(person, "POST", TOKENS_API, {"name": "x", "views": [VIEW]})["status"]
    check(status == 403, f"{who}: create answers {status}")


def fonts_load(page):
    step("shipped fonts")
    loaded = page.evaluate(
        """async () => {
            const a = await document.fonts.load('600 14px Inter', 'Aa');
            const b = await document.fonts.load('600 14px "IBM Plex Sans Thai"', 'กข');
            return [a.length, b.length, getComputedStyle(document.body).fontFamily];
        }"""
    )
    check(loaded[0] > 0 and loaded[1] > 0, f"fonts not loaded: {loaded}")
    check(loaded[2].startswith('Inter, "IBM Plex Sans Thai"'), f"font stack: {loaded[2]}")


def main():
    SCREENSHOT_DIR.mkdir(parents=True, exist_ok=True)
    errors: list[str] = []
    server = RealFormalysServer(binary=find_web_binary(), env_name="DEV", instance="view-tokens")
    with server as origin, sync_playwright() as p:
        browser = p.chromium.launch()
        options = {"ignore_https_errors": True, "timezone_id": "Asia/Bangkok"}
        page = browser.new_context(viewport=DESKTOP, **options).new_page()
        watch(page, "owner", errors)
        login_owner(page, origin)

        run_wizard(page, origin)
        apply_ops(page, "Add views", [upsert(view(VIEW, "Order list")), upsert(view(
            LONG_VIEW, "รายการคำสั่งซื้อที่มีชื่อยาวมากสำหรับทดสอบการตัดบรรทัดบนหน้าจอโทรศัพท์"))])

        create_and_revoke(page, origin, server, "1440", "Desktop feed", aged=True)
        fonts_load(page)
        leaving_asks_about_the_secret(page, origin)
        page.set_viewport_size(PHONE)
        create_and_revoke(page, origin, server, "390", "Phone feed")
        page.set_viewport_size(DESKTOP)

        visit(page, origin, "/settings/users", "btn-new-user")
        page.click(tid("btn-new-user"))
        page.fill(tid("user-form-email"), PERSON_EMAIL)
        page.fill(tid("user-form-display-name"), "Test Person")
        page.fill(tid("user-form-password"), PERSON_PASSWORD)
        page.check(tid("user-grant-open-sales"))
        page.check(tid("user-grant-admin-sales"))
        save_user(page)
        person = sign_in(browser.new_context(viewport=DESKTOP, **options), origin, errors)
        no_section(person, origin, "App Admin")
        open_user_editor(page, origin, PERSON_EMAIL)
        page.uncheck(tid("user-grant-admin-sales"))
        save_user(page)
        person.reload(wait_until="networkidle")
        no_section(person, origin, "member")
        browser.close()

    failures.extend(errors)
    if failures:
        print(f"\n{len(failures)} failure(s):")
        for line in failures:
            print(f"  - {line}")
        sys.exit(1)
    print("PASS: e2e_view_tokens real-server suite passed!")


if __name__ == "__main__":
    main()
