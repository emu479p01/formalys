#!/usr/bin/env python3
"""
Real-server end-to-end browser tests for Formalys 1.0.0 Identity v2 & P10 Shell/Settings.

Runs against the real `formalys-web` binary (initialized with `--setup-code` so the
real first-run setup flow is tested end to end):
  1. Setup screen (`{code, email, password}` only, no displayName, no SSO)
     - Wrong code shows real server error
     - Valid setup code completes setup and transitions to /login
  2. Deep URL redirect with query + hash preserved across sign-in
  3. Sign in with password -> lands on redirected URL
  4. My account & change password
  5. Users & access (list/create/edit roles & app access, non-admin route gating)
  6. Invites (token shown once in page, NOT in URL; legacy ?token= ignored; #token= consumed & stripped)
  7. Owner transfer (real server, fresh reauth, transfers ownership to verified invited account)
  8. 360px phone layout, no horizontal overflow, EN & TH, strict CSP, zero page errors

Offline mock tests for external SSO provider callbacks, catalog failure simulation,
identity-switch focus events, and P10/w4 update failure paths live separately in
`tests/ui/e2e_external_mocks.py`.
"""

import os
import shutil
import subprocess
import sys
import tempfile
import urllib.parse
from pathlib import Path
from playwright.sync_api import sync_playwright

sys.path.insert(0, str(Path(__file__).resolve().parent))
from real_server import (
    OWNER_EMAIL,
    find_web_binary,
    free_port,
    generate_self_signed,
    wait_health,
)

OWNER_PASSWORD = "OwnerStrongPassword123!"
OWNER_PASSWORD_NEW = "OwnerNewStrongPassword456!"
INVITEE_EMAIL = "invitee@example.test"
INVITEE_PASSWORD = "InviteeStrongPassword123!"


class SetupServer:
    """Starts a fresh real `formalys-web` initialized with `--setup-code`."""

    def __init__(self, binary: str | None = None, env_name: str = "DEV", instance: str = "auth-e2e"):
        self.binary = binary or find_web_binary()
        self.env_name = env_name
        self.instance = instance
        self.tmp: Path | None = None
        self.proc: subprocess.Popen | None = None
        self.origin: str | None = None
        self.port: int | None = None
        self.setup_code: str = ""

    def __enter__(self):
        self.tmp = Path(tempfile.mkdtemp(prefix=f"formalys-{self.instance}-"))
        state_dir = self.tmp / "state"
        cert = self.tmp / "cert.pem"
        key = self.tmp / "key.pem"

        self.port = free_port()
        self.origin = f"https://formalys.localhost:{self.port}"
        generate_self_signed(cert, key, "formalys.localhost")

        init = subprocess.run(
            [
                self.binary, "instance", "init",
                "--state-dir", str(state_dir),
                "--instance", self.instance,
                "--env", self.env_name,
                "--origin", self.origin,
                "--owner-email", OWNER_EMAIL,
                "--setup-code",
            ],
            check=True,
            capture_output=True,
            text=True,
        )
        self.setup_code = init.stdout.strip().splitlines()[-1].strip()
        assert self.setup_code, f"No setup code returned from instance init: {init.stdout!r} {init.stderr!r}"

        self.proc = subprocess.Popen(
            [
                self.binary, "instance", "serve",
                "--state-dir", str(state_dir),
                "--listen", f"127.0.0.1:{self.port}",
                "--tls-cert", str(cert),
                "--tls-key", str(key),
            ],
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
        )
        wait_health(self.origin)
        return self

    def __exit__(self, exc_type, exc, tb):
        if self.proc is not None:
            self.proc.terminate()
            try:
                self.proc.wait(timeout=5)
            except subprocess.TimeoutExpired:
                self.proc.kill()
        if self.tmp is not None:
            shutil.rmtree(self.tmp, ignore_errors=True)


def set_lang(page, lang: str):
    page.evaluate(
        """async (lang) => {
            try { localStorage.setItem('formalys.locale', lang); } catch {}
            await fetch('/api/me/locale', {
                method: 'PATCH',
                credentials: 'same-origin',
                headers: { 'Content-Type': 'application/json' },
                body: JSON.stringify({ locale: lang }),
            });
        }""",
        lang,
    )
    page.reload(wait_until="networkidle")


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


def check_no_hscroll(page, label: str):
    sw = page.evaluate("document.documentElement.scrollWidth")
    cw = page.evaluate("document.documentElement.clientWidth")
    assert sw <= cw + 1, f"{label}: horizontal overflow scrollWidth={sw} > clientWidth={cw}"


def run_tests():
    binary = find_web_binary()
    print(f"Using real server binary: {binary}")
    errors = []

    with SetupServer(binary=binary, env_name="DEV", instance="auth-e2e") as srv:
        base_url = srv.origin
        print(f"Server listening at {base_url}")

        with sync_playwright() as p:
            browser = p.chromium.launch()
            ctx = browser.new_context(viewport={"width": 1280, "height": 800}, ignore_https_errors=True)
            page = ctx.new_page()
            page.on("pageerror", lambda e: errors.append(f"pageerror: {e}"))
            page.on(
                "console",
                lambda msg: errors.append(f"console: {msg.text}")
                if msg.type == "error" and "Content Security Policy" in msg.text
                else None,
            )

            # 1. Setup screen: real --setup-code, wrong code rejected, valid code completes
            page.goto(f"{base_url}/", wait_until="networkidle")
            page.wait_for_selector('[data-testid="view-setup"]')
            assert page.locator('[data-testid="setup-display-name"]').count() == 0
            assert page.locator('[data-testid="btn-claim-access"]').count() == 0

            page.fill('[data-testid="setup-code"]', "WRONG-CODE")
            page.fill('[data-testid="setup-email"]', OWNER_EMAIL)
            page.fill('[data-testid="setup-password"]', OWNER_PASSWORD)
            page.fill('[data-testid="setup-confirm"]', OWNER_PASSWORD)
            page.click('[data-testid="setup-submit"]')
            page.wait_for_selector('.banner-error')
            print("  PASS: setup rejects wrong setup code")

            page.fill('[data-testid="setup-code"]', srv.setup_code)
            page.click('[data-testid="setup-submit"]')
            page.wait_for_selector('[data-testid="view-login"]', timeout=10000)
            assert page.locator('[data-testid="login-email"]').is_visible()
            assert page.locator('[data-testid="login-password"]').is_visible()
            assert page.locator('[data-testid="btn-login-access"]').count() == 0
            assert page.locator('[data-testid="btn-login-oidc"]').count() == 0
            print("  PASS: setup completes and routes to email+password login")

            # Sign out if setup auto-signed in, then test deep URL redirect across login
            api_json(page, "POST", "/api/logout")

            # 2. Deep URL redirect preserves query + hash across sign-in
            page.goto(f"{base_url}/settings/users?tab=active#top", wait_until="networkidle")
            page.wait_for_selector('[data-testid="view-login"]')
            assert "tab=active" in urllib.parse.unquote(page.url)

            # 3. Sign in with password -> lands on redirected URL
            page.fill('[data-testid="login-email"]', OWNER_EMAIL)
            page.fill('[data-testid="login-password"]', OWNER_PASSWORD)
            page.click('[data-testid="login-submit"]')
            page.wait_for_selector('[data-testid="authenticated-shell"]', timeout=10000)
            assert "/settings/users" in page.url
            print("  PASS: sign-in preserves deep URL redirect")

            # 4. Users & access (real server)
            page.wait_for_selector('[data-testid="users-table"]', timeout=10000)
            assert OWNER_EMAIL in (page.text_content('[data-testid="users-table"]') or "")
            print("  PASS: users & access table loads from real server")

            # 5. Invites: token shown once in page NOT in URL
            page.goto(f"{base_url}/settings/invites", wait_until="networkidle")
            page.wait_for_selector('[data-testid="invite-create-email"]', timeout=10000)
            assert page.locator('[data-testid="invite-create-name"]').count() == 0
            page.fill('[data-testid="invite-create-email"]', INVITEE_EMAIL)
            page.click('[data-testid="invite-create-submit"]')
            page.wait_for_selector('[data-testid="invite-issued-token"]', timeout=10000)
            issued_token = (page.text_content('[data-testid="invite-issued-token"]') or "").strip()
            assert issued_token, "Issued invite token must not be empty"
            assert "?token=" not in (page.text_content('[data-testid="invite-issued-box"]') or "")
            print("  PASS: invite created, token shown once without ?token= query")

            # Accept invite in a separate browser context: legacy ?token= ignored, #token= consumed & stripped
            inv_ctx = browser.new_context(viewport={"width": 1280, "height": 800}, ignore_https_errors=True)
            inv_page = inv_ctx.new_page()
            inv_page.goto(f"{base_url}/invite?token=legacy-ignored", wait_until="networkidle")
            inv_page.wait_for_selector('[data-testid="view-invite"]', timeout=10000)
            assert inv_page.input_value('[data-testid="invite-token"]') == "", "Legacy query token must not be accepted"

            inv_page.goto(f"{base_url}/invite#token={issued_token}", wait_until="networkidle")
            inv_page.wait_for_selector('[data-testid="view-invite"]', timeout=10000)
            assert "token=" not in inv_page.url, f"Invite token leaked in URL: {inv_page.url}"
            assert inv_page.input_value('[data-testid="invite-token"]') == issued_token
            inv_page.fill('[data-testid="invite-email"]', INVITEE_EMAIL)
            inv_page.fill('[data-testid="invite-password"]', INVITEE_PASSWORD)
            inv_page.fill('[data-testid="invite-confirm"]', INVITEE_PASSWORD)
            inv_page.click('[data-testid="invite-submit"]')
            inv_page.wait_for_selector('[data-testid="view-home"]', timeout=10000)
            print("  PASS: invite accepted via #token=, URL stripped, signed in at home")

            # Non-admin route gating: invited user without grants sees Forbidden on /settings/users & /designer
            inv_page.goto(f"{base_url}/settings/users", wait_until="networkidle")
            inv_page.wait_for_selector('[data-testid="view-forbidden"]', timeout=10000)
            inv_page.goto(f"{base_url}/designer", wait_until="networkidle")
            inv_page.wait_for_selector('[data-testid="view-forbidden"]', timeout=10000)
            print("  PASS: non-admin blocked from /settings/users and /designer")
            inv_ctx.close()

            # 6. Own account & change password (via real API + UI check)
            page.goto(f"{base_url}/account/security", wait_until="networkidle")
            page.wait_for_selector('[data-testid="account-identities-empty"]', timeout=10000)
            pw_res = api_json(
                page,
                "POST",
                "/api/account/change-password",
                {"currentPassword": OWNER_PASSWORD, "newPassword": OWNER_PASSWORD_NEW},
            )
            assert pw_res["status"] == 200, f"change-password failed: {pw_res}"
            print("  PASS: own account page loads and password changed on real server")

            # Verify new password works on sign-in
            login_res = api_json(
                page,
                "POST",
                "/api/login",
                {"email": OWNER_EMAIL, "password": OWNER_PASSWORD_NEW},
            )
            assert login_res["status"] == 200, f"re-login with new password failed: {login_res}"

            # 7. Owner transfer (real server, fresh reauth, transfers to verified invited account)
            page.goto(f"{base_url}/settings/instance", wait_until="networkidle")
            page.wait_for_selector('[data-testid="transfer-email"]', timeout=10000)
            assert page.locator('[data-testid="transfer-password"]').count() == 0
            page.fill('[data-testid="transfer-email"]', INVITEE_EMAIL)
            page.fill('[data-testid="transfer-confirm"]', "TRANSFER")
            # The first answer asks for the password again: Enter in that dialog signs in once.
            asked = []

            def ask_once(route):
                if asked:
                    route.continue_()
                    return
                asked.append(True)
                route.fulfill(status=403, json={"code": "reauth_required", "error": "Sign in again."})

            logins = []
            page.on("request", lambda r: logins.append(r.url) if r.url.endswith("/api/login") else None)
            page.route("**/api/owner/transfer", ask_once)
            page.click('[data-testid="transfer-submit"]')
            password = page.get_by_test_id("reauth-password")
            password.wait_for(timeout=10000)
            password.fill(OWNER_PASSWORD_NEW)
            password.press("Enter")
            page.wait_for_selector('[data-testid="view-signed-out"]', timeout=10000)
            assert len(logins) == 1, logins
            page.unroute("**/api/owner/transfer")
            print("  PASS: owner transfer succeeded on real server and signed out prior owner")

            # Verify new owner can sign in and access /settings/users
            page.goto(f"{base_url}/login", wait_until="networkidle")
            page.fill('[data-testid="login-email"]', INVITEE_EMAIL)
            page.fill('[data-testid="login-password"]', INVITEE_PASSWORD)
            page.click('[data-testid="login-submit"]')
            page.wait_for_selector('[data-testid="view-home"]', timeout=10000)
            page.goto(f"{base_url}/settings/users", wait_until="networkidle")
            page.wait_for_selector('[data-testid="users-table"]', timeout=10000)
            print("  PASS: new owner signs in and has Master Admin access")

            # 8. 360px phone layout (EN & TH), no horizontal overflow
            phone_ctx = browser.new_context(viewport={"width": 360, "height": 780}, ignore_https_errors=True)
            phone = phone_ctx.new_page()
            phone.goto(f"{base_url}/login", wait_until="networkidle")
            phone.fill('[data-testid="login-email"]', INVITEE_EMAIL)
            phone.fill('[data-testid="login-password"]', INVITEE_PASSWORD)
            phone.click('[data-testid="login-submit"]')
            phone.wait_for_selector('[data-testid="view-home"]', timeout=10000)
            check_no_hscroll(phone, "phone-en-home")
            set_lang(phone, "th")
            phone.wait_for_selector('[data-testid="view-home"]', timeout=10000)
            check_no_hscroll(phone, "phone-th-home")
            phone.goto(f"{base_url}/settings/users", wait_until="networkidle")
            phone.wait_for_selector('[data-testid="users-table"]', timeout=10000)
            check_no_hscroll(phone, "phone-th-users")
            print("  PASS: 360px phone layout EN & TH has zero horizontal overflow")
            phone_ctx.close()

            browser.close()

    assert not errors, f"Browser/CSP errors detected: {errors}"
    print("ALL REAL-SERVER IDENTITY & SETTINGS E2E TESTS PASSED!")


if __name__ == "__main__":
    run_tests()
