#!/usr/bin/env python3
"""
Real-server browser test for function parameters and the function query (#82).

A form button opens a dialog and runs the function for the open record; the function
page asks for the inputs; a report button names the record; the Designer keeps the
definition.
"""

import os
import sys
import tempfile
from pathlib import Path
from playwright.sync_api import sync_playwright

sys.path.insert(0, str(Path(__file__).resolve().parent))
from real_server import RealFormalysServer, login_owner
from e2e_work import api_json, apply_artifacts, check_no_hscroll
from e2e_designer import confirm_change_modal, fetch_snapshot_artifact, open_existing_artifact

SHOTS = Path(os.environ.get("FORMALYS_UI_SCREENSHOTS") or tempfile.mkdtemp(prefix="formalys-fnp-"))
BASE = {"app": "sales", "model": "core", "layer": "DEV"}


def shot(page, name):
    SHOTS.mkdir(parents=True, exist_ok=True)
    page.screenshot(path=str(SHOTS / f"{name}.png"))


def function(name, label, code, **extra):
    return {**BASE, "kind": "function", "name": name, "label": label, "code": code, **extra}


def publish(page):
    apply_artifacts(page, "App", [
        {"kind": "app", "name": "sales", "label": "Sales", "models": [{"name": "core", "layer": "DEV"}]},
    ])
    record = {"recordTable": "SALES_Request"}
    button = lambda name, label, **extra: {"id": f"act_{name}", "label": label, "type": "function", "action": name, **extra}
    apply_artifacts(page, "Requests", [
        {**BASE, "kind": "enum", "name": "SALES_Kind", "values": [
            {"name": "Small", "value": 1, "label": "Small"}, {"name": "Large", "value": 2, "label": "Large"}]},
        {**BASE, "kind": "table", "name": "SALES_Request", "label": "Request", "titleField": "title", "fields": [
            {"name": "title", "type": "string", "label": "Title", "mandatory": True},
            {"name": "state", "type": "string", "label": "State"},
            {"name": "reason", "type": "string", "label": "Reason"},
            {"name": "total", "type": "int", "label": "Total", "default": 0},
            {"name": "closed", "type": "boolean", "label": "Closed", "default": False},
            {"name": "parent", "type": "reference", "label": "Parent", "reference": {"table": "SALES_Request"}},
        ]},
        function("SALES_Submit", "Submit request",
                 "ctx.find('SALES_Request', args.recordId).set('state', 'submitted').update();"
                 " return { message: 'Submitted', recordId: args.recordId, id: args.id };", **record),
        function("SALES_Decide", "Decide",
                 "ctx.find('SALES_Request', args.recordId).set('reason', args.reason).set('state', 'decided').update();"
                 " return { message: 'Decided', args };",
                 parameters=[
                     {"name": "reason", "label": "Reason", "type": "text", "required": True, "help": "Why"},
                     {"name": "kind", "label": "Kind", "type": "enum", "enumName": "SALES_Kind", "default": 1},
                     {"name": "due", "label": "Due", "type": "date"},
                     {"name": "at", "label": "At", "type": "datetime"},
                     {"name": "count", "label": "Count", "type": "int"},
                     {"name": "urgent", "label": "Urgent", "type": "boolean"},
                     {"name": "other", "label": "Other request", "type": "reference", "table": "SALES_Request"},
                 ], **record),
        function("SALES_Refuse", "Refuse", "class ValidationError extends Error {} throw new ValidationError('Not allowed now');",
                 parameters=[{"name": "note", "label": "Note", "type": "string"}], **record),
        function("SALES_Quiet", "Quiet", "return { ok: true, reference: 'DEMO-001' };", **record),
        function("SALES_Loud", "Loud", "return { ok: true, reference: 'DEMO-001' };", **record),
        function("SALES_Silent", "Silent", "const unused = 1;", **record),
        function("SALES_Remove", "Remove request",
                 "const r = ctx.find('SALES_Request', args.recordId); r.delete();"
                 " return { ok: true, reference: 'DEMO-001' };", **record),
        function("SALES_Find", "Find requests",
                 "return ctx.selectQuery(args.query).orderBy('id').toArray().map((r) => r.get('title'));",
                 query={"table": "SALES_Request", "filters": [
                     {"field": "closed", "op": "=", "value": False, "locked": True},
                     {"field": "total", "op": ">=", "value": 10}]}),
    ])
    apply_artifacts(page, "Form", [
        {**BASE, "kind": "report", "name": "SALES_RequestReport", "label": "Request report",
         "dataSource": "SALES_Request", "bands": [{"kind": "detail", "height": 16, "elements": []}],
         "parameters": [{"field": "id", "label": "Request id", "operator": "eq", "required": True}]},
        {**BASE, "kind": "form", "name": "SALES_RequestForm", "label": "Requests", "table": "SALES_Request",
         "actions": [
             button("SALES_Submit", "Submit"), button("SALES_Decide", "Decide"),
             button("SALES_Refuse", "Refuse", resultDisplay="hidden"),
             button("SALES_Quiet", "Quiet", resultDisplay="hidden"),
             button("SALES_Loud", "Loud", resultDisplay="expanded"),
             button("SALES_Silent", "Silent"), button("SALES_Remove", "Remove"),
             {"id": "act_report", "label": "Print", "type": "report", "target": "SALES_RequestReport"}]},
    ])


def main():
    with RealFormalysServer(env_name="DEV", instance="fnp-test") as origin:
        with sync_playwright() as p:
            browser = p.chromium.launch()
            context = browser.new_context(viewport={"width": 1280, "height": 900}, ignore_https_errors=True)
            page = context.new_page()
            errors, posts, pdfs = [], [], []
            page.on("pageerror", lambda err: errors.append(str(err)))
            page.on("request", lambda r: posts.append((r.url, r.post_data_json))
                    if r.method == "POST" and "/api/action/" in r.url else None)
            page.on("request", lambda r: pdfs.append(r.url) if "/pdf" in r.url else None)
            login_owner(page, origin)
            publish(page)
            for title, total in (("Alpha", 5), ("Beta", 20)):
                made = api_json(page, "POST", "/api/data/SALES_Request", {"title": title, "total": total})
                assert made["status"] == 201, made
            run = page.get_by_test_id("function-run")
            dialog = page.locator('[role="dialog"]')
            button = lambda name: page.get_by_test_id(f"form-action-{name}")
            read = lambda i: api_json(page, "GET", f"/api/data/SALES_Request/{i}")["json"]

            def open_record(i):
                page.goto(f"{origin}/app/sales/form/SALES_RequestForm/{i}", wait_until="networkidle")
                button("SALES_Submit").wait_for()

            # A saved record: confirmation only, the open record is sent, the form reloads.
            open_record(1)
            button("SALES_Submit").click()
            run.wait_for()
            assert "Submit" in dialog.locator(".modal-title").text_content()
            shot(page, "dialog-confirm-en")
            run.click()
            page.get_by_test_id("action-result").wait_for()
            assert dialog.count() == 0
            assert posts[-1][1] == {"recordId": 1, "id": 1}, posts[-1]
            assert page.get_by_test_id("field-input-state").input_value() == "submitted"
            assert "Submitted" in page.get_by_test_id("action-result").text_content()
            assert page.evaluate("document.activeElement?.dataset.testid") == "form-action-SALES_Submit"
            shot(page, "form-after-run-en")

            # The value is closed; the keyboard opens and closes it without another run.
            details = page.get_by_test_id("action-result")
            value = details.locator("pre")
            done = page.get_by_text("Action completed.")
            assert done.is_visible() and value.is_hidden()
            before = len(posts)
            summary = details.locator("summary")
            assert summary.inner_text() == "View details"
            summary.press("Enter")
            assert value.is_visible()
            shot(page, "form-result-open-en")
            summary.press("Space")
            assert value.is_hidden() and len(posts) == before

            # Hidden shows only the message, expanded is open, nothing returned has no panel.
            for name, panels in (("SALES_Quiet", 0), ("SALES_Silent", 0), ("SALES_Loud", 1)):
                open_record(1)
                button(name).click()
                run.click()
                done.wait_for()
                assert details.count() == panels, name
            assert value.is_visible()

            # Escape closes and returns the focus to the button.
            button("SALES_Submit").press("Enter")
            run.wait_for()
            page.keyboard.press("Escape")
            assert dialog.count() == 0
            assert page.evaluate("document.activeElement?.dataset.testid") == "form-action-SALES_Submit"

            # Parameters: a missing reason is marked, then it is sent with the record.
            before = len(posts)
            button("SALES_Decide").click()
            run.wait_for()
            run.click()
            assert len(posts) == before and dialog.count() == 1
            page.get_by_text("Reason is required.").wait_for()
            page.get_by_test_id("action-param-reason").fill("Budget is enough")
            assert page.get_by_text("Reason is required.").is_hidden()
            page.get_by_test_id("action-param-count").fill("3")
            page.get_by_test_id("action-param-due").fill("2026-12-30")
            shot(page, "dialog-params-en")
            run.dblclick()
            page.get_by_test_id("action-result").wait_for()
            page.wait_for_timeout(300)
            assert len(posts) == before + 1, posts[before:]
            sent = posts[-1][1]
            assert sent["reason"] == "Budget is enough" and sent["count"] == 3 and sent["kind"] == 1, sent
            assert sent["recordId"] == 1 and sent["id"] == 1 and sent["due"] == "2026-12-30", sent
            assert read(1)["reason"] == "Budget is enough"
            assert page.get_by_test_id("field-input-reason").input_value() == "Budget is enough"

            # A refusal stays in the dialog with what was typed.
            button("SALES_Refuse").click()
            run.wait_for()
            page.get_by_test_id("action-param-note").fill("keep me")
            run.click()
            dialog.get_by_text("Not allowed now").wait_for()
            assert page.get_by_test_id("action-param-note").input_value() == "keep me"
            assert run.is_enabled()
            shot(page, "dialog-refused-en")
            page.get_by_test_id("function-cancel").click()
            assert dialog.count() == 0

            # An unsaved change and a new record send nothing.
            before = len(posts)
            page.get_by_test_id("field-input-title").fill("Alpha changed")
            button("SALES_Submit").click()
            page.get_by_text("Save the record first.").wait_for()
            assert dialog.count() == 0 and len(posts) == before
            shot(page, "form-unsaved-en")
            page.on("dialog", lambda d: d.accept())
            page.goto(f"{origin}/app/sales/form/SALES_RequestForm/new", wait_until="networkidle")
            button("SALES_Submit").click()
            page.get_by_text("Save the record first.").wait_for()
            assert dialog.count() == 0 and len(posts) == before

            # The report button names the record; nothing is started.
            open_record(2)
            page.get_by_role("link", name="Print").click()
            page.get_by_test_id("view-work-report").wait_for()
            assert page.get_by_test_id("report-param-param.id.eq").input_value() == "2", page.url
            assert pdfs == [], pdfs

            # The function page: inputs from the server, address values never run.
            before = len(posts)
            page.goto(f"{origin}/action/SALES_Submit?recordId=2", wait_until="networkidle")
            page.get_by_test_id("action-param-recordId").wait_for()
            assert len(posts) == before
            page.get_by_test_id("action-param-recordId").click()
            page.get_by_test_id("lookup-results-recordId").get_by_text("Beta").click()
            page.get_by_test_id("action-run-btn").click()
            page.get_by_test_id("action-result").wait_for()
            assert read(2)["state"] == "submitted"
            shot(page, "page-record-en")

            # A query with a locked filter.
            page.goto(f"{origin}/action/SALES_Find", wait_until="networkidle")
            page.get_by_test_id("query-locked").wait_for()
            assert page.get_by_test_id("query-row").count() == 1
            page.get_by_test_id("action-run-btn").click()
            page.get_by_test_id("action-result").wait_for()
            text = page.get_by_test_id("action-result").text_content()
            assert "Beta" in text and "Alpha" not in text, text
            page.get_by_test_id("query-remove").click()
            page.get_by_test_id("query-add").click()
            page.get_by_test_id("query-field").select_option("title")
            page.get_by_test_id("query-op").select_option("LIKE")
            page.get_by_test_id("query-value").fill("Al%")
            page.get_by_test_id("action-run-btn").click()
            page.wait_for_function("() => document.querySelector('[data-testid=\"action-result\"]')?.textContent.includes('Alpha')")
            assert posts[-1][1] == {"query": {"filters": [{"field": "title", "op": "LIKE", "value": "Al%"}]}}, posts[-1]
            shot(page, "page-query-en")

            # A reference typed but not chosen is marked, and nothing is sent.
            before = len(posts)
            page.get_by_test_id("query-remove").click()
            page.get_by_test_id("query-add").click()
            page.get_by_test_id("query-field").select_option("parent")
            page.get_by_test_id("query-value").fill("Alp")
            page.get_by_test_id("action-run-btn").click()
            page.get_by_text("Choose a record from the list for Parent, or clear the box.").wait_for()
            assert len(posts) == before, posts[before:]

            # Yes and no are chosen and sent as booleans, also in a list.
            for op, choice, expected in (("=", "false", False), ("IN", ["true", "false"], [True, False])):
                page.get_by_test_id("query-remove").click()
                page.get_by_test_id("query-add").click()
                page.get_by_test_id("query-field").select_option("closed")
                page.get_by_test_id("query-op").select_option(op)
                page.get_by_test_id("query-value").select_option(choice)
                with page.expect_response(lambda r: r.url.endswith("/api/action/SALES_Find")) as ran:
                    page.get_by_test_id("action-run-btn").click()
                assert ran.value.status == 200, ran.value.text()
                assert posts[-1][1]["query"]["filters"][0]["value"] == expected, posts[-1]

            # Typed while the dialog was on its way: nothing opens, the text stays.
            held = []
            contract = "**/api/action/SALES_Submit"
            open_record(1)
            page.route(contract, lambda route: held.append(route))
            before = len(posts)
            with page.expect_request(contract):
                button("SALES_Submit").click()
            page.get_by_test_id("field-input-title").fill("Typed meanwhile")
            held.pop().continue_()
            page.get_by_text("Save the record first.").wait_for()
            assert dialog.count() == 0 and len(posts) == before
            assert page.get_by_test_id("field-input-title").input_value() == "Typed meanwhile"
            page.unroute(contract)

            # From Run until the record is shown again the form takes no input.
            inert = "() => !!document.querySelector('[data-testid=\"field-input-title\"]').closest('[inert]')"
            open_record(1)
            record = "**/api/data/SALES_Request/1"
            page.route(record, lambda route: held.append(route))
            button("SALES_Submit").click()
            run.wait_for()
            assert not page.evaluate(inert)
            with page.expect_request(record):
                run.click()
            assert page.evaluate(inert) and dialog.count() == 1
            held.pop().continue_()
            page.get_by_test_id("action-result").wait_for()
            assert dialog.count() == 0 and not page.evaluate(inert)
            page.unroute(record)

            # Phone width, both languages.
            page.set_viewport_size({"width": 390, "height": 844})
            for locale in ("en", "th"):
                assert api_json(page, "PATCH", "/api/me/locale", {"locale": locale})["status"] == 200
                page.goto(f"{origin}/action/SALES_Find", wait_until="networkidle")
                page.get_by_test_id("query-locked").wait_for()
                page.get_by_test_id("action-run-btn").click()
                details.locator("summary").click()
                check_no_hscroll(page, f"query page {locale}")
                shot(page, f"page-query-390-{locale}")
                open_record(1)
                check_no_hscroll(page, f"form {locale}")
                shot(page, f"form-390-{locale}")
                button("SALES_Decide").click()
                run.wait_for()
                check_no_hscroll(page, f"dialog {locale}")
                shot(page, f"dialog-390-{locale}")
                page.keyboard.press("Escape")
            assert api_json(page, "PATCH", "/api/me/locale", {"locale": "en"})["status"] == 200

            # A function that removes the open record: the list says so, once.
            for width, height in ((390, 844), (1280, 900)):
                page.set_viewport_size({"width": width, "height": height})
                made = api_json(page, "POST", "/api/data/SALES_Request", {"title": f"Gone {width}"})
                assert made["status"] == 201, made
                open_record(made["json"]["id"])
                button("SALES_Loud").click()
                run.click()
                details.wait_for()
                check_no_hscroll(page, f"form result {width}")
                shot(page, f"form-result-{width}")
                button("SALES_Remove").click()
                run.click()
                page.get_by_test_id("view-work-list").get_by_text("Action completed.").wait_for()
                assert dialog.count() == 0 and details.count() == 1 and value.is_hidden()
                details.locator("summary").click()
                assert "DEMO-001" in value.inner_text()
                check_no_hscroll(page, f"list notice {width}")
                shot(page, f"list-after-delete-{width}")
            page.reload(wait_until="networkidle")
            page.get_by_test_id("view-work-list").wait_for()
            assert done.count() == 0 and details.count() == 0
            open_record(1)
            page.get_by_role("link", name="Back").click()
            page.get_by_test_id("view-work-list").wait_for()
            assert done.count() == 0 and details.count() == 0

            # Designer: the definition is shown, edited and still there after a reload.
            page.set_viewport_size({"width": 1280, "height": 900})
            open_existing_artifact(page, origin, "sales", "core", "function", "SALES_Decide")
            assert page.get_by_test_id("fn-param-name-0").input_value() == "reason"
            assert page.get_by_test_id("function-record-table").input_value() == "SALES_Request"
            page.get_by_test_id("function-add-param").click()
            page.get_by_test_id("fn-param-name-7").fill("comment")
            page.get_by_test_id("fn-param-label-7").fill("Comment")
            page.get_by_test_id("function-definition").scroll_into_view_if_needed()
            shot(page, "designer-parameters")
            page.get_by_test_id("btn-validate-save").click()
            confirm_change_modal(page)
            stored = fetch_snapshot_artifact(page, "function", "SALES_Decide")
            assert stored["parameters"][-1] == {"name": "comment", "type": "string", "label": "Comment"}, stored
            assert stored["parameters"][0]["help"] == "Why" and stored["recordTable"] == "SALES_Request", stored
            open_existing_artifact(page, origin, "sales", "core", "form", "SALES_RequestForm")
            shown = page.get_by_test_id("form-action-result-0")
            assert shown.input_value() == "expandable"
            assert page.get_by_test_id("form-action-result-4").input_value() == "expanded"
            shown.select_option("hidden")
            page.get_by_test_id("form-action-result-4").select_option("expandable")
            shown.scroll_into_view_if_needed()
            shot(page, "designer-result-display")
            page.set_viewport_size({"width": 390, "height": 844})
            shown.scroll_into_view_if_needed()
            check_no_hscroll(page, "designer form actions 390")
            shot(page, "designer-result-display-390")
            page.set_viewport_size({"width": 1280, "height": 900})
            page.get_by_test_id("btn-validate-save").click()
            confirm_change_modal(page)
            actions = fetch_snapshot_artifact(page, "form", "SALES_RequestForm")["actions"]
            assert actions[0]["resultDisplay"] == "hidden" and "resultDisplay" not in actions[4], actions
            open_existing_artifact(page, origin, "sales", "core", "function", "SALES_Find")
            assert page.get_by_test_id("function-query-table").input_value() == "SALES_Request"
            assert page.get_by_test_id("fn-filter-locked-0").is_checked()
            page.get_by_test_id("fn-filter-value-1").fill("15")
            page.get_by_test_id("function-definition").scroll_into_view_if_needed()
            shot(page, "designer-query")
            page.get_by_test_id("btn-validate-save").click()
            confirm_change_modal(page)
            stored = fetch_snapshot_artifact(page, "function", "SALES_Find")
            assert stored["query"]["filters"][1]["value"] == 15, stored

            assert errors == [], errors
            browser.close()
    print(f"e2e_function_params passed. Screenshots: {SHOTS}")


if __name__ == "__main__":
    main()
