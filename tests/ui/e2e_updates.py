#!/usr/bin/env python3
"""
Playwright E2E for the Updates page (1.2.0, web/settings/updates.js) with a mocked /api/updates.

No runner is needed: every /api/updates call is answered by this script, and the
page is served from web/ by the static handler of e2e_ai_chat.py.

Scenarios: not checked yet, newer version, a running job followed to the end, a
service restart (503 while it restarts), a failed job with its error code, the
reload button after an update, and a 360 px layout check.

Screenshots go to $FORMALYS_UI_SCREENSHOTS (default /tmp/formalys-1.2-test/shots).
"""

import json
import os
import re
import sys
import threading
import urllib.parse
from pathlib import Path

from playwright.sync_api import sync_playwright

sys.path.insert(0, str(Path(__file__).resolve().parent))
from e2e_ai_chat import (  # noqa: E402  (shared static server and shell mocks)
    DESKTOP,
    NARROW,
    QuietServer,
    StaticUiHandler,
    WEB_DIR,
    check,
    failures,
    console_errors,
    has_horizontal_overflow,
    install_mock_routes,
    make_mock_state,
    step,
    tid,
)

SCREENSHOT_DIR = Path(os.environ.get("FORMALYS_UI_SCREENSHOTS", "/tmp/formalys-1.2-test/shots"))
JOB_ID = "1700000000-0123456789abcdef0123456789abcdef"
EN_STRINGS = {}


def load_en_strings():
    """Reads the English messages so that checks compare with the text the user sees."""
    text = (WEB_DIR / "core/locales/en.js").read_text(encoding="utf-8")
    for key, value in re.findall(r"'(ui\.settings\.updates\.[\w.]+)':\s*'((?:[^'\\]|\\.)*)'", text):
        EN_STRINGS[key] = value.replace("\\'", "'")


class UpdatesMock:
    """Answers /api/updates from a script: a status, then a list of answers for each job poll."""

    def __init__(self):
        self.status = {"current": "1.2.0", "latest": None, "staged": [], "job": None, "previous": None}
        self.polls = []
        self.poll_count = 0

    def install(self, page):
        def handle(route):
            url = urllib.parse.urlparse(route.request.url)
            if url.path != "/api/updates":
                return route.continue_()
            query = urllib.parse.parse_qs(url.query)
            if "id" in query:
                self.poll_count += 1
                answer = self.polls.pop(0) if self.polls else {"job": {"id": JOB_ID, "state": "succeeded", "phase": "done", "op": "check", "error": None}}
                if answer == 503:
                    return route.fulfill(status=503, content_type="application/json", body='{"error":"restarting","code":"unavailable"}')
                return route.fulfill(status=200, content_type="application/json", body=json.dumps(answer))
            return route.fulfill(status=200, content_type="application/json", body=json.dumps(self.status))

        page.route(re.compile(r".*/api/updates(\?.*)?$"), handle)


def open_updates(page, origin):
    page.goto(f"{origin}/settings/updates", wait_until="networkidle")
    page.wait_for_selector(tid("btn-updates-check"), timeout=15000)


def status_text(page):
    return page.locator(tid("updates-status")).inner_text()


def scenario_not_checked(page, origin, mock):
    step("U1. Not checked yet (1440, en)")
    mock.status = {"current": "1.2.0", "latest": None, "staged": [], "job": None, "previous": None}
    open_updates(page, origin)
    latest = page.locator(tid("updates-latest")).inner_text()
    check(EN_STRINGS["ui.settings.updates.notChecked"] in latest, f"U1: latest row is '{latest}'")
    page.screenshot(path=str(SCREENSHOT_DIR / "updates_not_checked_1440_en.png"), full_page=True)


def scenario_newer(page, origin, mock):
    step("U2. A newer version is listed (360, en)")
    page.set_viewport_size(NARROW)
    mock.status = {"current": "1.2.0", "latest": {"version": "1.3.0"}, "staged": [], "job": None, "previous": None}
    open_updates(page, origin)
    latest = page.locator(tid("updates-latest")).inner_text()
    check(EN_STRINGS["ui.settings.updates.newerAvailable"] in latest, f"U2: no newer badge: '{latest}'")
    check(page.locator(tid("btn-updates-fetch")).count() == 1, "U2: fetch button missing for a newer version")
    check(not has_horizontal_overflow(page), "U2: horizontal overflow at 360 px")
    page.screenshot(path=str(SCREENSHOT_DIR / "updates_newer_360_en.png"), full_page=True)
    page.set_viewport_size(DESKTOP)


def scenario_running_then_done(page, origin, mock):
    step("U3. A running check is followed to the end (phase text, then success)")
    mock.status = {"current": "1.2.0", "latest": None, "staged": [], "job": {"id": JOB_ID, "op": "check", "state": "running", "phase": "downloading", "error": None}, "previous": None}
    mock.polls = [
        {"job": {"id": JOB_ID, "op": "check", "state": "running", "phase": "verifying", "error": None}},
        {"job": {"id": JOB_ID, "op": "check", "state": "succeeded", "phase": "done", "error": None}},
    ]
    open_updates(page, origin)
    page.wait_for_function(
        f"() => document.querySelector('[data-testid=\"btn-updates-check\"]') && document.body.innerText.includes({json.dumps(EN_STRINGS['ui.settings.updates.finished'])})",
        timeout=20000,
    )
    check(mock.poll_count >= 2, f"U3: the page did not follow the job ({mock.poll_count} polls)")


def scenario_restart(page, origin, mock):
    step("U4. The service restarts while a job runs (503 answers, then the job ends)")
    mock.status = {"current": "1.2.0", "latest": None, "staged": [], "job": {"id": JOB_ID, "op": "apply", "state": "running", "phase": "restoring", "error": None}, "previous": None}
    mock.polls = [503, 503, {"current": "1.3.0", "job": {"id": JOB_ID, "op": "apply", "state": "succeeded", "phase": "done", "error": None}}]
    open_updates(page, origin)
    page.wait_for_selector(tid("btn-updates-reload"), timeout=20000)
    check(page.locator(tid("btn-updates-reload")).is_visible(), "U4: reload button not shown after a restart")
    check(mock.poll_count >= 3, f"U4: polls during restart were {mock.poll_count}")
    page.screenshot(path=str(SCREENSHOT_DIR / "updates_restart_reload_1440_en.png"), full_page=True)
    page.click(tid("btn-updates-reload"))
    page.wait_for_load_state("networkidle")
    check(page.locator(tid("btn-updates-check")).count() == 1, "U6: page did not load again after reload")


def scenario_failure(page, origin, mock):
    step("U5. A failed job shows the error message and its code")
    mock.status = {"current": "1.2.0", "latest": None, "staged": [], "job": {"id": JOB_ID, "op": "fetch", "state": "failed", "phase": "downloading", "error": "network"}, "previous": None}
    mock.polls = []
    open_updates(page, origin)
    page.wait_for_selector(tid("btn-updates-check"))
    body = page.locator("body").inner_text()
    check(EN_STRINGS["ui.settings.updates.err.network"] in body, "U5: failure text for 'network' missing")
    check("network" in body, "U5: error code not shown")
    page.screenshot(path=str(SCREENSHOT_DIR / "updates_failure_1440_en.png"), full_page=True)


def scenario_certificates(page, origin, mock):
    step("U7. Missing certificates show the fix for Compose (360, en) and for Home")
    page.set_viewport_size(NARROW)
    job = {"id": JOB_ID, "op": "check", "state": "failed", "phase": "done", "error": "certificates"}
    mock.status = {"current": "1.2.1", "latest": None, "staged": [], "job": job, "previous": None, "compose": True}
    mock.polls = []
    open_updates(page, origin)
    text = page.locator(tid("updates-certificate-help")).inner_text()
    check("formalys:v1.2.1" in text and "docker compose pull formalys" in text, f"U7: Compose commands missing: '{text}'")
    check(not has_horizontal_overflow(page), "U7: horizontal overflow at 360 px")
    page.screenshot(path=str(SCREENSHOT_DIR / "updates_certificates_360_en.png"), full_page=True)
    page.set_viewport_size(DESKTOP)
    page.screenshot(path=str(SCREENSHOT_DIR / "updates_certificates_1440_en.png"), full_page=True)
    mock.status = {**mock.status, "compose": False}
    open_updates(page, origin)
    text = page.locator(tid("updates-certificate-help")).inner_text()
    check("ca-certificates" in text and "docker" not in text, f"U7: Home help is wrong: '{text}'")


def scenario_delete(page, origin, mock):
    step("U8. A staged release is deleted after a confirmation that names it (1440 and 360, en)")
    staged = [
        {"version": "1.4.0", "source": "signed", "eligible": True, "removable": True},
        {"version": "1.3.0", "source": "bundled", "eligible": True, "removable": False},
        {"version": "1.1.0", "source": "signed", "eligible": False, "removable": True},
    ]
    base = {"current": "1.2.0", "latest": None, "staged": staged, "job": None, "previous": None}

    # A runner without the feature: nothing is offered, and an old release stays unselectable.
    mock.status = {**base, "features": ["restore"]}
    mock.polls = []
    open_updates(page, origin)
    check(page.locator(tid("btn-updates-delete")).count() == 0, "U8: delete offered by an old runner")
    check(page.locator(f"{tid('updates-staged-select')} option[value='1.1.0']").is_disabled(), "U8: 1.1.0 selectable")

    mock.status = {**base, "features": ["restore", "delete_staged"]}
    open_updates(page, origin)
    select = page.locator(tid("updates-staged-select"))
    delete = page.locator(tid("btn-updates-delete"))
    apply = page.locator(tid("btn-updates-apply"))
    check(select.input_value() == "1.4.0" and delete.is_visible() and apply.is_enabled(), "U8: wrong first state")
    select.select_option("1.3.0")
    check(delete.is_hidden() and apply.is_enabled(), "U8: delete offered for a release that is needed")
    select.select_option("1.1.0")
    check(delete.is_visible() and apply.is_disabled(), "U8: an old release must be deletable, not installable")

    sent = []

    def on_delete(route):
        sent.append((route.request.post_data_json, route.request.headers.get("x-formalys-update-id")))
        mock.status = {**mock.status, "staged": staged[:2]}
        mock.polls = [{**mock.status, "job": {"id": JOB_ID, "op": "delete", "state": "succeeded", "phase": "done", "error": None}}]
        route.fulfill(status=202, content_type="application/json", body=json.dumps({"id": JOB_ID, "op": "delete", "state": "queued"}))

    page.route(re.compile(r".*/api/updates/delete$"), on_delete)
    delete.click()
    page.wait_for_selector(tid("modal-confirm"))
    body = page.locator("body").inner_text()
    check(EN_STRINGS["ui.settings.updates.deleteConfirm"].replace("{version}", "1.1.0") in body, "U8: confirmation does not name the version")
    check("btn-danger" in page.locator(tid("modal-confirm")).get_attribute("class"), "U8: confirm is not in the danger style")
    page.screenshot(path=str(SCREENSHOT_DIR / "updates_delete_confirm_1440_en.png"), full_page=True)
    page.click(tid("modal-confirm"))
    page.wait_for_function(
        f"() => document.body.innerText.includes({json.dumps(EN_STRINGS['ui.settings.updates.finished'])})",
        timeout=20000,
    )
    check(len(sent) == 1 and sent[0][0] == {"version": "1.1.0", "if_current": "1.2.0", "confirm": True}, f"U8: sent {sent}")
    check(bool(sent and sent[0][1]), "U8: the request id header is missing")
    check(page.locator(f"{tid('updates-staged-select')} option[value='1.1.0']").count() == 0, "U8: the deleted release is still listed")
    page.set_viewport_size(NARROW)
    check(not has_horizontal_overflow(page), "U8: horizontal overflow at 360 px")
    page.screenshot(path=str(SCREENSHOT_DIR / "updates_delete_360_en.png"), full_page=True)
    page.set_viewport_size(DESKTOP)


def run():
    load_en_strings()
    check(len(EN_STRINGS) >= 20, f"could not read the English update strings ({len(EN_STRINGS)})")
    SCREENSHOT_DIR.mkdir(parents=True, exist_ok=True)
    server = QuietServer(("127.0.0.1", 0), StaticUiHandler)
    origin = f"http://127.0.0.1:{server.server_address[1]}"
    threading.Thread(target=server.serve_forever, daemon=True).start()
    state = make_mock_state()
    try:
        with sync_playwright() as p:
            browser = p.chromium.launch(headless=True)
            ctx = browser.new_context(viewport=DESKTOP, color_scheme="light")
            page = ctx.new_page()
            page.on("pageerror", lambda err: console_errors.append(f"pageerror: {err}"))
            install_mock_routes(page, state)
            mock = UpdatesMock()
            mock.install(page)
            scenario_not_checked(page, origin, mock)
            scenario_newer(page, origin, mock)
            scenario_running_then_done(page, origin, mock)
            scenario_restart(page, origin, mock)
            scenario_failure(page, origin, mock)
            scenario_certificates(page, origin, mock)
            scenario_delete(page, origin, mock)
            browser.close()
    finally:
        server.shutdown()


if __name__ == "__main__":
    run()
    if console_errors:
        print("CONSOLE ERRORS:", flush=True)
        for e in console_errors:
            print(f"  - {e}", flush=True)
        failures.append(f"{len(console_errors)} console/page errors")
    if failures:
        print(f"FAILED ({len(failures)}):", flush=True)
        for f in failures:
            print(f"  - {f}", flush=True)
        sys.exit(1)
    print(f"PASS: e2e_updates.py succeeded. Screenshots in {SCREENSHOT_DIR}", flush=True)
