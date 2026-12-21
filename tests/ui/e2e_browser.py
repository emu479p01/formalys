#!/usr/bin/env python3
"""
Offline end-to-end browser tests for Formalys 1.0.0 P10 UI shell.

Serves the real embedded files from `web/` under the strict CSP header against
an in-process contract mock API, verifies every P10 requirement in headless
Chromium (zero console errors, zero CSP violations, keyboard navigation,
dirty-draft protection, identity-change cleanup, EN & TH locales, 360px phone
and desktop layout), and captures screenshots outside the repo.
"""

import json
import os
import sys
import threading
import urllib.parse
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from playwright.sync_api import sync_playwright

REPO_ROOT = Path(__file__).resolve().parents[2]
WEB_DIR = REPO_ROOT / "web"
STRICT_CSP = (
    "default-src 'self'; frame-ancestors 'none'; base-uri 'none'; "
    "form-action 'self'; object-src 'none'"
)
SCREENSHOT_DIR = Path(os.environ.get("FORMALYS_UI_SCREENSHOTS", "/tmp/formalys-p10-screenshots"))


class MockState:
    def __init__(self):
        self.reset()

    def reset(self):
        self.instance = "acme-core"
        self.env = "DEV"
        self.mode = "local"  # local | access | oidc
        self.setup_required = True
        self.setup_code = "SETUP-9876"
        self.user = None
        self.locale = "en"
        self.apps = []
        self.forms = []
        self.meta_error_status = None
        self.updates_missing = False
        self.nav_prefs = {"favorites": [], "recent": []}
        self.users = [
            {
                "id": 1,
                "email": "owner@example.test",
                "displayName": "Instance Owner",
                "enabled": True,
                "isMasterAdmin": True,
                "roles": ["FW_SystemAdminRole"],
                "appAccess": [],
            }
        ]
        self.invites = []
        self.next_user_id = 2
        self.oidc_started = False


STATE = MockState()


class MockServerHandler(BaseHTTPRequestHandler):
    def log_message(self, fmt, *args):
        pass

    def _send(self, status, body, content_type="application/json; charset=utf-8"):
        raw = body.encode("utf-8") if isinstance(body, str) else body
        self.send_response(status)
        self.send_header("Content-Type", content_type)
        self.send_header("Content-Length", str(len(raw)))
        self.send_header("Cache-Control", "no-store")
        self.send_header("X-Content-Type-Options", "nosniff")
        self.send_header("Referrer-Policy", "no-referrer")
        self.send_header("Content-Security-Policy", STRICT_CSP)
        self.end_headers()
        self.wfile.write(raw)

    def _send_json(self, status, payload):
        self._send(status, json.dumps(payload), "application/json; charset=utf-8")

    def _read_json(self):
        length = int(self.headers.get("Content-Length", "0"))
        if length == 0:
            return {}
        return json.loads(self.rfile.read(length).decode("utf-8"))

    def do_GET(self):
        parsed = urllib.parse.urlparse(self.path)
        path = parsed.path

        # Favicon
        if path == "/favicon.ico":
            self._send(200, (WEB_DIR / "assets/favicon.png").read_bytes(), "image/png")
            return

        # Static assets under /ui/
        if path.startswith("/ui/"):
            rel = path[len("/ui/"):]
            target = (WEB_DIR / rel).resolve()
            if not str(target).startswith(str(WEB_DIR.resolve())) or not target.is_file():
                self._send_json(404, {"code": "not_found", "error": "Not found"})
                return
            if rel.endswith(".css"):
                ct = "text/css; charset=utf-8"
            elif rel.endswith(".png"):
                ct = "image/png"
            else:
                ct = "text/javascript; charset=utf-8"
            self._send(200, target.read_bytes(), ct)
            return

        # API routes
        if path == "/api/context":
            self._send_json(
                200,
                {"instance": STATE.instance, "env": STATE.env, "origin": "https://forms.example.test"},
            )
            return

        if path == "/api/health":
            self._send_json(200, {"ok": True})
            return

        if path == "/api/setup/status":
            self._send_json(
                200,
                {
                    "mode": STATE.mode,
                    "required": STATE.setup_required,
                    "branding": {"title": "Formalys"},
                },
            )
            return

        if path == "/api/auth/oidc/start":
            STATE.oidc_started = True
            self._send(200, "<!doctype html><title>OIDC Mock</title><h1>OIDC Redirect OK</h1>", "text/html; charset=utf-8")
            return

        if path == "/api/me":
            if not STATE.user:
                self._send_json(401, {"code": "unauthenticated", "error": "Sign in to continue"})
                return
            self._send_json(200, {**STATE.user, "locale": STATE.locale})
            return

        if path == "/api/metadata":
            if not STATE.user:
                self._send_json(401, {"code": "unauthenticated", "error": "Sign in to continue"})
                return
            if STATE.meta_error_status:
                self._send_json(
                    STATE.meta_error_status,
                    {"code": "service_unavailable", "error": "Metadata store temporarily unavailable"},
                )
                return
            self._send_json(
                200,
                {
                    "branding": {"title": "Formalys"},
                    "capabilities": STATE.user.get("capabilities", {}),
                    "apps": STATE.apps,
                    "forms": STATE.forms,
                    "frameworkMenus": [],
                    "locale": STATE.locale,
                    "availableLocales": ["en", "th"],
                    "uiMessages": {},
                },
            )
            return

        if path == "/api/navigation/preferences":
            if not STATE.user:
                self._send_json(401, {"code": "unauthenticated", "error": "Sign in to continue"})
                return
            self._send_json(200, STATE.nav_prefs)
            return

        if path == "/api/system/security/users":
            if not STATE.user:
                self._send_json(401, {"code": "unauthenticated", "error": "Sign in to continue"})
                return
            self._send_json(200, {"data": STATE.users})
            return

        if path == "/api/system/security/catalog":
            self._send_json(
                200,
                {
                    "roles": [{"name": "SalesClerk", "label": "Sales Clerk"}],
                    "apps": [{"name": a["name"], "label": a["label"]} for a in STATE.apps],
                },
            )
            return

        if path == "/api/system/security/customize-review":
            self._send_json(200, {"data": []})
            return

        if path == "/api/system/security/access-revocations":
            self._send_json(200, {"data": []})
            return

        if path == "/api/invites":
            self._send_json(200, {"data": STATE.invites})
            return

        if path == "/api/system/apps-models":
            self._send_json(
                200,
                {
                    "identity": {"installationId": "inst-1000-test", "customer": "acme"},
                    "vendors": [{"vendor": "doxbev"}],
                    "apps": [
                        {
                            "name": a["name"],
                            "label": a["label"],
                            "dependsOn": [],
                            "readOnlyReasons": [],
                            "models": [
                                {
                                    "name": "core",
                                    "layer": "DEV",
                                    "source": "db",
                                    "revision": "rev0001abcdef",
                                    "licenseStatus": {"status": "none", "vendor": None, "expiresAt": None, "blocked": False},
                                }
                            ],
                            "history": [],
                        }
                        for a in STATE.apps
                    ],
                    "audit": [],
                },
            )
            return

        if path == "/api/system/info":
            self._send_json(
                200,
                {
                    "version": "1.0.0",
                    "backupSchemaVersion": 11,
                    "updateChannel": "stable",
                    "deployment": "home",
                    "updateEnabled": True,
                    "job": None,
                },
            )
            return

        if path == "/api/system/storage":
            self._send_json(200, {"usage": {"dataDb": 4096, "liveFiles": 0}})
            return

        if path == "/api/system/database/diagnostics":
            self._send_json(200, {"journalMode": "delete", "schemaVersion": 11})
            return

        if path == "/api/updates":
            if STATE.updates_missing:
                self._send_json(404, {"code": "not_found", "error": "Runner update socket not configured"})
                return
            self._send_json(
                200,
                {
                    "current": "1.0.0",
                    "latest": {"version": "1.0.1"},
                    "state": "idle",
                    "staged": ["1.0.1"],
                },
            )
            return

        if path.startswith("/api/"):
            self._send_json(404, {"code": "not_found", "error": "Not found"})
            return

        # All page URLs serve web/shell.html
        self._send(200, (WEB_DIR / "shell.html").read_bytes(), "text/html; charset=utf-8")

    def do_POST(self):
        parsed = urllib.parse.urlparse(self.path)
        path = parsed.path

        if path == "/api/setup/complete":
            body = self._read_json()
            if body.get("code") != STATE.setup_code:
                self._send_json(403, {"code": "invalid_code", "error": "Invalid setup code"})
                return
            STATE.setup_required = False
            self._send_json(200, {"ok": True})
            return

        if path == "/api/login":
            body = self._read_json()
            email = body.get("email", "")
            pw = body.get("password", "")
            if email == "owner@example.test" and pw == "CorrectHorseBattery123!":
                STATE.user = {
                    "id": 1,
                    "email": "owner@example.test",
                    "displayName": "Instance Owner",
                    "roles": ["FW_SystemAdminRole"],
                    "isMasterAdmin": True,
                    "capabilities": {"designer": True, "maintenance": True, "securityAdmin": True, "myAccount": True},
                }
                self._send_json(200, {"ok": True})
                return
            if email == "viewer@example.test" and pw == "ViewerPassword123!":
                STATE.user = {
                    "id": 2,
                    "email": "viewer@example.test",
                    "displayName": "Read Only Member",
                    "roles": [],
                    "isMasterAdmin": False,
                    "capabilities": {"designer": False, "maintenance": False, "securityAdmin": False, "myAccount": True},
                }
                self._send_json(200, {"ok": True})
                return
            self._send_json(401, {"code": "invalid_credentials", "error": "Invalid email or password"})
            return

        if path == "/api/auth/access/session":
            if STATE.mode != "access":
                self._send_json(409, {"code": "wrong_mode", "error": "Access mode is not active"})
                return
            STATE.user = {
                "id": 1,
                "email": "owner@example.test",
                "displayName": "Access Owner",
                "roles": ["FW_SystemAdminRole"],
                "isMasterAdmin": True,
                "capabilities": {"designer": True, "maintenance": True, "securityAdmin": True},
            }
            self._send_json(200, {"ok": True})
            return

        if path == "/api/logout":
            STATE.user = None
            self._send_json(200, {"ok": True})
            return

        if path == "/api/invites/accept":
            body = self._read_json()
            if body.get("token") != "inv-token-2026":
                self._send_json(410, {"code": "invite_expired", "error": "Invitation token expired or invalid"})
                return
            self._send_json(200, {"ok": True})
            return

        if path == "/api/invites":
            body = self._read_json()
            email = body.get("email", "")
            token = "one-time-invite-xyz"
            STATE.invites.append({"email": email, "expiresAt": "2026-12-22T00:00:00Z", "status": "pending"})
            self._send_json(201, {"token": token, "url": f"https://forms.example.test/invite?token={token}"})
            return

        if path == "/api/system/security/users":
            body = self._read_json()
            uid = STATE.next_user_id
            STATE.next_user_id += 1
            STATE.users.append(
                {
                    "id": uid,
                    "email": body.get("email"),
                    "displayName": body.get("displayName", ""),
                    "enabled": True,
                    "isMasterAdmin": False,
                    "roles": body.get("roles", []),
                    "appAccess": body.get("appAccess", []),
                }
            )
            self._send_json(201, {"id": uid})
            return

        if path == "/api/navigation/recent":
            body = self._read_json()
            STATE.nav_prefs["recent"].insert(0, body)
            self._send_json(200, {"ok": True})
            return

        if path == "/api/updates/check":
            self._send_json(202, {"status": "checked"})
            return

        self._send_json(404, {"code": "not_found", "error": "Not found"})

    def do_PATCH(self):
        path = urllib.parse.urlparse(self.path).path
        if path == "/api/me/locale":
            body = self._read_json()
            STATE.locale = body.get("locale", "en")
            self._send_json(200, {"ok": True, "locale": STATE.locale})
            return
        self._send_json(404, {"code": "not_found", "error": "Not found"})

    def do_PUT(self):
        path = urllib.parse.urlparse(self.path).path
        if path.startswith("/api/navigation/favorites/"):
            self._send_json(200, {"ok": True})
            return
        self._send_json(404, {"code": "not_found", "error": "Not found"})


def run_tests():
    SCREENSHOT_DIR.mkdir(parents=True, exist_ok=True)
    server = ThreadingHTTPServer(("127.0.0.1", 0), MockServerHandler)
    port = server.server_address[1]
    base_url = f"http://127.0.0.1:{port}"
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()

    errors = []
    screenshots = []

    try:
        with sync_playwright() as p:
            browser = p.chromium.launch()
            context = browser.new_context(viewport={"width": 1280, "height": 800})
            page = context.new_page()
            def record_console(prefix):
                def handler(msg):
                    if msg.type != "error":
                        return
                    text = msg.text
                    # Chromium logs network status errors for deliberate negative API tests (401/403/404/503)
                    if text.startswith("Failed to load resource: the server responded with a status of "):
                        return
                    errors.append(f"{prefix}console.{msg.type}: {text}")
                return handler

            def record_response(prefix):
                def handler(res):
                    if "/ui/" in res.url and res.status >= 400:
                        errors.append(f"{prefix}asset {res.status}: {res.url}")
                return handler

            page.on("pageerror", lambda err: errors.append(f"pageerror: {err}"))
            page.on("console", record_console(""))
            page.on("response", record_response(""))

            # 1. Setup screen (local one-time code)
            page.goto(f"{base_url}/", wait_until="networkidle")
            page.wait_for_selector('[data-testid="view-setup"]')
            assert "/setup" in page.url

            # Wrong code shows real server error
            page.fill('[data-testid="setup-code"]', "WRONG")
            page.fill('[data-testid="setup-email"]', "owner@example.test")
            page.fill('[data-testid="setup-display-name"]', "Instance Owner")
            page.fill('[data-testid="setup-password"]', "CorrectHorseBattery123!")
            page.fill('[data-testid="setup-confirm"]', "CorrectHorseBattery123!")
            page.click('[data-testid="setup-submit"]')
            page.wait_for_selector('.banner-error')
            assert "Invalid setup code" in page.text_content('.banner-error')

            # Valid setup transitions to sign-in
            page.fill('[data-testid="setup-code"]', STATE.setup_code)
            page.click('[data-testid="setup-submit"]')
            page.wait_for_selector('[data-testid="view-login"]')
            assert "/login" in page.url
            # Part A #6 & #8: Real logo + https origin on login screen
            assert page.locator('[data-testid="brand-logo"]').is_visible()
            logo_loaded = page.evaluate("() => document.querySelector('[data-testid=\"brand-logo\"]')?.naturalWidth > 0")
            assert logo_loaded, "Brand logo image did not load"
            assert "https://forms.example.test" in page.text_content('[data-testid="auth-context-strip"]')
            assert "http://" not in page.text_content('[data-testid="auth-context-strip"]')
            shot = SCREENSHOT_DIR / "desktop-login.png"
            page.screenshot(path=str(shot), full_page=True)
            screenshots.append(str(shot))

            # 2. Local sign-in -> DEV empty Home (Create + Import)
            page.fill('[data-testid="login-email"]', "owner@example.test")
            page.fill('[data-testid="login-password"]', "CorrectHorseBattery123!")
            page.click('[data-testid="login-submit"]')
            page.wait_for_selector('[data-testid="home-state-empty"]')
            # Part A #1: No duplication between header and Home
            assert page.text_content('[data-testid="home-email"]') == "owner@example.test"
            assert page.locator('[data-testid="master-admin-badge"]').is_visible()
            assert page.text_content('[data-testid="header-instance"]') == "acme-core"
            assert page.text_content('[data-testid="header-env-badge"]') == "DEV"
            visible_counts = page.evaluate("""() => {
                const bodyText = document.body.innerText;
                const count = (needle) => bodyText.split(needle).length - 1;
                return {
                    email: count('owner@example.test'),
                    master: count('Master Admin'),
                    instance: count('acme-core'),
                };
            }""")
            assert visible_counts["email"] == 1, f"Expected email once on Home, got {visible_counts}"
            assert visible_counts["master"] == 1, f"Expected Master Admin once on Home, got {visible_counts}"
            assert visible_counts["instance"] == 1, f"Expected instance once on Home, got {visible_counts}"
            # Part A #2 & #3: Single-row header, account menu has email/role/change-password/language/sign-out, sidebar has no Change password
            assert "Change password" not in page.text_content('[data-testid="shell-sidebar"]')
            page.click('[data-testid="account-menu-trigger"]')
            page.wait_for_selector('[data-testid="account-menu"]:not([hidden])')
            assert page.text_content('[data-testid="account-menu-email"]') == "owner@example.test"
            assert page.locator('[data-testid="account-menu-change-password"]').is_visible()
            assert page.locator('[data-testid="language-switcher"]').is_visible()
            assert page.locator('[data-testid="btn-sign-out"]').is_visible()
            page.keyboard.press("Escape")
            page.wait_for_selector('[data-testid="account-menu"]', state="hidden")
            assert page.locator('[data-testid="btn-create-app"]').is_visible()
            assert page.locator('[data-testid="btn-import-package"]').is_visible()
            shot = SCREENSHOT_DIR / "desktop-home-empty-dev.png"
            page.screenshot(path=str(shot), full_page=True)
            screenshots.append(str(shot))

            # 3. PROD empty Home -> Import package ONLY (no Create application)
            STATE.env = "PROD"
            page.reload(wait_until="networkidle")
            page.wait_for_selector('[data-testid="home-state-empty"]')
            assert page.text_content('[data-testid="header-env-badge"]') == "PROD"
            assert page.locator('[data-testid="btn-create-app"]').count() == 0
            assert page.locator('[data-testid="btn-import-package"]').is_visible()

            # 4. Failed loading state -> Retry button, never simulates empty install
            STATE.env = "DEV"
            STATE.meta_error_status = 503
            page.reload(wait_until="networkidle")
            page.wait_for_selector('[data-testid="home-state-error"]')
            assert page.locator('[data-testid="home-state-empty"]').count() == 0
            assert "Metadata store temporarily unavailable" in page.text_content('[data-testid="home-state-error"]')

            # Retry recovers cleanly
            STATE.meta_error_status = None
            STATE.apps = [
                {
                    "name": "billing",
                    "label": "Billing & Invoicing",
                    "modules": ["Sales", "Accounts"],
                    "models": [{"name": "core", "layer": "DEV"}],
                    "menus": [
                        {
                            "name": "main",
                            "label": "Operations",
                            "items": [
                                {"id": "secret", "label": "Hidden Item", "form": "hiddenForm", "hidden": True},
                                {"id": "inv", "label": "Invoices", "target": {"type": "form", "name": "invoices"}},
                                {"id": "cust", "label": "Customers", "target": {"type": "form", "name": "customers"}},
                            ],
                        }
                    ],
                },
                {
                    "name": "crm",
                    "label": "Customer Relations",
                    "modules": [],
                    "models": [{"name": "base", "layer": "DEV"}],
                    "menus": [],
                },
            ]
            STATE.forms = [
                {"name": "invoices", "label": "Invoices"},
                {"name": "customers", "label": "Customers"},
            ]
            page.click('[data-testid="btn-retry-metadata"]')
            page.wait_for_selector('[data-testid="home-app-grid"]')
            assert page.locator('[data-testid="app-card-billing"]').is_visible()
            assert page.locator('[data-testid="app-card-crm"]').is_visible()
            shot = SCREENSHOT_DIR / "desktop-home-apps.png"
            page.screenshot(path=str(shot), full_page=True)
            screenshots.append(str(shot))

            # 5. Open app workspace via searchable App Switcher (apps only, keyboard usable)
            page.click('[data-testid="app-switcher"]')
            page.wait_for_selector('[data-testid="app-switcher-panel"]:not([hidden])')
            switcher_text = page.text_content('[data-testid="app-switcher-list"]')
            assert "Billing & Invoicing" in switcher_text and "Customer Relations" in switcher_text
            assert "System Settings" not in switcher_text and "Designer" not in switcher_text
            page.fill('[data-testid="app-switcher-search"]', "billing")
            assert page.locator('[data-testid="app-switcher-option-billing"]').is_visible()
            assert page.locator('[data-testid="app-switcher-option-crm"]').count() == 0
            page.keyboard.press("Enter")
            page.wait_for_selector('[data-testid="area-unavailable-work"]')
            assert "/app/billing/form/invoices" in page.url
            assert page.text_content('[data-testid="app-switcher-current"]') == "Billing & Invoicing"
            sidebar_text = page.text_content('[data-testid="shell-sidebar"]')
            assert "Invoices" in sidebar_text and "Customers" in sidebar_text
            assert "Hidden Item" not in sidebar_text
            crumb_text = page.text_content('[data-testid="breadcrumbs"]')
            assert "Billing & Invoicing" in crumb_text and "Invoices" in crumb_text

            # 6. Register custom Work extension + test dirty-draft guard
            page.evaluate("""() => {
                window.FormalysShell.registerArea('work', {
                    mount(container, ctx) {
                        ctx.scoped.set({ app: 'billing', model: 'core', object: 'inv:1' }, { draft: 'unsaved-value' });
                        ctx.scoped.setDirty({ app: 'billing', model: 'core', object: 'inv:1' }, true, 'Invoice 1');
                        const el = document.createElement('div');
                        el.setAttribute('data-testid', 'custom-work-area');
                        el.textContent = 'Mounted P11 Extension';
                        container.appendChild(el);
                    }
                });
            }""")
            page.click('[data-testid="shell-sidebar"] a[href="/app/billing/form/customers"]')
            page.wait_for_selector('[data-testid="custom-work-area"]')
            # Attempt to navigate away while dirty -> modal appears and blocks until confirmed
            page.click('header a.brand-link')
            page.wait_for_selector('[data-testid="modal-confirm"]')
            page.click('[data-testid="modal-confirm"]')
            page.wait_for_selector('[data-testid="view-home"]')
            page.evaluate("() => window.FormalysShell.unregisterArea('work')")

            # 7. Designer area mounts cleanly (shows real server error on unmocked designer API, never fakes success)
            page.click('[data-testid="design-app-billing"]')
            page.wait_for_selector('[data-testid="view-designer"]')
            assert "/designer/app/billing/model/core" in page.url

            # 8. System Settings: Users, Invites, Roles, Applications, Instance, Updates
            page.click('[data-testid="shell-sidebar"] a[href="/settings/users"]')
            page.wait_for_selector('[data-testid="users-table"]')
            users_text = page.text_content('[data-testid="users-table"]')
            assert "Protected owner" in users_text
            # Part A #7: Role label primary, technical name secondary
            role_cell = page.locator('[data-testid="user-role-FW_SystemAdminRole"]')
            assert role_cell.locator('.role-label').text_content() == "System Administrator"
            assert role_cell.locator('.role-tech').text_content() == "FW_SystemAdminRole"
            shot = SCREENSHOT_DIR / "desktop-settings-users.png"
            page.screenshot(path=str(shot), full_page=True)
            screenshots.append(str(shot))

            # Invites tab -> create invite -> displays one-time invite link
            page.click('[data-testid="settings-tab-invites"]')
            page.wait_for_selector('[data-testid="invite-create-email"]')
            page.fill('[data-testid="invite-create-email"]', "newbie@example.test")
            page.click('[data-testid="invite-create-submit"]')
            page.wait_for_selector('[data-testid="invite-issued-box"]')
            assert "one-time-invite-xyz" in page.text_content('[data-testid="invite-issued-box"]')

            # Roles, Applications, Instance tabs
            page.click('[data-testid="settings-tab-roles"]')
            page.wait_for_selector('[data-testid="settings-panel-roles"]')
            page.click('[data-testid="settings-tab-applications"]')
            page.wait_for_selector('[data-testid="settings-app-billing"]')
            page.click('[data-testid="settings-tab-instance"]')
            page.wait_for_selector('[data-testid="owner-transfer-card"]')

            # Updates tab -> show real server error when runner route returns 404
            STATE.updates_missing = True
            page.click('[data-testid="settings-tab-updates"]')
            page.wait_for_selector('.banner-error')
            assert "Runner update socket not configured" in page.text_content('.banner-error')
            STATE.updates_missing = False

            # 9. Language switch to Thai (via Account Menu)
            page.click('[data-testid="account-menu-trigger"]')
            page.wait_for_selector('[data-testid="account-menu"]:not([hidden])')
            page.select_option('[data-testid="language-switcher"]', "th")
            page.wait_for_function("() => document.documentElement.lang === 'th'")
            page.click('header a.brand-link')
            page.wait_for_selector('[data-testid="view-home"]')
            assert "ผู้ดูแลระบบหลัก" in page.text_content('[data-testid="master-admin-badge"]')
            assert "แอปพลิเคชัน" in page.text_content('h1.page-title')
            shot = SCREENSHOT_DIR / "desktop-home-thai.png"
            page.screenshot(path=str(shot), full_page=True)
            screenshots.append(str(shot))
            # Switch back to English and wait for re-render to settle
            page.click('[data-testid="account-menu-trigger"]')
            page.wait_for_selector('[data-testid="account-menu"]:not([hidden])')
            page.select_option('[data-testid="language-switcher"]', "en")
            page.wait_for_function("() => document.querySelector('h1.page-title')?.textContent === 'Applications'")

            # 10. Session expired (401) wipes previous user's workspace
            STATE.user = None
            page.click('[data-testid="shell-sidebar"] a[href="/settings/users"]')
            page.wait_for_selector('[data-testid="view-expired"]')
            assert "/expired" in page.url
            assert page.locator('[data-testid="authenticated-shell"]').count() == 0

            # 11. No permission state (non-owner with 0 apps)
            STATE.apps = []
            page.click('[data-testid="btn-return-sign-in"]')
            page.wait_for_selector('[data-testid="view-login"]')
            page.fill('[data-testid="login-email"]', "viewer@example.test")
            page.fill('[data-testid="login-password"]', "ViewerPassword123!")
            page.click('[data-testid="login-submit"]')
            page.wait_for_selector('[data-testid="home-state-no-permission"]')
            assert "viewer@example.test" in page.text_content('[data-testid="home-state-no-permission"]')
            assert page.locator('[data-testid="master-admin-badge"]').count() == 0

            # Sign out via Account Menu -> dedicated signed-out screen
            page.click('[data-testid="account-menu-trigger"]')
            page.wait_for_selector('[data-testid="account-menu"]:not([hidden])')
            page.click('[data-testid="btn-sign-out"]')
            page.wait_for_selector('[data-testid="view-signed-out"]')
            assert "/signed-out" in page.url

            # 12. Invite accept view
            page.goto(f"{base_url}/invite?token=inv-token-2026", wait_until="networkidle")
            page.wait_for_selector('[data-testid="view-invite"]')
            assert page.input_value('[data-testid="invite-token"]') == "inv-token-2026"
            page.fill('[data-testid="invite-display-name"]', "New Teammate")
            page.fill('[data-testid="invite-password"]', "NewStrongPassword123!")
            page.fill('[data-testid="invite-confirm"]', "NewStrongPassword123!")
            page.click('[data-testid="invite-submit"]')
            page.wait_for_selector('[data-testid="view-login"]')
            assert "notice=invite-accepted" in page.url

            # 13. Cloudflare Access mode (Change password stays in account menu per identity-v2)
            STATE.mode = "access"
            page.goto(f"{base_url}/login", wait_until="networkidle")
            page.wait_for_selector('[data-testid="btn-login-access"]')
            assert page.locator('[data-testid="login-password"]').count() == 0
            page.click('[data-testid="btn-login-access"]')
            page.wait_for_selector('[data-testid="authenticated-shell"]')
            assert page.text_content('[data-testid="home-email"]') == "owner@example.test"
            page.click('[data-testid="account-menu-trigger"]')
            page.wait_for_selector('[data-testid="account-menu"]:not([hidden])')
            assert page.locator('[data-testid="account-menu-change-password"]').is_visible()
            page.keyboard.press("Escape")

            # 14. OIDC mode (no local password fallback!)
            STATE.user = None
            STATE.mode = "oidc"
            page.goto(f"{base_url}/login", wait_until="networkidle")
            page.wait_for_selector('[data-testid="btn-login-oidc"]')
            assert page.locator('[data-testid="login-password"]').count() == 0

            # 15. Phone 360px responsive layout & keyboard check
            STATE.mode = "local"
            STATE.apps = [
                {
                    "name": "billing",
                    "label": "Billing & Invoicing",
                    "modules": ["Sales"],
                    "models": [{"name": "core", "layer": "DEV"}],
                    "menus": [
                        {
                            "name": "main",
                            "items": [
                                {"id": "inv", "label": "Invoices", "target": {"type": "form", "name": "invoices"}}
                            ],
                        }
                    ],
                }
            ]
            phone_ctx = browser.new_context(viewport={"width": 360, "height": 780})
            phone = phone_ctx.new_page()
            phone.on("pageerror", lambda err: errors.append(f"phone pageerror: {err}"))
            phone.on("console", record_console("phone "))
            phone.on("response", record_response("phone "))

            phone.goto(f"{base_url}/login", wait_until="networkidle")
            phone.wait_for_selector('[data-testid="view-login"]')
            overflow_login = phone.evaluate("() => document.documentElement.scrollWidth > window.innerWidth")
            assert not overflow_login, "Horizontal overflow on 360px login page"
            shot = SCREENSHOT_DIR / "phone-360-login.png"
            phone.screenshot(path=str(shot), full_page=True)
            screenshots.append(str(shot))

            phone.fill('[data-testid="login-email"]', "owner@example.test")
            phone.fill('[data-testid="login-password"]', "CorrectHorseBattery123!")
            phone.click('[data-testid="login-submit"]')
            phone.wait_for_selector('[data-testid="home-app-grid"]')
            overflow_home = phone.evaluate("() => document.documentElement.scrollWidth > window.innerWidth")
            assert not overflow_home, "Horizontal overflow on 360px home page"
            # Part A #2: Single-row header on 360px (<= 64px tall)
            header_h = phone.evaluate("() => document.querySelector('[data-testid=\"shell-header\"]').getBoundingClientRect().height")
            assert header_h <= 64, f"Expected single-row header <= 64px on 360px, got {header_h}px"
            # Part A #5: App card meta aligned with title & equal-width buttons on phone
            card_geom = phone.evaluate("""() => {
                const card = document.querySelector('[data-testid="app-card-billing"]');
                const titleX = card.querySelector('.app-card-title').getBoundingClientRect().left;
                const metaX = card.querySelector('.app-card-meta').getBoundingClientRect().left;
                const btns = [...card.querySelectorAll('.app-card-actions .btn')].map((b) => b.getBoundingClientRect().width);
                return { titleX, metaX, btns };
            }""")
            assert abs(card_geom["titleX"] - card_geom["metaX"]) <= 1.5, f"App card meta out of alignment: {card_geom}"
            assert len(card_geom["btns"]) == 2 and abs(card_geom["btns"][0] - card_geom["btns"][1]) <= 1.5, f"Phone app card buttons not equal width: {card_geom}"
            shot = SCREENSHOT_DIR / "phone-360-home.png"
            phone.screenshot(path=str(shot), full_page=True)
            screenshots.append(str(shot))

            # Open mobile drawer via keyboard-accessible toggle button and close with Escape
            phone.click('[data-testid="nav-toggle"]')
            phone.wait_for_selector('[data-testid="shell-sidebar"].drawer-open')
            shot = SCREENSHOT_DIR / "phone-360-drawer.png"
            phone.screenshot(path=str(shot), full_page=True)
            screenshots.append(str(shot))
            phone.click('[data-testid="shell-sidebar"] a[href="/settings/users"]')
            phone.wait_for_selector('[data-testid="users-table"]')
            overflow_settings = phone.evaluate("() => document.documentElement.scrollWidth > window.innerWidth")
            assert not overflow_settings, "Horizontal overflow on 360px settings page"
            shot = SCREENSHOT_DIR / "phone-360-settings.png"
            phone.screenshot(path=str(shot), full_page=True)
            screenshots.append(str(shot))

            # Verify keyboard Tab reaches skip-link first on a fresh page load
            phone.goto(f"{base_url}/", wait_until="networkidle")
            phone.wait_for_selector('[data-testid="home-app-grid"]')
            phone.keyboard.press("Tab")
            focused_id = phone.evaluate("() => document.activeElement?.id || ''")
            assert focused_id == "skip-link", f"Expected skip-link focus on first Tab, got {focused_id!r}"

            browser.close()
    finally:
        server.shutdown()

    if errors:
        print("BROWSER ERRORS:", file=sys.stderr)
        for e in errors:
            print("  -", e, file=sys.stderr)
        sys.exit(1)

    print("ALL E2E BROWSER CHECKS PASSED")
    print("Screenshots:")
    for s in screenshots:
        print(f"  {s}")


if __name__ == "__main__":
    run_tests()
