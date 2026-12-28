#!/usr/bin/env python3
"""
Offline end-to-end browser tests for Formalys 1.0.0 Identity v2 & P10 Shell/Settings.

Uses a STRICT P1-contract mock server (`deny_unknown_fields`, exact required fields,
plain-text 422 deserialization errors, `SECONDS-HEX32` update ID validation) to test:
  - Setup (`{code,email,password}` only, no displayName, no SSO)
  - Login (email+password always; Cloudflare/SSO buttons conditional on signIn; unlinked SSO message)
  - System Settings > Sign-in (Master Admin only: off by default, save -> test -> enable -> disable, reauth)
  - My account (linked identities, link after password confirmation, unlink)
  - Users (allow-sso-link with expected email & 7-day expiry, admin unlink, catalog error surfacing, 360px cards)
  - Invites (`{email}` only, token shown once in page NEVER in URL, accept `{token,email,password}`, URL strip)
  - Owner transfer (`{email}` only + fresh sign-in reauth)
  - Updates (`SECONDS-HEX32` header, `{version, if_current, confirm: true}` switch payloads)
  - Route gating (non-admin blocked from /settings/* and /designer/*)
  - Identity switch detection on visibilitychange/focus
  - Modal focus trap, 360px aria-expanded, login redirect query+hash preservation
  - Viewport-only screenshots (desktop + 360px, EN + TH) of setup, login, sign-in settings, account linking
"""

import json
import os
import re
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
SCREENSHOT_DIR = Path(os.environ.get("FORMALYS_UI_SCREENSHOTS", "/tmp/formalys-ui-r3-screenshots"))
UPDATE_ID_RE = re.compile(r"^\d+-[0-9a-f]{32}$")


def strict_check(body, allowed_keys, required_keys=()):
    if not isinstance(body, dict):
        return "Failed to deserialize JSON body: expected JSON object"
    unknown = set(body.keys()) - set(allowed_keys)
    if unknown:
        first = sorted(unknown)[0]
        return f"Failed to deserialize JSON body: unknown field `{first}`"
    missing = [k for k in required_keys if k not in body or body[k] is None]
    if missing:
        return f"Failed to deserialize JSON body: missing field `{missing[0]}`"
    return None


class MockState:
    def __init__(self):
        self.reset()

    def reset(self):
        self.instance = "acme-core"
        self.env = "DEV"
        self.setup_required = True
        self.setup_code = "SETUP-9876"
        self.user = None
        self.locale = "en"
        self.apps = []
        self.forms = []
        self.meta_error_status = None
        self.catalog_error = False
        self.updates_missing = False
        self.require_reauth = False
        self.nav_prefs = {"favorites": [], "recent": []}
        self.access_assertion_present = False
        self.access_unlinked = False
        self.policy = {
            "password": True,
            "access": {"enabled": False, "issuer": None, "aud": None, "tested": False},
            "oidc": {"enabled": False, "issuer": None, "clientId": None, "secretSet": False, "tested": False},
        }
        self.identities = []
        self.next_identity_id = 10
        self.link_intent = None
        self.users = [
            {
                "id": 1,
                "email": "owner@example.test",
                "displayName": "Instance Owner",
                "enabled": True,
                "isMasterAdmin": True,
                "isPrimaryOwner": True,
                "roles": ["FW_SystemAdminRole"],
                "appAccess": [],
                "identities": [],
                "ssoLinkAllow": None,
            },
            {
                "id": 2,
                "email": "viewer@example.test",
                "displayName": "Read Only Member",
                "enabled": True,
                "isMasterAdmin": False,
                "roles": [],
                "appAccess": [],
                "identities": [
                    {"id": 99, "provider": "oidc", "issuer": "https://idp.example.test", "email": "viewer@corp.example"}
                ],
                "ssoLinkAllow": None,
            },
        ]
        self.next_user_id = 3
        self.invite_tokens = {"inv-token-2026": "newbie@example.test"}
        self.update_actions = []
        self.owner_transferred_to = None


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

    def _send_text(self, status, text):
        self._send(status, text, "text/plain; charset=utf-8")

    def _read_json(self):
        length = int(self.headers.get("Content-Length", "0"))
        if length == 0:
            return {}
        return json.loads(self.rfile.read(length).decode("utf-8"))

    def do_GET(self):
        parsed = urllib.parse.urlparse(self.path)
        path = parsed.path

        if path == "/favicon.ico":
            self._send(200, (WEB_DIR / "assets/favicon.png").read_bytes(), "image/png")
            return

        if path.startswith("/ui/"):
            rel = path[len("/ui/"):]
            target = (WEB_DIR / rel).resolve()
            if not str(target).startswith(str(WEB_DIR.resolve())) or not target.is_file():
                self._send_json(404, {"code": "not_found", "error": "Not found"})
                return
            ct = "text/css; charset=utf-8" if rel.endswith(".css") else ("image/png" if rel.endswith(".png") else "text/javascript; charset=utf-8")
            self._send(200, target.read_bytes(), ct)
            return

        if path == "/api/context":
            self._send_json(200, {"instance": STATE.instance, "env": STATE.env, "origin": "https://forms.example.test"})
            return

        if path == "/api/health":
            self._send_json(200, {"ok": True})
            return

        if path == "/api/setup/status":
            self._send_json(
                200,
                {
                    "required": STATE.setup_required,
                    "branding": {"title": "Formalys"},
                    "signIn": {
                        "password": True,
                        "access": bool(STATE.policy["access"]["enabled"] and STATE.access_assertion_present),
                        "oidc": bool(STATE.policy["oidc"]["enabled"]),
                    },
                },
            )
            return

        if path == "/api/auth/oidc/start":
            if not STATE.policy["oidc"]["enabled"]:
                self._send_json(409, {"code": "sso_disabled", "error": "SSO is disabled"})
                return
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
                self._send_json(STATE.meta_error_status, {"code": "service_unavailable", "error": "Metadata store temporarily unavailable"})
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

        if path == "/api/system/sign-in-policy":
            if not STATE.user:
                self._send_json(401, {"code": "unauthenticated", "error": "Sign in to continue"})
                return
            if not STATE.user.get("isMasterAdmin"):
                self._send_json(403, {"code": "forbidden", "error": "Master Admin required"})
                return
            self._send_json(200, STATE.policy)
            return

        if path == "/api/account/identities":
            if not STATE.user:
                self._send_json(401, {"code": "unauthenticated", "error": "Sign in to continue"})
                return
            self._send_json(200, {"identities": STATE.identities})
            return

        if path == "/api/system/security/users":
            if not STATE.user:
                self._send_json(401, {"code": "unauthenticated", "error": "Sign in to continue"})
                return
            if not STATE.user.get("isMasterAdmin"):
                self._send_json(403, {"code": "forbidden", "error": "Forbidden"})
                return
            self._send_json(200, {"data": STATE.users})
            return

        if path == "/api/system/security/catalog":
            if STATE.catalog_error:
                self._send_json(500, {"code": "catalog_error", "error": "Security catalog failed to load"})
                return
            self._send_json(
                200,
                {
                    "roles": [{"name": "SalesClerk", "label": "Sales Clerk"}],
                    "apps": [{"name": a["name"], "label": a["label"]} for a in STATE.apps],
                },
            )
            return

        if path in ("/api/system/security/customize-review", "/api/system/security/access-revocations"):
            self._send_json(200, {"data": []})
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
                            "models": [{"name": "core", "layer": "DEV", "source": "db", "revision": "rev0001abcdef", "licenseStatus": {"status": "none"}}],
                        }
                        for a in STATE.apps
                    ],
                },
            )
            return

        if path == "/api/system/info":
            self._send_json(
                200,
                {
                    "version": "1.3.0",
                    "backupSchemaVersion": 11,
                    "startedAt": 1760000000,
                    "uptimeSeconds": 9045,
                    "deployment": "compose",
                    "os": "linux",
                    "arch": "x86_64",
                    "cpus": 4,
                    "memory": {"total": 8589934592, "available": 5368709120},
                    "sqliteVersion": "3.46.0",
                    "timezone": "Asia/Bangkok",
                },
            )
            return

        if path == "/api/system/storage":
            self._send_json(
                200,
                {
                    "usage": {"dataDb": 4096, "liveFiles": 0, "archive": 0, "backups": 0},
                    "filesystem": {"data": {"total": 107374182400, "free": 64424509440}},
                },
            )
            return

        if path == "/api/system/database/diagnostics":
            self._send_json(
                200,
                {
                    "data": {
                        "quickCheck": ["ok"],
                        "foreignKeyViolations": 0,
                        "journalMode": "wal",
                        "busyTimeoutMs": 5000,
                        "pageCount": 64,
                        "pageSize": 4096,
                        "freelistCount": 2,
                        "bytes": 262144,
                        "reclaimableBytes": 8192,
                        "walBytes": 16384,
                    },
                    "tables": [
                        {"name": "Invoice", "rows": 120, "bytes": 49152},
                        {"name": "FW_AuthAudit", "rows": 45, "bytes": 16384},
                    ],
                    "checkedAt": 1760009000,
                    "durationMs": 12,
                },
            )
            return

        if path == "/api/system/backups":
            self._send_json(
                200,
                {
                    "backups": [
                        {
                            "name": "formalys-20261224T120000Z",
                            "createdAt": 1766577600,
                            "bytes": 524288,
                            "format": 2,
                            "readable": True,
                            "fieldKeyMatches": True,
                            "keyMatches": True,
                            "sameInstance": True,
                            "lastVerified": {"at": 1766577660, "ok": True},
                        }
                    ],
                    "job": None,
                    "filesystem": {"total": 107374182400, "free": 64424509440},
                    "estimateBytes": 524288,
                    "restore": {"available": True, "reason": None},
                },
            )
            return

        if path == "/api/updates":
            if STATE.updates_missing:
                self._send_json(404, {"code": "not_found", "error": "Runner update socket not configured"})
                return
            self._send_json(
                200,
                {
                    "runner": "online",
                    "current": "1.0.0",
                    "previous": {"version": "0.9.9", "source": "release", "eligible": True},
                    "highest_healthy": "1.0.0",
                    "latest": {"version": "1.0.1"},
                    "staged": [
                        {"version": "1.0.1", "source": "fetch", "eligible": True},
                        {"version": "0.9.8", "source": "upload", "eligible": False},
                    ],
                    "last_switch": None,
                    "job": None,
                    "now": 1760000000,
                },
            )
            return

        if path.startswith("/api/"):
            self._send_json(404, {"code": "not_found", "error": "Not found"})
            return

        self._send(200, (WEB_DIR / "shell.html").read_bytes(), "text/html; charset=utf-8")

    def do_PUT(self):
        path = urllib.parse.urlparse(self.path).path
        if path == "/api/system/sign-in-policy":
            if not STATE.user or not STATE.user.get("isMasterAdmin"):
                self._send_json(403, {"code": "forbidden", "error": "Master Admin required"})
                return
            if STATE.require_reauth:
                self._send_json(403, {"code": "reauth_required", "error": "Sign in again to confirm"})
                return
            body = self._read_json()
            err = strict_check(body, {"access", "oidc"})
            if err:
                self._send_text(422, err)
                return
            if "access" in body and body["access"] is not None:
                err = strict_check(body["access"], {"enabled", "issuer", "aud"})
                if err:
                    self._send_text(422, err)
                    return
                acc = body["access"]
                if "issuer" in acc:
                    STATE.policy["access"]["issuer"] = acc["issuer"]
                    STATE.policy["access"]["tested"] = False
                if "aud" in acc:
                    STATE.policy["access"]["aud"] = acc["aud"]
                    STATE.policy["access"]["tested"] = False
                if "enabled" in acc:
                    if acc["enabled"] and not STATE.policy["access"]["tested"]:
                        self._send_json(409, {"code": "test_required", "error": "Test the connection before enabling"})
                        return
                    STATE.policy["access"]["enabled"] = bool(acc["enabled"])
            if "oidc" in body and body["oidc"] is not None:
                err = strict_check(body["oidc"], {"enabled", "issuer", "clientId", "clientSecret"})
                if err:
                    self._send_text(422, err)
                    return
                oidc = body["oidc"]
                if "issuer" in oidc:
                    STATE.policy["oidc"]["issuer"] = oidc["issuer"]
                    STATE.policy["oidc"]["tested"] = False
                if "clientId" in oidc:
                    STATE.policy["oidc"]["clientId"] = oidc["clientId"]
                    STATE.policy["oidc"]["tested"] = False
                if "clientSecret" in oidc:
                    if not oidc["clientSecret"]:
                        self._send_json(400, {"code": "invalid_secret", "error": "Enter a client secret"})
                        return
                    STATE.policy["oidc"]["secretSet"] = True
                    STATE.policy["oidc"]["tested"] = False
                if "enabled" in oidc:
                    if oidc["enabled"] and not STATE.policy["oidc"]["tested"]:
                        self._send_json(409, {"code": "test_required", "error": "Test the connection before enabling"})
                        return
                    STATE.policy["oidc"]["enabled"] = bool(oidc["enabled"])
            self._send_json(200, STATE.policy)
            return

        if path.startswith("/api/navigation/favorites/"):
            self._send_json(200, {"ok": True})
            return

        self._send_json(404, {"code": "not_found", "error": "Not found"})

    def do_POST(self):
        path = urllib.parse.urlparse(self.path).path

        if path == "/api/setup/complete":
            body = self._read_json()
            err = strict_check(body, {"code", "email", "password"}, ("code", "email", "password"))
            if err:
                self._send_text(422, err)
                return
            if body.get("code") != STATE.setup_code:
                self._send_json(403, {"code": "invalid_code", "error": "The setup code is not valid"})
                return
            STATE.setup_required = False
            self._send_json(200, {"ok": True})
            return

        if path == "/api/login":
            body = self._read_json()
            err = strict_check(body, {"email", "password", "username", "key"})
            if err:
                self._send_text(422, err)
                return
            email = body.get("email", "")
            pw = body.get("password", "")
            if email == "owner@example.test" and pw == "CorrectHorseBattery123!":
                STATE.require_reauth = False
                STATE.user = {
                    "id": 1,
                    "email": "owner@example.test",
                    "displayName": "Instance Owner",
                    "roles": ["FW_SystemAdminRole"],
                    "isMasterAdmin": True,
                    "isPrimaryOwner": True,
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
            self._send_json(401, {"code": "unauthenticated", "error": "Invalid email or password"})
            return

        if path == "/api/auth/access/session":
            body = self._read_json()
            err = strict_check(body, set())
            if err:
                self._send_text(422, err)
                return
            if not STATE.policy["access"]["enabled"]:
                self._send_json(409, {"code": "sso_disabled", "error": "SSO is disabled"})
                return
            if STATE.user and STATE.link_intent == "access":
                STATE.link_intent = None
                nid = STATE.next_identity_id
                STATE.next_identity_id += 1
                STATE.identities.append({
                    "id": nid,
                    "provider": "access",
                    "issuer": STATE.policy["access"]["issuer"] or "https://team.cloudflareaccess.com",
                    "email": STATE.user["email"],
                })
                self._send_json(200, {"ok": True})
                return
            if STATE.access_unlinked:
                self._send_json(403, {"code": "sso_unlinked", "error": "Sign in with a password and link this identity"})
                return
            STATE.user = {
                "id": 1,
                "email": "owner@example.test",
                "displayName": "Instance Owner",
                "roles": ["FW_SystemAdminRole"],
                "isMasterAdmin": True,
                "isPrimaryOwner": True,
                "capabilities": {"designer": True, "maintenance": True, "securityAdmin": True, "myAccount": True},
            }
            self._send_json(200, {"ok": True})
            return

        if path == "/api/logout":
            STATE.user = None
            self._send_json(200, {"ok": True})
            return

        if path == "/api/invites":
            if not STATE.user or not STATE.user.get("isMasterAdmin"):
                self._send_json(403, {"code": "forbidden", "error": "Master Admin required"})
                return
            body = self._read_json()
            err = strict_check(body, {"email"}, ("email",))
            if err:
                self._send_text(422, err)
                return
            token = "one-time-invite-xyz"
            STATE.invite_tokens[token] = body["email"]
            self._send_json(200, {"ok": True, "email": body["email"], "token": token})
            return

        if path == "/api/invites/accept":
            body = self._read_json()
            err = strict_check(body, {"token", "email", "password"}, ("token", "email", "password"))
            if err:
                self._send_text(422, err)
                return
            expected = STATE.invite_tokens.get(body["token"])
            if not expected or expected.lower() != body["email"].strip().lower():
                self._send_json(403, {"code": "invalid_invite", "error": "The invite is not valid"})
                return
            self._send_json(200, {"ok": True})
            return

        if path == "/api/owner/transfer":
            if not STATE.user or not STATE.user.get("isMasterAdmin"):
                self._send_json(403, {"code": "forbidden", "error": "Master Admin required"})
                return
            if STATE.require_reauth:
                self._send_json(403, {"code": "reauth_required", "error": "Sign in again to confirm"})
                return
            body = self._read_json()
            err = strict_check(body, {"email"}, ("email",))
            if err:
                self._send_text(422, err)
                return
            STATE.owner_transferred_to = body["email"]
            self._send_json(200, {"ok": True})
            return

        if path == "/api/system/sign-in-policy/test":
            if not STATE.user or not STATE.user.get("isMasterAdmin"):
                self._send_json(403, {"code": "forbidden", "error": "Master Admin required"})
                return
            if STATE.require_reauth:
                self._send_json(403, {"code": "reauth_required", "error": "Sign in again to confirm"})
                return
            body = self._read_json()
            err = strict_check(body, {"provider"}, ("provider",))
            if err:
                self._send_text(422, err)
                return
            prov = body["provider"]
            if prov not in ("access", "oidc"):
                self._send_json(400, {"code": "invalid_provider", "error": "Unknown provider"})
                return
            STATE.policy[prov]["tested"] = True
            self._send_json(200, {"ok": True, "provider": prov})
            return

        if path == "/api/account/identities/link":
            if not STATE.user:
                self._send_json(401, {"code": "unauthenticated", "error": "Sign in to continue"})
                return
            body = self._read_json()
            err = strict_check(body, {"password", "provider"}, ("password", "provider"))
            if err:
                self._send_text(422, err)
                return
            if body["password"] != "CorrectHorseBattery123!":
                self._send_json(401, {"code": "unauthenticated", "error": "Invalid password"})
                return
            prov = body["provider"]
            if not STATE.policy[prov]["enabled"]:
                self._send_json(409, {"code": "sso_disabled", "error": "SSO is disabled"})
                return
            STATE.link_intent = prov
            nxt = "/api/auth/oidc/start?link=1" if prov == "oidc" else "/api/auth/access/session"
            self._send_json(200, {"ok": True, "next": nxt})
            return

        m_allow = re.match(r"^/api/system/security/users/(\d+)/allow-sso-link$", path)
        if m_allow:
            if not STATE.user or not STATE.user.get("isMasterAdmin"):
                self._send_json(403, {"code": "forbidden", "error": "Master Admin required"})
                return
            if STATE.require_reauth:
                self._send_json(403, {"code": "reauth_required", "error": "Sign in again to confirm"})
                return
            body = self._read_json()
            err = strict_check(body, {"email"}, ("email",))
            if err:
                self._send_text(422, err)
                return
            uid = int(m_allow.group(1))
            for u in STATE.users:
                if u["id"] == uid:
                    u["ssoLinkAllow"] = {"expectedEmail": body["email"], "expiresAt": "2026-12-29T00:00:00Z", "usedAt": None}
            self._send_json(200, {"ok": True})
            return

        if path in ("/api/updates/check", "/api/updates/fetch", "/api/updates/apply", "/api/updates/rollback"):
            upd_id = self.headers.get("X-Formalys-Update-Id", "")
            if not UPDATE_ID_RE.match(upd_id):
                self._send_json(400, {"code": "bad_request", "error": f"Invalid X-Formalys-Update-Id: {upd_id}"})
                return
            body = self._read_json()
            if path == "/api/updates/check":
                err = strict_check(body, set())
            elif path == "/api/updates/fetch":
                err = strict_check(body, {"version"}, ("version",))
            else:
                err = strict_check(body, {"version", "if_current", "confirm"}, ("version", "if_current", "confirm"))
                if not err and body.get("confirm") is not True:
                    err = "confirm must be true"
            if err:
                self._send_text(422, err)
                return
            STATE.update_actions.append((path, body, upd_id))
            self._send_json(202, {"state": "queued"})
            return

        if path == "/api/navigation/recent":
            body = self._read_json()
            STATE.nav_prefs["recent"].insert(0, body)
            self._send_json(200, {"ok": True})
            return

        self._send_json(404, {"code": "not_found", "error": "Not found"})

    def do_PATCH(self):
        path = urllib.parse.urlparse(self.path).path
        if path == "/api/me/locale":
            body = self._read_json()
            err = strict_check(body, {"locale"}, ("locale",))
            if err:
                self._send_text(422, err)
                return
            STATE.locale = body["locale"]
            self._send_json(200, {"ok": True, "locale": STATE.locale})
            return
        self._send_json(404, {"code": "not_found", "error": "Not found"})

    def do_DELETE(self):
        path = urllib.parse.urlparse(self.path).path
        m_own = re.match(r"^/api/account/identities/(\d+)$", path)
        if m_own:
            if not STATE.user:
                self._send_json(401, {"code": "unauthenticated", "error": "Sign in to continue"})
                return
            iid = int(m_own.group(1))
            STATE.identities = [x for x in STATE.identities if x["id"] != iid]
            self._send_json(200, {"ok": True})
            return

        m_admin = re.match(r"^/api/system/security/users/(\d+)/identities/(\d+)$", path)
        if m_admin:
            if not STATE.user or not STATE.user.get("isMasterAdmin"):
                self._send_json(403, {"code": "forbidden", "error": "Master Admin required"})
                return
            uid, iid = int(m_admin.group(1)), int(m_admin.group(2))
            for u in STATE.users:
                if u["id"] == uid:
                    u["identities"] = [x for x in u.get("identities", []) if x["id"] != iid]
            self._send_json(200, {"ok": True})
            return

        self._send_json(404, {"code": "not_found", "error": "Not found"})


def capture(page, name, screenshots):
    shot = SCREENSHOT_DIR / f"{name}.png"
    page.screenshot(path=str(shot), full_page=False)
    screenshots.append(str(shot))


def set_lang(page, lang):
    # Works on both auth pages (topbar select) and authenticated pages (account menu)
    if page.locator('[data-testid="account-menu-trigger"]').count() > 0:
        page.click('[data-testid="account-menu-trigger"]')
        page.wait_for_selector('[data-testid="account-menu"]:not([hidden])')
        page.select_option('[data-testid="language-switcher"]', lang)
        page.wait_for_function(f"() => document.documentElement.lang === '{lang}'")
    else:
        page.select_option('[data-testid="language-switcher"]', lang)
        page.wait_for_function(f"() => document.documentElement.lang === '{lang}'")


def run_tests():
    SCREENSHOT_DIR.mkdir(parents=True, exist_ok=True)
    server = ThreadingHTTPServer(("127.0.0.1", 0), MockServerHandler)
    port = server.server_address[1]
    base_url = f"http://127.0.0.1:{port}"
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()

    errors = []
    screenshots = []

    def attach(page, prefix=""):
        def on_console(msg):
            if msg.type != "error":
                return
            if msg.text.startswith("Failed to load resource: the server responded with a status of "):
                return
            errors.append(f"{prefix}console.error: {msg.text}")

        def on_response(res):
            if "/ui/" in res.url and res.status >= 400:
                errors.append(f"{prefix}asset {res.status}: {res.url}")

        page.on("pageerror", lambda err: errors.append(f"{prefix}pageerror: {err}"))
        page.on("console", on_console)
        page.on("response", on_response)

    try:
        with sync_playwright() as p:
            browser = p.chromium.launch()
            ctx = browser.new_context(viewport={"width": 1280, "height": 800})
            page = ctx.new_page()
            attach(page, "desktop ")

            # 1. Setup screen (P10 #2 + Identity v2: {code, email, password} only, no displayName, no SSO)
            page.goto(f"{base_url}/", wait_until="networkidle")
            page.wait_for_selector('[data-testid="view-setup"]')
            assert page.locator('[data-testid="setup-display-name"]').count() == 0
            assert page.locator('[data-testid="btn-claim-access"]').count() == 0
            capture(page, "desktop-en-setup", screenshots)
            set_lang(page, "th")
            capture(page, "desktop-th-setup", screenshots)
            set_lang(page, "en")

            # Wrong code shows real server error
            page.fill('[data-testid="setup-code"]', "WRONG")
            page.fill('[data-testid="setup-email"]', "owner@example.test")
            page.fill('[data-testid="setup-password"]', "CorrectHorseBattery123!")
            page.fill('[data-testid="setup-confirm"]', "CorrectHorseBattery123!")
            page.click('[data-testid="setup-submit"]')
            page.wait_for_selector('.banner-error')

            # Valid setup -> transitions to /login
            page.fill('[data-testid="setup-code"]', STATE.setup_code)
            page.click('[data-testid="setup-submit"]')
            page.wait_for_selector('[data-testid="view-login"]')
            # Default: SSO off -> password form visible, no Cloudflare/SSO buttons!
            assert page.locator('[data-testid="login-email"]').is_visible()
            assert page.locator('[data-testid="login-password"]').is_visible()
            assert page.locator('[data-testid="btn-login-access"]').count() == 0
            assert page.locator('[data-testid="btn-login-oidc"]').count() == 0
            capture(page, "desktop-en-login", screenshots)
            set_lang(page, "th")
            capture(page, "desktop-th-login", screenshots)
            set_lang(page, "en")

            # 2. P10 #21: unauthenticated visit to deep URL with query+hash preserves full redirect
            page.goto(f"{base_url}/app/billing/form/invoices?tab=open#row-5", wait_until="networkidle")
            page.wait_for_selector('[data-testid="view-login"]')
            assert "tab%3Dopen" in page.url or "tab=open" in urllib.parse.unquote(page.url)

            # 3. Sign in with password -> lands on redirected URL (or Home)
            page.fill('[data-testid="login-email"]', "owner@example.test")
            page.fill('[data-testid="login-password"]', "CorrectHorseBattery123!")
            page.click('[data-testid="login-submit"]')
            page.wait_for_selector('[data-testid="authenticated-shell"]')
            assert "/app/billing/form/invoices?tab=open#row-5" in page.url

            # 4. System Settings > Sign-in (Master Admin only, off by default, test before enable, reauth)
            page.goto(f"{base_url}/settings/sign-in", wait_until="networkidle")
            page.wait_for_selector('[data-testid="signin-card-access"]')
            assert page.locator('[data-testid="signin-access-toggle"]').is_disabled()
            assert page.locator('[data-testid="signin-oidc-toggle"]').is_disabled()
            assert "password sign-in always stays available" in page.text_content('[data-testid="settings-panel-sign-in"]').lower()

            # Configure Cloudflare Access -> Save (triggers reauth modal!) -> Test -> Enable
            STATE.require_reauth = True
            page.fill('[data-testid="signin-access-issuer"]', "https://team.cloudflareaccess.com")
            page.fill('[data-testid="signin-access-aud"]', "aud-tag-123")
            page.click('[data-testid="signin-access-save"]')
            page.wait_for_selector('[data-testid="reauth-password"]')
            page.fill('[data-testid="reauth-password"]', "CorrectHorseBattery123!")
            page.click('[data-testid="reauth-submit"]')
            page.wait_for_selector('[data-testid="reauth-password"]', state="detached")
            # Still disabled until tested!
            assert page.locator('[data-testid="signin-access-toggle"]').is_disabled()

            # Test connection -> now Enable becomes enabled!
            page.click('[data-testid="signin-access-test"]')
            page.wait_for_function("() => !document.querySelector('[data-testid=\"signin-access-toggle\"]')?.disabled")
            page.click('[data-testid="signin-access-toggle"]')
            page.wait_for_function("() => document.querySelector('[data-testid=\"signin-access-status\"]')?.textContent === 'Enabled'")

            # Also configure & enable OIDC
            page.fill('[data-testid="signin-oidc-issuer"]', "https://idp.example.test")
            page.fill('[data-testid="signin-oidc-client-id"]', "formalys-web")
            page.fill('[data-testid="signin-oidc-secret"]', "super-secret-value")
            page.click('[data-testid="signin-oidc-save"]')
            page.wait_for_function("() => !document.querySelector('[data-testid=\"signin-oidc-test\"]')?.disabled")
            page.click('[data-testid="signin-oidc-test"]')
            page.wait_for_function("() => !document.querySelector('[data-testid=\"signin-oidc-toggle\"]')?.disabled")
            page.click('[data-testid="signin-oidc-toggle"]')
            page.wait_for_function("() => document.querySelector('[data-testid=\"signin-oidc-status\"]')?.textContent === 'Enabled'")
            capture(page, "desktop-en-sign-in-settings", screenshots)
            set_lang(page, "th")
            page.wait_for_selector('[data-testid="signin-card-access"]')
            capture(page, "desktop-th-sign-in-settings", screenshots)
            set_lang(page, "en")
            page.wait_for_selector('[data-testid="signin-card-access"]')

            # 5. My account: link Access identity after password confirmation, then unlink
            page.click('[data-testid="account-menu-trigger"]')
            page.wait_for_selector('[data-testid="account-menu-my-account"]')
            page.click('[data-testid="account-menu-my-account"]')
            page.wait_for_selector('[data-testid="view-my-account"]')
            page.select_option('[data-testid="link-provider-select"]', "access")
            page.fill('[data-testid="link-confirm-password"]', "CorrectHorseBattery123!")
            page.click('[data-testid="link-submit-btn"]')
            page.wait_for_selector('[data-testid="account-identities-table"]')
            capture(page, "desktop-en-account-linking", screenshots)
            set_lang(page, "th")
            page.wait_for_selector('[data-testid="account-identities-table"]')
            capture(page, "desktop-th-account-linking", screenshots)
            set_lang(page, "en")
            page.wait_for_selector('[data-testid="account-identities-table"]')

            # Unlink own identity
            page.click('[data-testid="btn-unlink-identity-10"]')
            page.wait_for_selector('[data-testid="modal-confirm"]')
            # Verify P10 #18 modal focus trap wraps at both ends (forward Tab & Shift+Tab)
            for _ in range(6):
                page.keyboard.press("Tab")
                assert page.evaluate("() => Boolean(document.activeElement?.closest('.modal-card'))"), "Tab focus escaped modal dialog"
            for _ in range(6):
                page.keyboard.press("Shift+Tab")
                assert page.evaluate("() => Boolean(document.activeElement?.closest('.modal-card'))"), "Shift+Tab focus escaped modal dialog"
            page.click('[data-testid="modal-confirm"]')
            page.wait_for_selector('[data-testid="account-identities-empty"]')

            # 6. Users: allow SSO link (expected email + state & expiry), admin unlink, catalog error (P10 #12)
            STATE.catalog_error = True
            page.goto(f"{base_url}/settings/users", wait_until="networkidle")
            page.wait_for_selector('[data-testid="users-table"]')
            assert "Security catalog failed to load" in page.text_content('[data-testid="settings-panel-users"]')
            STATE.catalog_error = False

            page.click('[data-testid="btn-allow-sso-2"]')
            page.wait_for_selector('[data-testid="allow-sso-email"]')
            page.fill('[data-testid="allow-sso-email"]', "viewer@corp.example")
            page.click('[data-testid="allow-sso-submit"]')
            page.wait_for_selector('[data-testid="user-sso-allow-2"]')
            assert "viewer@corp.example" in page.text_content('[data-testid="user-sso-allow-2"]')

            # Admin unlink user 2's identity 99
            page.click('[data-testid="btn-admin-unlink-2-99"]')
            page.wait_for_selector('[data-testid="modal-confirm"]')
            page.click('[data-testid="modal-confirm"]')
            page.wait_for_function("() => document.querySelectorAll('[data-testid=\"user-sso-identity-2-99\"]').length === 0")

            # 7. Invites (P10 #4, #19): {email} only, token shown in page NOT in URL
            page.click('[data-testid="settings-tab-invites"]')
            page.wait_for_selector('[data-testid="invite-create-email"]')
            assert page.locator('[data-testid="invite-create-name"]').count() == 0
            page.fill('[data-testid="invite-create-email"]', "newbie@example.test")
            page.click('[data-testid="invite-create-submit"]')
            page.wait_for_selector('[data-testid="invite-issued-token"]')
            issued_token = page.text_content('[data-testid="invite-issued-token"]').strip()
            assert issued_token == "one-time-invite-xyz"
            assert "?token=" not in page.text_content('[data-testid="invite-issued-box"]')

            # 8. Updates (P10 #7 + Finding 6): real {version, source, eligible} objects, no [object Object]
            page.click('[data-testid="settings-tab-updates"]')
            page.wait_for_selector('[data-testid="btn-updates-apply"]')
            updates_text = page.text_content('[data-testid="settings-panel-updates"]') or ""
            assert "[object Object]" not in updates_text, "Update status rendered [object Object]"
            ineligible_disabled = page.evaluate(
                "() => Boolean(document.querySelector('[data-testid=\"updates-staged-select\"] option[value=\"0.9.8\"]')?.disabled)"
            )
            assert ineligible_disabled, "Ineligible staged release 0.9.8 must be disabled"
            page.click('[data-testid="btn-updates-apply"]')
            page.wait_for_selector('[data-testid="modal-confirm"]')
            page.click('[data-testid="modal-confirm"]')
            page.wait_for_selector('.banner-info')
            page.click('[data-testid="btn-updates-rollback"]')
            page.wait_for_selector('[data-testid="modal-confirm"]')
            page.click('[data-testid="modal-confirm"]')
            page.wait_for_function("() => true")
            assert len(STATE.update_actions) >= 2
            apply_call = next(x for x in STATE.update_actions if x[0] == "/api/updates/apply")
            assert apply_call[1] == {"version": "1.0.1", "if_current": "1.0.0", "confirm": True}
            rollback_call = next(x for x in STATE.update_actions if x[0] == "/api/updates/rollback")
            assert rollback_call[1] == {"version": "0.9.9", "if_current": "1.0.0", "confirm": True}
            rollback_call = next(x for x in STATE.update_actions if x[0] == "/api/updates/rollback")
            assert rollback_call[1] == {"version": "0.9.9", "if_current": "1.0.0", "confirm": True}

            # 9. Owner transfer (P10 #3): strictly {email} + fresh reauth
            page.click('[data-testid="settings-tab-instance"]')
            page.wait_for_selector('[data-testid="transfer-email"]')
            assert page.locator('[data-testid="transfer-password"]').count() == 0
            STATE.require_reauth = True
            page.fill('[data-testid="transfer-email"]', "viewer@example.test")
            page.fill('[data-testid="transfer-confirm"]', "TRANSFER")
            page.click('[data-testid="transfer-submit"]')
            page.wait_for_selector('[data-testid="reauth-password"]')
            page.fill('[data-testid="reauth-password"]', "CorrectHorseBattery123!")
            page.click('[data-testid="reauth-submit"]')
            page.wait_for_selector('[data-testid="view-signed-out"]')
            assert STATE.owner_transferred_to == "viewer@example.test"

            # 10. Login with SSO enabled + unlinked Access error message
            STATE.access_assertion_present = True
            STATE.access_unlinked = True
            page.goto(f"{base_url}/login", wait_until="networkidle")
            page.wait_for_selector('[data-testid="btn-login-access"]')
            assert page.locator('[data-testid="btn-login-oidc"]').is_visible()
            assert page.locator('[data-testid="login-password"]').is_visible()
            page.click('[data-testid="btn-login-access"]')
            page.wait_for_selector('.banner-error')
            unlinked_msg = page.text_content('.banner-error')
            assert "link" in unlinked_msg.lower() and "password" in unlinked_msg.lower()

            # 11. Invite accept (P10 #1 & #4): legacy query token ignored; hash token consumed & stripped; POSTs {token,email,password}
            page.goto(f"{base_url}/invite?token=legacy-ignored", wait_until="networkidle")
            page.wait_for_selector('[data-testid="view-invite"]')
            assert page.input_value('[data-testid="invite-token"]') == "", "Legacy query token must not be accepted"
            page.goto(f"{base_url}/invite#token=inv-token-2026", wait_until="networkidle")
            page.wait_for_selector('[data-testid="view-invite"]')
            assert "token=" not in page.url, f"Invite token leaked in URL: {page.url}"
            assert page.input_value('[data-testid="invite-token"]') == "inv-token-2026"
            page.fill('[data-testid="invite-email"]', "newbie@example.test")
            page.fill('[data-testid="invite-password"]', "NewStrongPassword123!")
            page.fill('[data-testid="invite-confirm"]', "NewStrongPassword123!")
            page.click('[data-testid="invite-submit"]')
            page.wait_for_selector('[data-testid="view-login"]')

            # 12. P10 #11 Route gating: non-admin visiting /settings/users or /designer sees Forbidden
            page.fill('[data-testid="login-email"]', "viewer@example.test")
            page.fill('[data-testid="login-password"]', "ViewerPassword123!")
            page.click('[data-testid="login-submit"]')
            page.wait_for_selector('[data-testid="home-state-no-permission"]')
            page.goto(f"{base_url}/settings/users", wait_until="networkidle")
            page.wait_for_selector('[data-testid="view-forbidden"]')
            page.goto(f"{base_url}/designer", wait_until="networkidle")
            page.wait_for_selector('[data-testid="view-forbidden"]')

            # 13. P10 #16: Identity switch on focus/visibilitychange wipes workspace -> /expired
            STATE.user = {
                "id": 99,
                "email": "someone-else@example.test",
                "displayName": "Switched User",
                "roles": [],
                "isMasterAdmin": False,
                "capabilities": {},
            }
            page.evaluate("() => window.dispatchEvent(new Event('focus'))")
            page.wait_for_selector('[data-testid="view-expired"]')
            assert "/expired" in page.url

            # 14. 360px Phone screenshots (EN & TH) + aria-expanded (P10 #18) + responsive Users table (P10 #23)
            phone_ctx = browser.new_context(viewport={"width": 360, "height": 780})
            phone = phone_ctx.new_page()
            attach(phone, "phone ")

            # Setup 360px
            STATE.setup_required = True
            STATE.user = None
            phone.goto(f"{base_url}/setup", wait_until="networkidle")
            phone.wait_for_selector('[data-testid="view-setup"]')
            assert not phone.evaluate("() => document.documentElement.scrollWidth > window.innerWidth")
            capture(phone, "phone-360-en-setup", screenshots)
            set_lang(phone, "th")
            capture(phone, "phone-360-th-setup", screenshots)
            set_lang(phone, "en")

            # Login 360px (with SSO buttons visible)
            STATE.setup_required = False
            phone.goto(f"{base_url}/login", wait_until="networkidle")
            phone.wait_for_selector('[data-testid="view-login"]')
            assert not phone.evaluate("() => document.documentElement.scrollWidth > window.innerWidth")
            capture(phone, "phone-360-en-login", screenshots)
            set_lang(phone, "th")
            capture(phone, "phone-360-th-login", screenshots)
            set_lang(phone, "en")

            # Sign in on 360px -> verify nav-toggle aria-expanded="false" initially (P10 #18)
            phone.fill('[data-testid="login-email"]', "owner@example.test")
            phone.fill('[data-testid="login-password"]', "CorrectHorseBattery123!")
            phone.click('[data-testid="login-submit"]')
            phone.wait_for_selector('[data-testid="authenticated-shell"]')
            assert phone.get_attribute('[data-testid="nav-toggle"]', 'aria-expanded') == 'false'
            phone.click('[data-testid="nav-toggle"]')
            phone.wait_for_selector('[data-testid="shell-sidebar"].drawer-open')
            assert phone.get_attribute('[data-testid="nav-toggle"]', 'aria-expanded') == 'true'

            # Sign-in settings 360px
            phone.goto(f"{base_url}/settings/sign-in", wait_until="networkidle")
            phone.wait_for_selector('[data-testid="signin-card-access"]')
            assert not phone.evaluate("() => document.documentElement.scrollWidth > window.innerWidth")
            capture(phone, "phone-360-en-sign-in-settings", screenshots)
            set_lang(phone, "th")
            phone.wait_for_selector('[data-testid="signin-card-access"]')
            capture(phone, "phone-360-th-sign-in-settings", screenshots)
            set_lang(phone, "en")
            phone.wait_for_selector('[data-testid="signin-card-access"]')

            # My account linking 360px
            phone.goto(f"{base_url}/account/security", wait_until="networkidle")
            phone.wait_for_selector('[data-testid="link-submit-btn"]')
            assert not phone.evaluate("() => document.documentElement.scrollWidth > window.innerWidth")
            capture(phone, "phone-360-en-account-linking", screenshots)
            set_lang(phone, "th")
            phone.wait_for_selector('[data-testid="link-submit-btn"]')
            capture(phone, "phone-360-th-account-linking", screenshots)
            set_lang(phone, "en")

            # Users 360px (verify stacked cards have zero horizontal overflow & actions visible inside viewport)
            phone.goto(f"{base_url}/settings/users", wait_until="networkidle")
            phone.wait_for_selector('[data-testid="users-table"]')
            assert not phone.evaluate("() => document.documentElement.scrollWidth > window.innerWidth")
            btn_in_view = phone.evaluate("""() => {
                const b = document.querySelector('[data-testid="btn-allow-sso-1"]');
                if (!b) return false;
                const r = b.getBoundingClientRect();
                return r.left >= 0 && r.right <= window.innerWidth + 1;
            }""")
            assert btn_in_view, "Users actions clipped off-screen on 360px"

            phone_ctx.close()
            browser.close()
    finally:
        server.shutdown()

    if errors:
        print("BROWSER ERRORS:", file=sys.stderr)
        for e in errors:
            print("  -", e, file=sys.stderr)
        sys.exit(1)

    print("ALL IDENTITY V2 & P10 E2E BROWSER CHECKS PASSED")
    print("Screenshots:")
    for s in screenshots:
        print(f"  {s}")


if __name__ == "__main__":
    run_tests()
