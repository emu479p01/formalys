#!/usr/bin/env python3
"""
Playwright E2E suite for Formalys 1.2.0: Designer AI chat panel & AI settings.

Default mode (offline mock):
  Serves `web/` with a local stdlib HTTP server and mocks `/api/*` according to
  `.doxbev/contract-1.2.0.md`. Runs the full chat, consent, streaming long-poll,
  tool steps, untrusted-HTML safety, proposal card, AI settings (connections,
  retention, CLI status, subscription warning), and personal AI keys flows.

Real-server mode (`FORMALYS_E2E_REAL=1 FORMALYS_TEST_AI=1`):
  Starts the real `formalys-web` binary via `real_server.RealFormalysServer`
  with `FORMALYS_TEST_AI=1` and creates a fake connection pointing at
  `http://127.0.0.1/fake`.

Screenshots go to $FORMALYS_UI_SCREENSHOTS (default /tmp/formalys-1.2-w4/screenshots).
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
SCREENSHOT_DIR = Path(
    os.environ.get("FORMALYS_UI_SCREENSHOTS", "/tmp/formalys-1.2-w4/screenshots")
)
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
                elif target.suffix == ".svg":
                    ctype = "image/svg+xml"
                elif target.suffix == ".png":
                    ctype = "image/png"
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


def make_mock_state():
    now = int(time.time())
    return {
        "locale": "en",
        "retentionDays": 30,
        "connections": [
            {
                "id": 1,
                "scope": "organization",
                "provider": "anthropic",
                "name": "Company Claude",
                "model": "claude-sonnet-4-5",
                "baseUrl": None,
                "enabled": True,
                "hasSecret": True,
                "usable": True,
                "unusableReason": None,
                "consented": False,
                "dataTo": "Anthropic (api.anthropic.com)",
                "dailyTokensPerson": 100000,
                "dailyTokensTotal": 500000,
                "dailyRuns": 40,
                "usageToday": {"runs": 3, "inputTokens": 4200, "outputTokens": 1100},
                "warningAcknowledged": False,
            },
            {
                "id": 2,
                "scope": "organization",
                "provider": "claude_cli",
                "name": "Server Claude CLI",
                "model": "claude-sonnet-4-5",
                "baseUrl": None,
                "enabled": False,
                "hasSecret": False,
                "usable": False,
                "unusableReason": "warning_not_acknowledged",
                "consented": False,
                "dataTo": "Anthropic CLI",
                "dailyTokensPerson": None,
                "dailyTokensTotal": None,
                "dailyRuns": 20,
                "usageToday": {"runs": 0, "inputTokens": 0, "outputTokens": 0},
                "warningAcknowledged": False,
            },
            {
                "id": 3,
                "scope": "personal",
                "provider": "openai",
                "name": "My OpenAI Key",
                "model": "gpt-5-mini",
                "baseUrl": None,
                "enabled": True,
                "hasSecret": True,
                "usable": True,
                "unusableReason": None,
                "consented": True,
                "dataTo": "OpenAI (api.openai.com)",
                "dailyTokensPerson": None,
                "dailyTokensTotal": None,
                "dailyRuns": None,
                "usageToday": {"runs": 1, "inputTokens": 800, "outputTokens": 250},
                "warningAcknowledged": False,
            },
        ],
        "conversations": [
            {
                "id": 10,
                "app": "sales",
                "title": "Add priority field",
                "connectionId": 1,
                "updatedAt": now - 120,
                "activeRunId": None,
                "messages": [],
            }
        ],
        "runs": {},
        "proposals": [
            {
                "id": 100,
                "tokenName": "AI chat",
                "conversationId": 10,
                "createdBy": "owner@example.test",
                "status": "pending",
                "createdAt": now - 60,
                "reviewedAt": None,
                "reviewedBy": None,
                "canApprove": True,
                "stale": False,
                "changeSet": {
                    "description": "Add Priority field to Order table",
                    "operations": [],
                },
                "preview": {
                    "diff": [
                        {"op": "update", "kind": "table", "name": "SALES_Order", "highRisk": False}
                    ],
                    "warnings": [],
                    "schemaEffects": [{"type": "add-field", "target": "SALES_Order.priority"}],
                    "destructive": False,
                },
                "artifacts": [
                    {
                        "op": "update",
                        "kind": "table",
                        "name": "SALES_Order",
                        "app": "sales",
                        "model": "core",
                        "before": {"name": "SALES_Order", "label": "Order", "fields": [{"name": "title", "type": "string"}]},
                        "after": {"name": "SALES_Order", "label": "Order", "fields": [{"name": "title", "type": "string"}, {"name": "priority", "type": "string"}]},
                    }
                ],
                "executableChanges": [],
            }
        ],
        "approvedCount": 0,
        "snapshotCalls": 0,
        "failNextSend": False,
    }


def install_mock_routes(page, state):
    def respond(route, body, status=200):
        route.fulfill(
            status=status,
            content_type="application/json; charset=utf-8",
            body=json.dumps(body),
        )

    def handle(route):
        req = route.request
        url = urllib.parse.urlparse(req.url)
        path = url.path
        qs = urllib.parse.parse_qs(url.query)
        method = req.method
        try:
            body = json.loads(req.post_data) if req.post_data else {}
        except Exception:
            body = {}

        # Shell & auth endpoints
        if path == "/api/context":
            return respond(route, {"instance": "dev-demo", "env": "DEV", "version": "1.2.0"})
        if path == "/api/setup/status":
            return respond(route, {"initialized": True, "authMode": "local"})
        if path == "/api/me":
            return respond(route, {
                "id": "acc-owner",
                "email": "owner@example.test",
                "displayName": "Owner Admin",
                "isMasterAdmin": True,
                "isPrimaryOwner": True,
                "locale": state["locale"],
                "roles": ["FW_SystemAdminRole"],
                "capabilities": {"designer": True, "securityAdmin": True, "maintenance": True},
            })
        if path == "/api/session/locale":
            if method == "PUT" and body.get("locale"):
                state["locale"] = body["locale"]
            return respond(route, {"ok": True, "locale": state["locale"]})
        if path == "/api/navigation/preferences":
            return respond(route, {"favorites": [], "recent": []})
        if path == "/api/metadata":
            return respond(route, {
                "locale": state["locale"],
                "availableLocales": ["en", "th"],
                "capabilities": {"designer": True, "securityAdmin": True, "maintenance": True},
                "customizeApps": ["sales"],
                "apps": [
                    {
                        "name": "sales",
                        "label": "Sales Orders",
                        "canCustomize": True,
                        "models": [{"name": "core", "label": "Core", "layer": "DEV"}],
                        "menus": [],
                    }
                ],
                "forms": [],
                "roles": [],
            })
        if path == "/api/designer/reload" and method == "POST":
            state["reloadCalls"] = state.get("reloadCalls", 0) + 1
            return respond(route, {"ok": True})
        if path == "/api/designer/capabilities":
            return respond(route, {
                "revision": f"rev-{state['snapshotCalls']}",
                "executableChanges": True,
                "schemas": {"artifact": {"anyOf": []}},
            })
        if path in ("/api/designer/snapshot", "/api/designer/artifacts"):
            state["snapshotCalls"] += 1
            return respond(route, {
                "revision": f"rev-{state['snapshotCalls']}",
                "canChangeExecutables": True,
                "orphanTables": [],
                "apps": [
                    {
                        "name": "sales",
                        "label": "Sales Orders",
                        "models": [{"name": "core", "label": "Core", "layer": "DEV"}],
                    }
                ],
                "catalog": {"tables": [{"name": "SALES_Order", "label": "Order", "layer": "DEV"}]},
                "schemas": {},
                "artifacts": [
                    {
                        "kind": "app",
                        "name": "sales",
                        "artifact": {
                            "kind": "app",
                            "name": "sales",
                            "label": "Sales Orders",
                            "models": [{"name": "core", "label": "Core", "layer": "DEV"}],
                        },
                    },
                    {
                        "kind": "table",
                        "name": "SALES_Order",
                        "artifact": {
                            "kind": "table",
                            "name": "SALES_Order",
                            "label": "Order",
                            "app": "sales",
                            "model": "core",
                            "layer": "DEV",
                            "fields": [{"name": "title", "type": "string", "label": "Title"}],
                        },
                    },
                ],
            })
        if path == "/api/system/ai-tokens":
            return respond(route, {"data": []})

        # 1.2.0 AI chat & settings endpoints
        if path == "/api/ai/connections" and method == "GET":
            return respond(route, {"data": state["connections"], "canManage": True})
        if path == "/api/ai/connections" and method == "POST":
            new_conn = {
                "id": f"conn-{len(state['connections']) + 1}",
                "scope": body.get("scope", "organization"),
                "provider": body.get("provider", "anthropic"),
                "name": body.get("name", "New Conn"),
                "model": body.get("model", "claude-sonnet-4-5"),
                "baseUrl": body.get("baseUrl"),
                "enabled": bool(body.get("enabled", False)),
                "hasSecret": bool(body.get("secret")),
                "usable": bool(body.get("enabled", False)),
                "unusableReason": None,
                "consented": False,
                "dataTo": body.get("provider", "anthropic"),
                "dailyTokensPerson": body.get("dailyTokensPerson"),
                "dailyTokensTotal": body.get("dailyTokensTotal"),
                "dailyRuns": body.get("dailyRuns"),
                "usageToday": {"runs": 0, "inputTokens": 0, "outputTokens": 0},
                "warningAcknowledged": bool(body.get("acknowledgeWarning", False)),
            }
            state["connections"].append(new_conn)
            return respond(route, new_conn, status=201)
        if path.startswith("/api/ai/connections/") and path.endswith("/consent") and method == "POST":
            cid = path.split("/")[4]
            sent = body.get("destinationRevision")
            for c in state["connections"]:
                if str(c["id"]) == str(cid):
                    if sent != c.get("destinationRevision"):
                        return respond(route, {"code": "destination_changed", "error": "Moved"}, status=409)
                    c["consented"] = True
            return respond(route, {"ok": True})
        if path.startswith("/api/ai/connections/") and path.endswith("/test") and method == "POST":
            return respond(route, {"ok": True})
        if path.startswith("/api/ai/connections/") and method == "PATCH":
            cid = path.split("/")[4]
            for c in state["connections"]:
                if str(c["id"]) == str(cid):
                    for k in ("name", "model", "enabled", "baseUrl", "dailyTokensPerson", "dailyTokensTotal", "dailyRuns"):
                        if k in body:
                            c[k] = body[k]
                    if body.get("acknowledgeWarning"):
                        c["warningAcknowledged"] = True
                    if c["enabled"] and (c["provider"] != "claude_cli" or c["warningAcknowledged"]):
                        c["usable"] = True
                        c["unusableReason"] = None
                    return respond(route, c)
            return respond(route, {"error": "Not found", "code": "not_found"}, status=404)
        if path.startswith("/api/ai/connections/") and method == "DELETE":
            cid = path.split("/")[4]
            state["connections"] = [c for c in state["connections"] if str(c["id"]) != str(cid)]
            return respond(route, {"ok": True})

        if path == "/api/ai/settings" and method == "GET":
            return respond(route, {"retentionDays": state["retentionDays"], "canManage": True})
        if path == "/api/ai/settings" and method == "PUT":
            state["retentionDays"] = int(body.get("retentionDays", 30))
            return respond(route, {"retentionDays": state["retentionDays"], "canManage": True})

        if path == "/api/ai/cli-status" and method == "GET":
            again = "again=true" in route.request.url
            return respond(route, {
                "claude": {
                    "installed": True,
                    "version": "2.1.300",
                    "supported": True,
                    "signedIn": True if again else False,
                    "ready": False,
                    "signInCommand": "CLAUDE_CONFIG_DIR=/var/lib/formalys/ai-cli/claude claude login",
                    "checks": [
                        {"id": "binary", "ok": True, "detailCode": "ok"},
                        {"id": "version", "ok": True, "detailCode": "ok"},
                        {"id": "hook", "ok": True, "detailCode": "ok"},
                        {"id": "sandbox", "ok": True, "detailCode": "ok"},
                        {"id": "config_dir", "ok": True, "detailCode": "ok"},
                        {"id": "sign_in", "ok": False, "detailCode": "missing"},
                    ],
                },
                "codex": {
                    "installed": False,
                    "supported": False,
                    "reason": "disabled_in_1_2",
                },
            })

        if path == "/api/ai/conversations" and method == "GET":
            return respond(route, {
                "data": [
                    {
                        "id": c["id"],
                        "app": c["app"],
                        "title": c["title"],
                        "connectionId": c["connectionId"],
                        "updatedAt": c["updatedAt"],
                        "activeRunId": c["activeRunId"],
                    }
                    for c in state["conversations"]
                ],
                "retentionDays": state["retentionDays"],
            })
        if path == "/api/ai/conversations" and method == "POST":
            new_conv = {
                "id": 10 + len(state["conversations"]) + 1,
                "app": body.get("app", "sales"),
                "title": "New chat",
                "connectionId": body.get("connectionId"),
                "updatedAt": int(time.time()),
                "activeRunId": None,
                "messages": [],
            }
            state["conversations"].insert(0, new_conv)
            return respond(route, new_conv, status=201)
        if path.startswith("/api/ai/conversations/") and path.endswith("/messages") and method == "POST":
            if state.get("failNextSend"):
                state["failNextSend"] = False
                return respond(route, {"error": "Daily limit reached", "code": "daily_limit"}, status=429)
            cid = path.split("/")[4]
            text = body.get("text", "")
            run_id = int(time.time() * 1000) % 1000000
            for c in state["conversations"]:
                if str(c["id"]) == str(cid):
                    c["messages"].append({
                        "id": len(c["messages"]) + 1,
                        "role": "user",
                        "runId": run_id,
                        "content": {"text": text},
                        "createdAt": int(time.time()),
                    })
                    c["activeRunId"] = run_id
            state["runs"][str(run_id)] = {"convId": cid, "step": 0}
            return respond(route, {"runId": run_id}, status=202)
        if path.startswith("/api/ai/conversations/") and method == "GET":
            cid = path.split("/")[4]
            for c in state["conversations"]:
                if str(c["id"]) == str(cid):
                    return respond(route, c)
            return respond(route, {"error": "Not found", "code": "not_found"}, status=404)
        if path.startswith("/api/ai/conversations/") and method == "DELETE":
            cid = path.split("/")[4]
            state["conversations"] = [c for c in state["conversations"] if str(c["id"]) != str(cid)]
            return respond(route, {"ok": True})

        if path.startswith("/api/ai/runs/") and path.endswith("/stop") and method == "POST":
            rid = path.split("/")[4]
            if rid in state["runs"]:
                state["runs"][rid]["stopped"] = True
            return respond(route, {"ok": True})
        if path.startswith("/api/ai/runs/") and method == "GET":
            rid = path.split("/")[4]
            run = state["runs"].get(str(rid))
            if not run:
                return respond(route, {"error": "Not found", "code": "not_found"}, status=404)
            after = int(qs.get("after", ["0"])[0])
            # 1-based seq and exclusive `after` cursor matching w1 src/ai/chat/runs.rs.
            all_events = [
                {"seq": 1, "type": "tool", "callId": "t1", "name": "list_artifacts", "state": "done"},
                {"seq": 2, "type": "text", "text": "I checked your **app**. Here is a proposal <img src=x onerror=alert(1)>:\n\n| Table | New field |\n|---|---|\n| Order | priority |\n\n```json\n{\"field\": \"priority\"}\n```"},
                {"seq": 3, "type": "tool", "callId": "t2", "name": "propose_change_set", "state": "done", "proposalId": 100},
                {"seq": 4, "type": "end", "status": "done", "reason": "completed"},
            ]
            remaining = [ev for ev in all_events if ev["seq"] > after]
            batch = remaining[:2] if after == 0 else remaining
            next_seq = batch[-1]["seq"] if batch else after
            done = any(ev["type"] == "end" for ev in batch)
            if done:
                conv = next((c for c in state["conversations"] if str(c["id"]) == str(run["convId"])), None)
                if conv and not any(m.get("id") == 9001 for m in conv["messages"]):
                    conv["activeRunId"] = None
                    conv["messages"].append({"id": 9001, "role": "tool", "runId": int(rid), "content": {"callId": "t1", "name": "list_artifacts", "ok": True, "summary": "1 table found"}, "createdAt": int(time.time())})
                    conv["messages"].append({"id": 9002, "role": "assistant", "runId": int(rid), "content": {"text": all_events[1]["text"]}, "createdAt": int(time.time())})
                    conv["messages"].append({"id": 9003, "role": "tool", "runId": int(rid), "content": {"callId": "t2", "name": "propose_change_set", "ok": True, "summary": "Add Priority field", "proposalId": 100}, "createdAt": int(time.time())})
            return respond(route, {
                "id": int(rid),
                "status": "done" if done else "running",
                "reason": "completed" if done else None,
                "events": batch,
                "next": next_seq,
                "usage": {"inputTokens": 450, "outputTokens": 120},
            })

        if path == "/api/designer/ai-proposals" and method == "GET":
            return respond(route, {"data": state["proposals"]})
        if path.startswith("/api/designer/ai-proposals/") and path.endswith("/approve") and method == "POST":
            pid = path.split("/")[4]
            for p in state["proposals"]:
                if str(p["id"]) == str(pid):
                    p["status"] = "approved"
                    p["reviewedBy"] = "owner@example.test"
                    p["reviewedAt"] = int(time.time())
                    state["approvedCount"] += 1
            return respond(route, {"ok": True})
        if path.startswith("/api/designer/ai-proposals/") and path.endswith("/reject") and method == "POST":
            pid = path.split("/")[4]
            for p in state["proposals"]:
                if str(p["id"]) == str(pid):
                    p["status"] = "rejected"
            return respond(route, {"ok": True})

        return respond(route, {"ok": True})

    page.route("**/api/**", handle)


# The two modules the real server must serve itself (probed in run_real_suite).
UNEMBEDDED_UI_MODULES = ("designer/aiChat.js", "settings/ai.js")


def probe_unembedded_ui_modules(page, origin):
    """The real server must serve these modules itself."""
    for name in UNEMBEDDED_UI_MODULES:
        status = page.request.get(f"{origin}/ui/{name}", ignore_https_errors=True).status
        check(status == 200, f"ui: /ui/{name} answers {status} on the real server (not embedded)")


def run_mock_suite():
    SCREENSHOT_DIR.mkdir(parents=True, exist_ok=True)
    server = QuietServer(("127.0.0.1", 0), StaticUiHandler)
    port = server.server_address[1]
    origin = f"http://127.0.0.1:{port}"
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()

    state = make_mock_state()
    try:
        with sync_playwright() as p:
            browser = p.chromium.launch(headless=True)

            # --- Desktop 1440 light EN ---
            ctx = browser.new_context(viewport=DESKTOP, color_scheme="light")
            page = ctx.new_page()
            page.on("pageerror", lambda err: console_errors.append(f"pageerror: {err}"))
            def on_console(msg):
                if msg.type != "error":
                    return
                if state.get("ignore429Log") and "status of 429" in msg.text:
                    state["ignore429Log"] = False
                    return
                if state.get("ignore409Log") and "status of 409" in msg.text:
                    state["ignore409Log"] = False
                    return
                console_errors.append(f"console.{msg.type}: {msg.text}")
            page.on("console", on_console)
            install_mock_routes(page, state)

            step("1. Open Designer artifact & open AI chat panel (1440 light en)")
            page.goto(f"{origin}/designer/app/sales/model/core/table/SALES_Order", wait_until="networkidle")
            page.wait_for_selector(tid("toolbar-ai-chat-btn"))
            page.click(tid("toolbar-ai-chat-btn"))
            page.wait_for_selector(tid("ai-chat-panel"))
            check(page.locator(tid("ai-chat-app-badge")).is_visible(), "app badge visible in chat header")
            check(page.locator(tid("ai-chat-consent-card")).is_visible(), "consent card shown before first use")
            check(page.locator(tid("ai-chat-send-btn")).is_disabled(), "send disabled before consent")

            step("1b. A moved destination is shown again before it can be accepted")
            state["connections"][0].update(destinationRevision="rev-2", dataTo="Moved destination")
            state["ignore409Log"] = True
            page.click(tid("ai-chat-consent-accept"))
            page.wait_for_selector("text=Moved destination")
            check(not state["connections"][0]["consented"], "nothing accepted for the old destination")

            step("2. Accept consent, verify 429 keeps prompt, then send message -> 1-based cursor + tool steps + proposal card")
            page.click(tid("ai-chat-consent-accept"))
            page.wait_for_selector(tid("ai-chat-consent-card"), state="hidden")
            state["failNextSend"] = True
            state["ignore429Log"] = True
            page.fill(tid("ai-chat-input"), "Please propose adding a priority field")
            page.click(tid("ai-chat-send-btn"))
            page.wait_for_timeout(300)
            check(
                page.input_value(tid("ai-chat-input")) == "Please propose adding a priority field",
                "unsent prompt preserved after HTTP 429 daily_limit",
            )
            page.click(tid("ai-chat-send-btn"))
            page.wait_for_selector(tid("ai-chat-proposal-100"))

            # Untrusted HTML must NOT inject an <img> element inside chat messages
            injected_imgs = page.locator(f'{tid("ai-chat-messages")} img').count()
            check(injected_imgs == 0, f"expected 0 injected <img> nodes, got {injected_imgs}")
            msg_text = page.locator(tid("ai-chat-messages")).inner_text()
            check("<img src=x onerror=alert(1)>" in msg_text, "untrusted HTML rendered strictly as text (seq 2 not skipped!)")
            check(page.locator(tid("ai-chat-tool-list_artifacts")).count() == 1, "exactly 1 list_artifacts tool step (no dup)")
            check(page.locator(tid("ai-chat-tool-propose_change_set")).count() == 1, "exactly 1 propose_change_set tool step (no dup)")

            answer = page.locator(tid("ai-chat-msg-assistant")).first
            check(answer.locator("table.ai-md-table").count() == 1, "Designer chat renders a Markdown table")
            check(answer.locator("strong").inner_text() == "app", "Designer chat renders bold")

            page.screenshot(path=str(SCREENSHOT_DIR / "ai_chat_desktop_1440_light_en.png"))
            page.locator(tid("ai-chat-messages")).evaluate("e => { e.scrollTop = 0 }")
            page.screenshot(path=str(SCREENSHOT_DIR / "ai_chat_answer_1440_light_en.png"))

            step("3. Unsaved Designer draft is preserved when approving a proposal inside chat")
            page.fill(tid("artifact-label-input"), "Order (Unsaved Draft)")
            approve_btn = page.locator(tid("ai-chat-proposal-approve-100"))
            check(approve_btn.is_disabled(), "approve disabled until confirmation checked")
            page.check(tid("ai-chat-proposal-confirm-100"))
            check(approve_btn.is_enabled(), "approve enabled after confirmation checked")
            before_snap = state["snapshotCalls"]
            approve_btn.click()
            page.wait_for_timeout(400)
            check(state["approvedCount"] == 1, "proposal approve route called once")
            check(state["snapshotCalls"] > before_snap, "Designer store reloaded after approval")
            check(
                page.input_value(tid("artifact-label-input")) == "Order (Unsaved Draft)",
                "unsaved Designer draft preserved after approving proposal",
            )

            step("3b. Close and reopen chat panel")
            page.click(tid("ai-chat-close-btn"))
            page.wait_for_selector(tid("ai-chat-panel"), state="hidden")
            page.click(tid("toolbar-ai-chat-btn"))
            page.wait_for_selector(tid("ai-chat-panel"))
            page.wait_for_selector(tid("ai-chat-tool-propose_change_set"))

            step("4. System Settings -> AI chat (1440 light en)")
            page.goto(f"{origin}/settings/ai", wait_until="networkidle")
            page.wait_for_selector(tid("settings-ai-view"))
            check(page.locator(tid("ai-org-conns-table")).is_visible(), "organization connections table visible")
            check(page.locator(tid("ai-cli-claude-status")).is_visible(), "CLI status card visible")
            check(page.locator(tid("ai-cli-signin-cmd")).is_visible(), "CLI sign-in command visible")
            state_badge = page.locator(tid("ai-cli-signin-state"))
            check(state_badge.inner_text() == "Not signed in", "sign-in state beside the command")
            page.click(tid("ai-cli-check-again"))
            page.wait_for_selector(tid("ai-cli-signin-state") + ':text-is("Signed in")', timeout=5000)
            check(page.locator(tid("ai-cli-codex-status")).is_visible(), "Codex CLI status visible")

            # Verify CLI enable requires warning tick
            page.click(tid("ai-conn-toggle-2"))
            page.wait_for_selector(tid("ai-conn-cli-warning"))
            check(page.locator(tid("ai-conn-warning-ack")).is_visible(), "CLI warning checkbox visible")
            page.keyboard.press("Escape")

            page.screenshot(path=str(SCREENSHOT_DIR / "ai_settings_desktop_1440_light_en.png"))

            step("5. Account -> AI tools personal keys section (1440 light en)")
            page.goto(f"{origin}/account/ai-tools", wait_until="networkidle")
            page.wait_for_selector(tid("ai-personal-keys-card"))
            check(page.locator(tid("ai-personal-conns-table")).is_visible(), "personal keys table visible")
            page.screenshot(path=str(SCREENSHOT_DIR / "ai_tools_personal_keys_1440_light_en.png"))
            ctx.close()

            # --- Desktop 1440 dark EN ---
            ctx_dark = browser.new_context(viewport=DESKTOP, color_scheme="dark")
            page_d = ctx_dark.new_page()
            install_mock_routes(page_d, state)
            page_d.goto(f"{origin}/designer/app/sales/model/core/table/SALES_Order", wait_until="networkidle")
            page_d.click(tid("toolbar-ai-chat-btn"))
            page_d.wait_for_selector(tid("ai-chat-panel"))
            page_d.screenshot(path=str(SCREENSHOT_DIR / "ai_chat_desktop_1440_dark_en.png"))
            ctx_dark.close()

            # --- Desktop 1440 light TH ---
            state["locale"] = "th"
            ctx_th = browser.new_context(viewport=DESKTOP, color_scheme="light")
            page_th = ctx_th.new_page()
            install_mock_routes(page_th, state)
            page_th.goto(f"{origin}/designer/app/sales/model/core/table/SALES_Order", wait_until="networkidle")
            page_th.click(tid("toolbar-ai-chat-btn"))
            page_th.wait_for_selector(tid("ai-chat-panel"))
            page_th.screenshot(path=str(SCREENSHOT_DIR / "ai_chat_desktop_1440_light_th.png"))

            page_th.goto(f"{origin}/settings/ai", wait_until="networkidle")
            page_th.wait_for_selector(tid("settings-ai-view"))
            page_th.screenshot(path=str(SCREENSHOT_DIR / "ai_settings_desktop_1440_dark_th.png"))
            ctx_th.close()

            # --- Mobile 360 light EN ---
            state["locale"] = "en"
            ctx_m = browser.new_context(viewport=NARROW, color_scheme="light")
            page_m = ctx_m.new_page()
            install_mock_routes(page_m, state)
            page_m.goto(f"{origin}/designer/app/sales/model/core/table/SALES_Order", wait_until="networkidle")
            page_m.click(tid("toolbar-ai-chat-btn"))
            page_m.wait_for_selector(tid("ai-chat-panel"))
            check(not has_horizontal_overflow(page_m), "no horizontal overflow at 360px chat sheet (en)")
            page_m.screenshot(path=str(SCREENSHOT_DIR / "ai_chat_mobile_360_light_en.png"))

            page_m.goto(f"{origin}/settings/ai", wait_until="networkidle")
            page_m.wait_for_selector(tid("settings-ai-view"))
            check(not has_horizontal_overflow(page_m), "no horizontal overflow at 360px ai settings (en)")
            page_m.screenshot(path=str(SCREENSHOT_DIR / "ai_settings_mobile_360_light_en.png"))
            ctx_m.close()

            # --- Mobile 360 dark TH ---
            state["locale"] = "th"
            ctx_mt = browser.new_context(viewport=NARROW, color_scheme="dark")
            page_mt = ctx_mt.new_page()
            install_mock_routes(page_mt, state)
            page_mt.goto(f"{origin}/designer/app/sales/model/core/table/SALES_Order", wait_until="networkidle")
            page_mt.click(tid("toolbar-ai-chat-btn"))
            page_mt.wait_for_selector(tid("ai-chat-panel"))
            check(not has_horizontal_overflow(page_mt), "no horizontal overflow at 360px chat sheet (th dark)")
            page_mt.screenshot(path=str(SCREENSHOT_DIR / "ai_chat_mobile_360_dark_th.png"))
            ctx_mt.close()

            browser.close()
    finally:
        server.shutdown()


def api_json(page, method, path, body=None):
    """Calls the server as the signed-in owner and returns status and parsed JSON."""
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


def seed_sales_app(page):
    """Creates the sales app through the real designer change-set pipeline."""
    snapshot = api_json(page, "GET", "/api/designer/snapshot")
    assert snapshot["status"] == 200, snapshot["text"]
    operations = [{
        "op": "upsert", "kind": "app", "name": "sales",
        "artifact": {
            "kind": "app", "name": "sales", "label": "Sales Orders",
            "models": [{"name": "Base", "label": "Base", "layer": "DEV"}],
        },
    }]
    validated = api_json(page, "POST", "/api/designer/change-sets/validate", {
        "version": 1, "baseRevision": snapshot["json"]["revision"], "source": "designer",
        "description": "Seed sales app for AI chat E2E", "operations": operations,
    })
    assert validated["status"] == 200 and validated["json"].get("valid") is not False, validated["text"]
    applied = api_json(page, "POST", "/api/designer/change-sets/apply", {
        "previewId": validated["json"]["previewId"], "confirmation": True, "confirmHighRisk": True,
    })
    assert applied["status"] == 200, applied["text"]


def run_real_suite():
    """Ready for the real server once w1 is merged and built with FORMALYS_TEST_AI=1."""
    sys.path.insert(0, str(Path(__file__).resolve().parent))
    from real_server import RealFormalysServer, find_web_binary, login_owner

    os.environ["FORMALYS_TEST_AI"] = "1"
    SCREENSHOT_DIR.mkdir(parents=True, exist_ok=True)
    binary = find_web_binary()
    with RealFormalysServer(binary=binary, instance="ai-chat-e2e") as origin:
        with sync_playwright() as p:
            browser = p.chromium.launch(headless=True)
            ctx = browser.new_context(viewport=DESKTOP, ignore_https_errors=True)
            page = ctx.new_page()
            probe_unembedded_ui_modules(page, origin)
            login_owner(page, origin)
            page.goto(f"{origin}/settings/ai", wait_until="networkidle")
            page.wait_for_selector(tid("settings-ai-view"))
            page.click(tid("btn-add-ai-connection"))
            page.select_option(tid("ai-conn-provider"), "openai_compatible")
            page.fill(tid("ai-conn-name"), "Fake Local AI")
            page.fill(tid("ai-conn-model"), "fake-model")
            page.fill(tid("ai-conn-base-url"), "http://127.0.0.1/fake")
            page.fill(tid("ai-conn-secret"), "fake-key-for-test")
            page.check(tid("ai-conn-enabled"))
            page.click(tid("ai-conn-save"))
            page.wait_for_selector(tid("ai-org-conns-table"))

            seed_sales_app(page)
            page.goto(f"{origin}/designer/app/sales", wait_until="networkidle")
            page.wait_for_selector(tid("toolbar-ai-chat-btn"))
            page.click(tid("toolbar-ai-chat-btn"))
            page.wait_for_selector(tid("ai-chat-consent-accept"))
            page.click(tid("ai-chat-consent-accept"))
            page.fill(tid("ai-chat-input"), "Please propose a small change [propose]")
            page.click(tid("ai-chat-send-btn"))
            page.wait_for_selector(tid("ai-chat-tool-propose_change_set"), timeout=20000)
            page.screenshot(path=str(SCREENSHOT_DIR / "real_ai_chat_1440.png"))
            run_real_scenarios(browser, origin, page)
            browser.close()


PERSON_EMAIL = "person@example.test"
PERSON_PASSWORD = "PersonPassphrase123!"


def real_errors(page, who):
    page.on("pageerror", lambda err: console_errors.append(f"{who} pageerror: {err}"))

    def on_console(msg):
        if msg.type == "error" and not msg.text.startswith("Failed to load resource"):
            console_errors.append(f"{who} console.error: {msg.text}")

    page.on("console", on_console)


def create_person(owner, origin):
    """The owner creates a person with Open and Customize on the sales app (no App Admin)."""
    owner.goto(f"{origin}/settings/users", wait_until="networkidle")
    owner.wait_for_selector(tid("btn-new-user"))
    owner.click(tid("btn-new-user"))
    owner.fill(tid("user-form-email"), PERSON_EMAIL)
    owner.fill(tid("user-form-display-name"), "Test Person")
    owner.fill(tid("user-form-password"), PERSON_PASSWORD)
    owner.check(tid("user-grant-open-sales"))
    owner.check(tid("user-grant-customize-sales"))
    owner.click(tid("user-form-save"))
    owner.wait_for_selector(tid("user-form-save"), state="detached")


def sign_in_person(browser, origin, who):
    ctx = browser.new_context(viewport=DESKTOP, ignore_https_errors=True)
    page = ctx.new_page()
    real_errors(page, who)
    page.goto(f"{origin}/login")
    page.get_by_test_id("login-email").fill(PERSON_EMAIL)
    page.get_by_test_id("login-password").fill(PERSON_PASSWORD)
    page.get_by_test_id("login-submit").click()
    page.get_by_test_id("view-home").wait_for(timeout=10000)
    return ctx, page


def open_chat(page, origin):
    page.goto(f"{origin}/designer/app/sales", wait_until="networkidle")
    page.wait_for_selector(tid("toolbar-ai-chat-btn"), timeout=15000)
    page.click(tid("toolbar-ai-chat-btn"))
    page.wait_for_selector(tid("ai-chat-panel"))


def accept_consent_if_asked(page):
    page.wait_for_selector(f'{tid("ai-chat-consent-accept")}, {tid("ai-chat-input")}', timeout=15000)
    if page.locator(tid("ai-chat-consent-accept")).count():
        page.click(tid("ai-chat-consent-accept"))
        page.wait_for_selector(tid("ai-chat-consent-card"), state="hidden")
    page.wait_for_selector(tid("ai-chat-input"), timeout=10000)


def send_chat(page, text):
    page.fill(tid("ai-chat-input"), text)
    page.click(tid("ai-chat-send-btn"))


def stop_hidden(page):
    """True once no run is streaming: the Stop button is gone or hidden."""
    stop = page.locator(tid("ai-chat-stop-btn"))
    try:
        stop.wait_for(state="hidden", timeout=10000)
        return True
    except Exception:
        return False


def streaming_length(page):
    bubble = page.locator(tid("ai-chat-streaming-bubble"))
    return len(bubble.inner_text()) if bubble.count() else 0


def scenario_person_proposal_and_stop(person, origin):
    step("R1. Person (Customize, no App Admin): consent, send, tool steps, proposal card, cannot approve")
    open_chat(person, origin)
    accept_consent_if_asked(person)
    send_chat(person, "Please propose a small change [propose] first")
    person.wait_for_selector(tid("ai-chat-tool-propose_change_set"), timeout=20000)
    cards = person.locator('[data-testid^="ai-chat-proposal-approve-"]')
    check(cards.count() >= 1, "R1: proposal card shown to the author")
    check(cards.first.is_disabled(), "R1: person without Master Admin can approve (should be disabled)")
    person.screenshot(path=str(SCREENSHOT_DIR / "real_person_proposal_1440_en.png"))

    step("R2. Text grows while the run streams; Stop ends it with stopped_by_user")
    send_chat(person, "[wait] stream this")
    person.wait_for_selector(tid("ai-chat-streaming-bubble"), timeout=10000)
    first = streaming_length(person)
    person.wait_for_timeout(1200)
    second = streaming_length(person)
    check(second > first, f"R2: streaming text did not grow ({first} -> {second})")
    person.click(tid("ai-chat-stop-btn"))
    person.wait_for_selector(tid("ai-chat-end-reason"), timeout=10000)
    check("stopp" in person.locator(tid("ai-chat-end-reason")).inner_text().lower()
          or "stop" in person.locator(tid("ai-chat-end-reason")).inner_text().lower(),
          "R2: end reason after Stop is not the stopped text")

    step("R3. The next message in the same conversation works after a stop")
    send_chat(person, "Please propose a second change [propose] after stop")
    person.wait_for_function(
        "() => document.querySelectorAll('[data-testid=\"ai-chat-tool-propose_change_set\"]').length >= 2",
        timeout=20000,
    )
    check(stop_hidden(person), "R3: stop button still shown after the second run ended")


def scenario_loop_stop(person):
    step("R4. Stop during a [loop] run, then the next message works")
    send_chat(person, "[loop] keep going")
    person.wait_for_selector(tid("ai-chat-tool-list_artifacts"), timeout=20000)
    person.click(tid("ai-chat-stop-btn"))
    person.wait_for_selector(tid("ai-chat-end-reason"), timeout=10000)
    send_chat(person, "Hello again, one more note")
    person.wait_for_selector(tid("ai-chat-msg-assistant"), timeout=15000)


def scenario_owner_approve_reject(owner, origin):
    step("R5. Owner approves one person proposal and rejects the other in Designer proposals")
    listed = api_json(owner, "GET", "/api/designer/ai-proposals")
    pending = [p for p in listed["json"]["data"] if p.get("status") == "pending"]
    check(len(pending) >= 3, f"R5: expected the owner's and two person proposals, got {len(pending)}")
    if len(pending) < 3:
        return
    newest = sorted(pending, key=lambda p: int(p["id"]))[-2:]
    approve_id, reject_id = newest[0]["id"], newest[1]["id"]
    visit_proposal(owner, origin, approve_id)
    owner.check(tid("ai-proposal-confirm-check"))
    owner.click(tid("ai-proposal-approve-btn"))
    owner.wait_for_selector(tid("ai-proposal-approve-btn"), state="detached", timeout=10000)
    visit_proposal(owner, origin, reject_id)
    owner.click(tid("ai-proposal-reject-btn"))
    owner.click(tid("modal-confirm"))
    owner.wait_for_timeout(800)
    after = {p["id"]: p["status"] for p in api_json(owner, "GET", "/api/designer/ai-proposals")["json"]["data"]}
    check(after.get(approve_id) == "approved", f"R5: approved proposal status {after.get(approve_id)}")
    check(after.get(reject_id) == "rejected", f"R5: rejected proposal status {after.get(reject_id)}")
    snapshot = api_json(owner, "GET", "/api/designer/snapshot")["json"]
    chat_enum = [a for a in snapshot["artifacts"] if a.get("kind") == "enum" and a.get("name") == "SALES_Chat"]
    check(len(chat_enum) == 1, "R5: approved change is not in the app (SALES_Chat missing)")


def visit_proposal(page, origin, proposal_id):
    page.goto(f"{origin}/designer/ai-proposals", wait_until="networkidle")
    page.wait_for_selector(tid(f"ai-proposal-row-{proposal_id}"))
    page.locator(f'{tid(f"ai-proposal-row-{proposal_id}")} button').click()
    page.wait_for_selector(tid(f"ai-proposal-detail-{proposal_id}"))


def select_conversation(page, title_part):
    select = page.locator(tid("ai-chat-conversation-select"))
    option = select.locator("option", has_text=title_part).first
    select.select_option(option.get_attribute("value"))


def scenario_switch_and_reopen(person, origin):
    step("R6. Switch conversation during a run; close and reopen during a run")
    send_chat(person, "[wait] in first chat")
    person.wait_for_selector(tid("ai-chat-streaming-bubble"), timeout=10000)
    person.click(tid("ai-chat-new-conv-btn"))
    person.wait_for_timeout(500)
    check("in first chat" not in person.locator(tid("ai-chat-messages")).inner_text(),
          "R6: first chat text visible in the new conversation")
    select_conversation(person, "Please propose")
    person.wait_for_selector(tid("ai-chat-streaming-bubble"), timeout=10000)
    person.click(tid("ai-chat-close-btn"))
    person.wait_for_selector(tid("ai-chat-panel"), state="hidden")
    person.click(tid("toolbar-ai-chat-btn"))
    person.wait_for_selector(tid("ai-chat-panel"))
    person.wait_for_selector(tid("ai-chat-streaming-bubble"), timeout=10000)
    person.click(tid("ai-chat-stop-btn"))
    person.wait_for_selector(tid("ai-chat-end-reason"), timeout=10000)


def scenario_delete_and_retention(owner, person, origin):
    step("R7. Delete a conversation; retention set by owner, refused for the person")
    before = person.locator(f'{tid("ai-chat-conversation-select")} option').count()
    person.click(tid("ai-chat-delete-conv-btn"))
    person.click(tid("modal-confirm"))
    person.wait_for_timeout(800)
    after = person.locator(f'{tid("ai-chat-conversation-select")} option').count()
    check(after < before, f"R7: delete did not remove a conversation ({before} -> {after})")
    owner.goto(f"{origin}/settings/ai", wait_until="networkidle")
    owner.wait_for_selector(tid("ai-retention-days"))
    owner.fill(tid("ai-retention-days"), "60")
    owner.click(tid("ai-retention-save"))
    owner.wait_for_timeout(800)
    got = api_json(owner, "GET", "/api/ai/settings")["json"]
    check(got.get("retentionDays") == 60, f"R7: owner retention not saved: {got}")
    refused = api_json(person, "PUT", "/api/ai/settings", {"retentionDays": 10})
    check(refused["status"] in (403, 404), f"R7: person could change retention ({refused['status']})")
    owner.fill(tid("ai-retention-days"), "30")
    owner.click(tid("ai-retention-save"))
    owner.wait_for_timeout(500)


def scenario_revoked_right_ends_run(owner, person, origin):
    step("R8. Revoking Customize ends a running run on the person's screen")
    open_chat(person, origin)
    send_chat(person, "[wait] revoke me")
    person.wait_for_selector(tid("ai-chat-streaming-bubble"), timeout=10000)
    owner.goto(f"{origin}/settings/users", wait_until="networkidle")
    owner.wait_for_selector(tid("users-table"))
    owner.locator(f'{tid("users-table")} tbody tr', has_text=PERSON_EMAIL).get_by_role(
        "button", name="Edit", exact=True).click()
    owner.wait_for_selector(tid("user-form-save"))
    owner.uncheck(tid("user-grant-open-sales"))
    owner.uncheck(tid("user-grant-customize-sales"))
    owner.click(tid("user-form-save"))
    owner.wait_for_selector(tid("user-form-save"), state="detached")
    ended = person.locator(tid("ai-chat-end-reason"))
    try:
        ended.wait_for(state="visible", timeout=12000)
    except Exception:
        check(False, "R8 FAULT: revoked right did not end the run on screen; the stream stays on "
                     "'streaming' and the page shows 'Not found' (run poll answers 404)")
        return
    check(stop_hidden(person), "R8: stop button still shown after rights were lost")
    check(person.locator(tid("ai-chat-streaming-bubble")).count() == 0,
          "R8: streaming dots are still shown after rights were lost")
    check(person.locator(tid("ai-chat-end-reason")).inner_text().strip() != "",
          "R8: no end reason shown")


def scenario_narrow_screen(person, origin):
    step("R9. Narrow 360 px screen and th locale: no horizontal overflow, screenshots")
    person.set_viewport_size(NARROW)
    open_chat(person, origin)
    send_chat(person, "Please propose a narrow change [propose] narrow")
    person.wait_for_selector(tid("ai-chat-tool-propose_change_set"), timeout=20000)
    check(not has_horizontal_overflow(person), "R9: horizontal overflow at 360 px (en)")
    person.screenshot(path=str(SCREENSHOT_DIR / "real_person_chat_360_en.png"))
    locale = api_json(person, "PATCH", "/api/me/locale", {"locale": "th"})
    check(locale["status"] == 200, f"R9: locale change refused: {locale['status']}")
    person.reload(wait_until="networkidle")
    open_chat(person, origin)
    person.wait_for_selector(tid("ai-chat-msg-user"), timeout=15000)
    check(not has_horizontal_overflow(person), "R9: horizontal overflow at 360 px (th)")
    person.screenshot(path=str(SCREENSHOT_DIR / "real_person_chat_360_th.png"))
    api_json(person, "PATCH", "/api/me/locale", {"locale": "en"})


def card_proposal_ids(page):
    """Proposal ids of the approve buttons in the open chat, in order on screen."""
    ids = []
    for node in page.locator('[data-testid^="ai-chat-proposal-approve-"]').all():
        match = re.search(r"approve-(\d+)$", node.get_attribute("data-testid") or "")
        if match:
            ids.append(match.group(1))
    return ids


def wait_proposal_status(owner, proposal_id, wanted):
    deadline = time.time() + 15
    status = None
    while time.time() < deadline:
        rows = api_json(owner, "GET", "/api/designer/ai-proposals")["json"]["data"]
        status = next((p["status"] for p in rows if str(p["id"]) == str(proposal_id)), None)
        if status == wanted:
            return True
        time.sleep(0.3)
    check(False, f"C: proposal {proposal_id} is '{status}', wanted '{wanted}'")
    return False


def artifact_names(owner):
    snapshot = api_json(owner, "GET", "/api/designer/snapshot")["json"]
    return sorted(f"{a.get('kind')}:{a.get('name')}" for a in snapshot["artifacts"])


def scenario_chat_card_and_draft(owner, origin):
    """Approve one and reject one proposal from the chat card, with an unsaved Designer draft."""
    step("C1. Approve and reject from the chat card; unsaved Designer draft kept")
    if "enum:SALES_Chat" in artifact_names(owner):
        # The fake always proposes the same enum; an identical proposal is a no-op. Remove it first.
        snapshot = api_json(owner, "GET", "/api/designer/snapshot")["json"]
        removed = api_json(owner, "POST", "/api/designer/change-sets/validate", {
            "version": 1, "baseRevision": snapshot["revision"], "source": "designer",
            "description": "Remove SALES_Chat before the chat card test",
            "operations": [{"op": "delete", "kind": "enum", "name": "SALES_Chat"}]})
        check(removed["status"] == 200, f"C1: delete validate {removed['status']}")
        applied = api_json(owner, "POST", "/api/designer/change-sets/apply", {
            "previewId": removed["json"]["previewId"], "confirmation": True, "confirmHighRisk": True})
        check(applied["status"] == 200, f"C1: delete apply {applied['status']}")
    before_propose = artifact_names(owner)
    check("enum:SALES_Chat" not in before_propose, "C1: SALES_Chat still in the app before the test")

    owner.goto(f"{origin}/designer/app/sales/model/_/app/sales", wait_until="networkidle")
    owner.wait_for_selector(tid("artifact-label-input"), timeout=15000)
    owner.fill(tid("artifact-label-input"), "Unsaved draft label")
    owner.click(tid("toolbar-ai-chat-btn"))
    owner.wait_for_selector(tid("ai-chat-panel"))
    accept_consent_if_asked(owner)
    owner.click(tid("ai-chat-new-conv-btn"))
    send_chat(owner, "Please propose card one [propose]")
    owner.wait_for_function(
        "() => document.querySelectorAll('[data-testid^=\"ai-chat-proposal-approve-\"]').length >= 1",
        timeout=20000)
    send_chat(owner, "Please propose card two [propose]")
    owner.wait_for_function(
        "() => document.querySelectorAll('[data-testid^=\"ai-chat-proposal-approve-\"]').length >= 2",
        timeout=20000)
    ids = card_proposal_ids(owner)
    check(len(ids) == 2, f"C1: expected 2 proposal cards, got {ids}")
    if len(ids) < 2:
        return
    first, second = ids[0], ids[1]

    owner.check(tid(f"ai-chat-proposal-confirm-{first}"))
    owner.click(tid(f"ai-chat-proposal-approve-{first}"))
    wait_proposal_status(owner, first, "approved")
    owner.wait_for_timeout(800)
    check("enum:SALES_Chat" in artifact_names(owner), "C1: approved change is not in the app")
    label = owner.input_value(tid("artifact-label-input"))
    check(label == "Unsaved draft label",
          f"C1: unsaved draft lost after approval from the chat (label is '{label}')")
    owner.screenshot(path=str(SCREENSHOT_DIR / "real_chat_card_approved_1440_en.png"))

    after_approve = artifact_names(owner)
    owner.click(tid(f"ai-chat-proposal-reject-{second}"))
    if owner.locator(tid("modal-confirm")).count():
        owner.click(tid("modal-confirm"))
    wait_proposal_status(owner, second, "rejected")
    owner.wait_for_timeout(500)
    check(artifact_names(owner) == after_approve, "C1: rejected proposal changed the app")
    check(owner.input_value(tid("artifact-label-input")) == "Unsaved draft label",
          "C1: unsaved draft lost after reject from the chat")


def run_real_scenarios(browser, origin, owner):
    create_person(owner, origin)
    person_ctx, person = sign_in_person(browser, origin, "person")
    scenario_person_proposal_and_stop(person, origin)
    scenario_loop_stop(person)
    scenario_owner_approve_reject(owner, origin)
    scenario_switch_and_reopen(person, origin)
    scenario_delete_and_retention(owner, person, origin)
    scenario_narrow_screen(person, origin)
    scenario_revoked_right_ends_run(owner, person, origin)
    person_ctx.close()
    scenario_chat_card_and_draft(owner, origin)


if __name__ == "__main__":
    if os.environ.get("FORMALYS_E2E_REAL") == "1" and os.environ.get("FORMALYS_TEST_AI") == "1":
        run_real_suite()
    else:
        run_mock_suite()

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

    print(f"PASS: e2e_ai_chat.py succeeded. Screenshots in {SCREENSHOT_DIR}")
