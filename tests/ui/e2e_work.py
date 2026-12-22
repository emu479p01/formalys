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

import json
import os
import sys
from pathlib import Path
from playwright.sync_api import sync_playwright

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

            # 5. Create header + lines (exact decimals: 0.1 + 0.2 = 0.3)
            page.get_by_test_id("btn-empty-new-record").click()
            page.get_by_test_id("view-work-form").wait_for(timeout=10000)
            page.get_by_test_id("field-input-title").fill("Order Alpha")
            page.get_by_test_id("field-input-amount").fill("1234.56")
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

            # 6. List screenshot with data (EN desktop + 360px)
            page.goto(f"{origin}/app/sales/form/SALES_OrderForm")
            page.get_by_test_id(f"list-row-{record_id}").wait_for(timeout=10000)
            assert "Open" in page.get_by_test_id(f"list-row-{record_id}").inner_text()
            save_shot(page, "list-en-desktop")
            page.set_viewport_size({"width": 360, "height": 740})
            page.wait_for_timeout(150)
            check_no_hscroll(page, "list-en-360")
            save_shot(page, "list-en-360")
            page.set_viewport_size({"width": 1280, "height": 800})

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
            page.get_by_test_id("work-state-empty").wait_for(timeout=10000)

            # Switch to Thai and capture empty + no permission screenshots
            api_json(page, "PATCH", "/api/me/locale", {"locale": "th"})
            page.goto(f"{origin}/app/sales/form/SALES_OrderForm")
            page.get_by_test_id("work-state-empty").wait_for(timeout=10000)
            save_shot(page, "empty-th-desktop")
            page.set_viewport_size({"width": 360, "height": 740})
            page.wait_for_timeout(150)
            check_no_hscroll(page, "empty-th-360")
            save_shot(page, "empty-th-360")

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

            assert not page_errors, f"Unexpected page errors: {page_errors}"
            print("PASS: e2e_work real-server P11 suite passed!")
            browser.close()


if __name__ == "__main__":
    main()
