#!/usr/bin/env python3
"""
Real-server Playwright E2E suite for Settings -> Function Tokens, without mocks:
  create a token, run a function with it, revoke it, see the use refused; at 1440 and
  390 px, in English and Thai. An App Admin sees no section and gets 403.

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
    api,
    apply_ops,
    bearer,
    check,
    check_fits,
    failures,
    run_wizard,
    save_user,
    sign_in,
    step,
    tid,
    upsert,
    visit,
    watch,
)
from real_server import RealFormalysServer, find_web_binary, login_owner

SCREENSHOT_DIR = Path(
    os.environ.get("FORMALYS_UI_SCREENSHOTS", "/tmp/formalys-function-token-screenshots")
)
DESKTOP = {"width": 1440, "height": 900}
PHONE = {"width": 390, "height": 844}
FUNCTION = "SALES_Hello"
LONG_FUNCTION = "SALES_LongName"
TOKENS_API = "/api/system/function-tokens"
SECTION = "/settings/function-tokens"


def shot(page, name):
    page.wait_for_timeout(150)
    page.screenshot(path=str(SCREENSHOT_DIR / f"{name}.png"), full_page=False)


def function(name, label):
    return {
        "kind": "function", "name": name, **BASE, "label": label,
        "executionMode": "transactional", "code": "return { message: 'hello' };",
    }


def run(origin, secret):
    return bearer(origin, "POST", f"/api/v1/functions/{FUNCTION}", secret, {})


def open_create(page):
    page.wait_for_selector(f"{tid('btn-token-create')}:not([disabled])")
    page.click(tid("btn-token-create"))


def create_and_revoke(page, origin, label, name):
    step(f"create, use and revoke at {label}")
    visit(page, origin, SECTION, "btn-token-create")
    check("Function Tokens" in page.title(), f"{label}: tab title {page.title()}")
    open_create(page)
    page.fill(tid("token-name"), name)
    page.fill(tid("token-function-search"), "say hello")
    check(page.locator(tid(f"token-function-{LONG_FUNCTION}")).count() == 0, f"{label}: search keeps all")
    page.check(tid(f"token-function-{FUNCTION}"))
    page.fill(tid("token-function-search"), "")
    check(page.input_value(tid("token-run-as")) == "", f"{label}: an account is chosen already")
    check(not page.is_visible(tid("token-run-as-warning")), f"{label}: warning before a choice")
    page.click(tid("btn-token-submit"))
    page.wait_for_selector(tid("token-create-error"))
    check("account" in page.inner_text(tid("token-create-error")), f"{label}: no account refusal")
    accounts = page.locator(f"{tid('token-run-as')} option").all_inner_texts()
    check(any(PERSON_EMAIL == text for text in accounts), f"{label}: person missing: {accounts}")
    own = next(text for text in accounts if "(you)" in text)
    page.select_option(tid("token-run-as"), label=own)
    check(page.is_visible(tid("token-run-as-warning")), f"{label}: no warning for your own account")
    check_fits(page, f"{label} create")
    page.locator(tid("token-run-as-warning")).scroll_into_view_if_needed()
    shot(page, f"token-create-{label}")
    page.click(tid("btn-token-submit"))
    page.wait_for_selector(tid("token-secret"))
    secret = page.input_value(tid("token-secret"))
    check(secret.startswith("fmly_fn_"), f"{label}: unexpected secret shape")
    check_fits(page, f"{label} secret")
    shot(page, f"token-secret-{label}")
    page.context.grant_permissions(["clipboard-read", "clipboard-write"], origin=origin)
    page.click(tid("btn-token-copy"))
    page.wait_for_function(
        "() => document.querySelector('[data-testid=\"token-copy-status\"]').textContent !== ''"
    )
    check(page.evaluate("navigator.clipboard.readText()") == secret, f"{label}: Copy did not copy")
    page.click(tid("btn-token-secret-done"))
    page.wait_for_selector(tid("token-secret"), state="detached")

    status, body = run(origin, secret)
    check(status == 200 and body.get("message") == "hello", f"{label}: run {status} {body}")

    listed = api(page, "GET", TOKENS_API)
    token_id = next(t["id"] for t in listed["json"]["data"] if t["name"] == name)
    row = tid(f"token-row-{token_id}")
    page.wait_for_selector(row)
    text = page.inner_text(row)
    check(all(part in text for part in (name, "Say hello", "Active", "@")), f"{label}: row {text}")
    check(secret not in listed["text"] and secret not in page.content(), f"{label}: secret still around")
    check_fits(page, f"{label} list")
    page.locator(row).scroll_into_view_if_needed()
    shot(page, f"token-list-{label}")

    page.click(tid(f"btn-token-revoke-{token_id}"))
    check(name in page.inner_text(".modal-card:not([hidden])"), f"{label}: revoke does not name the token")
    page.click(tid("modal-confirm"))
    page.wait_for_function(f"() => document.querySelector('{row}')?.textContent.includes('Revoked')")
    status, _ = run(origin, secret)
    check(status == 401, f"{label}: a revoked token still answers {status}")


def thai(page, origin):
    step("Thai at phone width")
    api(page, "PATCH", "/api/me/locale", {"locale": "th"})
    visit(page, origin, SECTION, "btn-token-create")
    page.reload(wait_until="networkidle")
    page.wait_for_selector(tid("tokens-table"))
    check("โทเค็นของฟังก์ชัน" in page.inner_text(tid("settings-function-tokens")), "Thai title")
    check("ui.settings" not in page.content(), "a text key is shown")
    check_fits(page, "th list")
    shot(page, "token-list-390-th")
    open_create(page)
    page.select_option(tid("token-run-as"), index=1)
    check_fits(page, "th create")
    shot(page, "token-create-390-th")
    check("ui.settings" not in page.content(), "a text key is shown in the dialog")
    page.click(tid("btn-token-cancel"))
    api(page, "PATCH", "/api/me/locale", {"locale": "en"})


def no_section(person, origin):
    step("no section for an App Admin")
    person.goto(f"{origin}{SECTION}", wait_until="networkidle")
    person.wait_for_selector(tid("view-forbidden"))
    check(person.locator(tid("settings-nav-function-tokens")).count() == 0, "menu entry shown")
    check(person.locator(tid("btn-token-create")).count() == 0, "create shown")
    status = api(person, "GET", TOKENS_API)["status"]
    check(status == 403, f"list answers {status}")


def main():
    SCREENSHOT_DIR.mkdir(parents=True, exist_ok=True)
    errors: list[str] = []
    server = RealFormalysServer(binary=find_web_binary(), env_name="DEV", instance="function-tokens")
    with server as origin, sync_playwright() as p:
        browser = p.chromium.launch()
        options = {"ignore_https_errors": True, "timezone_id": "Asia/Bangkok"}
        page = browser.new_context(viewport=DESKTOP, **options).new_page()
        watch(page, "owner", errors)
        login_owner(page, origin)

        run_wizard(page, origin)
        apply_ops(page, "Add functions", [
            upsert(function(FUNCTION, "Say hello")),
            upsert(function(LONG_FUNCTION, "ฟังก์ชันที่มีชื่อยาวมากสำหรับทดสอบการตัดบรรทัดบนหน้าจอโทรศัพท์")),
        ])
        visit(page, origin, "/settings/users", "btn-new-user")
        page.click(tid("btn-new-user"))
        page.fill(tid("user-form-email"), PERSON_EMAIL)
        page.fill(tid("user-form-display-name"), "Test Person")
        page.fill(tid("user-form-password"), PERSON_PASSWORD)
        page.check(tid("user-grant-open-sales"))
        page.check(tid("user-grant-admin-sales"))
        save_user(page)

        create_and_revoke(page, origin, "1440", "Desktop job")
        page.set_viewport_size(PHONE)
        create_and_revoke(page, origin, "390", "Phone job")
        thai(page, origin)

        person = sign_in(browser.new_context(viewport=DESKTOP, **options), origin, errors)
        no_section(person, origin)
        browser.close()

    failures.extend(errors)
    if failures:
        print(f"\n{len(failures)} failure(s):")
        for line in failures:
            print(f"  - {line}")
        sys.exit(1)
    print("PASS: e2e_function_tokens real-server suite passed!")


if __name__ == "__main__":
    main()
