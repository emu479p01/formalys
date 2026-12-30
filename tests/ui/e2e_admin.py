#!/usr/bin/env python3
"""
Real-server Playwright E2E suite for Formalys 1.5.0: administration.

Runs the real `formalys-web instance serve` binary against SQLite, without mocks:
  a. The primary owner makes a second Master Admin, who signs in and sees the admin pages
     but no transfer, no way to add others, and the primary-owner-only lines.
  b. The primary owner removes the right; the person's open page loses it.
  c. App Admin with and without "Can change the application" in the Designer.
  d. An invite is created and cancelled, and its link stops working.
  e. An app with a dependent app shows the blocker.
  f. An app with a record and an attachment is removed (backup, password, name), leaves the
     menu, another app still works, and its package imports again empty.
  g. On a second server with 200 roles and 8 applications: roles chosen by search, keyboard and
     touch, and the search field over the applications, on a desktop and at 390 px.

Screenshots go to $FORMALYS_UI_SCREENSHOTS.
"""

import hashlib
import json
import os
import sys
from pathlib import Path

from playwright.sync_api import sync_playwright

sys.path.insert(0, str(Path(__file__).resolve().parent))
from real_server import OWNER_EMAIL, OWNER_PASSWORD, RealFormalysServer, find_web_binary, login_owner

SCREENSHOT_DIR = Path(os.environ.get("FORMALYS_UI_SCREENSHOTS", "/tmp/formalys-admin-screenshots"))
DESKTOP = {"width": 1280, "height": 800}
NARROW = {"width": 360, "height": 740}
ADMIN = ("second@example.test", "SecondPassphrase123!")
BUILDER = ("builder@example.test", "BuilderPassphrase123!")
INVITEE = ("invitee@example.test", "InviteePassphrase123!")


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


def ok(page, method, path, body=None):
    res = api(page, method, path, body)
    assert res["status"] in (200, 201), f"{method} {path}: {res['status']} {res['text']}"
    return res["json"]


def shot(page, name):
    """The screen at desktop and at phone width."""
    for suffix, size in (("desktop", DESKTOP), ("360", NARROW)):
        page.set_viewport_size(size)
        page.wait_for_timeout(200)
        scroll, client = page.evaluate(
            "[document.documentElement.scrollWidth, document.documentElement.clientWidth]"
        )
        assert scroll <= client + 1, f"{name}-{suffix}: horizontal overflow {scroll} > {client}"
        page.screenshot(path=str(SCREENSHOT_DIR / f"{name}-{suffix}.png"))
    page.set_viewport_size(DESKTOP)


def publish(page, description, artifacts):
    revision = ok(page, "GET", "/api/designer/snapshot")["revision"]
    operations = [{"op": "upsert", "kind": a["kind"], "name": a["name"], "artifact": a} for a in artifacts]
    preview = ok(page, "POST", "/api/designer/change-sets/validate", {
        "version": 1, "baseRevision": revision, "source": "designer",
        "description": description, "operations": operations,
    })
    assert preview.get("valid") is not False, preview
    ok(page, "POST", "/api/designer/change-sets/apply",
       {"previewId": preview["previewId"], "confirmation": True, "confirmHighRisk": True})


def app_artifacts(app, label, table, **manifest):
    base = {"app": app, "model": "core", "layer": "DEV"}
    form = f"{table}Form"
    return [
        {"kind": "app", "name": app, "label": label, "defaultLocale": "en",
         "models": [{"name": "core", "label": "Core", "layer": "DEV"}], **manifest},
        {**base, "kind": "table", "name": table, "label": f"{label} records", "titleField": "title",
         "fields": [{"name": "title", "type": "string", "label": "Title", "mandatory": True}]},
        {**base, "kind": "form", "name": form, "label": f"{label} record", "table": table,
         "listFields": ["title"], "groups": [{"id": "g", "label": "Details", "fields": ["title"]}]},
        {**base, "kind": "menu", "name": f"{table}Menu", "label": label,
         "items": [{"id": "records", "label": f"{label} records", "form": form}]},
    ]


class Person:
    """One signed-in browser of its own, whose page errors are collected."""

    def __init__(self, browser, origin, errors, email, password):
        self.origin, self.email, self.password = origin, email, password
        self.context = browser.new_context(viewport=DESKTOP, ignore_https_errors=True)
        self.page = self.context.new_page()
        self.page.on("pageerror", lambda e: errors.append(f"{email}: {e}"))
        self.sign_in()

    def sign_in(self):
        self.page.goto(f"{self.origin}/login")
        self.page.get_by_test_id("login-email").fill(self.email)
        self.page.get_by_test_id("login-password").fill(self.password)
        self.page.get_by_test_id("login-submit").click()
        self.page.get_by_test_id("view-home").wait_for(timeout=10000)

    def close(self):
        self.context.close()


def add_launcher_files(server):
    """What the launcher writes beside an instance; a backup, and so a removal, needs it."""
    state = server.tmp / "state"
    key = os.urandom(32)
    config = (
        f"origin={server.origin}\nlisten=127.0.0.1:{server.port}\ninstance={server.instance}\n"
        f"env={server.env_name}\nowner_email={OWNER_EMAIL}\n"
    )
    for name, content in (
        ("config", config.encode()),
        ("encryption.key", key),
        ("encryption.key-id", f"{hashlib.sha256(key).hexdigest()[:16]}\n".encode()),
    ):
        with open(os.open(state / name, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600), "wb") as file:
            file.write(content)


def account_id(page, email):
    return next(u["id"] for u in ok(page, "GET", "/api/system/security/users")["data"] if u["email"] == email)


def master_admins(browser, origin, errors, owner):
    step("a. the primary owner makes a second Master Admin")
    ok(owner, "POST", "/api/system/security/users",
       {"email": ADMIN[0], "password": ADMIN[1], "enabled": True, "roles": [], "appAccess": []})
    second = account_id(owner, ADMIN[0])
    owner.goto(f"{origin}/settings/users")
    owner.get_by_test_id(f"btn-make-master-{second}").click()
    owner.get_by_test_id("make-master-email").fill(ADMIN[0])
    shot(owner, "make-master")
    owner.get_by_test_id("make-master-email").press("Enter")
    owner.get_by_test_id(f"user-master-badge-{second}").wait_for(timeout=10000)
    primary = account_id(owner, OWNER_EMAIL)
    assert owner.get_by_test_id(f"user-master-badge-{primary}").inner_text() == "Primary owner"
    assert owner.get_by_test_id(f"btn-remove-master-{second}").is_visible()
    shot(owner, "users-primary")
    owner.goto(f"{origin}/settings/instance")
    owner.get_by_test_id("owner-transfer-card").wait_for(timeout=10000)
    assert "ordinary account" in owner.get_by_test_id("owner-transfer-card").inner_text()

    step("a. the second Master Admin sees the admin pages and not the primary owner's")
    admin = Person(browser, origin, errors, *ADMIN)
    page = admin.page
    asked = []
    page.on("request", lambda r: asked.append(r.url) if "/api/updates" in r.url else None)
    page.goto(f"{origin}/settings/users")
    page.get_by_test_id("users-table").wait_for(timeout=10000)
    assert page.locator('[data-testid^="btn-make-master-"], [data-testid^="btn-remove-master-"]').count() == 0
    # Another Master Admin's sign-in methods are not offered; the own ones are.
    assert page.get_by_test_id(f"btn-allow-sso-{primary}").count() == 0
    assert page.get_by_test_id(f"btn-allow-sso-{second}").is_visible()
    shot(page, "users-second-admin")
    for path, marker in (("instance", "instance-details-card"), ("applications", "btn-remove-app-sales")):
        page.goto(f"{origin}/settings/{path}")
        page.get_by_test_id(marker).wait_for(timeout=10000)
    page.goto(f"{origin}/settings/instance")
    page.get_by_test_id("instance-storage-card").wait_for(timeout=10000)
    assert page.get_by_test_id("owner-transfer-card").count() == 0
    page.goto(f"{origin}/settings/updates")
    line = page.get_by_test_id("updates-primary-only")
    line.wait_for(timeout=10000)
    assert "Only the primary owner" in line.inner_text()
    assert page.get_by_test_id("btn-updates-check").count() == 0
    shot(page, "updates-second-admin")
    page.goto(f"{origin}/settings/backups")
    reason = page.get_by_test_id("backups-restore-unavailable")
    reason.wait_for(timeout=10000)
    assert "Only the primary owner can restore" in reason.inner_text()
    assert page.locator('[data-testid^="btn-backup-restore-"]').count() == 0
    assert page.get_by_test_id("btn-backups-create").is_enabled()
    shot(page, "backups-second-admin")
    assert not asked, f"a second Master Admin asked about updates: {asked}"

    step("a. the server refuses what only the primary owner does")
    for method, path, body in (
        ("PUT", f"/api/system/master-admins/{primary}", {"confirmation": OWNER_EMAIL}),
        ("DELETE", f"/api/system/master-admins/{second}", None),
        ("POST", "/api/owner/transfer", {"email": ADMIN[0]}),
        ("GET", "/api/updates", None),
    ):
        res = api(page, method, path, body)
        assert res["status"] == 403, f"{method} {path}: {res['status']} {res['text']}"

    step("b. the primary owner removes the right and the open page loses it")
    page.goto(f"{origin}/settings/users")
    page.get_by_test_id("users-table").wait_for(timeout=10000)
    owner.goto(f"{origin}/settings/users")
    owner.get_by_test_id(f"btn-remove-master-{second}").click()
    owner.get_by_test_id("modal-confirm").click()
    owner.get_by_test_id(f"btn-make-master-{second}").wait_for(timeout=10000)
    page.get_by_role("button", name="Refresh").click()
    page.get_by_test_id("view-expired").wait_for(timeout=10000)
    assert page.get_by_test_id("users-table").count() == 0
    admin.sign_in()
    page.goto(f"{origin}/settings/users")
    page.get_by_test_id("view-forbidden").wait_for(timeout=10000)
    admin.close()


def app_admin(browser, origin, errors, owner):
    step("c. App Admin without \"Can change the application\"")
    ok(owner, "POST", "/api/system/security/users",
       {"email": BUILDER[0], "password": BUILDER[1], "enabled": True, "roles": ["sales:admin"], "appAccess": []})
    builder = Person(browser, origin, errors, *BUILDER)
    builder.page.goto(f"{origin}/app/sales/form/SALES_OrderForm")
    builder.page.get_by_test_id("view-work-list").wait_for(timeout=10000)
    builder.page.goto(f"{origin}/designer/app/sales")
    builder.page.get_by_test_id("view-forbidden").wait_for(timeout=10000)

    def edit_builder():
        owner.goto(f"{origin}/settings/users")
        owner.get_by_test_id("users-table").locator("tr", has_text=BUILDER[0]).get_by_role(
            "button", name="Edit"
        ).click()
        owner.get_by_test_id("user-grant-customize-sales").wait_for()

    step("c. the option is given, shown again, and opens the Designer")
    edit_builder()
    assert owner.get_by_test_id("user-grant-admin-sales").is_checked()
    change = owner.get_by_test_id("user-grant-customize-sales")
    assert not change.is_checked()
    change.check()
    shot(owner, "user-editor")
    owner.get_by_test_id("user-form-save").click()
    owner.get_by_test_id("user-form-save").wait_for(state="detached")
    edit_builder()
    assert owner.get_by_test_id("user-grant-customize-sales").is_checked()
    owner.keyboard.press("Escape")
    builder.close()
    builder = Person(browser, origin, errors, *BUILDER)
    builder.page.goto(f"{origin}/designer/app/sales")
    builder.page.get_by_text("SALES_OrderForm").first.wait_for(timeout=10000)
    assert builder.page.get_by_test_id("view-forbidden").count() == 0
    assert builder.page.get_by_test_id("designer-forbidden-app").count() == 0
    builder.close()


def many_roles(browser, errors):
    step("g. 200 roles and 8 applications")
    person = "picker@example.test"
    with RealFormalysServer(env_name="DEV", instance="admin-roles") as origin:
        context = browser.new_context(viewport=DESKTOP, ignore_https_errors=True)
        page = context.new_page()
        page.on("pageerror", lambda e: errors.append(f"owner: {e}"))
        login_owner(page, origin)
        apps = ["sales"] + [f"extra{n}" for n in range(7)]
        publish(page, "Apps", [
            {"kind": "app", "name": a, "label": a.capitalize(), "defaultLocale": "en",
             "models": [{"name": "core", "label": "Core", "layer": "DEV"}]} for a in apps])
        publish(page, "Roles", [
            {"kind": "role", "name": f"SALES_Role{n:03d}", "label": f"Sales role {n:03d}", "app": "sales",
             "model": "core", "layer": "DEV", "privileges": [], "duties": []} for n in range(200)])
        ok(page, "POST", "/api/system/security/users",
           {"email": person, "password": "PickerPassphrase123!", "enabled": True,
            "roles": ["SALES_Role001"], "appAccess": []})

        def open_editor():
            page.goto(f"{origin}/settings/users")
            page.get_by_test_id("users-table").locator("tr", has_text=person).get_by_role(
                "button", name="Edit", exact=True).click()
            page.get_by_test_id("user-form-save").wait_for()

        def stored():
            users = ok(page, "GET", "/api/system/security/users")["data"]
            return sorted(next(u for u in users if u.get("email") == person)["roles"])

        open_editor()
        field = page.get_by_role("combobox", name="Roles")
        options = page.get_by_role("listbox", name="Roles").get_by_role("option")
        field.focus()
        assert options.count() == 0, "the list opens before it is asked for"
        page.keyboard.press("ArrowUp")
        assert options.count() == 200
        last = page.get_by_test_id("user-role-option-SALES_Role199")
        assert field.get_attribute("aria-activedescendant") == last.get_attribute("id")
        box, list_box = last.bounding_box(), page.get_by_test_id("user-role-listbox").bounding_box()
        assert box["y"] + box["height"] <= list_box["y"] + list_box["height"] + 1, "the active role is not shown"
        page.keyboard.type("role 17")
        assert options.count() == 10
        page.keyboard.press("ArrowDown")
        page.keyboard.press("Enter")
        page.get_by_test_id("user-role-chip-SALES_Role171").wait_for()
        shot(page, "role-picker-open")
        page.keyboard.press("Escape")
        assert options.count() == 0 and page.get_by_test_id("user-form-save").is_visible()
        page.get_by_test_id("user-role-remove-SALES_Role001").focus()
        page.keyboard.press("Enter")
        page.get_by_test_id("user-role-chip-SALES_Role001").wait_for(state="detached")
        assert page.evaluate("document.activeElement.dataset.testid") == "user-role-remove-SALES_Role171"

        search = page.get_by_test_id("user-grants-search")
        page.get_by_test_id("user-grant-open-extra3").check()
        search.fill("sales")
        assert page.get_by_test_id("user-grant-row-sales").is_visible()
        assert page.get_by_test_id("user-grant-row-extra3").is_hidden()
        search.press("Escape")
        assert search.input_value() == "" and page.get_by_test_id("user-grant-row-extra3").is_visible()
        search.fill("sales")
        page.get_by_test_id("user-form-save").click()
        page.get_by_test_id("user-form-save").wait_for(state="detached")
        assert stored() == ["SALES_Role171"], stored()

        page.set_viewport_size({"width": 390, "height": 844})
        open_editor()
        assert page.get_by_test_id("user-grant-open-extra3").is_checked(), "a hidden row lost its tick"
        page.get_by_test_id("user-grants-search").fill("sales")
        assert page.get_by_test_id("user-grant-row-extra3").is_hidden(), "a hidden row shows on a phone"
        page.get_by_test_id("user-role-search").fill("role 19")
        option = page.get_by_test_id("user-role-option-SALES_Role190")
        option.click()
        assert option.get_attribute("aria-selected") == "true"
        for control in (option, page.get_by_test_id("user-role-remove-SALES_Role190")):
            size = control.bounding_box()
            assert size["height"] >= 44, size
        scroll, client = page.evaluate("[document.documentElement.scrollWidth, document.documentElement.clientWidth]")
        assert scroll <= client + 1, f"horizontal overflow {scroll} > {client}"
        page.get_by_test_id("user-roles-picker").scroll_into_view_if_needed()
        page.screenshot(path=str(SCREENSHOT_DIR / "role-picker-390.png"))
        page.get_by_test_id("user-grants-search").scroll_into_view_if_needed()
        page.screenshot(path=str(SCREENSHOT_DIR / "app-search-390.png"))
        page.get_by_test_id("user-form-save").click()
        page.get_by_test_id("user-form-save").wait_for(state="detached")
        assert stored() == ["SALES_Role171", "SALES_Role190"], stored()
        context.close()


def invites(browser, origin, errors, owner):
    step("d. a cancelled invite's link stops working")
    owner.goto(f"{origin}/settings/invites")
    owner.get_by_test_id("invite-create-email").fill(INVITEE[0])
    owner.get_by_test_id("invite-create-submit").click()
    token = owner.get_by_test_id("invite-issued-token").inner_text().strip()
    cancel = owner.get_by_role("button", name=f"Cancel invite: {INVITEE[0]}")
    cancel.click()
    shot(owner, "invite-cancel")
    owner.get_by_test_id("modal-confirm").click()
    cancel.wait_for(state="detached", timeout=10000)
    assert "is cancelled" in owner.get_by_test_id("invite-cancel-result").inner_text()
    assert owner.get_by_test_id("invite-issued-token").inner_text().strip() == token
    shot(owner, "invites")

    context = browser.new_context(viewport=DESKTOP, ignore_https_errors=True)
    page = context.new_page()
    page.on("pageerror", lambda e: errors.append(f"invitee: {e}"))
    page.goto(f"{origin}/invite#token={token}")
    page.get_by_test_id("invite-email").fill(INVITEE[0])
    page.get_by_test_id("invite-password").fill(INVITEE[1])
    page.get_by_test_id("invite-confirm").fill(INVITEE[1])
    page.get_by_test_id("invite-submit").click()
    page.locator(".banner-error").wait_for(timeout=10000)
    assert page.get_by_test_id("view-home").count() == 0
    context.close()


def open_removal(owner, origin, app):
    owner.goto(f"{origin}/settings/applications")
    owner.get_by_test_id(f"btn-remove-app-{app}").click()
    owner.get_by_test_id("app-removal-dialog").locator("dl").wait_for(timeout=10000)


def removal(origin, owner):
    step("e. an app that another depends on shows the blocker")
    open_removal(owner, origin, "base")
    blockers = owner.get_by_test_id("app-removal-blockers")
    assert "crm" in blockers.inner_text(), blockers.inner_text()
    assert owner.get_by_test_id("app-removal-name").count() == 0
    assert not owner.get_by_test_id("app-removal-confirm").is_visible()
    shot(owner, "removal-blocked")
    owner.keyboard.press("Escape")

    step("f. remove an app with a record and an attachment")
    record = ok(owner, "POST", "/api/data/SALES_Order", {"title": "To be removed"})["id"]
    ok(owner, "POST", "/api/data/HR_Person", {"title": "Stays"})
    uploaded = owner.evaluate(
        """async (path) => {
            const form = new FormData();
            form.append('file', new File(['attached'], 'a.txt', { type: 'text/plain' }));
            return (await fetch(path, { method: 'POST', body: form })).status;
        }""",
        f"/api/attachments/SALES_Order/{record}/file",
    )
    assert uploaded in (200, 201), uploaded
    package = ok(owner, "GET", "/api/designer/packages/app/sales/export")

    open_removal(owner, origin, "sales")
    dialog = owner.get_by_test_id("app-removal-dialog")
    assert "SALES_Order\t1" in dialog.get_by_test_id("app-removal-tables").inner_text()
    assert owner.get_by_test_id("app-removal-attachments").inner_text() == "1"
    name = owner.get_by_test_id("app-removal-name")
    name.fill("sales")
    shot(owner, "removal-dialog")
    name.press("Enter")
    password = owner.get_by_test_id("reauth-password")
    password.wait_for()
    password.fill(OWNER_PASSWORD)
    password.press("Enter")
    done = owner.get_by_test_id("app-removal-removed")
    done.wait_for(timeout=60000)
    backups = [b["name"] for b in ok(owner, "GET", "/api/system/backups")["backups"]]
    assert any(backup in done.inner_text() for backup in backups), (done.inner_text(), backups)
    owner.get_by_test_id("btn-remove-app-sales").wait_for(state="detached", timeout=10000)
    shot(owner, "removal-removed")

    owner.get_by_test_id("app-switcher").click()
    owner.get_by_test_id("app-switcher-option-hr").wait_for()
    assert owner.get_by_test_id("app-switcher-option-sales").count() == 0
    owner.keyboard.press("Escape")
    assert owner.get_by_test_id("shell-sidebar").get_by_role("link", name="Sales", exact=True).count() == 0
    owner.goto(f"{origin}/app/hr/form/HR_PersonForm")
    owner.get_by_test_id("view-work-list").get_by_text("Stays").wait_for(timeout=10000)

    step("f. the same package imports again, empty")
    preview = ok(owner, "POST", "/api/designer/packages/import/preview", package)
    ok(owner, "POST", "/api/designer/change-sets/apply",
       {"previewId": preview["previewId"], "confirmation": True, "confirmHighRisk": True})
    owner.goto(f"{origin}/app/sales/form/SALES_OrderForm")
    owner.get_by_test_id("work-state-empty").wait_for(timeout=10000)
    assert ok(owner, "GET", "/api/data/SALES_Order")["data"] == []


def main():
    SCREENSHOT_DIR.mkdir(parents=True, exist_ok=True)
    print(f"Using real server binary: {find_web_binary()}")
    errors = []
    server = RealFormalysServer(env_name="DEV", instance="admin-e2e")
    with server as origin, sync_playwright() as p:
        add_launcher_files(server)
        browser = p.chromium.launch()
        context = browser.new_context(viewport=DESKTOP, ignore_https_errors=True)
        owner = context.new_page()
        owner.on("pageerror", lambda e: errors.append(f"owner: {e}"))
        login_owner(owner, origin)
        publish(owner, "Apps for the administration suite", [
            *app_artifacts("sales", "Sales", "SALES_Order"),
            *app_artifacts("hr", "People", "HR_Person"),
            *app_artifacts("base", "Base", "BASE_Item"),
            *app_artifacts("crm", "Contacts", "CRM_Contact", dependsOn=["base"]),
        ])
        master_admins(browser, origin, errors, owner)
        app_admin(browser, origin, errors, owner)
        invites(browser, origin, errors, owner)
        removal(origin, owner)
        many_roles(browser, errors)
        browser.close()
    assert not errors, f"page errors: {json.dumps(errors)}"
    print("PASS: e2e_admin real-server suite passed!")


if __name__ == "__main__":
    main()
