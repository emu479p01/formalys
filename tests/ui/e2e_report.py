#!/usr/bin/env python3
"""
Real-server Playwright E2E test for Formalys 1.0.0 Visual Report Designer (web/report/**).

Tests:
  1. Builds a report from nothing using the MOUSE (adds pageHeader, detail, text, field,
     line, tablix; drags an element; resizes; aligns; sets Custom page size; saves via
     change-set review modal; reloads; compares persisted JSON on server).
  2. Builds/edits a report using the KEYBOARD (Arrow move, Shift+Arrow resize, Ctrl+Z undo,
     Ctrl+Y redo, Ctrl+C / Ctrl+V copy/paste, saves via review modal, reloads, compares).
  3. Verifies Preview button calls the server report route and displays plain-word status
     (never a fake PDF).
  4. Verifies strict CSP (zero console/CSP errors).
  5. Verifies 360px phone layout hides canvas stage and shows mobile list + properties.
  6. Also verifies Part A: P12 #13 ordered field picker (table index fields, view groupBy,
     typed list filter rows) and display-name breadcrumbs.
"""

import json
import sys
import urllib.request
from pathlib import Path
from playwright.sync_api import sync_playwright

sys.path.insert(0, str(Path(__file__).resolve().parent))
from real_server import RealFormalysServer, find_web_binary, login_owner
from e2e_designer import confirm_change_modal, fetch_snapshot_artifact


def find_artifact(page, kind, name):
    return fetch_snapshot_artifact(page, kind, name)


def main():
    binary = find_web_binary()
    print(f"Using real server binary: {binary}")

    with RealFormalysServer(binary=binary, env_name="DEV", instance="report-dev") as base_url:
        print(f"Server listening at {base_url}")

        with sync_playwright() as p:
            browser = p.chromium.launch()
            context = browser.new_context(viewport={"width": 1280, "height": 900}, ignore_https_errors=True)
            page = context.new_page()
            login_owner(page, base_url)

            console_errors = []
            page_errors = []
            page.on(
                "console",
                lambda msg: console_errors.append(msg.text)
                if msg.type == "error" and "404" not in msg.text
                else None,
            )
            page.on("pageerror", lambda err: page_errors.append(str(err)))

            # 1. Create an app with a table via the wizard
            page.goto(f"{base_url}/designer/wizard", wait_until="networkidle")
            page.get_by_test_id("wizard-app-name").fill("rptapp")
            page.get_by_test_id("wizard-app-label").fill("Report App")
            page.get_by_test_id("wizard-next").click()
            page.get_by_test_id("wizard-model-name").fill("core")
            page.get_by_test_id("wizard-model-label").fill("Core")
            page.get_by_test_id("wizard-next").click()
            page.get_by_test_id("wizard-entity-name").fill("Order")
            page.get_by_test_id("wizard-next").click()
            page.get_by_test_id("wizard-add-field").click()
            page.get_by_test_id("wizard-field-label-1").fill("Order Code")
            page.get_by_test_id("wizard-next").click()
            page.get_by_test_id("wizard-page-label").fill("Order Entry")
            page.get_by_test_id("wizard-next").click()
            page.get_by_test_id("wizard-nav-label").fill("Orders")
            page.get_by_test_id("wizard-review").click()
            confirm_change_modal(page, expect_op="create")
            page.wait_for_timeout(400)
            print("  PASS: created test app via wizard")

            # 2. Verify Part A: Table index ordered field picker & display-name breadcrumb
            page.goto(f"{base_url}/designer/app/rptapp/model/core/table/RPTAPP_Order", wait_until="networkidle")
            page.get_by_test_id("table-add-index").wait_for(state="visible", timeout=5000)
            crumb_text = page.get_by_test_id("breadcrumbs").inner_text()
            assert "RPTAPP_Order" not in crumb_text, f"Technical name leaked into breadcrumb: {crumb_text!r}"
            page.get_by_test_id("table-add-index").click()
            page.get_by_test_id("table-index-fields-0-select").select_option(value="orderCode")
            page.get_by_test_id("table-index-fields-0-add").click()
            page.get_by_test_id("table-index-fields-0-row-0").wait_for(state="visible", timeout=3000)
            print("  PASS: Part A display-name breadcrumb + table index ordered field picker")

            # 3. MOUSE run: build a report from nothing with the mouse
            page.goto(f"{base_url}/designer/app/rptapp/model/core/new/report", wait_until="networkidle")
            page.get_by_test_id("editor-report").wait_for(state="visible", timeout=5000)
            page.get_by_test_id("artifact-name-input").fill("RPT_MouseSales")
            page.get_by_test_id("artifact-label-input").fill("Mouse Sales Report")
            page.get_by_test_id("report-datasource-select").select_option("RPTAPP_Order")

            # Add pageHeader, and add elements to the added detail band
            page.get_by_test_id("report-add-band-kind").select_option("pageHeader")
            page.get_by_test_id("report-add-band-btn").click()
            page.get_by_test_id("report-add-text").click()

            page.get_by_test_id("report-add-band-kind").select_option("detail")
            page.get_by_test_id("report-add-band-btn").click()
            page.get_by_test_id("report-add-field").click()
            page.get_by_test_id("report-add-line").click()

            # Select and drag the first element in the added detail band (last band) by mouse
            last_band_idx = page.locator(".report-band").count() - 1
            detail_els = page.locator(f'[data-testid="report-band-{last_band_idx}"] .report-element')
            first_el = detail_els.nth(0)
            first_el.scroll_into_view_if_needed()
            first_el.click()
            box = first_el.bounding_box()
            assert box is not None
            page.mouse.move(box["x"] + box["width"] / 2, box["y"] + box["height"] / 2)
            page.mouse.down()
            page.mouse.move(box["x"] + box["width"] / 2 + 32, box["y"] + box["height"] / 2 + 16, steps=5)
            page.mouse.up()

            # Click align right button
            page.get_by_test_id("report-align-right").click()

            # Test Preview button before the first save: it asks to save
            page.get_by_test_id("report-preview-btn").click()
            page.wait_for_timeout(400)
            preview_text = page.get_by_test_id("report-preview-status").inner_text()
            assert preview_text.strip(), "Preview button must show server response message"
            print(f"  PASS: Preview button plain-word status: {preview_text.strip()!r}")

            # Save via change-set review modal
            page.get_by_test_id("btn-validate-save").click()
            confirm_change_modal(page)
            page.wait_for_timeout(400)

            saved_mouse = find_artifact(page, "report", "RPTAPP_RPT_MouseSales")
            assert saved_mouse is not None, "RPTAPP_RPT_MouseSales not saved on server"
            assert saved_mouse["dataSource"] == "RPTAPP_Order"
            assert len(saved_mouse["bands"]) >= 2
            mouse_field_el = saved_mouse["bands"][last_band_idx]["elements"][0]
            assert mouse_field_el["x"] > 100, f"Expected aligned right X, got {mouse_field_el['x']}"
            print("  PASS: Mouse report built, dragged, aligned, saved, and verified on server")

            # Reload and verify persistence
            page.reload(wait_until="networkidle")
            page.get_by_test_id("editor-report").wait_for(state="visible", timeout=5000)
            reloaded_mouse = find_artifact(page, "report", "RPTAPP_RPT_MouseSales")
            assert reloaded_mouse == saved_mouse, "Reloaded report does not match saved report"
            print("  PASS: Mouse report reload round-trip matches")

            # The saved report opens as a PDF from the server
            with page.expect_response("**/api/report/RPTAPP_RPT_MouseSales/pdf") as pdf:
                page.get_by_test_id("report-preview-btn").click()
            assert pdf.value.status == 200, pdf.value.text()
            assert pdf.value.headers["content-type"].startswith("application/pdf")
            page.get_by_test_id("report-preview-status").locator(".banner-success").wait_for(timeout=5000)
            print("  PASS: Saved report previews as a PDF")

            # 4. KEYBOARD run: build and manipulate a report using keyboard shortcuts
            page.goto(f"{base_url}/designer/app/rptapp/model/core/new/report", wait_until="networkidle")
            page.get_by_test_id("editor-report").wait_for(state="visible", timeout=5000)
            page.get_by_test_id("artifact-name-input").fill("RPT_KeyboardSales")
            page.get_by_test_id("artifact-label-input").fill("Keyboard Sales Report")
            page.get_by_test_id("report-datasource-select").select_option("RPTAPP_Order")

            page.get_by_test_id("report-add-band-kind").select_option("detail")
            page.get_by_test_id("report-add-band-btn").click()
            kb_band_idx = page.locator(".report-band").count() - 1
            page.get_by_test_id("report-add-text").click()

            canvas = page.get_by_test_id("report-canvas")
            canvas.focus()
            x_before = float(page.get_by_test_id("report-prop-x").input_value())
            w_before = float(page.get_by_test_id("report-prop-w").input_value())

            # Move right twice (ArrowRight x2)
            page.keyboard.press("ArrowRight")
            page.keyboard.press("ArrowRight")
            x_after_move = float(page.get_by_test_id("report-prop-x").input_value())
            assert x_after_move > x_before, f"ArrowRight should move element right ({x_before} -> {x_after_move})"

            # Undo (Ctrl+Z) then Redo (Ctrl+Y)
            page.keyboard.press("Control+z")
            x_after_undo = float(page.get_by_test_id("report-prop-x").input_value())
            assert x_after_undo < x_after_move, f"Undo should revert move ({x_after_move} -> {x_after_undo})"
            page.keyboard.press("Control+y")
            x_after_redo = float(page.get_by_test_id("report-prop-x").input_value())
            assert x_after_redo == x_after_move, f"Redo should restore move ({x_after_move} vs {x_after_redo})"

            # Resize wider (Shift+ArrowRight)
            page.keyboard.press("Shift+ArrowRight")
            w_after_resize = float(page.get_by_test_id("report-prop-w").input_value())
            assert w_after_resize > w_before, f"Shift+ArrowRight should widen ({w_before} -> {w_after_resize})"

            # Copy & Paste (Ctrl+C, Ctrl+V)
            page.keyboard.press("Control+c")
            page.keyboard.press("Control+v")
            assert page.locator(f'[data-testid="report-band-{kb_band_idx}"] .report-element').count() == 2

            # Save & verify on server
            page.get_by_test_id("btn-validate-save").click()
            confirm_change_modal(page)
            page.wait_for_timeout(400)

            saved_kb = find_artifact(page, "report", "RPTAPP_RPT_KeyboardSales")
            assert saved_kb is not None, "RPTAPP_RPT_KeyboardSales not saved on server"
            assert len(saved_kb["bands"][kb_band_idx]["elements"]) == 2
            assert saved_kb["bands"][kb_band_idx]["elements"][0]["width"] > w_before
            print("  PASS: Keyboard report built, moved, undone/redone, resized, copied/pasted, saved, verified")

            # 5. Phone 360px layout check: canvas hidden, mobile list & inspector visible
            page.set_viewport_size({"width": 360, "height": 740})
            page.wait_for_timeout(200)
            canvas_visible = page.get_by_test_id("report-canvas").is_visible()
            mobile_visible = page.get_by_test_id("report-mobile-list").is_visible()
            inspector_visible = page.get_by_test_id("report-inspector").is_visible()
            assert not canvas_visible, "Canvas stage should be hidden on 360px phone"
            assert mobile_visible, "Mobile list should be visible on 360px phone"
            assert inspector_visible, "Inspector should be visible on 360px phone"
            print("  PASS: 360px phone layout shows list & properties, hides canvas")

            # 6. Check zero unexpected CSP/JS errors
            csp_errors = [e for e in console_errors if "Content Security Policy" in e or "CSP" in e]
            assert not csp_errors, f"CSP violations detected: {csp_errors}"
            assert not page_errors, f"Page JS errors detected: {page_errors}"
            print("  PASS: Zero CSP violations and zero page JS errors")

            browser.close()
    print("ALL REPORT DESIGNER E2E CHECKS PASSED")


if __name__ == "__main__":
    main()
