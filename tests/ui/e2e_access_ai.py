#!/usr/bin/env python3
"""
Real-server Playwright E2E suite for Formalys 1.1.0: app roles and AI tools.

Runs the real `formalys-web instance serve` binary against SQLite, without mocks:
  a. The wizard creates an app with its starter privilege and role; the app works.
  b. Open + Customize without a role: the app is listed, its page explains why it is empty.
  c. The user editor warns; App Admin gives full use of the app, also of screens added later.
  d. The starter role reads, creates and updates, but does not delete.
  e. AI token: fresh sign-in, shown once, listed; /mcp over HTTP; refused on the browser API.
  f. Proposal inbox: approve, reject, delete, function code (Master Admin only), revoke.
  g. Deleting and recreating the app gives nobody the old access.
  h. 360 px, Thai and a dark colour scheme on the new screens (screenshots).

One step is not driven through the product: to reach the fresh sign-in prompt without
waiting five minutes, the test ages the owner's session in its own temporary database.

Screenshots go to $FORMALYS_UI_SCREENSHOTS.
"""

import json
import os
import sqlite3
import ssl
import sys
import time
import urllib.error
import urllib.request
from pathlib import Path

from playwright.sync_api import sync_playwright

sys.path.insert(0, str(Path(__file__).resolve().parent))
from real_server import OWNER_PASSWORD, RealFormalysServer, find_web_binary, login_owner

SCREENSHOT_DIR = Path(
    os.environ.get("FORMALYS_UI_SCREENSHOTS", "/tmp/formalys-access-ai-screenshots")
)
DESKTOP = {"width": 1280, "height": 800}
NARROW = {"width": 360, "height": 740}
PERSON_EMAIL = "person@example.test"
PERSON_PASSWORD = "PersonPassphrase123!"
BASE = {"app": "sales", "model": "core", "layer": "DEV"}
ORDER_URL = "/app/sales/form/SALES_OrderForm"
NOTE_URL = "/app/sales/form/SALES_NoteForm"
# Records answer "not found" for a refusal, so that hidden names are not confirmed.
REFUSED = (403, 404)

failures: list[str] = []


def tid(name):
    return f'[data-testid="{name}"]'


def check(condition, message):
    """Record a failed expectation and keep going, so one bug does not hide the rest."""
    if not condition:
        failures.append(message)
        print(f"FAIL: {message}", flush=True)


def step(message):
    print(f"-- {message}", flush=True)


def api(page, method, path, body=None):
    return page.evaluate(
        """async ({method, path, body}) => {
            const opts = { method, credentials: 'same-origin', headers: {} };
            if (body !== null) {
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


def bearer(origin, method, path, token, body=None):
    """A plain HTTPS client with a bearer token and no cookie or Origin, like an AI tool."""
    headers = {"Accept": "application/json, text/event-stream"}
    if token:
        headers["Authorization"] = f"Bearer {token}"
    data = None
    if body is not None:
        headers["Content-Type"] = "application/json"
        data = json.dumps(body).encode()
    request = urllib.request.Request(f"{origin}{path}", data=data, headers=headers, method=method)
    context = ssl._create_unverified_context()
    try:
        with urllib.request.urlopen(request, context=context, timeout=15) as res:
            status, raw = res.status, res.read()
    except urllib.error.HTTPError as err:
        status, raw = err.code, err.read()
    try:
        return status, json.loads(raw)
    except ValueError:
        return status, raw.decode(errors="replace")


class Mcp:
    def __init__(self, origin, token):
        self.origin, self.token, self.seq = origin, token, 0

    def call(self, method, params=None):
        self.seq += 1
        message = {"jsonrpc": "2.0", "id": self.seq, "method": method, "params": params or {}}
        return bearer(self.origin, "POST", "/mcp", self.token, message)

    def tool(self, name, arguments=None):
        status, body = self.call("tools/call", {"name": name, "arguments": arguments or {}})
        assert status == 200 and "result" in body, f"tool {name}: {status} {body}"
        return body["result"]

    def propose(self, description, artifacts):
        revision = self.tool("list_artifacts", {"limit": 500})["structuredContent"]["revision"]
        change_set = {
            "version": 1,
            "baseRevision": revision,
            "description": description,
            "operations": [upsert(a) for a in artifacts],
        }
        result = self.tool("propose_change_set", {"changeSet": change_set})
        assert not result["isError"], f"propose '{description}': {result}"
        return result["structuredContent"]["id"]


def upsert(artifact):
    return {"op": "upsert", "kind": artifact["kind"], "name": artifact["name"], "artifact": artifact}


def apply_ops(page, description, operations):
    """The owner applies a change set through the real designer pipeline."""
    snapshot = api(page, "GET", "/api/designer/snapshot")
    assert snapshot["status"] == 200, snapshot["text"]
    preview = api(page, "POST", "/api/designer/change-sets/validate", {
        "version": 1,
        "baseRevision": snapshot["json"]["revision"],
        "source": "designer",
        "description": description,
        "operations": operations,
    })
    assert preview["status"] == 200 and preview["json"].get("valid") is not False, preview["text"]
    applied = api(page, "POST", "/api/designer/change-sets/apply", {
        "previewId": preview["json"]["previewId"],
        "confirmation": True,
        "confirmHighRisk": True,
    })
    assert applied["status"] == 200, applied["text"]


def artifact(page, kind, name):
    snapshot = api(page, "GET", "/api/designer/snapshot")["json"]
    return next(
        (a for a in snapshot["artifacts"] if a.get("kind") == kind and a.get("name") == name), None
    )


def confirm_change_modal(page):
    page.wait_for_selector(tid("change-review-modal"))
    page.wait_for_selector(f'{tid("changeset-diff-table")}, {tid("changeset-errors-list")}')
    errors = page.locator(tid("changeset-errors-list"))
    assert errors.count() == 0, f"validation errors: {errors.text_content()}"
    risk = page.locator(tid("confirm-high-risk"))
    if risk.count():
        risk.check()
    page.wait_for_function(
        "() => !document.querySelector('[data-testid=\"btn-confirm-apply\"]')?.disabled"
    )
    page.click(tid("btn-confirm-apply"))
    page.wait_for_selector(tid("change-review-modal"), state="detached")


def shot(page, name):
    page.wait_for_timeout(150)
    page.screenshot(path=str(SCREENSHOT_DIR / f"{name}.png"), full_page=False)


def check_fits(page, label):
    """No sideways page scroll, and no open dialog wider than the screen."""
    page_width, view_width = page.evaluate(
        "[document.documentElement.scrollWidth, document.documentElement.clientWidth]"
    )
    check(page_width <= view_width + 1, f"{label}: page scrolls sideways {page_width}>{view_width}")
    for selector in (".modal-card:not([hidden])", ".modal-body"):
        for box in page.eval_on_selector_all(
            selector, "nodes => nodes.map(n => [n.scrollWidth, n.clientWidth])"
        ):
            check(box[0] <= box[1] + 1, f"{label}: {selector} scrolls sideways {box[0]}>{box[1]}")


def user_row(page, origin, email):
    page.goto(f"{origin}/settings/users", wait_until="networkidle")
    page.wait_for_selector(tid("users-table"))
    return page.locator(f'{tid("users-table")} tbody tr', has_text=email)


def open_user_editor(page, origin, email):
    user_row(page, origin, email).get_by_role("button", name="Edit", exact=True).click()
    page.wait_for_selector(tid("user-form-save"))


def save_user(page):
    page.click(tid("user-form-save"))
    page.wait_for_selector(tid("user-form-save"), state="detached")


def pick_role(page, role):
    page.fill(tid("user-role-search"), role)
    page.click(tid(f"user-role-option-{role}"))
    page.wait_for_selector(tid(f"user-role-chip-{role}"))
    page.press(tid("user-role-search"), "Escape")


def remove_role(page, role):
    page.click(tid(f"user-role-remove-{role}"))
    page.wait_for_selector(tid(f"user-role-chip-{role}"), state="detached")


def account(page, email):
    users = api(page, "GET", "/api/system/security/users")["json"]["data"]
    return next(u for u in users if u.get("email") == email)


def sign_in(context, origin, errors):
    page = context.new_page()
    watch(page, "person", errors)
    page.goto(f"{origin}/login")
    page.get_by_test_id("login-email").fill(PERSON_EMAIL)
    page.get_by_test_id("login-password").fill(PERSON_PASSWORD)
    page.get_by_test_id("login-submit").click()
    page.get_by_test_id("view-home").wait_for(timeout=10000)
    return page


def watch(page, who, errors):
    page.on("pageerror", lambda err: errors.append(f"{who} pageerror: {err}"))

    def on_console(msg):
        if msg.type == "error" and not msg.text.startswith("Failed to load resource"):
            errors.append(f"{who} console.error: {msg.text}")

    page.on("console", on_console)


def visit(page, origin, path, testid):
    page.goto(f"{origin}{path}", wait_until="networkidle")
    page.wait_for_selector(tid(testid))


def create_record(page, origin, form_url, value):
    visit(page, origin, f"{form_url}/new", "view-work-form")
    page.fill(tid("field-input-name"), value)
    page.click(tid("btn-save-record"))
    page.wait_for_function("() => !window.location.pathname.endsWith('/new')", timeout=10000)
    return page.url.rstrip("/").split("/")[-1]


def read_and_update(page, origin, table, form_url, record_id, value):
    visit(page, origin, form_url, "view-work-list")
    page.wait_for_selector(tid(f"list-row-{record_id}"))
    visit(page, origin, f"{form_url}/{record_id}", "view-work-form")
    page.fill(tid("field-input-name"), value)
    with page.expect_response(lambda r: r.request.method in ("PATCH", "PUT")) as info:
        page.click(tid("btn-save-record"))
    check(info.value.status == 200, f"update of {table} #{record_id} answered {info.value.status}")
    stored = api(page, "GET", f"/api/data/{table}/{record_id}")["json"]
    check(stored.get("name") == value, f"update of {table} #{record_id} not stored: {stored}")


def delete_record(page, origin, table, form_url, record_id):
    visit(page, origin, f"{form_url}/{record_id}", "view-work-form")
    page.click(tid("btn-delete-record"))
    page.wait_for_selector(tid("delete-confirm-dialog"))
    page.click(tid("confirm-delete-btn"))
    page.wait_for_function(f"() => window.location.pathname === '{form_url}'", timeout=10000)
    gone = api(page, "GET", f"/api/data/{table}/{record_id}")["status"]
    check(gone == 404, f"deleted record {table} #{record_id} still answers {gone}")


def run_wizard(page, origin):
    visit(page, origin, "/designer/wizard", "designer-wizard")
    fill_wizard_to_last_step(page)
    page.click(tid("wizard-review"))
    confirm_change_modal(page)
    page.wait_for_selector(tid("tree-app-sales"))


def fill_wizard_to_last_step(page):
    page.wait_for_selector(tid("designer-wizard"))
    page.fill(tid("wizard-app-label"), "Sales")
    page.fill(tid("wizard-app-name"), "sales")
    page.click(tid("wizard-next"))
    page.fill(tid("wizard-model-label"), "Core")
    page.fill(tid("wizard-model-name"), "core")
    page.select_option(tid("wizard-model-layer"), "DEV")
    page.click(tid("wizard-next"))
    page.fill(tid("wizard-entity-label"), "Orders")
    page.fill(tid("wizard-entity-name"), "Order")
    page.click(tid("wizard-next"))
    page.click(tid("wizard-next"))
    page.fill(tid("wizard-page-label"), "Order Entry")
    page.click(tid("wizard-next"))
    page.fill(tid("wizard-nav-label"), "Orders")


def test_wizard(page, origin):
    step("a. wizard, starter privilege and role")
    visit(page, origin, "/designer", "overview-launch-wizard")
    page.click(tid("overview-launch-wizard"))
    fill_wizard_to_last_step(page)
    preview = page.text_content(tid("wizard-starter-access-preview"))
    check("SALES_OrderUse" in preview and "SALES_User" in preview, f"a: final step: {preview}")
    shot(page, "wizard-final-en-desktop")
    page.click(tid("wizard-review"))
    confirm_change_modal(page)
    page.wait_for_selector(tid("tree-app-sales"))

    privilege = artifact(page, "privilege", "SALES_OrderUse")
    role = artifact(page, "role", "SALES_User")
    check(privilege is not None, "a: starter privilege missing after apply")
    check(role is not None, "a: starter role missing after apply")
    if privilege:
        permission = privilege["tablePermissions"][0]
        check(
            (permission["read"], permission["create"], permission["update"], permission["delete"])
            == (True, True, True, False),
            f"a: starter privilege rights: {permission}",
        )
        check(privilege.get("forms") == ["SALES_OrderForm"], f"a: privilege forms: {privilege}")
    if role:
        check(role.get("label") == "Sales User", f"a: role label: {role.get('label')}")
        check(role.get("privileges") == ["SALES_OrderUse"], f"a: role privileges: {role}")
    holders = [u for u in api(page, "GET", "/api/system/security/users")["json"]["data"]
               if "SALES_User" in u.get("roles", [])]
    check(not holders, f"a: starter role was given automatically: {holders}")
    record_id = create_record(page, origin, ORDER_URL, "Owner order")
    read_and_update(page, origin, "SALES_Order", ORDER_URL, record_id, "Owner order 2")


def test_no_role(page, person_context, origin, errors):
    step("b. Open + Customize without a role")
    visit(page, origin, "/settings/users", "btn-new-user")
    page.click(tid("btn-new-user"))
    page.fill(tid("user-form-email"), PERSON_EMAIL)
    page.fill(tid("user-form-display-name"), "Test Person")
    page.fill(tid("user-form-password"), PERSON_PASSWORD)
    warnings = page.locator(tid("user-open-no-role-warnings"))
    check(warnings.inner_text().strip() == "", "c: warning shown before any grant")
    page.check(tid("user-grant-open-sales"))
    page.check(tid("user-grant-customize-sales"))
    check("Sales" in warnings.inner_text(), f"c: no warning for Open without role")
    check(page.locator(tid("user-form-save")).is_enabled(), "c: the warning blocks saving")
    page.click(tid("user-role-search"))
    labels = page.locator(f'{tid("user-role-listbox")} .role-label').all_inner_texts()
    check("Sales User" in labels, f"c: the roles to choose from: {labels}")
    check("Sales Admin" not in labels, f"c: App Admin listed twice: {labels}")
    # The list stays open here: saving below takes one click all the same.
    shot(page, "user-editor-warning-en-desktop")
    save_user(page)

    person = sign_in(person_context, origin, errors)
    person.wait_for_selector(tid("app-card-sales"))
    person.click(tid("app-switcher"))
    check(
        person.locator(tid("app-switcher-option-sales")).is_visible(),
        "b: app missing from the switcher",
    )
    person.keyboard.press("Escape")
    shot(person, "home-no-role-en-desktop")
    visit(person, origin, "/app/sales", "view-work-app")
    check(
        person.locator(tid("work-app-no-role-screen")).count() == 1,
        "b: no explanation of the missing role",
    )
    body = person.inner_text("body")
    check("SALES_" not in body, f"b: technical name on the page: {body}")
    check("Order" not in body, f"b: table or form label on the page: {body}")
    shot(person, "app-no-role-en-desktop")
    metadata = api(person, "GET", "/api/metadata")["text"]
    check("SALES_" not in metadata and "Order" not in metadata, f"b: metadata leaks: {metadata}")
    status = api(person, "GET", "/api/data/SALES_Order")["status"]
    check(status in REFUSED, f"b: data answers {status} without a role")
    return person


def test_app_admin(page, person, origin):
    step("c. App Admin")
    open_user_editor(page, origin, PERSON_EMAIL)
    page.check(tid("user-grant-admin-sales"))
    check(
        page.locator(tid("user-grant-open-sales")).is_disabled()
        and page.locator(tid("user-grant-open-sales")).is_checked(),
        "c: Open not shown as included",
    )
    check(
        page.locator(tid("user-open-no-role-warnings")).inner_text().strip() == "",
        "c: warning stays after App Admin is ticked",
    )
    shot(page, "user-editor-app-admin-en-desktop")
    save_user(page)
    roles = account(page, PERSON_EMAIL)["roles"]
    check(roles == ["sales:admin"], f"c: stored roles {roles}")

    visit(person, origin, "/app/sales", "view-work-app")
    check(person.locator(tid("work-menu-item-nav-main")).count() == 1, "c: menu item missing")
    record_id = create_record(person, origin, ORDER_URL, "Admin order")
    read_and_update(person, origin, "SALES_Order", ORDER_URL, record_id, "Admin order 2")
    delete_record(person, origin, "SALES_Order", ORDER_URL, record_id)

    menu = artifact(page, "menu", "SALES_MainMenu")
    menu["items"].append({
        "id": "nav-note", "label": "Notes", "visible": True,
        "target": {"type": "form", "name": "SALES_NoteForm"},
    })
    apply_ops(page, "Add notes", [upsert(a) for a in (
        {"kind": "table", "name": "SALES_Note", **BASE, "label": "Notes", "titleField": "name",
         "fields": [{"name": "name", "type": "string", "label": "Name"}]},
        {"kind": "form", "name": "SALES_NoteForm", **BASE, "label": "Note", "table": "SALES_Note",
         "listFields": ["name"],
         "groups": [{"id": "grp", "label": "Details", "fields": ["name"]}]},
        menu,
    )])
    visit(person, origin, "/app/sales", "view-work-app")
    check(person.locator(tid("work-menu-item-nav-note")).count() == 1, "c: new menu item missing")
    note_id = create_record(person, origin, NOTE_URL, "Note one")
    read_and_update(person, origin, "SALES_Note", NOTE_URL, note_id, "Note two")
    delete_record(person, origin, "SALES_Note", NOTE_URL, note_id)

    open_user_editor(page, origin, PERSON_EMAIL)
    page.uncheck(tid("user-grant-admin-sales"))
    save_user(page)
    check(account(page, PERSON_EMAIL)["roles"] == [], "c: role not removed")
    visit(person, origin, "/app/sales", "view-work-app")
    check(person.locator(tid("work-app-no-role-screen")).count() == 1, "c: access did not end")
    for table in ("SALES_Order", "SALES_Note"):
        status = api(person, "GET", f"/api/data/{table}")["status"]
        check(status in REFUSED, f"c: {table} still answers {status} after App Admin was removed")
    visit(person, origin, ORDER_URL, "work-state-no-permission")


def test_starter_role(page, person, origin):
    step("d. starter role")
    open_user_editor(page, origin, PERSON_EMAIL)
    # Taking App Admin away also took the right to change the app; give it again.
    check(not page.is_checked(tid("user-grant-customize-sales")), "d: Customize outlived App Admin")
    page.check(tid("user-grant-customize-sales"))
    pick_role(page, "SALES_User")
    check(
        page.locator(tid("user-open-no-role-warnings")).inner_text().strip() == "",
        "d: warning although the person has a role of the app",
    )
    save_user(page)
    visit(person, origin, "/app/sales", "view-work-app")
    check(person.locator(tid("work-menu-item-nav-main")).count() == 1, "d: menu item missing")
    check(
        person.locator(tid("work-menu-item-nav-note")).count() == 0,
        "d: starter role shows a screen it was never given",
    )
    record_id = create_record(person, origin, ORDER_URL, "User order")
    read_and_update(person, origin, "SALES_Order", ORDER_URL, record_id, "User order 2")
    visit(person, origin, f"{ORDER_URL}/{record_id}", "view-work-form")
    check(
        person.locator(tid("btn-delete-record")).count() == 0,
        "d: Delete is offered without the delete right",
    )
    shot(person, "starter-no-delete-en-desktop")
    status = api(person, "DELETE", f"/api/data/SALES_Order/{record_id}")["status"]
    check(status in REFUSED, f"d: delete answered {status}")
    kept = api(person, "GET", f"/api/data/SALES_Order/{record_id}")["status"]
    check(kept == 200, f"d: the record is gone after a refused delete ({kept})")


def age_owner_session(server):
    """Test-only: make every session older than the five minute fresh sign-in window."""
    db = sqlite3.connect(server.tmp / "state" / "web.db", timeout=10)
    with db:
        db.execute("UPDATE FW_Session SET signed_in_at = ?", (int(time.time()) - 3600,))
    db.close()


def create_token_ui(page, name):
    page.click(tid("btn-create-ai-token"))
    page.fill(tid("ai-token-name"), name)
    if not page.is_checked(tid("ai-token-app-sales")):
        page.check(tid("ai-token-app-sales"))
    page.click(tid("ai-token-submit"))


def test_ai_token(page, server, origin):
    step("e. AI token and MCP")
    visit(page, origin, "/", "view-home")
    page.click(tid("account-menu-trigger"))
    page.click(tid("account-menu-ai-tools"))
    page.wait_for_selector(tid("ai-tokens-empty"))
    age_owner_session(server)
    create_token_ui(page, "Claude Code")
    page.wait_for_selector(tid("reauth-password"))
    shot(page, "ai-reauth-en-desktop")
    page.fill(tid("reauth-password"), OWNER_PASSWORD)
    page.click(tid("reauth-submit"))
    page.wait_for_selector(tid("ai-token-once-value"))
    token = page.input_value(tid("ai-token-once-value"))
    check(token.startswith("fmly_ai_") and len(token) >= 51, "e: unexpected token shape")
    check(page.input_value(tid("ai-token-mcp-url")) == f"{origin}/mcp", "e: wrong MCP address")
    page.context.grant_permissions(["clipboard-read", "clipboard-write"], origin=origin)
    page.click(tid("ai-token-copy-btn"))
    page.wait_for_timeout(200)
    check(page.evaluate("navigator.clipboard.readText()") == token, "e: copy did not copy token")
    check(page.input_value(tid("ai-token-once-value")) == token, "e: copying closed the dialog")
    check(page.inner_text(tid("ai-token-copy-status")) != "", "e: copying gave no message")
    shot(page, "ai-token-once-en-desktop")
    page.click(tid("ai-token-once-done"))
    page.wait_for_selector(tid("ai-token-once-value"), state="detached")
    listed = api(page, "GET", "/api/system/ai-tokens")
    check(token not in listed["text"], "e: the list returns the token text")
    token_id = listed["json"]["data"][0]["id"]
    page.reload(wait_until="networkidle")
    page.wait_for_selector(tid(f"ai-token-row-{token_id}"))
    row = page.inner_text(tid(f"ai-token-row-{token_id}"))
    check("Claude Code" in row and "sales" in row and "Active" in row, f"e: token row: {row}")
    check(token not in page.content(), "e: token still in the page after reload")
    stored = page.evaluate("JSON.stringify([{...localStorage}, {...sessionStorage}])")
    check(token not in stored, "e: token kept in browser storage")
    shot(page, "ai-tools-list-en-desktop")

    mcp = Mcp(origin, token)
    status, body = mcp.call("initialize", {
        "protocolVersion": "2025-06-18", "capabilities": {},
        "clientInfo": {"name": "e2e", "version": "1"},
    })
    check(status == 200 and body["result"]["protocolVersion"] == "2025-06-18",
          f"e: initialize {status} {body}")
    status, body = mcp.call("tools/list")
    names = {t["name"] for t in body["result"]["tools"]}
    check(names == {"get_capabilities", "get_artifact_schema", "get_change_set_schema",
                    "list_artifacts", "validate_change_set", "propose_change_set",
                    "get_proposal_status"}, f"e: tools {names}")
    listing = mcp.tool("list_artifacts", {"limit": 500})
    found = {a["name"] for a in listing["structuredContent"]["artifacts"]}
    check("SALES_Order" in found and listing["isError"] is False, f"e: list_artifacts {found}")
    check("Owner order" not in json.dumps(listing), "e: list_artifacts returns business data")
    for path in ("/api/me", "/api/metadata", "/api/data/SALES_Order", "/api/system/ai-tokens",
                 "/api/designer/snapshot", "/api/designer/ai-proposals"):
        status, _ = bearer(origin, "GET", path, token)
        check(status == 401, f"e: the token on {path} answered {status}")
    cookie = api(page, "POST", "/mcp", {"jsonrpc": "2.0", "id": 1, "method": "ping"})
    check(cookie["status"] == 401, f"e: a session cookie on /mcp answered {cookie['status']}")
    return mcp, token_id


def enum_artifact(name, label):
    return {"kind": "enum", "name": name, **BASE, "label": label,
            "values": [{"name": "First", "value": 1, "label": "First"}]}


def function_artifact(code):
    return {"kind": "function", "name": "SALES_Fn", **BASE, "label": "Helper", "code": code}


def select_proposal(page, origin, proposal_id):
    visit(page, origin, "/designer/ai-proposals", f"ai-proposal-row-{proposal_id}")
    page.locator(f'{tid(f"ai-proposal-row-{proposal_id}")} button').click()
    page.wait_for_selector(tid(f"ai-proposal-detail-{proposal_id}"))
    return page.locator(tid(f"ai-proposal-detail-{proposal_id}"))


def approve_selected(page, origin, proposal_id):
    detail = select_proposal(page, origin, proposal_id)
    approve = page.locator(tid("ai-proposal-approve-btn"))
    check(approve.is_disabled(), "f: approve enabled before confirmation")
    page.check(tid("ai-proposal-confirm-check"))
    high = page.locator(tid("ai-proposal-high-risk-check"))
    if high.count():
        check(approve.is_disabled(), "f: approve enabled without the high-risk confirmation")
        high.check()
    with page.expect_response(lambda r: r.url.endswith(f"/{proposal_id}/approve")) as info:
        approve.click()
    check(info.value.status == 200, f"f: approve answered {info.value.status} {info.value.text()}")
    page.wait_for_load_state("networkidle")
    return detail


def test_proposals(page, person, origin, mcp):
    step("f. proposal inbox")
    markup = 'Add priority <img src=x onerror="window.__ai=1">'
    first = mcp.propose(markup, [enum_artifact("SALES_Priority", "Priority")])
    check(artifact(page, "enum", "SALES_Priority") is None, "f: a proposal changed the app")
    detail = select_proposal(page, origin, first)
    check("SALES_Priority" in page.inner_text(tid("ai-proposal-diff-table")), "f: diff empty")
    check(markup in detail.inner_text(), "f: description not shown as plain text")
    check(page.evaluate("window.__ai === undefined"), "f: AI text was run as markup")
    shot(page, "proposal-pending-en-desktop")
    approve_selected(page, origin, first)
    check(artifact(page, "enum", "SALES_Priority") is not None, "f: approved change is not live")
    status = mcp.tool("get_proposal_status", {"id": first})["structuredContent"]
    check(status.get("status") == "approved", f"f: status after approve {status}")

    second = mcp.propose("Reject me", [enum_artifact("SALES_Rejected", "Rejected")])
    select_proposal(page, origin, second)
    page.click(tid("ai-proposal-reject-btn"))
    page.click(tid("modal-confirm"))
    page.wait_for_selector(tid("ai-proposal-delete-btn"))
    check(artifact(page, "enum", "SALES_Rejected") is None, "f: rejected change applied")
    status = mcp.tool("get_proposal_status", {"id": second})["structuredContent"]
    check(status.get("status") == "rejected", f"f: status after reject {status}")
    page.locator(f'{tid(f"ai-proposal-row-{second}")} button').click()
    page.click(tid("ai-proposal-delete-btn"))
    page.click(tid("modal-confirm"))
    page.wait_for_selector(tid(f"ai-proposal-row-{second}"), state="detached")

    apply_ops(page, "Seed function", [upsert(function_artifact("return 1;"))])
    third = mcp.propose("Change helper code", [function_artifact("return 2;")])
    detail = select_proposal(person, origin, third)
    check(person.locator(tid("ai-proposal-approve-btn")).is_disabled(), "f: designer can approve")
    check(person.locator(tid("ai-proposal-confirm-check")).count() == 0,
          "f: designer sees confirmations")
    check("Master Admin" in detail.inner_text(), "f: designer is not told why")
    shot(person, "proposal-code-designer-en-desktop")
    refused = api(person, "POST", f"/api/designer/ai-proposals/{third}/approve",
                  {"confirmation": True, "confirmHighRisk": True})
    check(refused["status"] == 403, f"f: designer approve answered {refused['status']}")

    select_proposal(page, origin, third)
    code = page.inner_text(tid("ai-proposal-code-changes"))
    check("return 1;" in code and "return 2;" in code, f"f: code before/after: {code}")
    page.locator(tid("ai-proposal-code-changes")).scroll_into_view_if_needed()
    shot(page, "proposal-code-owner-en-desktop")
    approve_selected(page, origin, third)
    check(artifact(page, "function", "SALES_Fn")["code"] == "return 2;", "f: code not applied")


def test_revoke(page, origin, mcp, token_id):
    step("f. revoke")
    visit(page, origin, "/account/ai-tools", f"ai-token-row-{token_id}")
    page.click(tid(f"ai-token-revoke-{token_id}"))
    page.click(tid("modal-confirm"))
    page.wait_for_selector(tid(f"ai-token-revoke-{token_id}"), state="detached")
    row = page.inner_text(tid(f"ai-token-row-{token_id}"))
    check("Revoked" in row, f"f: token row after revoke: {row}")
    status, _ = mcp.call("tools/list")
    check(status == 401, f"f: MCP answered {status} after revoke")


def test_looks(page, person, person_context, origin):
    step("h. 360 px, Thai, dark colour scheme")
    token = create_look_token(page, origin)
    mcp = Mcp(origin, token)
    proposal = mcp.propose("Change helper code again", [function_artifact(
        "const longVariableName = 'a long line that should wrap or scroll inside its box';\n"
        "return longVariableName;")])
    for locale in ("th", "en"):
        for who in (page, person):
            assert api(who, "PATCH", "/api/me/locale", {"locale": locale})["status"] == 200
        for who in (page, person):
            who.set_viewport_size(NARROW)
            who.emulate_media(color_scheme="dark" if locale == "th" else "light")
        tag = f"{locale}-360"

        visit(person, origin, "/app/sales", "view-work-app")
        check_fits(person, f"app {tag}")
        shot(person, f"app-{tag}")
        if person.locator(tid("work-app-no-role-screen")).count():
            shot(person, f"app-no-role-{tag}")

        visit(page, origin, "/account/ai-tools", "ai-tokens-table")
        check_fits(page, f"ai tools {tag}")
        shot(page, f"ai-tools-{tag}")
        page.click(tid("btn-create-ai-token"))
        page.wait_for_selector(tid("ai-token-name"))
        check_fits(page, f"ai token form {tag}")
        shot(page, f"ai-token-form-{tag}")
        page.fill(tid("ai-token-name"), f"look {locale}")
        if not page.is_checked(tid("ai-token-app-sales")):
            page.check(tid("ai-token-app-sales"))
        page.click(tid("ai-token-submit"))
        page.wait_for_selector(tid("ai-token-once-value"))
        check_fits(page, f"ai token once {tag}")
        shot(page, f"ai-token-once-{tag}")
        page.click(tid("ai-token-once-done"))

        select_proposal(page, origin, proposal)
        check_fits(page, f"proposals {tag}")
        shot(page, f"proposals-list-{tag}")
        page.locator(tid("ai-proposal-diff-table")).scroll_into_view_if_needed()
        shot(page, f"proposals-diff-{tag}")
        page.locator(tid("ai-proposal-approve-btn")).scroll_into_view_if_needed()
        shot(page, f"proposals-code-{tag}")

        visit(page, origin, "/settings/users", "users-table")
        check_fits(page, f"users {tag}")
        row = page.locator(f'{tid("users-table")} tbody tr', has_text=PERSON_EMAIL)
        row.locator("button.btn-sm").first.wait_for()
        row.get_by_role("button", name="แก้ไข" if locale == "th" else "Edit", exact=True).click()
        page.wait_for_selector(tid("user-grant-admin-sales"))
        remove_role(page, "SALES_User")
        page.check(tid("user-grant-open-sales"))
        page.locator(tid("user-grant-admin-sales")).scroll_into_view_if_needed()
        check_fits(page, f"user editor {tag}")
        shot(page, f"user-editor-{tag}")
        page.keyboard.press("Escape")

        visit(page, origin, "/designer/wizard", "designer-wizard")
        fill_wizard_to_last_step(page)
        page.locator(tid("wizard-starter-access-preview")).scroll_into_view_if_needed()
        check_fits(page, f"wizard {tag}")
        shot(page, f"wizard-final-{tag}")
        page.goto(f"{origin}/", wait_until="networkidle")
        if page.locator(tid("modal-confirm")).count():
            page.click(tid("modal-confirm"))
    for who in (page, person):
        who.set_viewport_size(DESKTOP)
        who.emulate_media(color_scheme="light")


def create_look_token(page, origin):
    visit(page, origin, "/account/ai-tools", "btn-create-ai-token")
    create_token_ui(page, "Screens")
    page.wait_for_selector(f'{tid("ai-token-once-value")}, {tid("reauth-password")}')
    if page.locator(tid("reauth-password")).count():
        page.fill(tid("reauth-password"), OWNER_PASSWORD)
        page.click(tid("reauth-submit"))
        page.wait_for_selector(tid("ai-token-once-value"))
    token = page.input_value(tid("ai-token-once-value"))
    page.click(tid("ai-token-once-done"))
    return token


def test_recreate(page, person, origin):
    step("g. delete and recreate the app")
    open_user_editor(page, origin, PERSON_EMAIL)
    page.check(tid("user-grant-admin-sales"))
    save_user(page)
    before = account(page, PERSON_EMAIL)
    check(set(before["roles"]) == {"SALES_User", "sales:admin"}, f"g: setup roles {before}")

    snapshot = api(page, "GET", "/api/designer/snapshot")["json"]
    owned = [a for a in snapshot["artifacts"] if a.get("app") == "sales" or
             (a["kind"] == "app" and a["name"] == "sales")]
    owned.sort(key=lambda a: a["kind"] == "app")  # the app goes after what it owns
    apply_ops(page, "Delete sales", [
        {"op": "delete", "kind": a["kind"], "name": a["name"]} for a in owned
    ])
    run_wizard(page, origin)

    after = account(page, PERSON_EMAIL)
    check(after["roles"] == [], f"g: roles survive: {after['roles']}")
    grants = [g for g in after.get("appAccess", []) if g["appName"] == "sales"
              and (g.get("canOpen") or g.get("canCustomize"))]
    check(not grants, f"g: app grants survive: {grants}")
    person.goto(f"{origin}/", wait_until="networkidle")
    person.wait_for_selector(tid("view-home"))
    check(person.locator(tid("app-card-sales")).count() == 0, "g: recreated app on home")
    metadata = api(person, "GET", "/api/metadata")["json"]
    check(all(a["name"] != "sales" for a in metadata.get("apps", [])), "g: app in metadata")
    check("sales" not in metadata.get("customizeApps", []), "g: still customizable")
    visit(person, origin, "/app/sales", "work-state-no-permission")
    shot(person, "recreated-no-access-en-desktop")
    status = api(person, "GET", "/api/data/SALES_Order")["status"]
    check(status in REFUSED, f"g: data answers {status} on the recreated app")


def main():
    SCREENSHOT_DIR.mkdir(parents=True, exist_ok=True)
    errors: list[str] = []
    server = RealFormalysServer(binary=find_web_binary(), env_name="DEV", instance="access-ai")
    with server as origin, sync_playwright() as p:
        browser = p.chromium.launch()
        options = {"viewport": DESKTOP, "ignore_https_errors": True}
        page = browser.new_context(**options).new_page()
        watch(page, "owner", errors)
        login_owner(page, origin)
        person_context = browser.new_context(**options)

        test_wizard(page, origin)
        person = test_no_role(page, person_context, origin, errors)
        test_app_admin(page, person, origin)
        test_starter_role(page, person, origin)
        mcp, token_id = test_ai_token(page, server, origin)
        test_proposals(page, person, origin, mcp)
        test_revoke(page, origin, mcp, token_id)
        test_looks(page, person, person_context, origin)
        test_recreate(page, person, origin)
        browser.close()

    failures.extend(errors)
    if failures:
        print(f"\n{len(failures)} failure(s):")
        for line in failures:
            print(f"  - {line}")
        sys.exit(1)
    print("PASS: e2e_access_ai real-server suite passed!")


if __name__ == "__main__":
    main()
