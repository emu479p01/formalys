#!/usr/bin/env python3
"""
Playwright E2E suite for Formalys 1.4.0: Work AI assistant & Settings > AI data access.

Offline mock mode only:
  Serves `web/` with a local stdlib HTTP server and mocks `/api/*` according to
  `.doxbev/contract-1.4.0.md`.

Screenshots go to $FORMALYS_UI_SCREENSHOTS (default /tmp/formalys-1.4-w3).
"""

import http.server
import json
import mimetypes
import os
import re
import socketserver
import sys
import threading
import time
import urllib.parse
from pathlib import Path

from playwright.sync_api import sync_playwright

ROOT = Path(__file__).resolve().parents[2]
WEB_DIR = ROOT / "web"
SCREENSHOT_DIR = Path(os.environ.get("FORMALYS_UI_SCREENSHOTS", "/tmp/formalys-1.4-w3"))
DESKTOP = {"width": 1440, "height": 900}
NARROW = {"width": 360, "height": 740}

failures: list[str] = []
console_errors: list[str] = []


def tid(name: str) -> str:
    return f'[data-testid="{name}"]'


def check(condition: bool, message: str) -> None:
    if not condition:
        failures.append(message)
        print(f"FAIL: {message}", flush=True)


def step(message: str) -> None:
    print(f"-- {message}", flush=True)


def has_horizontal_overflow(page) -> bool:
    return page.evaluate(
        "() => document.documentElement.scrollWidth > document.documentElement.clientWidth + 1"
    )


class StaticUiHandler(http.server.BaseHTTPRequestHandler):
    def log_message(self, format, *args):
        return

    def do_GET(self):
        parsed = urllib.parse.urlparse(self.path)
        path = parsed.path
        if path.startswith("/ui/"):
            rel = path[len("/ui/"):]
            target = (WEB_DIR / rel).resolve()
            if str(target).startswith(str(WEB_DIR.resolve())) and target.is_file():
                ctype, _ = mimetypes.guess_type(str(target))
                if target.suffix == ".js":
                    ctype = "application/javascript; charset=utf-8"
                elif target.suffix == ".css":
                    ctype = "text/css; charset=utf-8"
                data = target.read_bytes()
                self.send_response(200)
                self.send_header("Content-Type", ctype or "application/octet-stream")
                self.send_header("Content-Length", str(len(data)))
                self.end_headers()
                self.wfile.write(data)
                return
            self.send_response(404)
            self.end_headers()
            return

        shell = (WEB_DIR / "shell.html").read_bytes()
        self.send_response(200)
        self.send_header("Content-Type", "text/html; charset=utf-8")
        self.send_header("Content-Length", str(len(shell)))
        self.end_headers()
        self.wfile.write(shell)


class QuietServer(socketserver.ThreadingMixIn, http.server.HTTPServer):
    daemon_threads = True
    allow_reuse_address = True


LONG_VALUE = "line one\n" + "x" * 3000 + "\nEND-OF-VALUE"

ASSISTANT_ANSWER = (
    "Prepared an **update** for Acme Corp <script>alert(1)</script>.\n\n"
    "| Customer | City before the change | City after the change | Note |\n|---|---|---|---:|\n"
    "| Acme Corp | Bangkok | Phuket | [docs](javascript:alert(1)) |\n\n- one\n- two"
)


def make_mock_state():
    return {
        "locale": "en",
        "env": "UAT",
        "isMasterAdmin": True,
        "availability": "available",  # available | data_off | no_connection | no_access
        "dataConsented": False,
        "reauthOk": True,
        "refuseConfirm": True,
        "records": [
            {"id": 1, "name": "Acme Corp", "city": "Bangkok", "sys_version": 1},
            {"id": 2, "name": "Siam Labs", "city": "Chiang Mai", "sys_version": 1},
        ],
        "proposals": {
            101: {
                "id": 101,
                "app": "sales",
                "table": "Customer",
                "tableLabel": "Customer",
                "op": "update",
                "recordId": 1,
                "status": "pending",
                "expiresAt": int(time.time()) + 86400,
                "fields": [
                    {"name": "name", "label": "Name", "before": "Acme Corp", "after": "Acme Global"},
                    {"name": "city", "label": "City", "before": "Bangkok", "after": "Phuket"},
                    {"name": "note", "label": "Note", "before": None, "after": LONG_VALUE},
                ],
                "errorCode": None,
                "resultRecordId": None,
            },
            102: {
                "id": 102,
                "app": "sales",
                "table": "Customer",
                "tableLabel": "Customer",
                "op": "create",
                "recordId": None,
                "status": "pending",
                "expiresAt": int(time.time()) + 86400,
                "fields": [
                    {"name": "name", "label": "Name", "before": None, "after": "Nongkhai Trade"},
                ],
                "errorCode": None,
                "resultRecordId": None,
            },
        },
        "conversations": [],
        "nextConvId": 1,
        "nextRunId": 1,
        "runs": {},
        "dataAccess": {
            "sales": {
                "app": "sales",
                "label": "Sales",
                "enabled": True,
                "tables": [
                    {
                        "name": "Customer",
                        "label": "Customer",
                        "read": True,
                        "create": True,
                        "edit": True,
                        "fields": [
                            {"name": "name", "label": "Name", "type": "text", "open": True, "blocked": None},
                            {"name": "city", "label": "City", "type": "text", "open": False, "blocked": None},
                            {"name": "taxId", "label": "Tax ID", "type": "text", "open": False, "blocked": "encrypted"},
                            {"name": "contract", "label": "Contract", "type": "file", "open": False, "blocked": "attachment"},
                        ],
                    }
                ],
            }
        },
        "listLoads": 0,
        "formLoads": 0,
    }


def make_meta():
    return {
        "apps": [
            {
                "name": "sales",
                "label": "Sales",
                "canOpen": True,
                "canCustomize": True,
                "menus": [
                    {
                        "name": "main",
                        "label": "Main",
                        "items": [
                            {
                                "id": "customers",
                                "label": "Customers",
                                "type": "form",
                                "form": "Customer",
                            }
                        ],
                    }
                ],
            }
        ],
        "tables": [
            {
                "name": "Customer",
                "label": "Customer",
                "fields": [
                    {"name": "name", "label": "Name", "type": "text", "required": True},
                    {"name": "city", "label": "City", "type": "text"},
                ],
            }
        ],
        "forms": [
            {
                "name": "Customer",
                "label": "Customer",
                "app": "sales",
                "table": "Customer",
                "listFields": ["name", "city"],
                "groups": [{"label": "General", "fields": ["name", "city"]}],
            }
        ],
        "enums": [],
        "functions": [],
        "reports": [],
    }


def install_api_mocks(page, state):
    def handle(route):
        req = route.request
        parsed = urllib.parse.urlparse(req.url)
        path = parsed.path
        qs = urllib.parse.parse_qs(parsed.query)
        method = req.method

        def json_ok(obj, status=200):
            route.fulfill(
                status=status,
                content_type="application/json",
                body=json.dumps(obj),
            )

        if path == "/api/context":
            return json_ok({"instance": "Demo Org", "env": state["env"], "locale": state["locale"]})
        if path == "/api/setup/status":
            return json_ok({"needsSetup": False, "branding": {"title": "Formalys"}})
        if path == "/api/auth/me" or path == "/api/me":
            return json_ok({
                "id": 1,
                "email": "admin@example.com",
                "displayName": "Admin User",
                "isMasterAdmin": state["isMasterAdmin"],
                "locale": state["locale"],
                "capabilities": {"securityAdmin": state["isMasterAdmin"], "maintenance": state["isMasterAdmin"]},
            })
        if path == "/api/auth/preferences" and method in ("PUT", "PATCH"):
            body = json.loads(req.post_data or "{}")
            if "locale" in body:
                state["locale"] = body["locale"]
            return json_ok({"locale": state["locale"]})
        if path == "/api/metadata" or path == "/api/meta":
            return json_ok(make_meta())
        if path == "/api/navigation/preferences":
            return json_ok({"favorites": [], "recent": []})
        if path == "/api/data/Customer/filters":
            return json_ok({"filters": []})
        if path == "/api/data/Customer" and method == "GET":
            state["listLoads"] += 1
            return json_ok({"records": state["records"], "total": len(state["records"])})
        m_rec = re.match(r"^/api/data/Customer/(\d+)$", path)
        if m_rec and method == "GET":
            state["formLoads"] += 1
            rid = int(m_rec.group(1))
            rec = next((r for r in state["records"] if r["id"] == rid), state["records"][0])
            return json_ok(rec)

        if path == "/api/ai/assistant":
            avail = state["availability"]
            if avail == "available":
                return json_ok({
                    "available": True,
                    "reason": None,
                    "connections": [
                        {
                            "id": 1,
                            "scope": "organization",
                            "provider": "anthropic",
                            "name": "Company Claude",
                            "model": "claude-sonnet-4-5",
                            "enabled": True,
                            "usable": True,
                            "dataConsented": state["dataConsented"],
                        }
                    ],
                })
            return json_ok({"available": False, "reason": avail, "connections": []})

        m_consent = re.match(r"^/api/ai/connections/(\d+)/consent$", path)
        if m_consent and method == "POST":
            body = json.loads(req.post_data or "{}")
            check(body.get("scope") == "records", f"expected scope=records in consent, got {body}")
            state["dataConsented"] = True
            return json_ok({"ok": True})

        if path == "/api/ai/connections" and method == "GET":
            return json_ok({
                "data": [
                    {
                        "id": 1,
                        "scope": "organization",
                        "provider": "anthropic",
                        "name": "Company Claude",
                        "model": "claude-sonnet-4-5",
                        "enabled": True,
                        "hasSecret": True,
                        "usage": {"runs": 2, "inputTokens": 120, "outputTokens": 45},
                    }
                ]
            })
        if path == "/api/ai/settings" and method == "GET":
            return json_ok({"retentionDays": 30, "canManage": True})
        if path == "/api/ai/cli-status" and method == "GET":
            return json_ok({"claude": {"installed": False, "ready": False, "checks": []}, "codex": {"ready": False}})

        if path == "/api/ai/conversations" and method == "GET":
            return json_ok({"data": state["conversations"]})
        if path == "/api/ai/conversations" and method == "POST":
            body = json.loads(req.post_data or "{}")
            check(body.get("mode") == "assistant", f"expected mode=assistant, got {body}")
            cid = state["nextConvId"]
            state["nextConvId"] += 1
            conv = {
                "id": cid,
                "app": body.get("app"),
                "connectionId": body.get("connectionId"),
                "mode": "assistant",
                "title": "",
                "messages": [],
                "activeRunId": None,
            }
            state["conversations"].insert(0, conv)
            return json_ok(conv, status=201)

        m_conv = re.match(r"^/api/ai/conversations/(\d+)$", path)
        if m_conv and method == "GET":
            cid = int(m_conv.group(1))
            conv = next((c for c in state["conversations"] if c["id"] == cid), None)
            if not conv:
                return json_ok({"code": "not_found", "error": "Not found"}, status=404)
            return json_ok(conv)
        if m_conv and method == "DELETE":
            cid = int(m_conv.group(1))
            state["conversations"] = [c for c in state["conversations"] if c["id"] != cid]
            return json_ok({"ok": True})

        m_msg = re.match(r"^/api/ai/conversations/(\d+)/messages$", path)
        if m_msg and method == "POST":
            cid = int(m_msg.group(1))
            body = json.loads(req.post_data or "{}")
            conv = next((c for c in state["conversations"] if c["id"] == cid), None)
            if conv is not None:
                conv["messages"].append({"role": "user", "content": {"text": body.get("text", "")}})
            rid = state["nextRunId"]
            state["nextRunId"] += 1
            state["runs"][rid] = {
                "convId": cid,
                "events": [
                    {"seq": 1, "type": "text", "text": ASSISTANT_ANSWER},
                    {
                        "seq": 2,
                        "type": "tool",
                        "callId": "t1",
                        "name": "propose_record_update",
                        "state": "done",
                        "ok": True,
                        "summary": "Customer #1",
                        "recordProposalId": 101,
                    },
                ],
            }
            return json_ok({"runId": rid}, status=202)

        m_run = re.match(r"^/api/ai/runs/(\d+)$", path)
        if m_run and method == "GET":
            rid = int(m_run.group(1))
            after = int(qs.get("after", ["0"])[0])
            run = state["runs"].get(rid)
            if not run:
                return json_ok({"events": [], "next": after, "status": "done", "reason": "completed"})
            events = [e for e in run["events"] if e["seq"] > after]
            nxt = max([after] + [e["seq"] for e in events])
            conv = next((c for c in state["conversations"] if c["id"] == run["convId"]), None)
            if conv is not None and after == 0:
                conv["messages"].append({"role": "assistant", "content": {"text": ASSISTANT_ANSWER}})
                conv["messages"].append({
                    "role": "tool",
                    "runId": rid,
                    "content": {
                        "callId": "t1",
                        "name": "propose_record_update",
                        "ok": True,
                        "summary": "Customer #1",
                        "recordProposalId": 101,
                    },
                })
            return json_ok({"events": events, "next": nxt, "status": "done", "reason": "completed"})

        m_prop = re.match(r"^/api/ai/record-proposals/(\d+)$", path)
        if m_prop and method == "GET":
            pid = int(m_prop.group(1))
            prop = state["proposals"].get(pid)
            if not prop:
                return json_ok({"code": "not_found", "error": "Not available"}, status=404)
            return json_ok(prop)

        m_prop_confirm = re.match(r"^/api/ai/record-proposals/(\d+)/confirm$", path)
        if m_prop_confirm and method == "POST":
            pid = int(m_prop_confirm.group(1))
            prop = state["proposals"].get(pid)
            if state["refuseConfirm"]:
                state["refuseConfirm"] = False
                prop["errorCode"] = "invalid"
                return json_ok({"code": "invalid", "error": "Name is already used"}, status=422)
            prop["status"] = "confirmed"
            prop["resultRecordId"] = prop.get("recordId") or 3
            state["records"][0]["name"] = "Acme Global"
            state["records"][0]["city"] = "Phuket"
            return json_ok(prop)

        m_prop_discard = re.match(r"^/api/ai/record-proposals/(\d+)/discard$", path)
        if m_prop_discard and method == "POST":
            pid = int(m_prop_discard.group(1))
            prop = state["proposals"].get(pid)
            prop["status"] = "discarded"
            return json_ok(prop)

        if path == "/api/ai/data-access" and method == "GET":
            apps = []
            for key, pol in state["dataAccess"].items():
                open_tables = sum(1 for tb in pol["tables"] if tb["read"])
                apps.append({
                    "app": pol["app"],
                    "label": pol["label"],
                    "enabled": pol["enabled"],
                    "tableCount": len(pol["tables"]),
                    "openTables": open_tables,
                })
            return json_ok({"apps": apps})

        m_da = re.match(r"^/api/ai/data-access/([^/]+)$", path)
        if m_da and method == "GET":
            app = urllib.parse.unquote(m_da.group(1))
            pol = state["dataAccess"].get(app)
            if not pol:
                return json_ok({"code": "not_found", "error": "Not found"}, status=404)
            return json_ok(pol)
        if m_da and method == "PUT":
            app = urllib.parse.unquote(m_da.group(1))
            body = json.loads(req.post_data or "{}")
            pol = state["dataAccess"][app]
            pol["enabled"] = bool(body.get("enabled"))
            for tb_in in body.get("tables", []):
                for tb in pol["tables"]:
                    if tb["name"] == tb_in["name"]:
                        tb["read"] = bool(tb_in["read"])
                        tb["create"] = bool(tb_in["create"])
                        tb["edit"] = bool(tb_in["edit"])
                        open_set = set(tb_in.get("fields", []))
                        for f in tb["fields"]:
                            f["open"] = (f["name"] in open_set) and not f["blocked"]
            return json_ok(pol)

        if path == "/api/auth/reauth":
            return json_ok({"ok": True})

        return json_ok({})

    page.route("**/api/**", handle)


def shot(page, name: str):
    SCREENSHOT_DIR.mkdir(parents=True, exist_ok=True)
    out = SCREENSHOT_DIR / f"{name}.png"
    page.screenshot(path=str(out), full_page=False)


def run_suite():
    server = QuietServer(("127.0.0.1", 0), StaticUiHandler)
    port = server.server_address[1]
    base_url = f"http://127.0.0.1:{port}"
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()

    try:
        with sync_playwright() as p:
            browser = p.chromium.launch(headless=True)
            state = make_mock_state()
            context = browser.new_context(viewport=DESKTOP)
            page = context.new_page()
            page.on("pageerror", lambda err: console_errors.append(f"pageerror: {err}"))
            page.on("console", lambda msg: console_errors.append(f"console.error: {msg.text}") if msg.type == "error" else None)
            install_api_mocks(page, state)

            # 1. Open app list in UAT -> Assistant button visible
            step("Open Sales list in UAT and open assistant panel")
            page.goto(f"{base_url}/app/sales/form/Customer", wait_until="networkidle")
            page.wait_for_selector(tid("btn-open-ai-assistant"))
            check(page.locator(tid("btn-open-ai-assistant")).is_visible(), "Assistant button should be visible when available")
            page.click(tid("btn-open-ai-assistant"))
            page.wait_for_selector(tid("ai-assistant-consent-card"))
            shot(page, "assistant-consent-en-1440")
            check(not has_horizontal_overflow(page), "No overflow on consent desktop EN")

            # 2. Accept consent for records
            step("Accept records consent and send message")
            page.click(tid("ai-assistant-consent-accept"))
            page.wait_for_selector(tid("ai-assistant-input"))
            page.fill(tid("ai-assistant-input"), "Update Acme Corp city to Phuket")
            page.click(tid("ai-assistant-send-btn"))
            page.wait_for_selector(tid("ai-record-proposal-101"))
            check(page.locator(tid("ai-rec-prop-note-101")).is_visible(), "Rules note must be visible on proposal card")
            check("<script>" in page.locator(tid("ai-assistant-msg-assistant")).inner_text(), "Untrusted HTML must render as literal text")
            answer = page.locator(tid("ai-assistant-msg-assistant"))
            check(answer.locator("strong").inner_text() == "update", "Bold renders as an element")
            check(answer.locator("table.ai-md-table tbody tr").count() == 1, "Markdown table renders as a table")
            check(answer.locator("a, img, script").count() == 0, "No link, image or script from AI text")
            title = page.locator(tid("ai-assistant-conversation-select") + " option:checked").inner_text()
            check(title == "Update Acme Corp city to Phuket", f"Conversation is named from the first message, got {title!r}")
            shot(page, "assistant-proposal-en-1440")
            page.locator(tid("ai-assistant-messages")).evaluate("e => { e.scrollTop = 0 }")
            shot(page, "assistant-answer-en-1440")
            new_button = page.locator(tid("btn-new-record"))
            panel_left = page.locator(tid("ai-assistant-overlay")).bounding_box()["x"]
            box = new_button.bounding_box()
            check(box["x"] + box["width"] <= panel_left, "New record stays beside the open panel at 1440")
            page.set_viewport_size({"width": 1100, "height": 900})
            check(page.locator(".shell-body").evaluate("e => getComputedStyle(e).paddingRight") == "0px", "Below 1200 px the panel overlays")
            page.set_viewport_size({"width": 390, "height": 844})
            page.wait_for_timeout(150)
            shot(page, "assistant-proposal-en-390")
            page.locator(tid("ai-assistant-messages")).evaluate("e => { e.scrollTop = 0 }")
            shot(page, "assistant-answer-en-390")
            check(not has_horizontal_overflow(page), "No overflow on proposal 390px EN")
            page.set_viewport_size(DESKTOP)
            check(not has_horizontal_overflow(page), "No overflow on proposal desktop EN")

            # 3. Narrow 360px EN screenshot of proposal card
            page.set_viewport_size(NARROW)
            page.wait_for_timeout(150)
            shot(page, "assistant-proposal-en-360")
            check(not has_horizontal_overflow(page), "No overflow on proposal 360px EN")
            page.set_viewport_size(DESKTOP)

            # 4. Confirm proposal -> saved state + link + list refresh
            step("Confirm proposal and verify saved link & list refresh")
            long_cell = page.locator(tid("ai-rec-prop-field-101-note"))
            check("END-OF-VALUE" not in long_cell.inner_text(), "A long value starts folded")
            long_cell.locator("summary").click()
            check("END-OF-VALUE" in long_cell.inner_text(), "The whole proposed text can be read")
            check(not has_horizontal_overflow(page), "No overflow with a long value open")
            page.click(tid("ai-rec-prop-confirm-101"))
            page.wait_for_selector("text=Name is already used")
            page.wait_for_selector(tid("ai-rec-prop-confirm-101") + ":not([disabled])", timeout=5000)
            check(page.locator(tid("ai-rec-prop-discard-101")).is_visible(), "Discard stays after a refused confirm")
            check("END-OF-VALUE" in long_cell.inner_text(), "An opened value stays open")
            loads_before = state["listLoads"]
            page.click(tid("ai-rec-prop-confirm-101"))
            page.wait_for_selector(tid("ai-rec-prop-open-101"))
            check(page.locator(tid("ai-record-proposal-101")).get_attribute("data-status") == "confirmed", "Proposal should be confirmed")
            check(state["listLoads"] > loads_before, "Open list page must refresh after confirming proposal")
            page.click(tid("ai-assistant-close-btn"))
            check(page.locator(".shell-body").evaluate("e => getComputedStyle(e).paddingRight") == "0px", "Closing the panel restores the page width")

            # 5. Master Admin links when data_off / no_connection, hidden for non-Master Admin
            step("Verify data_off & no_connection links for Master Admin vs non-admin")
            state["availability"] = "data_off"
            page.goto(f"{base_url}/app/sales", wait_until="networkidle")
            page.wait_for_selector(tid("link-ai-data-settings"))
            state["availability"] = "no_connection"
            page.goto(f"{base_url}/app/sales", wait_until="networkidle")
            page.wait_for_selector(tid("link-ai-settings"))
            state["isMasterAdmin"] = False
            page.goto(f"{base_url}/app/sales", wait_until="networkidle")
            page.wait_for_timeout(200)
            check(page.locator(tid("btn-open-ai-assistant")).count() == 0, "Non-admin sees no assistant button")
            check(page.locator(tid("link-ai-settings")).count() == 0, "Non-admin sees no settings link")
            state["isMasterAdmin"] = True
            state["availability"] = "available"

            # 6. Settings > AI chat visible in UAT and PROD
            step("Verify Settings > AI chat visible in UAT and PROD")
            page.goto(f"{base_url}/settings/ai", wait_until="networkidle")
            page.wait_for_selector(tid("settings-ai-view"))
            check(page.locator(tid("settings-tab-ai")).is_visible(), "AI chat tab visible in UAT")
            state["env"] = "PROD"
            page.goto(f"{base_url}/settings/ai", wait_until="networkidle")
            page.wait_for_selector(tid("settings-ai-view"))
            check(page.locator(tid("settings-tab-ai")).is_visible(), "AI chat tab visible in PROD")

            # 7. Settings > AI data access
            step("Test Settings > AI data access screen in EN and TH")
            page.goto(f"{base_url}/settings/ai-data", wait_until="networkidle")
            page.wait_for_selector(tid("settings-ai-data-view"))
            page.wait_for_selector(tid("ai-data-summary"))
            check(page.locator(tid("ai-data-field-Customer-taxId")).is_disabled(), "Encrypted field must be locked")
            check(page.locator(tid("ai-data-field-Customer-contract")).is_disabled(), "Attachment field must be locked")
            page.click(tid("ai-data-table-Customer-select-all"))
            page.wait_for_selector(tid("ai-data-unsaved-badge"))
            shot(page, "ai-data-en-1440")
            check(not has_horizontal_overflow(page), "No overflow on AI data access desktop EN")
            page.set_viewport_size(NARROW)
            page.wait_for_timeout(150)
            shot(page, "ai-data-en-360")
            check(not has_horizontal_overflow(page), "No overflow on AI data access 360px EN")
            page.set_viewport_size(DESKTOP)
            page.click(tid("ai-data-save"))
            page.wait_for_timeout(200)
            check(page.locator(tid("ai-data-unsaved-badge")).count() == 0, "Unsaved badge clears after save")

            # 8. Thai locale screenshots (assistant + AI data access)
            step("Verify Thai locale screenshots at 1440 and 360")
            state["locale"] = "th"
            state["dataConsented"] = False
            page.goto(f"{base_url}/settings/ai-data", wait_until="networkidle")
            page.wait_for_selector(tid("ai-data-summary"))
            shot(page, "ai-data-th-1440")
            check(not has_horizontal_overflow(page), "No overflow on AI data access desktop TH")
            page.set_viewport_size(NARROW)
            page.wait_for_timeout(150)
            shot(page, "ai-data-th-360")
            check(not has_horizontal_overflow(page), "No overflow on AI data access 360px TH")
            page.set_viewport_size(DESKTOP)

            page.goto(f"{base_url}/app/sales/form/Customer", wait_until="networkidle")
            page.wait_for_selector(tid("btn-open-ai-assistant"))
            page.click(tid("btn-open-ai-assistant"))
            page.wait_for_selector(tid("ai-assistant-consent-card"))
            shot(page, "assistant-consent-th-1440")
            check(not has_horizontal_overflow(page), "No overflow on consent desktop TH")
            page.set_viewport_size(NARROW)
            page.wait_for_timeout(150)
            shot(page, "assistant-consent-th-360")
            check(not has_horizontal_overflow(page), "No overflow on consent 360px TH")

            browser.close()
    finally:
        server.shutdown()

    if console_errors:
        for e in console_errors:
            print(f"CONSOLE: {e}", flush=True)
    if failures:
        print(f"FAILED ({len(failures)} checks)", flush=True)
        sys.exit(1)
    print(f"OK: all e2e_ai_assistant checks passed (screenshots in {SCREENSHOT_DIR})", flush=True)


if __name__ == "__main__":
    run_suite()
